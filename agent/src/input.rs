//! Local, opt-in sampling of macOS cumulative input counters.
use crate::tracking::{atomic_write, directory};
use chrono::{DateTime, Local, NaiveDateTime, Timelike};
use ifocus::{ActivityCheckpoint as Pending, InputBucket, InputMinute};
use objc2_core_graphics::{
    CGEventSource, CGEventSourceStateID, CGEventType as Event, CGPreflightListenEventAccess,
};
use serde::de::DeserializeOwned;
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const JOURNAL: &str = ".ifocus-activity-pending";

pub(crate) fn counters() -> Option<(u32, u32)> {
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
fn apply(pending: &Pending, root: &Path) -> io::Result<()> {
    let (aggregate, events) = locations(root, &pending.hour, pending.minute)?;
    atomic_write(&events, &serde_json::to_vec(&pending.events)?)?;
    atomic_write(&aggregate, &serde_json::to_vec(&pending.aggregate)?)?;
    fs::remove_file(root.join(JOURNAL))
}

pub(crate) fn recover(root: &Path) -> io::Result<()> {
    if let Some(pending) = read_json::<Pending>(&root.join(JOURNAL))? {
        let _lock = publish_lock(root)?;
        apply(&pending, root)?;
    }
    Ok(())
}

// Publish absolute post-update values so a crash between the two renames can be replayed.
fn publish_lock(root: &Path) -> io::Result<fs::File> {
    let dir = root.join("activity");
    directory(&dir)?;
    let f = fs::File::open(dir)?;
    f.lock()?;
    Ok(f)
}

fn counter<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match read_json(path) {
        Ok(value) => Ok(value.unwrap_or_default()),
        Err(e)
            if e.kind() == io::ErrorKind::InvalidData
                || e.kind() == io::ErrorKind::UnexpectedEof =>
        {
            Ok(T::default())
        }
        Err(e) => Err(e),
    }
}
fn record(
    root: &Path,
    at: DateTime<Local>,
    marks: InputMinute,
    added: InputBucket,
) -> io::Result<()> {
    let _lock = publish_lock(root)?;
    let hour = at.format("%Y-%m-%dT%H").to_string();
    let minute = at.minute();
    let (totals, exact) = locations(root, &hour, minute)?;
    let mut aggregate: InputBucket = counter(&totals)?;
    let mut events: InputMinute = counter(&exact)?;
    aggregate.add(added)?;
    events.keyboard |= marks.keyboard;
    events.mouse |= marks.mouse;
    let pending = Pending {
        hour,
        minute,
        aggregate,
        events,
    };
    atomic_write(&root.join(JOURNAL), &serde_json::to_vec(&pending)?)?;
    apply(&pending, root)
}

pub(crate) struct Sampler {
    previous: Option<(u32, u32)>,
    last_tick: Instant,
    pending: Option<(DateTime<Local>, InputMinute, InputBucket)>,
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
        let elapsed = self.last_tick.elapsed();
        if elapsed.as_secs() > 0 {
            let ticks = Duration::from_secs(elapsed.as_secs());
            self.last_tick += ticks;
            let lag = chrono::TimeDelta::from_std(elapsed - ticks).expect("subsecond lag");
            self.sample(root, at - lag, counters())?;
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
        if self.pending.as_ref().is_some_and(|(old, _, _)| {
            old.timestamp().div_euclid(60) != at.timestamp().div_euclid(60)
        }) {
            self.flush(root)?;
        }
        let Some((old, new)) = std::mem::replace(&mut self.previous, current).zip(current) else {
            return Ok(());
        };
        if old != new {
            let (_, marks, added) = self
                .pending
                .get_or_insert_with(|| (at, Default::default(), Default::default()));
            match (old.0 != new.0, old.1 != new.1) {
                (true, true) => added.both_seconds += 1,
                (true, false) => added.keyboard_only_seconds += 1,
                (false, true) => added.mouse_only_seconds += 1,
                _ => (),
            }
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
        if let Some((at, marks, added)) = self.pending {
            record(root, at, marks, added)?;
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
        let (aggregate, events) = locations(path, &hour, 4).unwrap();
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
        // A read-only reporter started between the two renames sees the completed checkpoint.
        let snapshot = ifocus::History::load(path).unwrap();
        let msg =
            serde_json::json!({"message":{"from":{"id":1},"chat":{"id":1},"text":"/activity"}});
        assert!(
            ifocus::handle(&snapshot, &[1], start, &msg).unwrap()[0]
                .chart_png
                .is_some()
        );
        recover(path).unwrap();
        recover(path).unwrap();

        assert_eq!(
            read_json::<InputBucket>(&aggregate)
                .unwrap()
                .unwrap()
                .total(),
            3
        );
        let (next, _) = locations(path, &hour, 5).unwrap();
        assert_eq!(
            read_json::<InputBucket>(&next)
                .unwrap()
                .unwrap()
                .mouse_only_seconds,
            1
        );
    }
    #[test]
    fn repeated_local_seconds_increment_aggregates_and_corrupt_counters_recover() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let at = Local.with_ymd_and_hms(2026, 11, 12, 12, 2, 0).unwrap();
        let (agg, bits) = locations(root, "2026-11-12T12", 2).unwrap();
        fs::write(&agg, b"broken").unwrap();
        fs::write(&bits, b"{").unwrap();
        let keyboard = InputBucket {
            keyboard_only_seconds: 1,
            ..Default::default()
        };
        for _ in 0..2 {
            record(
                root,
                at,
                InputMinute {
                    keyboard: 1,
                    mouse: 0,
                },
                keyboard,
            )
            .unwrap();
        }
        assert_eq!(read_json::<InputBucket>(&agg).unwrap().unwrap().total(), 2);
        assert_eq!(
            read_json::<InputMinute>(&bits).unwrap().unwrap().keyboard,
            1
        );
    }
}
