use std::fs;

use chrono::{TimeZone, Utc};
use mailx_core::diagnostics::{DiagnosticBackend, DiagnosticContext};
use serde_json::{Value, json};

use super::*;

impl Diagnostics {
    pub(crate) fn stop_and_wait_for_writer(&self) {
        assert!(self.stop());
        // The writer signals after releasing its files. The sender may still
        // be alive when that signal is received.
        self.done
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .expect("diagnostic writer did not finish");
    }
}

fn read_records(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn shutdown_drains_records_and_next_session_appends() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs/diagnostics.jsonl");
    for _ in 0..2 {
        let diagnostics = Diagnostics::start(profile.path());
        let sink = diagnostics.sink();
        sink(DiagnosticEvent::Startup);
        diagnostics.stop_and_wait_for_writer();
        sink(DiagnosticEvent::Startup);
    }
    let records = read_records(&logs);
    assert_eq!(records.len(), 2);
    for record in &records {
        assert_eq!(record["event"], "startup");
        assert_eq!(record["version"], env!("CARGO_PKG_VERSION"));
        assert!(record["timestamp"].as_str().unwrap().ends_with('Z'));
    }
    assert_ne!(records[0]["session"], records[1]["session"]);
}

#[test]
fn retry_storms_keep_the_first_event_and_count_subsequent_rounds() {
    let profile = tempfile::tempdir().unwrap();
    let mut writer = Writer::new(profile.path());
    let now = Instant::now();
    for round in 1..=100 {
        writer.record(
            DiagnosticEvent::SyncRetry {
                context: DiagnosticContext {
                    account: 1,
                    round,
                    backend: DiagnosticBackend::Imap,
                },
                delay_ms: round * 1000,
            },
            now,
        );
    }
    writer.flush_repeats(now + REPEAT_INTERVAL, false);
    let records = read_records(&profile.path().join("logs/diagnostics.jsonl"));
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["context"]["round"], 1);
    assert_eq!(records[1]["context"]["round"], 100);
    assert_eq!(records[1]["repeats"], 99);
    assert_eq!(records[1]["delay_ms"], 100000);
}

