//! Unified folder management (`create`, `rename`, `delete`, `empty`) and
//! per-account special-folder role overrides across local folders, IMAP/SMTP,
//! Exchange EWS, and Microsoft Graph.
//!
//! Local folders and role overrides operate completely offline. Remote folder
//! mutations execute synchronously against the server while serialized with
//! the account's background write-back worker via
//! [`SyncManager::account_write_lock`].

use std::time::Duration;

use tokio::runtime::RuntimeFlavor;

use super::MailxCore;
use crate::accounts::backend::MailBackend;
use crate::accounts::sync_plan::PlanError;
use crate::diagnostics::{DiagnosticBackend, DiagnosticEvent, FolderOperation};
use crate::error::{AppError, ErrorCode};
use crate::events::{CoreEvent, MailChangeSource, MailStateChangeKind, MailStateChanged};
use crate::ews::{EwsClient, EwsError};
use crate::graph::{GraphClient, GraphError};
use crate::imap::{self, ImapError, utf7};
use crate::mail::{
    AccountFolderRoles, DeleteFolderStrategy, Folder, FolderDeletion, FolderEmptyOutcome,
    FolderOfflineEstimate, FolderOfflineStatus, FolderOrigin, FolderPreferencePatch, FolderRole,
    OfflineStorageSummary,
};
use crate::net::NetError;
use crate::providers;
use crate::storage::folders::validate_folder_segment_name;

const BLOCKING_FOLDER_OP_TIMEOUT: Duration = Duration::from_secs(30);

