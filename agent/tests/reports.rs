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

#[test]
fn web_and_media_hubs_route_legacy_and_unavailable_actions() {
    let history = History::default();
    let now = Local::now();
    for (name, title, actions) in [
        ("/web", "Web", &["hub-url", "hub-sites"][..]),
        (
            "/MEDIA@ArchiveBot",
            "Media",
            &[
                "hub-video",
                "hub-screen",
                "hub-record",
                "hub-presence",
                "hub-presence-settings",
            ][..],
        ),
    ] {
        let calls = handle(&history, &[19], now, &command(19, name)).unwrap();
        assert_eq!(calls.len(), 1, "{name}");
        let blocks = &calls[0].body["rich_message"]["blocks"];
        assert_eq!(blocks[0]["text"], title);
        let keys = blocks[1]["buttons"].as_array().unwrap();
        assert_eq!(keys.len(), actions.len());
        for (key, action) in keys.iter().zip(actions) {
            assert_eq!(key["callback_data"], format!("\u{c}{action}"));
        }
    }
    for (name, action) in [
        ("/url", "hub-url"),
        ("/photo", "hub-photo"),
        ("/video", "hub-video"),
        ("/record 3", "hub-record"),
        ("/screen", "hub-screen"),
        ("/presence", "presence-check"),
    ] {
        let direct = handle(&history, &[19], now, &command(19, name)).unwrap();
        let update = callback(19, &format!("\u{c}{action}"));
        let via = handle(&history, &[19], now, &update).unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(via.len(), 2);
        assert_eq!(via[0].method, "answerCallbackQuery");
        assert_eq!(via[1].body["rich_message"], direct[0].body["rich_message"]);
        assert!(handle(&history, &[7], now, &update).unwrap().is_empty());
    }
}

#[test]
fn administrator_sets_a_legacy_presence_schedule_and_it_survives_restart() {
    use ifocus::PresenceSchedule;
    let temp = tempfile::tempdir().unwrap();
    let open = || PresenceSchedule::new(temp.path(), |_| None);
    let schedule = open();
    let now = Local.with_ymd_and_hms(2026, 9, 7, 16, 30, 15).unwrap();
    let update = command(19, "/presence_on@ArchiveBot 22:00-06:00 Mon,Fri,Mon");
    assert!(schedule.handle(&[8], now, &update).unwrap().is_empty());
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
    let response = schedule.handle(&[19], now, &update).unwrap();
    assert_eq!(response[0].method, "sendRichMessage");
    let data = || std::fs::read(temp.path().join("presence-settings.json")).unwrap();
    let before = data();
    let policy: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(policy["version"], 1);
    assert_eq!(policy["policy"]["work_days"], json!([1, 5]));
    assert_eq!(policy["policy"]["start_minute"], 1320);
    for input in [
        "0s",
        "2h1d",
        "40:00",
        "1h 2h",
        "Mon Tue",
        "184467440737095516150d",
    ] {
        let r = schedule
            .handle(&[19], now, &command(19, &format!("/presence_on {input}")))
            .unwrap();
        assert_eq!(
            r[0].body["rich_message"]["blocks"][0]["text"],
            "Invalid presence period"
        );
        assert_eq!(data(), before);
    }
    let next = open();
    let reply = next
        .handle(
            &[19],
            now + chrono::Duration::hours(10),
            &command(19, "/presence_status"),
        )
        .unwrap();
    assert!(
        reply[0].body["rich_message"]["blocks"][1]["text"]
            .as_str()
            .unwrap()
            .contains("Scheduled now: Yes")
    );
    let reply = next
        .handle(&[19], now, &callback(19, "\u{c}presence-disable"))
        .unwrap();
    assert_eq!(reply.len(), 2);
    assert_eq!(reply[0].method, "answerCallbackQuery");
    let saved: Value = serde_json::from_slice(&data()).unwrap();
    assert_eq!(saved["policy"]["enabled"], false);
    assert_eq!(saved["policy"]["work_days"], json!([1, 5]));
}

#[cfg(target_os = "macos")]
#[test]
fn selected_presence_frames_use_the_go_maxima_and_fail_on_unreadable_input() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures");
    let run = |files: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_ifocus"))
            .args(["detect", "presence"])
            .args(files.iter().map(|name| fixtures.join(name)))
            .output()
            .unwrap()
    };
    let single = run(&["blank.png"]);
    assert!(single.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&single.stdout).unwrap(),
        json!({"humans":0,"faces":0,"present":false})
    );
    let face = run(&["pinch.jpg"]);
    let detected: Value = serde_json::from_slice(&face.stdout).unwrap();
    let series = run(&["blank.png", "pinch.jpg", "pinch.jpg"]);
    assert!(
        series.status.success(),
        "{}",
        String::from_utf8_lossy(&series.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&series.stdout).unwrap(),
        json!({"frames":3,"faces":detected["faces"],"humans":detected["humans"],"present":true})
    );
    let missing = run(&["pinch.jpg", "missing-image"]);
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
}

