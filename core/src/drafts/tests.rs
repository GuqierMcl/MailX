use rusqlite::{Connection, params};
use tempfile::TempDir;
use uuid::Uuid;

use super::{compose::prefixed_subject, types::*};
use crate::{
    AddAttachmentRequest, AppError, AttachmentOrigin, ErrorCode, MailAddress, MailxCore,
    RemoveAttachmentRequest,
};

const NONE: &str = "";

fn id() -> String {
    Uuid::new_v4().to_string()
}

fn who(name: Option<&str>, address: &str) -> MailAddress {
    MailAddress {
        name: name.map(str::to_owned),
        address: address.to_owned(),
    }
}

fn plain(raw: &str) -> Vec<u8> {
    format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{raw}").into_bytes()
}

struct Fixture {
    _directory: TempDir,
    core: MailxCore,
    db: Connection,
    emails: Vec<String>,
    account: String,
    events: std::sync::Arc<std::sync::Mutex<Vec<crate::CoreEvent>>>,
}

/// One synthetic account (`OWN`) with one cached message per raw MIME.
fn fixture(raws: &[Vec<u8>]) -> Fixture {
    let directory = TempDir::new().unwrap();
    let refs: Vec<&[u8]> = raws.iter().map(Vec::as_slice).collect();
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = events.clone();
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &refs,
        std::sync::Arc::new(move |event: &crate::CoreEvent| {
            sink.lock().unwrap().push(event.clone())
        }),
    )
    .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let account = db
        .query_row("SELECT id FROM accounts", [], |row| row.get(0))
        .unwrap();
    Fixture {
        _directory: directory,
        core,
        db,
        emails,
        account,
        events,
    }
}

impl Fixture {
    /// Adds an account row directly; sorted after the fixture's by `created_at`.
    fn add_account(&self, address: &str, created_at: &str) -> String {
        let account = id();
        self.db
            .execute(
                "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                 VALUES (?1, 1, 'Extra', ?2, ?3, ?4, ?4)",
                params![account, address, id(), created_at],
            )
            .unwrap();
        account
    }

    /// Rewrites the cached headers of message `index`.
    fn set_headers(
        &self,
        index: usize,
        subject: &str,
        from: (&str, &str),
        (to, cc, reply_to): (&str, &str, &str),
        message_id: Option<&str>,
    ) {
        self.db
            .execute(
                "UPDATE messages SET subject = ?2, from_name = ?3, from_address = ?4,
                 to_addresses = ?5, cc_addresses = ?6, reply_to_addresses = ?7,
                 message_id_header = ?8, received_at = '2026-10-20T08:30:00.000Z' WHERE id = ?1",
                params![
                    self.emails[index],
                    subject,
                    from.0,
                    from.1,
                    to,
                    cc,
                    reply_to,
                    message_id
                ],
            )
            .unwrap();
    }

    fn blank(&self, account: Option<&str>) -> CreateDraftRequest {
        CreateDraftRequest {
            sender_address: None,
            account_id: account.map(str::to_owned),
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: String::new(),
            body_html: String::new(),
            client_mutation_id: id(),
            signature: None,
            template: None,
        }
    }

    fn derive(&self, index: usize, kind: DraftKind) -> Result<Draft, AppError> {
        self.core.create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: self.emails[index].clone(),
            kind,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
    }
}

fn code<T: std::fmt::Debug>(result: Result<T, AppError>) -> (ErrorCode, Option<String>) {
    let error = result.unwrap_err();
    (error.code, error.field)
}

#[tokio::test]
async fn origin_defaults_to_user_and_the_host_can_record_mcp() {
    let f = fixture(&[plain("x")]);
    let request = |subject: &str| CreateDraftRequest {
        subject: subject.into(),
        ..f.blank(None)
    };
    let user = f.core.draft_create(request("Mine"), NONE).unwrap();
    assert_eq!(user.origin, DraftOrigin::User);

    let mcp = f
        .core
        .create_draft_with_origin(request("Agent"), NONE, DraftOrigin::Mcp)
        .unwrap();
    assert_eq!(mcp.origin, DraftOrigin::Mcp);
    let stored: String =
        f.db.query_row("SELECT origin FROM drafts WHERE id = ?1", [&mcp.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(stored, "mcp");
    assert_eq!(f.core.get_draft(&mcp.id).unwrap().origin, DraftOrigin::Mcp);
    let listed = f.core.draft_list(None).unwrap();
    assert_eq!(
        listed.iter().find(|d| d.id == mcp.id).unwrap().origin,
        DraftOrigin::Mcp
    );
    assert_eq!(
        listed.iter().find(|d| d.id == user.id).unwrap().origin,
        DraftOrigin::User
    );
}

#[tokio::test]
async fn origin_survives_updates_and_reply_drafts_are_the_users() {
    let f = fixture(&[plain("hello")]);
    let mcp = f
        .core
        .create_draft_with_origin(f.blank(None), NONE, DraftOrigin::Mcp)
        .unwrap();
    let updated = f
        .core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: mcp.id.clone(),
            expected_revision: mcp.revision,
            account_id: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: "Edited".into(),
            body_html: "<p>text</p>".into(),
            detach_thread: None,
        })
        .unwrap();
    assert_eq!(updated.origin, DraftOrigin::Mcp);

    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(reply.origin, DraftOrigin::User);
}

#[tokio::test]
async fn the_host_can_record_ai_and_storage_rejects_unknown_origins() {
    let f = fixture(&[plain("x")]);
    let ai = f
        .core
        .create_draft_with_origin(f.blank(None), NONE, DraftOrigin::Ai)
        .unwrap();
    assert_eq!(ai.origin, DraftOrigin::Ai);
    let stored: String =
        f.db.query_row("SELECT origin FROM drafts WHERE id = ?1", [&ai.id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(stored, "ai");
    assert_eq!(f.core.get_draft(&ai.id).unwrap().origin, DraftOrigin::Ai);
    assert!(
        f.db.execute("UPDATE drafts SET origin = 'robot' WHERE id = ?1", [&ai.id])
            .is_err()
    );
}

#[test]
fn requests_cannot_carry_an_origin_and_the_wire_values_are_camel_case() {
    let create = serde_json::json!({
        "to": [], "cc": [], "bcc": [], "subject": "", "bodyHtml": "",
        "clientMutationId": id(), "origin": "mcp",
    });
    assert!(serde_json::from_value::<CreateDraftRequest>(create).is_err());
    let from = serde_json::json!({
        "emailId": "e", "kind": "reply", "clientMutationId": id(), "origin": "mcp",
    });
    assert!(serde_json::from_value::<CreateDraftFromRequest>(from).is_err());
    assert_eq!(
        serde_json::to_string(&DraftOrigin::User).unwrap(),
        "\"user\""
    );
    assert_eq!(serde_json::to_string(&DraftOrigin::Mcp).unwrap(), "\"mcp\"");
    assert_eq!(serde_json::to_string(&DraftOrigin::Ai).unwrap(), "\"ai\"");
}

#[tokio::test]
async fn create_is_idempotent_for_the_same_content_and_conflicts_otherwise() {
    let f = fixture(&[plain("x")]);
    let mut request = f.blank(None);
    request.to = vec![who(Some(" Lin "), " lin@example.com ")];
    request.subject = "Hello".into();
    let first = f.core.draft_create(request.clone(), NONE).unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.kind, DraftKind::New);
    assert_eq!(first.account_id, f.account);
    assert_eq!(first.to, vec![who(Some("Lin"), "lin@example.com")]);

    // A retry returns the draft, even after the user edited it meanwhile.
    f.core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: first.id.clone(),
            expected_revision: 1,
            account_id: None,
            to: first.to.clone(),
            cc: vec![],
            bcc: vec![],
            subject: "Edited".into(),
            body_html: "text".into(),
            detach_thread: None,
        })
        .unwrap();
    let again = f.core.draft_create(request.clone(), NONE).unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.revision, 2);
    assert_eq!(f.core.draft_list(None).unwrap().len(), 1);

    request.subject = "Different".into();
    assert_eq!(
        code(f.core.draft_create(request, NONE)).0,
        ErrorCode::IdempotencyConflict
    );
    let mut bad = f.blank(None);
    bad.client_mutation_id = "nope".into();
    assert_eq!(
        code(f.core.draft_create(bad, NONE)),
        (ErrorCode::Validation, Some("clientMutationId".into()))
    );
}

/// A send queued from `account` at `created_at`, in `state`.
fn sent_from(f: &Fixture, account: &str, created_at: &str, state: &str) {
    f.db.execute(
        "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
         envelope, subject, recipients_preview, recipient_count, state, not_before,
         first_queued_at, created_at, updated_at, accepted_at)
         VALUES (?1, ?2, ?3, '{}', '<x@example.com>', '{}', 's', '[\"ann@example.com\"]', 1,
                 ?4, ?5, ?5, ?5, ?5, CASE WHEN ?4 = 'accepted' THEN ?5 END)",
        params![id(), account, id(), state, created_at],
    )
    .unwrap();
}

#[tokio::test]
async fn default_account_follows_the_last_send() {
    let f = fixture(&[plain("x")]);
    let second = f.add_account("second@example.com", "2030-01-01T00:00:00.000Z");
    let third = f.add_account("third@example.com", "2030-01-02T00:00:00.000Z");
    sent_from(&f, &second, "2026-01-01T00:00:00.000Z", "accepted");
    sent_from(&f, &third, "2026-01-02T00:00:00.000Z", "failed");
    // Still waiting in the queue counts too.
    sent_from(&f, &third, "2026-01-02T12:00:00.000Z", "queued");
    // An undone send is not a send.
    sent_from(&f, &f.account, "2026-01-03T00:00:00.000Z", "canceled");
    let sender = |default: &str| {
        f.core
            .draft_create(f.blank(None), default)
            .unwrap()
            .account_id
    };
    // No setting, or a stale one: the latest send that was not undone.
    assert_eq!(sender(NONE), third);
    assert_eq!(sender(&id()), third);
    // A fixed account still wins.
    assert_eq!(sender(&second), second);
    // Removing that account drops its sends; the one before it is next.
    f.db.execute("DELETE FROM accounts WHERE id = ?1", [&third])
        .unwrap();
    assert_eq!(sender(NONE), second);
}

