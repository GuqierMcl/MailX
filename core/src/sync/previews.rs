//! Bounded protocol previews for rows a list is showing.
//!
//! Independent of body downloads: each account has its own single-session lane
//! and never touches the body manager's gate, so opening a message is never
//! queued behind previews. A request replaces what has not started yet (the
//! list has scrolled on); a running batch finishes. Transient failures leave a
//! row `missing`, only parsed-but-empty results are recorded as `failed`.
//! Service is always locked before the lane state.
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use tokio::{runtime::Handle, task::AbortHandle};

use crate::{
    AppError, ErrorCode,
    accounts::{AccountService, sync_plan::SyncPlan},
    diagnostics::ImapLoginChannel,
    events::{CoreEvent, EmailPreviewItem, EmailPreviews, Events},
    ews::{EwsClient, EwsError},
    imap::{
        self, ImapError, PREVIEW_BATCH, PREVIEW_BATCH_BYTES, PREVIEW_FALLBACK_BYTES, PartialFetch,
    },
    mail::{
        PreviewState,
        preview::{PreviewText, extract},
    },
    storage::{bodies::BodyIdentity, ews::EwsItem, previews::PreviewOutcome},
    sync::sign_in::SignInFor,
};

pub(crate) struct PreviewManager {
    shared: Arc<Shared>,
    runtime: Handle,
}

struct Shared {
    service: Weak<Mutex<AccountService>>,
    readers: Option<Weak<crate::accounts::ReadServicePool>>,
    events: Events,
    sequence: AtomicU64,
    state: Mutex<State>,
    #[cfg(test)]
    connector: Option<
        tokio::sync::mpsc::UnboundedSender<
            tokio::sync::oneshot::Sender<Result<imap::Session, ImapError>>,
        >,
    >,
}

#[derive(Default)]
struct State {
    /// Newest request applied; older ones that lose the race are dropped.
    applied: u64,
    lanes: HashMap<String, Lane>,
}

#[derive(Default)]
struct Lane {
    wanted: VecDeque<BodyIdentity>,
    /// Present while this account's one preview task runs.
    worker: Option<AbortHandle>,
}

fn internal() -> AppError {
    AppError::new(ErrorCode::Internal)
}

impl PreviewManager {
    pub(crate) fn new(
        service: &Arc<Mutex<AccountService>>,
        runtime: Handle,
        events: Events,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                service: Arc::downgrade(service),
                readers: None,
                events,
                sequence: AtomicU64::new(0),
                state: Mutex::new(State::default()),
                #[cfg(test)]
                connector: None,
            }),
            runtime,
        }
    }

    pub(crate) fn with_readers(mut self, readers: &Arc<crate::accounts::ReadServicePool>) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.readers = Some(Arc::downgrade(readers));
        }
        self
    }

    /// `ids` is everything the list wants right now. Returns at once; results
    /// arrive as [`CoreEvent::Previews`]. Ids that already have a preview, or
    /// no longer exist, are dropped, and every account's not-yet-started work
    /// is replaced by what this request leaves for it.
    pub(crate) fn request(&self, ids: Vec<String>) {
        let sequence = self.shared.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        // Upgrade before handing off, so a closing core counts this reference.
        let Some(service) = self.shared.service.upgrade() else {
            return;
        };
        let shared = self.shared.clone();
        let runtime = self.runtime.clone();
        self.runtime.spawn_blocking(move || {
            let _ = apply(&shared, &runtime, &service, sequence, &ids);
        });
    }

    /// Caller holds service after a successful account update: connection
    /// settings changed, so queued and running work belongs to the old ones.
    pub(crate) fn restart(&self, account_id: &str) {
        self.retire(account_id);
    }

    /// Caller holds the service lock after deletion.
    pub(crate) fn retire(&self, account_id: &str) {
        // Advance the sequence barrier so any in-flight `apply` that read
        // `preview_targets` on a pre-delete reader snapshot is discarded rather
        // than re-creating a lane for the retired account.
        let barrier = self.shared.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.applied = state.applied.max(barrier);
        if let Some(lane) = state.lanes.remove(account_id)
            && let Some(worker) = lane.worker
        {
            worker.abort();
        }
    }

    /// Stops every lane; the core is closing. Returns the stopped tasks so the
    /// caller can wait for them to finish.
    pub(crate) fn shutdown(&self) -> Vec<AbortHandle> {
        let mut stopped = Vec::new();
        if let Ok(mut state) = self.shared.state.lock() {
            for (_, lane) in state.lanes.drain() {
                if let Some(worker) = lane.worker {
                    worker.abort();
                    stopped.push(worker);
                }
            }
        }
        stopped
    }
}