#[test]
fn repeated_sign_in_failures_are_counted_until_the_reason_changes() {
    use mailx_core::diagnostics::{ImapLoginChannel, ImapLoginReason, ImapLoginStage};

    let profile = tempfile::tempdir().unwrap();
    let mut writer = Writer::new(profile.path());
    let now = Instant::now();
    let failure = |channel, reason| DiagnosticEvent::ImapLoginFailure {
        account: 1,
        channel,
        stage: ImapLoginStage::Login,
        reason,
    };
    for _ in 0..3 {
        writer.record(failure(ImapLoginChannel::Body, ImapLoginReason::Limit), now);
    }
    writer.record(failure(ImapLoginChannel::Push, ImapLoginReason::Limit), now);
    writer.record(
        failure(ImapLoginChannel::Body, ImapLoginReason::Disconnected),
        now,
    );
    writer.flush_repeats(now + REPEAT_INTERVAL, false);
    let records = read_records(&profile.path().join("logs/diagnostics.jsonl"));
    let seen: Vec<_> = records
        .iter()
        .map(|record| {
            assert_eq!(record["event"], "imap_login_failure");
            assert_eq!(record["stage"], "login");
            (
                record["channel"].as_str().unwrap(),
                record["reason"].as_str().unwrap(),
                record.get("repeats").and_then(|count| count.as_u64()),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("body", "limit", None),
            ("push", "limit", None),
            ("body", "disconnected", None),
            ("body", "limit", Some(2)),
        ]
    );
}

#[test]
fn recovery_ends_a_retry_episode() {
    let profile = tempfile::tempdir().unwrap();
    let mut writer = Writer::new(profile.path());
    let now = Instant::now();
    let context = |round| DiagnosticContext {
        account: 1,
        round,
        backend: DiagnosticBackend::Imap,
    };
    for round in [1, 2] {
        writer.record(
            DiagnosticEvent::SyncRetry {
                context: context(round),
                delay_ms: 1000,
            },
            now,
        );
    }
    writer.record(
        DiagnosticEvent::SyncRecovery {
            context: context(3),
        },
        now,
    );
    writer.record(
        DiagnosticEvent::SyncRetry {
            context: context(4),
            delay_ms: 1000,
        },
        now,
    );
    let records = read_records(&profile.path().join("logs/diagnostics.jsonl"));
    assert_eq!(records[0]["event"], "sync_retry");
    assert_eq!(records[1]["repeats"], 1);
    assert_eq!(records[2]["event"], "sync_recovery");
    assert_eq!(records[3]["context"]["round"], 4);
    assert_eq!(records[3].get("repeats"), None);
}

#[test]
fn idle_writer_stops_even_when_a_sink_is_retained() {
    let profile = tempfile::tempdir().unwrap();
    let diagnostics = Diagnostics::start(profile.path());
    let sink = diagnostics.sink();
    diagnostics.stop_and_wait_for_writer();
    sink(DiagnosticEvent::Startup);
    assert!(!profile.path().join("logs").exists());
}

#[test]
fn queue_overflow_and_encoded_record_limits() {
    let profile = tempfile::tempdir().unwrap();
    let control = Control::default();
    control.dropped.store(30, Ordering::Relaxed);
    let mut writer = Writer::new(profile.path());
    writer.report_overflow(&control);
    writer.report_overflow(&control);
    let records = read_records(&profile.path().join("logs/diagnostics.jsonl"));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["event"], "queue_overflow");
    assert_eq!(records[0]["dropped"], 30);
    let accepted = encode("session", &json!({"test":"escaped\nline"}), None).unwrap();
    assert_eq!(accepted.iter().filter(|&&byte| byte == b'\n').count(), 1);
    assert!(encode("session", &json!({"test":"x".repeat(LINE_LIMIT)}), None).is_none());
}

#[test]
fn repairs_a_partial_line_and_serializes_writers_by_profile() {
    let profile = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let path = profile.path().join("logs/diagnostics.jsonl");
    drop(LogFiles::open(profile.path()).unwrap());
    fs::write(&path, b"{\"event\":1}\n{\"ev").unwrap();

    let mut writer = LogFiles::open(profile.path()).unwrap();
    assert!(LogFiles::open(profile.path()).is_err());
    assert!(LogFiles::open(second.path()).is_ok());
    writer.append(b"{\"event\":2}\n").unwrap();
    drop(writer);
    assert_eq!(
        read_records(&path),
        vec![json!({"event":1}), json!({"event":2})]
    );
}

#[test]
fn rotation_preserves_exactly_the_newest_logs_and_respects_the_cap() {
    const FILE_LIMIT: usize = 1024 * 1024;
    let profile = tempfile::tempdir().unwrap();
    let mut writer = LogFiles::open(profile.path()).unwrap();
    for marker in b'0'..=b'6' {
        let mut line = vec![marker; FILE_LIMIT];
        line[FILE_LIMIT - 1] = b'\n';
        writer.append(&line).unwrap();
    }
    drop(writer);
    let logs = profile.path().join("logs");
    assert_eq!(fs::read_dir(&logs).unwrap().count(), 6);
    for age in 0..5 {
        let name = if age == 0 {
            "diagnostics.jsonl".to_owned()
        } else {
            format!("diagnostics.{age}.jsonl")
        };
        let content = fs::read(logs.join(name)).unwrap();
        assert_eq!(content.len(), FILE_LIMIT);
        assert_eq!(content[0], b'6' - age);
    }
}

