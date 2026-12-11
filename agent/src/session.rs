//! Aggregate site and presence observations during a foreground session on this Mac.
use crate::tracking::{atomic_write, directory};
use chrono::{DateTime, Local};
use ifocus::PresenceSchedule;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, IsTerminal, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct DomainUsage {
    active_application: String,
    browser_bundle_id: String,
    domain: String,
    foreground_verified: bool,
    raw_millis: i64,
    millis: i64,
}

#[derive(Serialize, Deserialize)]
struct Sample {
    at: i64,
    kind: u8,
    seconds: u32,
    #[serde(default)]
    miss_threshold: u32,
}

fn read<T: DeserializeOwned>(file: &Path) -> io::Result<Option<T>> {
    let f = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !f.metadata()?.is_file() {
        return Err(io::Error::other("unexpected statistics file"));
    }
    let mut bytes = Vec::new();
    f.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(io::Error::other("statistics file too large"));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn locked_dir(path: &Path) -> io::Result<fs::File> {
    directory(path)?;
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    f.lock()?;
    Ok(f)
}

fn record_domain(
    root: &Path,
    at: DateTime<Local>,
    browser: &str,
    domain: &str,
    raw: i64,
    measured: i64,
) -> io::Result<()> {
    use ring::digest::{SHA256, digest};
    let base = root.join("domctx");
    let _guard = locked_dir(&base)?;
    let bucket = base.join(at.format("%Y-%m-%dT%H").to_string());
    directory(&bucket)?;
    let key = format!("{browser}\0{browser}\0{domain}\0true");
    let hash = digest(&SHA256, key.as_bytes());
    let filename: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    let file = bucket.join(format!("{filename}.sdb"));
    let mut usage = read(&file)?.unwrap_or_else(|| DomainUsage {
        active_application: browser.into(),
        browser_bundle_id: browser.into(),
        domain: domain.into(),
        foreground_verified: true,
        raw_millis: 0,
        millis: 0,
    });
    usage.raw_millis = usage
        .raw_millis
        .checked_add(if raw > 0 { raw } else { measured })
        .ok_or_else(|| io::Error::other("duration overflow"))?;
    usage.millis = usage
        .millis
        .checked_add(measured)
        .ok_or_else(|| io::Error::other("duration overflow"))?;
    atomic_write(&file, &serde_json::to_vec(&usage)?)
}

fn record_presence(
    root: &Path,
    at: DateTime<Local>,
    kind: u8,
    seconds: u32,
    threshold: u32,
) -> io::Result<()> {
    let base = root.join("presence");
    let _guard = locked_dir(&base)?;
    let bucket = base.join(at.format("%Y-%m-%d").to_string());
    directory(&bucket)?;
    let file = bucket.join(at.format("%H.sdb").to_string());
    let mut rows: Vec<Sample> = read(&file)?.unwrap_or_default();
    let sample = Sample {
        at: at
            .timestamp_nanos_opt()
            .ok_or_else(|| io::Error::other("timestamp out of range"))?,
        kind,
        seconds,
        miss_threshold: threshold,
    };
    if let Some(row) = rows.iter_mut().find(|row| row.at == sample.at) {
        *row = sample;
    } else {
        rows.push(sample);
    }
    atomic_write(&file, &serde_json::to_vec(&rows)?)
}

fn allowed_browser(id: &str) -> bool {
    matches!(
        id,
        "com.apple.Safari"
            | "com.google.Chrome"
            | "ru.yandex.desktop.yandex-browser"
            | "com.microsoft.edgemac"
            | "com.brave.Browser"
    )
}

fn foreground() -> Option<String> {
    objc2::rc::autoreleasepool(|_| {
        objc2_app_kit::NSWorkspace::sharedWorkspace()
            .frontmostApplication()?
            .bundleIdentifier()
            .map(|s| s.to_string())
    })
}

// The fixed adapter returns a host only. Browser automation is never invoked by a Telegram update.
fn site_sample() -> io::Result<Option<(String, String)>> {
    let Some(id) = foreground().filter(|id| allowed_browser(id)) else {
        return Ok(None);
    };
    let mut child = Command::new("/usr/bin/osascript")
        .args([
            "-l",
            "JavaScript",
            "-e",
            include_str!("site-host.js"),
            "--",
            &id,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() >= Duration::from_secs(3) {
            let _ = child.kill();
            child.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "browser did not respond",
            ));
        }
        crate::workspace::pump(0.04);
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other("browser automation unavailable"));
    }
    let domain = std::str::from_utf8(&output.stdout).unwrap_or("").trim();
    if domain.is_empty()
        || domain.len() > 300
        || (domain != "Local file"
            && domain
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || "/?#@\\".contains(c)))
        || foreground().as_deref() != Some(&id)
    {
        return Ok(None);
    }
    Ok(Some((id, domain.to_owned())))
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SessionGetInfo(session: u32, actual: *mut u32, attributes: *mut u32) -> i32;
}

