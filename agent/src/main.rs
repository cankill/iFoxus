#[cfg(target_os = "macos")]
mod camera;
#[cfg(target_os = "macos")]
mod detect;
#[cfg(target_os = "macos")]
mod gesture;
#[cfg(target_os = "macos")]
mod input;
#[cfg(target_os = "macos")]
mod labels;
#[cfg(target_os = "macos")]
mod overlay;
#[cfg(target_os = "macos")]
mod recording;
mod restrictions;
#[cfg(target_os = "macos")]
mod session;
#[cfg(target_os = "macos")]
mod sharing;
#[cfg(target_os = "macos")]
mod tracking;
#[cfg(target_os = "macos")]
mod workspace;

use chrono::Local;
use ifocus::History;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env,
    error::Error,
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

struct Telegram {
    http: ureq::Agent,
    endpoint: String,
}

#[derive(Deserialize)]
struct Reply {
    ok: bool,
    result: Option<Value>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<RetryParameters>,
}

#[derive(Deserialize)]
struct RetryParameters {
    retry_after: Option<u64>,
}

enum Failure {
    Retry(u64),
    Rejected(i64),
}

// Telegram can deliver commands addressed to another bot in the same group.
fn group_command_target(update: &Value) -> Option<&str> {
    let message = &update["message"];
    if message["chat"]["id"].as_i64()? >= 0 {
        return None;
    }
    let cmd = message["text"]
        .as_str()?
        .split_whitespace()
        .next()?
        .strip_prefix('/')?;
    Some(cmd.split_once('@')?.1)
}

impl Telegram {
    fn call(
        &self,
        method: &str,
        payload: &Value,
        chart_png: Option<&[u8]>,
    ) -> Result<Value, Failure> {
        self.upload(
            method,
            payload,
            chart_png.map(|data| ("activity.png", "image/png", data)),
        )
    }

    fn upload(
        &self,
        method: &str,
        payload: &Value,
        attachment: Option<(&str, &str, &[u8])>,
    ) -> Result<Value, Failure> {
        self.multipart(
            method,
            payload,
            attachment.map(|(name, mime, data)| (name, name, mime, data)),
        )
    }

