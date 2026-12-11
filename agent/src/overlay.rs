//! Transient, click-through gesture cue on the display containing the pointer.
use objc2::MainThreadOnly;
use objc2_app_kit::*;
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, ns_string};
use std::time::Instant;

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w.max(0.), h.max(0.)))
}

pub(crate) fn show(mtm: MainThreadMarker) -> Result<(), &'static str> {
    let pointer = NSEvent::mouseLocation();
    let screen = NSScreen::screens(mtm)
        .iter()
        .find(|s| {
            let f = s.frame();
            (f.origin.x..f.origin.x + f.size.width).contains(&pointer.x)
                && (f.origin.y..f.origin.y + f.size.height).contains(&pointer.y)
        })
        .or_else(|| NSScreen::mainScreen(mtm))
        .ok_or("no display for gesture reminder")?;
    let frame = screen.frame();
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setFrame_display(frame, false);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel.setIgnoresMouseEvents(true);
    panel.setHidesOnDeactivate(false);
    panel.setLevel(NSStatusWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    let content = panel.contentView().ok_or("missing panel content view")?;
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(1., 0.31, 0.08, 0.96);
    let w = frame.size.width;
    let h = frame.size.height;
    let border = NSBox::initWithFrame(NSBox::alloc(mtm), rect(7., 7., w - 14., h - 14.));
    border.setBoxType(NSBoxType::Custom);
    border.setTitlePosition(NSTitlePosition::NoTitle);
    border.setBorderColor(&color);
    border.setBorderWidth(12.);
    border.setFillColor(&NSColor::clearColor());
    border.setCornerRadius(18.);
    content.addSubview(&border);
    let pill = NSBox::initWithFrame(NSBox::alloc(mtm), rect((w - 250.) / 2., h - 74., 250., 44.));
    pill.setBoxType(NSBoxType::Custom);
    pill.setTitlePosition(NSTitlePosition::NoTitle);
    pill.setFillColor(&color);
    pill.setBorderWidth(0.);
    pill.setCornerRadius(18.);
    content.addSubview(&pill);
    let label = NSTextField::labelWithString(ns_string!("Рука у подбородка"), mtm);
    label.setFont(Some(&NSFont::boldSystemFontOfSize(18.)));
    label.setTextColor(Some(&NSColor::whiteColor()));
    label.sizeToFit();
    let size = label.frame().size;
    label.setFrameOrigin(NSPoint::new(
        (w - size.width) / 2.,
        h - 52. - size.height / 2.,
    ));
    content.addSubview(&label);
    let start = Instant::now();
    panel.setAlphaValue(0.12);
    panel.orderFrontRegardless();
    loop {
        let progress = start.elapsed().as_secs_f64() / 1.2;
        if progress >= 1. {
            break;
        }
        panel.setAlphaValue(0.12 + 0.88 * (std::f64::consts::TAU * progress).sin().powi(2));
        crate::workspace::pump(0.05);
    }
    panel.orderOut(None);
    Ok(())
}
