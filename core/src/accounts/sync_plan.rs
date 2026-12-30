//! What a background sync needs from an account: where to connect, along which
//! route, and with which credentials. Built inside core only; nothing here is
//! ever returned to a frontend.

use std::sync::Arc;

use super::model::{AuthRecord, TrustEndpoint};
use super::types::{Account, ConnectionConfig, CredentialTrust, RouteConfig};
use super::{AccountService, validate_uuid};
use crate::error::{AppError, ErrorCode};
use crate::imap::{ImapLogin, ProtocolCredential};
use crate::mail::render::Rendered;
use crate::mail::{
    AccountFolderRoles, BodyFailureCode, DeleteFolderStrategy, Folder, FolderDeletion,
    FolderEmptyOutcome, FolderRole, LocalFolderDeletion,
};
use crate::net::{NetRoute, ProxyRoute};
use crate::secrets::SecretStoreError;
use crate::smtp::{SmtpLogin, SmtpPlan};
use crate::storage::bodies::StoredBlob;
use crate::storage::folders::{
    FolderLocation, RemoteFolderCreatePlan, RemoteFolderDeletePlan, RemoteFolderEmptyPlan,
    RemoteFolderRenamePlan,
};
use crate::storage::import_export::{FolderExportData, LocalExportRow, LocalImportOutcome};
use crate::storage::proxy_endpoint;
use crate::sync::folders::FolderRecord;
use crate::sync::headers::MessageRecord;
use crate::sync::sign_in::SignInGate;

#[derive(Debug)]
pub(crate) struct SyncPlan {
    pub account_id: String,
    pub mailbox_source_id: String,
    pub login: ImapLogin,
    pub route: NetRoute,
    pub sign_in: Arc<SignInGate>,
}

pub(crate) struct SyncIdentity {
    pub mailbox_source_id: String,
    pub revision: u32,
    pub backend: super::backend::MailBackend,
    pub sync_interval: Option<crate::settings::SyncInterval>,
}

impl SyncIdentity {
    pub(crate) fn is_ews(&self) -> bool {
        self.backend == super::backend::MailBackend::Ews
    }
    pub(crate) fn is_graph(&self) -> bool {
        self.backend == super::backend::MailBackend::Graph
    }
}

#[derive(Debug)]
pub(crate) struct GraphPlan {
    pub mailbox_source_id: String,
    pub base_url: url::Url,
    pub credential: ProtocolCredential,
    pub route: NetRoute,
}

#[derive(Debug)]
pub(crate) struct Pop3Plan {
    pub login: crate::pop3::Pop3Login,
    pub route: NetRoute,
}

#[derive(Debug)]
pub(crate) struct EwsPlan {
    pub mailbox_source_id: String,
    pub endpoint: crate::ews::Endpoint,
    pub user: String,
    pub password: crate::secrets::SecretValue,
    pub route: NetRoute,
}

#[derive(Debug)]
pub(crate) enum SubmitPlan {
    Smtp {
        plan: SmtpPlan,
        account_server: bool,
    },
    Ews {
        plan: EwsPlan,
        saved_folder: Option<String>,
    },
    Graph {
        plan: GraphPlan,
    },
}

#[derive(Debug)]
pub(crate) enum PlanError {
    Account(AppError),
    /// The stored password was confirmed for different server or proxy
    /// settings; using it here could send it somewhere the user never approved.
    CredentialUntrusted,
    CredentialMissing,
}

impl From<AppError> for PlanError {
    fn from(error: AppError) -> Self {
        Self::Account(error)
    }
}

impl From<SecretStoreError> for PlanError {
    fn from(error: SecretStoreError) -> Self {
        Self::Account(error.into())
    }
}

impl AccountService {
    /// Guard cached work using durable metadata, without consulting the host's
    /// credential store. Credentials are resolved only when building a sync plan.
    pub(crate) fn sync_identity(&self, account_id: &str) -> Result<SyncIdentity, AppError> {
        validate_uuid(account_id, "accountId")?;
        let account = self.storage.load(account_id)?.account;
        Ok(SyncIdentity {
            mailbox_source_id: account.mailbox_source_id,
            revision: account.revision,
            backend: account.connection.backend(),
            sync_interval: account.sync_interval,
        })
    }

    /// Whether the account has already synced remote folders on its current
    /// `mailbox_source_id`. Called only when spawning a sync worker.
    pub(crate) fn has_remote_folders(
        &self,
        account_id: &str,
        mailbox_source_id: &str,
    ) -> Result<bool, AppError> {
        self.storage
            .has_remote_folders(account_id, mailbox_source_id)
    }

    /// The backend of a saved account, without resolving credentials.
    pub(crate) fn account_backend(
        &self,
        account_id: &str,
    ) -> Result<super::backend::MailBackend, AppError> {
        validate_uuid(account_id, "accountId")?;
        Ok(self.storage.account_backend(account_id)?.backend)
    }

