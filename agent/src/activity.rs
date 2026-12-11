use crate::{Period, history::parse_hour};
use chrono::{
    DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Timelike,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
};

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Bucket {
    pub keyboard_only_seconds: u32,
    pub mouse_only_seconds: u32,
    pub both_seconds: u32,
}
impl Bucket {
    pub fn total(self) -> u64 {
        u64::from(self.keyboard_only_seconds)
            + u64::from(self.mouse_only_seconds)
            + u64::from(self.both_seconds)
    }
    pub fn add(&mut self, other: Self) -> io::Result<()> {
        let sum = |a: u32, b: u32| {
            a.checked_add(b)
                .ok_or_else(|| io::Error::other("activity counter overflow"))
        };
        self.keyboard_only_seconds = sum(self.keyboard_only_seconds, other.keyboard_only_seconds)?;
        self.mouse_only_seconds = sum(self.mouse_only_seconds, other.mouse_only_seconds)?;
        self.both_seconds = sum(self.both_seconds, other.both_seconds)?;
        Ok(())
    }
}

#[derive(Default, Deserialize, serde::Serialize, Clone, Copy)]
#[serde(default)]
pub struct Minute {
    pub keyboard: u64,
    pub mouse: u64,
}
#[derive(serde::Serialize, Deserialize)]
pub struct ActivityCheckpoint {
    pub hour: String,
    pub minute: u32,
    pub aggregate: Bucket,
    pub events: Minute,
}
#[derive(Default)]
pub(crate) struct PresenceDay {
    observations: Vec<(i64, u8)>,
    pub present: u64,
    pub away: u64,
    pub unavailable: u64,
    pub absences: Vec<Absence>,
    intervals: Vec<(i64, i64)>,
    hours: BTreeSet<NaiveDateTime>,
}
pub(crate) struct Absence {
    pub start: i64,
    pub end: i64,
    pub seconds: u64,
}
#[derive(Deserialize)]
struct Presence {
    at: i64,
    kind: u8,
    seconds: i64,
    #[serde(default)]
    miss_threshold: i64,
}

#[derive(Default)]
pub(crate) struct Activity {
    buckets: Folders<NaiveDateTime, [Bucket; 12]>,
    events: Folders<NaiveDateTime, BTreeMap<u32, Minute>>,
    presence: Folders<NaiveDate, PresenceDay>,
}

pub(crate) struct Summary {
    pub period: Period,
    pub title: String,
    pub buckets: Vec<Bucket>,
    pub directions: Vec<u8>,
    pub samples: u64,
    pub presence: Vec<(f64, f64)>,
    pub peak: u64,
    pub older: Option<i64>,
    pub newer: Option<i64>,
}

// Rust publishes database records by rename. A directory timestamp changes even
// when an existing counter is replaced with another value of the same size.
#[derive(Default)]
struct Folders<K, T> {
    values: BTreeMap<K, T>,
    stamps: BTreeMap<K, std::time::SystemTime>,
}

impl<K: Ord + Copy, T> Folders<K, T> {
    fn refresh(
        &mut self,
        path: &Path,
        parse: impl Fn(&str) -> Option<K>,
        read: impl Fn(K, &Path) -> io::Result<T>,
    ) -> io::Result<()> {
        let mut seen = BTreeMap::new();
        let entries = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => Some(fs::read_dir(path)?),
            Ok(_) => None,
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        for entry in entries.into_iter().flatten() {
            let dir = entry?;
            if !dir.file_type()?.is_dir() {
                continue;
            }
            let Some(key) = parse(&dir.file_name().to_string_lossy()) else {
                continue;
            };
            let stamp = dir.metadata()?.modified()?;
            seen.insert(key, stamp);
            if self.stamps.get(&key) != Some(&stamp) {
                self.values.insert(key, read(key, &dir.path())?);
            }
        }
        self.values.retain(|key, _| seen.contains_key(key));
        self.stamps = seen;
        Ok(())
    }
}

