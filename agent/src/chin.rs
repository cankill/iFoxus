//! Summary of the Go face-touch dataset. Only top-level event metadata is read.
use chrono::{DateTime, FixedOffset};
use serde::Deserialize;
use std::{fmt::Write, fs, io, path::Path};

const TRAINING_TARGET: u64 = 50;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Diagnostics {
    classifier: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Record {
    detector: String,
    review_reason: String,
    diagnostics: Option<Diagnostics>,
    image_file: String,
    label: String,
    captured_at: Option<DateTime<FixedOffset>>,
}

#[derive(Default)]
struct Summary {
    total: u64,
    legacy: u64,
    watch: u64,
    ignore: u64,
    photos: u64,
    photo_watch: u64,
    photo_ignore: u64,
    alerts: u64,
    learning: u64,
    latest: Option<DateTime<FixedOffset>>,
    model: bool,
}

impl Summary {
    fn add(&mut self, record: Record) {
        if !matches!(
            record.detector.as_str(),
            "pinch-near-chin-v1" | "pinch-near-chin-v2"
        ) {
            self.legacy += 1;
            return;
        }
        self.total += 1;
        match record.review_reason.as_str() {
            "active-learning" => self.learning += 1,
            "model-alert" => self.alerts += 1,
            _ if record.diagnostics.is_some_and(|d| !d.classifier.is_empty()) => self.alerts += 1,
            _ => (),
        }
        let photo = u64::from(!record.image_file.is_empty());
        self.photos += photo;
        match record.label.as_str() {
            "watch" => {
                self.watch += 1;
                self.photo_watch += photo;
            }
            "ignore" => {
                self.ignore += 1;
                self.photo_ignore += photo;
            }
            _ => (),
        }
        if record.captured_at > self.latest {
            self.latest = record.captured_at;
        }
    }

    fn progress(&self) -> String {
        let labeled = self.photo_watch + self.photo_ignore;
        let state = if self.model {
            "Model: active · collection: active"
        } else if self.photo_watch >= TRAINING_TARGET && self.photo_ignore >= TRAINING_TARGET {
            "Collection paused: training target reached"
        } else {
            "Collection: active"
        };
        format!(
            "Labeled: {labeled}/{}\nUnlabeled queue: {}\nTraining: 👍 {}/{TRAINING_TARGET} · 👎 {}/{TRAINING_TARGET}\n{state}",
            self.photos,
            self.photos - labeled,
            self.photo_watch,
            self.photo_ignore
        )
    }
    fn display(&self) -> String {
        if self.total == 0 {
            let mut text = "No pinch candidates yet.".to_owned();
            if self.legacy > 0 {
                write!(
                    text,
                    "\nPrevious hand-near-chin candidates preserved: {}",
                    self.legacy
                )
                .unwrap();
            }
            return text;
        }
        let labeled = self.watch + self.ignore;
        let percent = (self.watch * 100 + labeled / 2)
            .checked_div(labeled)
            .unwrap_or(0);
        let model = if self.model {
            "ChinPinchClassifier v1 — active"
        } else {
            "Not installed"
        };
        let collection = if !self.model
            && self.photo_watch >= TRAINING_TARGET
            && self.photo_ignore >= TRAINING_TARGET
        {
            "Paused — training target reached"
        } else {
            "Active"
        };
        let latest = self
            .latest
            .filter(|at| at.timestamp() > -62135596800)
            .map(|at| at.format("%d.%m %H:%M").to_string())
            .unwrap_or_else(|| "—".to_owned());
        let mut text = format!(
            "Candidates: {}\nModel alerts: {}\nActive-learning samples: {}\n👍 Track: {}\n👎 Ignore: {}\nUnlabeled: {}\nAccepted among labeled: {percent}%\nDataset: {} photos, {} labeled\nTraining photos: 👍 {}/{TRAINING_TARGET} · 👎 {}/{TRAINING_TARGET}\nModel: {model}\nCollection: {collection}\nLatest: {latest}",
            self.total,
            self.alerts,
            self.learning,
            self.watch,
            self.ignore,
            self.total - labeled,
            self.photos,
            self.photo_watch + self.photo_ignore,
            self.photo_watch,
            self.photo_ignore
        );
        if self.legacy > 0 {
            write!(
                text,
                "\nPrevious hand-near-chin candidates: {}",
                self.legacy
            )
            .unwrap();
        }
        text
    }
}

pub(crate) fn report(root: Option<&Path>) -> io::Result<String> {
    match root {
        Some(root) => Ok(summary(root)?.display()),
        None => Ok("Storage unavailable.".into()),
    }
}

pub fn progress(root: &Path) -> io::Result<String> {
    Ok(summary(root)?.progress())
}

fn summary(root: &Path) -> io::Result<Summary> {
    let dir = root.join("face-touch");
    let mut summary = Summary::default();
    match fs::symlink_metadata(&dir) {
        Ok(metadata) if metadata.is_dir() => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(summary),
        Ok(_) => return Err(io::Error::other("invalid dataset directory")),
        Err(e) => return Err(e),
    }
    let models = dir.join("models");
    summary.model = fs::symlink_metadata(&models).is_ok_and(|m| m.is_dir())
        && fs::symlink_metadata(models.join("ChinPinchClassifier.mlmodelc"))
            .is_ok_and(|m| m.is_dir());
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|ext| ext == "json")
            && entry.file_type()?.is_file()
            && let Ok(data) = fs::read(entry.path())
            && let Ok(record) = serde_json::from_slice(&data)
        {
            summary.add(record);
        }
    }
    Ok(summary)
}