#[test]
fn retention_prunes_records_older_than_thirty_days_and_compacts_archives() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
    let old = r#"{"timestamp":"2026-11-20T11:59:59.999Z","event":"startup"}"#;
    let boundary = r#"{"timestamp":"2026-11-20T12:00:00.000Z","event":"startup"}"#;
    let recent = r#"{"timestamp":"2026-12-19T00:00:00.000Z","event":"startup"}"#;
    fs::write(logs.join("diagnostics.jsonl"), format!("{old}\n{recent}\n")).unwrap();
    fs::write(logs.join("diagnostics.1.jsonl"), format!("{old}\n")).unwrap();
    fs::write(logs.join("diagnostics.2.jsonl"), format!("{boundary}\n")).unwrap();
    fs::write(logs.join("diagnostics.3.jsonl"), format!("{old}\n")).unwrap();

    drop(LogFiles::open_at(profile.path(), now).unwrap());

    assert_eq!(
        fs::read_to_string(logs.join("diagnostics.jsonl")).unwrap(),
        format!("{recent}\n")
    );
    assert_eq!(
        fs::read_to_string(logs.join("diagnostics.1.jsonl")).unwrap(),
        format!("{boundary}\n")
    );
    assert!(!logs.join("diagnostics.2.jsonl").exists());
    assert!(!logs.join("diagnostics.3.jsonl").exists());
}

#[test]
fn retention_prunes_expired_records_while_the_writer_is_running() {
    let profile = tempfile::tempdir().unwrap();
    let opened_at = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
    let later = opened_at + chrono::Duration::days(31);
    let old = b"{\"timestamp\":\"2026-12-20T12:00:00.000Z\",\"event\":\"startup\"}\n";
    let recent = b"{\"timestamp\":\"2027-01-20T12:00:00.000Z\",\"event\":\"startup\"}\n";
    let mut writer = LogFiles::open_at(profile.path(), opened_at).unwrap();
    writer.append_at(old, opened_at).unwrap();
    writer.append_at(recent, later).unwrap();
    drop(writer);

    let current = profile.path().join("logs/diagnostics.jsonl");
    assert_eq!(fs::read(&current).unwrap(), recent);
}

#[test]
fn reopens_after_an_interrupted_rotation_and_bounds_oversize_archives() {
    const FILE_LIMIT: usize = 1024 * 1024;
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    drop(LogFiles::open(profile.path()).unwrap());
    // A crash leaves a gap after moving .3 to .4 and before moving .2 to .3.
    fs::write(logs.join("diagnostics.4.jsonl"), b"{\"event\":1}\n").unwrap();
    fs::write(logs.join("diagnostics.2.jsonl"), b"{\"event\":2}\n").unwrap();
    let path = logs.join("diagnostics.jsonl");
    let mut current = vec![b' '; FILE_LIMIT];
    current[FILE_LIMIT - 1] = b'\n';
    fs::write(&path, &current).unwrap();
    let mut oversize = b"{\"event\":3}\n".to_vec();
    oversize.resize(FILE_LIMIT + 1, b' ');
    fs::write(logs.join("diagnostics.1.jsonl"), oversize).unwrap();

    let mut writer = LogFiles::open(profile.path()).unwrap();
    assert_eq!(
        read_records(&logs.join("diagnostics.1.jsonl")),
        vec![json!({"event":3})]
    );
    writer.append(b"{\"event\":4}\n").unwrap();
    assert_eq!(fs::read(logs.join("diagnostics.1.jsonl")).unwrap(), current);
    assert_eq!(
        read_records(&logs.join("diagnostics.2.jsonl")),
        vec![json!({"event":3})]
    );
    assert_eq!(
        read_records(&logs.join("diagnostics.3.jsonl")),
        vec![json!({"event":2})]
    );
    assert_eq!(
        read_records(&logs.join("diagnostics.4.jsonl")),
        vec![json!({"event":1})]
    );
    assert_eq!(read_records(&path), vec![json!({"event":4})]);
}

