use chrono::{Local, TimeZone};
use ifocus::{History, Period};

#[test]
fn skips_empty_hours_and_displays_legacy_milliseconds() {
    let archive =
        History::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/archive"))
            .unwrap();
    let now = Local.with_ymd_and_hms(2026, 11, 12, 14, 20, 0).unwrap();
    let report = archive.report(now, Period::Hour, 2).unwrap();
    assert_eq!(report.apps, vec![("Editor".to_owned(), 63005)]);
    assert_eq!(report.sites, vec![("example.org".to_owned(), 65000)]);
    assert_eq!((report.older, report.newer), (Some(26), None));
}

use ifocus::handle;
use serde_json::{Value, json};

fn command(user: i64, text: &str) -> Value {
    json!({"message":{"from":{"id":user},"chat":{"id":user},"text":text}})
}

fn callback(user: i64, data: &str) -> Value {
    json!({"callback_query":{"id":"cb","from":{"id":user},"message":{"message_id":7,"chat":{"id":user}},"data":data}})
}

#[test]
fn telegram_payloads_match_the_go_reference() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let history = History::load(root.join("archive")).unwrap();
    let now = Local.with_ymd_and_hms(2026, 11, 12, 14, 20, 0).unwrap();
    for (case, update, edit) in [
        ("empty", command(19, " /STATS@ArchiveBot "), false),
        ("hour", callback(19, "\u{c}stat-prev|2"), true),
        ("older", callback(19, "\u{c}stat-prev|26"), true),
        ("hour", callback(19, "\u{c}stat-next|2"), true),
        ("day", command(19, "/daily"), false),
        ("day", callback(19, "\u{c}hub-daily"), true),
        ("week", command(19, "/weekly"), false),
        ("sites", callback(19, "\u{c}sites-prev|2"), true),
    ] {
        let expected: Value = serde_json::from_slice(
            &std::fs::read(root.join("golden").join(format!("{case}.json"))).unwrap(),
        )
        .unwrap();
        let calls = handle(&history, &[19], now, &update).unwrap();
        assert_eq!(calls.len(), if edit { 2 } else { 1 });
        let actual = calls.last().unwrap();
        if edit {
            assert_eq!(calls[0].method, "answerCallbackQuery");
            assert_eq!(calls[0].body, json!({"callback_query_id":"cb"}));
            assert_eq!(actual.body["message_id"], 7);
        }
        assert_eq!(
            actual.method,
            if edit {
                "editMessageText"
            } else {
                "sendRichMessage"
            }
        );
        assert_eq!(actual.body["chat_id"], 19);
        assert_eq!(actual.body["rich_message"], expected, "{case}");
    }
}

