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
