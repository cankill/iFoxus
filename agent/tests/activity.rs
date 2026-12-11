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

#[test]
fn presence_reports_match_go() {
    if std::env::var("TZ").as_deref() != Ok("UTC") {
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "presence_reports_match_go"])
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
    for (action, case) in [
        ("presence-report-day", "day"),
        ("presence-report-week", "week"),
        ("presence-report-prev|1:1", "empty"),
        ("presence-report-next|1:0", "day"),
    ] {
        let update = json!({"callback_query":{"id":"cb","from":{"id":1},"message":{"chat":{"id":1},"message_id":2},"data":format!("\u{c}{action}")}});
        let calls = handle(&history, &[1], now, &update).unwrap();
        let expected: Value = serde_json::from_slice(
            &fs::read(root.join(format!("golden/presence-{case}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(calls[0].method, "answerCallbackQuery");
        assert_eq!(calls[1].method, "editMessageText");
        assert_eq!(calls[1].body["rich_message"], expected);
    }
}

#[test]
fn schedule_after_midnight_uses_the_previous_weekday_and_reads_updates() {
    let temp = tempfile::tempdir().unwrap();
    let history = History::load(temp.path()).unwrap();
    let file = temp.path().join("presence-settings.json");
    let query = json!({"message":{"from":{"id":10},"chat":{"id":10},"text":"/presence_status"}});
    let text = |day, hour| {
        let now = Local.with_ymd_and_hms(2026, 11, day, hour, 30, 0).unwrap();
        let calls = handle(&history, &[10], now, &query).unwrap();
        calls[0].body["rich_message"]["blocks"][1]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(text(12, 1), "No saved presence schedule.");
    fs::write(&file,r#"{"version":1,"policy":{"enabled":true,"mode":"daily","start_minute":1200,"end_minute":120,"work_days":[3]}}"#).unwrap();
    assert_eq!(
        text(12, 1),
        "Saved setting: On\nScheduled now: Yes\nSchedule: 20:00 - 02:00\nDays: Wed"
    );
    assert!(text(12, 2).contains("Scheduled now: No"));
    fs::write(
        &file,
        r#"{"version":1,"policy":{"enabled":true,"mode":"until","until":"2026-11-01T12:00:00Z"}}"#,
    )
    .unwrap();
    assert!(text(12, 1).contains("Scheduled now: No"));
}