#[test]
fn unauthorised_updates_cannot_read_the_archive() {
    let history = History::default();
    for update in [
        command(5, "/stats"),
        callback(5, "\u{c}day-prev|1"),
        json!({"message":{"chat":{"id":19},"text":"/stats"}}),
    ] {
        assert!(
            handle(&history, &[19], Local::now(), &update)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn info_looks_up_archive_metadata_by_stats_display_name() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/archive");
    let history = History::load(root).unwrap();
    let now = Local::now();
    for (input, title, kind, text) in [
        (
            "/info",
            "Usage",
            "paragraph",
            "/info <app name from /stats>",
        ),
        (
            "/info@ArchiveBot eDiTor",
            "Application info",
            "pre",
            "Editor\n  bundle: com.example.editor\n  name:   Example Editor\n  ver:    2.0\n  path:   /Applications/Example Editor.app\n\nEditor\n  bundle: net.other.editor\n",
        ),
        (
            "/info 1password",
            "Application info",
            "pre",
            "1Password\n  bundle: com.example.1password\n",
        ),
        (
            "/info Unknown",
            "Application info",
            "pre",
            "No info for \"Unknown\" yet (tracked apps only).",
        ),
    ] {
        let result = handle(&history, &[19], now, &command(19, input)).unwrap();
        assert_eq!(result.len(), 1, "{input}");
        assert_eq!(
            result[0].body,
            json!({"chat_id":19,"rich_message":{"blocks":[
                {"type":"heading","size":6,"text":title},{"type":kind,"text":text}
            ]}})
        );
        assert!(
            handle(&history, &[19], now, &command(2, input))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn daily_arrows_cover_370_days_and_old_callbacks_still_open() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/archive");
    let history = History::load(root).unwrap();
    let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
    let now = Local
        .from_local_datetime(
            &(today + chrono::Days::new(370))
                .and_hms_opt(14, 0, 0)
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        history.report(now, Period::Day, 0).unwrap().older,
        Some(370)
    );
    let last = history.report(now, Period::Day, 370).unwrap();
    assert_eq!(last.older, None);
    let beyond = history.report(now, Period::Day, 371).unwrap();
    assert_eq!(beyond.newer, Some(370));
    assert_eq!(beyond.apps[0].0, "Browser");
}

#[test]
fn unrepresentable_navigation_is_acknowledged() {
    let update = callback(19, "\u{c}week-prev|9223372036854775807");
    let calls = handle(&History::default(), &[19], Local::now(), &update).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, "answerCallbackQuery");
}

#[test]
fn chin_summary_reads_existing_go_records_and_the_current_model_on_demand() {
    let db = tempfile::tempdir().unwrap();
    let history = History::load(db.path()).unwrap();
    let read = || {
        let msg = handle(&history, &[19], Local::now(), &command(19, "/chin")).unwrap();
        assert!(msg[0].chart_png.is_none());
        msg[0].body["rich_message"]["blocks"][1]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(read(), "No pinch candidates yet.");
    let dir = db.path().join("face-touch");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("old.json"), "{}").unwrap();
    std::fs::write(dir.join("broken.json"), "{").unwrap();
    assert_eq!(
        read(),
        "No pinch candidates yet.\nPrevious hand-near-chin candidates preserved: 1"
    );
    for (id, record) in [
        (
            "a",
            json!({"detector":"pinch-near-chin-v1","label":"watch","image_file":"images/a.jpg","diagnostics":{"classifier":"v1"},"captured_at":"2026-11-12T19:13:00+04:00"}),
        ),
        (
            "b",
            json!({"detector":"pinch-near-chin-v2","label":"ignore","review_reason":"active-learning","image_file":"images/b.jpg"}),
        ),
        (
            "c",
            json!({"detector":"pinch-near-chin-v2","label":"watch","review_reason":"model-alert"}),
        ),
        (
            "d",
            json!({"detector":"pinch-near-chin-v2","label":"pending"}),
        ),
    ] {
        std::fs::write(dir.join(format!("{id}.json")), record.to_string()).unwrap();
    }
    let text = read();
    assert_eq!(
        text,
        "Candidates: 4\nModel alerts: 2\nActive-learning samples: 1\n👍 Track: 2\n👎 Ignore: 1\nUnlabeled: 1\nAccepted among labeled: 67%\nDataset: 2 photos, 2 labeled\nTraining photos: 👍 1/50 · 👎 1/50\nModel: Not installed\nCollection: Active\nLatest: 12.11 19:13\nPrevious hand-near-chin candidates: 1"
    );
    for i in 0..98 {
        let label = if i % 2 == 0 { "watch" } else { "ignore" };
        std::fs::write(
            dir.join(format!("sample{i}.json")),
            json!({"detector":"pinch-near-chin-v2","image_file":"test.jpg","label":label})
                .to_string(),
        )
        .unwrap();
    }
    assert!(read().contains("Collection: Paused — training target reached"));
    std::fs::create_dir_all(dir.join("models/ChinPinchClassifier.mlmodelc")).unwrap();
    assert!(read().contains("Model: ChinPinchClassifier v1 — active\nCollection: Active"));
    assert!(
        handle(&history, &[19], Local::now(), &command(20, "/chin"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn refreshing_both_domain_formats_replaces_old_totals_after_publication() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let hour = "2026-11-12T12";
    let legacy = root.join("dom").join(hour);
    let context = root.join("domctx").join(hour);
    let now = Local.with_ymd_and_hms(2026, 11, 12, 12, 30, 0).unwrap();
    let mut history = History::open_lazy(root);
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("example.org.sdb"), "100").unwrap();
    std::fs::create_dir_all(&context).unwrap();
    std::fs::write(context.join("session.sdb"), json!({"domain":"example.org","millis":200,"browser_bundle_id":"com.apple.Safari","foreground_verified":true}).to_string()).unwrap();
    history.refresh().unwrap();
    assert_eq!(
        history.report(now, Period::Hour, 0).unwrap().sites,
        [("example.org".into(), 300)]
    );
    std::fs::remove_dir_all(legacy).unwrap();
    history.refresh().unwrap();
    assert_eq!(
        history.report(now, Period::Hour, 0).unwrap().sites,
        [("example.org".into(), 200)]
    );
    std::fs::remove_dir_all(context).unwrap();
    history.refresh().unwrap();
    assert!(
        history
            .report(now, Period::Hour, 0)
            .unwrap()
            .sites
            .is_empty()
    );
}
