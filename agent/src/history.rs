use chrono::{
    DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Timelike,
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};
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
pub struct History {
    root: Option<PathBuf>,
    app_hours: BTreeMap<NaiveDateTime, SystemTime>,
    dictionary_stamp: Option<SystemTime>,
    domain_hours: BTreeMap<NaiveDateTime, [Option<SystemTime>; 2]>,
    pub(crate) activity: crate::activity::Activity,
    hours: BTreeMap<NaiveDateTime, Hour>,
    apps: BTreeMap<String, AppInfo>,
}

#[derive(Debug, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct AppInfo {
    pub bundle_id: String,
    pub name: String,
    pub version: String,
    pub path: String,
}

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

pub(crate) fn display_name(id: &str) -> String {
    let name = id.rsplit('.').next().unwrap_or(id);
    name.split_word_bounds()
        .map(|part| {
            let mut title = String::new();
            let mut seen_cased = false;
            for ch in part.chars() {
                if !seen_cased && (ch.is_lowercase() || ch.is_uppercase()) {
                    title.extend(ch.to_uppercase());
                    seen_cased = true;
                } else {
                    title.extend(ch.to_lowercase());
                }
            }
            title
        })
        .collect()
}

pub(crate) fn parse_hour(key: &str) -> Option<NaiveDateTime> {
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
    pub fn archive_root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub(crate) fn chin_summary(&self) -> io::Result<String> {
        crate::chin::report(self.root.as_deref())
    }

    /// Bind a report reader without delaying local services on archive I/O.
    pub fn open_lazy(root: &Path) -> Self {
        Self {
            root: Some(root.to_owned()),
            ..Default::default()
        }
    }

    pub fn load(root: impl AsRef<Path>) -> io::Result<Self> {
        let mut history = Self::open_lazy(root.as_ref());
        history.refresh()?;
        Ok(history)
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        if let Some(root) = self.root.clone() {
            self.refresh_apps(&root)?;
            self.refresh_domains(&root)?;
            self.activity.refresh(&root)?;
        }
        Ok(())
    }

    fn refresh_apps(&mut self, root: &Path) -> io::Result<()> {
        let mut stamps = BTreeMap::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let Some(at) = parse_hour(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let stamp = entry.metadata()?.modified()?;
            stamps.insert(at, stamp);
            if self.app_hours.get(&at) != Some(&stamp) {
                let mut updated = Hour::default();
                Self::read_hour(&entry.path(), Source::App, &mut updated)?;
                self.hours.entry(at).or_default().apps = updated.apps;
            }
        }
        for key in self.app_hours.keys().filter(|k| !stamps.contains_key(k)) {
            if let Some(hour) = self.hours.get_mut(key) {
                hour.apps.clear();
            }
        }
        self.app_hours = stamps;
        let path = root.join("apps");
        let stamp = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => Some(meta.modified()?),
            Ok(_) => None,
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        if self.dictionary_stamp != stamp {
            let mut dictionary = BTreeMap::new();
            if stamp.is_some() {
                for record in fs::read_dir(path)? {
                    let record = record?;
                    let path = record.path();
                    if !record.file_type()?.is_file()
                        || path.extension().is_none_or(|ext| ext != "sdb")
                    {
                        continue;
                    }
                    if let Some(id) = path.file_stem().and_then(|s| s.to_str())
                        && let Ok(info) = serde_json::from_slice(&fs::read(&path)?)
                    {
                        dictionary.insert(id.to_owned(), info);
                    }
                }
            }
            self.apps = dictionary;
            self.dictionary_stamp = stamp;
        }
        Ok(())
    }

    pub(crate) fn matching_apps<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a AppInfo> {
        let name = name.to_lowercase();
        self.apps
            .iter()
            .filter_map(move |(id, info)| (display_name(id).to_lowercase() == name).then_some(info))
    }

    fn refresh_domains(&mut self, root: &Path) -> io::Result<()> {
        let sources = [("dom", Source::Domain), ("domctx", Source::Context)];
        let mut stamps = BTreeMap::<_, [Option<SystemTime>; 2]>::new();
        for (index, (name, _)) in sources.iter().enumerate() {
            let directory = root.join(name);
            match fs::symlink_metadata(&directory) {
                Ok(m) if m.is_dir() => (),
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            }
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    && let Some(at) = parse_hour(&entry.file_name().to_string_lossy())
                {
                    stamps.entry(at).or_default()[index] = Some(entry.metadata()?.modified()?);
                }
            }
        }
        for (&at, stamp) in &stamps {
            if self.domain_hours.get(&at) == Some(stamp) {
                continue;
            }
            let mut updated = Hour::default();
            for (i, (name, source)) in sources.iter().enumerate() {
                if stamp[i].is_some() {
                    Self::read_hour(
                        &root.join(name).join(at.format("%Y-%m-%dT%H").to_string()),
                        *source,
                        &mut updated,
                    )?;
                }
            }
            self.hours.entry(at).or_default().sites = updated.sites;
        }
        for at in self.domain_hours.keys().filter(|k| !stamps.contains_key(k)) {
            if let Some(hour) = self.hours.get_mut(at) {
                hour.sites.clear();
            }
        }
        self.domain_hours = stamps;
        Ok(())
    }

    fn read_hour(dir: &Path, source: Source, hour: &mut Hour) -> io::Result<()> {
        for record in fs::read_dir(dir)? {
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
                Source::App if valid_app(name) => hour.apps.push((display_name(name), ms as u64)),
                Source::Domain if valid_domain(name) => add(&mut hour.sites, name, ms as u64)?,
                _ => (),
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
        for (at, hour) in &self.hours {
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
            if offset >= 0 && (period != Period::Day || offset <= 370) {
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
