mod presence;
mod schedule;
use crate::{History, Period, Report};
use chrono::{DateTime, Local};
pub use schedule::PresenceSchedule;
use serde_json::{Value, json};
use std::io;

pub struct ApiCall {
    pub chart_png: Option<Vec<u8>>,
    pub method: &'static str,
    pub body: Value,
}

fn duration(ms: u128) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let mut parts = Vec::new();
    let hours = ms / 3_600_000;
    let minutes = (ms / 60_000) % 60;
    if hours > 0 {
        parts.push(format!("{hours}h"))
    }
    if hours > 0 || minutes > 0 {
        parts.push(format!("{minutes}m"))
    }
    let seconds = (ms / 1000) % 60;
    let fraction = ms % 1000;
    parts.push(if fraction == 0 {
        format!("{seconds}s")
    } else {
        format!(
            "{seconds}.{}s",
            format!("{fraction:03}").trim_end_matches('0')
        )
    });
    parts.join("\u{a0}")
}

fn button(text: &str, action: &str) -> Value {
    json!({"text":text,"style":"link","callback_data":format!("\u{c}{action}")})
}
fn buttons(values: Vec<Value>) -> Value {
    json!({"type":"buttons","align":"center","buttons":values})
}
fn cell(text: &str, align: &str, header: bool) -> Value {
    let mut cell = json!({"text":text,"align":align,"valign":"middle"});
    if header {
        cell["is_header"] = true.into()
    }
    cell
}
fn row(name: &str, value: &str, header: bool) -> Value {
    json!([cell(name, "left", header), cell(value, "right", header)])
}
fn table(title: &str, items: &[(String, u64)]) -> Value {
    let mut cells = vec![row(title, "Time", true)];
    for (name, ms) in items {
        cells.push(row(name, &duration((*ms).into()), false))
    }
    let total = items.iter().map(|x| u128::from(x.1)).sum();
    cells.push(row("Total", &duration(total), true));
    json!({"type":"table","is_compact":true,"cells":cells})
}
fn render(report: Report, period: Period, sites_only: bool) -> Value {
    let mut blocks = Vec::new();
    if !sites_only {
        blocks.push(buttons(vec![
            button("Hour", "hub-hourly"),
            button("Day", "hub-daily"),
            button("Week", "hub-weekly"),
        ]));
    }
    let title = if sites_only {
        report.title.replacen("Hour:", "Sites:", 1)
    } else {
        report.title
    };
    blocks.push(json!({"type":"heading","size":6,"text":title}));
    if !sites_only && !report.apps.is_empty() {
        blocks.push(table("App", &report.apps))
    }
    if !report.sites.is_empty() {
        blocks.push(table("Site", &report.sites))
    }
    if (sites_only || report.apps.is_empty()) && report.sites.is_empty() {
        blocks.push(json!({"type":"paragraph","text":"No Statistics"}))
    }
    let prefix = if sites_only {
        "sites"
    } else {
        match period {
            Period::Hour => "stat",
            Period::Day => "day",
            Period::Week => "week",
        }
    };
    let mut nav = Vec::new();
    if let Some(n) = report.older {
        nav.push(button("‹", &format!("{prefix}-prev|{n}")))
    }
    if let Some(n) = report.newer {
        nav.push(button("›", &format!("{prefix}-next|{n}")))
    }
    if !nav.is_empty() {
        blocks.push(buttons(nav))
    }
    json!({"blocks":blocks})
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Usage,
    Sites,
    Activity,
    Presence,
    PresenceSettings,
    WebMenu,
    MediaMenu,
    Url,
    Video,
    Screen,
    Audio,
    PresenceCheck,
}

#[derive(Clone, Copy)]
struct Query {
    period: Period,
    shift: i64,
    kind: Kind,
}

impl Query {
    fn command(name: &str) -> Option<Self> {
        let period = match name {
            "hourly" | "stats" | "sites" | "activity" | "web" | "media" | "url" | "video"
            | "photo" | "screen" | "record" | "presence" => Period::Hour,
            "daily" | "presence_status" => Period::Day,
            "weekly" => Period::Week,
            _ => return None,
        };
        Some(Self {
            period,
            kind: match name {
                "web" => Kind::WebMenu,
                "media" => Kind::MediaMenu,
                "url" => Kind::Url,
                "photo" | "video" => Kind::Video,
                "screen" => Kind::Screen,
                "record" => Kind::Audio,
                "presence" => Kind::PresenceCheck,
                "sites" => Kind::Sites,
                "presence_status" => Kind::PresenceSettings,
                "activity" => Kind::Activity,
                _ => Kind::Usage,
            },
            shift: 0,
        })
    }

