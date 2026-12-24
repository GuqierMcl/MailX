//! Background mirror of local drafts into the account's server Drafts folder
//! (docs/architecture/sending.md section 7).
//!
//! One task per core drains `draft_server_copies`. It never holds the store
//! lock across IMAP I/O, and every lock acquisition runs on a blocking thread
//! (like the send worker), so a slow store never stalls the async runtime. The
//! triggers from migration 0086 mark rows pending, so every host and tool sees
//! the same behaviour.
//!
//! The worker wakes on an explicit notification when a draft changes (with a
//! short debounce so a burst of edits uploads once) and otherwise falls back
//! to a slow poll. It only talks to IMAP while the user has turned the
//! `mail.mirrorDraftsToServer` switch on.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::accounts::AccountService;
use crate::accounts::draft_mirror::DraftMirrorPlan;
use crate::accounts::sync_plan::{PlanError, SyncPlan};
use crate::diagnostics::DiagnosticEvent;
use crate::error::{AppError, ErrorCode};
use crate::imap::{self, ImapError, SentCopySearch};
use crate::storage::draft_mirror::DraftMirrorJob;

/// Slow fallback poll for rows no notification announced (e.g. a trigger
/// written by another host sharing the database).
const FALLBACK_POLL: Duration = Duration::from_secs(60);
/// Coalesce a burst of edits into one upload.
const DEBOUNCE: Duration = Duration::from_millis(1200);
/// How long a draft locked by a send is skipped before looking again.
const LOCKED_RETRY: Duration = Duration::from_secs(5);
/// Drafts handled per pass so a burst cannot starve other work.
const BATCH: u32 = 8;
const MAX_BACKOFF_SECS: i64 = 5 * 60;
/// Transient failures stop retrying after this many attempts.
const MAX_ATTEMPTS: u32 = 8;
/// A brand-new IMAP account may not have synced its folders yet.
const WAITING_RETRY_SECS: i64 = 30;
/// Upper bound for one IMAP conversation (connect, append or delete).
const OP_TIMEOUT: Duration = Duration::from_secs(60);

/// Handle to the mirror task. `wake` is cheap to call from any thread that
/// changed a draft; `stop` asks the task to exit at its next wait point.
#[derive(Clone)]
pub(crate) struct DraftMirror {
    wake: Arc<Notify>,
    stop: Arc<Notify>,
    task: Arc<JoinHandle<()>>,
}

impl DraftMirror {
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn stop(&self) {
        self.stop.notify_one();
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.task.is_finished()
    }
}

