use crate::tracking::Session;
use chrono::{DateTime, Local};
use ifocus::AppInfo;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey,
    NSWorkspaceDidActivateApplicationNotification,
};
use objc2_foundation::{
    NSBundle, NSDate, NSNotification, NSOperationQueue, NSRunLoop, NSString, ns_string,
};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    io,
    path::Path,
    ptr::NonNull,
    sync::{Arc, atomic::AtomicBool, mpsc},
    time::{Duration, Instant},
};

fn app_info(app: &NSRunningApplication) -> Option<AppInfo> {
    let id = app.bundleIdentifier()?.to_string();
    let url = app.bundleURL();
    let bundle = url.as_ref().and_then(|url| NSBundle::bundleWithURL(url));
    let field = |key: &NSString| {
        bundle
            .as_ref()
            .and_then(|bundle| bundle.objectForInfoDictionaryKey(key))
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    Some(AppInfo {
        bundle_id: id,
        name: field(ns_string!("CFBundleName")),
        path: url
            .and_then(|u| u.path())
            .map(|s| s.to_string())
            .unwrap_or_default(),
        version: field(ns_string!("CFBundleShortVersionString")),
    })
}

pub(crate) fn stop_flag() -> io::Result<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&stop))?;
    flag::register(SIGTERM, Arc::clone(&stop))?;
    Ok(stop)
}

pub(crate) struct ActivationObserver(
    objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2::runtime::NSObjectProtocol>>,
);
impl ActivationObserver {
    pub fn watch(
        callback: impl Fn(DateTime<Local>, Option<AppInfo>) + Send + Sync + 'static,
    ) -> Self {
        let workspace = NSWorkspace::sharedWorkspace();
        let center = workspace.notificationCenter();
        let observer = block2::RcBlock::new(move |note: NonNull<NSNotification>| {
            let at = Local::now();
            // AppKit owns the notification for the duration of this callback.
            let app = unsafe { note.as_ref() }
                .userInfo()
                .and_then(|info| info.objectForKey(unsafe { NSWorkspaceApplicationKey }))
                .and_then(|obj| obj.downcast::<NSRunningApplication>().ok())
                .and_then(|app| app_info(&app));
            callback(at, app);
        });
        // AppKit delivers on the main queue. The block captures a thread-safe sender.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidActivateApplicationNotification),
                None,
                Some(&NSOperationQueue::mainQueue()),
                &observer,
            )
        };
        Self(token)
    }
}
impl Drop for ActivationObserver {
    fn drop(&mut self) {
        unsafe {
            NSWorkspace::sharedWorkspace()
                .notificationCenter()
                .removeObserver((*self.0).as_ref())
        };
    }
}

pub(crate) fn pump(seconds: f64) {
    autoreleasepool(|_| {
        NSRunLoop::mainRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds))
    });
}

pub(crate) fn track(root: &Path, activity: bool, stopped: impl FnMut() -> bool) -> io::Result<()> {
    let mut session = Session::open(root, Local::now())?;
    let workspace = NSWorkspace::sharedWorkspace();
    let (sender, changes) = mpsc::channel();
    let _observer = ActivationObserver::watch(move |at, app| {
        let _ = sender.send((at, app));
    });
    let active = workspace
        .frontmostApplication()
        .and_then(|app| app_info(&app));
    session.activate(active.as_ref(), Local::now())?;
    eprintln!("Recording foreground application time locally.");
    let mut sampler = activity.then(crate::input::Sampler::new);
    if activity {
        eprintln!(
            "Recording keyboard and mouse activity counts locally while macOS Input Monitoring is enabled."
        );
        if !objc2_core_graphics::CGPreflightListenEventAccess() {
            objc2_core_graphics::CGRequestListenEventAccess();
        }
    }
    run_session(&mut session, &changes, stopped, || {
        pump(0.25);
        let now = Local::now();
        if let Some(sampler) = sampler.as_mut() {
            sampler.poll(root, now)?;
        }
        Ok(now)
    })?;
    if let Some(sampler) = sampler.as_mut() {
        sampler.flush(root)?;
    }
    Ok(())
}

fn run_session(
    session: &mut Session,
    changes: &mpsc::Receiver<(DateTime<Local>, Option<AppInfo>)>,
    mut stopped: impl FnMut() -> bool,
    mut pump: impl FnMut() -> io::Result<DateTime<Local>>,
) -> io::Result<()> {
    let mut last_flush = Instant::now();
    loop {
        let now = pump()?;
        for (at, app) in changes.try_iter() {
            session.activate(app.as_ref(), at)?;
        }
        if stopped() {
            return session.flush(now);
        }
        if last_flush.elapsed() >= Duration::from_secs(30) {
            session.flush(now)?;
            last_flush = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, TimeZone};
    use ifocus::{History, Period};
    use std::sync::atomic::Ordering;

    #[test]
    fn stop_before_first_checkpoint_flushes_the_last_activation() {
        let root = tempfile::tempdir().unwrap();
        let start = Local.timestamp_opt(1_800_000_000, 0).unwrap();
        let mut session = Session::open(root.path(), start).unwrap();
        let (sender, changes) = mpsc::channel();
        let app = AppInfo {
            bundle_id: "example.Editor".into(),
            ..Default::default()
        };
        sender.send((start, Some(app))).unwrap();
        let stop = AtomicBool::new(false);
        run_session(
            &mut session,
            &changes,
            || stop.load(Ordering::Relaxed),
            || {
                stop.store(true, Ordering::Relaxed);
                Ok(start + TimeDelta::milliseconds(1600))
            },
        )
        .unwrap();
        let apps = History::load(root.path())
            .unwrap()
            .report(start, Period::Hour, 0)
            .unwrap()
            .apps;
        assert_eq!(apps, [("Editor".to_owned(), 1600)]);
    }
}