#[test]
fn recording_failure_leaves_host_running_and_can_recover() {
    let profile = tempfile::tempdir().unwrap();
    let obstructed = profile.path().join("logs");
    fs::write(&obstructed, "not a directory").unwrap();
    let mut writer = Writer::new(profile.path());
    writer.record(DiagnosticEvent::Startup, Instant::now());
    assert!(writer.files.is_none());
    assert_eq!(fs::read_to_string(&obstructed).unwrap(), "not a directory");
    fs::remove_file(&obstructed).unwrap();
    writer.reopen_at = Instant::now();
    writer.record(DiagnosticEvent::Startup, Instant::now());
    assert_eq!(read_records(&obstructed.join("diagnostics.jsonl")).len(), 1);
}

#[test]
fn rejects_a_hardlinked_log_without_modifying_the_target() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    let outside = profile.path().join("outside");
    fs::create_dir(&logs).unwrap();
    fs::write(&outside, "untouched").unwrap();
    fs::hard_link(&outside, logs.join("diagnostics.jsonl")).unwrap();
    assert!(LogFiles::open(profile.path()).is_err());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "untouched");
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_and_uses_private_permissions() {
    use std::os::unix::fs::{MetadataExt, symlink};

    let profile = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    symlink(outside.path(), &logs).unwrap();
    assert!(LogFiles::open(profile.path()).is_err());
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);

    fs::remove_file(&logs).unwrap();
    drop(LogFiles::open(profile.path()).unwrap());
    assert_eq!(fs::metadata(&logs).unwrap().mode() & 0o777, 0o700);
    let active = logs.join("diagnostics.jsonl");
    assert_eq!(fs::metadata(&active).unwrap().mode() & 0o777, 0o600);
    fs::remove_file(&active).unwrap();
    let target = outside.path().join("target");
    fs::write(&target, "untouched").unwrap();
    symlink(&target, &active).unwrap();
    assert!(LogFiles::open(profile.path()).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");
}

#[test]
fn remote_image_failures_are_listed_with_their_fixed_reason() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let line = r#"{"timestamp":"2026-12-16T10:05:00.000Z","event":"remote_image_failure","code":"unsupportedType","role":"important"}"#;
    fs::write(logs.join("diagnostics.jsonl"), format!("{line}\n")).unwrap();
    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.error_count, 1);
    assert_eq!(summary.recent_errors[0].event, "remote_image_failure");
    assert_eq!(
        summary.recent_errors[0].detail.as_deref(),
        Some("unsupportedType")
    );
}

#[test]
fn remote_image_failure_content_type_is_allowlisted_before_display() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let line = r#"{"timestamp":"2026-12-16T10:05:00.000Z","event":"remote_image_failure","code":"unsupportedType","role":"important","content_type":"image/heic"}"#;
    fs::write(logs.join("diagnostics.jsonl"), format!("{line}\n")).unwrap();
    let summary = overview(profile.path()).unwrap();
    assert_eq!(
        summary.recent_errors[0].detail.as_deref(),
        Some("unsupportedType · image/heic")
    );

    let line = r#"{"timestamp":"2026-12-16T10:05:00.000Z","event":"remote_image_failure","code":"unsupportedType","role":"important","content_type":"private@example.com"}"#;
    fs::write(logs.join("diagnostics.jsonl"), format!("{line}\n")).unwrap();
    let summary = overview(profile.path()).unwrap();
    assert_eq!(
        summary.recent_errors[0].detail.as_deref(),
        Some("unsupportedType")
    );
    assert!(
        !summary.recent_errors[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("private")
    );
}

