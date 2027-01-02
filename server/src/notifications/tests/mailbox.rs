use super::*;
use crate::secret_store::EncryptedVaultStore;
use rusqlite::{Connection, params};
use std::net::{Ipv4Addr, TcpListener};
use uuid::Uuid;

pub(super) struct Mailbox {
    pub core: MailxCore,
    pub source: Source,
    pub ids: Vec<String>,
    _endpoint: TcpListener,
    _dir: tempfile::TempDir,
}

impl Mailbox {
    pub fn new() -> Self {
        let dir = crate::test_support::instance_dir();
        let data = dir.path().join("mail");
        let vault = Arc::new(
            EncryptedVaultStore::open(dir.path(), Uuid::new_v4(), [1; 32].into(), true).unwrap(),
        );
        let core = MailxCore::open(
            &data,
            vault,
            tokio::runtime::Handle::current(),
            Arc::new(|event: &CoreEvent| assert!(!matches!(event, CoreEvent::NewMail(_)))),
        )
        .unwrap();
        // Keep both manual account endpoints on an isolated loopback socket.
        let endpoint = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = endpoint.local_addr().unwrap().port();
        let request = json!({"requestId":Uuid::new_v4(), "config": {
            "displayName":"Inbox", "emailAddress":"owner@example.test", "providerId":null, "syncInterval":"manual",
            "imap":{"host":Ipv4Addr::LOCALHOST,"port":port,"tls":"implicit","username":"owner"},
            "smtp":{"host":Ipv4Addr::LOCALHOST,"port":port,"tls":"implicit","username":"owner"},
            "authentication":{"kind":"password","mode":"shared","password":{"action":"replace","value":Uuid::new_v4()}},
            "route":{"kind":"direct"}
        }});
        let account = core
            .create_account(serde_json::from_value(request).unwrap())
            .unwrap();
        let source = Source {
            account_id: account.id,
            mailbox_source_id: account.mailbox_source_id,
        };
        let db = Connection::open(data.join("mailx.sqlite3")).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, name, role,
             selectable, attributes, unread_count, total_count, synced_at) VALUES
             ('inbox', ?1, ?2, 'INBOX', 'Inbox', 'inbox', 1, '[]', 2, 2, ?3),
             ('other', ?1, ?2, 'Other', 'Other', 'other', 1, '[]', 0, 0, ?3)",
            params![source.account_id, source.mailbox_source_id, now],
        )
        .unwrap();
        db.execute(
            "INSERT INTO folder_sync_cursors (folder_id, uid_validity, window_start, window_capped,
             backfill_done, highest_uid, updated_at) VALUES ('inbox', 17, ?1, 0, 1, 2, ?2)",
            params![&now[..10], now],
        )
        .unwrap();
        let ids = vec![Uuid::new_v4().to_string(), Uuid::new_v4().to_string()];
        for (index, id) in ids.iter().enumerate() {
            db.execute(
                "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity,
                 uid, subject, from_address, to_addresses, cc_addresses, reply_to_addresses,
                 received_at, size, is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
                 VALUES (?1, ?2, ?3, 'inbox', 17, ?4, 'Your verification code', ?6,
                 '[]', '[]', '[]', ?5, 100, 0, 0, '[]', 0, 'present', ?5)",
                params![id, source.account_id, source.mailbox_source_id, index as u32 + 1, now, format!("{index}@example.test")],
            ).unwrap();
        }
        assert!(source.current(&core));
        assert_eq!(core.unread_inbox_email_ids(&ids).unwrap().len(), 2);
        Self {
            core,
            source,
            ids,
            _endpoint: endpoint,
            _dir: dir,
        }
    }

    /// Supply complete synthetic MIME to core's normal, offline recognition path.
    pub fn set_mime(&self, index: usize, content: &str) {
        use sha2::{Digest, Sha256};
        let raw =
            format!("Subject: Your verification code\r\nContent-Type: text/plain\r\n\r\n{content}");
        let digest = format!("{:x}", Sha256::digest(raw.as_bytes()));
        let data = self._dir.path().join("mail");
        let shard = data.join("blobs").join(&digest[..2]);
        std::fs::create_dir_all(&shard).unwrap();
        std::fs::write(shard.join(&digest), &raw).unwrap();
        let db = Connection::open(data.join("mailx.sqlite3")).unwrap();
        let email = &self.ids[index];
        db.execute(
            "INSERT INTO message_bodies (message_id, raw_sha256, raw_size, plain_text, sanitized_html,
             sanitizer_version, links, remote_images_blocked, truncated, fetched_at)
             VALUES (?1,?2,?3,?4,'',1,'[]',0,0,?5)
             ON CONFLICT(message_id) DO UPDATE SET raw_sha256=excluded.raw_sha256,
               raw_size=excluded.raw_size, plain_text=excluded.plain_text",
            params![email, digest, raw.len() as i64, content, chrono::Utc::now().to_rfc3339()],
        ).unwrap();
        db.execute(
            "UPDATE messages SET body_state='ready', size=?1 WHERE id=?2",
            params![raw.len() as i64, email],
        )
        .unwrap();
    }

    pub fn arrival(&self) -> NewMail {
        let mut mail = super::browser::incoming("", self.ids.len(), 0);
        mail.account_id = self.source.account_id.clone();
        for (item, id) in mail.messages.iter_mut().zip(&self.ids) {
            item.email_id.clone_from(id);
        }
        mail
    }
}