fn graphical_login() -> bool {
    // AuthSession.h: callerSecuritySession, sessionHasGraphicAccess, sessionIsRemote.
    let mut flags = 0;
    let status = unsafe { SessionGetInfo(u32::MAX, std::ptr::null_mut(), &mut flags) };
    status == 0 && flags & 0x0010 != 0 && flags & 0x1000 == 0
}

pub(crate) fn local_terminal() -> bool {
    graphical_login() && io::stdin().is_terminal() && io::stdout().is_terminal() &&
    std::env::var_os("SSH_CONNECTION").is_none() && std::env::var_os("SSH_TTY").is_none() &&
    // Read-only checks of the foreground process group and console owner.
    unsafe {libc::tcgetpgrp(libc::STDIN_FILENO)==libc::getpgrp() && fs::metadata("/dev/console").is_ok_and(|f|f.uid()==libc::geteuid() && f.uid()!=0)}
}

struct PresenceTiming {
    interval: u32,
    grace: u32,
    threshold: u32,
}

impl PresenceTiming {
    fn from_setting(setting: impl Fn(&str) -> Option<String>) -> Self {
        let seconds = |key, default| {
            setting(key)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(default)
        };
        let interval = seconds("PRESENCE_INTERVAL_SECONDS", 60);
        let interval = if interval >= 10 { interval } else { 60 };
        let grace = seconds("PRESENCE_IDLE_GRACE_SECONDS", 120);
        let grace = if grace < interval {
            interval.saturating_mul(2)
        } else {
            grace
        };
        let threshold = seconds("PRESENCE_MISS_THRESHOLD", 3);
        let threshold = if threshold == 0 { 3 } else { threshold };
        Self {
            interval,
            grace,
            threshold,
        }
    }
}

pub(crate) fn record_frame_check(
    root: &Path,
    at: DateTime<Local>,
    present: bool,
) -> io::Result<()> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::other("choose an existing database directory"));
    }
    atomic_write(
        &root.join("presence-check.json"),
        &serde_json::to_vec(&serde_json::json!({"at":at,"present":present}))?,
    )
}

