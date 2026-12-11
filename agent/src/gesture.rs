//! On-device reminders for a locally started foreground camera session.
use block2::RcBlock;
use dispatch2::DispatchQueue;
use ifocus_vision::{
    ChinDetector,
    review::{GestureState, Thresholds},
};
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_av_foundation::*;
use objc2_core_media::CMSampleBuffer;
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol};
use std::{
    cell::RefCell,
    error::Error,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

struct Batch {
    detector: ChinDetector,
    model: PathBuf,
    next_frame: Instant,
    scores: Vec<(f64, Option<f64>)>,
    error: Option<String>,
}

define_class!(
    // All callbacks run on the main queue supplied to AVFoundation.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = RefCell<Batch>]
    struct Frames;
    unsafe impl NSObjectProtocol for Frames {}
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Frames {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        unsafe fn accept(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            let mut batch = self.ivars().borrow_mut();
            let now = Instant::now();
            if now < batch.next_frame || batch.scores.len() == 3 || batch.error.is_some() { return; }
            batch.next_frame = now + Duration::from_millis(500);
            let Batch { detector, model, .. } = &mut *batch;
            match detector.analyze_sample(sample, model) {
                Ok(frame) => batch.scores.push((frame.pinch.map_or(0., |p| p.score), frame.watch_probability)),
                Err(error) => batch.error = Some(error),
            }
        }
    }
);

fn camera_access(active: &impl Fn() -> bool) -> Result<bool, &'static str> {
    // AVFoundation copies the block and may invoke it on a background queue.
    unsafe {
        let video = AVMediaTypeVideo.ok_or("video capture unavailable")?;
        match AVCaptureDevice::authorizationStatusForMediaType(video) {
            AVAuthorizationStatus::Authorized => Ok(true),
            AVAuthorizationStatus::NotDetermined => {
                let (send, recv) = mpsc::channel();
                let block = RcBlock::new(move |allow: Bool| {
                    let _ = send.send(allow.as_bool());
                });
                AVCaptureDevice::requestAccessForMediaType_completionHandler(video, &block);
                while active() {
                    match recv.try_recv() {
                        Ok(true) => return Ok(true),
                        Ok(false) => {
                            return Err("camera access denied in macOS Privacy & Security");
                        }
                        Err(mpsc::TryRecvError::Disconnected) => {
                            return Err("camera authorization interrupted");
                        }
                        Err(mpsc::TryRecvError::Empty) => crate::workspace::pump(0.1),
                    }
                }
                Ok(false)
            }
            _ => Err("camera access denied in macOS Privacy & Security"),
        }
    }
}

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
    let _app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    if !camera_access(&active)? || !active() {
        return Ok(());
    }
    let state = Batch {
        detector,
        model: model.into(),
        next_frame: Instant::now(),
        scores: Vec::with_capacity(3),
        error: None,
    };
    let frames: Retained<Frames> = unsafe {
        msg_send![
            super(Frames::alloc(mtm).set_ivars(RefCell::new(state))),
            init
        ]
    };
    let (session, output) = unsafe {
        let device = AVCaptureDevice::defaultDeviceWithMediaType(
            AVMediaTypeVideo.ok_or("video capture unavailable")?,
        )
        .ok_or("no camera available")?;
        let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
            .map_err(|e| e.to_string())?;
        let session = AVCaptureSession::new();
        if !session.canAddInput(&input) {
            return Err("camera input unavailable".into());
        }
        session.addInput(&input);
        let output = AVCaptureVideoDataOutput::new();
        if !session.canAddOutput(&output) {
            return Err("camera output unavailable".into());
        }
        output.setAlwaysDiscardsLateVideoFrames(true);
        session.addOutput(&output);
        output.setSampleBufferDelegate_queue(
            Some(ProtocolObject::from_ref(&*frames)),
            Some(DispatchQueue::main()),
        );
        (session, output)
    };
    let mut gestures = GestureState::default();
    let mut last_signal: Option<Instant> = None;
    let start = Instant::now();
    let result = (|| -> Result<(), Box<dyn Error>> {
        while active() {
            let tick = Instant::now();
            {
                let mut b = frames.ivars().borrow_mut();
                b.scores.clear();
                b.next_frame = tick + Duration::from_millis(750);
            }
            unsafe { session.startRunning() };
            let deadline = Instant::now() + Duration::from_secs(18);
            let candidate = loop {
                if !active() {
                    return Ok(());
                }
                crate::workspace::pump(0.05);
                let mut b = frames.ivars().borrow_mut();
                if let Some(err) = b.error.take() {
                    return Err(err.into());
                }
                if b.scores.len() == 3 {
                    break policy.select(&b.scores, true);
                }
                if Instant::now() >= deadline {
                    return Err("camera did not deliver three frames".into());
                }
            };
            unsafe { session.stopRunning() };
            let now = Instant::now();
            let elapsed = now.duration_since(start);
            let decision =
                gestures.observe(candidate, true, elapsed, Duration::ZERO, Duration::ZERO);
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
    })();
    unsafe {
        session.stopRunning();
        output.setSampleBufferDelegate_queue(None, None);
    }
    result
}
