//! On-device reminders for a locally started foreground camera session.
use ifocus_vision::{
    ChinDetector,
    review::{GestureState, Thresholds},
};
use objc2_foundation::MainThreadMarker;
use std::{
    cell::RefCell,
    error::Error,
    path::Path,
    rc::Rc,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
pub(crate) fn run(
    model: &Path,
    setting: impl Fn(&str) -> Option<String>,
) -> Result<(), Box<dyn Error>> {
    if !crate::session::local_terminal() {
        return Err("start the gesture session in Terminal on this Mac".into());
    }
    let mtm = MainThreadMarker::new().ok_or("camera session requires the main thread")?;
    let number = |name, fallback| {
        setting(name)
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(fallback)
    };
    let policy = Thresholds::from_percent(
        number("FACE_TOUCH_THRESHOLD_PERCENT", 80),
        number("FACE_TOUCH_MODEL_THRESHOLD_PERCENT", 80),
        number("FACE_TOUCH_ACTIVE_LEARNING_MIN_PERCENT", 40),
    );
    let seconds = |name, default, min| {
        let n = number(name, default);
        Duration::from_secs(u64::from(if n >= min { n } else { default }))
    };
    let interval = seconds("FACE_TOUCH_INTERVAL_SECONDS", 10, 5);
    let visual_wait = seconds("FACE_TOUCH_VISUAL_COOLDOWN_SECONDS", 20, 1);
    if setting("FACE_TOUCH_VISUAL_SIGNAL_ENABLED")
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "f"))
    {
        return Err("gesture reminders are disabled in the configuration".into());
    }
    let mut detector = ChinDetector::default();
    detector.load_model(model)?;
    let stop = crate::workspace::stop_flag()?;
    let active = || !stop.load(Ordering::Relaxed) && crate::session::local_terminal();
    eprintln!("iFocus uses the camera for on-device chin gesture reminders. Press Ctrl-C to stop.");
    let scores = Rc::new(RefCell::new(Vec::with_capacity(3)));
    let output = Rc::clone(&scores);
    let model = model.to_path_buf();
    let Some(camera) = crate::camera::Camera::open(&active, move |sample| {
        let frame = detector.analyze_sample(sample, &model)?;
        output
            .borrow_mut()
            .push((frame.pinch.map_or(0., |p| p.score), frame.watch_probability));
        Ok(())
    })?
    else {
        return Ok(());
    };
    let mut gestures = GestureState::default();
    let mut last_signal: Option<Instant> = None;
    let start = Instant::now();
    while active() {
        let tick = Instant::now();
        scores.borrow_mut().clear();
        if !camera.check(&active)? {
            break;
        }
        let candidate = policy.select(&scores.borrow(), true);
        let now = Instant::now();
        let elapsed = now.duration_since(start);
        let decision = gestures.observe(candidate, true, elapsed, Duration::ZERO, Duration::ZERO);
        if let Some(c) = decision.candidate {
            gestures.delivered(c.reason, elapsed);
        }
        if decision.visual_signal
            && last_signal.is_none_or(|last| now.duration_since(last) >= visual_wait)
            && active()
        {
            crate::overlay::show(mtm)?;
            last_signal = Some(now);
        }
        while active() && tick.elapsed() < interval {
            crate::workspace::pump(0.1);
        }
    }
    Ok(())
}