pub(crate) fn run(
    root: &Path,
    mode: &str,
    setting: impl Fn(&str) -> Option<String>,
) -> io::Result<()> {
    let (sites, presence) = match mode {
        "sites" => (true, false),
        "presence" | "camera-presence" => (false, true),
        "both" => (true, true),
        _ => {
            return Err(io::Error::other(
                "choose sites, presence, camera-presence or both",
            ));
        }
    };
    if !local_terminal() {
        return Err(io::Error::other(
            "start the session in the logged-in Mac user's foreground terminal",
        ));
    }
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(io::Error::other("choose an existing database directory"));
    }
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(".ifocus-local-session.lock"))?;
    if !lock.metadata()?.is_file() {
        return Err(io::Error::other("invalid session lock"));
    }
    lock.try_lock().map_err(io::Error::from)?;
    let seconds = |key, default| {
        setting(key)
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(default)
    };
    let site_seconds = seconds("URL_POLL_SECONDS", 3);
    let site_interval =
        Duration::from_secs(if site_seconds == 0 { 3 } else { site_seconds }.into());
    let PresenceTiming {
        interval,
        grace,
        threshold,
    } = PresenceTiming::from_setting(&setting);
    let schedule = PresenceSchedule::new(root, &setting);
    let stop = crate::workspace::stop_flag()?;
    println!(
        "iFocus local session ({mode}). Configured Telegram administrators can view the reports. Press Ctrl-C to stop."
    );
    if sites {
        println!("Recording foreground website domain time. Full addresses are not saved.");
    }
    let use_camera = mode == "camera-presence";
    if use_camera {
        println!(
            "During the schedule, recent input counts as present. When idle, this session checks the camera for a person. Only the result and interval appear in reports."
        );
    } else if presence {
        println!(
            "Recording scheduled presence from recent input. Idle or unavailable input is recorded as unavailable."
        );
    }
    let (tx, changes) = std::sync::mpsc::channel();
    let _observer = sites.then(|| {
        crate::workspace::ActivationObserver::watch(move |at, app| {
            let _ = tx.send((at, app.map(|a| a.bundle_id)));
        })
    });
    let mut active = sites.then(foreground).flatten();
    let mut since = Local::now();
    let mut previous_site = Instant::now();
    let mut last_check = previous_site;
    let mut last_poll = previous_site;
    let mut input = RecentInput::default();
    let mut denied = false;
    let mut camera = use_camera.then(crate::camera::PresenceProbe::default);
    while !stop.load(Ordering::Relaxed) && local_terminal() {
        let at = Local::now();
        if presence && last_poll.elapsed() >= Duration::from_secs(1) {
            last_poll = Instant::now();
            input.observe(last_poll, crate::input::counters());
        }
        if presence && last_check.elapsed() >= Duration::from_secs(interval.into()) {
            last_check = Instant::now();
            if interval <= 3600 && schedule.active_at(at).unwrap_or(false) {
                let scheduled = || {
                    !stop.load(Ordering::Relaxed)
                        && local_terminal()
                        && schedule.active_at(Local::now()).unwrap_or(false)
                };
                let kind = if input.recent(last_check, grace) {
                    Some(1)
                } else if let Some(probe) = &mut camera {
                    probe.observe(scheduled)
                } else {
                    Some(3)
                };
                if let Some(kind) = kind
                    && scheduled()
                {
                    record_presence(root, at, kind, interval, threshold)?;
                }
            }
        }
        if sites && previous_site.elapsed() >= site_interval {
            let now = Instant::now();
            let elapsed = now.duration_since(previous_site).as_millis() as i64;
            previous_site = now;
            let sample = site_sample();
            for (stamp, app) in changes.try_iter() {
                active = app;
                since = stamp;
            }
            match sample {
                Ok(Some((browser, domain)))
                    if !stop.load(Ordering::Relaxed) && local_terminal() =>
                {
                    denied = false;
                    let max_ms = site_interval.as_millis() as i64;
                    let mut measured = if elapsed <= 0 || elapsed > max_ms {
                        max_ms
                    } else {
                        elapsed
                    };
                    if active.as_deref() == Some(&browser) {
                        measured = measured.min((at - since).num_milliseconds().max(0));
                    } else {
                        active = Some(browser.clone());
                        since = at;
                        measured = 0;
                    }
                    record_domain(root, at, &browser, &domain, elapsed, measured)?;
                }
                Err(_) if !denied => {
                    denied = true;
                    eprintln!(
                        "Browser unavailable. Check the browser window and macOS Automation permission."
                    );
                }
                _ => {}
            }
        }
        crate::workspace::pump(0.2);
    }
    Ok(())
}

