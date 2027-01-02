use super::*;
use crate::accounts::backend::MailBackend;

fn assign(f: &mut Fixture, backend: MailBackend, version: Option<&str>) {
    let items = (1..=7)
        .map(|i| (format!("item-{i}"), version.map(str::to_owned)))
        .collect::<Vec<_>>();
    match backend {
        MailBackend::Ews => {
            f.service.ews_assign(&f.target, &items).unwrap().unwrap();
        }
        MailBackend::Graph => {
            f.service.graph_assign(&f.target, &items).unwrap().unwrap();
        }
        _ => unreachable!(),
    }
}

#[test]
fn proxy_content_change_invalidates_download_and_preserves_original_until_recheck() {
    for backend in [MailBackend::Ews, MailBackend::Graph] {
        let mut f = setup();
        f.service
            .storage_mut()
            .set_test_backend(&f.account.id, backend);
        f.target.uid_validity = crate::mail::PROXY_GENERATION.get();
        f.service
            .ensure_generation(&f.target, "2026-09-18")
            .unwrap()
            .unwrap();
        assign(&mut f, backend, Some("v1"));
        let id = cache_body_for_query(&mut f);
        let before = f.service.storage().body_identity(&id).unwrap();
        assert!(f.service.storage().body_cache(&before).unwrap().is_some());
        f.service
            .apply_flags(&f.target, &[(7, vec!["\\Seen".into()])])
            .unwrap();
        assert!(f.service.storage().body_identity_current(&before).unwrap());
        assert!(f.service.storage().body_raw(&before).unwrap().is_some());
        assign(&mut f, backend, Some("v2"));
        assert!(f.service.storage().body_identity_current(&before).unwrap());
        assert!(f.service.storage().body_cache(&before).unwrap().is_some());
        f.db.execute(
            "UPDATE folders SET role='drafts' WHERE id=?1",
            [&f.target.folder_id],
        )
        .unwrap();
        assign(&mut f, backend, Some("v3"));
        let after = f.service.storage().body_identity(&id).unwrap();
        assert!(!after.same_message(&before), "{backend:?}");
        assert_eq!(after.position_version, before.position_version);
        assert!(f.service.storage().body_cache(&after).unwrap().is_none());
        assert!(
            f.service
                .storage()
                .body_attachment(&after, 1)
                .unwrap()
                .is_none()
        );
        assert_eq!(count(&f.db, "message_bodies"), 1);
        drop(f.service);
        f.service = AccountService::open(f.directory.path(), f.secrets.clone()).unwrap();
        assert!(f.service.storage().body_cache(&after).unwrap().is_none());
        assign(&mut f, backend, Some("v3"));
        assert_eq!(f.service.storage().body_identity(&id).unwrap(), after);
        assign(&mut f, backend, None);
        assert!(!f.service.storage().body_identity_current(&after).unwrap());
        let current = f.service.body_identity(&id).unwrap();
        let bytes = b"Subject: Changed\r\n\r\nReplacement content";
        let blob = f.service.body_blobs().put(bytes).unwrap();
        let rendered = crate::mail::render::render_stored(bytes, &id, false).unwrap();
        assert!(f.service.storage_mut().body_begin(&current).unwrap());
        assert!(
            !f.service
                .storage_mut()
                .body_commit(&before, &blob, &rendered)
                .unwrap()
        );
        assert!(
            !f.service
                .storage_mut()
                .body_commit_download(&current, &blob, &rendered, true, false)
                .unwrap()
        );
        assert!(
            f.service
                .storage_mut()
                .body_commit(&current, &blob, &rendered)
                .unwrap()
        );
        assert_eq!(f.service.storage().body_raw(&current).unwrap(), Some(blob));
        let table = if backend == MailBackend::Graph {
            "graph_items"
        } else {
            "ews_items"
        };
        f.db.execute(
            &format!("UPDATE {table} SET item_id='rebound' WHERE uid=7"),
            [],
        )
        .unwrap();
        let rebound = f.service.body_identity(&id).unwrap();
        assert!(rebound.position_version > current.position_version);
        assert!(!f.service.storage().body_identity_current(&current).unwrap());
    }
}

#[test]
fn mapped_and_owned_deliveries_do_not_expand_by_version_or_header() {
    use crate::storage::message_identity::{
        Evidence, Relation, positions, resolve_message_identity, resolve_message_targets,
    };
    for backend in [MailBackend::Graph, MailBackend::Ews, MailBackend::Pop3] {
        let mut f = setup();
        f.service
            .storage_mut()
            .set_test_backend(&f.account.id, backend);
        if backend != MailBackend::Pop3 {
            f.target.uid_validity = crate::mail::PROXY_GENERATION.get();
            f.service
                .ensure_generation(&f.target, "2026-09-18")
                .unwrap()
                .unwrap();
            assign(&mut f, backend, Some("same-key"));
        }
        let mut second = record(1);
        second.uid = 2;
        put(&mut f, &[record(1), second, record(9)]);
        let ids = f.service.list_emails(&inbox_query()).unwrap().items;
        let rows = positions(
            &f.db,
            &f.account.id,
            &f.account.mailbox_source_id,
            &ids.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            false,
        )
        .unwrap();
        assert_eq!(rows.len(), 3);
        let get = |uid| rows.values().find(|row| row.uid == uid).unwrap();
        assert_eq!(resolve_message_identity(get(1), get(2)), Relation::Unknown);
        assert_eq!(get(1).can_fetch, backend != MailBackend::Pop3);
        assert!(!get(9).can_fetch);
        assert_eq!(
            get(9).evidence == Evidence::Unmapped,
            backend != MailBackend::Pop3
        );
        let targets = resolve_message_targets(&f.db, get(1)).unwrap();
        assert_eq!(targets.local, [get(1).id.clone()]);
        assert_eq!(targets.remote.is_some(), backend != MailBackend::Pop3);
        assert!(targets.content.is_empty());
    }
}