    fn callback(data: &str) -> Option<Self> {
        let (action, payload) = data.split_once('|').unwrap_or((data, ""));
        if matches!(action, "hub-presence-settings" | "presence-status") {
            return Self::command("presence_status");
        }
        if action == "presence-check" {
            return Self::command("presence");
        }
        let presence = action.starts_with("presence-report-");
        if let Some(suffix) = action
            .strip_prefix("presence-report-")
            .or_else(|| action.strip_prefix("activity-"))
        {
            let (period, shift) = match suffix {
                "hourly" if !presence => (Period::Hour, 0),
                "day" if presence => (Period::Day, 0),
                "week" if presence => (Period::Week, 0),
                "daily" if !presence => (Period::Day, 0),
                "weekly" if !presence => (Period::Week, 0),
                "prev" | "next" => {
                    let (period, shift) = payload.split_once(':')?;
                    (
                        match period {
                            "0" if !presence => Period::Hour,
                            "1" => Period::Day,
                            "2" => Period::Week,
                            _ => return None,
                        },
                        shift.parse::<i64>().ok().filter(|s| *s >= 0)?,
                    )
                }
                _ => return None,
            };
            return Some(Self {
                period,
                shift,
                kind: if presence {
                    Kind::Presence
                } else {
                    Kind::Activity
                },
            });
        }
        if let Some(hub) = action.strip_prefix("hub-") {
            return Self::command(hub).filter(|_| {
                matches!(
                    hub,
                    "hourly"
                        | "daily"
                        | "weekly"
                        | "sites"
                        | "url"
                        | "video"
                        | "photo"
                        | "record"
                        | "screen"
                        | "presence"
                )
            });
        }
        let (prefix, direction) = action.split_once('-')?;
        if !matches!(direction, "prev" | "next") {
            return None;
        }
        let mut query = Self::command(match prefix {
            "stat" => "hourly",
            "day" => "daily",
            "week" => "weekly",
            "sites" => "sites",
            _ => return None,
        })?;
        query.shift = payload.parse::<i64>().unwrap_or(0).max(0);
        Some(query)
    }
}

fn menu(title: &str, actions: &[(&str, &str)]) -> Value {
    let keys = actions
        .iter()
        .map(|(label, action)| button(label, action))
        .collect();
    json!({"blocks":[{"type":"heading","size":6,"text":title},buttons(keys)]})
}

fn notice(title: &str, text: &str) -> Value {
    json!({"blocks":[{"type":"heading","size":6,"text":title},{"type":"paragraph","text":text}]})
}

fn app_info(history: &History, name: &str) -> Value {
    use crate::history::display_name;
    use std::fmt::Write;
    let (title, kind, text) = if name.is_empty() {
        (
            "Usage",
            "paragraph",
            "/info <app name from /stats>".to_owned(),
        )
    } else {
        let mut text = String::new();
        for info in history.matching_apps(name) {
            if !text.is_empty() {
                text.push('\n');
            }
            writeln!(&mut text, "{}", display_name(&info.bundle_id)).unwrap();
            writeln!(&mut text, "  bundle: {}", info.bundle_id).unwrap();
            for (label, value) in [
                ("name:", &info.name),
                ("ver:", &info.version),
                ("path:", &info.path),
            ] {
                if !value.is_empty() {
                    writeln!(&mut text, "  {label:<7} {value}").unwrap();
                }
            }
        }
        if text.is_empty() {
            text = format!("No info for {name:?} yet (tracked apps only).");
        }
        ("Application info", "pre", text)
    };
    json!({"blocks":[{"type":"heading","size":6,"text":title},{"type":kind,"text":text}]})
}

pub fn authorized(admins: &[i64], update: &Value) -> bool {
    let source = update.get("callback_query").unwrap_or(&update["message"]);
    source["from"]["id"]
        .as_i64()
        .is_some_and(|id| admins.contains(&id))
}

