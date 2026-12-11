use chrono::{DateTime, Local};
use ifocus::AppInfo;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

pub(crate) struct Session {
    root: PathBuf,
    _lock: File,
    active: Option<String>,
    from_ms: i64,
}

pub(crate) fn directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(path)?.is_dir() {
                return Err(io::Error::other("archive bucket must be a directory"));
            }
            Ok(())
        }
        other => other,
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().expect("archive bucket"))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

impl Session {
    pub(crate) fn open(root: &Path, at: DateTime<Local>) -> io::Result<Self> {
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(io::Error::other("choose a local database directory"));
        }
        let lock = File::open(root)?;
        lock.try_lock().map_err(io::Error::from)?;
        crate::input::recover(root)?;
        Ok(Self {
            root: root.to_owned(),
            _lock: lock,
            active: None,
            from_ms: at.timestamp_millis(),
        })
    }

    pub(crate) fn activate(
        &mut self,
        app: Option<&AppInfo>,
        at: DateTime<Local>,
    ) -> io::Result<()> {
        self.flush(at)?;
        self.active = None;
        let Some(app) = app else { return Ok(()) };
        if app.bundle_id.is_empty() {
            return Ok(());
        }
        if app.bundle_id.contains(['/', '\0']) {
            return Err(io::Error::other("invalid bundle identifier"));
        }
        // The Go database keeps raw lock time, but omits loginwindow from the app dictionary.
        if app.bundle_id.eq_ignore_ascii_case("com.apple.loginwindow") {
            self.active = Some(app.bundle_id.clone());
            return Ok(());
        }
        let bucket = self.root.join("apps");
        directory(&bucket)?;
        let path = bucket.join(format!("{}.sdb", app.bundle_id));
        match fs::symlink_metadata(&path) {
            Ok(info) if info.is_file() => (),
            Ok(_) => return Err(io::Error::other("invalid application metadata file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                atomic_write(&path, &serde_json::to_vec(app)?)?;
            }
            Err(e) => return Err(e),
        }
        self.active = Some(app.bundle_id.clone());
        Ok(())
    }

    pub(crate) fn flush(&mut self, at: DateTime<Local>) -> io::Result<()> {
        let end = at.timestamp_millis();
        let Some(id) = self.active.as_ref() else {
            self.from_ms = end;
            return Ok(());
        };
        while self.from_ms < end {
            let start = DateTime::from_timestamp_millis(self.from_ms)
                .ok_or_else(|| io::Error::other("invalid start time"))?
                .with_timezone(&Local);
            // Go truncates absolute time to an hour, then names the bucket in local time.
            let next = ((self.from_ms.div_euclid(3_600_000) + 1) * 3_600_000).min(end);
            let bucket = self.root.join(start.format("%Y-%m-%dT%H").to_string());
            directory(&bucket)?;
            let path = bucket.join(format!("{id}.sdb"));
            let mut data = Vec::new();
            let previous = match OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)
            {
                Ok(mut file) => {
                    if !file.metadata()?.is_file() {
                        return Err(io::Error::other("invalid counter file"));
                    }
                    file.read_to_end(&mut data)?;
                    if data.is_empty() {
                        0
                    } else if let Some(value) = std::str::from_utf8(&data)
                        .ok()
                        .and_then(|text| text.parse::<i64>().ok())
                    {
                        value
                    } else {
                        eprintln!("Skipping interval with an invalid existing counter.");
                        self.from_ms = next;
                        continue;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e),
            };
            let total = previous
                .checked_add(next - self.from_ms)
                .ok_or_else(|| io::Error::other("duration overflow"))?;
            atomic_write(&path, total.to_string().as_bytes())?;
            self.from_ms = next;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, TimeZone};
    use ifocus::{History, Period};

    #[test]
    fn resumes_existing_counters_splits_hours_and_skips_lock_and_downtime() {
        let root = tempfile::tempdir().unwrap();
        let now = Local.timestamp_opt(1_800_000_000, 0).unwrap(); // an absolute hour boundary
        let before = now - TimeDelta::seconds(2);
        let editor = AppInfo {
            bundle_id: "test.Editor".into(),
            ..Default::default()
        };
        let music = AppInfo {
            bundle_id: "test.Player".into(),
            ..Default::default()
        };
        let locked = AppInfo {
            bundle_id: "com.apple.loginwindow".into(),
            ..Default::default()
        };
        let old = root.path().join(before.format("%Y-%m-%dT%H").to_string());
        fs::create_dir(&old).unwrap();
        fs::write(old.join("test.Editor.sdb"), "700").unwrap();
        {
            let mut session = Session::open(root.path(), before).unwrap();
            assert!(Session::open(root.path(), before).is_err());
            session.activate(Some(&editor), before).unwrap();
            session
                .activate(Some(&music), now + TimeDelta::seconds(3))
                .unwrap();
            session
                .activate(Some(&locked), now + TimeDelta::seconds(4))
                .unwrap();
            session.flush(now + TimeDelta::seconds(10)).unwrap();
        }
        {
            let restart = now + TimeDelta::seconds(22);
            let mut session = Session::open(root.path(), restart).unwrap();
            session.activate(Some(&music), restart).unwrap();
            session.flush(restart + TimeDelta::seconds(1)).unwrap();
            session.flush(restart + TimeDelta::seconds(1)).unwrap();
        }
        let current = root.path().join(now.format("%Y-%m-%dT%H").to_string());
        let merged = current == old;
        assert_eq!(
            fs::read_to_string(current.join("com.apple.loginwindow.sdb")).unwrap(),
            "6000"
        );
        assert!(!root.path().join("apps/com.apple.loginwindow.sdb").exists());
        let history = History::load(root.path()).unwrap();
        assert_eq!(
            history.report(now, Period::Hour, 0).unwrap().apps,
            [
                ("Editor".into(), if merged { 5700 } else { 3000 }),
                ("Player".into(), 2000)
            ]
        );
        assert_eq!(
            fs::read_to_string(old.join("test.Editor.sdb")).unwrap(),
            if merged { "5700" } else { "2700" }
        );
        if let Some(go) = std::env::var_os("IFOCUS_REFERENCE_COUNTERS") {
            for (bucket, name) in [
                (old.as_path(), "test.Editor.sdb"),
                (&current, "test.Editor.sdb"),
                (&current, "test.Player.sdb"),
                (&current, "com.apple.loginwindow.sdb"),
            ] {
                let relative = bucket.strip_prefix(root.path()).unwrap().join(name);
                assert_eq!(
                    fs::read(root.path().join(&relative)).unwrap(),
                    fs::read(Path::new(&go).join(&relative)).unwrap(),
                    "{}",
                    relative.display()
                );
            }
        }
    }
    #[test]
    fn empty_counters_start_at_zero_and_corrupt_values_are_preserved() {
        let root = tempfile::tempdir().unwrap();
        let start = Local.timestamp_opt(1_800_000_000, 0).unwrap();
        let bucket = root.path().join(start.format("%Y-%m-%dT%H").to_string());
        directory(&bucket).unwrap();
        let first = AppInfo {
            bundle_id: "test.Corrupt".into(),
            ..Default::default()
        };
        let next = AppInfo {
            bundle_id: "test.Empty".into(),
            ..Default::default()
        };
        fs::write(bucket.join("test.Corrupt.sdb"), [0xff, 0x12]).unwrap();
        fs::write(bucket.join("test.Empty.sdb"), "").unwrap();
        let mut session = Session::open(root.path(), start).unwrap();
        session.activate(Some(&first), start).unwrap();
        session
            .activate(Some(&next), start + TimeDelta::milliseconds(500))
            .unwrap();
        session.flush(start + TimeDelta::seconds(2)).unwrap();
        assert_eq!(
            fs::read(bucket.join("test.Corrupt.sdb")).unwrap(),
            [0xff, 0x12]
        );
        assert_eq!(
            fs::read_to_string(bucket.join("test.Empty.sdb")).unwrap(),
            "1500"
        );
    }
}