#[tokio::test]
async fn default_account_resolution() {
    let f = fixture(&[plain("x")]);
    let second = f.add_account("second@example.com", "2030-01-01T00:00:00.000Z");
    // No setting: the first account in list order.
    assert_eq!(
        f.core.draft_create(f.blank(None), NONE).unwrap().account_id,
        f.account
    );
    // The setting names an existing account.
    assert_eq!(
        f.core
            .draft_create(f.blank(None), &second)
            .unwrap()
            .account_id,
        second
    );
    // An explicit account wins over the setting.
    assert_eq!(
        f.core
            .draft_create(f.blank(Some(&f.account)), &second)
            .unwrap()
            .account_id,
        f.account
    );
    // The setting points to a deleted account, or is not an id at all.
    for stale in [id(), "garbage".to_owned()] {
        assert_eq!(
            f.core
                .draft_create(f.blank(None), &stale)
                .unwrap()
                .account_id,
            f.account
        );
    }
    // An unknown explicit account is an error, not a fallback.
    assert_eq!(
        code(f.core.draft_create(f.blank(Some(&id())), NONE)).0,
        ErrorCode::NotFound
    );
    // No accounts at all.
    f.db.execute("DELETE FROM drafts", []).unwrap();
    f.db.execute("DELETE FROM accounts WHERE id = ?1", [&second])
        .unwrap();
    f.db.execute("DELETE FROM messages", []).unwrap();
    f.db.execute("DELETE FROM folders", []).unwrap();
    f.db.execute("DELETE FROM accounts", []).unwrap();
    assert_eq!(
        code(f.core.draft_create(f.blank(None), NONE)).0,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn update_checks_the_revision_and_may_move_the_draft_to_another_account() {
    let f = fixture(&[plain("x")]);
    let second = f.add_account("second@example.com", "2030-01-01T00:00:00.000Z");
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let update = |expected: u32, account: Option<&str>, body: &str| UpdateDraftRequest {
        sender_address: None,
        id: draft.id.clone(),
        expected_revision: expected,
        account_id: account.map(str::to_owned),
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "S".into(),
        body_html: body.into(),
        detach_thread: None,
    };
    let saved = f.core.draft_update(update(1, None, "one")).unwrap();
    assert_eq!(saved.revision, 2);
    assert_eq!(saved.body_text, "one");
    assert!(saved.updated_at >= draft.updated_at);
    assert_eq!(saved.created_at, draft.created_at);

    // A stale revision never overwrites.
    assert_eq!(
        code(f.core.draft_update(update(1, None, "stale"))).0,
        ErrorCode::Conflict
    );
    assert_eq!(f.core.get_draft(&draft.id).unwrap().body_text, "one");

    let moved = f
        .core
        .draft_update(update(2, Some(&second), "two"))
        .unwrap();
    assert_eq!(
        (moved.account_id.as_str(), moved.revision),
        (second.as_str(), 3)
    );
    assert_eq!(
        code(f.core.draft_update(update(3, Some(&id()), "x"))).0,
        ErrorCode::NotFound
    );
    let mut missing = update(1, None, "x");
    missing.id = id();
    assert_eq!(code(f.core.draft_update(missing)).0, ErrorCode::NotFound);
}

#[tokio::test]
async fn list_is_newest_first_filterable_and_delete_removes() {
    let f = fixture(&[plain("x")]);
    let second = f.add_account("second@example.com", "2030-01-01T00:00:00.000Z");
    let make = |account: &str, subject: &str, body: &str| {
        let mut request = f.blank(Some(account));
        request.subject = subject.into();
        request.body_html = super::body::plain_text_to_html(body);
        f.core.draft_create(request, NONE).unwrap()
    };
    let a = make(&f.account, "a", "  first \n line  ");
    let b = make(&second, "b", "");
    let c = make(&f.account, "c", "");
    // Force identical and distinct timestamps to pin the (updated_at, id) order.
    f.db.execute(
        "UPDATE drafts SET updated_at = '2026-01-01T00:00:00.000Z'",
        [],
    )
    .unwrap();
    f.db.execute(
        "UPDATE drafts SET updated_at = '2026-02-01T00:00:00.000Z' WHERE id = ?1",
        [&a.id],
    )
    .unwrap();
    let mut tied = vec![b.id.clone(), c.id.clone()];
    tied.sort();
    tied.reverse();
    let mut expected = vec![a.id.clone()];
    expected.extend(tied);
    let listed: Vec<String> = f
        .core
        .draft_list(None)
        .unwrap()
        .into_iter()
        .map(|draft| draft.id)
        .collect();
    assert_eq!(listed, expected);
    let only: Vec<String> = f
        .core
        .draft_list(Some(&f.account))
        .unwrap()
        .into_iter()
        .map(|draft| draft.subject)
        .collect();
    assert_eq!(only.len(), 2);
    assert_eq!(f.core.draft_list(None).unwrap()[0].preview, "first line");

    f.core.draft_delete(&a.id).unwrap();
    assert_eq!(code(f.core.get_draft(&a.id)).0, ErrorCode::NotFound);
    assert_eq!(code(f.core.draft_delete(&a.id)).0, ErrorCode::NotFound);
    assert_eq!(f.core.draft_list(None).unwrap().len(), 2);
}

#[tokio::test]
async fn content_limits_and_header_injection_are_rejected() {
    let f = fixture(&[plain("x")]);
    let check = |change: &dyn Fn(&mut CreateDraftRequest), field: &str| {
        let mut request = f.blank(None);
        change(&mut request);
        assert_eq!(
            code(f.core.draft_create(request, NONE)),
            (ErrorCode::Validation, Some(field.to_owned())),
            "{field}"
        );
    };
    for bad in [
        "no-at-sign",
        "@example.com",
        "a b@example.com",
        "a@exam ple.com",
        "a@example.com\r\nBcc: x@example.com",
        "a..b@example.com",
        "a@-example.com",
        "<a@example.com>",
        "a@example.com>",
        "é@example.com",
    ] {
        check(&|r| r.to = vec![who(None, bad)], "draft.to");
        check(&|r| r.cc = vec![who(None, bad)], "draft.cc");
        check(&|r| r.bcc = vec![who(None, bad)], "draft.bcc");
    }
    for name in ["x\r\nBcc: evil@example.com", "x\ny", "tab\there", "nul\0"] {
        check(
            &|r| r.to = vec![who(Some(name), "a@example.com")],
            "draft.to",
        );
    }
    check(
        &|r| r.to = vec![who(Some(&"n".repeat(257)), "a@example.com")],
        "draft.to",
    );
    for subject in ["a\r\nBcc: evil@example.com", "a\nb", "a\rb", "a\u{7f}"] {
        check(&|r| r.subject = subject.into(), "draft.subject");
    }
    check(&|r| r.subject = "s".repeat(999), "draft.subject");
    check(
        &|r| r.body_html = "b".repeat(1024 * 1024 + 1),
        "draft.bodyText",
    );
    check(
        &|r| r.body_html = " ".repeat(2 * 1024 * 1024 + 1),
        "draft.bodyHtml",
    );
    check(&|r| r.body_html = "<p>nul\0</p>".into(), "draft.bodyHtml");
    let many = |count: usize| {
        (0..count)
            .map(|i| who(None, &format!("u{i}@example.com")))
            .collect::<Vec<_>>()
    };
    check(
        &|r| {
            r.to = many(50);
            r.cc = many(30);
            r.bcc = many(21);
        },
        "draft.recipients",
    );

    // The limits themselves are accepted, and newlines in the body are fine.
    let mut ok = f.blank(None);
    ok.to = many(50);
    ok.cc = many(30);
    ok.bcc = many(20);
    ok.subject = "s".repeat(998);
    ok.body_html = format!("line\r\nline\n{}", "b".repeat(1024 * 1024 - 11));
    let saved = f.core.draft_create(ok, NONE).unwrap();
    assert_eq!(saved.to.len() + saved.cc.len() + saved.bcc.len(), 100);

    // Updates are validated the same way and leave the revision alone.
    let update = UpdateDraftRequest {
        sender_address: None,
        id: saved.id.clone(),
        expected_revision: 1,
        account_id: None,
        to: vec![who(None, "bad\r\n@example.com")],
        cc: vec![],
        bcc: vec![],
        subject: String::new(),
        body_html: String::new(),
        detach_thread: None,
    };
    assert_eq!(
        code(f.core.draft_update(update)),
        (ErrorCode::Validation, Some("draft.to".into()))
    );
    assert_eq!(f.core.get_draft(&saved.id).unwrap().revision, 1);
}

#[tokio::test]
async fn deleting_an_account_deletes_its_drafts_but_a_vanished_source_keeps_the_draft() {
    let f = fixture(&[plain("body")]);
    let extra = f.add_account("second@example.com", "2030-01-01T00:00:00.000Z");
    let kept = f.core.draft_create(f.blank(Some(&extra)), NONE).unwrap();
    let other = f
        .core
        .draft_create(f.blank(Some(&f.account)), NONE)
        .unwrap();
    f.db.execute("DELETE FROM accounts WHERE id = ?1", [&extra])
        .unwrap();
    assert_eq!(code(f.core.get_draft(&kept.id)).0, ErrorCode::NotFound);
    assert!(f.core.get_draft(&other.id).is_ok());

    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(reply.source_email_id.as_deref(), Some(f.emails[0].as_str()));
    f.db.execute("DELETE FROM messages WHERE id = ?1", [&f.emails[0]])
        .unwrap();
    let survivor = f.core.get_draft(&reply.id).unwrap();
    assert_eq!(survivor.source_email_id, None);
    assert_eq!(survivor.kind, DraftKind::Reply);
}

#[test]
fn subject_prefixes_are_not_doubled() {
    for (subject, expected) in [
        ("Hello", "Re: Hello"),
        ("", "Re:"),
        ("Re: Hello", "Re: Hello"),
        ("RE: Hello", "RE: Hello"),
        ("re: hello", "re: hello"),
        ("回复：你好", "回复：你好"),
        ("回复:你好", "回复:你好"),
        ("答复：你好", "答复：你好"),
        ("  Re: padded", "Re: padded"),
        ("Fwd: x", "Re: Fwd: x"),
    ] {
        assert_eq!(
            prefixed_subject(subject, DraftKind::Reply),
            expected,
            "{subject}"
        );
        assert_eq!(prefixed_subject(subject, DraftKind::ReplyAll), expected);
    }
    for (subject, expected) in [
        ("Hello", "Fwd: Hello"),
        ("Fwd: Hello", "Fwd: Hello"),
        ("FW: Hello", "FW: Hello"),
        ("Fw: Hello", "Fw: Hello"),
        ("转发：你好", "转发：你好"),
        ("转发:你好", "转发:你好"),
        ("Re: Hello", "Fwd: Re: Hello"),
    ] {
        assert_eq!(
            prefixed_subject(subject, DraftKind::Forward),
            expected,
            "{subject}"
        );
    }
    // Control characters cannot survive into a header.
    assert_eq!(
        prefixed_subject("a\r\nBcc: x", DraftKind::Reply),
        "Re: a  Bcc: x"
    );
}

#[tokio::test]
async fn reply_goes_to_reply_to_else_from_and_quotes_the_text() {
    let raw = b"Message-ID: <orig@example.com>\r\nReferences: <root@example.com> <mid@example.com>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nline one\r\n\r\nline three\r\n".to_vec();
    let f = fixture(&[raw]);
    f.set_headers(
        0,
        "Weekly",
        ("Ann", "ann@example.com"),
        (r#"[{"name":null,"address":"fixture@example.invalid"},{"name":"Bob","address":"bob@example.com"}]"#,
        r#"[{"name":null,"address":"cc@example.com"}]"#,
        r#"[{"name":"Ann Reply","address":"reply@example.com"}]"#),
        Some("orig@example.com"),
    );

    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(reply.kind, DraftKind::Reply);
    assert_eq!(reply.account_id, f.account);
    assert_eq!(reply.revision, 1);
    assert_eq!(reply.to, vec![who(Some("Ann Reply"), "reply@example.com")]);
    assert!(reply.cc.is_empty() && reply.bcc.is_empty());
    assert_eq!(reply.subject, "Re: Weekly");
    assert!(
        reply.body_text.starts_with("\n2026-"),
        "{:?}",
        reply.body_text
    );
    assert!(reply.body_text.contains("，Ann <ann@example.com> 写道：\n"));
    assert!(
        reply
            .body_text
            .ends_with("> line one\n> \n> line three\n> "),
        "{:?}",
        reply.body_text,
    );
    // Threading comes from the cached raw MIME and the header cache.
    assert_eq!(reply.in_reply_to.as_deref(), Some("<orig@example.com>"));
    assert_eq!(
        reply.references.as_deref(),
        Some("<root@example.com> <mid@example.com> <orig@example.com>")
    );

    // Without Reply-To the From address is used.
    f.db.execute("UPDATE messages SET reply_to_addresses = '[]'", [])
        .unwrap();
    let plain_reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(plain_reply.to, vec![who(Some("Ann"), "ann@example.com")]);
}

#[tokio::test]
async fn reply_all_excludes_own_address_and_dedupes_case_insensitively() {
    let f = fixture(&[plain("hi")]);
    f.set_headers(
        0,
        "Re: Plans",
        ("Ann", "Ann@Example.com"),
        (r#"[{"name":null,"address":"FIXTURE@example.invalid"},{"name":"Bob","address":"bob@example.com"},{"name":"Ann again","address":"ann@example.com"}]"#,
        r#"[{"name":null,"address":"BOB@example.com"},{"name":"Cy","address":"cy@example.com"},{"name":null,"address":"fixture@EXAMPLE.invalid"}]"#,
        "[]"),
        None,
    );
    let draft = f.derive(0, DraftKind::ReplyAll).unwrap();
    assert_eq!(draft.kind, DraftKind::ReplyAll);
    assert_eq!(
        draft.to,
        vec![
            who(Some("Ann"), "Ann@Example.com"),
            who(Some("Bob"), "bob@example.com")
        ]
    );
    assert_eq!(draft.cc, vec![who(Some("Cy"), "cy@example.com")]);
    assert_eq!(draft.subject, "Re: Plans");
    // No Message-ID anywhere: no threading headers are invented.
    assert_eq!((draft.in_reply_to, draft.references), (None, None));

    // Plain reply ignores the other recipients.
    assert_eq!(f.derive(0, DraftKind::Reply).unwrap().to.len(), 1);

    // Replying to a message the account itself sent goes to its recipients.
    f.set_headers(
        0,
        "Mine",
        ("Me", "fixture@example.invalid"),
        (
            r#"[{"name":"Bob","address":"bob@example.com"}]"#,
            "[]",
            "[]",
        ),
        None,
    );
    assert_eq!(
        f.derive(0, DraftKind::Reply).unwrap().to,
        vec![who(Some("Bob"), "bob@example.com")]
    );
}

#[tokio::test]
async fn reply_all_recovers_cc_from_raw_headers_and_sanitizes_dirty_names() {
    let raw = concat!(
        "From: Ann <ann@example.com>\r\n",
        "To: Me <fixture@example.invalid>, Bob <bob@example.com>\r\n",
        "Cc: First <first@example.com>,\r\n",
        " Second <second@example.com>\r\n",
        "Cc: Third <third@example.com>\r\n",
        "Subject: Multi-line CC\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n",
        "hello\r\n",
    )
    .as_bytes()
    .to_vec();
    let f = fixture(&[raw]);
    // Simulate cached header sync missing Cc while carrying dirty display names and brackets.
    let long_name = "张".repeat(300);
    let dirty_cc = serde_json::json!([
        {"name": format!("Tab\tName\nLine"), "address": "<dirty@example.com>"},
        {"name": long_name, "address": "longname@example.com"}
    ])
    .to_string();
    f.set_headers(
        0,
        "Multi-line CC",
        ("Ann", "ann@example.com"),
        (
            r#"[{"name":"Me","address":"fixture@example.invalid"}]"#,
            &dirty_cc,
            "[]",
        ),
        None,
    );

    let draft = f.derive(0, DraftKind::ReplyAll).unwrap();
    assert_eq!(
        draft.to,
        vec![
            who(Some("Ann"), "ann@example.com"),
            who(Some("Bob"), "bob@example.com"),
        ]
    );
    assert_eq!(
        draft
            .cc
            .iter()
            .map(|entry| entry.address.as_str())
            .collect::<Vec<_>>(),
        vec![
            "dirty@example.com",
            "longname@example.com",
            "first@example.com",
            "second@example.com",
            "third@example.com",
        ]
    );
    assert_eq!(draft.cc[0].name.as_deref(), Some("Tab Name Line"));
    assert_eq!(
        draft.cc[1].name.as_deref().map(|n| n.chars().count()),
        Some(super::validate::MAX_NAME_CHARS)
    );
}

#[tokio::test]
async fn reply_all_caps_recipient_count_at_max_recipients() {
    let f = fixture(&[plain("announcement")]);
    let cc_entries: Vec<_> = (0..120)
        .map(|i| serde_json::json!({"name": format!("User {i}"), "address": format!("cc{i}@example.com")}))
        .collect();
    f.set_headers(
        0,
        "All hands",
        ("Ann", "ann@example.com"),
        (
            r#"[{"name":"Me","address":"fixture@example.invalid"}]"#,
            &serde_json::to_string(&cc_entries).unwrap(),
            "[]",
        ),
        None,
    );

    let draft = f.derive(0, DraftKind::ReplyAll).unwrap();
    assert_eq!(
        draft.to.len() + draft.cc.len(),
        super::validate::MAX_RECIPIENTS
    );
    assert_eq!(draft.to.len(), 1);
    assert_eq!(draft.cc.len(), super::validate::MAX_RECIPIENTS - 1);
}

#[tokio::test]
async fn forward_has_a_header_block_and_the_original_text_and_no_threading() {
    let raw = b"Message-ID: <orig@example.com>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\xe4\xbd\xa0\xe5\xa5\xbd\r\nsecond\r\n".to_vec();
    let f = fixture(&[raw]);
    f.set_headers(
        0,
        "FW: Budget",
        ("Ann", "ann@example.com"),
        (r#"[{"name":"Bob","address":"bob@example.com"},{"name":null,"address":"x@example.com"}]"#,
        "[]",
        "[]"),
        Some("orig@example.com"),
    );
    let draft = f.derive(0, DraftKind::Forward).unwrap();
    assert_eq!(draft.kind, DraftKind::Forward);
    assert!(draft.to.is_empty() && draft.cc.is_empty());
    assert_eq!(draft.subject, "FW: Budget");
    assert_eq!(
        (draft.in_reply_to.clone(), draft.references.clone()),
        (None, None)
    );
    assert!(
        draft
            .body_text
            .starts_with("\n---------- 转发的邮件 ----------\n")
    );
    assert!(draft.body_text.contains("发件人：Ann <ann@example.com>\n"));
    assert!(draft.body_text.contains("日期：2026-10-"));
    assert!(draft.body_text.contains("主题：FW: Budget\n"));
    assert!(
        draft
            .body_text
            .contains("收件人：Bob <bob@example.com>, x@example.com\n你好\nsecond\n")
    );
}

#[tokio::test]
async fn from_requests_are_idempotent() {
    let f = fixture(&[plain("hi"), plain("forward me")]);
    let request = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    };
    let first = f.core.create_draft_from(request.clone()).unwrap();
    assert_eq!(
        f.core.create_draft_from(request.clone()).unwrap().id,
        first.id
    );
    let forward_request = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[1].clone(),
        kind: DraftKind::Forward,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    };
    let forward = f.core.create_draft_from(forward_request.clone()).unwrap();
    assert_eq!(
        f.core.create_draft_from(forward_request.clone()).unwrap(),
        forward
    );
    // A replay does not need the message to be readable any more.
    f.db.execute("UPDATE messages SET remote_state = 'deleted'", [])
        .unwrap();
    assert_eq!(
        f.core.create_draft_from(request.clone()).unwrap().id,
        first.id
    );
    assert_eq!(f.core.create_draft_from(forward_request).unwrap(), forward);
    let other_kind = CreateDraftFromRequest {
        kind: DraftKind::Forward,
        ..request.clone()
    };
    assert_eq!(
        code(f.core.create_draft_from(other_kind)).0,
        ErrorCode::IdempotencyConflict
    );
    assert_eq!(f.core.draft_list(None).unwrap().len(), 2);
}

#[tokio::test]
async fn localized_quotes_escape_values_and_replay_the_original_language() {
    let f = fixture(&[plain("原始正文")]);
    f.set_headers(
        0,
        "Budget <script>",
        ("Ann <b>{{date}}", "ann@example.com"),
        ("[]", "[]", "[]"),
        Some("orig@example.com"),
    );
    let request = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    };
    let english = f
        .core
        .create_draft_from_localized(request.clone(), crate::SupportedLocale::En)
        .unwrap();
    assert!(english.body_text.starts_with("\nOn 2026-10-"));
    assert!(
        english
            .body_text
            .contains("Ann <b>{{date}} <ann@example.com> wrote:")
    );
    assert!(english.body_html.contains("&lt;b&gt;{{date}}"));
    assert!(!english.body_html.contains("<b>{{date}}"));
    assert!(english.body_text.contains("原始正文"));
    assert_eq!(english.in_reply_to.as_deref(), Some("<orig@example.com>"));
    let replay = f
        .core
        .create_draft_from_localized(request, crate::SupportedLocale::ZhCn)
        .unwrap();
    assert_eq!(replay, english);
    let forward = f
        .core
        .create_draft_from_localized(
            CreateDraftFromRequest {
                sender_address: None,
                email_id: f.emails[0].clone(),
                kind: DraftKind::Forward,
                client_mutation_id: id(),
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    assert!(forward.body_text.contains("Forwarded message"));
    assert!(forward.body_text.contains("Date: 2026-10-"));
    assert!(forward.body_text.contains("Subject: Budget <script>"));
    assert!(!forward.body_html.contains("<script>"));
    assert!(forward.in_reply_to.is_none());
}

#[tokio::test]
async fn uncached_bodies_and_invisible_messages_are_distinct_errors() {
    let f = fixture(&[plain("a"), plain("b"), plain("c")]);
    f.db.execute(
        "UPDATE messages SET body_state = 'missing' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    let missing = f.derive(0, DraftKind::Reply);
    assert_eq!(code(missing).0, ErrorCode::BodyNotCached);
    f.db.execute(
        "UPDATE messages SET body_state = 'failed' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    assert_eq!(
        code(f.derive(0, DraftKind::Forward)).0,
        ErrorCode::BodyNotCached
    );

    for (index, state) in [(1, "deleted"), (2, "stale")] {
        f.db.execute(
            "UPDATE messages SET remote_state = ?2 WHERE id = ?1",
            params![f.emails[index], state],
        )
        .unwrap();
        assert_eq!(
            code(f.derive(index, DraftKind::Reply)).0,
            ErrorCode::NotFound,
            "{state}"
        );
    }
    f.db.execute("UPDATE folders SET selectable = 0", [])
        .unwrap();
    assert_eq!(code(f.derive(0, DraftKind::Reply)).0, ErrorCode::NotFound);

    let unknown = f.core.create_draft_from(CreateDraftFromRequest {
        sender_address: None,
        email_id: id(),
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    });
    assert_eq!(code(unknown).0, ErrorCode::NotFound);
    let malformed = f.core.create_draft_from(CreateDraftFromRequest {
        sender_address: None,
        email_id: "x".into(),
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    });
    assert_eq!(
        code(malformed),
        (ErrorCode::Validation, Some("emailId".into()))
    );
    assert!(f.core.draft_list(None).unwrap().is_empty());
}

#[tokio::test]
async fn quoted_text_is_bounded_and_references_fall_back_to_in_reply_to() {
    let long = "x".repeat(1024 * 1024);
    let raw = format!(
        "In-Reply-To: <parent@example.com>\r\nMessage-ID: <child@example.com>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{long}\r\n"
    )
    .into_bytes();
    let f = fixture(&[raw]);
    f.set_headers(
        0,
        &"s".repeat(990),
        ("Ann", "ann@example.com"),
        ("[]", "[]", "[]"),
        Some("child@example.com"),
    );
    let draft = f.derive(0, DraftKind::Reply).unwrap();
    assert!(draft.body_text.len() <= 1024 * 1024);
    assert!(draft.subject.len() <= 998);
    assert_eq!(
        draft.references.as_deref(),
        Some("<parent@example.com> <child@example.com>")
    );
}

#[test]
fn callers_cannot_submit_the_derived_plain_text_projection() {
    let create = serde_json::json!({
        "accountId": null, "to": [], "cc": [], "bcc": [], "subject": "",
        "bodyHtml": "<p>real</p>", "bodyText": "forged", "clientMutationId": id(),
    });
    assert!(serde_json::from_value::<CreateDraftRequest>(create).is_err());
    let update = serde_json::json!({
        "id": id(), "expectedRevision": 1, "accountId": null,
        "to": [], "cc": [], "bcc": [], "subject": "",
        "bodyHtml": "<p>real</p>", "bodyText": "forged",
    });
    assert!(serde_json::from_value::<UpdateDraftRequest>(update).is_err());
}

#[tokio::test]
async fn legacy_plain_text_drafts_upgrade_on_read_and_persist_on_save() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let text = "<script>alert('&')</script>\n\n第二行\n";
    f.db.execute(
        "UPDATE drafts SET body_html = NULL, body_text = ?2 WHERE id = ?1",
        params![draft.id, text],
    )
    .unwrap();
    let legacy = f.core.get_draft(&draft.id).unwrap();
    assert_eq!(legacy.body_text, text);
    assert_eq!(legacy.body_html, super::body::plain_text_to_html(text));
    assert!(!legacy.body_html.contains("<script>"));
    assert_eq!(legacy.revision, draft.revision);
    assert_eq!(
        f.db.query_row(
            "SELECT body_html FROM drafts WHERE id = ?1",
            [&draft.id],
            |row| row.get::<_, Option<String>>(0)
        )
        .unwrap(),
        None
    );

    let saved = f
        .core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: legacy.id.clone(),
            expected_revision: legacy.revision,
            account_id: None,
            to: legacy.to,
            cc: legacy.cc,
            bcc: legacy.bcc,
            subject: legacy.subject,
            body_html: legacy.body_html,
            detach_thread: None,
        })
        .unwrap();
    assert_eq!(saved.body_text, text);
    assert_eq!(saved.revision, 2);
    assert_eq!(
        f.db.query_row(
            "SELECT body_html FROM drafts WHERE id = ?1",
            [&saved.id],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        saved.body_html
    );
}

#[tokio::test]
async fn oversized_legacy_html_keeps_all_text_when_only_headers_change_or_it_is_queued() {
    const MIB: usize = 1024 * 1024;
    let f = fixture(&[plain("x")]);
    // Exactly the old text limit. Entity expansion is bounded per line so the
    // test exercises the byte limit without pathological HTML parser runtime.
    let text = format!("{}\n", "&".repeat(255)).repeat(4096);
    assert_eq!(text.len(), MIB);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    f.db.execute(
        "UPDATE drafts SET body_html = NULL, body_text = ?2, to_addresses = ?3 WHERE id = ?1",
        params![
            draft.id,
            text,
            r#"[{"name":null,"address":"reader@example.com"}]"#
        ],
    )
    .unwrap();
    let legacy = f.core.get_draft(&draft.id).unwrap();
    assert!(legacy.body_html.len() > 2 * MIB);
    let service = f.core.service_for_tests();
    let queue = |draft: &Draft| {
        service
            .lock()
            .unwrap()
            .queue_send(
                &crate::QueueSendRequest {
                    draft_id: draft.id.clone(),
                    expected_revision: draft.revision,
                    client_mutation_id: id(),
                    scheduled_at: None,
                    watch_reply_until: None,
                    openpgp: None,
                },
                30,
                chrono::Utc::now(),
            )
            .unwrap()
            .0
    };
    // Direct enqueue must not reapply the new-input limit to a legacy body.
    let queued = queue(&legacy);
    let raw = f.core.outbox_mime_for_tests(&queued.id);
    let mime = mail_parser::MessageParser::default().parse(&raw).unwrap();
    assert_eq!(mime.body_text(0).unwrap().replace("\r\n", "\n"), text);
    assert_eq!(
        mime.body_html(0).unwrap().matches("&amp;").count(),
        255 * 4096
    );
    service
        .lock()
        .unwrap()
        .outbox_cancel(&queued.id, chrono::Utc::now())
        .unwrap();

    let update = |draft: &Draft, html: String| UpdateDraftRequest {
        sender_address: None,
        id: draft.id.clone(),
        expected_revision: draft.revision,
        account_id: None,
        to: draft.to.clone(),
        cc: vec![],
        bcc: vec![],
        subject: "header edit".into(),
        body_html: html,
        detach_thread: None,
    };
    let saved = f
        .core
        .draft_update(update(&legacy, legacy.body_html.clone()))
        .unwrap();
    assert_eq!(saved.body_html, legacy.body_html);
    assert_eq!(saved.body_text, text);
    assert_eq!(
        f.db.query_row(
            "SELECT body_html FROM drafts WHERE id = ?1",
            [&saved.id],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        saved.body_html
    );
    // Once persisted, unchanged core-owned content still stays editable.
    let again = f
        .core
        .draft_update(update(&saved, saved.body_html.clone()))
        .unwrap();
    assert_eq!(again.body_text, text);
    // An actual body change uses the ordinary new-input sanitizer and limit.
    assert_eq!(
        code(
            f.core
                .draft_update(update(&again, format!("{}<p>new</p>", again.body_html)))
        ),
        (ErrorCode::Validation, Some("draft.bodyHtml".into()))
    );
    let queued = queue(&again);
    let raw = f.core.outbox_mime_for_tests(&queued.id);
    let mime = mail_parser::MessageParser::default().parse(&raw).unwrap();
    assert_eq!(mime.body_text(0).unwrap().replace("\r\n", "\n"), text);

    // Even a valid legacy body made entirely of line breaks may exceed the
    // HTML limit. A header-only save must not truncate those lines either.
    let blank_lines = "\n".repeat(MIB);
    let other = f.core.draft_create(f.blank(None), NONE).unwrap();
    f.db.execute(
        "UPDATE drafts SET body_html = NULL, body_text = ?2 WHERE id = ?1",
        params![other.id, blank_lines],
    )
    .unwrap();
    let legacy = f.core.get_draft(&other.id).unwrap();
    let saved = f
        .core
        .draft_update(update(&legacy, legacy.body_html.clone()))
        .unwrap();
    assert_eq!(saved.body_text, blank_lines);
    assert_eq!(saved.body_html.matches("<p>").count(), MIB + 1);
}

#[tokio::test]
async fn saved_rich_content_is_sanitized_and_generates_the_mime_alternatives() {
    let f = fixture(&[plain("x")]);
    let mut request = f.blank(None);
    request.to = vec![who(None, "reader@example.com")];
    request.body_html = "<h2 data-align='center'>标题</h2><p data-align='right' onclick='steal()'>你好<span data-color='red'><mark data-highlight='yellow'><strong>朋友</strong></mark></span></p><ol start='3'><li><p>三个</p></li><li><p><a href='https://example.com' style='color:red'>链接</a></p></li></ol><blockquote><p>引用</p></blockquote><script>secret()</script><img src='https://tracker.example'>".into();
    let saved = f.core.draft_create(request, NONE).unwrap();
    assert_eq!(
        saved.body_text,
        "标题\n你好朋友\n3. 三个\n4. 链接 <https://example.com>\n> 引用"
    );
    assert!(saved.body_html.contains("<strong>朋友</strong>"));
    assert!(
        saved
            .body_html
            .contains("<h2 data-align=\"center\">标题</h2>")
    );
    assert!(
        saved
            .body_html
            .contains("<span data-color=\"red\"><mark data-highlight=\"yellow\">")
    );
    for forbidden in ["onclick", "style", "script", "secret", "<img", "tracker"] {
        assert!(!saved.body_html.contains(forbidden));
    }
    assert_eq!(f.core.get_draft(&saved.id).unwrap(), saved);
    assert!(
        f.core.draft_list(None).unwrap()[0]
            .preview
            .contains("3. 三个")
    );
    let built = crate::smtp::message::build(&crate::smtp::message::OutgoingMessage {
        reply_to: None,
        sender_address: "writer@example.com",
        sender_name: None,
        draft: &saved,
        message_id: "<test@example.com>",
        date: crate::smtp::message::local_now(),
        attachments: &[],
        inline_images: &[],
    })
    .unwrap();
    assert!(built.mime.is_ascii());
    let wire = String::from_utf8(built.mime.clone()).unwrap();
    assert!(wire.contains("multipart/alternative"));
    assert!(
        wire.find("text/plain; charset=utf-8").unwrap()
            < wire.find("text/html; charset=utf-8").unwrap()
    );
    let message = mail_parser::MessageParser::default()
        .parse(&built.mime)
        .unwrap();
    assert_eq!(
        message
            .body_text(0)
            .unwrap()
            .trim_end()
            .replace("\r\n", "\n"),
        saved.body_text
    );
    let html = message.body_html(0).unwrap();
    assert!(html.contains("<strong>朋友</strong>"));
    assert!(html.contains(
        "<h2 style=\"margin:0;font-size:18px;font-weight:bold;text-align:center\">标题</h2>"
    ));
    assert!(html.contains("<p style=\"margin:0;text-align:right\">"));
    assert!(html.contains(
        "<span style=\"color:#dc2626\"><mark style=\"background-color:#fef08a;color:#dc2626\">"
    ));
    assert!(!html.contains("data-"));
    assert!(html.contains("margin:0"));
    assert!(html.contains("<meta charset=\"utf-8\">"));
    assert!(!html.contains("<style") && !html.contains("class="));
}

#[tokio::test]
async fn localized_image_labels_follow_creation_language_and_replay_unchanged() {
    let raw = b"Content-Type: text/html; charset=utf-8\r\n\r\n<p>Original text</p><p><img alt='{{date}} &lt;b&gt;&amp;'></p>".to_vec();
    let f = fixture(&[raw]);
    for kind in [DraftKind::Reply, DraftKind::ReplyAll, DraftKind::Forward] {
        let request = CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        };
        let english = f
            .core
            .create_draft_from_localized(request.clone(), crate::SupportedLocale::En)
            .unwrap();
        assert!(english.body_text.contains("[Image: {{date}} <b>&]"));
        assert!(!english.body_text.contains("[图片："));
        assert!(
            english
                .body_html
                .contains("[Image: {{date}} &lt;b&gt;&amp;]")
        );
        assert!(!english.body_html.contains("<img") && !english.body_html.contains("<b>"));
        let replay = f
            .core
            .create_draft_from_localized(request, crate::SupportedLocale::ZhCn)
            .unwrap();
        assert_eq!(replay, english);
        let chinese = f.derive(0, kind).unwrap();
        assert!(chinese.body_text.contains("[图片：{{date}} <b>&]"));
    }
}

#[tokio::test]
async fn replies_and_forwards_reuse_cached_html_with_safe_links_and_simple_layout() {
    let raw = b"Content-Type: text/html; charset=utf-8\r\n\r\n<h2 align='right' style='color:red'>Heading</h2><h6>Small</h6><p style='text-align:center'><span style='color:red'><mark style='background-color:yellow'><strong>Bold</strong></mark></span> <a href='https://example.com'>Website</a></p><table><tr><td>Cell A</td><td>Cell B</td></tr></table><table role='presentation'><tr><td>Layout X</td><td>Layout Y</td></tr></table><p><img src='https://example.com/image.png' alt='chart'></p><script>evil()</script>".to_vec();
    let f = fixture(&[raw]);
    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert!(reply.body_html.starts_with("<p></p>"));
    assert!(reply.body_html.contains("<blockquote>"));
    assert!(reply.body_html.contains("<h2>Heading</h2><h3>Small</h3>"));
    assert!(reply.body_html.contains("<strong>Bold</strong>"));
    assert!(reply.body_html.contains("href=\"https://example.com"));
    assert!(reply.body_html.contains(
        "<table><tbody><tr><td><p>Cell A</p></td><td><p>Cell B</p></td></tr></tbody></table>"
    ));
    assert!(reply.body_html.contains("<p>Layout X</p><p>Layout Y</p>"));
    assert!(reply.body_text.contains("Website <https://example.com"));
    assert!(reply.body_text.contains("Cell A Cell B"));
    assert!(reply.body_text.contains("Layout X") && reply.body_text.contains("Layout Y"));
    assert!(reply.body_text.contains("[图片：chart]"));
    for forbidden in [
        "role=", "<img", "<h6", "data-", "style=", "align=", "<span", "<mark", "<script", "evil()",
    ] {
        assert!(!reply.body_html.contains(forbidden), "{forbidden}");
    }
    let forward = f.derive(0, DraftKind::Forward).unwrap();
    assert!(forward.body_html.starts_with("<p></p>"));
    assert!(!forward.body_html.contains("<blockquote>"));
    assert!(forward.body_html.contains("<strong>Bold</strong>"));
    assert!(forward.body_html.contains("<h2>Heading</h2><h3>Small</h3>"));
    assert!(forward.body_html.contains(
        "<table><tbody><tr><td><p>Cell A</p></td><td><p>Cell B</p></td></tr></tbody></table>"
    ));
}

fn add(f: &Fixture, draft: &Draft, file_name: &str, bytes: &[u8]) -> Result<Draft, AppError> {
    f.core.add_attachment(
        AddAttachmentRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            file_name: file_name.to_owned(),
        },
        bytes,
    )
}

