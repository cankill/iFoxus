use super::{ApiCall, authorized, button, buttons, notice};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, Timelike};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Settings {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ifocus_update_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ifocus_update_at: Option<i64>,
    policy: Policy,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Policy {
    enabled: bool,
    mode: String,
    #[serde(default)]
    start_minute: u32,
    #[serde(default)]
    end_minute: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<DateTime<chrono::FixedOffset>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    work_days: Option<Vec<u32>>,
}

impl Policy {
    fn window(&self, now: DateTime<Local>) -> Option<(String, bool)> {
        let mut days = self.work_days.clone().unwrap_or_default();
        days.sort_unstable();
        days.dedup();
        if days.iter().any(|&day| day > 6) {
            return None;
        }
        let mut weekday = now.weekday().num_days_from_sunday();
        let (schedule, in_time) = match self.mode.as_str() {
            "always" => ("Always".into(), true),
            "until" => {
                let until = self.until?;
                (
                    format!("Until {}", until.format("%d.%m %H:%M")),
                    now < until,
                )
            }
            "daily" if self.start_minute < 1440 && self.end_minute <= 1440 => {
                let (start, end) = (self.start_minute, self.end_minute);
                let minute = now.hour() * 60 + now.minute();
                let active = if start > end {
                    if minute < end {
                        weekday = (weekday + 6) % 7;
                    }
                    minute >= start || minute < end
                } else {
                    start == end || (start..end).contains(&minute)
                };
                let clock = |v| format!("{:02}:{:02}", v / 60, v % 60);
                (format!("{} - {}", clock(start), clock(end)), active)
            }
            _ => return None,
        };
        let active = self.enabled && in_time && (days.is_empty() || days.contains(&weekday));
        Some((schedule, active))
    }
    fn describe(&self, now: DateTime<Local>) -> Option<String> {
        let (schedule, active) = self.window(now)?;
        let mut days = self.work_days.clone().unwrap_or_default();
        days.sort_unstable();
        days.dedup();
        let names = days
            .iter()
            .map(|i| DAYS.get(*i as usize).copied())
            .collect::<Option<Vec<_>>>()?;
        let days = if names.is_empty() {
            "Every day".into()
        } else {
            names.join(", ")
        };
        let enabled = if self.enabled { "On" } else { "Off" };
        let active = if active { "Yes" } else { "No" };
        Some(format!(
            "Saved setting: {enabled}\nScheduled now: {active}\nSchedule: {schedule}\nDays: {days}"
        ))
    }
}

const FILE_NAME: &str = "presence-settings.json";
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

fn read_settings(path: &Path, now: DateTime<Local>) -> io::Result<Settings> {
    let file = regular_file(path, false)?;
    let mut bytes = Vec::new();
    file.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err(io::Error::other("settings file too large"));
    }
    let raw: Value = serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if raw.get("version").is_some_and(|version| version != 1) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported presence settings version",
        ));
    }
    let stored: Settings =
        serde_json::from_value(raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if stored.policy.describe(now).is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid presence policy",
        ));
    }
    Ok(stored)
}

fn regular_file(path: &Path, create_lock: bool) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(create_lock).create(create_lock);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    Ok(file)
}

fn settings_message(mut text: String, writable: bool) -> Value {
    let mut keys = vec![];
    if writable {
        text.push_str("\n\nSet: /presence_on [HH:MM | 1d10h30s | HH:MM-HH:MM] [Mon,Tue,Fri]\nLive camera monitoring is unavailable in this build.");
        keys.extend([
            button("Enable", "presence-enable"),
            button("Disable", "presence-disable"),
            button("Check now", "presence-check"),
        ]);
    }
    keys.extend([
        button("Today", "presence-report-day"),
        button("Week", "presence-report-week"),
    ]);
    json!({"blocks":[{"type":"heading","size":6,"text":"Presence settings"},{"type":"paragraph","text":text},buttons(keys)]})
}

pub(super) fn archived(root: Option<&Path>, now: DateTime<Local>) -> Value {
    let text = root
        .ok_or_else(|| io::Error::other("no archive"))
        .and_then(|root| read_settings(&root.join(FILE_NAME), now))
        .map(|stored| stored.policy.describe(now).unwrap_or_default())
        .unwrap_or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                "No saved presence schedule.".into()
            } else {
                "Saved presence schedule unavailable.".into()
            }
        });
    settings_message(text, false)
}