#[test]
fn overview_and_export_read_archives_oldest_first_and_drop_partial_lines() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let older = r#"{"timestamp":"2026-12-16T10:00:00.000Z","event":"sync_failure","context":{"account":1,"round":1,"backend":"imap"},"code":"network","will_retry":true}"#;
    let newest = r#"{"timestamp":"2026-12-16T10:03:00.000Z","event":"panic","location":"core/src/mail/calendar.rs:1:2"}"#;
    let current = [
        r#"{"timestamp":"2026-12-16T10:01:00.000Z","event":"body_fetch","account":1,"backend":"imap","mode":"foreground","outcome":"downloaded","elapsed_ms":5,"queue_wait_ms":0,"connect_ms":0,"transfer_ms":0,"process_ms":0,"bytes_received":10,"session_reused":false,"attempts":1,"failure":null}"#,
        r#"{"timestamp":"2026-12-16T10:02:00.000Z","event":"body_fetch","account":1,"backend":"imap","mode":"foreground","outcome":"failed","elapsed_ms":5,"queue_wait_ms":0,"connect_ms":0,"transfer_ms":0,"process_ms":0,"bytes_received":10,"session_reused":false,"attempts":1,"failure":"network"}"#,
        r#"{"timestamp":"2026-12-16T10:02:30.000Z","event":"ui_failure","area":"readingPane"}"#,
    ];
    fs::write(logs.join("diagnostics.1.jsonl"), format!("{older}\n")).unwrap();
    let mut active = current.join("\n");
    active.push('\n');
    active.push_str(newest);
    active.push('\n');
    // A writer may be mid-append; the unfinished line must not be exported or counted.
    active.push_str(r#"{"timestamp":"2026-12-16T10:04:00.000Z","event":"startup"#);
    fs::write(logs.join("diagnostics.jsonl"), &active).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.file_count, 2);
    assert_eq!(summary.entry_count, 5);
    assert_eq!(summary.error_count, 4);
    assert_eq!(
        summary.last_recorded_at.as_deref(),
        Some("2026-12-16T10:03:00.000Z")
    );
    assert_eq!(
        summary.last_error_at.as_deref(),
        Some("2026-12-16T10:03:00.000Z")
    );
    assert_eq!(summary.recent_errors.len(), 4);
    assert_eq!(summary.recent_errors[0].event, "panic");
    assert_eq!(
        summary.recent_errors[0].detail.as_deref(),
        Some("core/src/mail/calendar.rs:1:2")
    );
    assert_eq!(summary.recent_errors[1].event, "ui_failure");
    assert_eq!(
        summary.recent_errors[1].detail.as_deref(),
        Some("readingPane")
    );
    assert_eq!(summary.recent_errors[2].event, "body_fetch");
    assert_eq!(summary.recent_errors[2].detail.as_deref(), Some("network"));
    assert_eq!(summary.recent_errors[3].event, "sync_failure");
    assert_eq!(summary.recent_errors[3].detail.as_deref(), Some("network"));

    let destination = profile.path().join("exported.jsonl");
    export_to(profile.path(), &destination).unwrap();
    let exported = fs::read_to_string(&destination).unwrap();
    let expected = format!("{older}\n{}\n{newest}\n", current.join("\n"));
    assert_eq!(exported, expected);
    assert!(!exported.contains("10:04:00"));
    assert_eq!(summary.total_bytes, expected.len() as u64);
}

#[test]
fn missing_logs_directory_is_reported_empty_without_creating_it() {
    let profile = tempfile::tempdir().unwrap();
    let summary = overview(profile.path()).unwrap();
    assert_eq!(
        summary,
        DiagnosticsOverview {
            file_count: 0,
            total_bytes: 0,
            entry_count: 0,
            error_count: 0,
            last_recorded_at: None,
            last_error_at: None,
            recent_errors: Vec::new(),
        }
    );
    let destination = profile.path().join("empty.jsonl");
    export_to(profile.path(), &destination).unwrap();
    assert!(fs::read_to_string(&destination).unwrap().is_empty());
    assert!(!profile.path().join("logs").exists());
}

#[test]
fn recent_errors_keep_only_the_newest_ten_newest_first() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let mut lines = String::new();
    for minute in 0..12 {
        lines.push_str(&format!(
            "{}\n",
            serde_json::json!({
                "timestamp": format!("2026-12-16T10:{minute:02}:00.000Z"),
                "event": "ui_failure",
                "area": "summary",
            })
        ));
    }
    fs::write(logs.join("diagnostics.jsonl"), lines).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.error_count, 12);
    assert_eq!(summary.recent_errors.len(), RECENT_ERROR_LIMIT);
    assert_eq!(
        summary.recent_errors[0].timestamp,
        "2026-12-16T10:11:00.000Z"
    );
    assert_eq!(
        summary.recent_errors[9].timestamp,
        "2026-12-16T10:02:00.000Z"
    );
}

