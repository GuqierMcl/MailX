//! One independent IMAP filing task per account. Only this task claims that
//! account's copy work; SMTP never waits for a slow APPEND or its retries.
use super::{Shared, blocking};
use crate::{
    AppError, ErrorCode,
    accounts::{
        AccountService,
        sent_copies::{CopyJob, CopyResult, NextCopy},
        sync_plan::PlanError,
    },
    events::{CoreEvent, SentCopiesChanged},
    imap::{self, ImapError},
    net::NetError,
    send::schedule,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Notify;

const MAX_ATTEMPTS: u32 = 8;
const DEADLINE: Duration = Duration::from_secs(5 * 60);

enum Failure {
    Transient(&'static str),
    Permanent(&'static str),
}

impl From<AppError> for Failure {
    fn from(_: AppError) -> Self {
        Self::Transient("storageUnavailable")
    }
}

impl From<PlanError> for Failure {
    fn from(error: PlanError) -> Self {
        match error {
            PlanError::CredentialMissing => Self::Permanent("credentialMissing"),
            PlanError::CredentialUntrusted => Self::Permanent("credentialUntrusted"),
            PlanError::Account(error) if error.code == ErrorCode::SecretMissing => {
                Self::Permanent("credentialMissing")
            }
            PlanError::Account(error) => error.into(),
        }
    }
}

impl From<ImapError> for Failure {
    fn from(error: ImapError) -> Self {
        match error {
            ImapError::Net(NetError::Certificate(_)) => Self::Permanent("certificate"),
            ImapError::Net(NetError::Tls(_)) => Self::Permanent("tlsVerification"),
            ImapError::Net(NetError::Proxy(_)) => Self::Transient("proxy"),
            ImapError::Timeout | ImapError::Net(NetError::Timeout) => Self::Transient("timeout"),
            ImapError::Net(NetError::Connect(_)) => Self::Transient("network"),
            ImapError::Authentication(_) | ImapError::SignInRequired => {
                Self::Permanent("authentication")
            }
            ImapError::OAuthRejected | ImapError::ServerBusy => Self::Transient("protocol"),
            ImapError::Rejected | ImapError::AlreadyExists | ImapError::ProviderPolicy => {
                Self::Permanent("serverRejected")
            }
            ImapError::Unsupported(_) => Self::Permanent("protocol"),
            ImapError::TooLarge => Self::Permanent("messageTooLarge"),
            ImapError::Mailbox(_) => Self::Permanent("folderUnavailable"),
            // The IMAP parser also reports an interrupted response as Protocol.
            // A retry searches the folder before issuing another APPEND.
            ImapError::Protocol(_) => Self::Transient("protocol"),
        }
    }
}

async fn write(
    service: &Arc<Mutex<AccountService>>,
    account: String,
    job: CopyJob,
) -> Result<Option<(u32, u32)>, Failure> {
    let target_id = job.id.clone();
    let plan_account = account.clone();
    let (folder, revision, plan) = blocking(service, move |s| {
        let folder = s.sent_copy_target(&target_id, None)?;
        let revision = s.revision(&plan_account)?;
        Ok(folder.map(|name| (name, revision, s.sync_plan(&plan_account))))
    })
    .await?
    .map_err(Failure::Permanent)?;
    let plan = plan?;
    let sink = crate::accounts::lock_service(service).diagnostics.get();
    let mut session = crate::sync::diagnostics::open_body_session(
        &plan,
        crate::sync::sign_in::SignInFor::Background,
        crate::diagnostics::ImapLoginChannel::SentCopy,
        sink,
    )
    .await?;
    if job.search_first {
        let info =
            check_target(&mut session, service, &job.id, &folder, &account, revision).await?;
        if let imap::SentCopySearch::Found(found) =
            session.find_sent_copy(info, &job.message_id).await?
        {
            return Ok(found);
        }
    }
    let snapshot = job.snapshot.ok_or(Failure::Permanent("snapshotMissing"))?;
    let mime = tokio::task::spawn_blocking(move || job.blobs.read(&snapshot))
        .await
        .map_err(|_| Failure::Transient("storageUnavailable"))?
        .map_err(|_| Failure::Permanent("snapshotMissing"))?;
    check_target(&mut session, service, &job.id, &folder, &account, revision).await?;
    let result = session
        .append_sent_copy(&folder, job.accepted_at, &mime)
        .await?;
    // A tagged OK (or an exact search match) is already conclusive. Do not
    // let an unresponsive LOGOUT turn it into a new filing attempt.
    Ok(result)
}

async fn check_target(
    session: &mut imap::Session,
    service: &Arc<Mutex<AccountService>>,
    id: &str,
    folder: &str,
    account: &str,
    revision: u32,
) -> Result<imap::MailboxInfo, Failure> {
    let info = session.examine(folder).await.map_err(|e| match e {
        ImapError::Rejected => Failure::Permanent("folderUnavailable"),
        other => other.into(),
    })?;
    if info.uid_validity == 0 {
        return Err(Failure::Transient("protocol"));
    }
    let (id, account) = (id.to_owned(), account.to_owned());
    let (current, current_revision) = blocking(service, move |s| {
        Ok((
            s.sent_copy_target(&id, Some(info.uid_validity))?,
            s.revision(&account)?,
        ))
    })
    .await?;
    if current.map_err(Failure::Permanent)? != folder {
        return Err(Failure::Permanent("folderUnavailable"));
    }
    if current_revision != revision {
        return Err(Failure::Transient("connectionChanged"));
    }
    Ok(info)
}

pub(super) async fn run(shared: Arc<Shared>, account: String, wake: Arc<Notify>) {
    let clock = &shared.config.clock;
    loop {
        let Some(service) = shared.service.upgrade() else {
            return;
        };
        // Claiming a copy counts as an attempt; do not spend one on a server
        // that is limiting sign-ins.
        if let Some(gate) = shared.sign_ins.paused(&account) {
            drop(service);
            gate.opened().await;
            continue;
        }
        let id = account.clone();
        let now = clock.now();
        let claiming = shared.clone();
        let step = blocking(&service, move |s| {
            claiming.claim(|| Ok((s.claim_sent_copy(&id, now)?, false)))
        })
        .await;
        let wait = match step {
            Ok(None) => {
                drop(service);
                wake.notified().await;
                continue;
            }
            Ok(Some((NextCopy::Wait(at), _))) => at
                .map(|at| (at - clock.now()).to_std().unwrap_or(Duration::ZERO))
                .unwrap_or(clock.poll_cap())
                .min(clock.poll_cap()),
            Ok(Some((NextCopy::Job(job), _))) => {
                let id = job.id.clone();
                let attempt = job.attempt;
                let outcome =
                    tokio::time::timeout(DEADLINE, write(&service, account.clone(), *job))
                        .await
                        .unwrap_or(Err(Failure::Transient("timeout")));
                let now = clock.now();
                let result = match outcome {
                    Ok(uid) => CopyResult::Written(uid),
                    Err(Failure::Transient(reason)) if attempt < MAX_ATTEMPTS => {
                        let delay = chrono::Duration::from_std(schedule::backoff(attempt))
                            .expect("bounded backoff");
                        CopyResult::Retry(reason, now + delay)
                    }
                    Err(Failure::Transient(reason) | Failure::Permanent(reason)) => {
                        CopyResult::Failed(reason)
                    }
                };
                match blocking(&service, move |s| {
                    s.finish_sent_copy(&id, attempt, result, now)
                })
                .await
                {
                    Ok(changed) => {
                        if changed {
                            shared
                                .events
                                .emit(&CoreEvent::SentCopies(SentCopiesChanged {
                                    account_id: account.clone(),
                                }));
                        }
                        continue;
                    }
                    Err(_) => Duration::from_secs(5),
                }
            }
            Err(_) => Duration::from_secs(5),
        };
        drop(service);
        tokio::select! { () = tokio::time::sleep(wait) => {}, () = wake.notified() => {} }
    }
}