#[test]
fn schedule_commands_match_reopened_go_controller() {
    let steps: Vec<Value> = serde_json::from_str(include_str!("presence-schedule.json")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("presence-settings.json");
    let start = Local.with_ymd_and_hms(2026, 9, 7, 16, 30, 15).unwrap();
    for step in steps {
        let now = start + chrono::Duration::seconds(step["seconds"].as_i64().unwrap());
        let input = format!(
            "/presence_{} {}",
            step["action"].as_str().unwrap(),
            step["arg"].as_str().unwrap()
        );
        let before = std::fs::read(&path).ok();
        let controller = ifocus::PresenceSchedule::new(temp.path(), |_| None);
        let calls = controller.handle(&[19], now, &command(19, &input)).unwrap();
        let result = calls[0].body["rich_message"]["blocks"][1]["text"]
            .as_str()
            .unwrap();
        if let Some(err) = step["error"].as_str() {
            assert_eq!(result.lines().next(), Some(err), "{input}");
            assert_eq!(std::fs::read(&path).ok(), before);
            continue;
        }
        let active = if step["active"] == true {
            "Scheduled now: Yes"
        } else {
            "Scheduled now: No"
        };
        assert!(result.lines().any(|s| s == active), "{input}: {result}");
        if !path.exists() {
            assert_eq!(step["action"], "status");
            continue;
        }
        let stored: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let policy = &stored["policy"];
        assert_eq!(policy["enabled"], step["enabled"]);
        assert_eq!(policy["mode"], step["mode"]);
        assert_eq!(
            policy["start_minute"].as_u64().unwrap_or_default(),
            step["start"]
        );
        assert_eq!(
            policy["end_minute"].as_u64().unwrap_or_default(),
            step["end"]
        );
        assert_eq!(
            policy["work_days"].as_array().cloned().unwrap_or_default(),
            step["days"].as_array().cloned().unwrap_or_default()
        );
        if let Some(until) = step["until"].as_str() {
            let at =
                chrono::DateTime::parse_from_rfc3339(policy["until"].as_str().unwrap()).unwrap();
            assert_eq!(
                at.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string(),
                until
            );
        }
    }
}

#[test]
fn telegram_retry_keeps_the_original_presence_deadline() {
    let temp = tempfile::tempdir().unwrap();
    let now = Local.with_ymd_and_hms(2026, 9, 7, 16, 30, 15).unwrap();
    let mut update = command(19, "/presence_on 30s");
    update["update_id"] = 42.into();
    let path = temp.path().join("presence-settings.json");
    let schedule = || ifocus::PresenceSchedule::new(temp.path(), |_| None);
    schedule().handle(&[19], now, &update).unwrap();
    let original = std::fs::read(&path).unwrap();
    schedule()
        .handle(&[19], now + chrono::Duration::seconds(10), &update)
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original);
    update["update_id"] = 43.into();
    schedule()
        .handle(&[19], now + chrono::Duration::seconds(10), &update)
        .unwrap();
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let deadline =
        chrono::DateTime::parse_from_rfc3339(state["policy"]["until"].as_str().unwrap()).unwrap();
    assert_eq!(deadline, now + chrono::Duration::seconds(40));
    let mut stop = command(19, "/presence_off");
    stop["update_id"] = 44.into();
    schedule()
        .handle(&[19], now + chrono::Duration::seconds(12), &stop)
        .unwrap();
    let disabled = std::fs::read(&path).unwrap();
    schedule()
        .handle(&[19], now + chrono::Duration::seconds(13), &update)
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), disabled);
    update["update_id"] = 5.into();
    schedule()
        .handle(&[19], now + chrono::Duration::days(8), &update)
        .unwrap();
    let state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["policy"]["enabled"], true);
}

#[test]
fn damaged_history_does_not_suppress_media_navigation() {
    let mut history = History::default();
    let mut refreshed = Some(false);
    let calls = ifocus::handle_current(
        &mut history,
        &mut refreshed,
        &[19],
        Local::now(),
        &callback(19, "\u{c}hub-screen"),
    )
    .unwrap();
    assert_eq!(calls[0].method, "answerCallbackQuery");
    assert_eq!(
        calls[1].body["rich_message"]["blocks"][0]["text"],
        "Screenshot failed"
    );
    assert!(
        ifocus::handle_current(
            &mut history,
            &mut refreshed,
            &[19],
            Local::now(),
            &command(19, "/daily")
        )
        .is_err()
    );
}