impl Drop for PreviewManager {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn apply(
    shared: &Arc<Shared>,
    runtime: &Handle,
    service: &Arc<Mutex<AccountService>>,
    sequence: u64,
    ids: &[String],
) -> Result<(), AppError> {
    let targets = if let Some(readers) = shared.readers.as_ref().and_then(Weak::upgrade) {
        readers.checkout()?.preview_targets(ids)?
    } else {
        let service = crate::accounts::lock_service(service);
        service.preview_targets(ids)?
    };
    let mut state = shared.state.lock().map_err(|_| internal())?;
    if sequence <= state.applied {
        return Ok(());
    }
    state.applied = sequence;
    let mut grouped: HashMap<String, VecDeque<BodyIdentity>> = HashMap::new();
    for identity in targets {
        grouped
            .entry(identity.account_id.clone())
            .or_default()
            .push_back(identity);
    }
    for (account_id, lane) in &mut state.lanes {
        lane.wanted = grouped.remove(account_id).unwrap_or_default();
    }
    for (account_id, wanted) in grouped {
        state.lanes.entry(account_id).or_default().wanted = wanted;
    }
    let idle: Vec<String> = state
        .lanes
        .iter()
        .filter(|(_, lane)| lane.wanted.is_empty() && lane.worker.is_none())
        .map(|(account_id, _)| account_id.clone())
        .collect();
    for account_id in idle {
        state.lanes.remove(&account_id);
    }
    for (account_id, lane) in &mut state.lanes {
        if lane.worker.is_none() && !lane.wanted.is_empty() {
            let job = runtime.spawn(run(shared.clone(), account_id.clone()));
            lane.worker = Some(job.abort_handle());
        }
    }
    Ok(())
}

/// Whether the stored size says the message needs its own request: its text
/// may exceed the fallback cap on a server that ignores the partial range.
/// What the message adds to a batch's byte total.
fn batch_weight(identity: &BodyIdentity) -> u64 {
    identity.size.map_or(PREVIEW_FALLBACK_BYTES, |size| {
        size.min(PREVIEW_FALLBACK_BYTES)
    })
}

fn is_large(identity: &BodyIdentity) -> bool {
    identity
        .size
        .is_some_and(|size| size > PREVIEW_FALLBACK_BYTES)
}

/// Takes the next folder batch, or retires the worker in the same critical
/// section so a concurrent request cannot slip in between.
fn next_batch(shared: &Shared, account_id: &str) -> Option<Vec<BodyIdentity>> {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let lane = state.lanes.get_mut(account_id)?;
    let Some(first) = lane.wanted.pop_front() else {
        state.lanes.remove(account_id);
        return None;
    };
    let mut batch = vec![first];
    let mut rest = VecDeque::new();
    // A large message is fetched alone, and is never added to another batch,
    // so one that cannot be truncated server-side fails only itself.
    let solo = is_large(&batch[0]);
    // The first message is always taken; the rest must fit the byte cap.
    let mut bytes = batch_weight(&batch[0]);
    while let Some(identity) = lane.wanted.pop_front() {
        let same_folder = identity.folder_id == batch[0].folder_id
            && identity.uid_validity == batch[0].uid_validity;
        if !solo
            && same_folder
            && !is_large(&identity)
            && batch.len() < PREVIEW_BATCH
            && bytes + batch_weight(&identity) <= PREVIEW_BATCH_BYTES
        {
            bytes += batch_weight(&identity);
            batch.push(identity);
        } else {
            rest.push_back(identity);
        }
    }
    lane.wanted = rest;
    Some(batch)
}

/// Gives up on everything queued for the account after a transient failure,
/// so an unreachable server is not retried batch after batch. Returns the ids
/// that were still wanted and now got no attempt.
fn stop(shared: &Shared, account_id: &str) -> Vec<String> {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state
        .lanes
        .remove(account_id)
        .map(|lane| {
            lane.wanted
                .into_iter()
                .map(|identity| identity.message_id)
                .collect()
        })
        .unwrap_or_default()
}

/// Tells the list these ids ended an attempt without a preview, so it can stop
/// showing them as loading. Nothing is stored; they may be requested again.
fn announce_missing(shared: &Shared, ids: impl IntoIterator<Item = String>) {
    let items: Vec<EmailPreviewItem> = ids
        .into_iter()
        .map(|email_id| EmailPreviewItem {
            email_id,
            preview: String::new(),
            preview_state: PreviewState::Missing,
        })
        .collect();
    if !items.is_empty() {
        shared
            .events
            .emit(&CoreEvent::Previews(EmailPreviews { items }));
    }
}

/// What the lane does after a batch.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    Continue,
    /// A request failed after part of the batch was already stored and
    /// announced; the rest of the lane is dropped like after an `Err`.
    Stop,
}