impl MailxCore {
    /// Creates a new folder under `account_id`, optionally nested inside
    /// `parent_id`. Local accounts succeed offline; IMAP and EWS execute
    /// synchronously against the mail server.
    pub async fn create_folder(
        &self,
        account_id: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<Folder, AppError> {
        let backend = self.accounts()?.account_backend(account_id)?;
        match backend {
            MailBackend::Local => {
                let folder = self.create_local_folder(name, parent_id)?;
                self.sync.notify_folders_changed(&folder.account_id, false);
                self.emit_folder_mail_state(&folder.account_id);
                Ok(folder)
            }
            MailBackend::Pop3 => Err(AppError::new(ErrorCode::Unsupported)),
            MailBackend::ImapSmtp => {
                let write_lock = self.sync.account_write_lock(account_id);
                let _guard = write_lock.lock().await;
                let (plan, sync_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_create(account_id, name, parent_id)?;
                    let sync_plan = service.sync_plan(account_id).map_err(map_plan_error)?;
                    (plan, sync_plan)
                };
                let (remote_name, delimiter) =
                    match imap_create_folder(&sync_plan.route, &sync_plan.login, &plan).await {
                        Ok(result) => result,
                        Err((error, command)) => {
                            self.record_folder_failure(
                                DiagnosticBackend::Imap,
                                FolderOperation::Create,
                                error.code,
                                command,
                            );
                            return Err(error);
                        }
                    };
                let folder = self.accounts()?.commit_created_remote_folder(
                    &plan.account_id,
                    &plan.mailbox_source_id,
                    plan.parent_id.as_deref(),
                    &remote_name,
                    &plan.display_name,
                    delimiter.as_deref(),
                    plan.backend,
                )?;
                self.sync.notify_folders_changed(&plan.account_id, false);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(folder)
            }
            MailBackend::Ews => {
                let write_lock = self.sync.account_write_lock(account_id);
                let _guard = write_lock.lock().await;
                let (plan, ews_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_create(account_id, name, parent_id)?;
                    let ews_plan = service
                        .ews_plan(account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, ews_plan)
                };
                let remote_id = match async {
                    let mut client = EwsClient::connect(
                        &ews_plan.route,
                        &ews_plan.endpoint,
                        &ews_plan.user,
                        &ews_plan.password,
                    )
                    .await
                    .map_err(map_ews_error)?;
                    client
                        .create_folder(plan.parent_remote_name.as_deref(), &plan.display_name)
                        .await
                        .map_err(map_ews_error)
                }
                .await
                {
                    Ok(remote_id) => remote_id,
                    Err(error) => {
                        self.record_folder_failure(
                            DiagnosticBackend::Exchange,
                            FolderOperation::Create,
                            error.code,
                            None,
                        );
                        return Err(error);
                    }
                };
                let folder = self.accounts()?.commit_created_remote_folder(
                    &plan.account_id,
                    &plan.mailbox_source_id,
                    plan.parent_id.as_deref(),
                    &remote_id,
                    &plan.display_name,
                    None,
                    plan.backend,
                )?;
                self.sync.notify_folders_changed(&plan.account_id, false);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(folder)
            }
            MailBackend::Graph => {
                let write_lock = self.sync.account_write_lock(account_id);
                let _guard = write_lock.lock().await;
                let (plan, graph_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_create(account_id, name, parent_id)?;
                    let graph_plan = service
                        .graph_plan(account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, graph_plan)
                };
                let client = GraphClient::from_plan(&graph_plan);
                let remote_id = match client
                    .create_folder(plan.parent_remote_name.as_deref(), &plan.display_name)
                    .await
                    .map_err(map_graph_error)
                {
                    Ok(remote_id) => remote_id,
                    Err(error) => {
                        self.record_folder_failure(
                            DiagnosticBackend::Graph,
                            FolderOperation::Create,
                            error.code,
                            None,
                        );
                        return Err(error);
                    }
                };
                let folder = self.accounts()?.commit_created_remote_folder(
                    &plan.account_id,
                    &plan.mailbox_source_id,
                    plan.parent_id.as_deref(),
                    &remote_id,
                    &plan.display_name,
                    None,
                    plan.backend,
                )?;
                self.sync.notify_folders_changed(&plan.account_id, false);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(folder)
            }
        }
    }

    /// Blocking bridge for synchronous callers (such as MCP tool handlers).
    /// Local folders run inline; remote folders spawn onto the core's
    /// multi-thread runtime and wait with a bounded timeout.
    pub(crate) fn create_folder_blocking(
        &self,
        account_id: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<Folder, AppError> {
        let backend = self.accounts()?.account_backend(account_id)?;
        if backend == MailBackend::Local {
            let folder = self.create_local_folder(name, parent_id)?;
            self.sync.notify_folders_changed(&folder.account_id, false);
            self.emit_folder_mail_state(&folder.account_id);
            return Ok(folder);
        }
        if backend == MailBackend::Pop3 {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        if self._closing.runtime.runtime_flavor() == RuntimeFlavor::CurrentThread {
            return Err(AppError::new(ErrorCode::CoreNotReady));
        }
        let core = self.clone();
        let account_id = account_id.to_owned();
        let name = name.to_owned();
        let parent_id = parent_id.map(str::to_owned);
        let (tx, rx) = std::sync::mpsc::channel();
        self._closing.runtime.spawn(async move {
            let outcome = core
                .create_folder(&account_id, &name, parent_id.as_deref())
                .await;
            let _ = tx.send(outcome);
        });
        match rx.recv_timeout(BLOCKING_FOLDER_OP_TIMEOUT) {
            Ok(outcome) => outcome,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                Err(AppError::new(ErrorCode::Timeout))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err(AppError::new(ErrorCode::CoreNotReady))
            }
        }
    }

    /// Renames a user-created local or remote folder in place, preserving its
    /// local folder ID, cached bodies, cursors, and descendant hierarchy.
    pub async fn rename_folder(&self, folder_id: &str, name: &str) -> Result<Folder, AppError> {
        let location = self.accounts()?.folder_location(folder_id)?;
        if location.origin == FolderOrigin::Local {
            let folder = self.accounts()?.rename_local_folder(folder_id, name)?;
            self.sync.notify_folders_changed(&folder.account_id, false);
            self.emit_folder_mail_state(&folder.account_id);
            return Ok(folder);
        }
        match location.backend {
            MailBackend::ImapSmtp => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, sync_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_rename(folder_id, name)?;
                    let sync_plan = service
                        .sync_plan(&plan.account_id)
                        .map_err(map_plan_error)?;
                    (plan, sync_plan)
                };
                let observed_uid_validity = if plan.current_remote_name != plan.new_remote_name {
                    match imap_rename_folder(&sync_plan.route, &sync_plan.login, &plan).await {
                        Ok(validity) => validity,
                        Err((error, command)) => {
                            self.record_folder_failure(
                                DiagnosticBackend::Imap,
                                FolderOperation::Rename,
                                error.code,
                                command,
                            );
                            return Err(error);
                        }
                    }
                } else {
                    None
                };
                let folder = self
                    .accounts()?
                    .commit_renamed_remote_folder(&plan, observed_uid_validity)?;
                self.sync.notify_folders_changed(&plan.account_id, false);
                Ok(folder)
            }
            MailBackend::Ews => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, ews_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_rename(folder_id, name)?;
                    let ews_plan = service
                        .ews_plan(&plan.account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, ews_plan)
                };
                if plan.current_display_name != plan.new_display_name {
                    let renamed = async {
                        let mut client = EwsClient::connect(
                            &ews_plan.route,
                            &ews_plan.endpoint,
                            &ews_plan.user,
                            &ews_plan.password,
                        )
                        .await
                        .map_err(map_ews_error)?;
                        client
                            .rename_folder(&plan.current_remote_name, &plan.new_display_name)
                            .await
                            .map_err(map_ews_error)
                    }
                    .await;
                    if let Err(error) = renamed {
                        self.record_folder_failure(
                            DiagnosticBackend::Exchange,
                            FolderOperation::Rename,
                            error.code,
                            None,
                        );
                        return Err(error);
                    }
                }
                let folder = self.accounts()?.commit_renamed_remote_folder(&plan, None)?;
                self.sync.notify_folders_changed(&plan.account_id, false);
                Ok(folder)
            }
            MailBackend::Graph => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, graph_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_rename(folder_id, name)?;
                    let graph_plan = service
                        .graph_plan(&plan.account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, graph_plan)
                };
                if plan.current_display_name != plan.new_display_name {
                    let client = GraphClient::from_plan(&graph_plan);
                    if let Err(error) = client
                        .rename_folder(&plan.current_remote_name, &plan.new_display_name)
                        .await
                        .map_err(map_graph_error)
                    {
                        self.record_folder_failure(
                            DiagnosticBackend::Graph,
                            FolderOperation::Rename,
                            error.code,
                            None,
                        );
                        return Err(error);
                    }
                }
                let folder = self.accounts()?.commit_renamed_remote_folder(&plan, None)?;
                self.sync.notify_folders_changed(&plan.account_id, false);
                Ok(folder)
            }
            MailBackend::Pop3 | MailBackend::Local => Err(AppError::new(ErrorCode::Unsupported)),
        }
    }

    /// Deletes a user-created local or remote folder and its descendants using
    /// `strategy` (`MoveToTrash` or `Permanent`).
    pub async fn delete_folder(
        &self,
        folder_id: &str,
        strategy: DeleteFolderStrategy,
    ) -> Result<FolderDeletion, AppError> {
        let location = self.accounts()?.folder_location(folder_id)?;
        if location.origin == FolderOrigin::Local {
            let outcome = self
                .accounts()?
                .delete_local_folder_with_strategy(folder_id, strategy)?;
            self.sync
                .notify_folders_changed(&location.account_id, false);
            self.emit_folder_mail_state(&location.account_id);
            return Ok(outcome);
        }
        match location.backend {
            MailBackend::ImapSmtp => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, sync_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_delete(folder_id, strategy)?;
                    let sync_plan = service
                        .sync_plan(&plan.account_id)
                        .map_err(map_plan_error)?;
                    (plan, sync_plan)
                };
                let moved_messages =
                    match imap_delete_folder_subtree(&sync_plan.route, &sync_plan.login, &plan)
                        .await
                    {
                        Ok(moved) => moved,
                        Err((error, command)) => {
                            self.record_folder_failure(
                                DiagnosticBackend::Imap,
                                FolderOperation::Delete,
                                error.code,
                                command,
                            );
                            return Err(error);
                        }
                    };
                let outcome = self
                    .accounts()?
                    .commit_deleted_remote_folder_subtree(&plan, moved_messages)?;
                self.sync
                    .notify_folders_changed(&plan.account_id, moved_messages > 0);
                self.bodies.notify_offline(&plan.account_id);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(outcome)
            }
            MailBackend::Ews => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, ews_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_delete(folder_id, strategy)?;
                    let ews_plan = service
                        .ews_plan(&plan.account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, ews_plan)
                };
                let root_remote_name = plan
                    .subtree
                    .iter()
                    .find(|node| node.id == plan.folder_id)
                    .map(|node| node.remote_name.as_str())
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
                let deleted = async {
                    let mut client = EwsClient::connect(
                        &ews_plan.route,
                        &ews_plan.endpoint,
                        &ews_plan.user,
                        &ews_plan.password,
                    )
                    .await
                    .map_err(map_ews_error)?;
                    client
                        .delete_folder(
                            root_remote_name,
                            plan.strategy == DeleteFolderStrategy::Permanent,
                        )
                        .await
                        .map_err(map_ews_error)
                }
                .await;
                if let Err(error) = deleted {
                    self.record_folder_failure(
                        DiagnosticBackend::Exchange,
                        FolderOperation::Delete,
                        error.code,
                        None,
                    );
                    return Err(error);
                }
                let outcome = self
                    .accounts()?
                    .commit_deleted_remote_folder_subtree(&plan, 0)?;
                self.sync.notify_folders_changed(
                    &plan.account_id,
                    plan.strategy == DeleteFolderStrategy::MoveToTrash,
                );
                self.bodies.notify_offline(&plan.account_id);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(outcome)
            }
            MailBackend::Graph => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, graph_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_delete(folder_id, strategy)?;
                    let graph_plan = service
                        .graph_plan(&plan.account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, graph_plan)
                };
                let root_remote_name = plan
                    .subtree
                    .iter()
                    .find(|node| node.id == plan.folder_id)
                    .map(|node| node.remote_name.as_str())
                    .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
                let client = GraphClient::from_plan(&graph_plan);
                let moved_messages = if plan.strategy == DeleteFolderStrategy::MoveToTrash {
                    let trash_remote = plan
                        .trash_remote_name
                        .as_deref()
                        .ok_or_else(|| AppError::new(ErrorCode::FolderUnavailable))?;
                    match client
                        .delete_folder_tree_to_trash(root_remote_name, trash_remote)
                        .await
                        .map_err(map_graph_error)
                    {
                        Ok(moved) => moved,
                        Err(error) => {
                            self.record_folder_failure(
                                DiagnosticBackend::Graph,
                                FolderOperation::Delete,
                                error.code,
                                None,
                            );
                            return Err(error);
                        }
                    }
                } else {
                    if let Err(error) = client
                        .delete_folder_permanent(root_remote_name)
                        .await
                        .map_err(map_graph_error)
                    {
                        self.record_folder_failure(
                            DiagnosticBackend::Graph,
                            FolderOperation::Delete,
                            error.code,
                            None,
                        );
                        return Err(error);
                    }
                    0
                };
                let outcome = self
                    .accounts()?
                    .commit_deleted_remote_folder_subtree(&plan, moved_messages)?;
                self.sync
                    .notify_folders_changed(&plan.account_id, moved_messages > 0);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(outcome)
            }
            MailBackend::Pop3 | MailBackend::Local => Err(AppError::new(ErrorCode::Unsupported)),
        }
    }

    /// Permanently empties a Trash or Junk folder (local container Trash, POP3
    /// local Trash, or IMAP/EWS remote Trash/Junk).
    pub async fn empty_folder(&self, folder_id: &str) -> Result<FolderEmptyOutcome, AppError> {
        let location = self.accounts()?.folder_location(folder_id)?;
        if location.origin == FolderOrigin::Local {
            let (account_id, outcome) = self.accounts()?.empty_local_folder(folder_id)?;
            self.sync.notify_folder_data_changed(&account_id, folder_id);
            self.emit_folder_mail_state(&account_id);
            return Ok(outcome);
        }
        match location.backend {
            MailBackend::ImapSmtp => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, sync_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_empty(folder_id)?;
                    let sync_plan = service
                        .sync_plan(&plan.account_id)
                        .map_err(map_plan_error)?;
                    (plan, sync_plan)
                };
                let server_deleted =
                    match imap_empty_folder(&sync_plan.route, &sync_plan.login, &plan.remote_name)
                        .await
                    {
                        Ok(deleted) => deleted,
                        Err((error, command)) => {
                            self.record_folder_failure(
                                DiagnosticBackend::Imap,
                                FolderOperation::Empty,
                                error.code,
                                command,
                            );
                            return Err(error);
                        }
                    };
                let outcome = self
                    .accounts()?
                    .commit_emptied_remote_folder(&plan, server_deleted)?;
                self.sync
                    .notify_folder_data_changed(&plan.account_id, folder_id);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(outcome)
            }
            MailBackend::Ews => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, ews_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_empty(folder_id)?;
                    let ews_plan = service
                        .ews_plan(&plan.account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, ews_plan)
                };
                let emptied = async {
                    let mut client = EwsClient::connect(
                        &ews_plan.route,
                        &ews_plan.endpoint,
                        &ews_plan.user,
                        &ews_plan.password,
                    )
                    .await
                    .map_err(map_ews_error)?;
                    client
                        .empty_folder(&plan.remote_name)
                        .await
                        .map_err(map_ews_error)
                }
                .await;
                if let Err(error) = emptied {
                    self.record_folder_failure(
                        DiagnosticBackend::Exchange,
                        FolderOperation::Empty,
                        error.code,
                        None,
                    );
                    return Err(error);
                }
                let outcome = self.accounts()?.commit_emptied_remote_folder(&plan, 0)?;
                self.sync
                    .notify_folder_data_changed(&plan.account_id, folder_id);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(outcome)
            }
            MailBackend::Graph => {
                let write_lock = self.sync.account_write_lock(&location.account_id);
                let _guard = write_lock.lock().await;
                let (plan, graph_plan) = {
                    let service = self.accounts()?;
                    let plan = service.prepare_remote_folder_empty(folder_id)?;
                    let graph_plan = service
                        .graph_plan(&plan.account_id)
                        .map_err(map_plan_error)?
                        .ok_or_else(|| AppError::new(ErrorCode::Unsupported))?;
                    (plan, graph_plan)
                };
                let client = GraphClient::from_plan(&graph_plan);
                let deleted = match client
                    .empty_folder(&plan.remote_name)
                    .await
                    .map_err(map_graph_error)
                {
                    Ok(deleted) => deleted,
                    Err(error) => {
                        self.record_folder_failure(
                            DiagnosticBackend::Graph,
                            FolderOperation::Empty,
                            error.code,
                            None,
                        );
                        return Err(error);
                    }
                };
                let outcome = self
                    .accounts()?
                    .commit_emptied_remote_folder(&plan, deleted)?;
                self.sync
                    .notify_folder_data_changed(&plan.account_id, folder_id);
                self.emit_folder_mail_state(&plan.account_id);
                Ok(outcome)
            }
            MailBackend::Pop3 | MailBackend::Local => Err(AppError::new(ErrorCode::Unsupported)),
        }
    }

    /// Returns the account's special-folder role mappings (manual overrides and
    /// server-detected defaults). Works completely offline.
    pub fn folder_role_overrides(&self, account_id: &str) -> Result<AccountFolderRoles, AppError> {
        self.accounts()?.folder_role_overrides(account_id)
    }

    /// Sets or clears (`folder_id = None`) one special-folder role override on
    /// an account and immediately recomputes effective folder roles offline.
    pub fn set_folder_role_override(
        &self,
        account_id: &str,
        role: FolderRole,
        folder_id: Option<&str>,
    ) -> Result<AccountFolderRoles, AppError> {
        let role_key = |r: FolderRole| -> Option<&'static str> {
            match r {
                FolderRole::Sent => Some("sent"),
                FolderRole::Drafts => Some("drafts"),
                FolderRole::Archive => Some("archive"),
                FolderRole::Junk => Some("junk"),
                FolderRole::Trash => Some("trash"),
                _ => None,
            }
        };
        let (updated, evicted_roles) = {
            let mut accounts = self.accounts()?;
            let before = accounts.folder_role_overrides(account_id).ok();
            let updated = accounts.set_folder_role_override(account_id, role, folder_id)?;
            let mut evicted = Vec::new();
            if let Some(prev) = before {
                for entry in &prev.roles {
                    if entry.role != role
                        && entry.override_folder_id.is_some()
                        && updated
                            .roles
                            .iter()
                            .find(|next| next.role == entry.role)
                            .is_some_and(|next| next.override_folder_id.is_none())
                        && let Some(evicted_str) = role_key(entry.role)
                    {
                        evicted.push(evicted_str);
                    }
                }
            }
            (updated, evicted)
        };
        if let Some(role_str) = role_key(role) {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::FOLDER_ROLE_OVERRIDE,
                &format!("{account_id}:{role_str}"),
                folder_id.is_none(),
            );
        }
        for evicted_str in evicted_roles {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::FOLDER_ROLE_OVERRIDE,
                &format!("{account_id}:{evicted_str}"),
                true,
            );
        }
        self.sync.notify_folders_changed(account_id, false);
        self.emit_folder_mail_state(account_id);
        Ok(updated)
    }

    /// Updates local sidebar preferences (pinning, optional alias, hiding,
    /// background-sync pause, keep-offline) for one folder. Works offline
    /// immediately; when background sync is resumed on a remote folder, wakes
    /// the account worker, and keep-offline changes wake the offline queue.
    pub fn set_folder_preferences(
        &self,
        patch: &FolderPreferencePatch,
    ) -> Result<Folder, AppError> {
        let synced_field_touched = patch.pinned.is_some()
            || patch.pinned_alias.is_some()
            || patch.hidden.is_some()
            || patch.sync_paused.is_some();
        let (folder, resumed_sync, compacted_accounts, dirty_remote_folders) = {
            let mut accounts = self.accounts()?;
            let before_prefs: std::collections::HashSet<(String, String)> = if synced_field_touched
            {
                accounts
                    .storage()
                    .export_synced_folder_prefs()?
                    .into_iter()
                    .map(|p| (p.account_id, p.remote_name))
                    .collect()
            } else {
                std::collections::HashSet::new()
            };
            let (folder, resumed_sync, compacted_accounts) =
                accounts.set_folder_preferences(patch)?;
            let mut dirty = Vec::new();
            if synced_field_touched {
                let after_prefs: std::collections::HashSet<(String, String)> = accounts
                    .storage()
                    .export_synced_folder_prefs()?
                    .into_iter()
                    .map(|p| (p.account_id, p.remote_name))
                    .collect();
                for (acct, remote) in before_prefs.difference(&after_prefs) {
                    dirty.push((acct.clone(), remote.clone(), true));
                }
                if let Some((acct, remote)) = accounts.storage().remote_folder_by_id(&folder.id)? {
                    let still_present = after_prefs.contains(&(acct.clone(), remote.clone()));
                    if still_present {
                        dirty.push((acct, remote, false));
                    }
                }
                for (acct, remote) in after_prefs.difference(&before_prefs) {
                    if !dirty.iter().any(|(a, r, d)| a == acct && r == remote && !d) {
                        dirty.push((acct.clone(), remote.clone(), false));
                    }
                }
                if patch.pinned == Some(false) {
                    // Unpinning compacts pinned_position on remaining pinned folders.
                    for (acct, remote) in &after_prefs {
                        if !dirty.iter().any(|(a, r, _)| a == acct && r == remote) {
                            dirty.push((acct.clone(), remote.clone(), false));
                        }
                    }
                }
            }
            (folder, resumed_sync, compacted_accounts, dirty)
        };
        for (acct, remote, deleted) in dirty_remote_folders {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::FOLDER_PREF,
                &format!("{acct}\n{remote}"),
                deleted,
            );
        }
        self.sync.notify_folders_changed(&folder.account_id, false);
        for account_id in compacted_accounts {
            if account_id != folder.account_id {
                self.sync.notify_folders_changed(&account_id, false);
            }
        }
        if resumed_sync {
            self.sync.refresh(&folder.account_id);
        }
        if patch.keep_offline.is_some() || patch.sync_paused.is_some() {
            self.bodies.notify_offline(&folder.account_id);
        }
        Ok(folder)
    }

    /// Estimated download size and disk headroom for one folder's offline
    /// download, plus whether its remote history has been backfilled.
    pub fn folder_offline_estimate(
        &self,
        folder_id: &str,
    ) -> Result<FolderOfflineEstimate, AppError> {
        self.read_accounts()?.offline_estimate(folder_id)
    }

    /// Offline cache usage across folders for the settings storage section.
    pub fn folder_offline_storage(&self) -> Result<OfflineStorageSummary, AppError> {
        self.read_accounts()?.offline_storage_summary()
    }

    /// Current per-folder offline download status for the sidebar.
    pub async fn folder_offline_statuses(&self) -> Result<Vec<FolderOfflineStatus>, AppError> {
        self.bodies.offline_statuses().await
    }

    /// Starts a one-shot offline download of the folder's currently known
    /// messages without changing the folder's `keep_offline` switch.
    pub async fn start_folder_offline_download(
        &self,
        folder_id: &str,
    ) -> Result<FolderOfflineEstimate, AppError> {
        let service = self.service.clone();
        let folder = folder_id.to_owned();
        let estimate = tokio::task::spawn_blocking(move || {
            let service = crate::accounts::lock_service(&service);
            service.offline_estimate(&folder)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        self.bodies
            .request_offline_download(&estimate.account_id, folder_id);
        Ok(estimate)
    }

    /// Immediately wakes a paused or idle offline download worker for `account_id`,
    /// clearing per-message session quarantines and resetting retry backoff.
    pub async fn retry_account_offline(
        &self,
        account_id: &str,
    ) -> Result<Vec<FolderOfflineStatus>, AppError> {
        let _ = self.accounts()?.get(account_id)?;
        self.bodies.retry_offline(account_id, true);
        self.bodies.offline_statuses().await
    }

    /// Clears one folder's offline cache (also turning off `keep_offline` so
    /// it is not immediately downloaded again).
    pub async fn clear_folder_offline_cache(&self, folder_id: &str) -> Result<Folder, AppError> {
        let folder = self.bodies.clear_folder_offline_cache(folder_id).await?;
        self.sync.notify_folders_changed(&folder.account_id, false);
        Ok(folder)
    }

    /// Clears all cached remote bodies (`'pinned'` and `'cache'`), turns off `keep_offline` everywhere,
    /// and resets active per-account offline window overrides back to `None`.
    pub async fn clear_all_offline_cache(&self) -> Result<OfflineStorageSummary, AppError> {
        let accounts: Vec<String> = self.accounts()?.list()?.into_iter().map(|a| a.id).collect();
        let (summary, reset_account_ids) = self.bodies.clear_all_offline_cache().await?;
        for account_id in accounts {
            self.sync.notify_folders_changed(&account_id, false);
        }
        for account_id in reset_account_ids {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::ACCOUNT_OFFLINE,
                &account_id,
                false,
            );
        }
        Ok(summary)
    }

    /// Reorders pinned folders while preserving positions of any pinned folders
    /// outside the caller's visible scope (such as another profile).
    pub fn reorder_pinned_folders(&self, folder_ids: &[String]) -> Result<(), AppError> {
        let (affected, dirty_folders) = {
            let mut accounts = self.accounts()?;
            let affected = accounts.reorder_pinned_folders(folder_ids)?;
            let mut dirty = Vec::new();
            for fid in folder_ids {
                if let Some((acct, remote)) = accounts.storage().remote_folder_by_id(fid)? {
                    dirty.push((acct, remote));
                }
            }
            (affected, dirty)
        };
        for (acct, remote) in dirty_folders {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::FOLDER_PREF,
                &format!("{acct}\n{remote}"),
                false,
            );
        }
        for account_id in affected {
            self.sync.notify_folders_changed(&account_id, false);
        }
        Ok(())
    }

    /// Reorders sibling folders under `parent_id` (`None` = top level) in the
    /// sidebar without changing server paths.
    pub fn reorder_folders(
        &self,
        account_id: &str,
        parent_id: Option<&str>,
        folder_ids: &[String],
    ) -> Result<(), AppError> {
        let dirty_folders = {
            let mut accounts = self.accounts()?;
            accounts.reorder_folders(account_id, parent_id, folder_ids)?;
            let mut dirty = Vec::new();
            for fid in folder_ids {
                if let Some((acct, remote)) = accounts.storage().remote_folder_by_id(fid)? {
                    dirty.push((acct, remote));
                }
            }
            dirty
        };
        for (acct, remote) in dirty_folders {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::FOLDER_PREF,
                &format!("{acct}\n{remote}"),
                false,
            );
        }
        self.sync.notify_folders_changed(account_id, false);
        Ok(())
    }

    /// Clears custom local folder ordering for an account (or one parent folder).
    pub fn reset_folder_order(
        &self,
        account_id: &str,
        parent_id: Option<&str>,
    ) -> Result<(), AppError> {
        let dirty_folders = {
            let mut accounts = self.accounts()?;
            let before: std::collections::HashSet<(String, String)> = accounts
                .storage()
                .export_synced_folder_prefs()?
                .into_iter()
                .filter(|p| p.account_id == account_id)
                .map(|p| (p.account_id, p.remote_name))
                .collect();
            accounts.reset_folder_order(account_id, parent_id)?;
            let after: std::collections::HashSet<(String, String)> = accounts
                .storage()
                .export_synced_folder_prefs()?
                .into_iter()
                .filter(|p| p.account_id == account_id)
                .map(|p| (p.account_id, p.remote_name))
                .collect();
            let mut dirty = Vec::new();
            for (acct, remote) in before.difference(&after) {
                dirty.push((acct.clone(), remote.clone(), true));
            }
            for (acct, remote) in &after {
                dirty.push((acct.clone(), remote.clone(), false));
            }
            dirty
        };
        for (acct, remote, deleted) in dirty_folders {
            self.notify_e2ee_dirty(
                crate::e2ee_sync::model::record_kinds::FOLDER_PREF,
                &format!("{acct}\n{remote}"),
                deleted,
            );
        }
        self.sync.notify_folders_changed(account_id, false);
        Ok(())
    }

    fn emit_folder_mail_state(&self, account_id: &str) {
        self.events
            .emit(&CoreEvent::MailStateChanged(MailStateChanged {
                account_ids: vec![account_id.to_owned()],
                email_ids: Vec::new(),
                source: MailChangeSource::User,
                kind: MailStateChangeKind::Flags,
                changed_count: 1,
                undo_token: None,
            }));
    }

    fn record_folder_failure(
        &self,
        backend: DiagnosticBackend,
        operation: FolderOperation,
        code: ErrorCode,
        command: Option<String>,
    ) {
        if let Some(sink) = self.events.diagnostics() {
            sink(DiagnosticEvent::FolderOperationFailure {
                backend,
                operation,
                code,
                command,
            });
        }
    }
}