fn blob_files(directory: &std::path::Path) -> usize {
    fn count(path: &std::path::Path) -> usize {
        std::fs::read_dir(path).map_or(0, |entries| {
            entries
                .flatten()
                .map(|entry| {
                    let path = entry.path();
                    if path.is_dir() { count(&path) } else { 1 }
                })
                .sum()
        })
    }
    count(&directory.join("blobs"))
}

#[tokio::test]
async fn attachments_add_list_and_remove_with_revisions() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    assert!(draft.attachments.is_empty());

    let one = add(&f, &draft, "../dir/报告\n终稿.pdf", b"%PDF-1.7 hello").unwrap();
    assert_eq!(one.revision, draft.revision + 1);
    let [first] = &one.attachments[..] else {
        panic!("one attachment expected")
    };
    assert_eq!(first.file_name, "报告终稿.pdf");
    assert_eq!(first.media_type, "application/pdf");
    assert_eq!(first.size, 14);
    assert_eq!(first.origin, AttachmentOrigin::User);
    // The draft read back carries the same list.
    assert_eq!(f.core.get_draft(&draft.id).unwrap(), one);

    // A stale revision is a conflict and changes nothing.
    assert_eq!(code(add(&f, &draft, "b.txt", b"b")).0, ErrorCode::Conflict);
    let two = add(&f, &one, "unknown.zzz", &[0, 1, 2]).unwrap();
    assert_eq!(two.attachments[1].media_type, "application/octet-stream");

    let id = two.attachments[0].id.clone();
    let stale = f.core.remove_attachment(RemoveAttachmentRequest {
        draft_id: draft.id.clone(),
        attachment_id: id.clone(),
        expected_revision: one.revision,
    });
    assert_eq!(code(stale).0, ErrorCode::Conflict);
    let left = f
        .core
        .remove_attachment(RemoveAttachmentRequest {
            draft_id: draft.id.clone(),
            attachment_id: id.clone(),
            expected_revision: two.revision,
        })
        .unwrap();
    assert_eq!(left.revision, two.revision + 1);
    assert_eq!(left.attachments.len(), 1);
    let missing = f.core.remove_attachment(RemoveAttachmentRequest {
        draft_id: draft.id.clone(),
        attachment_id: id,
        expected_revision: left.revision,
    });
    assert_eq!(code(missing).0, ErrorCode::NotFound);
    assert_eq!(
        code(add(&f, &left, "..", b"x")),
        (ErrorCode::Validation, Some("fileName".to_owned()))
    );

    // Zero bytes and a repeated name are both fine; order is insertion order.
    let zero = add(&f, &left, "empty.txt", b"").unwrap();
    assert_eq!(zero.attachments.last().unwrap().size, 0);
    let repeated = add(&f, &zero, "empty.txt", b"different").unwrap();
    let names: Vec<&str> = repeated
        .attachments
        .iter()
        .map(|a| a.file_name.as_str())
        .collect();
    assert_eq!(names, ["unknown.zzz", "empty.txt", "empty.txt"]);

    // Deleting the draft takes its attachment rows along.
    f.core.draft_delete(&draft.id).unwrap();
    let rows: i64 =
        f.db.query_row("SELECT COUNT(*) FROM draft_attachments", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn attachments_respect_the_count_and_size_limits() {
    let f = fixture(&[plain("x")]);
    let mut draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let policy = f.core.attachment_policy(&draft.account_id).unwrap();
    assert_eq!(policy.max_total_bytes, 20 * 1024 * 1024);
    assert_eq!(policy.max_count, 20);
    for index in 0..20 {
        draft = add(
            &f,
            &draft,
            &format!("{index}.txt"),
            format!("{index}").as_bytes(),
        )
        .unwrap();
    }
    assert_eq!(
        code(add(&f, &draft, "21.txt", b"x")).0,
        ErrorCode::TooManyAttachments
    );

    let big = f.core.draft_create(f.blank(None), &id()).unwrap();
    let mib = vec![7_u8; 2 * 1024 * 1024];
    let mut big = big;
    for index in 0..5 {
        let mut bytes = mib.clone();
        bytes[0] = index;
        big = add(&f, &big, "chunk.bin", &bytes).unwrap();
        big = add(&f, &big, "chunk.bin", &bytes[..bytes.len() - 1]).unwrap();
    }
    // 10 MiB + (10 MiB - 5 B) used; two more MiB tip it over.
    assert_eq!(
        code(add(&f, &big, "more.bin", &mib)).0,
        ErrorCode::AttachmentTooLarge
    );
    assert_eq!(
        code(add(&f, &big, "huge.bin", &vec![0; 21 * 1024 * 1024])).0,
        ErrorCode::AttachmentTooLarge
    );
    // Refused adds leave the draft as it was.
    assert_eq!(f.core.get_draft(&big.id).unwrap(), big);
}

#[tokio::test]
async fn a_locked_draft_refuses_attachment_changes_before_the_blob_is_written() {
    let f = fixture(&[plain("x")]);
    let mut request = f.blank(None);
    request.to = vec![who(None, "li@example.org")];
    request.subject = "queued".into();
    let draft = f.core.draft_create(request, NONE).unwrap();
    let service = f.core.service_for_tests();
    let queued = {
        let mut service = service.lock().unwrap();
        let (item, _) = service
            .queue_send(
                &crate::QueueSendRequest {
                    draft_id: draft.id.clone(),
                    expected_revision: draft.revision,
                    client_mutation_id: id(),
                    scheduled_at: None,
                    watch_reply_until: None,
                    openpgp: None,
                },
                30,
                chrono::Utc::now(),
            )
            .unwrap();
        item
    };
    assert_eq!(
        code(add(&f, &draft, "a.txt", b"bytes")).0,
        ErrorCode::DraftLocked
    );
    let removal = f.core.remove_attachment(RemoveAttachmentRequest {
        draft_id: draft.id.clone(),
        attachment_id: id(),
        expected_revision: draft.revision,
    });
    assert_eq!(code(removal).0, ErrorCode::DraftLocked);
    service
        .lock()
        .unwrap()
        .outbox_cancel(&queued.id, chrono::Utc::now())
        .unwrap();
    let added = add(&f, &draft, "a.txt", b"bytes").unwrap();
    assert_eq!(added.attachments.len(), 1);
}

#[tokio::test]
async fn identical_content_shares_one_blob_and_cleanup_keeps_referenced_ones() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let before = blob_files(f._directory.path());
    let draft = add(&f, &draft, "a.txt", b"same bytes").unwrap();
    let draft = add(&f, &draft, "b.txt", b"same bytes").unwrap();
    assert_eq!(draft.attachments.len(), 2);
    assert_eq!(blob_files(f._directory.path()), before + 1);

    let orphan = f.core.draft_create(f.blank(None), &id()).unwrap();
    let orphan = add(&f, &orphan, "o.txt", b"orphan bytes").unwrap();
    assert_eq!(blob_files(f._directory.path()), before + 2);
    f.core.draft_delete(&orphan.id).unwrap();

    // Startup cleanup frees the unreferenced blob only.
    let Fixture {
        _directory: directory,
        core,
        ..
    } = f;
    drop(core);
    let storage = crate::storage::Storage::open(directory.path()).unwrap();
    assert_eq!(blob_files(directory.path()), before + 1);
    let kept = storage.attachment_files(&draft.id).unwrap();
    assert_eq!(storage.blobs.read(&kept[0].blob).unwrap(), b"same bytes");
}

fn mixed(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut raw = String::from(
        "Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nbody\r\n",
    );
    for (headers, content) in parts {
        raw.push_str(&format!("--b\r\n{headers}\r\n\r\n{content}\r\n"));
    }
    raw.push_str("--b--\r\n");
    raw.into_bytes()
}

const PDF: &str = "Content-Type: application/pdf; name=\"a.pdf\"\r\nContent-Disposition: attachment; filename=\"a.pdf\"\r\nContent-Transfer-Encoding: base64";
const PNG: &str = "Content-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Disposition: inline; filename=\"logo.png\"\r\nContent-Transfer-Encoding: base64";

#[tokio::test]
async fn forward_carries_non_inline_attachments_only_and_replays_add_nothing() {
    // "%PDF-1.7 hi" and a PNG signature, base64-encoded.
    let f = fixture(&[mixed(&[(PDF, "JVBERi0xLjcgaGk="), (PNG, "iVBORw0KGgo=")])]);
    let request = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Forward,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    };
    let draft = f.core.create_draft_from(request.clone()).unwrap();
    let [file] = &draft.attachments[..] else {
        panic!("only the PDF is carried")
    };
    assert_eq!(file.file_name, "a.pdf");
    assert_eq!(file.media_type, "application/pdf");
    assert_eq!(file.size, 11);
    assert_eq!(file.origin, AttachmentOrigin::Forwarded);

    let replay = f.core.create_draft_from(request).unwrap();
    assert_eq!(replay.id, draft.id);
    assert_eq!(replay.attachments.len(), 1);
    let rows: i64 =
        f.db.query_row("SELECT COUNT(*) FROM draft_attachments", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn reply_does_not_carry_attachments() {
    let f = fixture(&[mixed(&[(PDF, "JVBERi0xLjcgaGk=")])]);
    let draft = f.derive(0, DraftKind::Reply).unwrap();
    assert!(draft.attachments.is_empty());
}

#[tokio::test]
async fn forward_without_attachments_has_an_empty_list() {
    let f = fixture(&[plain("x")]);
    let draft = f.derive(0, DraftKind::Forward).unwrap();
    assert!(draft.attachments.is_empty());
}

#[tokio::test]
async fn forward_over_the_policy_still_creates_the_draft_and_blocks_sending() {
    // 21 files exceed the default count limit of 20.
    let parts: Vec<(&str, &str)> = (0..21).map(|_| (PDF, "JVBERi0xLjcgaGk=")).collect();
    let f = fixture(&[mixed(&parts)]);
    let draft = f.derive(0, DraftKind::Forward).unwrap();
    assert_eq!(draft.attachments.len(), 21);
    assert!(
        draft
            .attachments
            .iter()
            .all(|file| file.origin == AttachmentOrigin::Forwarded)
    );
    // The draft survives; queueing is where the policy is enforced again.
    let request = crate::QueueSendRequest {
        draft_id: draft.id.clone(),
        expected_revision: draft.revision,
        client_mutation_id: id(),
        scheduled_at: None,
        watch_reply_until: None,
        openpgp: None,
    };
    let service = f.core.service_for_tests();
    let queued = service
        .lock()
        .unwrap()
        .prepare_send(&request, 0)
        .map(|_| ());
    assert_eq!(code(queued).0, ErrorCode::TooManyAttachments);
    assert_eq!(f.core.get_draft(&draft.id).unwrap(), draft);
}

#[tokio::test]
async fn forward_of_an_uncached_body_is_still_body_not_cached() {
    let f = fixture(&[plain("x")]);
    f.db.execute(
        "UPDATE messages SET body_state = 'missing' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    let (error, _) = code(f.derive(0, DraftKind::Forward));
    assert_eq!(error, ErrorCode::BodyNotCached);
}

fn picture(format: image::ImageFormat, width: u32, height: u32) -> Vec<u8> {
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        width,
        height,
        image::Rgb([200, 30, 30]),
    ));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

fn add_inline(f: &Fixture, draft: &Draft, name: &str, bytes: &[u8]) -> Result<Draft, AppError> {
    f.core
        .add_inline_images(
            &draft.id,
            draft.revision,
            vec![(name.to_owned(), bytes.to_vec())],
        )
        .map(|(draft, _)| draft)
}

fn inline_of(draft: &Draft) -> Vec<&crate::DraftAttachmentSummary> {
    draft.attachments.iter().filter(|a| a.inline).collect()
}

fn set_body(f: &Fixture, draft: &Draft, body_html: String) -> Draft {
    f.core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: None,
            to: draft.to.clone(),
            cc: vec![],
            bcc: vec![],
            subject: draft.subject.clone(),
            body_html,
            detach_thread: None,
        })
        .unwrap()
}