    fn multipart(
        &self,
        method: &str,
        payload: &Value,
        attachment: Option<(&str, &str, &str, &[u8])>,
    ) -> Result<Value, Failure> {
        loop {
            let request = self.http.post(format!("{}/{method}", self.endpoint));
            let response = if let Some((field, name, mime, bytes)) = attachment {
                use ureq::unversioned::multipart::{Form, Part};
                let fields: Vec<_> = payload
                    .as_object()
                    .expect("Telegram request object")
                    .iter()
                    .map(|(key, value)| {
                        (
                            key,
                            value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| value.to_string()),
                        )
                    })
                    .collect();
                let mut form = Form::new();
                for (key, value) in &fields {
                    form = form.text(key, value);
                }
                let photo = Part::bytes(bytes)
                    .file_name(name)
                    .mime_str(mime)
                    .expect("application-supplied MIME type");
                request.send(form.part(field, photo))
            } else {
                request.send_json(payload)
            }
            .map_err(|_| Failure::Retry(3))?;
            let status = response.status().as_u16();
            let reply: Reply = response
                .into_body()
                .read_json()
                .map_err(|_| Failure::Retry(3))?;
            if reply.ok {
                return Ok(reply.result.unwrap_or(Value::Null));
            }
            let code = reply.error_code.unwrap_or(i64::from(status));
            if code == 429 {
                thread::sleep(Duration::from_secs(
                    reply
                        .parameters
                        .and_then(|p| p.retry_after)
                        .unwrap_or(3)
                        .max(1),
                ));
                continue;
            }
            if method == "editMessageText"
                && code == 400
                && reply
                    .description
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains("message is not modified")
            {
                return Ok(Value::Null);
            }
            return Err(if code >= 500 {
                Failure::Retry(3)
            } else {
                Failure::Rejected(code)
            });
        }
    }

    fn deliver(&self, call: ifocus::ApiCall) -> Result<(), Box<dyn Error>> {
        loop {
            match self.call(call.method, &call.body, call.chart_png.as_deref()) {
                Ok(_) => return Ok(()),
                Err(Failure::Retry(s)) => thread::sleep(Duration::from_secs(s)),
                Err(Failure::Rejected(401)) => {
                    return Err("Telegram rejected bot credentials".into());
                }
                Err(Failure::Rejected(code)) => {
                    eprintln!("Telegram rejected {} ({code})", call.method);
                    return Ok(());
                }
            }
        }
    }

    fn serve(
        &self,
        history: &mut History,
        admins: &[i64],
        limits: Option<&restrictions::Restrictions>,
        schedule: Option<&ifocus::PresenceSchedule>,
        mut ready_file: Option<&Path>,
    ) -> Result<(), Box<dyn Error>> {
        let mut offset = 0;
        let mut bot_username = None;
        loop {
            if let Some(limits) = limits {
                for notice in limits.notices.try_iter() {
                    self.deliver(notice)?;
                }
            }
            let poll = json!({
                "offset": offset,
                "timeout": if ready_file.is_some() { 0 } else { 25 },
                "allowed_updates": ["message", "callback_query"]
            });
            let updates = match self.call("getUpdates", &poll, None) {
                Ok(value) => value,
                Err(Failure::Retry(secs)) => {
                    thread::sleep(Duration::from_secs(secs));
                    continue;
                }
                Err(Failure::Rejected(code)) => {
                    return Err(format!("Telegram rejected getUpdates ({code})").into());
                }
            };
            let batch = updates.as_array().ok_or("invalid update list")?;
            if let Some(path) = ready_file.take() {
                let mut marker = tempfile::NamedTempFile::new_in(
                    path.parent().ok_or("missing readiness directory")?,
                )?;
                writeln!(marker, "{}", std::process::id())?;
                marker.persist(path)?;
            }
            let mut refreshed = None;
            for update in batch {
                let id = update["update_id"].as_i64().ok_or("invalid update id")?;
                let next = id.checked_add(1).ok_or("invalid update id")?;
                if ifocus::authorized(admins, update)
                    && let Some(target) = group_command_target(update)
                {
                    if bot_username.is_none() {
                        let identity = self
                            .call("getMe", &json!({}), None)
                            .map_err(|_| "could not verify Telegram bot identity")?;
                        bot_username = Some(
                            identity["username"]
                                .as_str()
                                .ok_or("missing Telegram bot username")?
                                .to_owned(),
                        );
                    }
                    if !bot_username
                        .as_deref()
                        .is_some_and(|own: &str| own.eq_ignore_ascii_case(target))
                    {
                        offset = next;
                        continue;
                    }
                }
                #[cfg(target_os = "macos")]
                if limits.is_some()
                    && let Some(root) = history.archive_root()
                    && let Some(delivery) = sharing::handle(self, root, admins, update)
                {
                    delivery?;
                    offset = next;
                    continue;
                }
                let action = schedule
                    .and_then(|s| s.handle(admins, Local::now(), update))
                    .or_else(|| limits.and_then(|limits| limits.handle(admins, update)));
                #[cfg(target_os = "macos")]
                let action = action.or_else(|| {
                    limits?;
                    labels::handle(history.archive_root()?, admins, update)
                });
                let calls = match action {
                    Some(result) => Ok(result),
                    None => ifocus::handle_current(
                        history,
                        &mut refreshed,
                        admins,
                        Local::now(),
                        update,
                    ),
                };
                match calls {
                    Ok(calls) => {
                        for call in calls {
                            self.deliver(call)?;
                        }
                    }
                    Err(err) => eprintln!("Report unavailable: {err}"),
                }
                offset = next;
            }
        }
    }
}

fn load_settings() -> Result<HashMap<String, String>, Box<dyn Error>> {
    let mut settings = HashMap::new();
    if let Some(path) = env::var_os("IFOCUS_ENV").or_else(|| env::var_os("PARENTAL_CONTROL_ENV")) {
        for entry in dotenvy::from_path_iter(path).map_err(|_| "cannot open environment file")? {
            let (key, value) = entry.map_err(|_| "invalid environment file")?;
            settings.insert(key, value);
        }
    }
    Ok(settings)
}