async fn run(shared: Arc<Shared>, account_id: String) {
    while let Some(batch) = next_batch(&shared, &account_id) {
        match process(&shared, &account_id, &batch).await {
            Ok(Next::Continue) => {}
            Ok(Next::Stop) => {
                announce_missing(&shared, stop(&shared, &account_id));
                return;
            }
            Err(_) => {
                let dropped = stop(&shared, &account_id);
                announce_missing(
                    &shared,
                    batch
                        .into_iter()
                        .map(|identity| identity.message_id)
                        .chain(dropped),
                );
                return;
            }
        }
    }
}

async fn with_service<T: Send + 'static>(
    shared: &Arc<Shared>,
    action: impl FnOnce(&mut AccountService) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let service = shared.service.upgrade().ok_or_else(internal)?;
    tokio::task::spawn_blocking(move || {
        let mut service = crate::accounts::lock_service(&service);
        action(&mut service)
    })
    .await
    .map_err(|_| internal())?
}

/// One `UID FETCH` for `batch` (one folder) on a fresh session. An empty
/// result means the UID validity changed.
async fn fetch_batch(
    shared: &Shared,
    plan: &SyncPlan,
    batch: &[BodyIdentity],
) -> Result<Vec<(u32, PartialFetch)>, ImapError> {
    let uids: Vec<u32> = batch.iter().map(|identity| identity.uid).collect();
    let sizes: Vec<Option<u64>> = batch.iter().map(|identity| identity.size).collect();
    let mut session = connect(shared, plan).await?;
    let mailbox = session.examine(&batch[0].remote_name).await?;
    if mailbox.uid_validity != batch[0].uid_validity {
        return Ok(Vec::new());
    }
    session.fetch_previews(&uids, &sizes).await
}

/// Most items in one EWS `GetItem`. A batch is split so a request failing
/// late keeps what the earlier ones returned.
const EWS_PREVIEW_CHUNK: usize = 25;

/// `Err` means a transient problem: nothing was written, rows stay `missing`
/// and the caller announces them. Rows of the batch without a result (UID
/// validity changed, absent from the reply) are announced here.
async fn process(
    shared: &Arc<Shared>,
    account_id: &str,
    batch: &[BodyIdentity],
) -> Result<Next, AppError> {
    let account = account_id.to_owned();
    let plan = with_service(shared, move |service| Ok(service.ews_plan(&account)))
        .await?
        .map_err(|_| internal())?;
    let Some(plan) = plan else {
        let account = account_id.to_owned();
        let is_graph = with_service(shared, move |service| {
            Ok(service.account_backend(&account)? == crate::accounts::backend::MailBackend::Graph)
        })
        .await?;
        if is_graph {
            // Microsoft Graph populates `bodyPreview` during header/delta sync; any
            // message whose preview is still `missing` has no separate preview endpoint to poll.
            // Re-check `preview_targets` so we never overwrite a row that is already `ready`.
            let batch_ids: Vec<String> = batch.iter().map(|id| id.message_id.clone()).collect();
            let missing_ids = with_service(shared, move |service| {
                Ok(service
                    .preview_targets(&batch_ids)?
                    .into_iter()
                    .map(|identity| identity.message_id)
                    .collect::<std::collections::HashSet<_>>())
            })
            .await?;
            let outcomes: Vec<_> = batch
                .iter()
                .filter(|identity| missing_ids.contains(&identity.message_id))
                .cloned()
                .map(|identity| PreviewOutcome {
                    identity,
                    preview: None,
                    list_unsubscribe: None,
                    list_unsubscribe_post: None,
                })
                .collect();
            commit_outcomes(shared, batch, outcomes).await?;
            return Ok(Next::Continue);
        }
        return process_imap(shared, account_id, batch).await;
    };
    let items = ews_items(shared, &plan.mailbox_source_id, batch).await?;
    if items.is_empty() {
        commit_outcomes(shared, batch, Vec::new()).await?;
        return Ok(Next::Continue);
    }
    let mut client = EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password)
        .await
        .map_err(|_| internal())?;
    preview_ews(shared, batch, &mut client, items, EWS_PREVIEW_CHUNK).await
}

