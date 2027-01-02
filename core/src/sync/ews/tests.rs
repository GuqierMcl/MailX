use super::*;
use crate::{
    accounts::sync_plan::tests::config,
    mail::{EmailListQuery, MailAddress},
    secrets::test_support::MemorySecrets,
    storage::Flag,
};
use serde_json::json;
use tempfile::TempDir;

pub(crate) struct Fixture {
    pub(crate) _directory: TempDir,
    pub(crate) service: AccountService,
    pub(crate) target: SyncTarget,
    pub(crate) now: DateTime<Utc>,
}

fn fixture() -> Fixture {
    fixture_with_ews(None)
}

pub(crate) fn fixture_with_ews(url: Option<&str>) -> Fixture {
    let directory = TempDir::new().unwrap();
    let mut service =
        AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
    let mut value = config(json!({"kind":"direct"}));
    if let Some(url) = url {
        value.as_object_mut().unwrap().remove("imap");
        value.as_object_mut().unwrap().remove("smtp");
        value["backend"] = json!("ews");
        value["ews"] = json!({"url":url,"username":"DOMAIN\\synthetic"});
    }
    let account = service
        .create(
            serde_json::from_value(
                json!({"requestId":uuid::Uuid::new_v4().to_string(),"config":value}),
            )
            .unwrap(),
        )
        .unwrap();
    let folders = [EwsFolder {
        id: "remote-inbox".into(),
        parent_id: None,
        name: "Inbox".into(),
        role: Some(EwsFolderRole::Inbox),
        total: 1,
        unread: 1,
    }];
    service
        .store_folders(
            &account.id,
            &account.mailbox_source_id,
            &folder_records(&folders),
        )
        .unwrap();
    let local = service
        .sync_folders(&account.id, &account.mailbox_source_id)
        .unwrap()
        .remove(0)
        .0;
    let target = SyncTarget {
        account_id: account.id,
        mailbox_source_id: account.mailbox_source_id,
        folder_id: local,
        uid_validity: UID_VALIDITY,
    };
    Fixture {
        _directory: directory,
        service,
        target,
        now: DateTime::parse_from_rfc3339("2026-11-16T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
    }
}

pub(crate) fn item(id: &str, now: DateTime<Utc>) -> EwsItem {
    EwsItem {
        id: id.into(),
        change_key: Some("key".into()),
        internet_message_id: Some(format!("<{id}@example.invalid>")),
        subject: format!("Synthetic {id}"),
        from: Some(MailAddress {
            name: None,
            address: "sender@example.invalid".into(),
        }),
        to: Vec::new(),
        cc: Vec::new(),
        reply_to: Vec::new(),
        received_at: Some(now),
        sent_at: Some(now),
        is_read: false,
        is_flagged: false,
        is_replied: false,
        is_forwarded: false,
        size: 100,
        has_attachments: Some(false),
        preview: None,
        in_reply_to: None,
        references: None,
    }
}

pub(in crate::sync) fn store(f: &mut Fixture, items: &[EwsItem], capped: bool) -> FolderRound {
    store_with(f, items, capped, HashSet::new())
}

fn store_with(
    f: &mut Fixture,
    items: &[EwsItem],
    capped: bool,
    without_recipients: HashSet<String>,
) -> FolderRound {
    let cursor = f
        .service
        .ensure_generation(&f.target, "2026-10-17")
        .unwrap()
        .unwrap();
    let hot_ids: HashSet<String> = items.iter().map(|item| item.id.clone()).collect();
    let snapshot = Snapshot {
        items: items.to_vec(),
        hot_ids,
        unseen_remote_ids: HashSet::new(),
        unseen_complete: false,
        flagged_remote_ids: HashSet::new(),
        flagged_complete: false,
        capped,
        without_recipients,
    };
    store_snapshot(&mut f.service, &f.target, &cursor, &snapshot, None, f.now)
        .unwrap()
        .0
}

pub(crate) fn emails(f: &Fixture) -> Vec<crate::mail::EmailSummary> {
    f.service
        .list_emails(
            &serde_json::from_value::<EmailListQuery>(json!({"folderId":f.target.folder_id}))
                .unwrap(),
        )
        .unwrap()
        .items
}

#[test]
fn primary_archive_role_changes_preserve_cached_mail() {
    let mut f = fixture_with_ews(Some("https://synthetic.invalid/EWS/Exchange.asmx"));
    let mut folder = EwsFolder {
        id: "remote-inbox".into(),
        parent_id: Some("root".into()),
        name: "存档".into(),
        role: None,
        total: 1,
        unread: 1,
    };
    let inbox = EwsFolder {
        id: "in".into(),
        role: Some(EwsFolderRole::Inbox),
        ..folder.clone()
    };
    let remote = item("cached", f.now);
    store(&mut f, &[remote], false);
    let cached = emails(&f).remove(0);
    for (name, role, expected) in [
        ("存档", None, FolderRole::Other),
        ("存档", Some(EwsFolderRole::Archive), FolderRole::Archive),
        ("Renamed", Some(EwsFolderRole::Archive), FolderRole::Archive),
        ("Renamed", None, FolderRole::Other),
    ] {
        folder.name = name.into();
        folder.role = role;
        let records = folder_records(&[inbox.clone(), folder.clone()]);
        assert!(
            f.service
                .store_folders(&f.target.account_id, &f.target.mailbox_source_id, &records)
                .unwrap()
        );
        let stored = f
            .service
            .mail_folders(&f.target.account_id)
            .unwrap()
            .into_iter()
            .find(|row| row.id == f.target.folder_id)
            .unwrap();
        assert_eq!(stored.name, name);
        assert_eq!(stored.role, expected);
        assert_eq!(emails(&f)[0].id, cached.id);
    }
}

#[test]
fn ews_polling_preserves_local_pending_flags_and_never_downloads_a_body() {
    let mut f = fixture();
    let remote = item("one", f.now);
    assert!(store(&mut f, std::slice::from_ref(&remote), false).changed);
    let first = emails(&f).remove(0);
    f.service
        .set_message_flag(&first.id, Flag::Seen, true)
        .unwrap();
    f.service
        .set_message_flag(&first.id, Flag::Flagged, true)
        .unwrap();
    store(&mut f, &[remote], false);
    let row = emails(&f).remove(0);
    assert!(row.is_read && row.is_starred && row.pending_changes);
    assert_eq!(
        f.service.get_email(&row.id).unwrap().summary.body_state,
        crate::mail::BodyState::Missing
    );
    // A reverse toggle still sees the true local state and replaces the wish.
    f.service
        .set_message_flag(&row.id, Flag::Seen, false)
        .unwrap();
    let change = f
        .service
        .pending_flag_changes(&f.target.account_id, 10)
        .unwrap()
        .into_iter()
        .find(|change| change.flag == Flag::Seen)
        .unwrap();
    assert!(!change.wanted);
    use super::super::writeback::Queue;
    let service = std::sync::Mutex::new(f.service);
    assert_eq!(service.finish_many(&[change]).unwrap(), 1);
    assert!(
        service
            .lock()
            .unwrap()
            .pending_flag_changes(&f.target.account_id, 10)
            .unwrap()
            .iter()
            .all(|change| change.flag != Flag::Seen)
    );
}

#[test]
fn cached_ews_items_skip_recipients_but_still_take_server_state_changes() {
    let mut f = fixture();
    let mut first = item("one", f.now);
    first.to = vec![MailAddress {
        name: None,
        address: "visible@example.invalid".into(),
    }];
    store(&mut f, std::slice::from_ref(&first), false);
    let cached = f
        .service
        .ews_cached_items(&f.target, &["one", "unknown"])
        .unwrap();
    assert_eq!(cached, HashSet::from(["one".to_owned()]));
    // Another client marks it read and flagged: a new change key, and the
    // summary listing carries the new state without recipients.
    let mut changed = item("one", f.now);
    changed.change_key = Some("key2".into());
    changed.is_read = true;
    changed.is_flagged = true;
    assert!(store_with(&mut f, &[changed], false, cached).changed);
    let row = emails(&f).remove(0);
    assert!(row.is_read && row.is_starred && !row.pending_changes);
    assert_eq!(
        f.service.get_email(&row.id).unwrap().to[0].address,
        "visible@example.invalid",
        "the cached header is kept, not blanked by the skipped fetch"
    );
    assert_eq!(
        f.service
            .ews_item(&f.target, 1)
            .unwrap()
            .unwrap()
            .change_key
            .as_deref(),
        Some("key2")
    );
}

#[test]
fn an_ews_item_without_loaded_recipients_is_never_inserted_with_blank_headers() {
    let mut f = fixture();
    let new = item("one", f.now);
    store_with(
        &mut f,
        std::slice::from_ref(&new),
        false,
        HashSet::from(["one".to_owned()]),
    );
    assert!(emails(&f).is_empty());
    store(&mut f, &[new], false);
    assert_eq!(emails(&f).len(), 1);
}

#[test]
fn only_complete_ews_enumerations_reconcile_external_deletions() {
    let mut f = fixture();
    let first = item("one", f.now);
    let second = item("two", f.now);
    store(&mut f, &[first.clone(), second.clone()], false);
    store(&mut f, std::slice::from_ref(&second), true);
    assert_eq!(
        emails(&f).len(),
        2,
        "a capped page cannot prove one disappeared"
    );
    store(&mut f, &[second], false);
    assert_eq!(emails(&f).len(), 1);
    assert_eq!(emails(&f)[0].subject, "Synthetic two");
}

#[test]
fn ews_arrivals_skip_initial_history_and_quiet_rounds_but_include_new_mail() {
    let mut f = fixture();
    let first = item("one", f.now);
    assert!(
        store(&mut f, std::slice::from_ref(&first), false)
            .arrivals
            .is_empty()
    );
    let quiet = store(&mut f, std::slice::from_ref(&first), false);
    assert!(!quiet.changed && quiet.arrivals.is_empty());
    let second = item("two", f.now);
    let next = store(&mut f, &[second, first], false);
    assert!(next.changed);
    assert_eq!(next.arrivals.len(), 1);
    assert_eq!(next.arrivals[0].subject, "Synthetic two");
}

#[test]
fn ews_folder_roles_and_parents_use_remote_identity_and_drop_unknown_parent() {
    let folders = [
        EwsFolder {
            id: "parent".into(),
            parent_id: Some("root-outside-list".into()),
            name: "Localized inbox".into(),
            role: Some(EwsFolderRole::Inbox),
            total: 0,
            unread: 0,
        },
        EwsFolder {
            id: "child".into(),
            parent_id: Some("parent".into()),
            name: "Trash".into(),
            role: None,
            total: 0,
            unread: 0,
        },
    ];
    let records = folder_records(&folders);
    assert_eq!(records[0].role, FolderRole::Inbox);
    assert!(records[0].parent_remote_name.is_none());
    assert_eq!(records[1].parent_remote_name.as_deref(), Some("parent"));
    assert_eq!(records[1].role, FolderRole::Other);
}

#[tokio::test]
async fn an_ews_body_uses_its_https_endpoint_and_never_the_imap_connector() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!(
        "https://127.0.0.1:{}/EWS/Exchange.asmx",
        listener.local_addr().unwrap().port()
    );
    let mut f = fixture_with_ews(Some(&endpoint));
    let remote = item("one", f.now);
    store(&mut f, &[remote], false);
    let id = emails(&f).remove(0).id;
    let service = Arc::new(std::sync::Mutex::new(f.service));
    let manager =
        crate::sync::bodies::BodyManager::new(&service, tokio::runtime::Handle::current(), None);
    let (connector, mut imap) = tokio::sync::mpsc::unbounded_channel();
    manager.set_test_connector(connector);
    let (stop_peer, mut stop) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let mut accepted = 0;
        loop {
            tokio::select! {
                _ = &mut stop => break,
                connection = listener.accept() => {
                    let (stream, _) = connection.unwrap();
                    // Fail TLS with a controlled EOF on each retry.
                    drop(stream);
                    accepted += 1;
                }
            }
        }
        accepted
    });
    let detail = tokio::time::timeout(std::time::Duration::from_secs(3), manager.fetch(id))
        .await
        .unwrap()
        .unwrap();
    stop_peer.send(()).unwrap();
    let accepted = tokio::time::timeout(std::time::Duration::from_secs(1), peer)
        .await
        .unwrap()
        .unwrap();
    assert!(accepted >= 1);
    assert_eq!(detail.summary.body_state, crate::mail::BodyState::Failed);
    assert!(
        imap.try_recv().is_err(),
        "EWS must never open the IMAP fallback"
    );
}