fn bot_config(
    setting: impl Fn(&str) -> Option<String>,
) -> Result<(Telegram, Vec<i64>), Box<dyn Error>> {
    let token = setting("TG_BOT_TOKEN").ok_or("TG_BOT_TOKEN is required")?;
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-_".contains(&b))
    {
        return Err("invalid TG_BOT_TOKEN".into());
    }
    let admins = setting("TG_ADMIN_IDS")
        .ok_or("TG_ADMIN_IDS is required")?
        .split(',')
        .map(|v| v.trim().parse::<i64>())
        .collect::<Result<Vec<_>, _>>()?;
    if admins.iter().any(|id| *id <= 0) {
        return Err("invalid TG_ADMIN_IDS".into());
    }
    let http = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(40)))
        .build()
        .into();
    let telegram = Telegram {
        http,
        endpoint: format!("https://api.telegram.org/bot{token}"),
    };
    Ok((telegram, admins))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args_os().skip(1);
    let usage = "usage: ifocus reports ARCHIVE_DIRECTORY | agent DATABASE_DIRECTORY | track DATABASE_DIRECTORY [--activity] | recording DATABASE_DIRECTORY off|apps|activity | detect presence IMAGE | detect chin IMAGE [COMPILED_MODEL] | session DATABASE_DIRECTORY sites|presence|camera-presence|both | gestures COMPILED_MODEL | share DATABASE [--url URL] [--screen PNG] [--video MP4] [--audio MP3] | helper-status";
    let mode = args.next().ok_or(usage)?;
    #[cfg(target_os = "macos")]
    if mode == "detect" {
        return detect::run(args);
    }
    if mode == "helper-status" {
        if args.next().is_some() {
            return Err(usage.into());
        }
        ifocus_helper::check()?;
        println!("ifocusd ready");
        return Ok(());
    }
    let archive = PathBuf::from(args.next().ok_or(usage)?);
    #[cfg(target_os = "macos")]
    if mode == "share" {
        return Ok(sharing::run(&archive, args)?);
    }
    let option = args.next();
    if args.next().is_some() {
        return Err(usage.into());
    }
    if mode == "report-day" {
        let date = option
            .as_deref()
            .and_then(|s| s.to_str())
            .ok_or("usage: ifocus report-day DATABASE_DIRECTORY YYYY-MM-DD")?;
        let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
        let now = Local::now();
        let shift = (now.date_naive() - date).num_days();
        if shift <= 0 {
            return Err("choose a completed local calendar day".into());
        }
        let report = History::load(&archive)?.report(now, ifocus::Period::Day, shift)?;
        println!(
            "{}",
            json!({"date":date, "application_millis":report.apps, "domain_millis":report.sites})
        );
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if mode == "recording" {
        let choice = option.as_deref().and_then(|s| s.to_str()).ok_or(usage)?;
        recording::set(&recording::preference_file()?, &archive, choice)?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if mode == "track" {
        let activity = match option.as_deref().and_then(|s| s.to_str()) {
            None if option.is_none() => false,
            Some("--activity") => true,
            _ => return Err(usage.into()),
        };
        let stop = workspace::stop_flag()?;
        workspace::track(&archive, activity, || {
            stop.load(std::sync::atomic::Ordering::Relaxed)
        })?;
        return Ok(());
    }
    if !(mode == "reports"
        || mode == "agent"
        || cfg!(target_os = "macos") && (mode == "session" || mode == "gestures"))
        || (mode != "session" && option.is_some())
    {
        return Err(usage.into());
    }
    let settings = load_settings()?;
    let setting = |name: &str| env::var(name).ok().or_else(|| settings.get(name).cloned());
    #[cfg(target_os = "macos")]
    if mode == "gestures" {
        return gesture::run(&archive, setting);
    }
    #[cfg(target_os = "macos")]
    if mode == "session" {
        let choice = option
            .as_deref()
            .and_then(|s| s.to_str())
            .ok_or("usage: ifocus session DATABASE sites|presence|camera-presence|both")?;
        return Ok(session::run(&archive, choice, setting)?);
    }
    let (telegram, admins) = bot_config(setting)?;
    let schedule = (mode == "agent").then(|| ifocus::PresenceSchedule::new(&archive, setting));
    #[cfg(target_os = "macos")]
    if let Some(schedule) = schedule {
        return run_agent(
            telegram,
            History::open_lazy(&archive),
            admins,
            archive.canonicalize()?,
            schedule,
        );
    }
    let mut history = History::load(&archive)?;
    let limits = (mode == "agent").then(restrictions::Restrictions::start);
    let ready_file = (mode == "agent").then(|| archive.join(".agent-ready"));
    telegram.serve(
        &mut history,
        &admins,
        limits.as_ref(),
        schedule.as_ref(),
        ready_file.as_deref(),
    )
}

#[cfg(target_os = "macos")]
fn run_agent(
    telegram: Telegram,
    mut history: History,
    admins: Vec<i64>,
    database: PathBuf,
    schedule: ifocus::PresenceSchedule,
) -> Result<(), Box<dyn Error>> {
    use recording::Mode;
    let preferences = recording::preference_file()?;
    let stop = workspace::stop_flag()?;
    let ready = database.join(".agent-ready");
    let bot_stop = stop.clone();
    let bot = thread::spawn(move || {
        if let Some(root) = history.archive_root()
            && let Err(err) = labels::recover(root)
        {
            eprintln!("Could not recover pending label: {err}");
        }
        let limits = restrictions::Restrictions::start();
        while !bot_stop.load(std::sync::atomic::Ordering::Relaxed) {
            if let Err(err) = telegram.serve(
                &mut history,
                &admins,
                Some(&limits),
                Some(&schedule),
                Some(&ready),
            ) {
                eprintln!("Telegram polling stopped: {err}");
            }
            let _ = std::fs::remove_file(&ready);
            thread::sleep(Duration::from_secs(30));
        }
    });
    let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed) || bot.is_finished();
    // AppKit dispatches foreground application changes on the main thread.
    while !stopped() {
        let mode = recording::read(&preferences, &database);
        if mode != Mode::Off
            && let Err(err) = workspace::track(&database, mode == Mode::Activity, || {
                stopped() || recording::read(&preferences, &database) != mode
            })
        {
            eprintln!("Local recording unavailable: {err}");
        }
        if !stopped() {
            thread::sleep(Duration::from_secs(1));
        }
    }
    if bot.is_finished() {
        bot.join()
            .map_err(|_| "Telegram worker stopped unexpectedly")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn capture_request(listener: &TcpListener) -> (String, Vec<u8>) {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        let mut body = Vec::new();
        if headers
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let size = usize::from_str_radix(line.trim(), 16).unwrap();
                if size == 0 {
                    break;
                }
                let mut chunk = vec![0; size];
                reader.read_exact(&mut chunk).unwrap();
                body.extend(chunk);
                let mut crlf = [0; 2];
                reader.read_exact(&mut crlf).unwrap();
            }
        } else {
            let length = headers
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse()
                .unwrap();
            body.resize(length, 0);
            reader.read_exact(&mut body).unwrap();
        }
        let reply = r#"{"ok":true,"result":{}}"#;
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
        (headers, body)
    }

    type CapturedRequest = (String, Vec<u8>);

    pub(super) fn capture_requests(
        count: usize,
    ) -> (Telegram, thread::JoinHandle<Vec<CapturedRequest>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/botTEST", listener.local_addr().unwrap());
        let server =
            thread::spawn(move || (0..count).map(|_| capture_request(&listener)).collect());
        (
            Telegram {
                http: ureq::agent(),
                endpoint,
            },
            server,
        )
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selected_gesture_reaches_telegram_and_relabeling_updates_the_training_pair() {
        let db = tempfile::tempdir().unwrap();
        let (bot, http) = capture_requests(1);
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/pinch.jpg");
        let output = db.path().join("selected.jpg");
        ifocus_vision::training_jpeg(&source, &output).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        let frame = ifocus_vision::ChinDetector::default()
            .analyze(&output, None)
            .unwrap();
        let score = frame.pinch.unwrap().score;
        let submit = || {
            labels::submit(
                db.path(),
                &bot,
                &[42],
                &bytes,
                score,
                json!({}),
                "model-alert",
            )
        };
        submit().unwrap();
        let (headers, body) = http.join().unwrap().pop().unwrap();
        assert!(headers.starts_with("POST /botTEST/sendRichMessage"));
        assert!(body.windows(bytes.len()).any(|p| p == bytes));
        let dataset = db.path().join("face-touch");
        let record = std::fs::read_dir(&dataset)
            .unwrap()
            .flatten()
            .map(|f| f.path())
            .find(|p| p.extension().is_some_and(|ext| ext == "json"))
            .unwrap();
        let id = record.file_stem().unwrap().to_str().unwrap();
        let wire = String::from_utf8_lossy(&body);
        for label in ["watch", "ignore"] {
            assert!(wire.contains(&format!("face-touch-label|{id}:{label}")));
        }
        submit().unwrap(); // The server is closed. A second request would fail.
        let click = |user| json!({"callback_query":{"id":"q","from":{"id":user},"data":format!("\u{c}face-touch-label|{id}:watch"),"message":{"message_id":1,"chat":{"id":42},"photo":[{"file_id":"test"}]}}});
        assert!(
            labels::handle(db.path(), &[42], &click(99))
                .unwrap()
                .is_empty()
        );
        let calls = labels::handle(db.path(), &[42], &click(42)).unwrap();
        assert_eq!(calls[0].method, "answerCallbackQuery");
        let event = std::fs::read(&record).unwrap();
        let metadata: Value = serde_json::from_slice(&event).unwrap();
        assert_eq!(metadata["label"], "watch");
        assert_eq!(
            std::fs::read(dataset.join(metadata["image_file"].as_str().unwrap())).unwrap(),
            bytes
        );
        assert_eq!(
            std::fs::read(dataset.join("images").join(format!("{id}.json"))).unwrap(),
            event
        );
    }

    #[test]
    fn sends_activity_chart_and_edit_fields_as_multipart() {
        let (telegram, server) = capture_requests(1);
        let message = json!({"blocks":[{"type":"photo","photo":{"type":"photo","media":"attach://activity.png"}}]});
        let png = b"\x89PNG\r\n\x1a\n";
        assert!(
            telegram
                .call(
                    "editMessageText",
                    &json!({"chat_id":42,"message_id":7,"rich_message":message}),
                    Some(png)
                )
                .is_ok()
        );
        let (headers, body) = server.join().unwrap().pop().unwrap();
        assert!(headers.starts_with("POST /botTEST/editMessageText "));
        assert!(headers.contains("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        for field in [
            "name=\"chat_id\"\r\n\r\n42",
            "name=\"message_id\"\r\n\r\n7",
            "name=\"rich_message\"",
            "name=\"activity.png\"; filename=\"activity.png\"",
            "image/png",
            &message.to_string(),
        ] {
            assert!(text.contains(field), "{field}");
        }
        assert!(body.windows(png.len()).any(|window| window == png));
    }

    #[test]
    fn long_poll_checks_group_command_target_and_acknowledges_all_updates() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/botTEST", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut received = Vec::new();
            let batch = json!([
                {"update_id":15,"message":{"from":{"id":12},"chat":{"id":12},"text":"/stats"}},
                {"update_id":16,"message":{"from":{"id":42},"chat":{"id":42},"text":"/daily"}},
                {"update_id":17,"message":{"from":{"id":42},"chat":{"id":-77},"text":"/presence_off@OtherMacBot"}},
                {"update_id":18,"message":{"from":{"id":42},"chat":{"id":-77},"text":"/web@thisMacBot"}}
            ]);
            for response in [
                json!({"ok":true,"result":batch}),
                json!({"ok":true,"result":{}}),
                json!({"ok":true,"result":{"username":"ThisMacBot"}}),
                json!({"ok":true,"result":{}}),
                json!({"ok":false,"error_code":401}),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut first = String::new();
                reader.read_line(&mut first).unwrap();

                let mut length = None;
                for line in (&mut reader).lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        length = Some(v.trim().parse::<usize>().unwrap())
                    }
                }
                let mut body = vec![0; length.unwrap()];
                reader.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                received.push((first, body));
                let status = if response["ok"] == true {
                    "200 OK"
                } else {
                    "401 Unauthorized"
                };
                let data = response.to_string();
                write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}", data.len()).unwrap();
            }
            received
        });
        let telegram = Telegram {
            http: ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into(),
            endpoint,
        };
        let temp = tempfile::tempdir().unwrap();
        let ready = temp.path().join("ready");
        let schedule = ifocus::PresenceSchedule::new(temp.path(), |_| None);
        let error = telegram
            .serve(
                &mut History::default(),
                &[42],
                None,
                Some(&schedule),
                Some(&ready),
            )
            .unwrap_err();
        assert!(error.to_string().contains("401"));
        let received = server.join().unwrap();
        for ((request, _), method) in received.iter().zip([
            "getUpdates",
            "sendRichMessage",
            "getMe",
            "sendRichMessage",
            "getUpdates",
        ]) {
            assert!(request.starts_with(&format!("POST /botTEST/{method} ")));
        }
        assert_eq!(received[0].1["offset"], 0);
        assert_eq!(received[0].1["timeout"], 0);
        assert_eq!(received[4].1["timeout"], 25);
        assert_eq!(
            std::fs::read_to_string(ready).unwrap().trim(),
            std::process::id().to_string()
        );
        assert_eq!(received[1].1["chat_id"], 42);
        assert!(received[1].1["rich_message"]["blocks"].is_array());
        assert_eq!(received[3].1["chat_id"], -77);
        assert_eq!(received[4].1["offset"], 19);
        assert!(!temp.path().join("presence-settings.json").exists());
    }
}

