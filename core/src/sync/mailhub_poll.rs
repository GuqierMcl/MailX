use super::*;
use crate::{
    mailhub::{self, Identity, Mode},
    storage::messages::SyncTarget,
};

#[derive(Default)]
pub(super) struct Poll {
    pub(super) last_delta: Option<Instant>,
    inbox_registered: bool,
    last_directory: Option<Instant>,
    directory_retry: Option<Instant>,
    pub(super) continue_soon: bool,
}

const DIRECTORY_INTERVAL: Duration = Duration::from_secs(5 * 60);

impl Poll {
    pub(super) fn directory_due(&self) -> Option<Instant> {
        self.directory_retry
            .or_else(|| self.last_directory.map(|last| last + DIRECTORY_INTERVAL))
    }

    pub(super) async fn run(
        &mut self,
        shared: &Arc<Shared>,
        token: &WorkerToken,
        wake: &SyncWake,
        scheduled_delta: Duration,
        refresh: bool,
        hot: bool,
    ) -> Outcome {
        self.continue_soon = false;
        match self
            .round(shared, token, wake, scheduled_delta, refresh, hot)
            .await
        {
            Ok(()) => Outcome::Synced,
            Err(outcome) => {
                self.last_delta = None;
                outcome
            }
        }
    }

    async fn round(
        &mut self,
        shared: &Arc<Shared>,
        token: &WorkerToken,
        wake: &SyncWake,
        scheduled_delta: Duration,
        refresh: bool,
        hot: bool,
    ) -> Result<(), Outcome> {
        let account = token.account_id.clone();
        let source = token.source.clone();
        let (plan, target) = with_store(shared, token, move |service| {
            Ok((
                service.mailhub_plan(&account),
                service.mailhub_inbox(&account, &source)?,
            ))
        })
        .await
        .map_err(from_sync_error)?;
        let plan = plan.map_err(|error| match error.code {
            ErrorCode::SecretMissing => {
                Outcome::Blocked(failure(SyncFailureCode::CredentialMissing, None, false))
            }
            _ => from_sync_error(SyncError::Storage(error)),
        })?;
        let client = plan.client().map_err(remote_failure)?;
        let identity = client.connection().await.map_err(remote_failure)?;
        plan.check_identity(&identity).map_err(|_| incompatible())?;
        let cursors = with_store(shared, token, {
            let target = target.clone();
            let identity = identity.clone();
            move |service| service.mailhub_cursors(&target, &identity)
        })
        .await
        .map_err(from_sync_error)?;
        if !self.inbox_registered {
            shared.reconcile_targets(token, &[(target.folder_id.clone(), "INBOX".into())], true);
            self.inbox_registered = true;
        }
        let history = match cursors {
            None => {
                let page = client
                    .messages(Mode::Bootstrap)
                    .await
                    .map_err(remote_failure)?;
                let history = page.next_cursor.clone();
                apply(shared, token, &target, &identity, Mode::Bootstrap, page).await?;
                // Poll for arrivals before fetching another historical page.
                if history.is_some() {
                    self.continue_soon = true;
                    return Ok(());
                }
                self.last_delta = Some(Instant::now());
                None
            }
            Some(cursors) => {
                if hot
                    || self
                        .last_delta
                        .is_none_or(|last| last.elapsed() >= scheduled_delta)
                {
                    let mut cursor = cursors.delta;
                    loop {
                        let mode = Mode::Delta(&cursor);
                        let page = client.messages(mode).await.map_err(remote_failure)?;
                        let more = page.has_more;
                        let next = page.next_cursor.clone();
                        apply(shared, token, &target, &identity, mode, page).await?;
                        if !more {
                            break;
                        }
                        cursor = next.expect("validated delta cursor");
                    }
                    self.last_delta = Some(Instant::now());
                }
                cursors.history
            }
        };
        let directory_due = refresh || self.directory_due().is_none_or(|due| Instant::now() >= due);
        if directory_due {
            let mut snapshot = Vec::new();
            let mut cursor = None;
            let mut seen = HashSet::new();
            loop {
                match client.directory(cursor.as_deref()).await {
                    Ok(page) => {
                        snapshot.extend(page.items);
                        let Some(next) = page.next_cursor else {
                            let account = token.account_id.clone();
                            with_store(shared, token, move |service| {
                                service.replace_mailhub_directory(&account, snapshot)
                            })
                            .await
                            .map_err(from_sync_error)?;
                            self.last_directory = Some(Instant::now());
                            self.directory_retry = None;
                            break;
                        };
                        if !seen.insert(next.clone()) {
                            self.directory_retry = Some(Instant::now() + DIRECTORY_INTERVAL);
                            break;
                        }
                        cursor = Some(next);
                    }
                    Err(error @ mailhub::Error::Unavailable(Some(_))) => {
                        self.last_directory = None;
                        return Err(remote_failure(error));
                    }
                    Err(_) => {
                        // A partial or failed directory snapshot never replaces the last complete one.
                        self.directory_retry = Some(Instant::now() + DIRECTORY_INTERVAL);
                        break;
                    }
                }
            }
        }
        if let Some(cursor) = history {
            if wake.has_pending_hot_wake() {
                self.continue_soon = true;
                return Ok(());
            }
            let mode = Mode::History(&cursor);
            let page = client.messages(mode).await.map_err(remote_failure)?;
            self.continue_soon = page.has_more;
            apply(shared, token, &target, &identity, mode, page).await?;
        }
        Ok(())
    }
}