/// The stored EWS item of each batch row whose body is still current.
async fn ews_items(
    shared: &Arc<Shared>,
    source: &str,
    batch: &[BodyIdentity],
) -> Result<Vec<(BodyIdentity, EwsItem)>, AppError> {
    let requested = batch.to_vec();
    let source = source.to_owned();
    with_service(shared, move |service| {
        let mut items = Vec::new();
        for identity in requested {
            if identity.mailbox_source_id != source || !service.body_current(&identity)? {
                continue;
            }
            let target = crate::storage::messages::SyncTarget {
                account_id: identity.account_id.clone(),
                mailbox_source_id: identity.mailbox_source_id.clone(),
                folder_id: identity.folder_id.clone(),
                uid_validity: identity.uid_validity,
            };
            if let Some(item) = service.ews_item(&target, identity.uid)? {
                items.push((identity, item));
            }
        }
        Ok(items)
    })
    .await
}

/// Stores what the server returned, even when a later request failed; then
/// the lane stops and the rest stays `missing` for a later request.
async fn preview_ews(
    shared: &Arc<Shared>,
    batch: &[BodyIdentity],
    client: &mut EwsClient,
    items: Vec<(BodyIdentity, EwsItem)>,
    chunk: usize,
) -> Result<Next, AppError> {
    let (outcomes, complete) = fetch_ews(client, &items, chunk).await;
    commit_outcomes(shared, batch, outcomes).await?;
    Ok(if complete { Next::Continue } else { Next::Stop })
}

/// One `GetItem` per `chunk` items. Returns the outcomes so far and whether
/// every request succeeded; the first failed request ends the fetch.
async fn fetch_ews(
    client: &mut EwsClient,
    items: &[(BodyIdentity, EwsItem)],
    chunk: usize,
) -> (Vec<PreviewOutcome>, bool) {
    let limit = PREVIEW_FALLBACK_BYTES as usize;
    let mut outcomes = Vec::with_capacity(items.len());
    for part in items.chunks(chunk.max(1)) {
        let ids: Vec<(&str, Option<&str>)> = part
            .iter()
            .map(|(_, item)| (item.item_id.as_str(), item.change_key.as_deref()))
            .collect();
        match client.previews(&ids, limit).await {
            Ok(results) => {
                outcomes.extend(
                    part.iter()
                        .zip(results)
                        .filter_map(|((identity, _), result)| ews_outcome(identity, result)),
                );
                continue;
            }
            // Which item made the reply too large is unknown: each is asked
            // alone, and only the one that is too large fails.
            Err(EwsError::TooLarge) if part.len() > 1 => {}
            Err(EwsError::TooLarge) => {
                outcomes.extend(ews_outcome(&part[0].0, Err(EwsError::TooLarge)));
                continue;
            }
            Err(_) => return (outcomes, false),
        }
        for (identity, item) in part {
            let alone = [(item.item_id.as_str(), item.change_key.as_deref())];
            let result = match client.previews(&alone, limit).await {
                Ok(results) => results.into_iter().next().ok_or(EwsError::Protocol),
                Err(EwsError::TooLarge) => Err(EwsError::TooLarge),
                Err(_) => return (outcomes, false),
            };
            outcomes.extend(ews_outcome(identity, result.and_then(|result| result)));
        }
    }
    (outcomes, true)
}

/// `None` leaves the row `missing` (gone, or refused this time); a reply too
/// large or without text is recorded as `failed`.
fn ews_outcome(
    identity: &BodyIdentity,
    result: Result<Option<String>, EwsError>,
) -> Option<PreviewOutcome> {
    let preview = match result {
        Ok(text) => {
            let text = crate::mail::render::preview(text.as_deref());
            (!text.is_empty()).then_some(text)
        }
        Err(EwsError::TooLarge) => None,
        Err(_) => return None,
    };
    Some(PreviewOutcome {
        identity: identity.clone(),
        preview,
        list_unsubscribe: None,
        list_unsubscribe_post: None,
    })
}