#[test]
fn invalid_archive_parents_cannot_survive_folder_conversion() {
    let inbox = EwsFolder {
        id: "in".into(),
        parent_id: Some("Root".into()),
        name: "Inbox".into(),
        role: Some(EwsFolderRole::Inbox),
        total: 0,
        unread: 0,
    };
    let archive = EwsFolder {
        id: "a".into(),
        role: Some(EwsFolderRole::Archive),
        ..inbox.clone()
    };
    for parent in ["Root", "a"] {
        let root = EwsFolder {
            id: "Root".into(),
            parent_id: Some(parent.into()),
            role: None,
            ..inbox.clone()
        };
        assert_eq!(
            folder_records(&[inbox.clone(), archive.clone(), root])[1].role,
            FolderRole::Other
        );
    }
    for parent_id in [None, Some("unknown".into()), Some("in".into())] {
        let candidate = EwsFolder {
            parent_id,
            ..archive.clone()
        };
        assert_eq!(
            folder_records(&[inbox.clone(), candidate])[1].role,
            FolderRole::Other
        );
    }
}

#[test]
fn ews_folder_parent_cycles_cannot_reach_the_sidebar() {
    let folder = |id: &str, parent: &str| EwsFolder {
        id: id.into(),
        parent_id: Some(parent.into()),
        name: id.into(),
        role: None,
        total: 0,
        unread: 0,
    };
    let records = folder_records(&[
        folder("self", "self"),
        folder("a", "b"),
        folder("b", "a"),
        folder("leaf", "a"),
    ]);
    assert!(
        records
            .iter()
            .all(|folder| folder.parent_remote_name.is_none())
    );
}