type ImapFolderError = (AppError, Option<String>);

fn finish_imap_outcome<T>(
    session: &mut imap::Session,
    outcome: Result<T, AppError>,
) -> Result<T, ImapFolderError> {
    outcome.map_err(|error| {
        let command = session
            .take_rejected_command()
            .or_else(|| session.take_failed_command());
        (error, command)
    })
}

async fn imap_create_folder(
    route: &crate::net::NetRoute,
    login: &imap::ImapLogin,
    plan: &crate::storage::folders::RemoteFolderCreatePlan,
) -> Result<(String, Option<String>), ImapFolderError> {
    let mut session = imap::open_session(route, login)
        .await
        .map_err(|err| (map_imap_error(err), None))?;
    let outcome = imap_create_on_session(&mut session, plan).await;
    let outcome = finish_imap_outcome(&mut session, outcome);
    let _ = session.logout().await;
    outcome
}

async fn imap_create_on_session(
    session: &mut imap::Session,
    plan: &crate::storage::folders::RemoteFolderCreatePlan,
) -> Result<(String, Option<String>), AppError> {
    let mut delimiter = plan.delimiter.clone();
    if delimiter.is_none() && plan.parent_remote_name.is_none() {
        delimiter = session
            .hierarchy_delimiter()
            .await
            .map_err(map_imap_error)?;
        validate_folder_segment_name(&plan.display_name, delimiter.as_deref())?;
    }
    let encoded_segment = utf7::encode(&plan.display_name);
    let mut remote_name = match (&plan.parent_remote_name, delimiter.as_deref()) {
        (Some(parent), Some(d)) if !d.is_empty() => format!("{parent}{d}{encoded_segment}"),
        (Some(_), _) => return Err(AppError::new(ErrorCode::Unsupported)),
        (None, _) => encoded_segment.clone(),
    };
    match session.create_mailbox(&remote_name).await {
        Ok(()) => {}
        Err(ImapError::Rejected)
            if plan.parent_remote_name.is_none()
                && plan.all_remote_under_inbox_prefix
                && delimiter.as_deref().is_some_and(|d| !d.is_empty()) =>
        {
            let d = delimiter.as_deref().unwrap_or_default();
            let prefixed = format!("INBOX{d}{encoded_segment}");
            session
                .create_mailbox(&prefixed)
                .await
                .map_err(map_imap_error)?;
            remote_name = prefixed;
        }
        Err(err) => return Err(map_imap_error(err)),
    }
    // Best-effort subscription; many modern servers ignore or auto-subscribe.
    session.subscribe_mailbox(&remote_name).await;
    Ok((remote_name, delimiter))
}