pub fn handle(
    history: &History,
    admins: &[i64],
    now: DateTime<Local>,
    update: &Value,
) -> io::Result<Vec<ApiCall>> {
    dispatch(|| Ok(history), admins, now, update)
}

/// Refresh archived counters once per polling batch, only for commands that read them.
pub fn handle_current(
    history: &mut History,
    refreshed: &mut Option<bool>,
    admins: &[i64],
    now: DateTime<Local>,
    update: &Value,
) -> io::Result<Vec<ApiCall>> {
    dispatch(
        || {
            if *refreshed == Some(false) {
                return Err(io::Error::other("archive unavailable"));
            }
            if refreshed.is_none() {
                let status = history.refresh();
                *refreshed = Some(status.is_ok());
                status?;
            }
            Ok(history)
        },
        admins,
        now,
        update,
    )
}

fn dispatch<'a>(
    history: impl FnOnce() -> io::Result<&'a History>,
    admins: &[i64],
    now: DateTime<Local>,
    update: &Value,
) -> io::Result<Vec<ApiCall>> {
    let mut calls = Vec::new();
    if !authorized(admins, update) {
        return Ok(calls);
    }
    let (message, query, edit) = if let Some(callback) = update.get("callback_query") {
        if let Some(id) = callback["id"].as_str() {
            calls.push(ApiCall {
                chart_png: None,
                method: "answerCallbackQuery",
                body: json!({"callback_query_id":id}),
            });
        }
        let Some(data) = callback["data"]
            .as_str()
            .and_then(|s| s.strip_prefix('\u{c}'))
        else {
            return Ok(calls);
        };
        let query = Query::callback(data);
        if query.is_none()
            && matches!(
                data.split('|').next(),
                Some(
                    "activity-next"
                        | "activity-prev"
                        | "presence-report-prev"
                        | "presence-report-next"
                )
            )
            && let Some(ack) = calls.first_mut()
        {
            ack.body["text"] = json!(if data.starts_with("presence-") {
                "Invalid presence period"
            } else {
                "Invalid activity period"
            });
        }
        (&callback["message"], query, true)
    } else {
        let msg = &update["message"];
        let Some(text) = msg["text"]
            .as_str()
            .and_then(|s| s.trim().strip_prefix('/'))
        else {
            return Ok(calls);
        };
        let (command, argument) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let name = command.split('@').next().unwrap_or("").to_lowercase();
        if matches!(name.as_str(), "info" | "chin") {
            if let Some(chat) = msg["chat"]["id"].as_i64() {
                let rich_message = if name == "chin" {
                    let text = history()?
                        .chin_summary()
                        .unwrap_or_else(|_| "Storage unavailable.".to_owned());
                    json!({"blocks":[{"type":"heading","size":6,"text":"Chin-pinch statistics"},{"type":"paragraph","text":text}]})
                } else {
                    app_info(history()?, argument.trim())
                };
                calls.push(ApiCall {
                    chart_png: None,
                    method: "sendRichMessage",
                    body: json!({"chat_id":chat,"rich_message":rich_message}),
                });
            }
            return Ok(calls);
        }
        (msg, Query::command(&name), false)
    };
    let Some(chat) = message["chat"]["id"].as_i64() else {
        return Ok(calls);
    };
    let Some(q) = query else { return Ok(calls) };
    let result = match q.kind {
        Kind::PresenceSettings => Ok((schedule::archived(history()?.archive_root(), now), None)),
        Kind::Presence => {
            presence::render(history()?.activity.presence_days(), now, q.period, q.shift)
                .map(|m| (m, None))
        }
        Kind::Activity => history()?
            .activity
            .report(now, q.period, q.shift)
            .and_then(render_activity),
        Kind::Sites | Kind::Usage => {
            let sites = q.kind == Kind::Sites;
            history()?
                .report_for(now, q.period, q.shift, sites)
                .map(|r| (render(r, q.period, sites), None))
        }
        Kind::WebMenu => Ok((
            menu("Web", &[("URL", "hub-url"), ("Sites", "hub-sites")]),
            None,
        )),
        Kind::MediaMenu => Ok((
            menu(
                "Media",
                &[
                    ("Video", "hub-video"),
                    ("Screen", "hub-screen"),
                    ("Audio", "hub-record"),
                    ("Presence", "hub-presence"),
                    ("Presence settings", "hub-presence-settings"),
                ],
            ),
            None,
        )),
        Kind::Url => Ok((
            notice(
                "Browser URL unavailable",
                "Full tab URLs are unavailable. Use /sites for recorded domain time.",
            ),
            None,
        )),
        Kind::PresenceCheck => {
            let observation = history().ok().and_then(|h| h.activity.latest_presence(now));
            let text=match observation {
                Some((at,kind))=>{
                    let state=match kind {1=>"Presence detected",2=>"No person detected",_=>"Unavailable"};
                    format!("Last recorded observation: {state} at {}. Use /presence_status for reports.", at.format("%Y-%m-%d %H:%M:%S %:z"))
                }
                None=>"No recorded presence observation is available. Use /presence_status for the schedule and reports.".into()
            };
            Ok((notice("Presence", &text), None))
        }
        Kind::Video | Kind::Screen | Kind::Audio => Ok((
            notice(
                "Media unavailable",
                "Live media capture is unavailable in this version of iFocus.",
            ),
            None,
        )),
    };
    let (rich_message, chart_png) = match result {
        Ok(result) => result,
        Err(err) if edit && err.kind() == io::ErrorKind::InvalidInput => return Ok(calls),
        Err(err) => return Err(err),
    };
    let mut body = json!({"chat_id":chat,"rich_message":rich_message});
    let method = if edit {
        let Some(id) = message["message_id"].as_i64() else {
            return Ok(calls);
        };
        body["message_id"] = id.into();
        "editMessageText"
    } else {
        "sendRichMessage"
    };
    calls.push(ApiCall {
        method,
        body,
        chart_png,
    });
    Ok(calls)
}