    /// Resolves credentials and route for the serial POP3 worker. The login
    /// type keeps POP3 commands and IMAP commands apart at the type level.
    pub(crate) fn pop3_plan(&self, account_id: &str) -> Result<Option<Pop3Plan>, PlanError> {
        let snapshot = self.storage.load(account_id)?;
        let account = &snapshot.account;
        let Some(pop3) = account.connection.pop3() else {
            return Ok(None);
        };
        let endpoint = TrustEndpoint::pop3(pop3);
        let profile = snapshot
            .profile(&account.authentication.receive().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        if profile.trust(&endpoint) != CredentialTrust::Trusted {
            return Err(PlanError::CredentialUntrusted);
        }
        let credential = self.protocol_credential(profile, account)?;
        if !matches!(credential, ProtocolCredential::Password(_)) {
            return Err(PlanError::CredentialMissing);
        }
        let mut route = self.image_route(account_id)?;
        route.image_proxy_dns = false;
        Ok(Some(Pop3Plan {
            login: crate::pop3::Pop3Login {
                host: pop3.host.clone(),
                port: pop3.port,
                tls: pop3.tls,
                username: pop3.username.clone(),
                credential,
                trusted_certificate: pop3.certificate_pin(),
            },
            route,
        }))
    }

    pub(crate) fn ews_plan(&self, account_id: &str) -> Result<Option<EwsPlan>, PlanError> {
        let snapshot = self.storage.load(account_id)?;
        let account = &snapshot.account;
        let Some(ews) = account.connection.ews() else {
            return Ok(None);
        };
        let endpoint = TrustEndpoint::ews(ews)?;
        let profile = snapshot
            .profile(&account.authentication.receive().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        if profile.trust(&endpoint) != CredentialTrust::Trusted {
            return Err(PlanError::CredentialUntrusted);
        }
        let ProtocolCredential::Password(password) = self.protocol_credential(profile, account)?
        else {
            return Err(PlanError::CredentialMissing);
        };
        let mut route = self.image_route(account_id)?;
        route.image_proxy_dns = false;
        Ok(Some(EwsPlan {
            mailbox_source_id: account.mailbox_source_id.clone(),
            endpoint: crate::ews::Endpoint::configured(
                &ews.url,
                ews.trusted_certificate.as_deref(),
            )
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?,
            user: ews.username.clone(),
            password,
            route,
        }))
    }

    pub(crate) fn graph_plan(&self, account_id: &str) -> Result<Option<GraphPlan>, PlanError> {
        let snapshot = self.storage.load(account_id)?;
        let account = &snapshot.account;
        if !account.connection.is_graph() {
            return Ok(None);
        }
        let base_url_str = snapshot
            .graph_base_url
            .as_deref()
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        let base_url = url::Url::parse(base_url_str)
            .map_err(|_| AppError::new(ErrorCode::StorageIncompatible))?;
        let endpoint = TrustEndpoint::graph(&base_url, &account.email_address);
        let profile = snapshot
            .profile(&account.authentication.receive().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        if profile.trust(&endpoint) != CredentialTrust::Trusted {
            return Err(PlanError::CredentialUntrusted);
        }
        let credential =
            self.protocol_credential_with_graph(profile, account, Some(base_url_str))?;
        // Benchmarks read from a loopback server once every check above passed.
        #[cfg(feature = "test-support")]
        let (base_url, credential) =
            crate::bench_support::graph_server().unwrap_or((base_url, credential));
        let mut route = self.image_route(account_id)?;
        route.image_proxy_dns = false;
        Ok(Some(GraphPlan {
            mailbox_source_id: account.mailbox_source_id.clone(),
            base_url,
            credential,
            route,
        }))
    }

    pub(crate) fn submit_plan(
        &self,
        account_id: &str,
        from: &str,
        item_id: &str,
    ) -> Result<SubmitPlan, PlanError> {
        let identities = self.storage.identities_of_account(account_id)?;
        let sender = crate::identities::sender_identity(&identities, from)
            .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?;
        if let Some(id) = sender.id.as_deref()
            && let Some(plan) = self.alias_smtp_plan(account_id, id)?
        {
            Ok(SubmitPlan::Smtp {
                plan,
                account_server: false,
            })
        } else if let Some(plan) = self.ews_plan(account_id)? {
            let saved_folder = self.storage.ews_saved_folder(account_id, item_id)?;
            Ok(SubmitPlan::Ews { plan, saved_folder })
        } else if let Some(plan) = self.graph_plan(account_id)? {
            Ok(SubmitPlan::Graph { plan })
        } else {
            Ok(SubmitPlan::Smtp {
                plan: self.smtp_plan(account_id)?,
                account_server: true,
            })
        }
    }

    /// Resolves credentials for an IMAP sync. A credential is only used for the
    /// exact endpoint it was confirmed for; anything else needs re-entry.
    pub(crate) fn sync_plan(&self, account_id: &str) -> Result<SyncPlan, PlanError> {
        let snapshot = self.storage.load(account_id)?;
        let account = &snapshot.account;

        let imap = account.connection.imap()?;
        let endpoint = TrustEndpoint::mail("imap", imap);
        let profile = snapshot
            .profiles
            .iter()
            .find(|profile| profile.id == account.authentication.receive().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        if profile.trust(&endpoint) != CredentialTrust::Trusted {
            return Err(PlanError::CredentialUntrusted);
        }
        let credential = self.protocol_credential(profile, account)?;

        let mut route = self.image_route(account_id)?;
        route.image_proxy_dns = false;

        Ok(SyncPlan {
            account_id: account.id.clone(),
            mailbox_source_id: account.mailbox_source_id.clone(),
            login: ImapLogin {
                host: imap.host.clone(),
                port: imap.port,
                tls: imap.tls,
                username: imap.username.clone(),
                credential,
                trusted_certificate: imap.certificate_pin(),
            },
            route,
            sign_in: self.sign_ins.gate(&account.id, account.revision),
        })
    }

    /// Resolves credentials for SMTP. Like the IMAP plan, a credential is only
    /// used for the exact endpoint it was confirmed for; the check happens
    /// here, before any socket exists.
    pub(crate) fn smtp_plan(&self, account_id: &str) -> Result<SmtpPlan, PlanError> {
        let snapshot = self.storage.load(account_id)?;
        let account = &snapshot.account;

        let smtp = account.connection.smtp()?;
        let profile = snapshot
            .profile(&account.authentication.submit().id)
            .ok_or_else(|| AppError::new(ErrorCode::StorageIncompatible))?;
        self.smtp_endpoint_plan(account, smtp, profile)
    }

    pub(crate) fn alias_smtp_plan(
        &self,
        account_id: &str,
        identity_id: &str,
    ) -> Result<Option<SmtpPlan>, PlanError> {
        let Some((smtp, profile)) = self.storage.alias_smtp(identity_id)? else {
            return Ok(None);
        };
        self.validate_alias_smtp_target(account_id, identity_id)?;
        let account = self.storage.load(account_id)?.account;
        if profile.oauth.is_some() {
            return Err(AppError::new(ErrorCode::Unsupported).into());
        }
        self.smtp_endpoint_plan(&account, &smtp, &profile).map(Some)
    }

    fn smtp_endpoint_plan(
        &self,
        account: &Account,
        smtp: &ConnectionConfig,
        profile: &AuthRecord,
    ) -> Result<SmtpPlan, PlanError> {
        let endpoint = TrustEndpoint::mail("smtp", smtp);
        if profile.trust(&endpoint) != CredentialTrust::Trusted {
            return Err(PlanError::CredentialUntrusted);
        }
        let credential = self.protocol_credential(profile, account)?;
        let mut route = self.image_route(&account.id)?;
        route.image_proxy_dns = false;

        Ok(SmtpPlan {
            login: SmtpLogin {
                host: smtp.host.clone(),
                port: smtp.port,
                tls: smtp.tls,
                username: smtp.username.clone(),
                credential,
                trusted_certificate: smtp.certificate_pin(),
            },
            route,
        })
    }

    /// Resolves only proxy credentials; image requests never read mail credentials.
    pub(crate) fn image_route(&self, account_id: &str) -> Result<NetRoute, PlanError> {
        let snapshot = self.storage.load(account_id)?;
        let account = &snapshot.account;
        let route = match &account.route {
            RouteConfig::Direct => NetRoute::default(),
            RouteConfig::Inherit => self.resolve_default_net_route(true)?,
            RouteConfig::Custom {
                proxy_kind,
                host,
                port,
                authentication,
                image_proxy_dns,
                ..
            } => {
                let auth = match authentication {
                    None => None,
                    Some(summary) => {
                        let secret = snapshot
                            .proxy_secret
                            .as_ref()
                            .ok_or(PlanError::CredentialMissing)?;
                        if secret.trusted_endpoint
                            != proxy_endpoint(*proxy_kind, host, *port, &summary.username)
                        {
                            return Err(PlanError::CredentialUntrusted);
                        }
                        let password = self
                            .secrets
                            .get(&secret.secret_ref)?
                            .ok_or(PlanError::CredentialMissing)?;
                        Some((summary.username.clone(), password))
                    }
                };
                NetRoute {
                    image_proxy_dns: *image_proxy_dns,
                    proxy: Some(ProxyRoute {
                        kind: *proxy_kind,
                        host: host.clone(),
                        port: *port,
                        auth,
                    }),
                    ..NetRoute::default()
                }
            }
        };
        Ok(route)
    }

    /// Stores a folder listing taken with `sync_plan`. Returns `false` when the
    /// account changed servers or was removed meanwhile, so the listing is stale.
    pub(crate) fn store_folders(
        &mut self,
        account_id: &str,
        mailbox_source_id: &str,
        records: &[FolderRecord],
    ) -> Result<bool, AppError> {
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.storage
            .replace_folders(account_id, mailbox_source_id, records, &now)
    }

    /// Folders last synced from the account's current server.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn mail_folders(&self, account_id: &str) -> Result<Vec<Folder>, AppError> {
        self.mail_folders_with_options(account_id, false)
    }

    /// Reads folders directly without deserializing account connection rows.
    pub(crate) fn mail_folders_light(&self, account_id: &str) -> Result<Vec<Folder>, AppError> {
        super::validate_uuid(account_id, "accountId")?;
        self.storage.mail_folders(account_id)
    }

    pub(crate) fn mail_folders_with_options(
        &self,
        account_id: &str,
        main_list_only: bool,
    ) -> Result<Vec<Folder>, AppError> {
        super::validate_uuid(account_id, "accountId")?;
        self.storage.load(account_id)?;
        self.storage
            .mail_folders_with_options(account_id, main_list_only)
    }

    /// Creates a folder in the local container (and the container itself on
    /// first use). `parent_id` nests it under another local folder.
    pub fn create_local_folder(
        &mut self,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<Folder, AppError> {
        if let Some(parent_id) = parent_id {
            validate_uuid(parent_id, "parentId")?;
        }
        self.storage.create_local_folder(name, parent_id)
    }

    /// Renames a user-created local folder. The structural Trash is refused.
    pub fn rename_local_folder(&mut self, folder_id: &str, name: &str) -> Result<Folder, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.rename_local_folder(folder_id, name)
    }

    /// Deletes a local folder after moving its mail into the container's
    /// Trash. Nothing is permanently deleted until Trash is emptied.
    pub fn delete_local_folder(
        &mut self,
        folder_id: &str,
    ) -> Result<LocalFolderDeletion, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.delete_local_folder(folder_id)
    }

    pub(crate) fn folder_location(&self, folder_id: &str) -> Result<FolderLocation, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.folder_location(folder_id)
    }

    pub(crate) fn delete_local_folder_with_strategy(
        &mut self,
        folder_id: &str,
        strategy: DeleteFolderStrategy,
    ) -> Result<FolderDeletion, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage
            .delete_local_folder_with_strategy(folder_id, strategy)
    }