async fn imap_rename_folder(
    route: &crate::net::NetRoute,
    login: &imap::ImapLogin,
    plan: &crate::storage::folders::RemoteFolderRenamePlan,
) -> Result<Option<u32>, ImapFolderError> {
    let mut session = imap::open_session(route, login)
        .await
        .map_err(|err| (map_imap_error(err), None))?;
    let outcome = imap_rename_on_session(&mut session, plan).await;
    let outcome = finish_imap_outcome(&mut session, outcome);
    let _ = session.logout().await;
    outcome
}

async fn imap_rename_on_session(
    session: &mut imap::Session,
    plan: &crate::storage::folders::RemoteFolderRenamePlan,
) -> Result<Option<u32>, AppError> {
    session
        .rename_mailbox(&plan.current_remote_name, &plan.new_remote_name)
        .await
        .map_err(map_imap_error)?;
    session.unsubscribe_mailbox(&plan.current_remote_name).await;
    session.subscribe_mailbox(&plan.new_remote_name).await;
    if plan.selectable {
        match session.status(&plan.new_remote_name).await {
            Ok(status) => Ok(status.uid_validity),
            Err(ImapError::Rejected | ImapError::Mailbox(_)) => Ok(None),
            Err(err) => Err(map_imap_error(err)),
        }
    } else {
        Ok(None)
    }
}

