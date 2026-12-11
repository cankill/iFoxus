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
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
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

pub(crate) fn track(root: &Path) -> io::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&stop))?;
    flag::register(SIGTERM, Arc::clone(&stop))?;
    let mut session = Session::open(root, Local::now())?;
    let workspace = NSWorkspace::sharedWorkspace();
    let center = workspace.notificationCenter();
    let (sender, changes) = mpsc::channel::<(DateTime<Local>, Option<AppInfo>)>();
    let observer = block2::RcBlock::new(move |note: NonNull<NSNotification>| {
        let at = Local::now();
        // AppKit owns the notification for the duration of this callback.
        let app = unsafe { note.as_ref() }
            .userInfo()
            .and_then(|info| info.objectForKey(unsafe { NSWorkspaceApplicationKey }))
            .and_then(|obj| obj.downcast::<NSRunningApplication>().ok())
            .and_then(|app| app_info(&app));
        let _ = sender.send((at, app));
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
    let result = (|| -> io::Result<()> {
        let active = workspace
            .frontmostApplication()
            .and_then(|app| app_info(&app));
        session.activate(active.as_ref(), Local::now())?;
        eprintln!("Recording foreground application time locally. Press Ctrl-C to finish.");
        let run_loop = NSRunLoop::mainRunLoop();
        let mut last_flush = Instant::now();
        loop {
            autoreleasepool(|_| run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.25)));
            for (at, app) in changes.try_iter() {
                session.activate(app.as_ref(), at)?;
            }
            if stop.load(Ordering::Relaxed) {
                return session.flush(Local::now());
            }
            if last_flush.elapsed() >= Duration::from_secs(30) {
                session.flush(Local::now())?;
                last_flush = Instant::now();
            }
        }
    })();
    // Remove the exact observer returned by the registration above.
    unsafe { center.removeObserver((*token).as_ref()) };
    result
}
