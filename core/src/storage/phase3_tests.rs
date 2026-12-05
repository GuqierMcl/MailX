//! Phase 3 acceptance coverage for the on-demand local container.

use tempfile::TempDir;

use super::Storage;
use crate::accounts::types::{AccountAuthenticationSummary, MailConnection};

#[test]
fn local_container_is_created_on_demand_without_credentials_or_server_rows() {
    let directory = TempDir::new().unwrap();
    let mut storage = Storage::open(directory.path()).unwrap();

    let id = storage.ensure_local_account().unwrap();
    let again = storage.ensure_local_account().unwrap();
    assert_eq!(id, again);

    let (protocol_kind, legacy, source, email, display): (String, String, String, String, String) = storage
        .db
        .query_row(
            "SELECT COALESCE(protocol_kind, ''), mail_backend, mailbox_source_id, email_address, display_name
             FROM accounts WHERE id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(protocol_kind, "local");
    assert_eq!(legacy, "imapSmtp");
    assert_eq!(source, "local");
    assert_eq!(email, "");
    assert_eq!(display, "Local Folders");

    for table in [
        "auth_profiles",
        "mail_connections",
        "ews_connections",
        "network_routes",
    ] {
        let count: i64 = storage
            .db
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE account_id = ?1"),
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "{table} must stay empty for the local container");
    }

    let (origin, role, name, selectable, uid_validity): (String, String, String, bool, u32) = storage
        .db
        .query_row(
            "SELECT origin, role, name, selectable, uid_validity FROM folders WHERE account_id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        (
            origin.as_str(),
            role.as_str(),
            name.as_str(),
            selectable,
            uid_validity
        ),
        ("local", "trash", "Trash", true, 1)
    );

    let (generation, highest): (u32, u32) = storage
        .db
        .query_row(
            "SELECT generation, highest_uid FROM folder_seq
             WHERE folder_id IN (SELECT id FROM folders WHERE account_id = ?1)",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((generation, highest), (1, 0));

    let local_count: i64 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM accounts WHERE protocol_kind = 'local'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(local_count, 1);
    let trash_count: i64 = storage
        .db
        .query_row(
            "SELECT COUNT(*) FROM folders WHERE account_id = ?1 AND role = 'trash'",
            [&id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(trash_count, 1);

    let snapshot = storage.load(&id).unwrap();
    assert!(matches!(
        snapshot.account.connection,
        MailConnection::Local { .. }
    ));
    assert!(matches!(
        snapshot.account.authentication,
        AccountAuthenticationSummary::Local
    ));
    assert!(snapshot.profiles.is_empty());
    assert!(snapshot.proxy_secret.is_none());
}