async fn soap_request(peer: &mut tokio::io::BufReader<tokio::io::DuplexStream>) -> String {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut length = None;
    loop {
        let mut line = String::new();
        assert!(peer.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.unwrap()];
    peer.read_exact(&mut body).await.unwrap();
    String::from_utf8(body).unwrap()
}

async fn soap_reply(
    peer: &mut tokio::io::BufReader<tokio::io::DuplexStream>,
    operation: &str,
    payload: &str,
) {
    use tokio::io::AsyncWriteExt;
    let body = format!(
        "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><s:Body><m:{operation}Response><m:ResponseMessages><m:{operation}ResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode>{payload}</m:{operation}ResponseMessage></m:ResponseMessages></m:{operation}Response></s:Body></s:Envelope>"
    );
    peer.get_mut()
        .write_all(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn an_empty_nonterminal_ews_page_fails_instead_of_looping() {
    let (stream, peer) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut peer = tokio::io::BufReader::new(peer);
        assert!(soap_request(&mut peer).await.contains("FindItem"));
        soap_reply(&mut peer,"FindItem","<m:RootFolder IncludesLastItemInRange=\"false\" IndexedPagingOffset=\"1\"><t:Items/></m:RootFolder>").await;
    });
    let mut client = EwsClient::test_stream(Box::new(stream)).await;
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        enumerate(&mut client, "inbox", Utc::now()),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    server.await.unwrap();
}

#[tokio::test]
async fn a_page_of_only_non_mail_ews_items_advances_instead_of_failing() {
    let (stream, peer) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut peer = tokio::io::BufReader::new(peer);
        let request = soap_request(&mut peer).await;
        assert!(request.contains("FindItem") && request.contains("Offset=\"0\""));
        soap_reply(&mut peer,"FindItem","<m:RootFolder IncludesLastItemInRange=\"false\" IndexedPagingOffset=\"2\"><t:Items><t:PostItem><t:ItemId Id=\"post\"/></t:PostItem><t:CalendarItem><t:ItemId Id=\"event\"/></t:CalendarItem></t:Items></m:RootFolder>").await;
        let request = soap_request(&mut peer).await;
        assert!(request.contains("FindItem") && request.contains("Offset=\"2\""));
        soap_reply(&mut peer,"FindItem","<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:Message><t:ItemId Id=\"mail\"/></t:Message></t:Items></m:RootFolder>").await;
    });
    let mut client = EwsClient::test_stream(Box::new(stream)).await;
    let (items, capped) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        enumerate(&mut client, "inbox", Utc::now()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["mail"]
    );
    assert!(!capped);
    server.await.unwrap();
}

