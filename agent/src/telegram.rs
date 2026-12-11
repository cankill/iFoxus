use crate::{History, Period, Report};
use chrono::{DateTime, Local};
use serde_json::{Value, json};
use std::io;

pub struct ApiCall {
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
fn row(name: &str, value: &str, header: bool) -> Value {
    let cell = |text: &str, align: &str| {
        let mut cell = json!({"text":text,"align":align,"valign":"middle"});
        if header {
            cell["is_header"] = true.into()
        }
        cell
    };
    json!([cell(name, "left"), cell(value, "right")])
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

#[derive(Clone, Copy)]
struct Query {
    period: Period,
    shift: i64,
    sites: bool,
}

impl Query {
    fn command(name: &str) -> Option<Self> {
        let period = match name {
            "hourly" | "stats" | "sites" => Period::Hour,
            "daily" => Period::Day,
            "weekly" => Period::Week,
            _ => return None,
        };
        Some(Self {
            period,
            sites: name == "sites",
            shift: 0,
        })
    }

    fn callback(data: &str) -> Option<Self> {
        let (action, payload) = data.split_once('|').unwrap_or((data, ""));
        if let Some(hub) = action.strip_prefix("hub-") {
            return Self::command(hub).filter(|_| hub != "stats");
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

pub fn handle(
    history: &History,
    admins: &[i64],
    now: DateTime<Local>,
    update: &Value,
) -> io::Result<Vec<ApiCall>> {
    let mut calls = Vec::new();
    let (message, query, edit) = if let Some(callback) = update.get("callback_query") {
        if !callback["from"]["id"]
            .as_i64()
            .is_some_and(|id| admins.contains(&id))
        {
            return Ok(calls);
        }
        if let Some(id) = callback["id"].as_str() {
            calls.push(ApiCall {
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
        (&callback["message"], Query::callback(data), true)
    } else {
        let msg = &update["message"];
        if !msg["from"]["id"]
            .as_i64()
            .is_some_and(|id| admins.contains(&id))
        {
            return Ok(calls);
        }
        let Some(text) = msg["text"]
            .as_str()
            .and_then(|s| s.trim().strip_prefix('/'))
        else {
            return Ok(calls);
        };
        let (command, argument) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let name = command.split('@').next().unwrap_or("").to_lowercase();
        if name == "info" {
            if let Some(chat) = msg["chat"]["id"].as_i64() {
                calls.push(ApiCall {
                    method: "sendRichMessage",
                    body: json!({"chat_id":chat,"rich_message":app_info(history,argument.trim())}),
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
    let report = match history.report_for(now, q.period, q.shift, q.sites) {
        Ok(report) => report,
        Err(err) if edit && err.kind() == io::ErrorKind::InvalidInput => return Ok(calls),
        Err(err) => return Err(err),
    };
    let mut body = json!({"chat_id":chat,"rich_message":render(report,q.period,q.sites)});
    let method = if edit {
        let Some(id) = message["message_id"].as_i64() else {
            return Ok(calls);
        };
        body["message_id"] = id.into();
        "editMessageText"
    } else {
        "sendRichMessage"
    };
    calls.push(ApiCall { method, body });
    Ok(calls)
}
