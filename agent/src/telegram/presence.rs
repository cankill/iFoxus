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

#[derive(serde::Deserialize)]
struct Settings {
    version: u32,
    policy: Policy,
}

#[derive(serde::Deserialize)]
struct Policy {
    enabled: bool,
    mode: String,
    #[serde(default)]
    start_minute: u32,
    #[serde(default)]
    end_minute: u32,
    until: Option<DateTime<chrono::FixedOffset>>,
    work_days: Option<Vec<u32>>,
}

impl Policy {
    fn describe(&self, now: DateTime<Local>) -> Option<String> {
        use chrono::Timelike;
        let mut days = self.work_days.clone().unwrap_or_default();
        days.sort_unstable();
        days.dedup();
        let names = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let names = days
            .iter()
            .map(|i| names.get(*i as usize).copied())
            .collect::<Option<Vec<_>>>()?;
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

pub(super) fn settings(root: Option<&std::path::Path>, now: DateTime<Local>) -> Value {
    use std::fs;
    let read = || -> io::Result<String> {
        let file = root
            .ok_or_else(|| io::Error::other("no archive"))?
            .join("presence-settings.json");
        if !fs::symlink_metadata(&file)?.is_file() {
            return Err(io::Error::other("invalid settings file"));
        }
        let settings: Settings = serde_json::from_slice(&fs::read(file)?)?;
        if settings.version == 1
            && let Some(text) = settings.policy.describe(now)
        {
            return Ok(text);
        }
        Err(io::Error::other("invalid settings"))
    };
    let text = read().unwrap_or_else(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            "No saved presence schedule.".into()
        } else {
            "Saved presence schedule unavailable.".into()
        }
    });
    json!({"blocks":[{"type":"heading","size":6,"text":"Presence settings"},{"type":"paragraph","text":text},buttons(vec![button("Today","presence-report-day"),button("Week","presence-report-week")])]})
}
