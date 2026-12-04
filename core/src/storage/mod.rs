use crate::{
    AppError, ErrorCode,
    accounts::{
        backend::{BackendCapabilities, MailBackend},
        model::*,
        types::*,
    },
};
use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::Duration,
};

pub(crate) mod action_items;
mod alias_smtp;
pub(crate) mod archives;
pub(crate) mod assistant_chats;
pub(crate) mod attachments;
pub(crate) mod bodies;
pub(crate) mod contacts;
pub(crate) mod conversations;
pub(crate) mod deletions;
pub(crate) mod drafts;
pub(crate) mod ews;
mod flag_changes;
mod folders;
pub(crate) mod identities;
mod identity_suggestions;
pub(crate) mod image_cache;
pub(crate) use flag_changes::{
    Flag, LocalChange, MAX_ATTEMPTS as MAX_FLAG_ATTEMPTS, PendingChange,
};
pub(crate) mod messages;
mod migrations;
pub(crate) mod moves;
pub(crate) mod outbox;
pub(crate) mod previews;
mod removal;
pub(crate) mod search_index;
pub(crate) mod signatures;
pub(crate) mod summaries;
pub(crate) mod templates;
pub(crate) mod translations;

#[cfg(test)]
mod phase1_tests;

pub(crate) struct Storage {
    pub db: Connection,
    pub(crate) blobs: bodies::BlobStore,
    /// Test-only overrides for accounts whose real column cannot express the
    /// backend yet (Phase 1 has no `accounts.protocol_kind`). Never populated
    /// outside `cfg(test)`.
    #[cfg(test)]
    pub(crate) test_backends: std::collections::HashMap<String, AccountBackend>,
    _lock: File,
}

/// The effective backend and capability profile of one account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AccountBackend {
    pub backend: MailBackend,
    pub capabilities: BackendCapabilities,
}

pub(crate) fn encode<T: serde::Serialize>(value: &T) -> Result<String, AppError> {
    serde_json::to_string(value).map_err(|_| AppError::new(ErrorCode::Internal))
}
fn decode<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, AppError> {
    serde_json::from_str(value).map_err(|_| AppError::new(ErrorCode::StorageIncompatible))
}

impl Storage {
    /// After a panic mid-operation: a transaction that was still open rolls back.
    pub(crate) fn end_interrupted_transaction(&self) {
        if !self.db.is_autocommit() {
            let _ = self.db.execute_batch("ROLLBACK");
        }
    }