async fn process_imap(
    shared: &Arc<Shared>,
    account_id: &str,
    batch: &[BodyIdentity],
) -> Result<Next, AppError> {
    let account = account_id.to_owned();
    let Ok(plan) = with_service(shared, move |service| Ok(service.sync_plan(&account))).await?
    else {
        // Disabled or credentials unavailable: not an account to connect to.
        return Err(internal());
    };
    let fetched = fetch_batch(shared, &plan, batch).await;
    let outcomes: Vec<PreviewOutcome> = match fetched {
        Ok(fetched) => fetched
            .into_iter()
            .filter_map(|(uid, part)| {
                let identity = batch.iter().find(|identity| identity.uid == uid)?;
                let (preview, list_unsubscribe, list_unsubscribe_post) = preview_from_part(part);
                Some(PreviewOutcome {
                    identity: identity.clone(),
                    preview,
                    list_unsubscribe,
                    list_unsubscribe_post,
                })
            })
            .collect(),
        // The reply outgrew the budget derived from the stored sizes: the
        // server ignored the partial range for something big. A lone message
        // is recorded as failed (more attempts cannot succeed). In a larger
        // batch the sizes were wrong, so which message is not known: each is
        // retried alone, and only the one that is too large fails.
        Err(ImapError::TooLarge) => {
            let mut outcomes = Vec::with_capacity(batch.len());
            for identity in batch {
                let alone = std::slice::from_ref(identity);
                let fetched = if batch.len() == 1 {
                    Err(ImapError::TooLarge)
                } else {
                    fetch_batch(shared, &plan, alone).await
                };
                let (preview, list_unsubscribe, list_unsubscribe_post) = match fetched {
                    Ok(fetched) => match fetched.into_iter().next() {
                        Some((_, part)) => preview_from_part(part),
                        // Gone, or the UID validity changed.
                        None => continue,
                    },
                    Err(ImapError::TooLarge) => (None, None, None),
                    Err(_) => return Err(internal()),
                };
                outcomes.push(PreviewOutcome {
                    identity: identity.clone(),
                    preview,
                    list_unsubscribe,
                    list_unsubscribe_post,
                });
            }
            outcomes
        }
        Err(_) => return Err(internal()),
    };
    commit_outcomes(shared, batch, outcomes).await?;
    Ok(Next::Continue)
}

async fn commit_outcomes(
    shared: &Arc<Shared>,
    batch: &[BodyIdentity],
    outcomes: Vec<PreviewOutcome>,
) -> Result<(), AppError> {
    let written = if outcomes.is_empty() {
        Vec::new()
    } else {
        with_service(shared, move |service| service.preview_commit(&outcomes)).await?
    };
    let unresolved: Vec<String> = batch
        .iter()
        .filter(|identity| {
            !written
                .iter()
                .any(|row| row.message_id == identity.message_id)
        })
        .map(|identity| identity.message_id.clone())
        .collect();
    if !written.is_empty() {
        shared.events.emit(&CoreEvent::Previews(EmailPreviews {
            items: written
                .into_iter()
                .map(|written| EmailPreviewItem {
                    email_id: written.message_id,
                    preview: written.preview,
                    preview_state: written.state,
                })
                .collect(),
        }));
    }
    announce_missing(shared, unresolved);
    Ok(())
}

/// Extracts preview text plus any `List-Unsubscribe` / RFC 8058 metadata
/// from the already-fetched `BODY.PEEK[HEADER]` bytes.
fn preview_from_part(part: PartialFetch) -> (Option<String>, Option<String>, Option<bool>) {
    match part {
        PartialFetch::Data { header, text } => {
            let preview = match extract(&header, &text) {
                PreviewText::Text(text) => Some(text),
                PreviewText::Empty => None,
            };
            let (unsub, one_click) =
                crate::mail::unsubscribe::extract_unsubscribe_from_header_bytes(&header);
            (preview, unsub, Some(one_click))
        }
        PartialFetch::Oversized => (None, None, None),
    }
}

async fn connect(shared: &Shared, plan: &SyncPlan) -> Result<imap::Session, ImapError> {
    #[cfg(test)]
    if let Some(connector) = &shared.connector {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        connector
            .send(sender)
            .map_err(|_| ImapError::Protocol("test connector stopped".into()))?;
        return receiver
            .await
            .map_err(|_| ImapError::Protocol("test connector dropped".into()))?;
    }
    super::diagnostics::open_body_session(
        plan,
        SignInFor::Background,
        ImapLoginChannel::Preview,
        shared.events.diagnostics(),
    )
    .await
}

#[cfg(test)]
mod tests;