fn img(cid: &str) -> String {
    format!("<p>x<img src=\"cid:{cid}\"></p>")
}

#[tokio::test]
async fn inline_images_are_stored_with_a_content_id_and_a_sniffed_type() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    // The name says jpg; the bytes say PNG, and the bytes win.
    let png = picture(image::ImageFormat::Png, 4, 3);
    let draft = add_inline(&f, &draft, "photo.jpg", &png).unwrap();
    let [image] = inline_of(&draft)[..] else {
        panic!("one inline image expected");
    };
    assert_eq!(image.media_type, "image/png");
    assert_eq!(image.file_name, "photo.jpg");
    assert_eq!(image.size, png.len() as u64);
    let cid = image.content_id.clone().unwrap();
    assert_eq!(
        super::body::cid_of(&format!("cid:{cid}")),
        Some(cid.as_str())
    );
    assert!(cid.ends_with(&format!("@{}", "example.org")) || cid.contains('@'));
    assert_eq!(draft.revision, 2);

    let draft = add(&f, &draft, "a.txt", b"regular").unwrap();
    assert!(
        draft
            .attachments
            .iter()
            .any(|a| !a.inline && a.content_id.is_none())
    );
    // Pairing: inline exactly when there is a Content-ID.
    let broken: i64 =
        f.db.query_row(
            "SELECT COUNT(*) FROM draft_attachments WHERE (inline = 1) <> (content_id IS NOT NULL)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(broken, 0);
}

#[tokio::test]
async fn inline_images_outside_the_whitelist_are_refused() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let mut apng = picture(image::ImageFormat::Png, 2, 2);
    // An animation control chunk right after IHDR makes it an APNG.
    let mut chunk = 8u32.to_be_bytes().to_vec();
    chunk.extend_from_slice(b"acTL");
    chunk.extend_from_slice(&[0, 0, 0, 2, 0, 0, 0, 0]);
    chunk.extend_from_slice(&[0, 0, 0, 0]);
    apng.splice(33..33, chunk);
    let truncated = picture(image::ImageFormat::Png, 4, 4)[..40].to_vec();
    for (name, bytes) in [
        ("a.png", b"not an image".to_vec()),
        (
            "a.svg",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        ),
        ("a.png", picture(image::ImageFormat::Tiff, 2, 2)),
        ("a.png", picture(image::ImageFormat::Png, 32_769, 1)),
        ("a.png", truncated),
    ] {
        assert_eq!(
            code(add_inline(&f, &draft, name, &bytes)).0,
            ErrorCode::UnsupportedImage,
            "{name}"
        );
    }
    // Refused adds leave the draft untouched.
    assert_eq!(f.core.get_draft(&draft.id).unwrap(), draft);

    // Accepted formats: JPEG (including trailing WeChat MD5 bytes), GIF, BMP, APNG, tall screenshots.
    let mut wechat_jpeg = picture(image::ImageFormat::Jpeg, 4, 4);
    wechat_jpeg.extend_from_slice(&[0x7e, 0xdd, 0x53, 0x09, 0, 0, 0, 0]);
    wechat_jpeg.extend_from_slice(&[0xaa; 16]);
    for (label, bytes) in [
        ("jpeg", picture(image::ImageFormat::Jpeg, 3, 3)),
        ("wechat-jpeg", wechat_jpeg),
        ("gif", picture(image::ImageFormat::Gif, 3, 3)),
        ("bmp", picture(image::ImageFormat::Bmp, 2, 2)),
        ("apng", apng),
        ("tall-png", picture(image::ImageFormat::Png, 8_193, 1)),
    ] {
        let ok = add_inline(&f, &f.core.get_draft(&draft.id).unwrap(), "p", &bytes);
        assert!(ok.is_ok(), "{label}");
    }
}

#[tokio::test]
async fn inline_images_share_the_attachment_limits() {
    let f = fixture(&[plain("x")]);
    let mut draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let png = picture(image::ImageFormat::Png, 2, 2);
    for _ in 0..19 {
        draft = add_inline(&f, &draft, "p.png", &png).unwrap();
        // Keep each one referenced so the add-time cleanup retains it.
        let cid = inline_of(&draft)
            .last()
            .unwrap()
            .content_id
            .clone()
            .unwrap();
        let body = format!("{}{}", draft.body_html, img(&cid));
        draft = set_body(&f, &draft, body);
    }
    draft = add(&f, &draft, "a.txt", b"x").unwrap();
    assert_eq!(draft.attachments.len(), 20);
    assert_eq!(
        code(add_inline(&f, &draft, "p.png", &png)).0,
        ErrorCode::TooManyAttachments
    );
    assert_eq!(
        code(add(&f, &draft, "b.txt", b"x")).0,
        ErrorCode::TooManyAttachments
    );
}

#[tokio::test]
async fn adding_a_file_drops_only_inline_rows_the_saved_body_does_not_show() {
    let f = fixture(&[plain("x")]);
    let png = picture(image::ImageFormat::Png, 2, 2);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let draft = add_inline(&f, &draft, "kept.png", &png).unwrap();
    let kept = inline_of(&draft)[0].content_id.clone().unwrap();
    let draft = set_body(&f, &draft, img(&kept));
    let draft = add_inline(&f, &draft, "stale.png", &png).unwrap();
    assert_eq!(inline_of(&draft).len(), 2);

    // Saving never deletes, even when the body stops showing the image.
    let draft = set_body(&f, &draft, "<p>none</p>".into());
    assert_eq!(inline_of(&draft).len(), 2);
    let draft = set_body(&f, &draft, img(&kept));
    assert_eq!(inline_of(&draft).len(), 2);

    // The next add (regular file or inline image) cleans up in its transaction.
    let draft = add(&f, &draft, "a.txt", b"x").unwrap();
    let rest = inline_of(&draft);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].content_id.as_deref(), Some(kept.as_str()));
    assert_eq!(draft.attachments.len(), 2);

    let draft = set_body(&f, &draft, "<p>none</p>".into());
    let draft = add_inline(&f, &draft, "new.png", &png).unwrap();
    let rest = inline_of(&draft);
    assert_eq!(rest.len(), 1);
    assert_ne!(rest[0].content_id.as_deref(), Some(kept.as_str()));
}

#[tokio::test]
async fn a_locked_draft_refuses_inline_images_and_stale_revisions() {
    let f = fixture(&[plain("x")]);
    let png = picture(image::ImageFormat::Png, 2, 2);
    let mut request = f.blank(None);
    request.to = vec![who(None, "li@example.org")];
    request.subject = "queued".into();
    let draft = f.core.draft_create(request, NONE).unwrap();
    let stale = draft.clone();
    let draft = add_inline(&f, &draft, "p.png", &png).unwrap();
    assert_eq!(
        code(add_inline(&f, &stale, "q.png", &png)).0,
        ErrorCode::Conflict
    );
    f.core
        .service_for_tests()
        .lock()
        .unwrap()
        .queue_send(
            &crate::QueueSendRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                client_mutation_id: id(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            30,
            chrono::Utc::now(),
        )
        .unwrap();
    let locked = f.core.get_draft(&draft.id).unwrap();
    assert_eq!(
        code(add_inline(&f, &locked, "q.png", &png)).0,
        ErrorCode::DraftLocked
    );
}

#[tokio::test]
async fn inline_previews_return_validated_native_bytes_without_trailing_junk() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let gif = picture(image::ImageFormat::Gif, 5, 4);
    let mut with_trailing = gif.clone();
    with_trailing.extend_from_slice(b"<script>bad()</script>");
    let draft = add_inline(&f, &draft, "anim.gif", &with_trailing).unwrap();
    let id = inline_of(&draft)[0].id.clone();
    let (media_type, bytes) = f.core.inline_image_preview(&draft.id, &id).unwrap();
    assert_eq!(media_type, "image/gif");
    assert_eq!(bytes, gif);

    let draft = add(&f, &draft, "a.txt", b"regular").unwrap();
    let regular = draft.attachments.iter().find(|a| !a.inline).unwrap();
    assert_eq!(
        code(f.core.inline_image_preview(&draft.id, &regular.id)).0,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn migration_17_adds_the_partial_unique_content_id_index() {
    let f = fixture(&[plain("x")]);
    let version: i64 =
        f.db.query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
    assert!(version >= 17);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let insert = |_: &str, inline: bool, cid: Option<&str>| {
        f.db.execute(
            "INSERT INTO draft_attachments
                 (draft_id, id, file_name, media_type, size, blob_hash, inline, content_id, origin, created_at)
             VALUES (?1, ?2, 'a', 'image/png', 1, ?5, ?3, ?4, 'user', '2026-01-01T00:00:00Z')",
            params![draft.id, id(), inline, cid, "0".repeat(64)],
        )
    };
    insert("a", true, Some("c@x")).unwrap();
    assert!(insert("b", true, Some("c@x")).is_err());
    // The index is partial: regular rows and other drafts are unaffected.
    insert("c", false, Some("c@x")).unwrap();
    insert("d", false, None).unwrap();
    insert("e", false, None).unwrap();
}

fn queue_now(f: &Fixture, draft: &Draft) -> Result<(), AppError> {
    f.core
        .service_for_tests()
        .lock()
        .unwrap()
        .queue_send(
            &crate::QueueSendRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                client_mutation_id: id(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            30,
            chrono::Utc::now(),
        )
        .map(|_| ())
}

/// A regular-looking or inline row cloned from `like`'s blob, appended at the
/// end of the table so the test controls rowid order.
fn raw_row(f: &Fixture, draft: &Draft, like: &str, inline_cid: Option<&str>) {
    f.db.execute(
        "INSERT INTO draft_attachments
             (draft_id, id, file_name, media_type, size, blob_hash, inline, content_id, origin, created_at)
         SELECT draft_id, ?3, file_name, media_type, size, blob_hash, ?4, ?5, origin, created_at
         FROM draft_attachments WHERE draft_id = ?1 AND id = ?2",
        params![draft.id, like, id(), inline_cid.is_some(), inline_cid],
    )
    .unwrap();
}

#[tokio::test]
async fn queueing_matches_frozen_ids_when_inline_rows_interleave_with_files() {
    let f = fixture(&[plain("x")]);
    let png = picture(image::ImageFormat::Png, 2, 2);
    let mut request = f.blank(None);
    request.to = vec![who(None, "li@example.org")];
    request.subject = "order".into();

    // Referenced inline image inserted before a regular attachment.
    let draft = f.core.draft_create(request.clone(), NONE).unwrap();
    let (draft, images) = f
        .core
        .add_inline_images(
            &draft.id,
            draft.revision,
            vec![("a.png".into(), png.clone())],
        )
        .unwrap();
    let draft = set_body(&f, &draft, img(&images[0].content_id));
    let draft = add(&f, &draft, "b.txt", b"x").unwrap();
    assert!(draft.attachments[0].inline && !draft.attachments[1].inline);
    queue_now(&f, &draft).unwrap();

    // An unreferenced inline row between two regular rows.
    request.client_mutation_id = id();
    let draft = f.core.draft_create(request, NONE).unwrap();
    let draft = add(&f, &draft, "a.txt", b"x").unwrap();
    let first = draft.attachments[0].id.clone();
    let (draft, _) = f
        .core
        .add_inline_images(&draft.id, draft.revision, vec![("u.png".into(), png)])
        .unwrap();
    raw_row(&f, &draft, &first, None);
    let draft = f.core.get_draft(&draft.id).unwrap();
    let order: Vec<_> = draft.attachments.iter().map(|a| a.inline).collect();
    assert_eq!(order, [false, true, false]);
    queue_now(&f, &draft).unwrap();
}

#[tokio::test]
async fn queue_time_limits_count_only_what_will_be_sent() {
    let f = fixture(&[plain("x")]);
    let png = picture(image::ImageFormat::Png, 2, 2);
    let mut request = f.blank(None);
    request.to = vec![who(None, "li@example.org")];
    request.subject = "limit".into();
    let mut draft = f.core.draft_create(request, NONE).unwrap();
    for n in 0..20 {
        draft = add(&f, &draft, &format!("{n}.txt"), b"x").unwrap();
    }
    assert_eq!(draft.attachments.len(), 20);
    // A 21st row, an unreferenced inline image, only exists past the add-time
    // limit; it must not block queueing since it is not sent.
    let first = draft.attachments[0].id.clone();
    let _ = png;
    raw_row(
        &f,
        &draft,
        &first,
        Some("0123456789abcdef0123456789abcdef@example.org"),
    );
    let draft = f.core.get_draft(&draft.id).unwrap();
    assert_eq!(draft.attachments.len(), 21);
    queue_now(&f, &draft).unwrap();
}

#[tokio::test]
async fn inline_batches_are_all_or_nothing_and_keep_their_own_members() {
    let f = fixture(&[plain("x")]);
    let png = picture(image::ImageFormat::Png, 2, 2);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let (draft, images) = f
        .core
        .add_inline_images(
            &draft.id,
            draft.revision,
            vec![
                ("one.png".into(), png.clone()),
                ("two.png".into(), png.clone()),
            ],
        )
        .unwrap();
    assert_eq!(draft.revision, 2);
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].file_name, "one.png");
    assert_eq!(images[1].file_name, "two.png");
    let rows: Vec<_> = draft.attachments.iter().map(|a| a.id.clone()).collect();
    assert_eq!(
        rows,
        [
            images[0].attachment_id.clone(),
            images[1].attachment_id.clone()
        ]
    );
    assert_eq!(
        draft.attachments[1].content_id.as_deref(),
        Some(images[1].content_id.as_str())
    );

    // One bad file stores nothing, and nothing is cleaned up either.
    let bad = f.core.add_inline_images(
        &draft.id,
        draft.revision,
        vec![
            ("three.png".into(), png),
            ("x.png".into(), b"nope".to_vec()),
        ],
    );
    assert_eq!(code(bad).0, ErrorCode::UnsupportedImage);
    assert_eq!(f.core.get_draft(&draft.id).unwrap(), draft);
}

// Local Sent copies (sending.md section 9.3, 9.4).

fn sent_raw(attachment: bool) -> Vec<u8> {
    let mut raw = String::from(
        "From: Me <own@example.com>\r\nTo: Ann <ann@example.com>\r\nCc: cc@example.com\r\n\
         Subject: Sent subject\r\nDate: Tue, 20 Oct 2026 08:30:00 +0000\r\n\
         Message-ID: <sent-1@example.com>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nSent body\r\n",
    );
    if attachment {
        raw.push_str(
            "--b\r\nContent-Type: text/plain; name=\"note.txt\"\r\n\
             Content-Disposition: attachment; filename=\"note.txt\"\r\n\r\nhello\r\n",
        );
    }
    raw.push_str("--b--\r\n");
    raw.into_bytes()
}

/// Makes the fixture's folder the Sent folder and adds an accepted outbox item
/// whose snapshot is `raw`; returns the `local-sent:` id and the outbox id.
fn local_sent(f: &Fixture, raw: &[u8]) -> (String, String) {
    f.db.execute("UPDATE folders SET role = 'sent', selectable = 1", [])
        .unwrap();
    let blob = crate::storage::bodies::BlobStore::open(f._directory.path())
        .unwrap()
        .put(raw)
        .unwrap();
    let outbox = id();
    f.db.execute(
        "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
         snapshot_hash, snapshot_size, envelope, subject, recipients_preview, recipient_count,
         state, accepted_at, not_before, first_queued_at, created_at, updated_at, preview,
         attachment_count)
         VALUES (?1, ?2, ?3, '{}', '<sent-1@example.com>', ?4, ?5, ?6, 'Sent subject',
                 '[\"ann@example.com\"]', 1, 'accepted', '2026-10-20T08:31:00.000Z', 't', 't',
                 't', 't', 'Sent body', 1)",
        params![
            outbox,
            f.account,
            id(),
            blob.sha256,
            blob.size as i64,
            serde_json::json!({"from":"own@example.com", "recipients":["ann@example.com"]})
                .to_string(),
        ],
    )
    .unwrap();
    (format!("local-sent:{outbox}"), outbox)
}

#[tokio::test]
async fn local_sent_copy_detail_body_and_attachment_come_from_the_snapshot() {
    let f = fixture(&[plain("x")]);
    let (email, _) = local_sent(&f, &sent_raw(true));
    let detail = f.core.get_email(&email).unwrap();
    assert!(detail.summary.local_only);
    assert_eq!(detail.summary.id, email);
    assert_eq!(detail.summary.subject, "Sent subject");
    assert_eq!(detail.summary.from, who(Some("Me"), "own@example.com"));
    assert_eq!(detail.to[0].address, "ann@example.com");
    assert_eq!(detail.cc[0].address, "cc@example.com");
    assert_eq!(
        detail.body.as_ref().unwrap().text.as_deref().map(str::trim),
        Some("Sent body")
    );
    assert_eq!(detail.attachments.len(), 1);
    assert_eq!(detail.attachments[0].filename, "note.txt");
    // Fetching is a no-op: the body is already ready.
    let fetched = f.core.fetch_body(email.clone()).await.unwrap();
    assert!(fetched.body.is_some());
    let info = f
        .core
        .attachment_info(email.clone(), detail.attachments[0].id.clone())
        .await
        .unwrap();
    assert_eq!(info.file_name, "note.txt");
    let file = f
        .core
        .attachment_content(email.clone(), detail.attachments[0].id.clone())
        .await
        .unwrap();
    assert_eq!(file.bytes, b"hello");
    // Hosts derive the temporary copy's folder from the same two ids.
    let part = crate::attachment_part_index(&email, &detail.attachments[0].id).unwrap();
    assert!(crate::AttachmentCopyKey::regular(&email, part).is_ok());
    assert!(crate::AttachmentCopyKey::regular_copy(&email, part).is_ok());
    // The reader document renders from the snapshot too.
    assert!(f.core.body_document(email).await.is_ok());
}

#[tokio::test]
async fn local_sent_copy_can_be_replied_to_and_forwarded() {
    let f = fixture(&[plain("x")]);
    save_alias(
        &f,
        "*@example.com",
        serde_json::json!({"senderName": "Renamed"}),
    );
    let (email, outbox) = local_sent(&f, &sent_raw(true));
    f.db.execute(
        "UPDATE outbox SET envelope=json_set(envelope, '$.fromName', 'Me', '$.fromWildcard', 1) WHERE id=?1",
        [outbox],
    ).unwrap();
    let detail = f.core.get_email(&email).unwrap();
    assert_eq!(detail.summary.from, who(Some("Me"), "own@example.com"));
    assert_eq!(
        f.core.mail_conversation(&email).unwrap().messages[0].from,
        detail.summary.from
    );
    let derive = |kind| {
        f.core.create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: email.clone(),
            kind,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
    };
    let reply = derive(DraftKind::Reply).unwrap();
    assert_eq!(reply.sender_address.as_deref(), Some("own@example.com"));
    assert_eq!(reply.subject, "Re: Sent subject");
    assert_eq!(reply.to[0].address, "ann@example.com");
    assert_eq!(reply.in_reply_to.as_deref(), Some("<sent-1@example.com>"));
    let all = derive(DraftKind::ReplyAll).unwrap();
    assert!(all.cc.iter().any(|a| a.address == "cc@example.com"));
    let forward = derive(DraftKind::Forward).unwrap();
    assert_eq!(forward.subject, "Fwd: Sent subject");
    assert!(forward.body_text.contains("Sent body"));
    let attachments = forward.attachments.clone();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].file_name, "note.txt");
}