fn records<T: serde::de::DeserializeOwned>(
    dir: &Path,
    mut accept: impl FnMut(&str, T),
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "sdb")
            && entry.file_type()?.is_file()
            && let Some(key) = path.file_stem().and_then(|x| x.to_str())
            && let Ok(value) = serde_json::from_slice(&fs::read(&path)?)
        {
            accept(key, value);
        }
    }
    Ok(())
}

fn resolve(mut samples: Vec<Presence>) -> PresenceDay {
    samples.sort_by_key(|s| s.at);
    let mut day = PresenceDay::default();
    let mut i = 0;
    let mut last_was_away = false;
    while i < samples.len() {
        let begin = i;
        let first = &samples[i];
        let mut kind = first.kind;
        i += 1;
        if kind == 2 {
            while i < samples.len()
                && samples[i].kind == 2
                && samples[i].at - samples[i - 1].at
                    <= (samples[i].seconds.max(samples[i - 1].seconds) + 5) * 1_000_000_000
            {
                i += 1;
            }
            let threshold = if first.miss_threshold > 0 {
                first.miss_threshold
            } else {
                3
            };
            if ((i - begin) as i64) < threshold {
                kind = 1;
            }
        }
        for s in &samples[begin..i] {
            if matches!(s.kind, 1..=3) {
                day.observations.push((s.at, s.kind));
            }
            let seconds = s.seconds as u64;
            let end = s.at.saturating_add(s.seconds * 1_000_000_000);
            match kind {
                1 => {
                    day.present += seconds;
                    day.intervals.push((s.at, end));
                    day.hours.insert(bucket_hour(
                        DateTime::from_timestamp_nanos(s.at).with_timezone(&Local),
                    ));
                }
                2 => {
                    day.away += seconds;
                    if last_was_away
                        && let Some(last) = day.absences.last_mut()
                        && s.at <= last.end.saturating_add(5_000_000_000)
                    {
                        last.end = end;
                        last.seconds += seconds;
                    } else {
                        day.absences.push(Absence {
                            start: s.at,
                            end,
                            seconds,
                        });
                    }
                }
                3 => day.unavailable += seconds,
                _ => continue,
            }
            last_was_away = kind == 2;
        }
    }
    day
}

fn monday(day: NaiveDate) -> Option<NaiveDate> {
    day.checked_sub_days(Days::new(day.weekday().num_days_from_monday().into()))
}
fn bucket_hour(at: DateTime<Local>) -> NaiveDateTime {
    at.date_naive().and_hms_opt(at.hour(), 0, 0).unwrap()
}

