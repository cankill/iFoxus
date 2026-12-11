//! The logged-in account chooses whether its LaunchAgent records usage.
use serde::{Deserialize, Serialize};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Off,
    Apps,
    Activity,
}

#[derive(Deserialize, Serialize)]
struct Preference {
    database: PathBuf,
    mode: Mode,
}

pub(crate) fn preference_file() -> io::Result<PathBuf> {
    let home = env::var_os("HOME").ok_or_else(|| io::Error::other("missing home directory"))?;
    Ok(PathBuf::from(home)
        .join("Library/Application Support/com.simplemoves.ifocus/recording.json"))
}

pub(crate) fn read(file: &Path, database: &Path) -> Mode {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Preference>(&bytes).ok())
        .filter(|p| p.database == database)
        .map(|p| p.mode)
        .unwrap_or_default()
}

pub(crate) fn set(file: &Path, database: &Path, choice: &str) -> io::Result<()> {
    let mode = match choice {
        "off" => Mode::Off,
        "apps" => Mode::Apps,
        "activity" => Mode::Activity,
        _ => return Err(io::Error::other("choose off, apps or activity")),
    };
    let database = fs::canonicalize(database)?;
    if !database.is_dir() {
        return Err(io::Error::other("choose an existing database directory"));
    }
    fs::create_dir_all(
        file.parent()
            .ok_or_else(|| io::Error::other("invalid preference path"))?,
    )?;
    crate::tracking::atomic_write(file, &serde_json::to_vec(&Preference { database, mode })?)?;
    println!(
        "{}",
        match mode {
            Mode::Off => "Automatic recording is off.",
            Mode::Apps =>
                "Automatic app-time recording is on. Configured Telegram administrators can read usage reports.",
            Mode::Activity =>
                "Automatic app-time and aggregate input recording is on. Configured Telegram administrators can read usage reports.",
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_survives_restart_and_applies_only_to_the_selected_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().canonicalize().unwrap();
        let other = db.join("other");
        let file = db.join("prefs/recording.json");
        assert!(read(&file, &db) == Mode::Off);
        set(&file, &db, "activity").unwrap();
        assert!(read(&file, &db) == Mode::Activity && read(&file, &other) == Mode::Off);
        set(&file, &db, "apps").unwrap();
        assert!(read(&file, &db) == Mode::Apps);
        set(&file, &db, "off").unwrap();
        assert!(read(&file, &db) == Mode::Off);
        fs::write(&file, "{}").unwrap();
        assert!(read(&file, &db) == Mode::Off);
    }
}
