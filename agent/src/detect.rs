//! Run the packaged detectors on a file chosen by the local user.
use ifocus_vision::{ChinDetector, Pose, analyze_presence};
use serde_json::json;
use std::{error::Error, ffi::OsString, path::PathBuf};

pub(crate) fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn Error>> {
    let usage = "usage: ifocus detect presence [--record-in DATABASE] IMAGE [IMAGE ...] | ifocus detect chin IMAGE [COMPILED_MODEL]";
    let kind = args.next().ok_or(usage)?;
    if kind == "review" {
        return review(args);
    }
    let mut first = args.next().ok_or(usage)?;
    let mut record_in = None;
    if kind == "presence" && first == "--record-in" {
        record_in = Some(PathBuf::from(args.next().ok_or(usage)?));
        first = args.next().ok_or(usage)?;
    }
    let image = PathBuf::from(first);
    if kind == "presence" {
        let mut result = analyze_presence(&image)?;
        let mut frames = 1;
        for path in args {
            let frame = analyze_presence(&PathBuf::from(path))?;
            result.humans = result.humans.max(frame.humans);
            result.faces = result.faces.max(frame.faces);
            frames += 1;
        }
        let mut output =
            json!({"humans":result.humans,"faces":result.faces,"present":result.present()});
        if frames > 1 {
            output["frames"] = frames.into();
        }
        if let Some(root) = record_in {
            crate::session::record_frame_check(&root, chrono::Local::now(), result.present())?;
        }
        println!("{output}");
        return Ok(());
    }
    let model = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err(usage.into());
    }
    let output = if kind == "chin" {
        let result = ChinDetector::default().analyze(&image, model.as_deref())?;
        let pinch = result.pinch.as_ref().map(diagnostics);
        json!({"faces":result.faces,"hands":result.hands,"pinch":pinch,"watch_probability":result.watch_probability})
    } else {
        return Err(usage.into());
    };
    println!("{output}");
    Ok(())
}

fn diagnostics(p: &ifocus_vision::Pinch) -> serde_json::Value {
    json!({
        "score":p.score,
        "pose_mode":match p.pose { Pose::ThumbIndex => "thumb-index", Pose::IndexMiddle => "occluded-thumb-index-middle" },
        "region_x":p.region.origin.x, "region_y":p.region.origin.y,
        "region_width":p.region.size.width, "region_height":p.region.size.height,
        "chin_proximity":p.chin_proximity, "pinch_closeness":p.pinch_closeness,
        "landmark_confidence":p.landmark_confidence, "normalized_tip_distance":p.normalized_tip_distance,
        "hand_scale":p.hand_scale, "thumb_confidence":p.thumb_confidence,
        "index_confidence":p.index_confidence, "middle_confidence":p.middle_confidence,
    })
}

fn review(mut args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn Error>> {
    use ifocus_vision::review::{Reason, Thresholds};
    let usage = "usage: ifocus detect review [--signal | --for-telegram DATABASE] COMPILED_MODEL|- FRAME FRAME [FRAME ...]";
    let model = args.next().ok_or(usage)?;
    let signal = model == "--signal";
    let sharing = model == "--for-telegram";
    let root = if sharing {
        if !crate::session::local_terminal() {
            return Err("start the training submission in Terminal on this Mac".into());
        }
        Some(PathBuf::from(args.next().ok_or(usage)?))
    } else {
        None
    };
    let model = if signal || sharing {
        args.next().ok_or(usage)?
    } else {
        model
    };
    let model = (model != "-").then(|| PathBuf::from(model));
    let settings = crate::load_settings()?;
    let setting = |name: &str| {
        std::env::var(name)
            .ok()
            .or_else(|| settings.get(name).cloned())
    };
    let bot = if sharing {
        Some(crate::bot_config(setting)?)
    } else {
        None
    };
    if let Some((_, admins)) = &bot {
        eprintln!(
            "Submitting a matching frame from the selected files to Telegram administrators {admins:?} for labeling."
        );
    }
    let scratch = if sharing {
        Some(tempfile::tempdir()?)
    } else {
        None
    };
    let mut detector = ChinDetector::default();
    let mut scores = Vec::new();
    let mut frames = Vec::new();
    for (index, image) in args.enumerate() {
        let mut path = PathBuf::from(image);
        if let Some(dir) = &scratch {
            let jpeg = dir.path().join(format!("{index}.jpg"));
            ifocus_vision::training_jpeg(&path, &jpeg)?;
            path = jpeg;
        }
        let frame = detector.analyze(&path, model.as_deref())?;
        scores.push((
            frame.pinch.as_ref().map_or(0., |p| p.score),
            frame.watch_probability,
        ));
        frames.push((path, frame));
    }
    if scores.len() < 2 {
        return Err(usage.into());
    }
    let percent = |name, fallback| {
        setting(name)
            .and_then(|s| s.parse().ok())
            .unwrap_or(fallback)
    };
    let policy = Thresholds::from_percent(
        percent("FACE_TOUCH_THRESHOLD_PERCENT", 80),
        percent("FACE_TOUCH_MODEL_THRESHOLD_PERCENT", 80),
        percent("FACE_TOUCH_ACTIVE_LEARNING_MIN_PERCENT", 40),
    );
    let candidate = policy.select(&scores, model.is_some());
    if signal && model.is_some() && candidate.is_some_and(|c| c.reason == Reason::Alert) {
        let mtm = objc2_foundation::MainThreadMarker::new()
            .ok_or("gesture signal requires the main thread")?;
        objc2_app_kit::NSApplication::sharedApplication(mtm);
        crate::overlay::show(mtm)?;
    }
    if let (Some(root), Some((bot, admins)), Some(c)) = (root, bot, candidate) {
        let (path, detection) = &frames[c.frame];
        let pinch = detection
            .pinch
            .as_ref()
            .ok_or("selected frame has no geometry")?;
        let mut diag = diagnostics(pinch);
        if let Some(p) = detection.watch_probability {
            diag["classifier"] = "chin-pinch-classifier-v1".into();
            diag["classifier_probability"] = p.into();
        }
        if path.metadata()?.len() > 10_000_000 {
            return Err("training JPEG exceeds 10 MB".into());
        }
        let photo = std::fs::read(path)?;
        let reason = match c.reason {
            Reason::Alert => "model-alert",
            Reason::ActiveLearning => "active-learning",
        };
        crate::labels::submit(&root, &bot, &admins, &photo, pinch.score, diag, reason)?;
    }
    let selected = candidate.map(|c| {
        let reason = match c.reason {
            Reason::Alert => "model-alert",
            Reason::ActiveLearning => "active-learning",
        };
        json!({"frame": c.frame, "review_reason": reason})
    });
    println!("{}", json!({"candidate": selected}));
    Ok(())
}
