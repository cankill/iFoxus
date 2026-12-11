//! Local, opt-in sampling of macOS cumulative input counters.
use crate::tracking::{atomic_write, directory};
use chrono::{DateTime, Local, NaiveDateTime, Timelike};
use ifocus::{InputBucket, InputMinute};
use objc2_core_graphics::{
    CGEventSource, CGEventSourceStateID, CGEventType as Event, CGPreflightListenEventAccess,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const JOURNAL: &str = ".ifocus-activity-pending";

fn counters() -> Option<(u32, u32)> {
    if !CGPreflightListenEventAccess() {
        return None;
    }
    let sum = |types: &[Event]| {
        types.iter().fold(0u32, |acc, &event| {
            acc.wrapping_add(CGEventSource::counter_for_event_type(
                CGEventSourceStateID::HIDSystemState,
                event,
            ))
        })
    };
    Some((
        sum(&[Event::KeyDown, Event::FlagsChanged]),
        sum(&[
            Event::MouseMoved,
            Event::LeftMouseDown,
            Event::LeftMouseUp,
            Event::RightMouseDown,
            Event::RightMouseUp,
            Event::OtherMouseDown,
            Event::OtherMouseUp,
            Event::LeftMouseDragged,
            Event::RightMouseDragged,
            Event::OtherMouseDragged,
            Event::ScrollWheel,
        ]),
    ))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let mut file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("invalid activity record"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

#[derive(Serialize, Deserialize)]
struct Pending {
    hour: String,
    minute: u32,
    aggregate: InputBucket,
    events: InputMinute,
}

impl Pending {
    fn locations(root: &Path, hour: &str, minute: u32) -> io::Result<(PathBuf, PathBuf)> {
        if minute >= 60
            || hour.len() != 13
            || NaiveDateTime::parse_from_str(&format!("{hour}:00"), "%Y-%m-%dT%H:%M").is_err()
        {
            return Err(io::Error::other("invalid activity bucket"));
        }
        let path = |kind: &str, key: u32| -> io::Result<PathBuf> {
            let base = root.join(kind);
            directory(&base)?;
            let dir = base.join(hour);
            directory(&dir)?;
            Ok(dir.join(format!("{key:02}.sdb")))
        };
        Ok((
            path("activity", minute / 5 * 5)?,
            path("activity-event", minute)?,
        ))
    }
    fn apply(&self, root: &Path) -> io::Result<()> {
        let (aggregate, events) = Self::locations(root, &self.hour, self.minute)?;
        atomic_write(&events, &serde_json::to_vec(&self.events)?)?;
        atomic_write(&aggregate, &serde_json::to_vec(&self.aggregate)?)?;
        fs::remove_file(root.join(JOURNAL))
    }
}

pub(crate) fn recover(root: &Path) -> io::Result<()> {
    if let Some(pending) = read_json::<Pending>(&root.join(JOURNAL))? {
        pending.apply(root)?;
    }
    Ok(())
}

// Publish absolute post-update values so a crash between the two renames can be replayed.
fn record(root: &Path, at: DateTime<Local>, marks: InputMinute) -> io::Result<()> {
    let hour = at.format("%Y-%m-%dT%H").to_string();
    let minute = at.minute();
    let (totals, exact) = Pending::locations(root, &hour, minute)?;
    let mut aggregate = read_json::<InputBucket>(&totals)?.unwrap_or_default();
    let mut events = read_json::<InputMinute>(&exact)?.unwrap_or_default();
    let counts = |m: InputMinute| {
        [
            (m.keyboard & !m.mouse).count_ones(),
            (m.mouse & !m.keyboard).count_ones(),
            (m.keyboard & m.mouse).count_ones(),
        ]
    };
    let old = counts(events);
    events.keyboard |= marks.keyboard;
    events.mouse |= marks.mouse;
    let new = counts(events);
    if old == new {
        return Ok(());
    }
    for ((total, before), after) in [
        &mut aggregate.keyboard_only_seconds,
        &mut aggregate.mouse_only_seconds,
        &mut aggregate.both_seconds,
    ]
    .into_iter()
    .zip(old)
    .zip(new)
    {
        let delta = i64::from(after) - i64::from(before);
        *total = (i64::from(*total) + delta)
            .try_into()
            .map_err(|_| io::Error::other("inconsistent activity counters"))?;
    }
    let pending = Pending {
        hour,
        minute,
        aggregate,
        events,
    };
    atomic_write(&root.join(JOURNAL), &serde_json::to_vec(&pending)?)?;
    pending.apply(root)
}

pub(crate) struct Sampler {
    previous: Option<(u32, u32)>,
    last_tick: Instant,
    pending: Option<(DateTime<Local>, InputMinute)>,
    last_write: Instant,
}
impl Sampler {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            previous: None,
            last_tick: now,
            pending: None,
            last_write: now,
        }
    }
    pub fn poll(&mut self, root: &Path, at: DateTime<Local>) -> io::Result<()> {
        if self.last_tick.elapsed() >= Duration::from_secs(1) {
            self.last_tick = Instant::now();
            self.sample(root, at, counters())?;
        }
        if self.last_write.elapsed() >= Duration::from_secs(10) {
            self.flush(root)?;
        }
        Ok(())
    }
    fn sample(
        &mut self,
        root: &Path,
        at: DateTime<Local>,
        current: Option<(u32, u32)>,
    ) -> io::Result<()> {
        if self
            .pending
            .as_ref()
            .is_some_and(|(old, _)| old.timestamp().div_euclid(60) != at.timestamp().div_euclid(60))
        {
            self.flush(root)?;
        }
        let Some((old, new)) = std::mem::replace(&mut self.previous, current).zip(current) else {
            return Ok(());
        };
        if old != new {
            let (_, marks) = self.pending.get_or_insert_with(|| (at, Default::default()));
            let bit = 1u64 << at.second();
            if old.0 != new.0 {
                marks.keyboard |= bit;
            }
            if old.1 != new.1 {
                marks.mouse |= bit;
            }
        }
        Ok(())
    }
    pub fn flush(&mut self, root: &Path) -> io::Result<()> {
        if let Some((at, marks)) = self.pending {
            record(root, at, marks)?;
            self.pending = None;
        }
        self.last_write = Instant::now();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, TimeZone};
    #[test]
    fn aggregate_and_exact_activity_survive_retries_restarts_and_permission_changes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let start = Local.with_ymd_and_hms(2026, 11, 12, 12, 4, 56).unwrap();
        let mut sampler = Sampler::new();
        for (i, reading) in [
            Some((u32::MAX, 20)),
            Some((0, 20)),
            Some((0, 21)),
            Some((1, 22)),
            Some((1, 22)),
            None,
            Some((8, 99)),
            Some((8, 100)),
        ]
        .into_iter()
        .enumerate()
        {
            sampler
                .sample(path, start + TimeDelta::seconds(i as i64), reading)
                .unwrap();
        }
        sampler.flush(path).unwrap();
        let hour = start.format("%Y-%m-%dT%H").to_string();
        let (aggregate, events) = Pending::locations(path, &hour, 4).unwrap();
        let counts: InputBucket = read_json(&aggregate).unwrap().unwrap();
        assert_eq!(
            (
                counts.keyboard_only_seconds,
                counts.mouse_only_seconds,
                counts.both_seconds
            ),
            (1, 1, 1)
        );
        let exact: InputMinute = read_json(&events).unwrap().unwrap();
        assert_eq!(exact.keyboard, (1 << 57) | (1 << 59));
        assert_eq!(exact.mouse, (1 << 58) | (1 << 59));
        let pending = Pending {
            hour: hour.clone(),
            minute: 4,
            aggregate: counts,
            events: exact,
        };
        fs::write(path.join(JOURNAL), serde_json::to_vec(&pending).unwrap()).unwrap();
        fs::remove_file(&aggregate).unwrap();
        recover(path).unwrap();
        recover(path).unwrap();
        record(path, start, exact).unwrap();
        assert_eq!(
            read_json::<InputBucket>(&aggregate)
                .unwrap()
                .unwrap()
                .total(),
            3
        );
        let (next, _) = Pending::locations(path, &hour, 5).unwrap();
        assert_eq!(
            read_json::<InputBucket>(&next)
                .unwrap()
                .unwrap()
                .mouse_only_seconds,
            1
        );
    }
}