async fn apply(
    shared: &Arc<Shared>,
    token: &WorkerToken,
    target: &SyncTarget,
    identity: &Identity,
    mode: Mode<'_>,
    page: mailhub::Page,
) -> Result<(), Outcome> {
    let revision = token.revision;
    let folder = target.folder_id.clone();
    let target = target.clone();
    let identity = identity.clone();
    let delta = matches!(mode, Mode::Delta(_));
    let cursor = match mode {
        Mode::Bootstrap => None,
        Mode::History(cursor) | Mode::Delta(cursor) => Some(cursor.to_owned()),
    };
    let (changed, arrivals) = with_store(shared, token, move |service| {
        let mode = match cursor.as_deref() {
            None => Mode::Bootstrap,
            Some(cursor) if delta => Mode::Delta(cursor),
            Some(cursor) => Mode::History(cursor),
        };
        let uids = service.apply_mailhub_page(&target, revision, &identity, mode, page)?;
        let arrivals = if matches!(mode, Mode::Delta(_)) {
            let since = (chrono::Utc::now()
                - chrono::Duration::hours(messages::NEW_MAIL_MAX_AGE_HOURS))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            service.new_arrivals(&target, &uids, &since)?
        } else {
            vec![]
        };
        Ok((!uids.is_empty(), arrivals))
    })
    .await
    .map_err(from_sync_error)?;
    shared.folder_update(token, &folder, |state| {
        state.phase = FolderSyncPhase::Idle;
        state.last_synced_at = Some(now_rfc3339());
        state.failure_since = None;
        if changed {
            state.data_revision = state.data_revision.saturating_add(1);
        }
    });
    shared.announce(token, arrivals).await;
    Ok(())
}

fn incompatible() -> Outcome {
    Outcome::Blocked(failure(SyncFailureCode::Protocol, None, false))
}

fn remote_failure(error: mailhub::Error) -> Outcome {
    use mailhub::Error::*;
    let code = match error {
        Unauthorized => {
            return Outcome::Blocked(failure(SyncFailureCode::Authentication, None, false));
        }
        CursorRejected => return incompatible(),
        Unavailable(Some(wait)) => {
            return Outcome::RateLimited(failure(SyncFailureCode::Network, None, true), wait);
        }
        Network | Unavailable(None) => SyncFailureCode::Network,
        Timeout => SyncFailureCode::Timeout,
        Proxy => SyncFailureCode::Proxy,
        _ => SyncFailureCode::Protocol,
    };
    Outcome::Transient(failure(code, None, true))
}