#[derive(Default)]
struct RecentInput {
    counters: Option<(u32, u32)>,
    last_change: Option<Instant>,
}
impl RecentInput {
    fn observe(&mut self, at: Instant, next: Option<(u32, u32)>) {
        if next.is_none() {
            self.last_change = None;
        }
        if self.counters.zip(next).is_some_and(|(old, new)| old != new) {
            self.last_change = Some(at);
        }
        self.counters = next;
    }
    fn recent(&self, at: Instant, grace: u32) -> bool {
        self.last_change.is_some_and(|last| {
            at.saturating_duration_since(last) <= Duration::from_secs(u64::from(grace))
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, TimeZone};
    use ifocus::{History, Period, handle};
    use serde_json::json;

    #[test]
    fn only_input_observed_during_the_session_counts() {
        let now = Instant::now();
        let mut input = RecentInput::default();
        input.observe(now, Some((40, 20)));
        assert!(!input.recent(now, 120));
        input.observe(now, Some((41, 20)));
        assert!(input.recent(now + Duration::from_secs(120), 120));
        assert!(!input.recent(now + Duration::from_secs(121), 120));
        input.observe(now, None);
        input.observe(now, Some((55, 30)));
        assert!(!input.recent(now, 120));
    }

    #[test]
    fn new_observations_appear_in_telegram_reports_and_match_go_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let start = Local.with_ymd_and_hms(2026, 11, 12, 14, 0, 0).unwrap();
        let mut history = History::load(root).unwrap();
        let browser = "com.apple.Safari";
        for (offset, domain, elapsed) in [
            (0, "example.org", 2000),
            (1, "other.test", 12000),
            (2, "example.org", 3000),
        ] {
            record_domain(
                root,
                start + TimeDelta::seconds(offset),
                browser,
                domain,
                elapsed,
                elapsed.min(3000),
            )
            .unwrap();
        }
        for (i, kind) in [1, 3, 2, 2].into_iter().enumerate() {
            let at = start + TimeDelta::seconds(60 * i as i64);
            record_presence(root, at, kind, 60, 2).unwrap();
            record_presence(root, at, kind, 60, 2).unwrap();
        }
        history.refresh().unwrap();
        let at = start + TimeDelta::minutes(10);
        assert_eq!(
            history.report(at, Period::Hour, 0).unwrap().sites,
            vec![("example.org".into(), 5000), ("other.test".into(), 3000)]
        );
        let command = json!({"message":{"from":{"id":42},"chat":{"id":42},"text":"/sites"}});
        let sites = handle(&history, &[42], at, &command).unwrap();
        assert!(sites[0].body.to_string().contains("example.org"));
        let cb = json!({"callback_query":{"id":"x","from":{"id":42},"message":{"chat":{"id":42},"message_id":5},"data":"\u{c}presence-report-day"}});
        let calls = handle(&history, &[42], at, &cb).unwrap();
        let text = calls.last().unwrap().body["rich_message"]["blocks"][2]["text"]
            .as_str()
            .unwrap();
        assert!(
            text.contains("Present: 1m 0s")
                && text.contains("Away: 2m 0s")
                && text.contains("Unavailable: 1m 0s"),
            "{text}"
        );
        if let Some(reference) = std::env::var_os("IFOCUS_REFERENCE_COUNTERS") {
            let reference = std::path::PathBuf::from(reference);
            for bucket in ["domctx/2026-11-12T14", "presence/2026-11-12"] {
                let mut checked = 0;
                for item in fs::read_dir(root.join(bucket)).unwrap() {
                    let file = item.unwrap();
                    assert_eq!(
                        fs::read(file.path()).unwrap(),
                        fs::read(reference.join(bucket).join(file.file_name())).unwrap()
                    );
                    checked += 1;
                }
                assert_eq!(checked, if bucket.starts_with("domctx") { 2 } else { 1 });
            }
        }
    }

    #[test]
    fn adapter_returns_only_selected_browser_domains() {
        // Use real JavaScript for Automation and Foundation with a synthetic browser object.
        let adapter = format!(
            "const host=(function(Application){{ {} ; return run; }})(fakeBrowser);",
            include_str!("site-host.js")
        );
        let fixture = r#"
let address="", foreground=true, windows=true, safari=false;
function fakeBrowser(id) {
    const tab={url:()=>address};
    const win=safari?{currentTab:tab}:{activeTab:tab};
    return {running:()=>true,frontmost:()=>foreground,windows:windows?[win]:[]};
}
function run() {
    const cases=[
        ["https://user:pw@www.example.org:8443/private/path?q=secret#fragment","example.org:8443"],
        ["https://sub.example.org/secret","sub.example.org"],["file:///private/file.txt","Local file"],
        ["about:blank",""],["chrome://newtab/",""],["ftp://files.example.org/pub","files.example.org"],["",""]
    ];
    for (const id of ["com.apple.Safari","com.google.Chrome","com.microsoft.edgemac","com.brave.Browser","ru.yandex.desktop.yandex-browser"]){
        safari=id==="com.apple.Safari";
        for (const [url,expected] of cases){address=url;if(host([id])!==expected)throw Error("unexpected host for synthetic case "+expected);}
    }
    address="https://example.org";foreground=false;
    if(host(["com.google.Chrome"])!=="")throw Error("background");
    foreground=true;windows=false;
    if(host(["com.google.Chrome"])!=="")throw Error("missing window");
    return "passed";
}
"#;
        let output = Command::new("/usr/bin/osascript")
            .args(["-l", "JavaScript", "-e", &format!("{adapter}\n{fixture}")])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "passed");
    }
}