#[tokio::test]
async fn repeated_ews_items_with_advancing_cursors_stop_at_the_page_budget() {
    let (stream, peer) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut peer = tokio::io::BufReader::new(peer);
        for next in 1..=MAX_PAGES {
            assert!(soap_request(&mut peer).await.contains("FindItem"));
            soap_reply(&mut peer,"FindItem",&format!("<m:RootFolder IncludesLastItemInRange=\"false\" IndexedPagingOffset=\"{next}\"><t:Items><t:Message><t:ItemId Id=\"duplicate\"/></t:Message></t:Items></m:RootFolder>")).await;
        }
    });
    let mut client = EwsClient::test_stream(Box::new(stream)).await;
    let (items, capped) = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        enumerate(&mut client, "inbox", Utc::now()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(items.len(), 1);
    assert!(
        capped,
        "exhausting the request budget cannot claim complete coverage"
    );
    server.await.unwrap();
}

#[tokio::test]
async fn enumerate_filtered_skips_non_mail_items_and_degrades_on_server_rejection() {
    let (stream, peer) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut peer = tokio::io::BufReader::new(peer);
        let req = soap_request(&mut peer).await;
        assert!(req.contains("message:IsRead") && req.contains("Value=\"false\""));
        soap_reply(
            &mut peer,
            "FindItem",
            "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:PostItem><t:ItemId Id=\"p1\"/></t:PostItem><t:CalendarItem><t:ItemId Id=\"c1\"/></t:CalendarItem></t:Items></m:RootFolder>",
        )
        .await;

        let req = soap_request(&mut peer).await;
        assert!(
            req.contains("PropertyTag=\"0x1090\"")
                && req.contains("Value=\"2\"")
                && req.contains("Value=\"1\"")
        );
        use tokio::io::AsyncWriteExt;
        let err_body = "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><s:Body><m:FindItemResponse><m:ResponseMessages><m:FindItemResponseMessage ResponseClass=\"Error\"><m:ResponseCode>ErrorUnsupportedPathForQuery</m:ResponseCode></m:FindItemResponseMessage></m:ResponseMessages></m:FindItemResponse></s:Body></s:Envelope>";
        peer.get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{err_body}",
                    err_body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();

        let req = soap_request(&mut peer).await;
        assert!(req.contains("message:IsRead"));
        let busy_body = "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><s:Body><m:FindItemResponse><m:ResponseMessages><m:FindItemResponseMessage ResponseClass=\"Error\"><m:ResponseCode>ErrorServerBusy</m:ResponseCode></m:FindItemResponseMessage></m:ResponseMessages></m:FindItemResponse></s:Body></s:Envelope>";
        peer.get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{busy_body}",
                    busy_body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });
    let mut client = EwsClient::test_stream(Box::new(stream)).await;
    let (unread, capped) = enumerate_filtered(&mut client, "inbox", EwsItemFilter::Unread, 50)
        .await
        .unwrap()
        .unwrap();
    assert!(unread.is_empty());
    assert!(!capped);

    let flagged = enumerate_filtered(&mut client, "inbox", EwsItemFilter::Flagged, 50)
        .await
        .unwrap();
    assert!(flagged.is_none());

    // Transient server-busy errors must propagate rather than degrading to `Ok(None)`.
    assert!(
        enumerate_filtered(&mut client, "inbox", EwsItemFilter::Unread, 50)
            .await
            .is_err()
    );
    server.await.unwrap();
}

