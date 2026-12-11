use super::{button, buttons, cell, duration, row};
use crate::{Period, activity::PresenceDay};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write, io};

fn table_time(seconds: u64) -> String {
    if seconds == 0 {
        "0s".into()
    } else {
        duration(u128::from(seconds) * 1000)
    }
}
fn compact(seconds: u64) -> String {
    table_time(seconds).replace('\u{a0}', " ")
}
fn percent(present: u64, away: u64) -> u64 {
    let known = present + away;
    (present * 100 + known / 2).checked_div(known).unwrap_or(0)
}
fn monday(date: NaiveDate) -> Option<NaiveDate> {
    date.checked_sub_days(Days::new(date.weekday().num_days_from_monday().into()))
}

pub(super) fn render(
    index: &BTreeMap<NaiveDate, PresenceDay>,
    now: DateTime<Local>,
    period: Period,
    shift: i64,
) -> io::Result<Value> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid presence period");
    let today = now.date_naive();
    let weekly = period == Period::Week;
    let width = if weekly { 7 } else { 1 };
    let base = if weekly {
        monday(today).ok_or_else(invalid)?
    } else {
        today
    };
    let offset = u64::try_from(shift)
        .ok()
        .and_then(|n| n.checked_mul(width))
        .ok_or_else(invalid)?;
    let start = base
        .checked_sub_days(Days::new(offset))
        .ok_or_else(invalid)?;
    let end = start
        .checked_add_days(Days::new(width - 1))
        .ok_or_else(invalid)?;
    let mut blocks = vec![buttons(vec![
        button("Day", "presence-report-day"),
        button("Week", "presence-report-week"),
    ])];
    let label = if weekly {
        format!("Week: {} - {}", start.format("%d.%m"), end.format("%d.%m"))
    } else {
        format!("Day: {}", start.format("%d.%m"))
    };
    blocks.push(json!({"type":"heading","size":6,"text":format!("Presence · {label}")}));
    let (mut present, mut away, mut unavailable, mut absences, mut longest) = (0, 0, 0, 0, 0);
    let mut rows = if weekly {
        vec![json!([
            cell("Day", "left", true),
            cell("Present", "right", true),
            cell("Away", "right", true)
        ])]
    } else {
        vec![row("Away", "Time", true)]
    };
    for (date, day) in index.range(start..=end) {
        present += day.present;
        away += day.away;
        unavailable += day.unavailable;
        absences += day.absences.len();
        longest = longest.max(day.absences.iter().map(|a| a.seconds).max().unwrap_or(0));
        if weekly && day.present + day.away + day.unavailable != 0 {
            rows.push(json!([
                cell(&date.format("%a %d.%m").to_string(), "left", false),
                cell(
                    &format!(
                        "{} · {}%",
                        table_time(day.present),
                        percent(day.present, day.away)
                    ),
                    "right",
                    false
                ),
                cell(&table_time(day.away), "right", false)
            ]));
        } else if !weekly {
            let time = |stamp| {
                DateTime::from_timestamp_nanos(stamp)
                    .with_timezone(&Local)
                    .format("%H:%M")
                    .to_string()
            };
            for a in &day.absences[day.absences.len().saturating_sub(8)..] {
                rows.push(row(
                    &format!("{} - {}", time(a.start), time(a.end)),
                    &table_time(a.seconds),
                    false,
                ));
            }
        }
    }
    let mut text = "No Presence Data".to_owned();
    if present + away + unavailable > 0 {
        text = format!(
            "Present: {}\nAway: {}\nPresence: {}%\nAbsences: {absences}",
            compact(present),
            compact(away),
            percent(present, away)
        );
        if longest > 0 {
            write!(text, "\nLongest away: {}", compact(longest)).unwrap();
        }
        if unavailable > 0 {
            write!(text, "\nUnavailable: {}", compact(unavailable)).unwrap();
        }
    }
    blocks.push(json!({"type":"paragraph","text":text}));
    if rows.len() > 1 {
        blocks.push(json!({"type":"table","is_compact":true,"cells":rows}));
    }
    let shifts = index.keys().filter_map(|day| {
        if weekly {
            Some((base - monday(*day)?).num_weeks())
        } else {
            Some((base - *day).num_days())
        }
    });
    let older = shifts.clone().filter(|n| *n > shift).min();
    let newer = shifts.filter(|n| *n >= 0 && *n < shift).max();
    let id = if weekly { 2 } else { 1 };
    let mut nav = vec![];
    for (n, arrow, direction) in [(older, "‹", "prev"), (newer, "›", "next")] {
        if let Some(n) = n {
            nav.push(button(
                arrow,
                &format!("presence-report-{direction}|{id}:{n}"),
            ));
        }
    }
    nav.push(button("Settings", "hub-presence-settings"));
    blocks.push(buttons(nav));
    Ok(json!({"blocks":blocks}))
}

pub(super) fn last_check(history: &crate::History, now: DateTime<Local>) -> io::Result<String> {
    use std::io::Read;
    #[derive(serde::Deserialize)]
    struct Selected {
        at: DateTime<Local>,
        present: bool,
    }
    let observation = history.activity.latest_presence(now);
    if let Some(root) = history.archive_root() {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        match options.open(root.join("presence-check.json")) {
            Ok(f) if f.metadata()?.is_file() && f.metadata()?.len() <= 2048 => {
                let selected: Selected = serde_json::from_reader(f.take(2049))?;
                if selected.at <= now && observation.is_none_or(|(at, _)| selected.at >= at) {
                    let state = if selected.present {
                        "Presence detected"
                    } else {
                        "No person detected"
                    };
                    return Ok(format!(
                        "Last selected-frame check: {state} at {}.",
                        selected.at.format("%Y-%m-%d %H:%M:%S %:z")
                    ));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            _ => return Err(io::Error::other("invalid local check-in")),
        }
    }
    Ok(match observation {
        Some((at,kind))=>{
            let state=match kind {1=>"Presence detected",2=>"No person detected",_=>"Unavailable"};
            format!("Last recorded observation: {state} at {}. Use /presence_status for reports.",at.format("%Y-%m-%d %H:%M:%S %:z"))
        }
        None=>"No recorded presence observation is available. Use /presence_status for the schedule and reports.".into()
    })
}
