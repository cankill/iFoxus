//! Three transient samples from the video input during a local session.
use block2::RcBlock;
use dispatch2::DispatchQueue;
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
    sync::mpsc,
    time::{Duration, Instant},
};

type Analyze = Box<dyn FnMut(&CMSampleBuffer) -> Result<(), String>>;

struct Batch {
    analyze: Analyze,
    next_frame: Instant,
    count: u8,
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
            if now < batch.next_frame || batch.count == 3 || batch.error.is_some() { return; }
            batch.next_frame = now + Duration::from_millis(500);
            match (batch.analyze)(sample) {
                Ok(()) => batch.count += 1,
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

pub(crate) struct Camera {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    frames: Retained<Frames>,
}

impl Camera {
    pub(crate) fn open(
        active: &impl Fn() -> bool,
        analyze: impl FnMut(&CMSampleBuffer) -> Result<(), String> + 'static,
    ) -> Result<Option<Self>, Box<dyn Error>> {
        if !crate::session::local_terminal() || !active() {
            return Ok(None);
        }
        let mtm = MainThreadMarker::new().ok_or("camera session requires the main thread")?;
        let _app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        if !camera_access(active)? || !active() {
            return Ok(None);
        }
        let state = Batch {
            analyze: Box::new(analyze),
            next_frame: Instant::now(),
            count: 3,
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

        Ok(Some(Self {
            session,
            output,
            frames,
        }))
    }

    pub(crate) fn check(&self, active: &impl Fn() -> bool) -> Result<bool, Box<dyn Error>> {
        if !active() {
            return Ok(false);
        }
        unsafe { self.session.startRunning() };
        let start = Instant::now();
        {
            let mut batch = self.frames.ivars().borrow_mut();
            batch.count = 0;
            batch.error = None;
            batch.next_frame = start + Duration::from_millis(750);
        }
        let result = loop {
            if !active() {
                break Ok(false);
            }
            crate::workspace::pump(0.05);
            let mut batch = self.frames.ivars().borrow_mut();
            if let Some(err) = batch.error.take() {
                break Err(err.into());
            }
            if batch.count == 3 {
                break Ok(true);
            }
            if start.elapsed() >= Duration::from_secs(18) {
                break Err("camera did not deliver three frames".into());
            }
        };
        self.frames.ivars().borrow_mut().count = 3;
        unsafe { self.session.stopRunning() };
        result
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        unsafe {
            self.session.stopRunning();
            self.output.setSampleBufferDelegate_queue(None, None);
        }
    }
}

/// Accumulate only the person-detected flag for one scheduled check.
#[derive(Default)]
pub(crate) struct PresenceProbe {
    camera: Option<Camera>,
    seen: std::rc::Rc<std::cell::Cell<bool>>,
    unavailable: bool,
}

impl PresenceProbe {
    pub(crate) fn observe(&mut self, active: impl Fn() -> bool) -> Option<u8> {
        match self.check(&active) {
            Ok(false) => None,
            Ok(true) => {
                self.unavailable = false;
                Some(if self.seen.get() { 1 } else { 2 })
            }
            Err(err) => {
                if !self.unavailable {
                    eprintln!("Presence camera unavailable: {err}");
                }
                self.unavailable = true;
                self.camera = None;
                Some(3)
            }
        }
    }

    fn check(&mut self, active: &impl Fn() -> bool) -> Result<bool, Box<dyn Error>> {
        self.seen.set(false);
        if self.camera.is_none() {
            let seen = std::rc::Rc::clone(&self.seen);
            self.camera = Camera::open(active, move |sample| {
                let present = ifocus_vision::presence_in_sample(sample)?.present();
                seen.set(seen.get() || present);
                Ok(())
            })?;
        }
        match &self.camera {
            Some(device) => device.check(active),
            None => Ok(false),
        }
    }
}
