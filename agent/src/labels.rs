//! Relabel an existing event and its Swift trainer metadata.
use chrono::{DateTime, Local, SecondsFormat};
use ifocus::{ApiCall, authorized, label_progress};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const JOURNAL: &str = ".ifocus-label-pending";
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}
fn regular(path: &Path) -> io::Result<Value> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("invalid label metadata"));
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        return Err(io::Error::other("label metadata is too large"));
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn publish(dir: &Path, event: &Value) -> io::Result<()> {
    let id = event["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or_else(|| io::Error::other("invalid event id"))?;
    if !matches!(event["label"].as_str(), Some("watch" | "ignore")) {
        return Err(io::Error::other("invalid label"));
    }
    let bytes = serde_json::to_vec_pretty(event)?;
    if event["image_file"].as_str().is_some_and(|s| !s.is_empty()) {
        let images = dir.join("images");
        if !fs::symlink_metadata(&images)?.is_dir() {
            return Err(io::Error::other("invalid dataset directory"));
        }
        crate::tracking::atomic_write(&images.join(format!("{id}.json")), &bytes)?;
    }
    crate::tracking::atomic_write(&dir.join(format!("{id}.json")), &bytes)?;
    fs::remove_file(dir.join(JOURNAL))
}
fn recover_locked(dir: &Path) -> io::Result<()> {
    match regular(&dir.join(JOURNAL)) {
        Ok(event) => publish(dir, &event),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
fn lock(dir: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)?;
    file.lock()?;
    Ok(file)
}
pub(crate) fn recover(root: &Path) -> io::Result<()> {
    let dir = root.join("face-touch");
    match lock(&dir) {
        Ok(_guard) => recover_locked(&dir),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
fn set(root: &Path, id: &str, label: &str, now: DateTime<Local>) -> io::Result<Value> {
    let dir = root.join("face-touch");
    let _guard = lock(&dir)?;
    recover_locked(&dir)?;
    let mut event = regular(&dir.join(format!("{id}.json")))?;
    if event["id"] != id {
        return Err(io::Error::other("event id does not match its filename"));
    }
    if event["label"] != label {
        event["label"] = label.into();
        event["labeled_at"] = now.to_rfc3339_opts(SecondsFormat::Secs, false).into();
    }
    crate::tracking::atomic_write(&dir.join(JOURNAL), &serde_json::to_vec(&event)?)?;
    publish(&dir, &event)?;
    Ok(event)
}

pub(crate) fn handle(root: &Path, admins: &[i64], update: &Value) -> Option<Vec<ApiCall>> {
    let cb = &update["callback_query"];
    let data = cb["data"].as_str()?;
    let (action, data) = data.split_once('|').unwrap_or((data, ""));
    if action != "\u{c}face-touch-label" {
        return None;
    }
    if !authorized(admins, update) {
        return Some(vec![]);
    }
    let callback_id = cb["id"].as_str()?;
    let answer = |text: &str, alert: bool| {
        let mut body = json!({"callback_query_id":callback_id,"text":text});
        if alert {
            body["show_alert"] = true.into();
        }
        ApiCall {
            method: "answerCallbackQuery",
            chart_png: None,
            body,
        }
    };
    let Some((id, label)) = data
        .split_once(':')
        .filter(|(id, v)| valid_id(id) && matches!(*v, "watch" | "ignore"))
    else {
        return Some(vec![answer("Invalid label", true)]);
    };
    let Ok(event) = set(root, id, label, Local::now()) else {
        return Some(vec![answer("Could not save label", true)]);
    };
    let msg = &cb["message"];
    let photo = msg["rich_message"]["blocks"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "photo"))
        .map(|block| &block["photo"])
        .unwrap_or(&msg["photo"]);
    let Some(file) = photo
        .as_array()
        .and_then(|sizes| sizes.last())
        .and_then(|size| size["file_id"].as_str())
        .filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
    else {
        return Some(vec![answer(
            "Label saved, but the photo is unavailable",
            true,
        )]);
    };
    let Ok(progress) = label_progress(root) else {
        return Some(vec![answer(
            "Label saved, but progress is unavailable",
            true,
        )]);
    };
    let (text, icon) = if label == "watch" {
        ("Saved: hair-plucking pose", "✅")
    } else {
        ("Saved: other gesture", "❌")
    };
    let mut calls = vec![answer(text, false)];
    if let (Some(chat), Some(message)) = (msg["chat"]["id"].as_i64(), msg["message_id"].as_i64()) {
        let title = if event["review_reason"] == "active-learning" {
            "Training sample"
        } else {
            "Pinch near chin"
        };
        let diag = &event["diagnostics"];
        let (caption, score) = if diag["classifier"].as_str().is_some_and(|s| !s.is_empty()) {
            ("Model confidence", diag["classifier_probability"].as_f64())
        } else {
            ("Geometry score", event["score"].as_f64())
        };
        let caption = format!(
            "{title}\n{caption}: {}%\n{progress}",
            (score.unwrap_or_default() * 100.).round()
        );
        let rich = json!({"blocks":[{"type":"photo","photo":{"type":"photo","media":file},"caption":{"text":caption}},{"type":"buttons","align":"right","buttons":[{"text":icon,"disabled":{}}]}]});
        calls.push(ApiCall {
            method: "editMessageText",
            chart_png: None,
            body: json!({"chat_id":chat,"message_id":message,"rich_message":rich}),
        });
    }
    Some(calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callbacks_preserve_trainer_records_and_reuse_the_shared_photo() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("face-touch");
        let images = dir.join("images");
        fs::create_dir_all(&images).unwrap();
        let event = json!({"id":"abc","image_file":"images/abc.jpg","score":0.83,"detector":"pinch-near-chin-v2","label":"pending","captured_at":"2026-11-12T13:00:00Z","extra":"preserved"});
        fs::write(dir.join("abc.json"), event.to_string()).unwrap();
        let query = |id: i64, data: &str| json!({"callback_query":{"id":"cb","from":{"id":id},"data":format!("\u{c}face-touch-label|{data}"),"message":{"chat":{"id":1},"message_id":2,"rich_message":{"blocks":[{"type":"photo","photo":[{"file_id":"small"},{"file_id":"shared_full"}]}]}}}});
        assert!(
            handle(root, &[1], &query(2, "abc:watch"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            handle(root, &[1], &query(1, "../abc:watch")).unwrap()[0].body["text"],
            "Invalid label"
        );
        assert_eq!(regular(&dir.join("abc.json")).unwrap(), event);
        let calls = handle(root, &[1], &query(1, "abc:watch")).unwrap();
        assert_eq!(calls[0].body["text"], "Saved: hair-plucking pose");
        assert!(calls[1].chart_png.is_none());
        let block = &calls[1].body["rich_message"]["blocks"][0];
        assert_eq!(block["photo"]["media"], "shared_full");
        assert!(
            block["caption"]["text"]
                .as_str()
                .unwrap()
                .contains("Labeled: 1/1")
        );
        let saved = regular(&dir.join("abc.json")).unwrap();
        assert_eq!(saved["extra"], "preserved");
        assert_eq!(saved["label"], "watch");
        assert_eq!(saved, regular(&images.join("abc.json")).unwrap());
        fs::remove_file(images.join("abc.json")).unwrap();
        handle(root, &[1], &query(1, "abc:watch")).unwrap();
        assert_eq!(saved, regular(&images.join("abc.json")).unwrap());
        let mut pending = saved.clone();
        pending["label"] = "ignore".into();
        fs::write(dir.join(JOURNAL), pending.to_string()).unwrap();
        recover(root).unwrap();
        assert_eq!(regular(&dir.join("abc.json")).unwrap(), pending);
        assert_eq!(regular(&images.join("abc.json")).unwrap(), pending);
        assert!(!dir.join(JOURNAL).exists());
    }

    #[test]
    #[ignore = "uses the Swift trainer, Apple Vision and Create ML"]
    fn swift_trains_on_rust_labels_and_rust_loads_the_compiled_model() {
        use std::process::Command;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let dataset = root.join("face-touch");
        let images = dataset.join("images");
        fs::create_dir_all(&images).unwrap();
        for i in 0..60 {
            let id = format!("sample{i}");
            let (fixture, label) = if i % 2 == 0 {
                ("pinch.jpg", "watch")
            } else {
                ("cool-pinch.jpg", "ignore")
            };
            let image = format!("images/{id}.jpg");
            let event = json!({"id":id,"captured_at":"2026-11-12T13:00:00.123456789Z","image_file":image,"label":"pending","detector":"pinch-near-chin-v2"});
            fs::write(dataset.join(format!("{id}.json")), event.to_string()).unwrap();
            fs::copy(
                project.join("tests/fixtures").join(fixture),
                dataset.join(&image),
            )
            .unwrap();
            set(root, &id, label, Local::now()).unwrap();
        }
        let trainer = root.join("trainer");
        assert!(
            Command::new("xcrun")
                .args(["swiftc", "-module-cache-path"])
                .arg(root.join("module-cache"))
                .arg(project.join("tools/facetouch-trainer/main.swift"))
                .arg("-o")
                .arg(&trainer)
                .status()
                .unwrap()
                .success()
        );
        let output = root.join("training");
        assert!(
            Command::new(trainer)
                .arg(&dataset)
                .arg(&output)
                .status()
                .unwrap()
                .success()
        );
        let model = output.join("ChinPinchClassifier.mlmodelc");
        let mut detector = ifocus_vision::ChinDetector::default();
        for (fixture, expected) in [("pinch.jpg", true), ("cool-pinch.jpg", false)] {
            let frame = detector
                .analyze(&project.join("tests/fixtures").join(fixture), Some(&model))
                .unwrap();
            assert_eq!(frame.meets_thresholds(0.6, Some(0.8)), expected);
        }
    }
}
