use chrono::{Local, TimeZone};
use ifocus::{History, handle};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[test]
fn activity_reports_match_go() {
    // Absolute presence timestamps in the shared reference database are in UTC.
    if std::env::var("TZ").as_deref() != Ok("UTC") {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "activity_reports_match_go"])
                .env("TZ", "UTC")
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let history = History::load(root.join("archive")).unwrap();
    let now = Local.with_ymd_and_hms(2026, 11, 12, 14, 20, 0).unwrap();
    for (case, action) in [
        ("empty", "/activity"),
        ("presence", "activity-prev|0:1"),
        ("exact", "activity-next|0:2"),
        ("buckets", "activity-prev|0:26"),
        ("day", "activity-daily"),
        ("week", "activity-weekly"),
    ] {
        let update = if action.starts_with('/') {
            json!({"message":{"from":{"id":1},"chat":{"id":1},"text":action}})
        } else {
            json!({"callback_query":{"id":"cb","from":{"id":1},"message":{"chat":{"id":1},"message_id":2},"data":format!("\u{c}{action}")}})
        };
        let calls = handle(&history, &[1], now, &update).unwrap();
        let reply = calls.last().unwrap();
        assert_eq!(
            reply.method,
            if case == "empty" {
                "sendRichMessage"
            } else {
                "editMessageText"
            }
        );
        let golden: Value = serde_json::from_slice(
            &fs::read(root.join("golden").join(format!("activity-{case}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(reply.body["rich_message"], golden, "{case}");
        if case == "empty" {
            assert!(reply.chart_png.is_none());
            continue;
        }
        let png = reply.chart_png.as_ref().unwrap();
        let picture = resvg::tiny_skia::Pixmap::decode_png(png).unwrap();
        assert_eq!((picture.width(), picture.height()), (900, 900));
        // Check data inside the circle, excluding legends and text.
        let count = |rgb: [u8; 3]| {
            (80..820)
                .flat_map(|y| (80..820).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let pixel = picture.pixel(x, y).unwrap();
                    [pixel.red(), pixel.green(), pixel.blue()] == rgb
                })
                .count()
        };
        if case == "presence" {
            assert!(count([22, 163, 74]) > 0);
            assert_eq!(count([59, 130, 246]), 0);
        } else {
            assert!(count([59, 130, 246]) > 0);
            assert!(count([249, 115, 22]) > 0);
        }
        if case == "buckets" {
            assert!(count([16, 185, 129]) > 0);
        }
    }
}