#[tokio::test]
async fn local_sent_copy_rejects_flags_and_is_removed_idempotently() {
    let f = fixture(&[plain("x")]);
    let (email, outbox) = local_sent(&f, &sent_raw(false));
    f.db.execute(
        "UPDATE accounts SET email_address='changed@example.test' WHERE id=?1",
        [&f.account],
    )
    .unwrap();
    let flag = f
        .core
        .set_message_flag(&email, crate::MessageFlag::Starred, true);
    assert_eq!(code(flag).0, ErrorCode::Validation);
    f.core.remove_local_copy(&email).unwrap();
    // Removing again changes nothing, so it announces nothing.
    f.core.remove_local_copy(&email).unwrap();
    let events = f.events.lock().unwrap().clone();
    let copies: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            crate::CoreEvent::SentCopies(changed) => Some(changed.account_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(copies, std::slice::from_ref(&f.account));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, crate::CoreEvent::Outbox(_)))
    );
    let (released, deleted, hash): (Option<String>, Option<String>, Option<String>) = f
        .db
        .query_row(
            "SELECT snapshot_released_at, deleted_locally_at, snapshot_hash FROM outbox WHERE id = ?1",
            [&outbox],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert!(released.is_some() && deleted.is_some() && hash.is_none());
    assert_eq!(
        f.core.outbox_read(&outbox).unwrap().sender_email_address,
        "own@example.com"
    );
    assert_eq!(code(f.core.get_email(&email)).0, ErrorCode::NotFound);
    // An unknown or malformed id is not a local copy.
    let unknown = format!("local-sent:{}", id());
    assert_eq!(
        code(f.core.remove_local_copy(&unknown)).0,
        ErrorCode::NotFound
    );
    assert_eq!(
        code(f.core.remove_local_copy("local-sent:nope")).0,
        ErrorCode::Validation
    );
    assert_eq!(
        code(f.core.remove_local_copy(&f.emails[0])).0,
        ErrorCode::Validation
    );
}

#[tokio::test]
async fn local_sent_copy_with_a_missing_or_corrupt_snapshot_is_a_clean_error() {
    let f = fixture(&[plain("x")]);
    let (email, outbox) = local_sent(&f, &sent_raw(false));
    let hash: String =
        f.db.query_row(
            "SELECT snapshot_hash FROM outbox WHERE id = ?1",
            [&outbox],
            |r| r.get(0),
        )
        .unwrap();
    let path = std::fs::read_dir(f._directory.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir() && walk(p).iter().any(|f| f.to_string_lossy().contains(&hash)));
    let blob_file = walk(&path.expect("blob directory"))
        .into_iter()
        .find(|f| f.to_string_lossy().contains(&hash))
        .unwrap();
    std::fs::write(&blob_file, b"not the snapshot").unwrap();
    assert_eq!(code(f.core.get_email(&email)).0, ErrorCode::NotFound);
    std::fs::remove_file(&blob_file).unwrap();
    assert_eq!(code(f.core.get_email(&email)).0, ErrorCode::NotFound);
    assert_eq!(
        code(f.core.fetch_body(email.clone()).await).0,
        ErrorCode::NotFound
    );
    assert!(
        f.core
            .attachment_info(email.clone(), format!("{email}:0"))
            .await
            .is_err()
    );
    let reply = f.core.create_draft_from(CreateDraftFromRequest {
        sender_address: None,
        email_id: email,
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    });
    assert!(reply.is_err());
}

fn walk(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        let p = entry.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// An HTML mail with one referenced inline image, the shape a forward meets.
fn html_with_image(cid: &str) -> Vec<u8> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let image = picture(image::ImageFormat::Png, 4, 3);
    format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
         --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Look at this</p><p><img src=\"cid:{cid}\" alt=\"chart\"></p>\r\n\
         --fixture\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <{cid}>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --fixture--\r\n",
        STANDARD.encode(&image),
    )
    .into_bytes()
}

#[tokio::test]
async fn a_forward_carries_the_originals_inline_images_under_its_own_content_ids() {
    let cid = "logo@example.test";
    let f = fixture(&[html_with_image(cid)]);
    let forward = f
        .core
        .create_draft_from_localized(
            CreateDraftFromRequest {
                sender_address: None,
                email_id: f.emails[0].clone(),
                kind: DraftKind::Forward,
                client_mutation_id: id(),
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    let [image] = inline_of(&forward)[..] else {
        panic!(
            "the forward carries one inline image, got {:?}",
            forward.attachments
        );
    };
    let new_cid = image
        .content_id
        .clone()
        .expect("an inline Copy has its own id");
    assert_ne!(new_cid, cid);
    assert_eq!(
        super::body::cid_of(&format!("cid:{new_cid}")),
        Some(new_cid.as_str())
    );
    assert!(
        forward.body_html.contains(&format!("cid:{new_cid}")),
        "{}",
        forward.body_html
    );
    assert!(
        !forward.body_html.contains(cid),
        "the original id does not survive"
    );
    // Ordinary attachments are not invented for it.
    assert!(
        forward
            .attachments
            .iter()
            .all(|a| a.inline || a.file_name != "image.png")
    );

    // A reply keeps the alt text and no image: a reply never re-sends pictures.
    let reply = f
        .core
        .create_draft_from_localized(
            CreateDraftFromRequest {
                sender_address: None,
                email_id: f.emails[0].clone(),
                kind: DraftKind::Reply,
                client_mutation_id: id(),
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::En,
        )
        .unwrap();
    assert!(inline_of(&reply).is_empty());
    assert!(!reply.body_html.contains("cid:"));
    assert!(
        reply.body_text.contains("[Image: chart]"),
        "{}",
        reply.body_text
    );
}

#[tokio::test]
async fn signatures_crud_defaults_blank_detection_and_switching() {
    let f = fixture(&[plain("Original body")]);
    let acc1 = f.account.clone();

    // 1. Save two global signatures and bind account default.
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Work".into(),
            body_html: "<p><strong>Alice</strong></p><p>Product Design</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    assert_eq!(state.signatures.len(), 1);
    let sig_work = state.signatures[0].id.clone();

    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Personal".into(),
            body_html: "<p>Best, Alice</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    assert_eq!(state.signatures.len(), 2);
    let sig_personal = state
        .signatures
        .iter()
        .find(|s| s.name == "Personal")
        .unwrap()
        .id
        .clone();

    // Mark sig_work as the global default; account follows default automatically.
    let state = f
        .core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(sig_work.clone()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        state
            .signatures
            .iter()
            .find(|s| s.id == sig_work)
            .unwrap()
            .is_default
    );
    assert!(state.account_defaults.is_empty());

    // 2. New draft for acc1 automatically receives the global default signature block, yet still counts as blank.
    let draft = f.core.draft_create(f.blank(Some(&acc1)), "").unwrap();
    assert!(
        draft
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_work}\""))
    );
    assert!(draft.body_html.contains("<strong>Alice</strong>"));
    assert!(
        draft.is_blank(),
        "untouched draft with only default signature must stay blank"
    );
    assert!(f.core.draft_list(None).unwrap().is_empty());

    // 2b. Setting acc1 override to None suppresses the global default signature.
    let state = f
        .core
        .set_account_default_signature(crate::SetAccountSignatureRequest {
            account_id: acc1.clone(),
            selection: Some(crate::AccountSignatureMode::None),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(state.account_defaults.len(), 1);
    let muted = f.core.draft_create(f.blank(Some(&acc1)), "").unwrap();
    assert!(!muted.body_html.contains("data-mailx-signature"));

    // Restore acc1 to explicit specific signature sig_work for remaining checks.
    let state = f
        .core
        .set_account_default_signature(crate::SetAccountSignatureRequest {
            account_id: acc1.clone(),
            selection: Some(crate::AccountSignatureMode::Specific {
                signature_id: sig_work.clone(),
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(state.account_defaults.len(), 1);

    // 3. Outgoing email_document strips internal data-mailx-signature attribute.
    let email_html = crate::drafts::body::email_document(&draft.body_html);
    assert!(!email_html.contains("data-mailx-signature"));
    assert!(email_html.contains("<strong>Alice</strong>"));

    // 4. Reply draft inserts signature above the quoted original.
    let reply = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    let sig_pos = reply
        .body_html
        .find(&format!("data-mailx-signature=\"{sig_work}\""))
        .expect("reply should include default signature");
    let quote_pos = reply
        .body_html
        .find("<blockquote>")
        .expect("reply should include blockquote");
    assert!(
        sig_pos < quote_pos,
        "signature must appear above the quoted original"
    );

    // 5. Switching signature on the draft replaces the block in place, and removing clears it.
    let switched = f
        .core
        .draft_apply_signature(crate::ApplyDraftSignatureRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            signature_id: Some(sig_personal.clone()),
        })
        .unwrap();
    assert!(
        switched
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_personal}\""))
    );
    assert!(switched.body_html.contains("Best, Alice"));
    assert!(!switched.body_html.contains("Product Design"));

    let cleared = f
        .core
        .draft_apply_signature(crate::ApplyDraftSignatureRequest {
            draft_id: draft.id.clone(),
            expected_revision: switched.revision,
            signature_id: None,
        })
        .unwrap();
    assert!(!cleared.body_html.contains("data-mailx-signature"));
    assert!(!cleared.body_html.contains("Best, Alice"));

    // 6. Explicit DraftSignatureSelection::None omits default signature on creation.
    let mut no_sig_req = f.blank(Some(&acc1));
    no_sig_req.signature = Some(crate::DraftSignatureSelection::None);
    let no_sig = f.core.draft_create(no_sig_req, "").unwrap();
    assert!(!no_sig.body_html.contains("data-mailx-signature"));

    // 7. Explicit DraftSignatureSelection::Specific overrides the account default.
    let mut explicit_req = f.blank(Some(&acc1));
    explicit_req.signature = Some(crate::DraftSignatureSelection::Specific {
        signature_id: sig_personal.clone(),
    });
    let explicit = f.core.draft_create(explicit_req, "").unwrap();
    assert!(
        explicit
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_personal}\""))
    );

    // 8. Deleting a signature clears any account default pointing to it.
    let state = f.core.delete_signature(&sig_work).unwrap();
    assert_eq!(state.signatures.len(), 1);
    assert!(state.account_defaults.is_empty());
}

#[tokio::test]
async fn signature_editor_mode_defaults_to_visual_and_survives_an_omitted_update() {
    // The IPC shape is camelCase and the mode is optional.
    let request: crate::SaveSignatureRequest = serde_json::from_value(serde_json::json!({
        "id": null, "name": "Work", "bodyHtml": "<p>Work</p>", "editorMode": "source",
    }))
    .unwrap();
    assert_eq!(
        request.editor_mode,
        Some(crate::SignatureEditorMode::Source)
    );
    let request: crate::SaveSignatureRequest = serde_json::from_value(serde_json::json!({
        "id": null, "name": "Work", "bodyHtml": "<p>Work</p>",
    }))
    .unwrap();
    assert_eq!(request.editor_mode, None);

    let f = fixture(&[plain("Original body")]);

    // A new signature without a mode is a visual one.
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Work".into(),
            body_html: "<p>Work</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    assert_eq!(
        state.signatures[0].editor_mode,
        crate::SignatureEditorMode::Visual
    );
    let id = state.signatures[0].id.clone();

    // An explicit mode is stored.
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: Some(id.clone()),
            name: "Work".into(),
            body_html: "<p>Work</p>".into(),
            editor_mode: Some(crate::SignatureEditorMode::Source),
            staged_images: vec![],
        })
        .unwrap();
    assert_eq!(
        state.signatures[0].editor_mode,
        crate::SignatureEditorMode::Source
    );

    // An older client that omits the mode must not downgrade a source signature.
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: Some(id),
            name: "Work renamed".into(),
            body_html: "<p>Work</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    assert_eq!(
        state.signatures[0].editor_mode,
        crate::SignatureEditorMode::Source
    );
}

#[tokio::test]
async fn a_source_signature_keeps_its_table_through_draft_round_trips() {
    let f = fixture(&[]);
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "HTML".into(),
            body_html: "<table width=\"600\" style=\"border-collapse:collapse\"><tr><td style=\"padding:0\">Alice</td><td>Example</td></tr></table>".into(),
            editor_mode: Some(crate::SignatureEditorMode::Source),
            staged_images: vec![],
        })
        .unwrap();
    let signature_id = state.signatures[0].id.clone();
    assert!(state.signatures[0].body_html.contains("<table"));
    assert_eq!(
        state.signatures[0].editor_mode,
        crate::SignatureEditorMode::Source
    );
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(signature_id.clone()),
            ..Default::default()
        })
        .unwrap();

    let draft = f.core.draft_create(f.blank(Some(&f.account)), "").unwrap();
    assert!(
        draft
            .body_html
            .contains("data-mailx-signature-mode=\"source\"")
    );
    assert!(draft.body_html.contains("<table"));
    assert_eq!(draft.body_text, "\n\nAlice Example");

    // A client sends the whole body back with its own edit: the signature's
    // table and styles survive the draft profile.
    let updated = f
        .core
        .draft_update(crate::UpdateDraftRequest {
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: None,
            sender_address: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: String::new(),
            body_html: format!("<p>Hello</p>{}", draft.body_html),
            detach_thread: None,
        })
        .unwrap();
    assert!(
        updated.body_html.contains("<table"),
        "{}",
        updated.body_html
    );
    assert!(updated.body_html.contains("style=\"padding:0\""));
    assert_eq!(updated.body_text, "Hello\n\n\nAlice Example");
    let resaved = f
        .core
        .draft_update(crate::UpdateDraftRequest {
            id: draft.id.clone(),
            expected_revision: updated.revision,
            account_id: None,
            sender_address: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: String::new(),
            body_html: updated.body_html.clone(),
            detach_thread: None,
        })
        .unwrap();
    assert_eq!(resaved.body_html, updated.body_html);

    // A client that drops the block's mode attribute cannot flatten a stored
    // source signature: the saved editor mode restores the profile and marker.
    let without_mode = updated
        .body_html
        .replace(" data-mailx-signature-mode=\"source\"", "");
    let restored = f
        .core
        .draft_update(crate::UpdateDraftRequest {
            id: draft.id.clone(),
            expected_revision: resaved.revision,
            account_id: None,
            sender_address: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: String::new(),
            body_html: without_mode,
            detach_thread: None,
        })
        .unwrap();
    assert!(
        restored.body_html.contains("<table"),
        "{}",
        restored.body_html
    );
    assert!(
        restored
            .body_html
            .contains("data-mailx-signature-mode=\"source\"")
    );

    // The message drops every application attribute but keeps the layout.
    let email = crate::drafts::body::email_document(&restored.body_html);
    assert!(!email.contains("data-mailx"), "{email}");
    assert!(email.contains("<table"), "{email}");
    assert!(email.contains("white-space:normal"), "{email}");
}

#[path = "template_tests.rs"]
mod template_tests;

#[path = "received_as_tests.rs"]
mod received_as_tests;

fn save_alias(f: &Fixture, address: &str, extra: serde_json::Value) -> Vec<crate::SenderIdentity> {
    let mut request = serde_json::json!({ "accountId": f.account, "address": address });
    if let (Some(request), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
        request.extend(extra.clone());
    }
    f.core
        .identity_save(serde_json::from_value(request).unwrap())
        .unwrap()
}

fn alias_id(list: &[crate::SenderIdentity], address: &str) -> String {
    list.iter()
        .find(|identity| identity.address == address)
        .and_then(|identity| identity.id.clone())
        .unwrap()
}