async fn imap_delete_folder_subtree(
    route: &crate::net::NetRoute,
    login: &imap::ImapLogin,
    plan: &crate::storage::folders::RemoteFolderDeletePlan,
) -> Result<u32, ImapFolderError> {
    let compat = providers::for_imap_host(&login.host);
    let mut session = imap::open_session(route, login)
        .await
        .map_err(|err| (map_imap_error(err), None))?;
    let outcome = imap_delete_subtree_on_session(&mut session, compat, plan).await;
    let outcome = finish_imap_outcome(&mut session, outcome);
    let _ = session.logout().await;
    outcome
}

async fn imap_delete_subtree_on_session(
    session: &mut imap::Session,
    compat: &dyn crate::mail::compatibility::ProviderCompatibility,
    plan: &crate::storage::folders::RemoteFolderDeletePlan,
) -> Result<u32, AppError> {
    let mut moved_messages = 0u32;
    for node in &plan.subtree {
        if plan.strategy == DeleteFolderStrategy::MoveToTrash
            && node.selectable
            && !compat.folder_delete_preserves_messages()
            && let Some(trash) = plan.trash_remote_name.as_deref()
        {
            let has_move = session.supports("MOVE");
            let has_uidplus = session.supports("UIDPLUS");
            if !has_move && !has_uidplus {
                return Err(AppError::new(ErrorCode::Unsupported));
            }
            let mailbox = session
                .select(&node.remote_name)
                .await
                .map_err(map_imap_error)?;
            if !mailbox.read_only {
                let uids = session
                    .search_all_uids(&mailbox)
                    .await
                    .map_err(map_imap_error)?;
                for chunk in imap::uid_chunks(&uids) {
                    if has_move {
                        session
                            .uid_move(chunk, trash)
                            .await
                            .map_err(map_imap_error)?;
                    } else {
                        session
                            .uid_copy(chunk, trash)
                            .await
                            .map_err(map_imap_error)?;
                        session.mark_deleted(chunk).await.map_err(map_imap_error)?;
                        session.uid_expunge(chunk).await.map_err(map_imap_error)?;
                    }
                }
                moved_messages = moved_messages.saturating_add(uids.len() as u32);
            }
            session.deselect_mailbox().await.map_err(map_imap_error)?;
        }

        match session.delete_mailbox(&node.remote_name).await {
            Ok(()) => {}
            Err(ImapError::Rejected)
                if plan.strategy == DeleteFolderStrategy::Permanent
                    && node.selectable
                    && session.supports("UIDPLUS") =>
            {
                // Some IMAP servers refuse DELETE on a non-empty mailbox;
                // purge via UIDPLUS and retry DELETE once.
                let mailbox = session
                    .select(&node.remote_name)
                    .await
                    .map_err(map_imap_error)?;
                if !mailbox.read_only {
                    let uids = session
                        .search_all_uids(&mailbox)
                        .await
                        .map_err(map_imap_error)?;
                    for chunk in imap::uid_chunks(&uids) {
                        session.mark_deleted(chunk).await.map_err(map_imap_error)?;
                        session.uid_expunge(chunk).await.map_err(map_imap_error)?;
                    }
                }
                session.deselect_mailbox().await.map_err(map_imap_error)?;
                session
                    .delete_mailbox(&node.remote_name)
                    .await
                    .map_err(map_imap_error)?;
            }
            Err(err) => return Err(map_imap_error(err)),
        }
        session.unsubscribe_mailbox(&node.remote_name).await;
    }
    Ok(moved_messages)
}