impl Activity {
    pub fn refresh(&mut self, root: &Path) -> io::Result<()> {
        let open_guard = || -> io::Result<Option<fs::File>> {
            let path = root.join("activity");
            match fs::symlink_metadata(&path) {
                Ok(m) if m.is_dir() => {
                    let f = fs::File::open(path)?;
                    f.lock_shared()?;
                    Ok(Some(f))
                }
                Ok(_) => Ok(None),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        };
        let guard = open_guard()?;
        self.read_checkpoints(root)?;
        if guard.is_none()
            && let Some(_guard) = open_guard()?
        {
            self.read_checkpoints(root)?;
        }
        Ok(())
    }
    fn read_checkpoints(&mut self, root: &Path) -> io::Result<()> {
        self.buckets
            .refresh(&root.join("activity"), parse_hour, |_, dir| {
                let mut buckets = [Bucket::default(); 12];
                records(dir, |key, row| {
                    if let Ok(min) = key.parse::<usize>()
                        && min < 60
                        && min % 5 == 0
                        && key == format!("{min:02}")
                    {
                        buckets[min / 5] = row;
                    }
                })?;
                Ok(buckets)
            })?;
        self.events
            .refresh(&root.join("activity-event"), parse_hour, |_, dir| {
                let mut minutes = BTreeMap::new();
                records(dir, |key, row| {
                    if let Ok(min) = key.parse::<u32>()
                        && min < 60
                    {
                        minutes.insert(min, row);
                    }
                })?;
                Ok(minutes)
            })?;
        self.presence.refresh(
            &root.join("presence"),
            |s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok(),
            |day, dir| {
                let mut samples = Vec::new();
                records(dir, |_, rows: Vec<Presence>| {
                    samples.extend(rows.into_iter().filter(|s| {
                        s.at > 0
                            && (1..=3600).contains(&s.seconds)
                            && DateTime::from_timestamp_nanos(s.at)
                                .with_timezone(&Local)
                                .date_naive()
                                == day
                    }))
                })?;
                Ok(resolve(samples))
            },
        )?;
        // An interrupted publisher leaves its absolute post-update values for replay.
        let journal = root.join(".ifocus-activity-pending");
        match fs::symlink_metadata(&journal) {
            Ok(m) if m.is_file() => {
                let cp: ActivityCheckpoint = serde_json::from_slice(&fs::read(journal)?)?;
                let hour = parse_hour(&cp.hour)
                    .filter(|_| cp.minute < 60)
                    .ok_or_else(|| io::Error::other("invalid activity checkpoint"))?;
                self.buckets.values.entry(hour).or_default()[cp.minute as usize / 5] = cp.aggregate;
                self.events
                    .values
                    .entry(hour)
                    .or_default()
                    .insert(cp.minute, cp.events);
            }
            Ok(_) => return Err(io::Error::other("invalid activity checkpoint file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub(crate) fn latest_presence(&self, now: DateTime<Local>) -> Option<(DateTime<Local>, u8)> {
        let cutoff = now.timestamp_nanos_opt()?;
        let (stamp, kind) = self
            .presence
            .values
            .range(..=now.date_naive())
            .rev()
            .find_map(|(_, day)| {
                let end = day.observations.partition_point(|(at, _)| *at <= cutoff);
                day.observations[..end].last().copied()
            })?;
        Some((
            DateTime::from_timestamp_nanos(stamp).with_timezone(&Local),
            kind,
        ))
    }

    pub(crate) fn presence_days(&self) -> &BTreeMap<NaiveDate, PresenceDay> {
        &self.presence.values
    }

    pub fn report(&self, now: DateTime<Local>, period: Period, shift: i64) -> io::Result<Summary> {
        let range = || io::Error::new(io::ErrorKind::InvalidInput, "invalid activity period");
        let shift_days = u64::try_from(shift).map_err(|_| range())?;
        let today = now.date_naive();
        let week = monday(today).ok_or_else(range)?;
        let midnight = |d: NaiveDate| {
            Local
                .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
                .earliest()
        };
        let (start, end, title, count) = match period {
            Period::Hour => {
                let timestamp = now
                    .timestamp()
                    .div_euclid(3600)
                    .checked_sub(shift)
                    .and_then(|h| h.checked_mul(3600))
                    .ok_or_else(range)?;
                let start = Local
                    .timestamp_opt(timestamp, 0)
                    .single()
                    .ok_or_else(range)?;
                (
                    start,
                    start
                        .checked_add_signed(TimeDelta::hours(1))
                        .ok_or_else(range)?,
                    start.format("%d.%m %H:00").to_string(),
                    12,
                )
            }
            Period::Day | Period::Week => {
                let (base, days, count) = if period == Period::Week {
                    (week, 7, 7)
                } else {
                    (today, 1, 24)
                };
                let date = base
                    .checked_sub_days(Days::new(shift_days.checked_mul(days).ok_or_else(range)?))
                    .ok_or_else(range)?;
                let next = date.checked_add_days(Days::new(days)).ok_or_else(range)?;
                let title = if period == Period::Week {
                    format!(
                        "{} - {}",
                        date.format("%d.%m"),
                        next.pred_opt().unwrap().format("%d.%m")
                    )
                } else {
                    date.format("%d.%m").to_string()
                };
                (
                    midnight(date).ok_or_else(range)?,
                    midnight(next).ok_or_else(range)?,
                    title,
                    count,
                )
            }
        };
        let seconds = (end - start).num_seconds();
        let mut result = Summary {
            period,
            title,
            buckets: vec![Bucket::default(); count],
            samples: 0,
            directions: vec![0; seconds.min(4096) as usize],
            presence: Vec::new(),
            peak: 0,
            older: None,
            newer: None,
        };
        let offset = |hour: NaiveDateTime| -> Option<i64> {
            Some(match period {
                Period::Hour => {
                    now.timestamp().div_euclid(3600)
                        - Local
                            .from_local_datetime(&hour)
                            .earliest()?
                            .timestamp()
                            .div_euclid(3600)
                }
                Period::Day => (today - hour.date()).num_days(),
                Period::Week => (week - monday(hour.date())?).num_weeks(),
            })
        };
        let mut offsets = BTreeSet::new();
        let mut totals = BTreeMap::<i64, u64>::new();
        for (hour, buckets) in &self.buckets.values {
            let Some(off) = offset(*hour) else { continue };
            offsets.insert(off);
            *totals.entry(off).or_default() += buckets.iter().map(|b| b.total()).sum::<u64>();
            if period == Period::Hour {
                if *hour == bucket_hour(start) {
                    result.buckets.copy_from_slice(buckets);
                }
            } else if off == shift {
                let i = if period == Period::Day {
                    hour.hour() as usize
                } else {
                    hour.weekday().num_days_from_monday() as usize
                };
                for b in buckets {
                    result.buckets[i].add(*b)?;
                }
            }
        }
        offsets.extend(self.events.values.keys().filter_map(|key| offset(*key)));
        result.peak = totals.values().copied().max().unwrap_or_default();
        let mut tick = start.timestamp().div_euclid(3600) * 3600;
        while tick < end.timestamp() {
            let local = Local.timestamp_opt(tick, 0).single().ok_or_else(range)?;
            let key = bucket_hour(local);
            if let Some(minutes) = self.events.values.get(&key)
                && let Some(base) = Local.from_local_datetime(&key).earliest()
            {
                for (&minute, bits) in minutes {
                    let mut occupied = (bits.keyboard | bits.mouse) & ((1u64 << 60) - 1);
                    while occupied != 0 {
                        let second = occupied.trailing_zeros();
                        let mask = 1u64 << second;
                        occupied &= !mask;
                        result.samples += 1;
                        let pos =
                            base.timestamp() + i64::from(minute * 60 + second) - start.timestamp();
                        if (0..seconds).contains(&pos) {
                            let i = (pos * result.directions.len() as i64 / seconds) as usize;
                            result.directions[i] |= u8::from(bits.keyboard & mask != 0)
                                | (u8::from(bits.mouse & mask != 0) << 1);
                        }
                    }
                }
            }
            tick += 3600;
        }
        for (&day, coverage) in &self.presence.values {
            if period == Period::Hour {
                offsets.extend(coverage.hours.iter().filter_map(|hour| offset(*hour)));
            } else if let Some(off) = offset(day.and_hms_opt(0, 0, 0).unwrap()) {
                offsets.insert(off);
            }
        }
        let mut merged = Vec::<(f64, f64)>::new();
        let dates = start.date_naive()..=(end - TimeDelta::nanoseconds(1)).date_naive();
        for coverage in self.presence.values.range(dates).map(|(_, v)| v) {
            for &(a, b) in &coverage.intervals {
                let at = DateTime::from_timestamp_nanos(a).with_timezone(&Local);
                let from = (at - start)
                    .num_microseconds()
                    .map_or(f64::NEG_INFINITY, |t| t as f64 / 1e6)
                    .max(0.);
                let to = (DateTime::from_timestamp_nanos(b).with_timezone(&Local) - start)
                    .num_microseconds()
                    .map_or(f64::INFINITY, |t| t as f64 / 1e6)
                    .min(seconds as f64);
                if from >= to {
                    continue;
                }
                if let Some(last) = merged.last_mut()
                    && from <= last.1 + 5.
                {
                    last.1 = last.1.max(to);
                } else {
                    merged.push((from, to));
                }
            }
        }
        result.presence = merged
            .into_iter()
            .map(|(a, b)| (a / seconds as f64, b / seconds as f64))
            .collect();
        result.older = offsets
            .range((std::ops::Bound::Excluded(shift), std::ops::Bound::Unbounded))
            .next()
            .copied();
        result.newer = offsets.range(0..shift).next_back().copied();
        Ok(result)
    }
}