/// Runs a short store operation on the blocking pool, mirroring the send
/// worker's `blocking` helper.
async fn with_service<T: Send + 'static>(
    service: &Arc<Mutex<AccountService>>,
    work: impl FnOnce(&mut AccountService) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let service = service.clone();
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        work(&mut service)
    })
    .await
    .map_err(|_| AppError::new(ErrorCode::Internal))?
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Why one mirror step failed. The string is stored as `last_error`.
enum MirrorFailure {
    Transient(&'static str),
    Permanent(&'static str),
}

impl MirrorFailure {
    fn code(&self) -> &'static str {
        match self {
            Self::Transient(code) | Self::Permanent(code) => code,
        }
    }

    fn is_permanent(&self) -> bool {
        matches!(self, Self::Permanent(_))
    }
}

impl From<ImapError> for MirrorFailure {
    fn from(error: ImapError) -> Self {
        match error {
            ImapError::Net(crate::net::NetError::Certificate(_)) => Self::Permanent("certificate"),
            ImapError::Net(crate::net::NetError::Tls(_)) => Self::Permanent("tlsVerification"),
            ImapError::Net(crate::net::NetError::Proxy(_)) => Self::Transient("proxy"),
            ImapError::Timeout | ImapError::Net(crate::net::NetError::Timeout) => {
                Self::Transient("timeout")
            }
            ImapError::Net(crate::net::NetError::Connect(_)) => Self::Transient("network"),
            ImapError::Authentication(_) | ImapError::SignInRequired => {
                Self::Permanent("authentication")
            }
            ImapError::OAuthRejected => Self::Transient("protocol"),
            ImapError::ServerBusy => Self::Transient("serverBusy"),
            ImapError::Rejected | ImapError::AlreadyExists | ImapError::ProviderPolicy => {
                Self::Permanent("serverRejected")
            }
            ImapError::Unsupported(_) => Self::Permanent("protocol"),
            ImapError::TooLarge => Self::Permanent("messageTooLarge"),
            ImapError::Mailbox(_) => Self::Permanent("folderUnavailable"),
            // An interrupted response is retried; the write is idempotent
            // because the exact Message-ID is searched before appending again.
            ImapError::Protocol(_) => Self::Transient("protocol"),
        }
    }
}

fn plan_error(error: PlanError) -> AppError {
    match error {
        PlanError::CredentialMissing => AppError::new(ErrorCode::SecretMissing),
        PlanError::CredentialUntrusted => AppError::new(ErrorCode::CredentialUntrusted),
        PlanError::Account(app) => app,
    }
}

/// Starts the mirror task. The returned handle wakes it when a draft changes
/// and stops it gracefully when the last core drops.
pub(crate) fn spawn(
    service: &Arc<Mutex<AccountService>>,
    runtime: &tokio::runtime::Handle,
    enabled: Arc<AtomicBool>,
) -> DraftMirror {
    let weak = Arc::downgrade(service);
    let wake = Arc::new(Notify::new());
    let stop = Arc::new(Notify::new());
    let wake_task = wake.clone();
    let stop_task = stop.clone();
    let task = runtime.spawn(async move {
        let mut locked_until: HashMap<String, Instant> = HashMap::new();
        loop {
            let wait = if locked_until.is_empty() {
                FALLBACK_POLL
            } else {
                LOCKED_RETRY.min(FALLBACK_POLL)
            };
            // While the opt-in switch is off the task only waits for a wake-up
            // (the switch turning on, or a draft change); no idle polling.
            let run = if enabled.load(Ordering::Relaxed) {
                tokio::select! {
                    _ = stop_task.notified() => false,
                    _ = wake_task.notified() => {
                        // Debounce: wait for a burst of edits to settle first.
                        tokio::select! {
                            _ = stop_task.notified() => return,
                            _ = tokio::time::sleep(DEBOUNCE) => {}
                        }
                        true
                    }
                    _ = tokio::time::sleep(wait) => true,
                }
            } else {
                tokio::select! {
                    _ = stop_task.notified() => false,
                    _ = wake_task.notified() => true,
                }
            };
            if !run {
                break;
            }
            let Some(service) = weak.upgrade() else {
                break;
            };
            if !enabled.load(Ordering::Relaxed) {
                continue;
            }
            locked_until.retain(|_, until| *until > Instant::now());
            loop {
                match mirror_pass(&service, &mut locked_until).await {
                    Ok(true) => continue,
                    Ok(false) => break,
                    Err(error) => {
                        emit_failure(&service, error.code).await;
                        break;
                    }
                }
            }
        }
    });
    DraftMirror {
        wake,
        stop,
        task: Arc::new(task),
    }
}

/// Processes one batch of due rows. Returns whether any row was handled, so
/// the caller can loop immediately while work remains.
async fn mirror_pass(
    service: &Arc<Mutex<AccountService>>,
    locked_until: &mut HashMap<String, Instant>,
) -> Result<bool, AppError> {
    let now = stamp(Utc::now());
    let jobs = with_service(service, move |accounts| {
        accounts.draft_mirror_due(&now, BATCH)
    })
    .await?;
    let mut handled = false;
    for job in jobs {
        if locked_until
            .get(&job.draft_id)
            .is_some_and(|until| *until > Instant::now())
        {
            continue;
        }
        handled = true;
        if let Err(error) = process_job(service, job, locked_until).await {
            emit_failure(service, error.code).await;
        }
    }
    Ok(handled)
}

async fn emit_failure(service: &Arc<Mutex<AccountService>>, code: ErrorCode) {
    let service = service.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let accounts = crate::accounts::lock_service(&service);
        if let Some(sink) = accounts.diagnostics.get() {
            sink(DiagnosticEvent::DraftMirrorFailure {
                code: format!("{code:?}"),
            });
        }
    })
    .await;
}

/// Whether the step just finished leaves the row fully synced, so the worker
/// must not fall through and push the same revision again.
fn pending_delete_finished(job: &DraftMirrorJob) -> bool {
    job.pending_delete_message_id.is_none()
        && job.desired_revision.is_some()
        && job.desired_revision == job.synced_revision
        && job.message_id.is_some()
}