async fn imap_empty_folder(
    route: &crate::net::NetRoute,
    login: &imap::ImapLogin,
    remote_name: &str,
) -> Result<u32, ImapFolderError> {
    let mut session = imap::open_session(route, login)
        .await
        .map_err(|err| (map_imap_error(err), None))?;
    let outcome = imap_empty_on_session(&mut session, remote_name).await;
    let outcome = finish_imap_outcome(&mut session, outcome);
    let _ = session.logout().await;
    outcome
}

async fn imap_empty_on_session(
    session: &mut imap::Session,
    remote_name: &str,
) -> Result<u32, AppError> {
    // Never use bare EXPUNGE or CLOSE — require UIDPLUS so we only expunge
    // the exact UIDs returned by UID SEARCH ALL. The dedicated connection
    // logs out immediately afterwards (RFC 3501 LOGOUT never implicitly
    // expunges \Deleted messages), so no extra UNSELECT / EXAMINE is needed.
    if !session.supports("UIDPLUS") {
        return Err(AppError::new(ErrorCode::Unsupported));
    }
    let mailbox = session.select(remote_name).await.map_err(map_imap_error)?;
    if mailbox.read_only {
        return Err(AppError::new(ErrorCode::FolderUnavailable));
    }
    let uids = session
        .search_all_uids(&mailbox)
        .await
        .map_err(map_imap_error)?;
    for chunk in imap::uid_chunks(&uids) {
        session.mark_deleted(chunk).await.map_err(map_imap_error)?;
        session.uid_expunge(chunk).await.map_err(map_imap_error)?;
    }
    Ok(uids.len() as u32)
}

fn map_plan_error(error: PlanError) -> AppError {
    match error {
        PlanError::Account(err) => err,
        PlanError::CredentialUntrusted => AppError::new(ErrorCode::CredentialUntrusted),
        PlanError::CredentialMissing => AppError::new(ErrorCode::CredentialMissing),
    }
}