#[tokio::test]
async fn ews_announces_only_the_verified_incremental_message() {
    let f = fixture_with_ews(Some("https://synthetic.invalid/EWS/Exchange.asmx"));
    let account = f.service.get(&f.target.account_id).unwrap();
    let service = Arc::new(std::sync::Mutex::new(f.service));
    let arrivals = Arc::new(manager::ArrivalCapture::default());
    let shared = Shared::test_shared(&service, arrivals.clone());
    shared.test_init_account(&account.id, &account.mailbox_source_id);
    let token = WorkerToken::test_token(
        account.id,
        account.mailbox_source_id,
        crate::accounts::backend::MailBackend::Ews,
        account.revision,
    );
    let (stream, peer) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut peer = tokio::io::BufReader::new(peer);
        let now = Utc::now().to_rfc3339();
        let mut window = String::new();
        for id in [Some("history"), Some("increment"), None] {
            assert!(soap_request(&mut peer).await.contains("FindItem"));
            if let Some(id) = id {
                window.push_str(&format!(
                    r#"<t:Message><t:ItemId Id="{id}" ChangeKey="k1"/><t:Subject>{id}</t:Subject><t:DateTimeReceived>{now}</t:DateTimeReceived><t:IsRead>false</t:IsRead></t:Message>"#
                ));
            }
            soap_reply(
                &mut peer,
                "FindItem",
                &format!(r#"<m:RootFolder IncludesLastItemInRange="true"><t:Items>{window}</t:Items></m:RootFolder>"#),
            ).await;
            if let Some(id) = id {
                assert!(soap_request(&mut peer).await.contains("GetItem"));
                soap_reply(
                    &mut peer,
                    "GetItem",
                    &format!(r#"<m:Items><t:Message><t:ItemId Id="{id}"/><t:ToRecipients><t:Mailbox><t:EmailAddress>owner@example.test</t:EmailAddress></t:Mailbox></t:ToRecipients></t:Message></m:Items>"#),
                ).await;
            }
        }
    });
    let mut client = EwsClient::test_stream(Box::new(stream)).await;
    let mut memory = FolderMemory::new();
    for expected in [0, 1, 1] {
        let mut round = FolderRound::default();
        sync_folder(
            &shared,
            &token,
            &mut client,
            &f.target.folder_id,
            "remote-inbox",
            None,
            &mut memory,
            Reconcile::default(),
            &mut round,
        )
        .await
        .unwrap();
        shared
            .announce(
                &token,
                &f.target.folder_id,
                round.stored,
                round.arrivals,
                round.rule_effects.notifications,
            )
            .await;
        assert_eq!(arrivals.batches.lock().unwrap().len(), expected);
    }
    server.await.unwrap();
    let batches = arrivals.batches.lock().unwrap();
    let (mail, source, verified) = &batches[0];
    assert_eq!(source, &token.source);
    assert!(*verified);
    assert_eq!(mail.count, 1);
    assert_eq!(mail.messages[0].subject, "increment");
}