async fn process_job(
    service: &Arc<Mutex<AccountService>>,
    mut job: DraftMirrorJob,
    locked_until: &mut HashMap<String, Instant>,
) -> Result<(), AppError> {
    // A superseded copy is deleted first only after the new revision exists
    // (or the draft is gone). The row keeps the pending delete across retries.
    if let Some(message_id) = job.pending_delete_message_id.clone() {
        let account_id = job
            .pending_delete_account_id
            .clone()
            .unwrap_or_else(|| job.account_id.clone());
        let folder = job.pending_delete_remote_name.clone();
        match delete_server_copy(
            service,
            &account_id,
            folder.as_deref(),
            &message_id,
            job.pending_delete_uid_validity.zip(job.pending_delete_uid),
        )
        .await
        {
            Ok(()) => {
                let now = stamp(Utc::now());
                let draft_id = job.draft_id.clone();
                let old_id = message_id.clone();
                with_service(service, move |accounts| {
                    accounts.draft_mirror_clear_pending_delete(&draft_id, &old_id, &now)
                })
                .await?;
                let draft_id = job.draft_id.clone();
                let Some(reloaded) = with_service(service, move |accounts| {
                    accounts.draft_mirror_job(&draft_id)
                })
                .await?
                else {
                    return Ok(());
                };
                job = reloaded;
                // The deletion was the last step: do not open another session
                // just to rebuild the same MIME.
                if pending_delete_finished(&job) {
                    return Ok(());
                }
            }
            Err(failure) => {
                fail(service, &job, &failure).await?;
                return Ok(());
            }
        }
    }

    let draft_id = job.draft_id.clone();
    let account_id = job.account_id.clone();
    let plan = with_service(service, move |accounts| {
        accounts.draft_mirror_plan(&draft_id, &account_id)
    })
    .await;
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => {
            let failure = if error.code == ErrorCode::StorageUnavailable {
                MirrorFailure::Transient("storageUnavailable")
            } else {
                MirrorFailure::Permanent("draftUnavailable")
            };
            fail(service, &job, &failure).await?;
            return Ok(());
        }
    };
    match plan {
        DraftMirrorPlan::NotApplicable => {
            // The account no longer mirrors (POP3 / EWS / Graph / local, or it
            // lost its Drafts folder). A copy recorded earlier still has to be
            // removed from the folder that holds it before the row is dropped.
            if let Some(message_id) = job.message_id.clone() {
                let account_id = job
                    .copy_account_id
                    .clone()
                    .unwrap_or_else(|| job.account_id.clone());
                let folder = job.copy_remote_name.clone();
                match delete_server_copy(
                    service,
                    &account_id,
                    folder.as_deref(),
                    &message_id,
                    job.uid_validity.zip(job.uid),
                )
                .await
                {
                    Ok(()) => {
                        let draft_id = job.draft_id.clone();
                        let now = stamp(Utc::now());
                        with_service(service, move |accounts| {
                            accounts
                                .draft_mirror_clear_copy(&draft_id, &message_id, &now)
                                .map(|_| ())
                        })
                        .await?;
                    }
                    Err(failure) => fail(service, &job, &failure).await?,
                }
            } else {
                let draft_id = job.draft_id.clone();
                let desired = job.desired_revision;
                with_service(service, move |accounts| {
                    accounts.draft_mirror_remove(&draft_id, desired).map(|_| ())
                })
                .await?;
            }
        }
        DraftMirrorPlan::Waiting => {
            let now = Utc::now();
            let draft_id = job.draft_id.clone();
            let next = stamp(now + chrono::Duration::seconds(WAITING_RETRY_SECS));
            let current = stamp(now);
            with_service(service, move |accounts| {
                accounts.draft_mirror_reschedule(&draft_id, &next, &current)
            })
            .await?;
        }
        DraftMirrorPlan::Locked => {
            // A send owns the draft; remember the skip in memory so a locked
            // scheduled draft does not rewrite SQLite on every pass.
            locked_until.insert(job.draft_id.clone(), Instant::now() + LOCKED_RETRY);
        }
        DraftMirrorPlan::DeleteOnly => {
            if let Some(message_id) = job.message_id.clone() {
                let account_id = job
                    .copy_account_id
                    .clone()
                    .unwrap_or_else(|| job.account_id.clone());
                let folder = job.copy_remote_name.clone();
                match delete_server_copy(
                    service,
                    &account_id,
                    folder.as_deref(),
                    &message_id,
                    job.uid_validity.zip(job.uid),
                )
                .await
                {
                    Ok(()) => {
                        let draft_id = job.draft_id.clone();
                        let now = stamp(Utc::now());
                        with_service(service, move |accounts| {
                            accounts
                                .draft_mirror_clear_copy(&draft_id, &message_id, &now)
                                .map(|_| ())
                        })
                        .await?;
                    }
                    Err(failure) => fail(service, &job, &failure).await?,
                }
            } else {
                let draft_id = job.draft_id.clone();
                let desired = job.desired_revision;
                with_service(service, move |accounts| {
                    accounts.draft_mirror_remove(&draft_id, desired).map(|_| ())
                })
                .await?;
            }
        }
        DraftMirrorPlan::Push {
            draft,
            build,
            plan,
            folder,
            message_id,
        } => {
            let revision = draft.revision;
            let mime_id = message_id.clone();
            let mime =
                match tokio::task::spawn_blocking(move || build.mime_for_mirror(&mime_id)).await {
                    Ok(Ok(mime)) => mime,
                    Ok(Err(_)) => {
                        fail(service, &job, &MirrorFailure::Permanent("draftUnavailable")).await?;
                        return Ok(());
                    }
                    Err(_) => {
                        fail(
                            service,
                            &job,
                            &MirrorFailure::Transient("storageUnavailable"),
                        )
                        .await?;
                        return Ok(());
                    }
                };
            match write_copy(&plan, &folder.remote_name, &message_id, &mime).await {
                Ok(uid) => {
                    let now = stamp(Utc::now());
                    let (uid_validity, uid) = uid.unzip();
                    let draft_id = job.draft_id.clone();
                    let account_id = job.account_id.clone();
                    let source = folder.mailbox_source_id.clone();
                    let remote_name = folder.remote_name.clone();
                    with_service(service, move |accounts| {
                        accounts.draft_mirror_mark_synced(
                            &draft_id,
                            &account_id,
                            &source,
                            &remote_name,
                            revision,
                            &message_id,
                            uid_validity,
                            uid,
                            &now,
                        )
                    })
                    .await?;
                }
                Err(failure) => fail(service, &job, &failure).await?,
            }
        }
    }
    Ok(())
}