    pub(crate) fn empty_local_folder(
        &mut self,
        folder_id: &str,
    ) -> Result<(String, FolderEmptyOutcome), AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.empty_local_folder(folder_id)
    }

    pub(crate) fn prepare_remote_folder_create(
        &self,
        account_id: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<RemoteFolderCreatePlan, AppError> {
        validate_uuid(account_id, "accountId")?;
        if let Some(parent_id) = parent_id {
            validate_uuid(parent_id, "parentId")?;
        }
        self.storage
            .prepare_remote_folder_create(account_id, name, parent_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn commit_created_remote_folder(
        &mut self,
        account_id: &str,
        mailbox_source_id: &str,
        parent_id: Option<&str>,
        remote_name: &str,
        display_name: &str,
        delimiter: Option<&str>,
        backend: super::backend::MailBackend,
    ) -> Result<Folder, AppError> {
        validate_uuid(account_id, "accountId")?;
        if let Some(parent_id) = parent_id {
            validate_uuid(parent_id, "parentId")?;
        }
        self.storage.commit_created_remote_folder(
            account_id,
            mailbox_source_id,
            parent_id,
            remote_name,
            display_name,
            delimiter,
            backend,
        )
    }

    pub(crate) fn prepare_remote_folder_rename(
        &self,
        folder_id: &str,
        new_name: &str,
    ) -> Result<RemoteFolderRenamePlan, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage
            .prepare_remote_folder_rename(folder_id, new_name)
    }

    pub(crate) fn commit_renamed_remote_folder(
        &mut self,
        plan: &RemoteFolderRenamePlan,
        observed_uid_validity: Option<u32>,
    ) -> Result<Folder, AppError> {
        self.storage
            .commit_renamed_remote_folder(plan, observed_uid_validity)
    }

    pub(crate) fn prepare_remote_folder_delete(
        &self,
        folder_id: &str,
        strategy: DeleteFolderStrategy,
    ) -> Result<RemoteFolderDeletePlan, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage
            .prepare_remote_folder_delete(folder_id, strategy)
    }

    pub(crate) fn commit_deleted_remote_folder_subtree(
        &mut self,
        plan: &RemoteFolderDeletePlan,
        moved_messages: u32,
    ) -> Result<FolderDeletion, AppError> {
        self.storage
            .commit_deleted_remote_folder_subtree(plan, moved_messages)
    }

    pub(crate) fn prepare_remote_folder_empty(
        &self,
        folder_id: &str,
    ) -> Result<RemoteFolderEmptyPlan, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.prepare_remote_folder_empty(folder_id)
    }

    pub(crate) fn commit_emptied_remote_folder(
        &mut self,
        plan: &RemoteFolderEmptyPlan,
        server_deleted_count: u32,
    ) -> Result<FolderEmptyOutcome, AppError> {
        self.storage
            .commit_emptied_remote_folder(plan, server_deleted_count)
    }

    pub(crate) fn folder_role_overrides(
        &self,
        account_id: &str,
    ) -> Result<AccountFolderRoles, AppError> {
        validate_uuid(account_id, "accountId")?;
        self.storage.folder_role_overrides(account_id)
    }

    pub(crate) fn set_folder_role_override(
        &mut self,
        account_id: &str,
        role: FolderRole,
        folder_id: Option<&str>,
    ) -> Result<AccountFolderRoles, AppError> {
        validate_uuid(account_id, "accountId")?;
        if let Some(folder_id) = folder_id {
            validate_uuid(folder_id, "folderId")?;
        }
        self.storage
            .set_folder_role_override(account_id, role, folder_id)
    }

    pub(crate) fn set_folder_preferences(
        &mut self,
        patch: &crate::mail::FolderPreferencePatch,
    ) -> Result<(Folder, bool, Vec<String>), AppError> {
        validate_uuid(&patch.folder_id, "folderId")?;
        self.storage.set_folder_preferences(patch)
    }

    pub(crate) fn reorder_pinned_folders(
        &mut self,
        folder_ids: &[String],
    ) -> Result<Vec<String>, AppError> {
        for folder_id in folder_ids {
            validate_uuid(folder_id, "folderIds")?;
        }
        self.storage.reorder_pinned_folders(folder_ids)
    }

    pub(crate) fn reorder_folders(
        &mut self,
        account_id: &str,
        parent_id: Option<&str>,
        folder_ids: &[String],
    ) -> Result<(), AppError> {
        validate_uuid(account_id, "accountId")?;
        if let Some(parent_id) = parent_id {
            validate_uuid(parent_id, "parentId")?;
        }
        for folder_id in folder_ids {
            validate_uuid(folder_id, "folderIds")?;
        }
        self.storage
            .reorder_folders(account_id, parent_id, folder_ids)
    }

    pub(crate) fn reset_folder_order(
        &mut self,
        account_id: &str,
        parent_id: Option<&str>,
    ) -> Result<(), AppError> {
        validate_uuid(account_id, "accountId")?;
        if let Some(parent_id) = parent_id {
            validate_uuid(parent_id, "parentId")?;
        }
        self.storage.reset_folder_order(account_id, parent_id)
    }

    /// Copies messages into a local folder; bodies must already be cached.
    pub fn copy_messages_to_local(
        &mut self,
        message_ids: &[String],
        target_folder_id: &str,
    ) -> Result<Vec<String>, AppError> {
        validate_uuid(target_folder_id, "targetFolderId")?;
        for id in message_ids {
            super::validate_email_id(id)?;
        }
        self.storage
            .copy_messages_to_local(message_ids, target_folder_id)
    }

    /// Folder roles of the messages, for validating a combined save-and-delete.
    pub fn message_folder_roles(&self, message_ids: &[String]) -> Result<Vec<String>, AppError> {
        for id in message_ids {
            super::validate_email_id(id)?;
        }
        self.storage.message_folder_roles(message_ids)
    }

    /// Opens an import batch into a local folder.
    pub(crate) fn start_local_import(
        &mut self,
        folder_id: &str,
    ) -> Result<(String, String, String), AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.start_local_import(folder_id)
    }

    /// Writes an imported body to the blob store before its row references it.
    pub(crate) fn put_import_blob(&self, raw: &[u8]) -> Result<StoredBlob, AppError> {
        self.storage.put_blob(raw)
    }

    pub(crate) fn import_local_message(
        &mut self,
        batch_id: &str,
        folder_id: &str,
        blob: &StoredBlob,
        message_id: &str,
        record: &MessageRecord,
        rendered: &Rendered,
    ) -> Result<LocalImportOutcome, AppError> {
        self.storage
            .import_local_message(batch_id, folder_id, blob, message_id, record, rendered)
    }

    pub(crate) fn finish_local_import(
        &mut self,
        batch_id: &str,
        total: u32,
        imported: u32,
        duplicates: u32,
        failed: u32,
    ) -> Result<(), AppError> {
        self.storage
            .finish_local_import(batch_id, total, imported, duplicates, failed)
    }

    pub(crate) fn undo_import_batch(&mut self, batch_id: &str) -> Result<u32, AppError> {
        validate_uuid(batch_id, "batchId")?;
        self.storage.undo_import_batch(batch_id)
    }

    pub(crate) fn export_message_blob(&self, email_id: &str) -> Result<StoredBlob, AppError> {
        super::validate_email_id(email_id)?;
        self.storage.export_message_blob(email_id)
    }

    pub(crate) fn export_local_folder_rows(
        &self,
        folder_id: &str,
    ) -> Result<Vec<LocalExportRow>, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.export_local_folder_rows(folder_id)
    }

    pub(crate) fn export_folder_ready_rows(
        &self,
        folder_id: &str,
    ) -> Result<(String, Vec<LocalExportRow>), AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.export_folder_ready_rows(folder_id)
    }

    pub(crate) fn prepare_folder_export_data(
        &self,
        folder_id: &str,
    ) -> Result<FolderExportData, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.prepare_folder_export_data(folder_id)
    }

    pub(crate) fn prepare_folder_backup_data(
        &self,
        folder_id: &str,
    ) -> Result<FolderExportData, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.prepare_folder_backup_data(folder_id)
    }

    pub(crate) fn create_backup_local_folder(
        &mut self,
        desired_name: &str,
    ) -> Result<Folder, AppError> {
        self.storage.create_backup_local_folder(desired_name)
    }

    pub(crate) fn copy_messages_batch_to_local(
        &mut self,
        target_folder_id: &str,
        message_ids: &[String],
    ) -> Result<(u32, Vec<BodyFailureCode>), AppError> {
        validate_uuid(target_folder_id, "targetFolderId")?;
        for id in message_ids {
            super::validate_email_id(id)?;
        }
        self.storage
            .copy_messages_batch_to_local(target_folder_id, message_ids)
    }

    pub(crate) fn export_folder_name(&self, folder_id: &str) -> Result<String, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.export_folder_name(folder_id)
    }

    pub(crate) fn export_any_folder_name(&self, folder_id: &str) -> Result<String, AppError> {
        validate_uuid(folder_id, "folderId")?;
        self.storage.export_any_folder_name(folder_id)
    }

    pub(crate) fn read_export_blob(&self, blob: &StoredBlob) -> Result<Vec<u8>, AppError> {
        self.storage.read_blob(blob)
    }

    /// The cached folders of every account, read from local data only.
    #[cfg(test)]
    pub(crate) fn all_folders(&self) -> Result<Vec<Folder>, AppError> {
        self.all_folders_with_options(false)
    }

    pub(crate) fn badge_inboxes(
        &self,
        main_list_only: bool,
        excluded_accounts: &[String],
    ) -> Result<Vec<Folder>, AppError> {
        let mut folders = Vec::new();
        for id in self.storage.account_ids()? {
            if !excluded_accounts.contains(&id) {
                folders.extend(self.storage.badge_inboxes(&id, main_list_only)?);
            }
        }
        Ok(folders)
    }

    pub(crate) fn unread_inbox_email_ids(
        &self,
        email_ids: &[String],
    ) -> Result<std::collections::HashSet<String>, AppError> {
        self.storage.unread_inbox_email_ids(email_ids)
    }

    #[cfg(test)]
    pub(crate) fn all_folders_with_options(
        &self,
        main_list_only: bool,
    ) -> Result<Vec<Folder>, AppError> {
        let mut folders = Vec::new();
        for account in self.storage.account_identities()? {
            folders.extend(
                self.storage
                    .mail_folders_with_options(&account.id, main_list_only)?,
            );
        }
        Ok(folders)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::*;
    use crate::accounts::types::{Account, CreateAccountRequest, UpdateConnectionRequest};
    use crate::imap::FolderStatus;
    use crate::mail::FolderRole;
    use crate::secrets::test_support::MemorySecrets;

    pub(crate) fn config(route: Value) -> Value {
        json!({"displayName":"Work","emailAddress":"lin@example.com","providerId":null,
            "imap":{"host":"imap.example.com","port":993,"tls":"implicit","username":"lin"},
            "smtp":{"host":"smtp.example.com","port":465,"tls":"implicit","username":"lin"},
            "authentication":{"kind":"password","mode":"shared","password":{"action":"replace","value":"mail-secret"}},
            "route":route})
    }

    fn setup(route: Value) -> (TempDir, AccountService, Account) {
        let directory = TempDir::new().unwrap();
        let mut service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        let request: CreateAccountRequest = serde_json::from_value(
            json!({"requestId": Uuid::new_v4().to_string(), "config": config(route)}),
        )
        .unwrap();
        let account = service.create(request).unwrap();
        (directory, service, account)
    }

    /// A connection update built from a full account config: the profile
    /// fields belong to their own request and are dropped here.
    pub(crate) fn connection_update(
        account_id: &str,
        expected_revision: u32,
        mut value: Value,
    ) -> UpdateConnectionRequest {
        let object = value.as_object_mut().unwrap();
        object.remove("displayName");
        object.remove("color");
        serde_json::from_value(json!({
            "accountId": account_id, "expectedRevision": expected_revision, "connection": value,
        }))
        .unwrap()
    }

    fn update(
        service: &mut AccountService,
        account: &Account,
        change: impl FnOnce(&mut Value),
    ) -> Account {
        let mut value = config(json!({"kind":"direct"}));
        value["authentication"]["password"] = json!({"action":"keep"});
        change(&mut value);
        service
            .update_connection(connection_update(&account.id, account.revision, value))
            .unwrap()
    }

    fn record(
        remote_name: &str,
        parent: Option<&str>,
        role: FolderRole,
        unseen: u32,
    ) -> FolderRecord {
        FolderRecord {
            remote_name: remote_name.into(),
            parent_remote_name: parent.map(Into::into),
            name: remote_name.rsplit('/').next().unwrap().into(),
            delimiter: Some("/".into()),
            role,
            selectable: true,
            attributes: vec![],
            status: Some(FolderStatus {
                messages: 10,
                unseen,
                uid_next: Some(11),
                uid_validity: Some(1),
                highest_modseq: None,
            }),
        }
    }

    #[test]
    fn plan_carries_the_imap_login_and_direct_route() {
        let (_directory, service, account) = setup(json!({"kind":"direct"}));
        let plan = service.sync_plan(&account.id).unwrap();
        assert_eq!(plan.mailbox_source_id, account.mailbox_source_id);
        assert_eq!(
            (
                plan.login.host.as_str(),
                plan.login.port,
                plan.login.username.as_str()
            ),
            ("imap.example.com", 993, "lin")
        );
        assert_eq!(
            plan.login.credential.secret().unwrap().expose_secret(),
            "mail-secret"
        );
        assert!(plan.route.proxy.is_none());
    }

    #[test]
    fn plan_includes_the_custom_proxy_and_its_credentials() {
        let (_directory, service, account) = setup(
            json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1","port":1080,"dns":"proxy",
            "authentication":{"username":"proxy-user","password":{"action":"replace","value":"proxy-secret"}}}),
        );
        let proxy = service.sync_plan(&account.id).unwrap().route.proxy.unwrap();
        assert_eq!((proxy.host.as_str(), proxy.port), ("127.0.0.1", 1080));
        let (username, password) = proxy.auth.unwrap();
        assert_eq!(
            (username.as_str(), password.expose_secret()),
            ("proxy-user", "proxy-secret")
        );
    }

    #[test]
    fn image_proxy_dns_requires_explicit_consent_and_survives_reload() {
        let route = json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1",
            "port":1080,"dns":"proxy","authentication":null});
        let (directory, mut service, account) = setup(route.clone());
        assert!(!service.image_route(&account.id).unwrap().image_proxy_dns);
        let unconfirmed = update(&mut service, &account, |value| {
            value["route"] = route.clone();
            value["route"]["imageProxyDns"] = json!(true);
        });
        assert!(!service.image_route(&account.id).unwrap().image_proxy_dns);
        let granted = update(&mut service, &unconfirmed, |value| {
            value["route"] = route.clone();
            value["route"]["imageProxyDns"] = json!(true);
            value["route"]["confirmImageProxyDns"] = json!(true);
        });
        assert!(granted.route_revision > unconfirmed.route_revision);
        assert!(service.image_route(&account.id).unwrap().image_proxy_dns);
        assert!(
            !service
                .sync_plan(&account.id)
                .unwrap()
                .route
                .image_proxy_dns
        );
        assert!(
            !service
                .smtp_plan(&account.id)
                .unwrap()
                .route
                .image_proxy_dns
        );
        let preserved = update(&mut service, &granted, |value| {
            value["route"] = route.clone();
            value["route"]["imageProxyDns"] = json!(true);
        });
        assert_eq!(preserved.route_revision, granted.route_revision);
        drop(service);
        let service =
            AccountService::open(directory.path(), Arc::new(MemorySecrets::default())).unwrap();
        assert!(service.image_route(&account.id).unwrap().image_proxy_dns);
        // Output never contains the transient confirmation flag.
        let encoded = serde_json::to_value(service.get(&account.id).unwrap()).unwrap();
        assert_eq!(encoded["route"]["imageProxyDns"], true);
        assert!(encoded["route"].get("confirmImageProxyDns").is_none());
    }

    #[test]
    fn proxy_changes_revoke_old_image_consent_and_explicit_regrant_is_possible() {
        for (field, changed) in [
            ("host", json!("proxy.other.example")),
            ("port", json!(1081)),
            ("proxyKind", json!("httpConnect")),
            (
                "authentication",
                json!({"username":"new-user","password":{"action":"replace","value":"proxy-secret"}}),
            ),
        ] {
            let mut route = json!({"kind":"custom","proxyKind":"socks5","host":"127.0.0.1",
                "port":1080,"dns":"proxy","authentication":null,"imageProxyDns":true,"confirmImageProxyDns":true});
            let (_directory, mut service, account) = setup(route.clone());
            route[field] = changed;
            route["confirmImageProxyDns"] = json!(false);
            let revoked = update(&mut service, &account, |value| {
                value["route"] = route.clone()
            });
            assert!(
                !service.image_route(&account.id).unwrap().image_proxy_dns,
                "{field}"
            );
            assert!(revoked.route_revision > account.route_revision);
            route["confirmImageProxyDns"] = json!(true);
            let granted = update(&mut service, &revoked, |value| {
                value["route"] = route.clone()
            });
            assert!(
                service.image_route(&account.id).unwrap().image_proxy_dns,
                "{field}"
            );
            assert!(granted.route_revision > revoked.route_revision);
        }
    }

    #[test]
    fn a_changed_server_does_not_receive_the_old_password() {
        let (_directory, mut service, account) = setup(json!({"kind":"direct"}));
        update(&mut service, &account, |value| {
            value["imap"]["host"] = json!("imap.attacker.example")
        });
        assert!(matches!(
            service.sync_plan(&account.id),
            Err(PlanError::CredentialUntrusted)
        ));
    }

    #[test]
    fn folders_keep_their_ids_and_follow_the_server_listing() {
        let (_directory, mut service, account) = setup(json!({"kind":"direct"}));
        let source = account.mailbox_source_id.clone();
        assert!(service.mail_folders(&account.id).unwrap().is_empty());

        let first = [
            record("INBOX", None, FolderRole::Inbox, 3),
            record("Projects", None, FolderRole::Other, 0),
            record("Projects/MailX", Some("Projects"), FolderRole::Other, 1),
        ];
        assert!(service.store_folders(&account.id, &source, &first).unwrap());
        let folders = service.mail_folders(&account.id).unwrap();
        let by_name = |folders: &[Folder], name: &str| {
            folders
                .iter()
                .find(|folder| folder.name == name)
                .cloned()
                .unwrap()
        };
        let inbox = by_name(&folders, "INBOX");
        assert_eq!(
            (inbox.role, inbox.unread_count, inbox.total_count),
            (FolderRole::Inbox, 3, 10)
        );
        assert_eq!(
            by_name(&folders, "MailX").parent_id,
            Some(by_name(&folders, "Projects").id)
        );

        // Next listing: Projects/MailX is gone, Archive is new, INBOX changed counts.
        let second = [
            record("INBOX", None, FolderRole::Inbox, 5),
            record("Archive", None, FolderRole::Archive, 0),
        ];
        assert!(
            service
                .store_folders(&account.id, &source, &second)
                .unwrap()
        );
        let folders = service.mail_folders(&account.id).unwrap();
        let mut names: Vec<_> = folders.iter().map(|folder| folder.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["Archive", "INBOX"]);
        assert_eq!(
            by_name(&folders, "INBOX").id,
            inbox.id,
            "local ids survive resyncs"
        );
        assert_eq!(by_name(&folders, "INBOX").unread_count, 5);
    }

    #[test]
    fn listings_from_a_previous_server_are_discarded() {
        let (_directory, mut service, account) = setup(json!({"kind":"direct"}));
        let old_source = account.mailbox_source_id.clone();
        assert!(
            service
                .store_folders(
                    &account.id,
                    &old_source,
                    &[record("INBOX", None, FolderRole::Inbox, 1)]
                )
                .unwrap()
        );

        let moved = update(&mut service, &account, |value| {
            value["imap"]["host"] = json!("imap.other.example");
            value["authentication"]["password"] = json!({"action":"replace","value":"new-secret"});
        });
        assert_ne!(moved.mailbox_source_id, old_source);
        assert!(
            service.mail_folders(&account.id).unwrap().is_empty(),
            "old server folders are hidden"
        );
        assert!(
            !service
                .store_folders(
                    &account.id,
                    &old_source,
                    &[record("Stale", None, FolderRole::Other, 0)]
                )
                .unwrap(),
            "a late result from the old server is ignored"
        );
        assert!(service.mail_folders(&account.id).unwrap().is_empty());
    }
}