fn map_net_error(error: NetError) -> AppError {
    match error {
        NetError::Certificate(_) => AppError::new(ErrorCode::Certificate),
        NetError::Tls(_) => AppError::new(ErrorCode::Tls),
        NetError::Proxy(_) => AppError::new(ErrorCode::Proxy),
        NetError::Timeout => AppError::new(ErrorCode::Timeout),
        NetError::Connect(_) => AppError::new(ErrorCode::Network),
    }
}

fn map_imap_error(error: ImapError) -> AppError {
    match error {
        ImapError::Net(net) => map_net_error(net),
        ImapError::Timeout => AppError::new(ErrorCode::Timeout),
        ImapError::Authentication(_) => AppError::new(ErrorCode::Authentication),
        ImapError::SignInRequired | ImapError::OAuthRejected => {
            AppError::new(ErrorCode::SignInRequired)
        }
        ImapError::ServerBusy => AppError::new(ErrorCode::ServerBusy),
        ImapError::ProviderPolicy => AppError::new(ErrorCode::ProviderPolicy),
        ImapError::AlreadyExists => AppError::new(ErrorCode::FolderAlreadyExists),
        ImapError::Rejected => AppError::new(ErrorCode::FolderRejected),
        ImapError::Mailbox(_) => AppError::new(ErrorCode::FolderUnavailable),
        ImapError::Unsupported(_) => AppError::new(ErrorCode::Unsupported),
        ImapError::TooLarge | ImapError::Protocol(_) => AppError::new(ErrorCode::Protocol),
    }
}

fn map_ews_error(error: EwsError) -> AppError {
    match error {
        EwsError::Net(net) => map_net_error(net),
        EwsError::Timeout => AppError::new(ErrorCode::Timeout),
        EwsError::Authentication => AppError::new(ErrorCode::Authentication),
        EwsError::AuthUnsupported => AppError::new(ErrorCode::Unsupported),
        EwsError::NotFound => AppError::new(ErrorCode::FolderUnavailable),
        EwsError::Server { code } => match code.as_str() {
            "ErrorFolderNotFound" => AppError::new(ErrorCode::FolderUnavailable),
            "ErrorFolderExists" => AppError::new(ErrorCode::FolderAlreadyExists),
            "ErrorDeleteDistinguishedFolder" => AppError::new(ErrorCode::Unsupported),
            _ => AppError::new(ErrorCode::FolderRejected),
        },
        EwsError::Protocol | EwsError::TooLarge | EwsError::DataMarkFailed | EwsError::Unknown => {
            AppError::new(ErrorCode::Protocol)
        }
    }
}