async fn fail(
    service: &Arc<Mutex<AccountService>>,
    job: &DraftMirrorJob,
    failure: &MirrorFailure,
) -> Result<(), AppError> {
    let attempts = job.attempts.saturating_add(1);
    let permanent = failure.is_permanent() || attempts >= MAX_ATTEMPTS;
    let next = if permanent {
        None
    } else {
        let shift = attempts.min(8).saturating_sub(1);
        let secs = 2_i64.saturating_mul(1_i64 << shift).min(MAX_BACKOFF_SECS);
        Some(stamp(Utc::now() + chrono::Duration::seconds(secs)))
    };
    let current = stamp(Utc::now());
    let draft_id = job.draft_id.clone();
    let code = failure.code();
    with_service(service, move |accounts| {
        accounts.draft_mirror_fail(
            &draft_id,
            code,
            attempts,
            permanent,
            next.as_deref(),
            &current,
        )
    })
    .await?;
    Ok(())
}

/// Adds the draft to the folder unless an exact Message-ID copy is already
/// there, which makes a retry after a lost connection safe.
async fn write_copy(
    plan: &SyncPlan,
    folder: &str,
    message_id: &str,
    mime: &[u8],
) -> Result<Option<(u32, u32)>, MirrorFailure> {
    let attempt = async {
        let mut session = imap::open_body_session(&plan.route, &plan.login)
            .await
            .map_err(MirrorFailure::from)?;
        let info = session.examine(folder).await.map_err(|error| match error {
            ImapError::Rejected => MirrorFailure::Permanent("folderUnavailable"),
            other => MirrorFailure::from(other),
        })?;
        let existing = session
            .find_sent_copy(info, message_id)
            .await
            .map_err(MirrorFailure::from)?;
        let result = match existing {
            SentCopySearch::Found(found) => Ok(found),
            SentCopySearch::Missing => session
                .append_draft_copy(folder, Utc::now(), mime)
                .await
                .map_err(MirrorFailure::from),
        };
        let _ = session.logout().await;
        result
    };
    match tokio::time::timeout(OP_TIMEOUT, attempt).await {
        Ok(result) => result,
        Err(_) => Err(MirrorFailure::Transient("timeout")),
    }
}