#[test]
fn all_error_events_report_fixed_details_and_informational_events_do_not() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let events = [
        serde_json::json!({"event":"startup","timestamp":"2026-12-16T10:00:00.000Z"}),
        serde_json::json!({"event":"startup_ready","timestamp":"2026-12-16T10:00:01.000Z"}),
        serde_json::json!({"event":"sync_retry","timestamp":"2026-12-16T10:00:02.000Z","delay_ms":1000}),
        serde_json::json!({"event":"sync_recovery","timestamp":"2026-12-16T10:00:03.000Z"}),
        serde_json::json!({"event":"sync_folder_failure","timestamp":"2026-12-16T10:00:04.000Z","code":"protocol"}),
        serde_json::json!({"event":"startup_failure","timestamp":"2026-12-16T10:00:05.000Z","code":"storageUnavailable"}),
        serde_json::json!({"event":"oauth_sign_in_failure","timestamp":"2026-12-16T10:00:06.000Z","stage":"begin","code":"oauthNetwork"}),
        serde_json::json!({"event":"unread_indicator_failed","timestamp":"2026-12-16T10:00:07.000Z","surface":"tray"}),
        serde_json::json!({"event":"auto_save_contacts_failure","timestamp":"2026-12-16T10:00:08.000Z","code":"storageUnavailable"}),
        serde_json::json!({"event":"authoritative_body_corrupt","timestamp":"2026-12-16T10:00:09.000Z"}),
        serde_json::json!({"event":"oversized_image_failure","timestamp":"2026-12-16T10:00:10.000Z","code":"storageUnavailable"}),
    ];
    let lines = events
        .iter()
        .map(|event| event.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(logs.join("diagnostics.jsonl"), format!("{lines}\n")).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.entry_count, events.len());
    assert_eq!(summary.error_count, 7);
    let details: Vec<_> = summary
        .recent_errors
        .iter()
        .map(|entry| (entry.event.as_str(), entry.detail.as_deref()))
        .collect();
    assert_eq!(
        details,
        vec![
            ("oversized_image_failure", Some("storageUnavailable")),
            ("authoritative_body_corrupt", None),
            ("auto_save_contacts_failure", Some("storageUnavailable")),
            ("unread_indicator_failed", Some("tray")),
            ("oauth_sign_in_failure", Some("oauthNetwork")),
            ("startup_failure", Some("storageUnavailable")),
            ("sync_folder_failure", Some("protocol")),
        ]
    );
}

#[test]
fn a_folder_failure_names_the_command_that_broke() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let events = [
        serde_json::json!({"event":"sync_folder_failure","timestamp":"2026-12-16T10:00:00.000Z","code":"protocol","command":"STATUS"}),
        // Only the verbs the client itself builds are shown.
        serde_json::json!({"event":"sync_folder_failure","timestamp":"2026-12-16T10:00:01.000Z","code":"protocol","command":"rm -rf /"}),
    ];
    let lines = events
        .iter()
        .map(|event| event.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(logs.join("diagnostics.jsonl"), format!("{lines}\n")).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.error_count, 2);
    assert_eq!(summary.recent_errors[0].detail.as_deref(), Some("protocol"));
    assert_eq!(
        summary.recent_errors[1].detail.as_deref(),
        Some("protocol · STATUS")
    );
}