    pub fn open(directory: &Path) -> Result<Self, AppError> {
        std::fs::create_dir_all(directory)
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("mailx.lock"))
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        FileExt::try_lock_exclusive(&lock).map_err(|error| {
            // Contention is EWOULDBLOCK on Unix but ERROR_LOCK_VIOLATION on
            // Windows, which has no matching ErrorKind; compare the OS code.
            let contended = error.raw_os_error().is_some()
                && error.raw_os_error() == fs2::lock_contended_error().raw_os_error();
            AppError::new(if contended {
                ErrorCode::AlreadyOpen
            } else {
                ErrorCode::StorageUnavailable
            })
        })?;
        let mut db = Connection::open(directory.join("mailx.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "foreign_keys", true)?;
        migrations::apply(&mut db, migrations::MIGRATIONS)?;
        let blobs = bodies::BlobStore::open(directory)?;
        let mut storage = Self {
            db,
            blobs,
            #[cfg(test)]
            test_backends: std::collections::HashMap::new(),
            _lock: lock,
        };
        storage.migrate_outbox_snapshots()?;
        storage.backfill_outbox_list_fields()?;
        storage.recover_bodies()?;
        storage.ensure_search_index_version()?;
        storage.reconcile_cached_sent_copies()?;
        Ok(storage)
    }

    pub fn account_ids(&self) -> Result<Vec<String>, AppError> {
        let mut statement = self
            .db
            .prepare("SELECT id FROM accounts ORDER BY created_at, id")?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// The single point that resolves an account's effective backend.
    ///
    /// Phase 1 has no `accounts.protocol_kind` column; Phase 2 changes this
    /// query to `COALESCE(protocol_kind, mail_backend)` without touching any
    /// caller. Tests may override the result to exercise backends that the
    /// legacy column cannot store yet.
    pub(crate) fn account_backend(&self, account_id: &str) -> Result<AccountBackend, AppError> {
        #[cfg(test)]
        if let Some(backend) = self.test_backends.get(account_id) {
            return Ok(*backend);
        }
        let legacy: String = self
            .db
            .query_row(
                "SELECT mail_backend FROM accounts WHERE id = ?1",
                [account_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let backend = MailBackend::resolve_db(None, &legacy)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        Ok(AccountBackend {
            backend,
            capabilities: backend.capabilities(),
        })
    }

    pub(crate) fn account_capabilities(
        &self,
        account_id: &str,
    ) -> Result<BackendCapabilities, AppError> {
        Ok(self.account_backend(account_id)?.capabilities)
    }

    /// Every account's effective profile, for multi-account reads that need
    /// to decide completeness per account inside one snapshot.
    pub(crate) fn account_backend_map(
        &self,
    ) -> Result<std::collections::HashMap<String, AccountBackend>, AppError> {
        let mut map = std::collections::HashMap::new();
        for id in self.account_ids()? {
            let profile = self.account_backend(&id)?;
            map.insert(id, profile);
        }
        Ok(map)
    }

    /// Tests use this to model a `Local` or custom-capability account before
    /// Phase 2 can persist `protocol_kind`.
    #[cfg(test)]
    pub(crate) fn set_test_backend(&mut self, account_id: &str, backend: MailBackend) {
        self.test_backends.insert(
            account_id.to_owned(),
            AccountBackend {
                backend,
                capabilities: backend.capabilities(),
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn set_test_capabilities(
        &mut self,
        account_id: &str,
        capabilities: BackendCapabilities,
    ) {
        let backend = self
            .test_backends
            .get(account_id)
            .map(|profile| profile.backend)
            .unwrap_or(MailBackend::ImapSmtp);
        self.test_backends.insert(
            account_id.to_owned(),
            AccountBackend {
                backend,
                capabilities,
            },
        );
    }

    pub(crate) fn account_identities(&self) -> Result<Vec<AccountIdentity>, AppError> {
        let mut statement = self.db.prepare(
            "SELECT id, display_name, email_address FROM accounts ORDER BY created_at, id",
        )?;
        Ok(statement
            .query_map([], |row| {
                Ok(AccountIdentity {
                    id: row.get(0)?,
                    display_name: row.get(1)?,
                    email_address: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn account_revision(&self, id: &str) -> Result<u32, AppError> {
        self.db
            .query_row("SELECT revision FROM accounts WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub fn load(&self, id: &str) -> Result<Snapshot, AppError> {
        let basic = self.db.query_row("SELECT revision,display_name,email_address,provider_id,mailbox_source_id,created_at,updated_at,color,sender_name,use_provider_icon,mail_backend,sync_window FROM accounts WHERE id=?1", [id], |r| {
            Ok((r.get::<_, u32>(0)?,r.get::<_, String>(1)?,r.get::<_, String>(2)?,r.get::<_, Option<String>>(3)?,r.get::<_, String>(4)?,r.get::<_, String>(5)?,r.get::<_, String>(6)?,r.get::<_, Option<String>>(7)?,r.get::<_, Option<String>>(8)?,r.get::<_, bool>(9)?,r.get::<_, String>(10)?,r.get::<_, Option<String>>(11)?))
        }).optional()?.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        let sync_window = basic
            .11
            .as_deref()
            .map(|value| {
                crate::settings::SyncWindow::from_db_str(value)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))
            })
            .transpose()?;
        let mut profile_statement = self.db.prepare("SELECT id,generation,secret_ref,trusted_endpoints_json,oauth_binding_json FROM auth_profiles WHERE account_id=?1 AND id NOT IN (SELECT auth_profile_id FROM identity_smtp WHERE account_id=?1)")?;
        let records = profile_statement
            .query_map([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let profiles: Vec<AuthRecord> = records
            .into_iter()
            .map(|(id, generation, secret_ref, trust, oauth)| {
                Ok(AuthRecord {
                    id,
                    generation,
                    secret_ref,
                    trusted_endpoints: decode(&trust)?,
                    oauth: oauth.map(|value| decode(&value)).transpose()?,
                })
            })
            .collect::<Result<_, AppError>>()?;
        let connection = |protocol: &str| -> Result<(ConnectionConfig, String), AppError> {
            let (host,port,tls,username,auth,trusted_certificate) = self.db.query_row("SELECT host,port,tls,username,auth_profile_id,trusted_certificate FROM mail_connections WHERE account_id=?1 AND protocol=?2", params![id,protocol], |r| Ok((r.get(0)?,r.get(1)?,r.get::<_, String>(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
            Ok((
                ConnectionConfig {
                    host,
                    port,
                    tls: decode(&format!("\"{tls}\""))?,
                    username,
                    trusted_certificate,
                },
                auth,
            ))
        };
        let (mail_connection, authentication, imap_id, smtp_id) = if basic.10 == "ews" {
            let (url, username, auth_id, trusted_certificate): (String, String, String, Option<String>) = self.db.query_row(
                "SELECT url,username,auth_profile_id,trusted_certificate FROM ews_connections WHERE account_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            let config = EwsConnectionConfig {
                url,
                username,
                trusted_certificate,
            };
            let profile = profiles
                .iter()
                .find(|p| p.id == auth_id && p.oauth.is_none())
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let authentication = AccountAuthenticationSummary::EwsNtlm(EwsAuthenticationSummary {
                credential: profile.summary(&TrustEndpoint::ews(&config)?),
            });
            (
                MailConnection::Ews {
                    backend: EwsBackend::Ews,
                    ews: config,
                },
                authentication,
                auth_id.clone(),
                auth_id,
            )
        } else if basic.10 == "imapSmtp" {
            let (imap, imap_id) = connection("imap")?;
            let (smtp, smtp_id) = connection("smtp")?;
            let find = |profile_id: &str,
                        protocol: &str,
                        connection: &ConnectionConfig|
             -> Result<AuthenticationSummary, AppError> {
                Ok(profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?
                    .summary(&TrustEndpoint::mail(protocol, connection)))
            };
            let authentication =
                AccountAuthenticationSummary::Password(PasswordAuthenticationSummary {
                    mode: if imap_id == smtp_id {
                        AuthenticationMode::Shared
                    } else {
                        AuthenticationMode::Separate
                    },
                    imap: find(&imap_id, "imap", &imap)?,
                    smtp: find(&smtp_id, "smtp", &smtp)?,
                });
            (
                MailConnection::ImapSmtp { imap, smtp },
                authentication,
                imap_id,
                smtp_id,
            )
        } else {
            return Err(AppError::new(ErrorCode::StorageIncompatible));
        };
        let (route_revision, route, proxy_secret) = self.load_route(id)?;
        let mut snapshot = Snapshot {
            account: Account {
                id: id.into(),
                revision: basic.0,
                display_name: basic.1,
                color: basic.7,
                sender_name: basic.8,
                use_provider_icon: basic.9,
                sync_window,
                email_address: basic.2,
                provider_id: basic.3,
                mailbox_source_id: basic.4,
                created_at: basic.5,
                updated_at: basic.6,
                connection: mail_connection,
                authentication,
                default_route_revision: if matches!(route, RouteConfig::Inherit) {
                    Some(1)
                } else {
                    None
                },
                route,
                route_revision,
                connection_status: ConnectionStatus::Unverified,
            },
            profiles,
            proxy_secret,
        };
        if let Some(binding) = snapshot.profiles.iter().find_map(|p| p.oauth.as_ref()) {
            let imap = snapshot
                .profile(&imap_id)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            let smtp = snapshot
                .profile(&smtp_id)
                .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
            snapshot.account.authentication =
                crate::accounts::oauth::summary(binding, imap, smtp, &snapshot.account)?;
        }
        Ok(snapshot)
    }

    fn load_route(&self, id: &str) -> Result<(u32, RouteConfig, Option<ProxySecret>), AppError> {
        self.db.query_row("SELECT revision,kind,proxy_kind,host,port,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns FROM network_routes WHERE account_id=?1", [id], |r| {
            let revision = r.get(0)?;
            let kind: String = r.get(1)?;
            if kind == "direct" { return Ok(Ok((revision,RouteConfig::Direct,None))); }
            if kind == "inherit" { return Ok(Ok((revision,RouteConfig::Inherit,None))); }
            let parse = || -> Result<_, AppError> {
                let proxy_kind: ProxyKind = decode(&format!("\"{}\"",r.get::<_,String>(2)?))?;
                let host: String = r.get(3)?;
                let port = r.get(4)?;
                let username: Option<String> = r.get(5)?;
                let secret_ref: Option<String> = r.get(6)?;
                let secret = if let Some(secret_ref) = secret_ref { Some(ProxySecret {
                    secret_ref,generation:r.get(7)?,trusted_endpoint:decode(&r.get::<_,String>(8)?)?
                }) } else { None };
                let authentication = username.map(|username| {
                    let endpoint = proxy_endpoint(proxy_kind,&host,port,&username);
                    ProxyAuthenticationSummary { username,password_configured:secret.is_some(),trust: if secret.as_ref().is_some_and(|s|s.trusted_endpoint == endpoint) {CredentialTrust::Trusted} else {CredentialTrust::NeedsConfirmation} }
                });
                Ok((revision,RouteConfig::Custom {proxy_kind,host,port,dns:DnsPolicy::Proxy,image_proxy_dns:r.get(9)?,authentication},secret))
            };
            Ok(parse())
        })?
    }

    pub fn create_request(&self, request_id: &str) -> Result<Option<(String, String)>, AppError> {
        Ok(self
            .db
            .query_row(
                "SELECT account_id,canonical_config FROM create_requests WHERE request_id=?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn prepare(&self, journal: &Journal) -> Result<(), AppError> {
        self.db.execute("INSERT INTO credential_journal(id,account_id,expected_revision,snapshot_json,new_refs_json,retired_refs_json,create_request_json,applied) VALUES (?1,?2,?3,?4,?5,?6,?7,0)", params![journal.id,journal.snapshot.account_id(),journal.expected_revision,encode(&journal.snapshot)?,encode(&journal.new_refs)?,encode(&journal.retired_refs)?,journal.create_request.as_ref().map(encode).transpose()?])?;
        Ok(())
    }

    pub fn journals(&self) -> Result<Vec<Journal>, AppError> {
        let mut statement = self.db.prepare("SELECT id,expected_revision,snapshot_json,new_refs_json,retired_refs_json,create_request_json,applied FROM credential_journal ORDER BY rowid")?;
        let rows = statement
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<u32>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, bool>(6)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(id, expected_revision, snapshot, new_refs, retired_refs, request, applied)| {
                    Ok(Journal {
                        id,
                        expected_revision,
                        snapshot: decode(&snapshot)?,
                        new_refs: decode(&new_refs)?,
                        retired_refs: decode(&retired_refs)?,
                        create_request: request.map(|r| decode(&r)).transpose()?,
                        applied,
                    })
                },
            )
            .collect()
    }

    pub fn remove_journal(&self, id: &str) -> Result<(), AppError> {
        self.db
            .execute("DELETE FROM credential_journal WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn is_referenced(&self, key: &str) -> Result<bool, AppError> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM auth_profiles WHERE secret_ref=?1 UNION ALL SELECT 1 FROM network_routes WHERE secret_ref=?1)",[key],|r| r.get(0))?)
    }

    /// Writes only profile columns; `revision` and connection rows are untouched.
    pub fn update_profile(
        &self,
        id: &str,
        profile: &AccountProfileInput,
        updated_at: &str,
    ) -> Result<(), AppError> {
        let sync_window = profile
            .sync_window
            .map(crate::settings::SyncWindow::as_db_str);
        let changed = self.db.execute(
            "UPDATE accounts SET display_name=?2,color=?3,sender_name=?5,use_provider_icon=?6,sync_window=?7,updated_at=?4 WHERE id=?1",
            params![
                id,
                profile.display_name,
                profile.color,
                updated_at,
                profile.sender_name,
                profile.use_provider_icon,
                sync_window
            ],
        )?;
        if changed == 0 {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        Ok(())
    }

    pub fn apply(&mut self, journal: &Journal) -> Result<(), AppError> {
        let snapshot = match &journal.snapshot {
            CredentialSnapshot::Alias(alias) => return self.apply_alias_smtp(journal, alias),
            CredentialSnapshot::Account(account) => account,
        };
        let account = &snapshot.account;
        let tx = self.db.transaction()?;
        let current: Option<u32> = tx
            .query_row(
                "SELECT revision FROM accounts WHERE id=?1",
                [&account.id],
                |r| r.get(0),
            )
            .optional()?;
        if current != journal.expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if current.is_none() {
            let sync_window = account
                .sync_window
                .map(crate::settings::SyncWindow::as_db_str);
            tx.execute("INSERT INTO accounts(id,revision,display_name,color,sender_name,use_provider_icon,sync_window,email_address,provider_id,mailbox_source_id,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",params![account.id,account.revision,account.display_name,account.color,account.sender_name,account.use_provider_icon,sync_window,account.email_address,account.provider_id,account.mailbox_source_id,account.created_at,account.updated_at])?;
        } else {
            // A connection commit never writes the profile; those fields
            // have their own update and must not be reverted by a replayed journal.
            tx.execute("UPDATE accounts SET revision=?2,email_address=?3,provider_id=?4,mailbox_source_id=?5,updated_at=?6 WHERE id=?1",params![account.id,account.revision,account.email_address,account.provider_id,account.mailbox_source_id,account.updated_at])?;
        }
        tx.execute(
            "DELETE FROM mail_connections WHERE account_id=?1",
            [&account.id],
        )?;
        tx.execute(
            "DELETE FROM ews_connections WHERE account_id=?1",
            [&account.id],
        )?;
        tx.execute(
            "UPDATE accounts SET mail_backend=?2 WHERE id=?1",
            params![
                account.id,
                if account.connection.is_ews() {
                    "ews"
                } else {
                    "imapSmtp"
                }
            ],
        )?;
        tx.execute(
            "DELETE FROM auth_profiles WHERE account_id=?1 AND id NOT IN (SELECT auth_profile_id FROM identity_smtp WHERE account_id=?1)",
            [&account.id],
        )?;
        for profile in &snapshot.profiles {
            tx.execute("INSERT INTO auth_profiles(id,account_id,kind,config_version,generation,secret_ref,trusted_endpoints_json,oauth_binding_json) VALUES (?1,?2,?6,1,?3,?4,?5,?7)",params![profile.id,account.id,profile.generation,profile.secret_ref,encode(&profile.trusted_endpoints)?,if profile.oauth.is_some() { "oauth2" } else { "password" },profile.oauth.as_ref().map(encode).transpose()?])?;
        }
        match &account.connection {
            MailConnection::ImapSmtp { imap, smtp } => {
                for (protocol, config, auth_id) in [
                    ("imap", imap, account.authentication.receive().id),
                    ("smtp", smtp, account.authentication.submit().id),
                ] {
                    tx.execute("INSERT INTO mail_connections(account_id,protocol,host,port,tls,username,auth_profile_id,trusted_certificate) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",params![account.id,protocol,config.host,config.port,enum_name(&config.tls)?,config.username,auth_id,config.trusted_certificate])?;
                }
            }
            MailConnection::Ews { ews, .. } => {
                tx.execute("INSERT INTO ews_connections(account_id,url,username,auth_profile_id,trusted_certificate) VALUES (?1,?2,?3,?4,?5)",params![account.id,ews.url,ews.username,account.authentication.receive().id,ews.trusted_certificate])?;
            }
        }
        tx.execute(
            "DELETE FROM network_routes WHERE account_id=?1",
            [&account.id],
        )?;
        match &account.route {
            RouteConfig::Direct | RouteConfig::Inherit => {
                tx.execute(
                    "INSERT INTO network_routes(account_id,revision,kind) VALUES (?1,?2,?3)",
                    params![
                        account.id,
                        account.route_revision,
                        if matches!(account.route, RouteConfig::Direct) {
                            "direct"
                        } else {
                            "inherit"
                        }
                    ],
                )?;
            }
            RouteConfig::Custom {
                proxy_kind,
                host,
                port,
                dns: _,
                image_proxy_dns,
                authentication,
            } => {
                tx.execute("INSERT INTO network_routes(account_id,revision,kind,proxy_kind,host,port,dns,username,secret_ref,generation,trusted_endpoint_json,image_proxy_dns) VALUES (?1,?2,'custom',?3,?4,?5,'proxy',?6,?7,?8,?9,?10)",params![account.id,account.route_revision,enum_name(proxy_kind)?,host,port,authentication.as_ref().map(|a|&a.username),snapshot.proxy_secret.as_ref().map(|s|&s.secret_ref),snapshot.proxy_secret.as_ref().map(|s|s.generation),snapshot.proxy_secret.as_ref().map(|s|encode(&s.trusted_endpoint)).transpose()?,image_proxy_dns])?;
            }
        }
        if let Some((request_id, canonical)) = &journal.create_request {
            tx.execute("INSERT INTO create_requests(request_id,account_id,canonical_config) VALUES (?1,?2,?3)",params![request_id,account.id,canonical])?;
        }
        tx.execute(
            "UPDATE credential_journal SET applied=1 WHERE id=?1",
            [&journal.id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn proxy_endpoint(
    kind: ProxyKind,
    host: &str,
    port: u16,
    username: &str,
) -> TrustEndpoint {
    TrustEndpoint {
        protocol: match kind {
            ProxyKind::Socks5 => "socks5",
            ProxyKind::HttpConnect => "httpConnect",
        }
        .into(),
        host: host.into(),
        port,
        tls: None,
        username: username.into(),
        path: None,
    }
}
fn enum_name(value: &impl serde::Serialize) -> Result<String, AppError> {
    let encoded = serde_json::to_value(value).map_err(|_| AppError::new(ErrorCode::Internal))?;
    encoded
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| AppError::new(ErrorCode::Internal))
}