fn map_graph_error(error: GraphError) -> AppError {
    match error {
        GraphError::SignInRequired => AppError::new(ErrorCode::SignInRequired),
        GraphError::Authentication => AppError::new(ErrorCode::Authentication),
        GraphError::Forbidden => AppError::new(ErrorCode::ProviderPolicy),
        GraphError::NotFound => AppError::new(ErrorCode::FolderUnavailable),
        GraphError::FolderAlreadyExists => AppError::new(ErrorCode::FolderAlreadyExists),
        GraphError::FolderRejected => AppError::new(ErrorCode::FolderRejected),
        GraphError::Proxy => AppError::new(ErrorCode::Proxy),
        GraphError::Timeout => AppError::new(ErrorCode::Timeout),
        GraphError::RateLimited | GraphError::Server(_) | GraphError::Network => {
            AppError::new(ErrorCode::Network)
        }
        GraphError::BadRequest
        | GraphError::InvalidRecipient
        | GraphError::TooLarge
        | GraphError::SyncStateInvalid
        | GraphError::DataMarkFailed
        | GraphError::Unknown
        | GraphError::Protocol => AppError::new(ErrorCode::Protocol),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::folders::{
        RemoteFolderCreatePlan, RemoteFolderDeleteNode, RemoteFolderDeletePlan,
    };

    #[tokio::test]
    async fn imap_create_retries_with_inbox_personal_prefix_when_top_level_rejected() {
        let (mut session, server) = imap::test_scripted_session(
            "IMAP4rev1",
            vec![
                (
                    "CREATE \"Receipts\"".into(),
                    "{tag} NO Invalid mailbox name\r\n".into(),
                ),
                ("CREATE \"INBOX.Receipts\"".into(), "{tag} OK\r\n".into()),
                ("SUBSCRIBE \"INBOX.Receipts\"".into(), "{tag} OK\r\n".into()),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let plan = RemoteFolderCreatePlan {
            account_id: "acc-1".into(),
            mailbox_source_id: "src-1".into(),
            backend: MailBackend::ImapSmtp,
            display_name: "Receipts".into(),
            parent_id: None,
            parent_remote_name: None,
            delimiter: Some(".".into()),
            all_remote_under_inbox_prefix: true,
        };
        let (remote, delim) = imap_create_on_session(&mut session, &plan).await.unwrap();
        assert_eq!(remote, "INBOX.Receipts");
        assert_eq!(delim.as_deref(), Some("."));
        let _ = session.logout().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn imap_delete_move_to_trash_rescues_all_server_uids_before_delete() {
        let (mut session, server) = imap::test_scripted_session(
            "IMAP4rev1 MOVE UIDPLUS UNSELECT",
            vec![
                (
                    "SELECT \"Work/Old\"".into(),
                    "* 3 EXISTS\r\n* OK [UIDVALIDITY 9]\r\n{tag} OK [READ-WRITE]\r\n".into(),
                ),
                (
                    "UID SEARCH ALL".into(),
                    "* SEARCH 101 205 999\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID MOVE 101,205,999 \"Trash\"".into(),
                    "{tag} OK [COPYUID 5 101,205,999 1:3]\r\n".into(),
                ),
                ("UNSELECT".into(), "{tag} OK\r\n".into()),
                ("DELETE \"Work/Old\"".into(), "{tag} OK\r\n".into()),
                ("UNSUBSCRIBE \"Work/Old\"".into(), "{tag} OK\r\n".into()),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let plan = RemoteFolderDeletePlan {
            account_id: "acc-1".into(),
            mailbox_source_id: "src-1".into(),
            backend: MailBackend::ImapSmtp,
            folder_id: "f-old".into(),
            strategy: DeleteFolderStrategy::MoveToTrash,
            subtree: vec![RemoteFolderDeleteNode {
                id: "f-old".into(),
                remote_name: "Work/Old".into(),
                selectable: true,
                depth: 0,
            }],
            trash_folder_id: Some("f-trash".into()),
            trash_remote_name: Some("Trash".into()),
            imap_host: Some("imap.example.com".into()),
        };
        let moved = imap_delete_subtree_on_session(
            &mut session,
            providers::for_imap_host("imap.example.com"),
            &plan,
        )
        .await
        .unwrap();
        assert_eq!(moved, 3);
        let _ = session.logout().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn gmail_delete_removes_label_directly_without_trashing_messages() {
        let (mut session, server) = imap::test_scripted_session(
            "IMAP4rev1 MOVE UIDPLUS UNSELECT",
            vec![
                ("DELETE \"Receipts\"".into(), "{tag} OK\r\n".into()),
                ("UNSUBSCRIBE \"Receipts\"".into(), "{tag} OK\r\n".into()),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let plan = RemoteFolderDeletePlan {
            account_id: "acc-gmail".into(),
            mailbox_source_id: "src-gmail".into(),
            backend: MailBackend::ImapSmtp,
            folder_id: "f-rec".into(),
            strategy: DeleteFolderStrategy::MoveToTrash,
            subtree: vec![RemoteFolderDeleteNode {
                id: "f-rec".into(),
                remote_name: "Receipts".into(),
                selectable: true,
                depth: 0,
            }],
            trash_folder_id: Some("f-trash".into()),
            trash_remote_name: Some("[Gmail]/Trash".into()),
            imap_host: Some("imap.gmail.com".into()),
        };
        let moved = imap_delete_subtree_on_session(
            &mut session,
            providers::for_imap_host("imap.gmail.com"),
            &plan,
        )
        .await
        .unwrap();
        assert_eq!(moved, 0);
        let _ = session.logout().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn imap_empty_requires_uidplus_and_expunges_only_searched_uids() {
        let (mut no_uidplus, server1) = imap::test_scripted_session(
            "IMAP4rev1",
            vec![("LOGOUT".into(), "{tag} OK\r\n".into())],
        )
        .await;
        let err = imap_empty_on_session(&mut no_uidplus, "Trash")
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Unsupported);
        let _ = no_uidplus.logout().await;
        server1.await.unwrap();

        let (mut with_uidplus, server2) = imap::test_scripted_session(
            "IMAP4rev1 UIDPLUS UNSELECT",
            vec![
                (
                    "SELECT \"Trash\"".into(),
                    "* 2 EXISTS\r\n* OK [UIDVALIDITY 4]\r\n{tag} OK [READ-WRITE]\r\n".into(),
                ),
                (
                    "UID SEARCH ALL".into(),
                    "* SEARCH 10 11\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID STORE 10:11 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                ("UID EXPUNGE 10:11".into(), "{tag} OK\r\n".into()),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let deleted = imap_empty_on_session(&mut with_uidplus, "Trash")
            .await
            .unwrap();
        assert_eq!(deleted, 2);
        let _ = with_uidplus.logout().await;
        server2.await.unwrap();
    }

    #[tokio::test]
    async fn imap_empty_recovers_from_ignored_compound_sets_and_negative_expunge() {
        let (mut session, server) = imap::test_scripted_session(
            "IMAP4rev1 UIDPLUS",
            vec![
                (
                    "SELECT \"Deleted Messages\"".into(),
                    "* 3 EXISTS\r\n* OK [UIDVALIDITY 8]\r\n{tag} OK [READ-WRITE]\r\n".into(),
                ),
                (
                    "UID SEARCH ALL".into(),
                    "* SEARCH 10 12 13\r\n{tag} OK\r\n".into(),
                ),
                // Server silently ignores comma sets on STORE and EXPUNGE.
                (
                    "UID STORE 10,12:13 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                ("UID EXPUNGE 10,12:13".into(), "{tag} OK\r\n".into()),
                (
                    "UID SEARCH UID 10".into(),
                    "* SEARCH 10\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID SEARCH UID 12:13".into(),
                    "* SEARCH 12 13\r\n{tag} OK\r\n".into(),
                ),
                // Adaptive replay: single UID 10 succeeds, contiguous range 12:13 emits
                // a negative sequence number so client finishes 12 and 13 individually.
                (
                    "UID STORE 10 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                (
                    "UID EXPUNGE 10".into(),
                    "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID STORE 12:13 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                (
                    "UID EXPUNGE 12:13".into(),
                    "* -1 EXPUNGE\r\n{tag} OK UID EXPUNGE Done\r\n".into(),
                ),
                (
                    "UID STORE 12 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                (
                    "UID EXPUNGE 12".into(),
                    "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID STORE 13 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                (
                    "UID EXPUNGE 13".into(),
                    "* 1 EXPUNGE\r\n{tag} OK\r\n".into(),
                ),
                // No redundant UNSELECT or EXAMINE "INBOX" before LOGOUT.
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let deleted = imap_empty_on_session(&mut session, "Deleted Messages")
            .await
            .unwrap();
        assert_eq!(deleted, 3);
        let _ = session.logout().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn finish_imap_outcome_captures_failed_command_without_raw_server_text() {
        let (mut session, server) = imap::test_scripted_session(
            "IMAP4rev1 UIDPLUS",
            vec![
                (
                    "SELECT \"Trash\"".into(),
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 4]\r\n{tag} OK [READ-WRITE]\r\n".into(),
                ),
                (
                    "UID SEARCH ALL".into(),
                    "* SEARCH 10\r\n{tag} OK\r\n".into(),
                ),
                (
                    "UID STORE 10 +FLAGS.SILENT (\\Deleted)".into(),
                    "{tag} OK\r\n".into(),
                ),
                (
                    "UID EXPUNGE 10".into(),
                    "{tag} NO secret-folder-error\r\n".into(),
                ),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        let outcome = imap_empty_on_session(&mut session, "Trash").await;
        let (err, command) = finish_imap_outcome(&mut session, outcome).unwrap_err();
        assert_eq!(err.code, ErrorCode::FolderRejected);
        assert_eq!(command.as_deref(), Some("UID EXPUNGE"));
        let _ = session.logout().await;
        server.await.unwrap();
    }

    #[tokio::test]
    async fn finish_imap_outcome_does_not_misattribute_ignored_subscribe_failure() {
        let (mut session, server) = imap::test_scripted_session(
            "IMAP4rev1 UIDPLUS",
            vec![
                (
                    "SUBSCRIBE \"Temp\"".into(),
                    "{tag} NO subscribe unsupported\r\n".into(),
                ),
                (
                    "SELECT \"Trash\"".into(),
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 4]\r\n{tag} OK [READ-ONLY]\r\n".into(),
                ),
                ("LOGOUT".into(), "{tag} OK\r\n".into()),
            ],
        )
        .await;
        // Best-effort SUBSCRIBE fails and is ignored; later read-only SELECT fails locally.
        session.subscribe_mailbox("Temp").await;
        let outcome = imap_empty_on_session(&mut session, "Trash").await;
        let (err, command) = finish_imap_outcome(&mut session, outcome).unwrap_err();
        assert_eq!(err.code, ErrorCode::FolderUnavailable);
        assert_eq!(command, None);
        let _ = session.logout().await;
        server.await.unwrap();
    }
}