fn activity_duration(mut seconds: u64) -> String {
    let mut parts = Vec::new();
    for (size, unit) in [
        (86400, "day"),
        (3600, "hour"),
        (60, "minute"),
        (1, "second"),
    ] {
        let count = seconds / size;
        if count > 0 {
            parts.push(format!(
                "{count} {unit}{}",
                if count == 1 { "" } else { "s" }
            ));
        }
        seconds %= size;
    }
    parts.join(", ")
}

fn render_activity(report: crate::activity::Summary) -> io::Result<(Value, Option<Vec<u8>>)> {
    let (label, id) = match report.period {
        Period::Hour => ("Hour", 0),
        Period::Day => ("Day", 1),
        Period::Week => ("Week", 2),
    };
    let mut blocks = vec![buttons(vec![
        button("Hour", "activity-hourly"),
        button("Day", "activity-daily"),
        button("Week", "activity-weekly"),
    ])];
    let total = report.buckets.iter().map(|b| b.total()).sum::<u64>();
    let png = if total == 0 && report.presence.is_empty() {
        blocks.push(json!({"type":"heading","size":6,"text":format!("{label}: {}",report.title)}));
        blocks.push(json!({"type":"paragraph","text":"No Activity"}));
        None
    } else {
        let bold = |s: &str| json!({"type":"bold","text":s});
        let mut caption = vec![json!(format!("{label}: ")), bold(&report.title)];
        if report.samples == 0 {
            if total == 0 {
                caption.push(json!("\nNo Activity"));
            } else {
                let rate = if report.peak == 0 {
                    0.
                } else {
                    total as f64 * 100. / report.peak as f64
                };
                caption.extend([
                    json!("\nActivity: "),
                    bold(&activity_duration(total)),
                    json!("\nEfficiency: "),
                    bold(&crate::activity_chart::percent(rate)),
                    json!(" of record"),
                ]);
            }
        }
        blocks.push(json!({"type":"photo","photo":{"type":"photo","media":"attach://activity.png"},"caption":{"text":caption}}));
        Some(crate::activity_chart::png(&report)?)
    };
    let mut nav = Vec::new();
    for (shift, arrow, action) in [(report.older, "‹", "prev"), (report.newer, "›", "next")] {
        if let Some(shift) = shift {
            nav.push(button(arrow, &format!("activity-{action}|{id}:{shift}")));
        }
    }
    if !nav.is_empty() {
        blocks.push(buttons(nav));
    }
    Ok((json!({"blocks":blocks}), png))
}