#[test]
fn malformed_settings_can_be_repaired_without_changing_future_schemas() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("presence-settings.json");
    std::fs::write(&path, "{").unwrap();
    let schedule = ifocus::PresenceSchedule::new(temp.path(), |_| None);
    let run = |cmd| {
        schedule
            .handle(&[19], Local::now(), &command(19, cmd))
            .unwrap()
    };
    assert_eq!(
        run("/presence_status")[0].body["rich_message"]["blocks"][0]["text"],
        "Presence settings"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{");
    run("/presence_off");
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["policy"]["enabled"], false);
    std::fs::write(&path, br#"{"version":2}"#).unwrap();
    assert_eq!(
        run("/presence_on")[0].body["rich_message"]["blocks"][0]["text"],
        "Presence settings unavailable"
    );
    assert_eq!(std::fs::read(&path).unwrap(), br#"{"version":2}"#);
}

#[test]
fn daily_clock_rolls_the_normalized_time_across_a_dst_gap() {
    const KEY: &str = "IFOCUS_DST_SCHEDULE_TEST";
    if std::env::var_os(KEY).is_none() {
        let outcome = std::process::Command::new(std::env::current_exe().unwrap())
            .env("TZ", "America/New_York")
            .env(KEY, "1")
            .args([
                "--exact",
                "daily_clock_rolls_the_normalized_time_across_a_dst_gap",
            ])
            .status()
            .unwrap();
        assert!(outcome.success());
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let at = Local.with_ymd_and_hms(2026, 3, 8, 12, 0, 0).unwrap();
    let schedule = ifocus::PresenceSchedule::new(temp.path(), |_| None);
    schedule
        .handle(&[19], at, &command(19, "/presence_on 02:30"))
        .unwrap();
    let saved: Value =
        serde_json::from_slice(&std::fs::read(temp.path().join("presence-settings.json")).unwrap())
            .unwrap();
    assert_eq!(saved["policy"]["until"], "2026-03-09T01:30:00-04:00");
}

#[cfg(target_os = "macos")]
#[test]
fn local_check_in_publishes_counts_without_archiving_the_frame() {
    let root = tempfile::tempdir().unwrap();
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/blank.png");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ifocus"))
        .args(["detect", "presence", "--record-in"])
        .arg(root.path())
        .arg(fixture)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    assert!(!root.path().join("presence").exists());
    let history = History::load(root.path()).unwrap();
    let results = handle(&history, &[19], Local::now(), &command(19, "/presence")).unwrap();
    assert!(
        results[0].body["rich_message"]["blocks"][1]["text"]
            .as_str()
            .unwrap()
            .starts_with("Last selected-frame check: No person detected at ")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn telegram_and_background_processes_cannot_start_a_local_session() {
    let root = tempfile::tempdir().unwrap();
    let r = std::process::Command::new(env!("CARGO_BIN_EXE_ifocus"))
        .arg("session")
        .arg(root.path())
        .arg("both")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("foreground terminal"));
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn damaged_policy_suspends_an_active_local_session_until_repaired() {
    let root = tempfile::tempdir().unwrap();
    let now = Local.with_ymd_and_hms(2026, 11, 12, 12, 0, 0).unwrap();
    let schedule = ifocus::PresenceSchedule::new(root.path(), |key| {
        (key == "PRESENCE_ENABLED").then(|| "true".into())
    });
    assert!(schedule.active_at(now).unwrap());
    std::fs::write(root.path().join("presence-settings.json"), "{").unwrap();
    assert!(schedule.active_at(now).is_err());
}

#[test]
fn last_observation_ignores_future_rows_after_clock_adjustment() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("presence/2026-11-12");
    std::fs::create_dir_all(&dir).unwrap();
    let now = Local.with_ymd_and_hms(2026, 11, 12, 12, 30, 0).unwrap();
    let rows=[(-1,1),(1,3)].map(|(shift,kind)|json!({"at":(now+chrono::Duration::minutes(shift)).timestamp_nanos_opt().unwrap(),"kind":kind,"seconds":60}));
    std::fs::write(dir.join("12.sdb"), serde_json::to_vec(&rows).unwrap()).unwrap();
    let h = History::load(root.path()).unwrap();
    let reply = handle(&h, &[19], now, &command(19, "/presence")).unwrap();
    assert!(
        reply[0].body["rich_message"]["blocks"][1]["text"]
            .as_str()
            .unwrap()
            .contains("Presence detected at 2026-11-12 12:29")
    );
}