#[tokio::test]
async fn ews_sync_folder_calibrates_ghost_unread_reuses_memory_and_converges_historical_flags() {
    use std::sync::Mutex;

    let f = fixture_with_ews(Some("https://synthetic.invalid/EWS/Exchange.asmx"));
    let account_id = f.target.account_id.clone();
    let source = f.target.mailbox_source_id.clone();
    let folder_id = f.target.folder_id.clone();
    let revision = f.service.get(&account_id).unwrap().revision;
    let service = Arc::new(Mutex::new(f.service));
    let shared = Shared::test_shared(&service, Arc::new(|_: &crate::events::CoreEvent| {}));
    shared.test_init_account(&account_id, &source);
    let token = WorkerToken::test_token(
        account_id.clone(),
        source,
        crate::accounts::backend::MailBackend::Ews,
        revision,
    );

    let recent = (Utc::now() - Duration::hours(1)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let old = (Utc::now() - Duration::days(90)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let (stream, peer) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(async move {
        let mut peer = tokio::io::BufReader::new(peer);
        // Round 1: hot window (1 read mail), unread filter (only PostItem -> 0 mail), flagged filter (1 old star), GetItem recipients.
        let r1_win = soap_request(&mut peer).await;
        assert!(r1_win.contains("DateTimeReceived"));
        soap_reply(
            &mut peer,
            "FindItem",
            &format!(
                "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:Message><t:ItemId Id=\"m-win\" ChangeKey=\"k1\"/><t:Subject>Recent</t:Subject><t:DateTimeReceived>{recent}</t:DateTimeReceived><t:IsRead>true</t:IsRead></t:Message></t:Items></m:RootFolder>"
            ),
        )
        .await;
        let r1_unread = soap_request(&mut peer).await;
        assert!(r1_unread.contains("message:IsRead"));
        soap_reply(
            &mut peer,
            "FindItem",
            "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:PostItem><t:ItemId Id=\"ghost-post\"/></t:PostItem></t:Items></m:RootFolder>",
        )
        .await;
        let r1_flag = soap_request(&mut peer).await;
        assert!(r1_flag.contains("PropertyTag=\"0x1090\""));
        soap_reply(
            &mut peer,
            "FindItem",
            &format!(
                "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:Message><t:ItemId Id=\"m-old-star\" ChangeKey=\"ks1\"/><t:Subject>Old Star</t:Subject><t:DateTimeReceived>{old}</t:DateTimeReceived><t:IsRead>true</t:IsRead><t:Flag><t:FlagStatus>Flagged</t:FlagStatus></t:Flag></t:Message></t:Items></m:RootFolder>"
            ),
        )
        .await;
        let r1_rec = soap_request(&mut peer).await;
        assert!(r1_rec.contains("GetItem"));
        use tokio::io::AsyncWriteExt;
        let rec_body = "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><s:Body><m:GetItemResponse><m:ResponseMessages><m:GetItemResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Message><t:ItemId Id=\"m-win\"/><t:ToRecipients><t:Mailbox><t:EmailAddress>to@example.invalid</t:EmailAddress></t:Mailbox></t:ToRecipients></t:Message></m:Items></m:GetItemResponseMessage><m:GetItemResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Items><t:Message><t:ItemId Id=\"m-old-star\"/><t:ToRecipients><t:Mailbox><t:EmailAddress>star-to@example.invalid</t:EmailAddress></t:Mailbox></t:ToRecipients></t:Message></m:Items></m:GetItemResponseMessage></m:ResponseMessages></m:GetItemResponse></s:Body></s:Envelope>";
        peer.get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\n\r\n{rec_body}",
                    rec_body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();

        // Round 2: quiet round with same (5, 2) counts -> ONLY hot window FindItem, NO filtered queries!
        let r2_win = soap_request(&mut peer).await;
        assert!(r2_win.contains("DateTimeReceived"));
        soap_reply(
            &mut peer,
            "FindItem",
            &format!(
                "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:Message><t:ItemId Id=\"m-win\" ChangeKey=\"k1\"/><t:Subject>Recent</t:Subject><t:DateTimeReceived>{recent}</t:DateTimeReceived><t:IsRead>true</t:IsRead></t:Message></t:Items></m:RootFolder>"
            ),
        )
        .await;

        // Round 3: reconcile.inbox = true with UNCHANGED (5, 2) counts -> proves
        // `reconcile.inbox` itself invalidates memory, re-runs unread + flagged queries,
        // keeps calibrated unread_count == 0, and unstars m-old-star.
        let r3_win = soap_request(&mut peer).await;
        assert!(r3_win.contains("DateTimeReceived"));
        soap_reply(
            &mut peer,
            "FindItem",
            &format!(
                "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items><t:Message><t:ItemId Id=\"m-win\" ChangeKey=\"k1\"/><t:Subject>Recent</t:Subject><t:DateTimeReceived>{recent}</t:DateTimeReceived><t:IsRead>true</t:IsRead></t:Message></t:Items></m:RootFolder>"
            ),
        )
        .await;
        let r3_unread = soap_request(&mut peer).await;
        assert!(r3_unread.contains("message:IsRead"));
        soap_reply(
            &mut peer,
            "FindItem",
            "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items/></m:RootFolder>",
        )
        .await;
        let r3_flag = soap_request(&mut peer).await;
        assert!(r3_flag.contains("PropertyTag=\"0x1090\""));
        soap_reply(
            &mut peer,
            "FindItem",
            "<m:RootFolder IncludesLastItemInRange=\"true\"><t:Items/></m:RootFolder>",
        )
        .await;
    });

    let mut client = EwsClient::test_stream(Box::new(stream)).await;
    let mut memory = FolderMemory::new();

    // Round 1
    let mut r1 = FolderRound::default();
    sync_folder(
        &shared,
        &token,
        &mut client,
        &folder_id,
        "remote-inbox",
        Some((5, 2)),
        &mut memory,
        Reconcile::default(),
        &mut r1,
    )
    .await
    .unwrap();
    assert_eq!(
        service.lock().unwrap().mail_folders(&account_id).unwrap()[0].unread_count,
        0
    );
    let listed = service
        .lock()
        .unwrap()
        .list_emails(
            &serde_json::from_value::<EmailListQuery>(json!({ "folderId": folder_id })).unwrap(),
        )
        .unwrap()
        .items;
    let star = listed.iter().find(|m| m.subject == "Old Star").unwrap();
    assert!(star.is_starred);
    assert_eq!(star.to.addresses.len(), 1);
    assert_eq!(star.to.addresses[0].address, "star-to@example.invalid");

    // Round 2: quiet reuse
    let mut r2 = FolderRound::default();
    sync_folder(
        &shared,
        &token,
        &mut client,
        &folder_id,
        "remote-inbox",
        Some((5, 2)),
        &mut memory,
        Reconcile::default(),
        &mut r2,
    )
    .await
    .unwrap();
    assert!(!r2.changed);
    assert_eq!(
        service.lock().unwrap().mail_folders(&account_id).unwrap()[0].unread_count,
        0
    );

    // Round 3: push-triggered reconcile.inbox invalidates memory even with unchanged (5, 2) counts
    let mut r3 = FolderRound::default();
    sync_folder(
        &shared,
        &token,
        &mut client,
        &folder_id,
        "remote-inbox",
        Some((5, 2)),
        &mut memory,
        Reconcile {
            all: false,
            inbox: true,
        },
        &mut r3,
    )
    .await
    .unwrap();
    let listed = service
        .lock()
        .unwrap()
        .list_emails(
            &serde_json::from_value::<EmailListQuery>(json!({ "folderId": folder_id })).unwrap(),
        )
        .unwrap()
        .items;
    assert!(
        !listed
            .iter()
            .find(|m| m.subject == "Old Star")
            .unwrap()
            .is_starred
    );
    server.await.unwrap();
}

#[test]
fn ews_historical_supplement_does_not_fire_incoming_rules_or_new_mail() {
    use crate::mail::{
        MailRuleActions, MailRuleCondition, MailRuleMatchMode, MailRuleTextOp,
        UpsertMailRuleRequest,
    };

    let mut f = fixture();
    let initial = item("recent", f.now);
    store(&mut f, &[initial], false);

    f.service
        .storage_mut()
        .upsert_mail_rule(&UpsertMailRuleRequest {
            id: None,
            name: "Auto read sender".into(),
            enabled: true,
            account_id: Some(f.target.account_id.clone()),
            match_mode: MailRuleMatchMode::All,
            conditions: vec![MailRuleCondition::From {
                op: MailRuleTextOp::Contains,
                values: vec!["sender@example.invalid".into()],
            }],
            actions: MailRuleActions {
                mark_read: true,
                ..Default::default()
            },
            stop_processing: true,
            keep_unresolved_folder: false,
        })
        .unwrap();

    let cursor = f
        .service
        .ensure_generation(&f.target, "2026-10-17")
        .unwrap()
        .unwrap();
    let old_unread = item("old-unread", f.now - Duration::days(60));
    let snapshot = Snapshot {
        items: vec![item("recent", f.now), old_unread],
        hot_ids: HashSet::from(["recent".to_owned()]),
        unseen_remote_ids: HashSet::from(["old-unread".to_owned()]),
        unseen_complete: true,
        flagged_remote_ids: HashSet::new(),
        flagged_complete: true,
        capped: false,
        without_recipients: HashSet::from(["recent".to_owned()]),
    };
    let (round, waiting) = store_snapshot(
        &mut f.service,
        &f.target,
        &cursor,
        &snapshot,
        Some((1, 2)),
        f.now,
    )
    .unwrap();
    assert!(!waiting);
    assert!(round.arrivals.is_empty());
    assert_eq!(round.rule_effects.affected.changed_count, 0);
    let stored = emails(&f)
        .into_iter()
        .find(|m| m.subject == "Synthetic old-unread")
        .unwrap();
    assert!(!stored.is_read);
}

#[test]
fn changed_metadata_without_a_change_key_retires_old_bytes() {
    let mut f = fixture_with_ews(Some("https://synthetic.invalid/EWS/Exchange.asmx"));
    let mut remote = item("same", f.now);
    remote.change_key = None;
    store(&mut f, std::slice::from_ref(&remote), false);
    let first = emails(&f).remove(0);
    let identity = f.service.body_identity(&first.id).unwrap();
    let raw = b"Subject: Old\r\n\r\nfixed bytes";
    let blob = f.service.body_blobs().put(raw).unwrap();
    let rendered = crate::mail::render::render_stored(raw, &first.id, false).unwrap();
    assert!(f.service.body_begin(&identity).unwrap());
    assert!(f.service.body_commit(&identity, &blob, &rendered).unwrap());
    assert!(f.service.offline_mark_pinned(&first.id).unwrap());
    remote.is_read = !remote.is_read;
    store(&mut f, std::slice::from_ref(&remote), false);
    assert!(f.service.body_current(&identity).unwrap());
    remote.size += 1048576;
    remote.has_attachments = Some(true);
    remote.subject = "Updated contract".into();
    let changed = store(&mut f, std::slice::from_ref(&remote), false).changed;
    let fresh = emails(&f).remove(0);
    let current = f.service.body_current(&identity).unwrap();
    let export = f.service.export_message_blob(&first.id).is_ok();
    let source = f
        .service
        .storage()
        .prepare_local_source(identity.clone())
        .is_ok();
    assert!(changed && !current && !export && !source);
    assert_eq!(fresh.subject, remote.subject);
    assert!(fresh.has_attachment);
    let updated = f.service.body_identity(&first.id).unwrap();
    store(&mut f, std::slice::from_ref(&remote), false);
    assert!(f.service.body_current(&updated).unwrap());
}

#[test]
fn omitted_attachment_evidence_does_not_revoke_a_verified_original() {
    let mut f = fixture_with_ews(Some("https://synthetic.invalid/EWS/Exchange.asmx"));
    let mut present = item("same", f.now);
    present.has_attachments = Some(true);
    let absent = EwsItem {
        has_attachments: None,
        ..present.clone()
    };
    let removed = EwsItem {
        has_attachments: Some(false),
        ..present.clone()
    };
    store(&mut f, std::slice::from_ref(&present), false);
    let first = emails(&f).remove(0);
    let identity = f.service.body_identity(&first.id).unwrap();
    let raw=b"Subject: Same\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=contract.pdf\r\n\nexample";
    let blob = f.service.body_blobs().put(raw).unwrap();
    let rendered = crate::mail::render::render_stored(raw, &first.id, false).unwrap();
    assert!(f.service.body_begin(&identity).unwrap());
    assert!(f.service.body_commit(&identity, &blob, &rendered).unwrap());
    assert!(f.service.offline_mark_pinned(&first.id).unwrap());
    let changed = store(&mut f, std::slice::from_ref(&absent), false).changed;
    let after_omission = f.service.body_current(&identity).unwrap();
    let can_export = f.service.export_message_blob(&first.id).is_ok();
    let fresh = emails(&f).remove(0);
    let after_removal = store(&mut f, std::slice::from_ref(&removed), false).changed;
    assert!(!changed && after_omission && can_export && fresh.has_attachment && after_removal);
}