#[cfg(all(test, target_os = "macos"))]
mod live_report_tests {
    use super::*;
    use chrono::TimeZone;
    use std::{fs, io::Write};
    #[test]
    fn refresh_replaces_counters_and_activity_while_preserving_domain_history() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for path in [
            "2026-11-12T12",
            "dom/2026-11-12T12",
            "activity/2026-11-12T12",
            "apps",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        let app = root.join("2026-11-12T12/test.Editor.sdb");
        fs::write(&app, "1000").unwrap();
        fs::write(root.join("dom/2026-11-12T12/example.org.sdb"), "100").unwrap();
        let mut h = History::load(root).unwrap();
        let now = Local.with_ymd_and_hms(2026, 11, 12, 12, 20, 0).unwrap();
        for v in [3000, 4000] {
            let mut f = tempfile::NamedTempFile::new_in(app.parent().unwrap()).unwrap();
            write!(f, "{v}").unwrap();
            f.persist(&app).unwrap();
            fs::write(
                root.join("activity/2026-11-12T12/05.sdb"),
                r#"{"both_seconds":2}"#,
            )
            .unwrap();
            fs::write(
                root.join("apps/test.Editor.sdb"),
                r#"{"bundle_id":"test.Editor","name":"Editor"}"#,
            )
            .unwrap();
            h.refresh().unwrap();
            let report = h.report(now, ifocus::Period::Hour, 0).unwrap();
            assert_eq!(report.apps[0].1, v);
            assert_eq!(report.sites[0].1, 100);
            let update = json!({"message":{"chat":{"id":1},"from":{"id":1},"text":"/activity"}});
            assert!(
                ifocus::handle(&h, &[1], now, &update).unwrap()[0]
                    .chart_png
                    .is_some()
            );
        }
        fs::remove_file(&app).unwrap();
        h.refresh().unwrap();
        assert!(
            h.report(now, ifocus::Period::Hour, 0)
                .unwrap()
                .apps
                .is_empty()
        );
    }
}