/// Deletes one recorded server copy from the folder that holds it. `folder`
/// is the folder recorded with the copy; a row from an older shape falls back
/// to the account's current Drafts folder.
async fn delete_server_copy(
    service: &Arc<Mutex<AccountService>>,
    account_id: &str,
    folder: Option<&str>,
    message_id: &str,
    uid: Option<(u32, u32)>,
) -> Result<(), MirrorFailure> {
    let plan_account = account_id.to_owned();
    let plan = match with_service(service, move |accounts| {
        accounts.sync_plan(&plan_account).map_err(plan_error)
    })
    .await
    {
        Ok(plan) => plan,
        Err(error) => {
            return match error.code {
                ErrorCode::SecretMissing => Err(MirrorFailure::Permanent("credentialMissing")),
                ErrorCode::CredentialUntrusted => {
                    Err(MirrorFailure::Permanent("credentialUntrusted"))
                }
                // The recorded copy belonged to an account that is gone or no
                // longer speaks IMAP: it cannot be reached anymore, so treat
                // the deletion as done instead of retrying it forever.
                ErrorCode::NotFound | ErrorCode::Unsupported => Ok(()),
                _ => Err(MirrorFailure::Transient("storageUnavailable")),
            };
        }
    };
    let folder = match folder {
        Some(folder) => Some(folder.to_owned()),
        None => {
            let folder_account = account_id.to_owned();
            with_service(service, move |accounts| {
                accounts
                    .draft_mirror_folder(&folder_account)
                    .map(|folder| folder.map(|f| f.remote_name))
            })
            .await
            .map_err(|_| MirrorFailure::Transient("storageUnavailable"))?
        }
    };
    // No folder recorded or available means there is no copy left to remove.
    let Some(folder) = folder else {
        return Ok(());
    };
    let attempt = async {
        let mut session = imap::open_body_session(&plan.route, &plan.login)
            .await
            .map_err(MirrorFailure::from)?;
        let result = session
            .delete_draft_copy(&folder, message_id, uid)
            .await
            .map_err(MirrorFailure::from);
        let _ = session.logout().await;
        result.map(|_| ())
    };
    match tokio::time::timeout(OP_TIMEOUT, attempt).await {
        Ok(result) => result,
        Err(_) => Err(MirrorFailure::Transient("timeout")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(desired: Option<u32>, synced: Option<u32>, message_id: Option<&str>) -> DraftMirrorJob {
        DraftMirrorJob {
            draft_id: "d1".into(),
            account_id: "a1".into(),
            desired_revision: desired,
            synced_revision: synced,
            message_id: message_id.map(str::to_owned),
            uid_validity: None,
            uid: None,
            copy_account_id: None,
            copy_mailbox_source_id: None,
            copy_remote_name: None,
            pending_delete_message_id: None,
            pending_delete_uid_validity: None,
            pending_delete_uid: None,
            pending_delete_account_id: None,
            pending_delete_mailbox_source_id: None,
            pending_delete_remote_name: None,
            attempts: 0,
            last_error: None,
        }
    }

    #[test]
    fn finishing_a_pending_delete_does_not_push_the_same_revision_again() {
        // Deleting the superseded copy finished the step at the desired revision.
        assert!(pending_delete_finished(&job(
            Some(2),
            Some(2),
            Some("<new@x>")
        )));
        // A newer edit arrived meanwhile: the worker must keep going and push it.
        assert!(!pending_delete_finished(&job(
            Some(3),
            Some(2),
            Some("<new@x>")
        )));
        // The draft is gone: nothing to push.
        assert!(!pending_delete_finished(&job(
            None,
            Some(2),
            Some("<new@x>")
        )));
        // Still waiting for another deletion or never synced.
        assert!(!pending_delete_finished(&job(Some(2), Some(2), None)));
        assert!(!pending_delete_finished(&job(
            Some(2),
            None,
            Some("<new@x>")
        )));
    }

    #[test]
    fn permanent_imap_errors_stop_retrying_while_transient_ones_back_off() {
        let permanent = [
            ImapError::Authentication("no".into()),
            ImapError::SignInRequired,
            ImapError::TooLarge,
            ImapError::Rejected,
            ImapError::Unsupported("no UIDPLUS".into()),
            ImapError::Mailbox("missing".into()),
            ImapError::ProviderPolicy,
        ];
        for error in permanent {
            let failure = MirrorFailure::from(error);
            assert!(failure.is_permanent(), "{}", failure.code());
            assert!(!failure.code().is_empty());
        }
        let transient = [
            ImapError::Timeout,
            ImapError::Protocol("reset".into()),
            ImapError::Net(crate::net::NetError::Connect("down".into())),
            ImapError::Net(crate::net::NetError::Proxy("down".into())),
        ];
        for error in transient {
            let failure = MirrorFailure::from(error);
            assert!(!failure.is_permanent(), "{}", failure.code());
        }
    }
}