#[tokio::test]
async fn primary_identity_settings_can_be_set_kept_and_cleared_independently() {
    let f = fixture(&[plain("hi")]);
    let list = save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({
            "replyTo": "sales-replies@x", "bcc": ["sales-copy@x"]
        }),
    );
    let alias = list[1].clone();
    let mut expected = list[0].clone();
    let save = |patch: serde_json::Value| {
        let mut request = serde_json::json!({"accountId": f.account});
        request
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        f.core
            .identity_save_primary(serde_json::from_value(request).unwrap())
    };
    let list = save(serde_json::json!({
        "replyTo": "  Help@x  ", "bcc": [" B@x ", "b@X", "audit@x"]
    }))
    .unwrap();
    expected.reply_to = Some("Help@x".into());
    expected.bcc = vec!["B@x".into(), "audit@x".into()];
    assert_eq!(list, [expected.clone(), alias.clone()]);
    assert_eq!(save(serde_json::json!({})).unwrap()[0], expected);

    for (patch, field) in [
        (
            serde_json::json!({"replyTo":"a\r\nBcc: x@evil", "bcc":[]}),
            "replyTo",
        ),
        (serde_json::json!({"replyTo":null, "bcc":["broken"]}), "bcc"),
        (
            serde_json::json!({"bcc":["a@x","b@x","c@x","d@x","e@x","f@x"]}),
            "bcc",
        ),
    ] {
        assert_eq!(
            code(save(patch)),
            (ErrorCode::Validation, Some(field.into()))
        );
        assert_eq!(f.core.identities_list().unwrap()[0], expected);
    }
    expected.reply_to = None;
    assert_eq!(
        save(serde_json::json!({"replyTo":null})).unwrap()[0],
        expected
    );
    expected.reply_to = Some("other@x".into());
    assert_eq!(
        save(serde_json::json!({"replyTo":"other@x"})).unwrap()[0],
        expected
    );
    expected.bcc.clear();
    assert_eq!(save(serde_json::json!({"bcc":[]})).unwrap()[0], expected);
    expected.reply_to = None;
    assert_eq!(
        save(serde_json::json!({"replyTo":"  "})).unwrap(),
        [expected, alias]
    );
    assert_eq!(
        code(save(serde_json::json!({"accountId":id()}))).0,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn wildcard_validation_and_bcc_persistence() {
    let f = fixture(&[plain("hi")]);
    let save = |address: &str, extra: serde_json::Value| {
        let mut request = serde_json::json!({"accountId": f.account, "address": address});
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        f.core
            .identity_save(serde_json::from_value(request).unwrap())
    };
    let empty = serde_json::json!({});
    for address in [
        "a*b@@example.com",
        "*@-bad.com",
        "*@foo..bar",
        "*@example.*",
        "**@example..com",
    ] {
        assert_eq!(
            code(save(address, empty.clone())),
            (ErrorCode::Validation, Some("address".into()))
        );
    }
    for bcc in [
        serde_json::json!(["bad address"]),
        serde_json::json!(["a@x", "b@x", "c@x", "d@x", "e@x", "f@x"]),
    ] {
        assert_eq!(
            code(save("*@Example.invalid", serde_json::json!({"bcc": bcc}))),
            (ErrorCode::Validation, Some("bcc".into()))
        );
    }
    let list = save(
        "*@Example.invalid",
        serde_json::json!({"bcc": [" B@x ", "b@X", "c@x"]}),
    )
    .unwrap();
    let wildcard = &list[1];
    assert!(wildcard.is_wildcard);
    assert!(!list[0].is_wildcard && list[0].bcc.is_empty());
    assert_eq!(wildcard.bcc, ["B@x", "c@x"]);
    assert_eq!(
        code(save("*@EXAMPLE.invalid", empty)),
        (ErrorCode::Validation, Some("address".into()))
    );
    let kept = save(&wildcard.address, serde_json::json!({"id": wildcard.id})).unwrap();
    assert_eq!(kept[1].bcc, wildcard.bcc);
    let cleared = save(
        &wildcard.address,
        serde_json::json!({"id": wildcard.id, "bcc": []}),
    )
    .unwrap();
    assert!(cleared[1].bcc.is_empty());

    let default = |identity_id| {
        f.core
            .identity_set_default(crate::SetDefaultIdentityRequest {
                account_id: f.account.clone(),
                identity_id,
            })
    };
    assert_eq!(
        code(default(wildcard.id.clone())),
        (ErrorCode::Validation, Some("identityId".into()))
    );
    let list = save("ok@x", serde_json::json!({})).unwrap();
    default(list[2].id.clone()).unwrap();
    assert_eq!(
        code(save("*@x", serde_json::json!({"id": list[2].id}))),
        (ErrorCode::Validation, Some("address".into()))
    );
}

#[tokio::test]
async fn literal_star_identities_keep_their_default_and_only_match_exactly() {
    let f = fixture(&[plain("hi")]);
    // Same column defaults as an identity carried over from v46.
    let legacy = id();
    f.db.execute(
        "INSERT INTO sender_identities (id,account_id,address,is_default,created_at,updated_at)
        VALUES (?1, ?2, '*@example.org', 1, 't', 't')",
        params![legacy, f.account],
    )
    .unwrap();
    let configured = save_alias(&f, "A*b@example.net", serde_json::json!({}));
    assert!(configured.iter().all(|identity| !identity.is_wildcard));
    let mut request = f.blank(Some(&f.account));
    request.to = vec![who(None, "bob@example.net")];
    request.subject = "A literal sender".into();
    let draft = f.core.draft_create(request, NONE).unwrap();
    assert_eq!(draft.sender_address.as_deref(), Some("*@example.org"));
    let (queued, _) = f
        .core
        .accounts()
        .unwrap()
        .queue_send(
            &crate::QueueSendRequest {
                draft_id: draft.id,
                expected_revision: draft.revision,
                client_mutation_id: id(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            30,
            chrono::Utc::now(),
        )
        .unwrap();
    assert_eq!(queued.sender_email_address, "*@example.org");
    assert!(
        f.core
            .accounts()
            .unwrap()
            .overview_own_addresses()
            .unwrap()
            .contains(&"*@example.org".into())
    );
    let create = |address: &str| {
        let mut request = f.blank(None);
        request.sender_address = Some(address.into());
        f.core.draft_create(request, NONE)
    };
    assert_eq!(
        code(create("other@example.org")).0,
        ErrorCode::SenderUnavailable
    );
    assert_eq!(
        create("a*B@example.net").unwrap().sender_address.as_deref(),
        Some("A*b@example.net")
    );
    let list = save_alias(&f, "*@example.net", serde_json::json!({}));
    assert!(list.iter().any(|identity| identity.is_wildcard));
    assert_eq!(
        code(create("unknown*sender@example.net")).0,
        ErrorCode::SenderUnavailable
    );
    assert_eq!(
        code(create("*@example.net")).0,
        ErrorCode::SenderUnavailable
    );
}

#[tokio::test]
async fn wildcard_senders_use_concrete_addresses_and_prefer_exact_owners() {
    let f = fixture(&[plain("hi")]);
    let other = f.add_account("primary@Example.invalid", "2099-01-01T00:00:00Z");
    save_alias(
        &f,
        "*@example.invalid",
        serde_json::json!({"senderName":"Wildcard"}),
    );
    save_alias(
        &f,
        "Exact@example.invalid",
        serde_json::json!({"senderName":"Exact"}),
    );
    let create = |address: &str, account: Option<&str>| {
        let mut request = f.blank(account);
        request.sender_address = Some(address.into());
        f.core.draft_create(request, "")
    };
    let draft = create(" Mixed+box@Example.invalid ", None).unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("Mixed+box@Example.invalid")
    );
    assert_eq!(draft.account_id, f.account);
    assert_eq!(
        create("primary@example.invalid", None).unwrap().account_id,
        other
    );
    assert_eq!(
        create("fixture@example.invalid", Some(&f.account))
            .unwrap()
            .sender_address,
        None
    );
    assert_eq!(
        create("exact@example.invalid", Some(&f.account))
            .unwrap()
            .sender_address
            .as_deref(),
        Some("Exact@example.invalid")
    );
    for invalid in [
        "*@example.invalid",
        "a*b@example.invalid",
        ".bad@example.invalid",
        "me@sub.example.invalid",
    ] {
        assert_eq!(
            code(create(invalid, Some(&f.account))).0,
            ErrorCode::SenderUnavailable
        );
    }
    let update = UpdateDraftRequest {
        id: draft.id,
        expected_revision: draft.revision,
        account_id: None,
        to: vec![],
        cc: vec![],
        bcc: vec![],
        sender_address: Some(Some("Other@example.invalid".into())),
        subject: String::new(),
        body_html: String::new(),
        detach_thread: None,
    };
    assert_eq!(
        f.core
            .draft_update(update)
            .unwrap()
            .sender_address
            .as_deref(),
        Some("Other@example.invalid")
    );
    save_alias(
        &f,
        "*@example.invalid",
        serde_json::json!({"accountId": other}),
    );
    assert_eq!(
        code(create("new@example.invalid", None)),
        (ErrorCode::Validation, Some("senderAddress".into()))
    );
    assert_eq!(
        create("exact@example.invalid", None).unwrap().account_id,
        f.account
    );
}

#[tokio::test]
async fn wildcard_replies_drop_the_tag_and_keep_other_domain_recipients() {
    let f = fixture(&[plain("hi")]);
    save_alias(&f, "*@team.invalid", serde_json::json!({"hidden": true}));
    let to = r#"[{"name":null,"address":"Support+thread@Team.invalid"},{"name":null,"address":"Bob@team.invalid"}]"#;
    f.set_headers(0, "Hi", ("Ann", "ann@team.invalid"), (to, "[]", "[]"), None);
    let draft = f.derive(0, DraftKind::ReplyAll).unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("Support@Team.invalid")
    );
    assert_eq!(
        draft.to,
        [
            who(Some("Ann"), "ann@team.invalid"),
            who(None, "Bob@team.invalid")
        ]
    );

    f.set_headers(
        0,
        "Hi",
        ("Our sender", "MINE+sent@Team.invalid"),
        (to, "[]", "[]"),
        None,
    );
    let incoming = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(
        incoming.sender_address.as_deref(),
        Some("Support@Team.invalid")
    );
    assert_eq!(
        incoming.to,
        [who(Some("Our sender"), "MINE+sent@Team.invalid")]
    );
    f.db.execute(
        "UPDATE folders SET role='sent' WHERE id=(SELECT folder_id FROM messages WHERE id=?1)",
        [&f.emails[0]],
    )
    .unwrap();
    let follow_up = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(
        follow_up.sender_address.as_deref(),
        Some("MINE@Team.invalid")
    );
    assert_eq!(
        follow_up.to,
        [
            who(None, "Support+thread@Team.invalid"),
            who(None, "Bob@team.invalid")
        ]
    );

    save_alias(&f, "bob@team.invalid", serde_json::json!({}));
    f.set_headers(
        0,
        "Hi",
        ("Ann", "ann@remote.invalid"),
        (to, "[]", "[]"),
        None,
    );
    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(reply.sender_address.as_deref(), Some("bob@team.invalid"));
}

#[tokio::test]
async fn only_accepted_wildcard_senders_count_as_own() {
    let f = fixture(&[plain("hi")]);
    let list = save_alias(&f, "*@team.invalid", serde_json::json!({}));
    let own = || f.core.accounts().unwrap().overview_own_addresses().unwrap();
    assert_eq!(own(), ["fixture@example.invalid"]);
    f.set_headers(
        0,
        "Follow-up",
        ("Sales", "Sales+ticket@team.invalid"),
        (
            r#"[{"name":null,"address":"bob@team.invalid"}]"#,
            "[]",
            "[]",
        ),
        None,
    );
    assert_eq!(
        f.derive(0, DraftKind::Reply)
            .unwrap()
            .sender_address
            .as_deref(),
        Some("bob@team.invalid")
    );
    let mut request = f.blank(Some(&f.account));
    request.sender_address = Some("Sales@team.invalid".into());
    request.to = vec![who(None, "bob@team.invalid")];
    request.subject = "hi".into();
    let draft = f.core.draft_create(request, NONE).unwrap();
    let (item, _) = f
        .core
        .accounts()
        .unwrap()
        .queue_send(
            &crate::QueueSendRequest {
                draft_id: draft.id,
                expected_revision: draft.revision,
                client_mutation_id: id(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            30,
            chrono::Utc::now(),
        )
        .unwrap();
    assert_eq!(own(), ["fixture@example.invalid"]);
    f.db.execute(
        "UPDATE outbox SET state = 'accepted', accepted_at = first_queued_at WHERE id = ?1",
        [item.id],
    )
    .unwrap();
    assert_eq!(own(), ["fixture@example.invalid", "sales@team.invalid"]);
    assert_eq!(
        f.derive(0, DraftKind::Reply)
            .unwrap()
            .sender_address
            .as_deref(),
        Some("bob@team.invalid")
    );
    f.set_headers(
        0,
        "Follow-up",
        ("Sales", "Sales@team.invalid"),
        (
            r#"[{"name":null,"address":"bob@team.invalid"}]"#,
            "[]",
            "[]",
        ),
        None,
    );
    assert_eq!(
        f.derive(0, DraftKind::Reply)
            .unwrap()
            .sender_address
            .as_deref(),
        Some("Sales@team.invalid")
    );
    f.core
        .identity_delete(&alias_id(&list, "*@team.invalid"))
        .unwrap();
    assert_eq!(own(), ["fixture@example.invalid", "sales@team.invalid"]);
}

#[tokio::test]
async fn aliases_are_listed_after_the_primary_and_validated() {
    let f = fixture(&[plain("hi")]);
    let list = f.core.identities_list().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_primary && list[0].is_default && list[0].id.is_none());
    assert_eq!(list[0].address, "fixture@example.invalid");

    let list = save_alias(
        &f,
        " Sales@Example.invalid ",
        serde_json::json!({"senderName": "  Sales  ", "replyTo": "team@example.invalid", "hidden": true}),
    );
    assert_eq!(list.len(), 2);
    let alias = &list[1];
    assert_eq!(alias.address, "Sales@Example.invalid");
    assert_eq!(alias.sender_name.as_deref(), Some("Sales"));
    assert_eq!(alias.reply_to.as_deref(), Some("team@example.invalid"));
    assert!(alias.hidden && !alias.is_primary && !alias.is_default);

    let reject = |address: &str, extra: serde_json::Value| {
        let mut request = serde_json::json!({ "accountId": f.account, "address": address });
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        code(
            f.core
                .identity_save(serde_json::from_value(request).unwrap()),
        )
    };
    let field = |name: &str| (ErrorCode::Validation, Some(name.to_owned()));
    // Same address as another alias (any case) or as the primary.
    assert_eq!(
        reject("sales@example.invalid", serde_json::json!({})),
        field("address")
    );
    assert_eq!(
        reject("FIXTURE@example.invalid", serde_json::json!({})),
        field("address")
    );
    assert_eq!(
        reject("not an address", serde_json::json!({})),
        field("address")
    );
    assert_eq!(
        reject("x@example.invalid", serde_json::json!({"replyTo": "nope"})),
        field("replyTo")
    );
    assert_eq!(
        reject(
            "x@example.invalid",
            serde_json::json!({"senderName": "a\r\nBcc: b"})
        ),
        field("senderName")
    );

    // Editing keeps its id; making it the default moves the flag off the primary.
    let id = alias_id(&list, "Sales@Example.invalid");
    let list = f
        .core
        .identity_save(
            serde_json::from_value(serde_json::json!({
                "accountId": f.account, "id": id, "address": "sales@example.invalid",
            }))
            .unwrap(),
        )
        .unwrap();
    assert_eq!(list[1].address, "sales@example.invalid");
    assert!(!list[1].hidden && list[1].sender_name.is_none());
    let list = f
        .core
        .identity_set_default(crate::SetDefaultIdentityRequest {
            account_id: f.account.clone(),
            identity_id: Some(id.clone()),
        })
        .unwrap();
    assert!(!list[0].is_default && list[1].is_default);
    let list = f.core.identity_delete(&id).unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_default);
    assert_eq!(code(f.core.identity_delete(&id)).0, ErrorCode::NotFound);
}

#[tokio::test]
async fn new_drafts_use_the_default_or_the_requested_address() {
    let f = fixture(&[plain("hi")]);
    let list = save_alias(&f, "sales@example.invalid", serde_json::json!({}));
    let draft = f.core.draft_create(f.blank(None), "").unwrap();
    assert_eq!(draft.sender_address, None);

    f.core
        .identity_set_default(crate::SetDefaultIdentityRequest {
            account_id: f.account.clone(),
            identity_id: Some(alias_id(&list, "sales@example.invalid")),
        })
        .unwrap();
    let draft = f.core.draft_create(f.blank(None), "").unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("sales@example.invalid")
    );

    // Asking for the primary address stores it as the primary.
    let mut request = f.blank(Some(&f.account));
    request.sender_address = Some("Fixture@Example.invalid".into());
    assert_eq!(
        f.core.draft_create(request, "").unwrap().sender_address,
        None
    );

    // Without an account the address picks it.
    let other = f.add_account("other@example.com", "2099-01-01T00:00:00Z");
    let mut request = f.blank(None);
    request.sender_address = Some("SALES@example.invalid".into());
    let draft = f.core.draft_create(request, &other).unwrap();
    assert_eq!(draft.account_id, f.account);
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("sales@example.invalid")
    );

    // Another account's or an unknown address is refused.
    let mut request = f.blank(Some(&other));
    request.sender_address = Some("sales@example.invalid".into());
    assert_eq!(
        code(f.core.draft_create(request, "")).0,
        ErrorCode::SenderUnavailable
    );
    let mut request = f.blank(None);
    request.sender_address = Some("nobody@example.invalid".into());
    assert_eq!(
        code(f.core.draft_create(request, "")).0,
        ErrorCode::SenderUnavailable
    );
}

#[tokio::test]
async fn updates_change_or_reset_the_address() {
    let f = fixture(&[plain("hi")]);
    save_alias(&f, "sales@example.invalid", serde_json::json!({}));
    let draft = f.core.draft_create(f.blank(None), "").unwrap();
    let update = |draft: &Draft, account: Option<&str>, sender: Option<&str>| UpdateDraftRequest {
        sender_address: sender.map(|address| Some(address.to_owned())),
        id: draft.id.clone(),
        expected_revision: draft.revision,
        account_id: account.map(str::to_owned),
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "s".into(),
        body_html: String::new(),
        detach_thread: None,
    };
    let draft = f
        .core
        .draft_update(update(&draft, None, Some("Sales@example.invalid")))
        .unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("sales@example.invalid")
    );
    // Omitted keeps it.
    let draft = f.core.draft_update(update(&draft, None, None)).unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("sales@example.invalid")
    );
    assert_eq!(
        code(
            f.core
                .draft_update(update(&draft, None, Some("x@example.invalid")))
        )
        .0,
        ErrorCode::SenderUnavailable
    );
    // Another account starts from its own default.
    let other = f.add_account("other@example.com", "2099-01-01T00:00:00Z");
    let moved = f
        .core
        .draft_update(update(&draft, Some(&other), None))
        .unwrap();
    assert_eq!(
        (moved.account_id.as_str(), moved.sender_address.as_deref()),
        (other.as_str(), None)
    );
    // The primary address, spelled out, is the primary.
    let back = f
        .core
        .draft_update(update(
            &moved,
            Some(&f.account),
            Some("fixture@example.invalid"),
        ))
        .unwrap();
    assert_eq!(back.sender_address, None);

    // An explicit null is the primary address too.
    let aliased = f
        .core
        .draft_update(update(&back, None, Some("sales@example.invalid")))
        .unwrap();
    let primary: UpdateDraftRequest = serde_json::from_value(serde_json::json!({
        "id": aliased.id, "expectedRevision": aliased.revision, "accountId": null,
        "senderAddress": null, "to": [], "cc": [], "bcc": [], "subject": "s", "bodyHtml": "",
    }))
    .unwrap();
    assert_eq!(primary.sender_address, Some(None));
    assert_eq!(f.core.draft_update(primary).unwrap().sender_address, None);
}

fn alias_mail(delivered_to: &str) -> Vec<u8> {
    format!("Delivered-To: {delivered_to}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhi")
        .into_bytes()
}

#[tokio::test]
async fn replies_answer_from_the_alias_the_message_reached() {
    let f = fixture(&[
        plain("hi"),
        alias_mail("hidden@example.invalid"),
        plain("hi"),
    ]);
    save_alias(&f, "Sales@example.invalid", serde_json::json!({}));
    save_alias(
        &f,
        "hidden@example.invalid",
        serde_json::json!({"hidden": true}),
    );
    let to = |to: &str, cc: &str| {
        (
            format!(
                r#"[{{"name":null,"address":"{to}"}},{{"name":"Bob","address":"bob@example.com"}}]"#
            ),
            format!(r#"[{{"name":null,"address":"{cc}"}}]"#),
        )
    };

    // Sent to the alias: answered from it, and reply-all leaves every own address out.
    let (to_json, cc_json) = to("sales+news@EXAMPLE.invalid", "fixture@example.invalid");
    f.set_headers(
        0,
        "Hi",
        ("Ann", "ann@example.com"),
        (&to_json, &cc_json, "[]"),
        None,
    );
    let draft = f.derive(0, DraftKind::ReplyAll).unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("Sales@example.invalid")
    );
    assert_eq!(
        draft.to,
        vec![
            who(Some("Ann"), "ann@example.com"),
            who(Some("Bob"), "bob@example.com")
        ]
    );
    assert!(draft.cc.is_empty());
    assert_eq!(
        f.derive(0, DraftKind::Forward)
            .unwrap()
            .sender_address
            .as_deref(),
        Some("Sales@example.invalid")
    );

    // Not in To or Cc (Bcc, a list): the delivery header tells; hidden aliases count.
    let (to_json, cc_json) = to("list@example.org", "carol@example.org");
    f.set_headers(
        1,
        "Hi",
        ("Ann", "ann@example.com"),
        (&to_json, &cc_json, "[]"),
        None,
    );
    assert_eq!(
        f.derive(1, DraftKind::Reply)
            .unwrap()
            .sender_address
            .as_deref(),
        Some("hidden@example.invalid")
    );

    // Nothing matches: the account default, unless the request names one.
    f.set_headers(
        2,
        "Hi",
        ("Ann", "ann@example.com"),
        (&to_json, &cc_json, "[]"),
        None,
    );
    assert_eq!(f.derive(2, DraftKind::Reply).unwrap().sender_address, None);
    let asked = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: Some("sales@example.invalid".into()),
            email_id: f.emails[2].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    assert_eq!(
        asked.sender_address.as_deref(),
        Some("Sales@example.invalid")
    );

    // A message sent from the alias is followed up from it, to its recipients.
    f.set_headers(
        2,
        "Mine",
        ("Me", "sales@example.invalid"),
        (
            r#"[{"name":"Bob","address":"bob@example.com"}]"#,
            "[]",
            "[]",
        ),
        None,
    );
    let draft = f.derive(2, DraftKind::Reply).unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("Sales@example.invalid")
    );
    assert_eq!(draft.to, vec![who(Some("Bob"), "bob@example.com")]);
}

#[tokio::test]
async fn an_alias_can_start_with_its_own_signature() {
    let f = fixture(&[plain("hi")]);
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Work".into(),
            body_html: "<p>Work</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    let work = state.signatures[0].id.clone();
    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Sales".into(),
            body_html: "<p>Sales team</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    let sales = state
        .signatures
        .iter()
        .find(|s| s.name == "Sales")
        .unwrap()
        .id
        .clone();
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(work.clone()),
            ..Default::default()
        })
        .unwrap();
    save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({"signature": {"mode": "specific", "signatureId": sales}}),
    );
    save_alias(
        &f,
        "quiet@example.invalid",
        serde_json::json!({"signature": {"mode": "none"}}),
    );
    save_alias(&f, "plain@example.invalid", serde_json::json!({}));
    save_alias(
        &f,
        "*@example.invalid",
        serde_json::json!({"signature": {"mode": "none"}}),
    );
    let body = |sender: &str| {
        let mut request = f.blank(None);
        request.sender_address = Some(sender.into());
        f.core.draft_create(request, "").unwrap().body_html
    };
    assert!(body("sales@example.invalid").contains(&format!("data-mailx-signature=\"{sales}\"")));
    assert!(!body("quiet@example.invalid").contains("data-mailx-signature"));
    assert!(body("plain@example.invalid").contains(&format!("data-mailx-signature=\"{work}\"")));
    assert!(!body("derived@example.invalid").contains("data-mailx-signature"));
    assert!(body("fixture@example.invalid").contains(&format!("data-mailx-signature=\"{work}\"")));

    // Deleting the signature puts the alias back on the account's.
    f.core.delete_signature(&sales).unwrap();
    let list = f.core.identities_list().unwrap();
    let sales_alias = list
        .iter()
        .find(|identity| identity.address == "sales@example.invalid")
        .unwrap();
    assert_eq!(
        sales_alias.signature,
        crate::IdentitySignature::FollowAccount
    );
}