#[test]
fn deletion_diagnostic_events_surface_only_allowlisted_details() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let events = [
        serde_json::json!({
            "event": "imap_deletion_failure",
            "timestamp": "2026-12-16T10:00:00.000Z",
            "command": "uid_expunge",
            "outcome": "rejected"
        }),
        serde_json::json!({
            "event": "imap_deletion_failure",
            "timestamp": "2026-12-16T10:00:01.000Z",
            "command": "INBOX",
            "outcome": "server text"
        }),
        serde_json::json!({
            "event": "imap_deletion_given_back",
            "timestamp": "2026-12-16T10:00:02.000Z",
            "reason": "copy_unconfirmed"
        }),
        serde_json::json!({
            "event": "imap_deletion_given_back",
            "timestamp": "2026-12-16T10:00:03.000Z",
            "reason": "raw server text"
        }),
    ];
    let lines = events
        .iter()
        .map(|event| event.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(logs.join("diagnostics.jsonl"), format!("{lines}\n")).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.error_count, 4);
    let details: Vec<_> = summary
        .recent_errors
        .iter()
        .map(|entry| (entry.event.as_str(), entry.detail.as_deref()))
        .collect();
    assert_eq!(
        details,
        vec![
            ("imap_deletion_given_back", None),
            ("imap_deletion_given_back", Some("copy_unconfirmed")),
            ("imap_deletion_failure", None),
            ("imap_deletion_failure", Some("rejected · UID EXPUNGE")),
        ]
    );
}

#[test]
fn folder_operation_failures_surface_only_allowlisted_operation_and_command() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir_all(&logs).unwrap();
    let events = [
        serde_json::json!({
            "event": "folder_operation_failure",
            "timestamp": "2026-12-22T10:00:00.000Z",
            "backend": "imap",
            "operation": "empty",
            "code": "protocol",
            "command": "UID EXPUNGE"
        }),
        serde_json::json!({
            "event": "folder_operation_failure",
            "timestamp": "2026-12-22T10:00:01.000Z",
            "backend": "imap",
            "operation": "evil_op",
            "code": "folderRejected",
            "command": "DELETE \"SecretFolder\""
        }),
    ];
    let lines = events
        .iter()
        .map(|event| event.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(logs.join("diagnostics.jsonl"), format!("{lines}\n")).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.error_count, 2);
    assert_eq!(
        summary.recent_errors[0].detail.as_deref(),
        Some("folderRejected")
    );
    assert_eq!(
        summary.recent_errors[1].detail.as_deref(),
        Some("empty · protocol · UID EXPUNGE")
    );
}

#[test]
fn compose_open_failures_record_allowlisted_stage_and_code() {
    let profile = tempfile::tempdir().unwrap();
    let logs = profile.path().join("logs");
    fs::create_dir(&logs).unwrap();
    let events = [
        serde_json::json!({
            "event": "compose_open_failure",
            "timestamp": "2026-12-27T10:00:00.000Z",
            "stage": "create_draft",
            "code": "notFound"
        }),
        serde_json::json!({
            "event": "compose_open_failure",
            "timestamp": "2026-12-27T10:00:01.000Z",
            "stage": "open_window",
            "code": "internal"
        }),
        serde_json::json!({
            "event": "compose_open_failure",
            "timestamp": "2026-12-27T10:00:02.000Z",
            "stage": "untrusted_stage",
            "code": "validation"
        }),
    ];
    let lines = events
        .iter()
        .map(|event| event.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(logs.join("diagnostics.jsonl"), format!("{lines}\n")).unwrap();

    let summary = overview(profile.path()).unwrap();
    assert_eq!(summary.error_count, 3);
    assert_eq!(
        summary.recent_errors[0].detail.as_deref(),
        Some("validation")
    );
    assert_eq!(
        summary.recent_errors[1].detail.as_deref(),
        Some("internal · open_window")
    );
    assert_eq!(
        summary.recent_errors[2].detail.as_deref(),
        Some("notFound · create_draft")
    );
}

#[cfg(unix)]
#[test]
fn reading_logs_rejects_a_symlinked_log_directory() {
    use std::os::unix::fs::symlink;

    let profile = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), profile.path().join("logs")).unwrap();
    let destination = profile.path().join("exported.jsonl");
    assert!(overview(profile.path()).is_err());
    assert!(export_to(profile.path(), &destination).is_err());
    assert!(!destination.exists());
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}
