use chrono::{
    DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Timelike,
};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, io, path::Path};
use unicode_segmentation::UnicodeSegmentation;

type Rows = Vec<(String, u64)>;

#[derive(Default)]
struct Hour {
    apps: Rows,
    sites: BTreeMap<String, u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Period {
    Hour,
    Day,
    Week,
}

pub struct Report {
    pub title: String,
    pub apps: Rows,
    pub sites: Rows,
    pub older: Option<i64>,
    pub newer: Option<i64>,
}

#[derive(Default)]
pub struct History(BTreeMap<NaiveDateTime, Hour>);

#[derive(Deserialize, Default)]
#[serde(default)]
struct DomainUsage {
    active_application: String,
    browser_bundle_id: String,
    domain: String,
    millis: i64,
    foreground_verified: bool,
}

fn valid_domain(name: &str) -> bool {
    let normalized = name.trim().to_ascii_lowercase();
    !matches!(
        normalized.strip_suffix('.').unwrap_or(&normalized),
        "" | "blank"
            | "newtab"
            | "new-tab"
            | "new-tab-page"
            | "newtab-page"
            | "startpage"
            | "start-page"
            | "favorites"
    )
}

fn valid_app(id: &str) -> bool {
    !id.eq_ignore_ascii_case("com.apple.loginwindow")
}

impl DomainUsage {
    fn counts(&self) -> bool {
        valid_domain(&self.domain)
            && self.millis > 0
            && if self.foreground_verified {
                matches!(
                    self.browser_bundle_id.as_str(),
                    "com.apple.Safari"
                        | "com.google.Chrome"
                        | "ru.yandex.desktop.yandex-browser"
                        | "com.microsoft.edgemac"
                        | "com.brave.Browser"
                )
            } else {
                valid_app(&self.active_application)
                    && self
                        .active_application
                        .eq_ignore_ascii_case(&self.browser_bundle_id)
            }
    }
}

fn display_name(id: &str) -> String {
    let name = id.rsplit('.').next().unwrap_or(id);
    name.split_word_bounds()
        .map(|part| {
            let mut chars = part.chars();
            let Some(first) = chars.next() else {
                return String::new();
            };
            first
                .to_uppercase()
                .chain(chars.flat_map(char::to_lowercase))
                .collect::<String>()
        })
        .collect()
}

fn parse_hour(key: &str) -> Option<NaiveDateTime> {
    if key.len() != 13 {
        return None;
    }
    NaiveDateTime::parse_from_str(&format!("{key}:00"), "%Y-%m-%dT%H:%M").ok()
}

fn add(totals: &mut BTreeMap<String, u64>, name: &str, ms: u64) -> io::Result<()> {
    let value = totals.entry(name.to_owned()).or_default();
    *value = value
        .checked_add(ms)
        .ok_or_else(|| io::Error::other("duration overflow"))?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Source {
    App,
    Domain,
    Context,
}

impl History {
    pub fn load(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref();
        let mut history = Self::default();
        history.read_hours(root, Source::App)?;
        for (name, source) in [("dom", Source::Domain), ("domctx", Source::Context)] {
            let path = root.join(name);
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => history.read_hours(&path, source)?,
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        Ok(history)
    }

    fn read_hours(&mut self, dir: &Path, source: Source) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let Some(at) = parse_hour(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let hour = self.0.entry(at).or_default();
            for record in fs::read_dir(entry.path())? {
                let record = record?;
                let path = record.path();
                if path.extension().and_then(|s| s.to_str()) != Some("sdb")
                    || !record.file_type()?.is_file()
                {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let data = fs::read(&path)?;
                if let Source::Context = source {
                    if let Ok(row) = serde_json::from_slice::<DomainUsage>(&data)
                        && row.counts()
                    {
                        add(&mut hour.sites, &row.domain, row.millis as u64)?
                    }
                    continue;
                }
                let Some(ms) = std::str::from_utf8(&data)
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|v| *v > 0)
                else {
                    continue;
                };
                match source {
                    Source::App if valid_app(name) => {
                        hour.apps.push((display_name(name), ms as u64))
                    }
                    Source::Domain if valid_domain(name) => add(&mut hour.sites, name, ms as u64)?,
                    _ => (),
                }
            }
        }
        Ok(())
    }

    pub fn report(&self, now: DateTime<Local>, period: Period, shift: i64) -> io::Result<Report> {
        self.report_for(now, period, shift, false)
    }

    pub(crate) fn report_for(
        &self,
        now: DateTime<Local>,
        period: Period,
        shift: i64,
        sites_only: bool,
    ) -> io::Result<Report> {
        let unavailable = || io::Error::new(io::ErrorKind::InvalidInput, "period out of range");
        let days = u64::try_from(shift).map_err(|_| unavailable())?;
        let monday = |day: NaiveDate| {
            day.checked_sub_days(Days::new(day.weekday().num_days_from_monday().into()))
        };
        let today = now.date_naive();
        let week_start = monday(today).ok_or_else(unavailable)?;
        let title = match period {
            Period::Hour => {
                let date = now
                    .checked_sub_signed(TimeDelta::try_hours(shift).ok_or_else(unavailable)?)
                    .ok_or_else(unavailable)?;
                format!("Hour: {}", date.format("%d.%m %H:00"))
            }
            Period::Day => format!(
                "Day: {}",
                today
                    .checked_sub_days(Days::new(days))
                    .ok_or_else(unavailable)?
                    .format("%d.%m")
            ),
            Period::Week => {
                let start = week_start
                    .checked_sub_days(Days::new(days.checked_mul(7).ok_or_else(unavailable)?))
                    .ok_or_else(unavailable)?;
                let end = start
                    .checked_add_days(Days::new(6))
                    .ok_or_else(unavailable)?;
                format!("Week: {} - {}", start.format("%d.%m"), end.format("%d.%m"))
            }
        };
        let target_hour = if period == Period::Hour {
            now.checked_sub_signed(TimeDelta::try_hours(shift).ok_or_else(unavailable)?)
                .map(|t| (t.date_naive(), t.hour()))
        } else {
            None
        };
        let mut report = Report {
            title,
            apps: vec![],
            sites: vec![],
            older: None,
            newer: None,
        };
        let mut apps = BTreeMap::new();
        let mut sites = BTreeMap::new();
        for (at, hour) in &self.0 {
            if (sites_only || hour.apps.is_empty()) && hour.sites.is_empty() {
                continue;
            }
            let offset = match period {
                Period::Hour => {
                    let Some(local) = Local.from_local_datetime(at).earliest() else {
                        continue;
                    };
                    now.timestamp().div_euclid(3600) - local.timestamp().div_euclid(3600)
                }
                Period::Day => (today - at.date()).num_days(),
                Period::Week => {
                    (week_start - monday(at.date()).ok_or_else(unavailable)?).num_days() / 7
                }
            };
            if offset >= 0 {
                if offset > shift {
                    report.older = Some(report.older.map_or(offset, |n| n.min(offset)))
                }
                if offset < shift {
                    report.newer = Some(report.newer.map_or(offset, |n| n.max(offset)))
                }
            }
            let selected = target_hour.map_or(offset == shift, |key| key == (at.date(), at.hour()));
            if !selected {
                continue;
            }
            if period == Period::Hour {
                report.apps.extend(hour.apps.iter().cloned());
            } else {
                for (name, ms) in &hour.apps {
                    add(&mut apps, name, *ms)?
                }
            }
            for (name, ms) in &hour.sites {
                add(&mut sites, name, *ms)?
            }
        }
        report.apps.extend(apps);
        report.sites.extend(sites);
        for rows in [&mut report.apps, &mut report.sites] {
            rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        }
        Ok(report)
    }
}