#[tokio::test]
async fn aliases_count_as_own_addresses_and_go_with_the_account() {
    let f = fixture(&[plain("hi")]);
    save_alias(&f, "sales@example.invalid", serde_json::json!({}));
    let own: Vec<String> =
        f.db.prepare("SELECT lower(address) FROM sender_identities")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
    assert_eq!(own, ["sales@example.invalid"]);
    f.db.execute("DELETE FROM accounts WHERE id = ?1", [&f.account])
        .unwrap();
    let left: i64 =
        f.db.query_row("SELECT COUNT(*) FROM sender_identities", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_draft_keeps_saving_after_its_alias_is_removed_but_cannot_be_sent() {
    let f = fixture(&[plain("hi")]);
    let list = save_alias(&f, "sales@example.invalid", serde_json::json!({}));
    let mut request = f.blank(None);
    request.sender_address = Some("sales@example.invalid".into());
    let draft = f.core.draft_create(request, "").unwrap();
    f.core
        .identity_delete(&alias_id(&list, "sales@example.invalid"))
        .unwrap();
    // The composer saves its whole state, the stale address included.
    let saved = f
        .core
        .draft_update(UpdateDraftRequest {
            sender_address: Some(Some("Sales@example.invalid".into())),
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: Some(f.account.clone()),
            to: vec![who(None, "ann@example.com")],
            cc: vec![],
            bcc: vec![],
            subject: "kept".into(),
            body_html: "<p>still here</p>".into(),
            detach_thread: None,
        })
        .unwrap();
    assert_eq!(saved.subject, "kept");
    assert_eq!(
        saved.sender_address.as_deref(),
        Some("sales@example.invalid")
    );
    let error = f
        .core
        .queue_send(
            crate::Caller::Composer,
            crate::QueueSendRequest {
                draft_id: saved.id.clone(),
                expected_revision: saved.revision,
                client_mutation_id: id(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            0,
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::SenderUnavailable);
}

#[tokio::test]
async fn sender_requests_replay_regardless_of_case_and_ambiguous_addresses_are_refused() {
    let f = fixture(&[plain("hi")]);
    save_alias(&f, "sales@example.invalid", serde_json::json!({}));
    let mut first = f.blank(None);
    first.sender_address = Some("Sales@Example.invalid".into());
    let mut again = first.clone();
    again.sender_address = Some(" sales@example.invalid ".into());
    let a = f.core.draft_create(first, "").unwrap();
    let b = f.core.draft_create(again, "").unwrap();
    assert_eq!(a.id, b.id);

    // Another account with the same address: the account must be named.
    let other = f.add_account("other@example.com", "2099-01-01T00:00:00Z");
    f.core
        .identity_save(
            serde_json::from_value(
                serde_json::json!({"accountId": other, "address": "sales@example.invalid"}),
            )
            .unwrap(),
        )
        .unwrap();
    let mut request = f.blank(None);
    request.sender_address = Some("sales@example.invalid".into());
    assert_eq!(
        code(f.core.draft_create(request, "")),
        (ErrorCode::Validation, Some("senderAddress".into()))
    );
    let mut request = f.blank(Some(&other));
    request.sender_address = Some("sales@example.invalid".into());
    assert_eq!(f.core.draft_create(request, "").unwrap().account_id, other);
}

#[tokio::test]
async fn an_alias_the_primary_became_is_not_listed_twice() {
    let f = fixture(&[plain("hi")]);
    save_alias(&f, "new@example.invalid", serde_json::json!({}));
    f.db.execute(
        "UPDATE accounts SET email_address = 'NEW@example.invalid' WHERE id = ?1",
        [&f.account],
    )
    .unwrap();
    let list = f.core.identities_list().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].is_primary);
}

#[tokio::test]
async fn aliases_keep_the_order_they_were_added_in_even_within_one_millisecond() {
    let f = fixture(&[plain("hi")]);
    for n in 0..20 {
        save_alias(
            &f,
            &format!("a{n:02}@example.invalid"),
            serde_json::json!({}),
        );
    }
    // Same timestamp for all: only the insertion order is left to sort by.
    f.db.execute(
        "UPDATE sender_identities SET created_at = '2026-01-01T00:00:00.000Z'",
        [],
    )
    .unwrap();
    let addresses: Vec<String> = f
        .core
        .identities_list()
        .unwrap()
        .into_iter()
        .skip(1)
        .map(|identity| identity.address)
        .collect();
    let expected: Vec<String> = (0..20)
        .map(|n| format!("a{n:02}@example.invalid"))
        .collect();
    assert_eq!(addresses, expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detached_partial_message_cannot_be_forwarded_or_exported_with_zero_byte_stubs() {
    let raw = b"From: alice@example.test\r\nSubject: Big file\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello\r\n\
--b\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
X-MailX-Deferred-Attachment: 25000\r\n\r\n\
--b--\r\n"
        .to_vec();
    let f = fixture(&[raw]);
    f.db.execute(
        "UPDATE messages SET sync_link_state = 'detached' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE message_bodies SET is_partial = 1 WHERE message_id = ?1",
        [&f.emails[0]],
    )
    .unwrap();

    // Forwarding a detached partial message must fail with BodyNotCached instead of
    // attaching a 0-byte deferred placeholder to the outgoing draft.
    let forward_err = f.derive(0, DraftKind::Forward).unwrap_err();
    assert_eq!(forward_err.code, ErrorCode::BodyNotCached);

    // Exporting as .eml via MailxCore::export_local_message must likewise fail cleanly.
    let export_err = f.core.export_local_message(&f.emails[0]).unwrap_err();
    assert_eq!(export_err.code, ErrorCode::BodyNotCached);
}

#[tokio::test]
async fn create_draft_from_with_quoted_text_quotes_excerpt_and_validates_bounds() {
    let f = fixture(&[plain("第一段完整原文\n第二段不应出现")]);
    let mutation_id = id();
    let request = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Reply,
        client_mutation_id: mutation_id.clone(),
        signature: None,
        template: None,
        quoted_text: Some("第一段精选摘要\n<script>alert(1)</script>".into()),
    };
    let draft = f
        .core
        .create_draft_from_localized(request.clone(), crate::SupportedLocale::ZhCn)
        .unwrap();
    assert!(draft.body_text.contains("写道："), "{}", draft.body_text);
    assert!(
        draft.body_text.contains("> 第一段精选摘要"),
        "{}",
        draft.body_text
    );
    assert!(
        !draft.body_text.contains("第二段不应出现"),
        "{}",
        draft.body_text
    );
    assert!(
        draft.body_html.contains("<blockquote>")
            && draft
                .body_html
                .contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{}",
        draft.body_html
    );
    assert!(!draft.body_html.contains("<script>"), "{}", draft.body_html);

    // Exact idempotency replay returns the identical draft.
    let replay = f
        .core
        .create_draft_from_localized(request.clone(), crate::SupportedLocale::En)
        .unwrap();
    assert_eq!(replay, draft);

    // Same client_mutation_id with different quoted_text or None conflicts.
    let mut different_quote = request.clone();
    different_quote.quoted_text = Some("另一段摘要".into());
    assert_eq!(
        code(f.core.create_draft_from(different_quote)).0,
        ErrorCode::IdempotencyConflict
    );
    let mut no_quote = request;
    no_quote.quoted_text = None;
    assert_eq!(
        code(f.core.create_draft_from(no_quote)).0,
        ErrorCode::IdempotencyConflict
    );

    // Forward rejects quoted_text.
    let forward_with_quote = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Forward,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: Some("excerpt".into()),
    };
    assert_eq!(
        code(f.core.create_draft_from(forward_with_quote)),
        (ErrorCode::Validation, Some("quotedText".into()))
    );

    // Blank quoted_text fails validation.
    let blank_quote = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: Some("   \n\t ".into()),
    };
    assert_eq!(
        code(f.core.create_draft_from(blank_quote)),
        (ErrorCode::Validation, Some("quotedText".into()))
    );

    // ReplyAll also supports quoted_text, and oversized excerpts (> 1_000_000 bytes) fail validation.
    let reply_all_quote = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::ReplyAll,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: Some("仅引用这段".into()),
    };
    let reply_all = f
        .core
        .create_draft_from_localized(reply_all_quote, crate::SupportedLocale::ZhCn)
        .unwrap();
    assert!(reply_all.body_text.contains("> 仅引用这段"));
    assert!(!reply_all.body_text.contains("第二段不应出现"));

    let oversized_quote = CreateDraftFromRequest {
        sender_address: None,
        email_id: f.emails[0].clone(),
        kind: DraftKind::Reply,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: Some("a".repeat(1_000_001)),
    };
    assert_eq!(
        code(f.core.create_draft_from(oversized_quote)),
        (ErrorCode::Validation, Some("quotedText".into()))
    );
}

#[tokio::test]
async fn edit_as_new_keeps_the_originals_headers_and_body_without_a_quote() {
    let raw = b"From: Me <fixture@example.invalid>\r\n\
                To: Ann <ann@example.com>, fixture@example.invalid\r\n\
                Cc: cc@example.com\r\n\
                Bcc: hidden@example.com\r\n\
                Subject: Weekly report\r\n\
                Message-ID: <weekly-1@example.invalid>\r\n\
                References: <older@example.com>\r\n\
                Content-Type: text/plain; charset=utf-8\r\n\r\n\
                Body line one\r\nBody line two\r\n"
        .to_vec();
    let f = fixture(&[raw]);
    f.set_headers(
        0,
        "Weekly report",
        ("Me", "fixture@example.invalid"),
        (
            r#"[{"name":"Ann","address":"ann@example.com"},{"name":null,"address":"fixture@example.invalid"}]"#,
            r#"[{"name":null,"address":"cc@example.com"}]"#,
            "[]",
        ),
        Some("weekly-1@example.invalid"),
    );
    let draft = f.derive(0, DraftKind::New).unwrap();
    assert_eq!(draft.kind, DraftKind::New);
    assert_eq!(draft.subject, "Weekly report");
    assert_eq!(draft.source_email_id.as_deref(), Some(f.emails[0].as_str()));
    assert_eq!(draft.sender_address, None);
    // The original recipients are kept as they were, including the account's own address.
    let to: Vec<&str> = draft.to.iter().map(|a| a.address.as_str()).collect();
    assert_eq!(to, ["ann@example.com", "fixture@example.invalid"]);
    assert_eq!(draft.cc[0].address, "cc@example.com");
    assert_eq!(draft.bcc[0].address, "hidden@example.com");
    assert!(draft.in_reply_to.is_none());
    assert!(draft.references.is_none());
    assert!(draft.attachments.is_empty());
    assert!(!draft.body_html.contains("<blockquote>"));
    assert!(!draft.body_html.contains("----------"));
    assert!(!draft.body_text.contains("写道"));
    assert!(draft.body_text.contains("Body line one"));
    assert!(draft.body_text.contains("Body line two"));
    // The user's own content from the start: listed, never treated as a blank new draft.
    assert!(draft.untouched_fingerprint.is_none());
    assert!(!draft.is_blank());
    assert!(
        f.core
            .draft_list(None)
            .unwrap()
            .iter()
            .any(|item| item.id == draft.id)
    );
    assert_eq!(
        code(f.core.create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind: DraftKind::New,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: Some("excerpt".into()),
        })),
        (ErrorCode::Validation, Some("quotedText".into()))
    );
}

#[tokio::test]
async fn edit_as_new_skips_default_template_and_signature_but_honours_explicit_ones() {
    let f = fixture(&[plain("Original body")]);
    let templates = f
        .core
        .save_template(crate::SaveTemplateRequest {
            id: None,
            name: "Weekly".into(),
            subject: "Template subject".into(),
            body_html: "<p>Template body</p>".into(),
            staged_images: vec![],
            kept_attachments: None,
            staged_attachments: vec![],
            ..Default::default()
        })
        .unwrap();
    let template_id = templates.templates[0].id.clone();
    f.core
        .set_default_template(crate::SetDefaultTemplateRequest {
            kind: DraftKind::New,
            template_id: Some(template_id.clone()),
        })
        .unwrap();
    let signatures = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Work".into(),
            body_html: "<p>Default signature</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap();
    let signature_id = signatures.signatures[0].id.clone();
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(signature_id.clone()),
            ..Default::default()
        })
        .unwrap();

    let draft = f.derive(0, DraftKind::New).unwrap();
    assert!(!draft.body_html.contains("Template body"));
    assert!(!draft.body_html.contains("Default signature"));
    assert_eq!(draft.subject, "Synthetic fixture");
    assert!(draft.body_html.contains("Original body"));

    // An explicit template or signature from the caller still applies.
    let explicit = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind: DraftKind::New,
            client_mutation_id: id(),
            signature: Some(crate::DraftSignatureSelection::Specific {
                signature_id: signature_id.clone(),
            }),
            template: Some(crate::DraftTemplateSelection::Specific {
                template_id: template_id.clone(),
            }),
            quoted_text: None,
        })
        .unwrap();
    assert!(explicit.body_html.contains("Template body"));
    assert!(explicit.body_html.contains("Default signature"));
    assert!(explicit.body_html.contains("Original body"));
    // The template's subject is not forced onto an edit-as-new draft.
    assert_eq!(explicit.subject, "Synthetic fixture");
}

#[tokio::test]
async fn edit_as_new_restores_mailx_rich_text_as_editor_attributes() {
    // The shape MailX's outgoing HTML has: controlled inline styles on the
    // tags the composer emits, inside the outer document wrapper.
    let html = "<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;font-size:14px;line-height:1.5;white-space:pre-wrap\">\
        <h2 style=\"margin:0;font-size:18px;font-weight:bold;text-align:center\">Heading</h2>\
        <p style=\"margin:0;text-align:right\"><span style=\"color:#dc2626\"><mark style=\"background-color:#fef08a;color:inherit\">Warm</mark></span></p>\
        <p style=\"margin:0 0 0 2em;text-indent:2em\"><span style=\"font-family:'Songti SC','SimSun','Noto Serif CJK SC',Georgia,serif;font-size:18px\">Big serif</span></p>\
        <p style=\"margin:0\"><span style=\"font-family:'FangSong_GB2312',sans-serif\">Official text</span></p>\
        <ol start=\"3\"><li><p style=\"margin:0\"><a href=\"https://example.com/\">Link</a></p></li></ol>\
        <p style=\"margin:0\"><img src=\"https://tracker.example/x.png\" alt=\"chart\"></p>\
        </div>";
    let raw = format!("Content-Type: text/html; charset=utf-8\r\n\r\n{html}").into_bytes();
    let g = fixture(&[raw]);
    let edited = g.derive(0, DraftKind::New).unwrap();
    for expected in [
        "<h2 data-align=\"center\">Heading</h2>",
        "<p data-align=\"right\">",
        "<span data-color=\"red\"><mark data-highlight=\"yellow\">Warm</mark></span>",
        "<p data-indent=\"1\" data-first-indent=\"1\">",
        "<span data-font=\"serif\" data-size=\"18\">Big serif</span>",
        "<span data-font=\"family:FangSong_GB2312\">Official text</span>",
        "<ol start=\"3\">",
        "href=\"https://example.com/\"",
        "chart",
    ] {
        assert!(
            edited.body_html.contains(expected),
            "{expected} in {}",
            edited.body_html
        );
    }
    for forbidden in [
        "style=",
        "<script",
        "tracker.example",
        "data-mailx-",
        "<div",
    ] {
        assert!(!edited.body_html.contains(forbidden), "{forbidden}");
    }
}