fn clock(token: &str) -> Option<u32> {
    let (h, m) = token.split_once(':')?;
    let component = |s: &str| {
        (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (h, m) = (component(h)?, component(m)?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

fn duration(token: &str) -> Result<Option<i64>, String> {
    let value = token.to_ascii_lowercase();
    let mut remaining = value.as_str();
    let mut parts = vec![];
    for (unit, seconds) in [('d', 86400), ('h', 3600), ('m', 60), ('s', 1)] {
        let digits = remaining.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && remaining[digits..].starts_with(unit) {
            parts.push((&remaining[..digits], seconds));
            remaining = &remaining[digits + 1..];
        }
    }
    if !remaining.is_empty() || parts.is_empty() {
        return Ok(None);
    }
    let total = parts
        .into_iter()
        .try_fold(0i64, |total, (digits, unit)| {
            total.checked_add(digits.parse::<i64>().ok()?.checked_mul(unit)?)
        })
        .filter(|v| *v <= i64::MAX / 1_000_000_000)
        .ok_or_else(|| format!("presence duration {token:?} is too large"))?;
    if total == 0 {
        return Err("presence duration must be greater than zero".into());
    }
    Ok(Some(total))
}

// Match time.Date in the Go baseline, including gaps and repeated local hours.
fn local_clock(date: NaiveDate, minute: u32) -> Option<DateTime<Local>> {
    let wall = date.and_hms_opt(minute / 60, minute % 60, 0)?.and_utc();
    let offset = |at: DateTime<chrono::Utc>| {
        chrono::TimeDelta::seconds(i64::from(
            at.with_timezone(&Local).offset().local_minus_utc(),
        ))
    };
    let guess = wall.checked_sub_signed(offset(wall))?;
    Some(
        wall.checked_sub_signed(offset(guess))?
            .with_timezone(&Local),
    )
}

impl Policy {
    fn enable(&mut self, expression: &str, now: DateTime<Local>) -> Result<(), String> {
        self.enabled = true;
        if expression.trim().is_empty() {
            *self = Self {
                enabled: true,
                mode: "always".into(),
                start_minute: 0,
                end_minute: 0,
                until: None,
                work_days: None,
            };
            return Ok(());
        }
        if self.mode == "until" && self.until.is_some_and(|end| now >= end) {
            self.mode = "always".into();
            self.until = None;
        }
        let mut have_time = false;
        let mut have_days = false;
        for token in expression.split_whitespace() {
            if let Some(days) = token
                .split(',')
                .map(|s| {
                    DAYS.iter()
                        .position(|day| day.eq_ignore_ascii_case(s))
                        .map(|i| i as u32)
                })
                .collect::<Option<Vec<_>>>()
            {
                if have_days {
                    return Err("specify weekdays only once".into());
                }
                let mut days = days;
                days.sort_unstable();
                days.dedup();
                self.work_days = Some(days);
                have_days = true;
                continue;
            }
            let range = token
                .split_once('-')
                .and_then(|(a, b)| Some((clock(a)?, clock(b)?)));
            let time = clock(token);
            let seconds = duration(token)?;
            if range.is_none() && time.is_none() && seconds.is_none() {
                return Err(format!("invalid presence period {token:?}"));
            }
            if have_time {
                return Err("specify only one time or duration expression".into());
            }
            have_time = true;
            if let Some((a, b)) = range {
                self.mode = "daily".into();
                self.until = None;
                self.start_minute = a;
                self.end_minute = b;
            } else {
                let target = if let Some(minute) = time {
                    let first = local_clock(now.date_naive(), minute);
                    match first {
                        Some(t) if t <= now => t
                            .date_naive()
                            .checked_add_days(Days::new(1))
                            .and_then(|d| local_clock(d, t.hour() * 60 + t.minute())),
                        other => other,
                    }
                } else {
                    seconds
                        .and_then(chrono::TimeDelta::try_seconds)
                        .and_then(|d| now.checked_add_signed(d))
                };
                self.until = Some(target.ok_or("time out of range")?.fixed_offset());
                self.mode = "until".into();
            }
        }
        Ok(())
    }
}

pub struct PresenceSchedule {
    root: PathBuf,
    defaults: Policy,
}

impl PresenceSchedule {
    pub fn new(root: &Path, setting: impl Fn(&str) -> Option<String>) -> Self {
        let hour = |key, min, max, default| {
            setting(key)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|v| (min..=max).contains(v))
                .unwrap_or(default)
        };
        let days = setting("PRESENCE_WORK_DAYS")
            .and_then(|s| {
                s.split(',')
                    .map(|v| v.trim().parse::<u32>().ok().filter(|d| *d < 7))
                    .collect::<Option<Vec<_>>>()
            })
            .unwrap_or_else(|| vec![1, 2, 3, 4, 5]);
        Self {
            root: root.into(),
            defaults: Policy {
                enabled: setting("PRESENCE_ENABLED")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1"),
                mode: "daily".into(),
                start_minute: hour("PRESENCE_START_HOUR", 0, 23, 8) * 60,
                end_minute: hour("PRESENCE_END_HOUR", 1, 24, 18) * 60,
                until: None,
                work_days: Some(days),
            },
        }
    }

    /// Evaluate the operator's saved schedule for a locally started observation.
    pub fn active_at(&self, now: DateTime<Local>) -> io::Result<bool> {
        let policy = match read_settings(&self.root.join(FILE_NAME), now) {
            Ok(settings) => settings.policy,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                self.defaults.clone()
            }
            Err(e) => return Err(e),
        };
        Ok(policy.window(now).is_some_and(|(_, active)| active))
    }

    pub fn handle(
        &self,
        admins: &[i64],
        now: DateTime<Local>,
        update: &Value,
    ) -> Option<Vec<ApiCall>> {
        let callback = update.get("callback_query");
        let (message, name, arg) = if let Some(cb) = callback {
            let name = match cb["data"].as_str()?.strip_prefix('\u{c}')? {
                "presence-enable" => "presence_on",
                "presence-disable" => "presence_off",
                "presence-status" | "hub-presence-settings" => "presence_status",
                _ => return None,
            };
            (&cb["message"], name.to_owned(), "")
        } else {
            let msg = &update["message"];
            let text = msg["text"].as_str()?.trim().strip_prefix('/')?;
            let (name, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
            (
                msg,
                name.split('@').next()?.to_ascii_lowercase(),
                arg.trim(),
            )
        };
        if !matches!(
            name.as_str(),
            "presence_on" | "presence_off" | "presence_status"
        ) {
            return None;
        }
        if !authorized(admins, update) {
            return Some(vec![]);
        }
        let chat = message["chat"]["id"].as_i64()?;
        let mut calls = Vec::new();
        let mut body = json!({"chat_id":chat});
        let method = if let Some(cb) = callback {
            calls.push(ApiCall {
                method: "answerCallbackQuery",
                body: json!({"callback_query_id":cb["id"].as_str()?}),
                chart_png: None,
            });
            body["message_id"] = message["message_id"].as_i64()?.into();
            "editMessageText"
        } else {
            "sendRichMessage"
        };
        body["rich_message"] = self
            .apply(&name, arg, now, update["update_id"].as_i64())
            .unwrap_or_else(|_| {
                notice(
                    "Presence settings unavailable",
                    "Could not read or save the presence schedule.",
                )
            });
        calls.push(ApiCall {
            method,
            body,
            chart_png: None,
        });
        Some(calls)
    }

    fn apply(
        &self,
        name: &str,
        arg: &str,
        now: DateTime<Local>,
        update_id: Option<i64>,
    ) -> io::Result<Value> {
        let lock = regular_file(&self.root.join(".ifocus-presence.lock"), true)?;
        lock.lock()?;
        let path = self.root.join(FILE_NAME);
        let mut stored = match read_settings(&path, now) {
            Ok(settings) => settings,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                Settings {
                    version: 1,
                    policy: self.defaults.clone(),
                    ifocus_update_id: None,
                    ifocus_update_at: None,
                }
            }
            Err(e) => return Err(e),
        };
        // A poll batch may be redelivered after a crash. Telegram drops updates
        // after 24 hours and may choose a new ID sequence after a week of silence.
        let replay = update_id
            .zip(stored.ifocus_update_id)
            .is_some_and(|(incoming, last)| incoming <= last)
            && stored
                .ifocus_update_at
                .is_some_and(|at| now.timestamp().saturating_sub(at) <= 2 * 86400);
        let name = if replay { "presence_status" } else { name };
        let policy = &mut stored.policy;
        let expired =
            policy.enabled && policy.mode == "until" && policy.until.is_some_and(|end| now >= end);
        match name {
            "presence_on" => {
                if let Err(err) = policy.enable(arg, now) {
                    return Ok(notice(
                        "Invalid presence period",
                        &format!(
                            "{err}\nExamples: /presence_on 18:30 · /presence_on 1d10h30s · /presence_on 08:00-18:00 Mon,Tue,Fri"
                        ),
                    ));
                }
            }
            "presence_off" => policy.enabled = false,
            _ if expired => policy.enabled = false,
            _ => {}
        }
        let text = policy
            .describe(now)
            .ok_or_else(|| io::Error::other("invalid schedule"))?;
        if name != "presence_status" || expired {
            let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
            if name != "presence_status" {
                stored.ifocus_update_id = update_id;
                stored.ifocus_update_at = update_id.map(|_| now.timestamp());
            }
            serde_json::to_writer_pretty(&mut file, &stored)?;
            file.flush()?;
            file.as_file().sync_all()?;
            file.persist(path)?;
        }
        Ok(settings_message(text, true))
    }
}