#[tokio::test]
async fn edit_as_new_carries_attachments_and_inline_images_as_user_content() {
    let cid = "logo@example.test";
    let f = fixture(&[html_with_image(cid)]);
    let edited = f.derive(0, DraftKind::New).unwrap();
    let [image] = inline_of(&edited)[..] else {
        panic!(
            "the edit-as-new draft carries one inline image, got {:?}",
            edited.attachments
        );
    };
    assert_eq!(image.origin, AttachmentOrigin::User);
    let new_cid = image
        .content_id
        .clone()
        .expect("inline copy has its own id");
    assert_ne!(new_cid, cid);
    assert!(edited.body_html.contains(&format!("cid:{new_cid}")));
    assert!(!edited.body_html.contains(cid));

    let g = fixture(&[mixed(&[(PDF, "JVBERi0xLjcgaGk=")])]);
    let request = CreateDraftFromRequest {
        sender_address: None,
        email_id: g.emails[0].clone(),
        kind: DraftKind::New,
        client_mutation_id: id(),
        signature: None,
        template: None,
        quoted_text: None,
    };
    let with_file = g.core.create_draft_from(request.clone()).unwrap();
    let [file] = &with_file.attachments[..] else {
        panic!("the edit-as-new draft carries the original attachment");
    };
    assert_eq!(file.file_name, "a.pdf");
    assert_eq!(file.origin, AttachmentOrigin::User);
    // A replay returns the same draft and adds no second copy of the files.
    let replay = g.core.create_draft_from(request).unwrap();
    assert_eq!(replay.id, with_file.id);
    assert_eq!(replay.attachments.len(), 1);
    let rows: i64 =
        g.db.query_row("SELECT COUNT(*) FROM draft_attachments", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn edit_as_new_does_not_send_from_a_wildcard_address_for_received_mail() {
    let f = fixture(&[plain("Hello")]);
    save_alias(&f, "*@example.com", serde_json::json!({"senderName": "Me"}));
    f.set_headers(
        0,
        "Hello",
        ("Colleague", "colleague@example.com"),
        (
            r#"[{"name":null,"address":"fixture@example.invalid"}]"#,
            "[]",
            "[]",
        ),
        None,
    );
    // Received mail from someone at the wildcard domain is not our address.
    let received = f.derive(0, DraftKind::New).unwrap();
    assert_eq!(received.sender_address, None);

    // A message in the sent folder may be sent from that concrete address.
    f.db.execute("UPDATE folders SET role = 'sent'", [])
        .unwrap();
    let sent = f.derive(0, DraftKind::New).unwrap();
    assert_eq!(
        sent.sender_address.as_deref(),
        Some("colleague@example.com")
    );
}

#[tokio::test]
async fn edit_as_new_keeps_an_existing_subject_prefix() {
    let f = fixture(&[plain("x")]);
    f.set_headers(
        0,
        "Re: Weekly report",
        ("Me", "fixture@example.invalid"),
        (r#"[{"name":null,"address":"ann@example.com"}]"#, "[]", "[]"),
        None,
    );
    let draft = f.derive(0, DraftKind::New).unwrap();
    assert_eq!(draft.subject, "Re: Weekly report");
}

#[tokio::test]
async fn edit_as_new_works_for_a_local_sent_copy() {
    let f = fixture(&[plain("x")]);
    save_alias(&f, "*@example.com", serde_json::json!({"senderName": "Me"}));
    let (email, _) = local_sent(&f, &sent_raw(true));
    let draft = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: email,
            kind: DraftKind::New,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    assert_eq!(draft.kind, DraftKind::New);
    assert_eq!(draft.subject, "Sent subject");
    assert_eq!(draft.to[0].address, "ann@example.com");
    assert_eq!(draft.cc[0].address, "cc@example.com");
    assert!(draft.bcc.is_empty());
    assert_eq!(draft.sender_address.as_deref(), Some("own@example.com"));
    assert!(draft.source_email_id.is_none());
    assert!(draft.in_reply_to.is_none());
    assert!(draft.body_text.contains("Sent body"));
    assert!(!draft.body_html.contains("<blockquote>"));
    let [file] = &draft.attachments[..] else {
        panic!("the local sent copy's attachment comes along");
    };
    assert_eq!(file.file_name, "note.txt");
    assert_eq!(file.origin, AttachmentOrigin::User);
}

#[tokio::test]
async fn edit_as_new_restores_explicit_bcc_from_local_sent_envelope_only() {
    let f = fixture(&[plain("x")]);
    let (email, outbox_id) = local_sent(&f, &sent_raw(false));
    // Outgoing MIME carries no Bcc header; explicit Bcc sits in the envelope
    // before `explicitRecipientCount`, while automatic alias Bcc sits after it.
    // Also verify resilience when `fromWildcard` was stored as SQLite integer 1.
    let envelope = serde_json::json!({
        "from": "own@example.com",
        "fromWildcard": 1,
        "recipients": [
            "ann@example.com",
            "cc@example.com",
            "secret@example.com",
            "auto-audit@example.com"
        ],
        "explicitRecipientCount": 3
    })
    .to_string();
    f.db.execute(
        "UPDATE outbox SET envelope = ?1 WHERE id = ?2",
        params![envelope, outbox_id],
    )
    .unwrap();

    let draft = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: email,
            kind: DraftKind::New,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    let to: Vec<&str> = draft.to.iter().map(|a| a.address.as_str()).collect();
    let cc: Vec<&str> = draft.cc.iter().map(|a| a.address.as_str()).collect();
    let bcc: Vec<&str> = draft.bcc.iter().map(|a| a.address.as_str()).collect();
    assert_eq!(to, ["ann@example.com"]);
    assert_eq!(cc, ["cc@example.com"]);
    assert_eq!(bcc, ["secret@example.com"]);

    // Legacy envelopes without `explicitRecipientCount` treat every recipient
    // as explicit, still filtering out To and Cc.
    let (legacy_email, legacy_outbox_id) = local_sent(&f, &sent_raw(false));
    let legacy_envelope = serde_json::json!({
        "from": "own@example.com",
        "recipients": ["ann@example.com", "cc@example.com", "legacy-bcc@example.com"]
    })
    .to_string();
    f.db.execute(
        "UPDATE outbox SET envelope = ?1 WHERE id = ?2",
        params![legacy_envelope, legacy_outbox_id],
    )
    .unwrap();
    let legacy_draft = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: legacy_email,
            kind: DraftKind::New,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    let legacy_bcc: Vec<&str> = legacy_draft
        .bcc
        .iter()
        .map(|a| a.address.as_str())
        .collect();
    assert_eq!(legacy_bcc, ["legacy-bcc@example.com"]);
}

#[tokio::test]
async fn reply_draft_detach_thread_toggles_and_restores_headers() {
    let f = fixture(&[plain("hello")]);
    f.set_headers(
        0,
        "Original Topic",
        ("Ann", "ann@example.com"),
        ("[]", "[]", "[]"),
        Some("orig-1@example.test"),
    );
    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(reply.source_subject.as_deref(), Some("Original Topic"));
    assert!(!reply.thread_detached);
    assert_eq!(reply.in_reply_to.as_deref(), Some("<orig-1@example.test>"));
    let original_refs = reply.references.clone();

    // Detach the reply into a new conversation.
    let detached = f
        .core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: reply.id.clone(),
            expected_revision: reply.revision,
            account_id: None,
            to: reply.to.clone(),
            cc: reply.cc.clone(),
            bcc: reply.bcc.clone(),
            subject: "Brand New Topic".into(),
            body_html: reply.body_html.clone(),
            detach_thread: Some(true),
        })
        .unwrap();
    assert!(detached.thread_detached);
    assert!(detached.in_reply_to.is_none());
    assert!(detached.references.is_none());

    // Re-attach the reply: original reply headers are restored losslessly.
    let reattached = f
        .core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: detached.id.clone(),
            expected_revision: detached.revision,
            account_id: None,
            to: detached.to.clone(),
            cc: detached.cc.clone(),
            bcc: detached.bcc.clone(),
            subject: "Re: Original Topic".into(),
            body_html: detached.body_html.clone(),
            detach_thread: Some(false),
        })
        .unwrap();
    assert!(!reattached.thread_detached);
    assert_eq!(
        reattached.in_reply_to.as_deref(),
        Some("<orig-1@example.test>")
    );
    assert_eq!(reattached.references, original_refs);
}

#[tokio::test]
async fn reply_and_forward_default_signatures_resolve_across_global_account_and_alias() {
    let f = fixture(&[plain("hello")]);
    let save_sig = |name: &str, body: &str| -> String {
        let state = f
            .core
            .save_signature(crate::SaveSignatureRequest {
                id: None,
                name: name.into(),
                body_html: body.into(),
                editor_mode: None,
                staged_images: vec![],
            })
            .unwrap();
        state
            .signatures
            .iter()
            .find(|s| s.name == name)
            .unwrap()
            .id
            .clone()
    };

    let sig_new = save_sig("Full", "<p>Full Signature</p>");
    let sig_reply = save_sig("Short", "<p>Short Reply</p>");
    let sig_work = save_sig("Work", "<p>Work Signature</p>");
    let sig_acct_reply = save_sig("AcctReply", "<p>Account Reply</p>");

    // 1. Global new = sig_new, global reply = sig_reply.
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(sig_new.clone()),
            ..Default::default()
        })
        .unwrap();
    let state = f
        .core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            reply_selection: Some(crate::GlobalReplySignatureMode::Specific {
                signature_id: sig_reply.clone(),
            }),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        state.reply_default,
        crate::GlobalReplySignatureMode::Specific {
            signature_id: sig_reply.clone(),
        }
    );

    let new_draft = f.core.draft_create(f.blank(Some(&f.account)), "").unwrap();
    assert!(
        new_draft
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_new}\""))
    );
    for kind in [DraftKind::Reply, DraftKind::ReplyAll, DraftKind::Forward] {
        let derived = f.derive(0, kind).unwrap();
        assert!(
            derived
                .body_html
                .contains(&format!("data-mailx-signature=\"{sig_reply}\"")),
            "expected global reply signature for {kind:?}"
        );
    }

    // 2. Global reply = None suppresses reply/forward signatures while keeping new mail default.
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            reply_selection: Some(crate::GlobalReplySignatureMode::None),
            ..Default::default()
        })
        .unwrap();
    assert!(
        f.core
            .draft_create(f.blank(Some(&f.account)), "")
            .unwrap()
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_new}\""))
    );
    assert!(
        !f.derive(0, DraftKind::Reply)
            .unwrap()
            .body_html
            .contains("data-mailx-signature")
    );

    // Restore global reply = sig_reply.
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            reply_selection: Some(crate::GlobalReplySignatureMode::Specific {
                signature_id: sig_reply.clone(),
            }),
            ..Default::default()
        })
        .unwrap();

    // 3. Account sets new = sig_work, reply = Auto -> reply follows account's new (sig_work), NOT global reply.
    f.core
        .set_account_default_signature(crate::SetAccountSignatureRequest {
            account_id: f.account.clone(),
            selection: Some(crate::AccountSignatureMode::Specific {
                signature_id: sig_work.clone(),
            }),
            reply_selection: None,
        })
        .unwrap();
    assert!(
        f.derive(0, DraftKind::Reply)
            .unwrap()
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_work}\""))
    );

    // Account reply = FollowGlobal -> reply uses global reply (sig_reply).
    f.core
        .set_account_default_signature(crate::SetAccountSignatureRequest {
            account_id: f.account.clone(),
            selection: None,
            reply_selection: Some(crate::AccountReplySignatureMode::FollowGlobal),
        })
        .unwrap();
    assert!(
        f.derive(0, DraftKind::Reply)
            .unwrap()
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_reply}\""))
    );

    // Account reply = None -> no signature on reply, sig_work still on new mail.
    f.core
        .set_account_default_signature(crate::SetAccountSignatureRequest {
            account_id: f.account.clone(),
            selection: None,
            reply_selection: Some(crate::AccountReplySignatureMode::None),
        })
        .unwrap();
    assert!(
        !f.derive(0, DraftKind::Reply)
            .unwrap()
            .body_html
            .contains("data-mailx-signature")
    );
    assert!(
        f.core
            .draft_create(f.blank(Some(&f.account)), "")
            .unwrap()
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_work}\""))
    );

    // Account reply = Specific(sig_acct_reply).
    f.core
        .set_account_default_signature(crate::SetAccountSignatureRequest {
            account_id: f.account.clone(),
            selection: None,
            reply_selection: Some(crate::AccountReplySignatureMode::Specific {
                signature_id: sig_acct_reply.clone(),
            }),
        })
        .unwrap();
    assert!(
        f.derive(0, DraftKind::Forward)
            .unwrap()
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_acct_reply}\""))
    );

    // 4. Alias overrides: alias with new = sig_work and reply = Auto uses sig_work for replies;
    // explicit replySignature overrides independently.
    let save_alias = |address: &str, extra: serde_json::Value| {
        let mut req = serde_json::json!({
            "accountId": f.account,
            "address": address,
        });
        req.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        f.core
            .identity_save(serde_json::from_value(req).unwrap())
            .unwrap()
    };
    save_alias(
        "auto-alias@example.invalid",
        serde_json::json!({
            "signature": { "mode": "specific", "signatureId": sig_work },
        }),
    );
    save_alias(
        "split-alias@example.invalid",
        serde_json::json!({
            "signature": { "mode": "specific", "signatureId": sig_work },
            "replySignature": { "mode": "specific", "signatureId": sig_reply },
        }),
    );
    save_alias(
        "quiet-reply@example.invalid",
        serde_json::json!({
            "signature": { "mode": "specific", "signatureId": sig_work },
            "replySignature": { "mode": "none" },
        }),
    );
    let derive_as = |sender: &str, kind: DraftKind| {
        f.core
            .create_draft_from(CreateDraftFromRequest {
                sender_address: Some(sender.into()),
                email_id: f.emails[0].clone(),
                kind,
                signature: None,
                template: None,
                client_mutation_id: id(),
                quoted_text: None,
            })
            .unwrap()
    };
    assert!(
        derive_as("auto-alias@example.invalid", DraftKind::Reply)
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_work}\""))
    );
    assert!(
        derive_as("split-alias@example.invalid", DraftKind::Reply)
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_reply}\""))
    );
    assert!(
        !derive_as("quiet-reply@example.invalid", DraftKind::Reply)
            .body_html
            .contains("data-mailx-signature")
    );

    // 5. Deleting sig_reply cascades ONLY reply defaults and preserves new-mail overrides.
    let after_delete = f.core.delete_signature(&sig_reply).unwrap();
    assert_eq!(
        after_delete.reply_default,
        crate::GlobalReplySignatureMode::FollowNew
    );
    assert_eq!(after_delete.account_defaults.len(), 1);
    let identities = f.core.identities_list().unwrap();
    let split = identities
        .iter()
        .find(|i| i.address == "split-alias@example.invalid")
        .unwrap();
    assert_eq!(
        split.signature,
        crate::identities::IdentitySignature::Specific {
            signature_id: sig_work.clone()
        }
    );
    assert_eq!(
        split.reply_signature,
        crate::identities::IdentityReplySignature::Auto
    );
}

#[tokio::test]
async fn default_signature_divider_follows_compose_setting_and_dedups() {
    let f = fixture(&[plain("Original message")]);
    let settings = std::sync::Arc::new(crate::SettingsStore::open(f._directory.path()).unwrap());
    f.core.attach_settings_store(settings.clone());

    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Visual".into(),
            body_html: "<p>Alice</p>".into(),
            editor_mode: Some(crate::SignatureEditorMode::Visual),
            staged_images: vec![],
        })
        .unwrap();
    let visual_id = state.signatures[0].id.clone();

    let state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "WithRule".into(),
            body_html: "<hr><p>Alice</p>".into(),
            editor_mode: Some(crate::SignatureEditorMode::Visual),
            staged_images: vec![],
        })
        .unwrap();
    let with_rule_id = state
        .signatures
        .iter()
        .find(|s| s.name == "WithRule")
        .unwrap()
        .id
        .clone();

    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(visual_id.clone()),
            ..Default::default()
        })
        .unwrap();

    let divider = crate::drafts::body::DEFAULT_SIGNATURE_DIVIDER_HTML;

    // 1. Default setting (signature_divider = true): new draft, reply draft, and apply_signature insert the divider inside the block.
    let draft = f.core.draft_create(f.blank(Some(&f.account)), "").unwrap();
    assert!(
        draft.body_html.contains(&format!(
            "<div data-mailx-signature=\"{visual_id}\" data-mailx-signature-mode=\"visual\">{divider}<p>Alice</p></div>"
        )),
        "{}",
        draft.body_html
    );
    assert!(draft.is_blank());

    let email_html = crate::drafts::body::email_document(&draft.body_html);
    assert!(email_html.contains(
        "<hr style=\"border:none;border-top:1px solid #b5c4df;width:210px;max-width:100%;margin:12px 0\">"
    ));
    assert!(!email_html.contains("data-mailx-signature"));

    let reply = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    assert!(reply.body_html.contains(divider), "{}", reply.body_html);

    // 2. Signature that already starts with <hr> does not get a duplicate divider.
    let dedup = f
        .core
        .draft_apply_signature(crate::ApplyDraftSignatureRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            signature_id: Some(with_rule_id),
        })
        .unwrap();
    assert_eq!(
        dedup.body_html.matches("<hr").count(),
        1,
        "{}",
        dedup.body_html
    );

    // 3. Clearing the signature removes the divider too.
    let cleared = f
        .core
        .draft_apply_signature(crate::ApplyDraftSignatureRequest {
            draft_id: draft.id.clone(),
            expected_revision: dedup.revision,
            signature_id: None,
        })
        .unwrap();
    assert!(!cleared.body_html.contains("<hr"), "{}", cleared.body_html);

    // 4. Turning signature_divider off omits the divider on new drafts and draft_apply_signature.
    settings
        .patch(crate::SettingsPatch {
            compose: Some(crate::ComposeSettings {
                signature_divider: false,
                ..crate::ComposeSettings::default()
            }),
            ..Default::default()
        })
        .unwrap();

    let no_divider = f.core.draft_create(f.blank(Some(&f.account)), "").unwrap();
    assert!(
        !no_divider.body_html.contains("<hr"),
        "{}",
        no_divider.body_html
    );

    let reapplied = f
        .core
        .draft_apply_signature(crate::ApplyDraftSignatureRequest {
            draft_id: cleared.id.clone(),
            expected_revision: cleared.revision,
            signature_id: Some(visual_id),
        })
        .unwrap();
    assert!(
        !reapplied.body_html.contains("<hr"),
        "{}",
        reapplied.body_html
    );

    let reply_no_divider = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    assert!(
        !reply_no_divider.body_html.contains("<hr"),
        "{}",
        reply_no_divider.body_html
    );
}

#[tokio::test]
async fn non_sendable_only_accounts_fail_compose_with_not_found_and_diagnostics() {
    use std::sync::{Arc, Mutex};

    use crate::diagnostics::{ComposeDiagnosticStage, DiagnosticEvent, DiagnosticSink};
    use crate::events::{CoreEvent, EventSink};

    struct DiagSink(Arc<Mutex<Vec<DiagnosticEvent>>>);
    impl EventSink for DiagSink {
        fn emit(&self, _: &CoreEvent) {}
        fn diagnostics(&self) -> Option<DiagnosticSink> {
            let log = self.0.clone();
            Some(Arc::new(move |event| log.lock().unwrap().push(event)))
        }
    }

    let directory = TempDir::new().unwrap();
    let diag_events = Arc::new(Mutex::new(Vec::new()));
    let raw = plain("Local archived message");
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[raw.as_slice()],
        Arc::new(DiagSink(diag_events.clone())),
    )
    .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    let account: String = db
        .query_row("SELECT id FROM accounts", [], |row| row.get(0))
        .unwrap();

    // Turn the sole account into a non-sendable local container (`email_address = ''`).
    db.execute(
        "UPDATE accounts SET protocol_kind = 'local', email_address = '' WHERE id = ?1",
        [&account],
    )
    .unwrap();

    let create_err = core
        .draft_create(
            CreateDraftRequest {
                sender_address: None,
                account_id: None,
                to: vec![],
                cc: vec![],
                bcc: vec![],
                subject: String::new(),
                body_html: String::new(),
                client_mutation_id: id(),
                signature: None,
                template: None,
            },
            NONE,
        )
        .unwrap_err();
    assert_eq!(create_err.code, ErrorCode::NotFound);

    let reply_err = core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: emails[0].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap_err();
    assert_eq!(reply_err.code, ErrorCode::NotFound);

    // Receive-only POP3 (no SMTP row in mail_connections) also returns NotFound.
    db.execute(
        "UPDATE accounts SET protocol_kind = 'pop3', email_address = 'pop@example.invalid' WHERE id = ?1",
        [&account],
    )
    .unwrap();
    let pop3_err = core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: emails[0].clone(),
            kind: DraftKind::Forward,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap_err();
    assert_eq!(pop3_err.code, ErrorCode::NotFound);

    let recorded = diag_events.lock().unwrap().clone();
    assert_eq!(
        recorded,
        vec![
            DiagnosticEvent::ComposeOpenFailure {
                stage: ComposeDiagnosticStage::CreateDraft,
                code: ErrorCode::NotFound,
            },
            DiagnosticEvent::ComposeOpenFailure {
                stage: ComposeDiagnosticStage::CreateDraftFrom,
                code: ErrorCode::NotFound,
            },
            DiagnosticEvent::ComposeOpenFailure {
                stage: ComposeDiagnosticStage::CreateDraftFrom,
                code: ErrorCode::NotFound,
            },
        ]
    );
}

#[tokio::test]
async fn create_draft_from_local_folder_message_falls_back_to_sendable_account() {
    use base64::Engine as _;

    let png_b64 = base64::engine::general_purpose::STANDARD.encode(MailxCore::body_test_png(2, 2));
    let raw = format!(
        concat!(
            "From: Alice <alice@sender.invalid>\r\n",
            "Subject: Imported note\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/related; boundary=\"b1\"\r\n\r\n",
            "--b1\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<p>See <img src=\"cid:orig-pic@sender.invalid\"></p>\r\n",
            "--b1\r\n",
            "Content-Type: image/png; name=\"dot.png\"\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "Content-ID: <orig-pic@sender.invalid>\r\n",
            "Content-Disposition: inline; filename=\"dot.png\"\r\n\r\n",
            "{}\r\n",
            "--b1--\r\n"
        ),
        png_b64
    )
    .into_bytes();
    let f = fixture(&[raw]);
    // Make the source message's account the non-sendable Local Folders container
    // (empty email_address) and add a separate sendable account.
    f.db.execute(
        "UPDATE accounts SET protocol_kind = 'local', email_address = '' WHERE id = ?1",
        [&f.account],
    )
    .unwrap();
    let sendable = f.add_account("me@work.invalid", "2026-10-21T00:00:00.000Z");

    let reply = f.derive(0, DraftKind::Reply).unwrap();
    assert_eq!(reply.account_id, sendable);

    let forward = f.derive(0, DraftKind::Forward).unwrap();
    assert_eq!(forward.account_id, sendable);
    assert_eq!(forward.attachments.len(), 1);
    let cid = forward.attachments[0].content_id.as_deref().unwrap();
    assert!(
        cid.ends_with("@work.invalid"),
        "expected forwarded inline cid under sendable account domain, got {cid}"
    );

    // Explicit sender_address pointing to a receive-only POP3 account must not
    // resolve to that non-sendable account.
    let receive_only = f.add_account("pop-only@work.invalid", "2026-10-22T00:00:00.000Z");
    f.db.execute(
        "UPDATE accounts SET protocol_kind = 'pop3' WHERE id = ?1",
        [&receive_only],
    )
    .unwrap();
    let err = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: Some("pop-only@work.invalid".into()),
            email_id: f.emails[0].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SenderUnavailable);
}

#[path = "variable_tests.rs"]
mod variable_tests;
