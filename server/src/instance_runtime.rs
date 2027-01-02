//! Process-owned mailbox runtime, tools, previews and event delivery.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use mailx_core::secrets::SecretStore;
use mailx_core::tools::{McpActivityLog, ToolAudit, ToolCallRecord, Tools};
use mailx_core::{
    AiService, AppError, Assistant, CoreEvent, CoreOpenOptions, ErrorCode, EventSink, Events,
    MailxCore, NewMail, NewMailEvidence, SettingsSnapshot, SettingsStore, SupportedLocale,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::auth::AuthStore;
use crate::body_server::BodyTokenStore;
use crate::notifications::{Notifications, Routes};

const SSE_CHANNEL_CAPACITY: usize = 256;
const MAX_STAGED_PREVIEWS: usize = 64;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SsePayload {
    pub id: u64,
    pub event: String,
    pub data: Value,
    #[serde(skip)]
    pub(crate) routes: Option<Routes>,
}

#[derive(Default)]
struct PreviewCache {
    bytes: HashMap<String, Vec<u8>>,
    order: VecDeque<String>,
}

#[derive(Default)]
pub struct StagedImageCache {
    inner: Mutex<PreviewCache>,
}

impl StagedImageCache {
    pub fn put(&self, id: String, bytes: Vec<u8>) {
        if let Ok(mut guard) = self.inner.lock() {
            if !guard.bytes.contains_key(&id) {
                guard.order.push_back(id.clone());
            }
            guard.bytes.insert(id, bytes);
            while guard.bytes.len() > MAX_STAGED_PREVIEWS {
                if let Some(oldest) = guard.order.pop_front() {
                    guard.bytes.remove(&oldest);
                } else {
                    break;
                }
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<Vec<u8>> {
        self.inner
            .lock()
            .ok()
            .and_then(|guard| guard.bytes.get(id).cloned())
    }
}

struct ServerToolAudit {
    activity: McpActivityLog,
}

impl ToolAudit for ServerToolAudit {
    fn record(&self, call: &ToolCallRecord) {
        eprintln!(
            "[mailx-server:mcp] tool={} ok={}",
            call.tool_id,
            call.error.is_none()
        );
        self.activity
            .record_tool_call(call, mailx_mcp_server::TOOL_PREFIX);
    }
}

// Browsers renew an open editor every 45 seconds. Allow background timer
// throttling, then release abandoned editors even if a tab disappeared offline.
const EDITOR_TIMEOUT: Duration = Duration::from_secs(5 * 60);

struct Editor {
    sequence: u64,
    draft: Option<Uuid>,
    updated: Instant,
}

#[derive(Default)]
struct OpenDrafts(Mutex<HashMap<Uuid, Editor>>);

impl OpenDrafts {
    fn report(&self, editor: Uuid, sequence: u64, draft: Option<Uuid>, now: Instant) {
        let mut editors = self.0.lock().unwrap_or_else(|e| e.into_inner());
        editors.retain(|_, entry| now.duration_since(entry.updated) < EDITOR_TIMEOUT);
        // Keep a close report until expiry so a late request cannot reopen it.
        if editors
            .get(&editor)
            .is_some_and(|entry| entry.sequence >= sequence)
        {
            return;
        }
        editors.insert(
            editor,
            Editor {
                sequence,
                draft,
                updated: now,
            },
        );
    }

    fn contains(&self, draft_id: &str, now: Instant) -> bool {
        let Ok(id) = Uuid::parse_str(draft_id) else {
            return false;
        };
        let editors = self.0.lock().unwrap_or_else(|e| e.into_inner());
        editors.values().any(|entry| {
            entry.draft == Some(id) && now.duration_since(entry.updated) < EDITOR_TIMEOUT
        })
    }
}

fn build_tools(
    core: MailxCore,
    settings: Arc<SettingsStore>,
    open_drafts: Arc<OpenDrafts>,
    mcp_activity: McpActivityLog,
) -> Tools {
    let settings_for_default = Arc::clone(&settings);
    let settings_for_undo = Arc::clone(&settings);
    let settings_for_locale = Arc::clone(&settings);
    let settings_for_html = settings;
    Tools::new(core, move || {
        settings_for_default
            .get()
            .map(|s| s.settings.compose.default_account_id)
            .unwrap_or_default()
    })
    .with_undo_send_seconds(move || {
        settings_for_undo
            .get()
            .map(|s| s.settings.compose.undo_send_seconds)
            .map_err(Into::into)
    })
    .with_locale(move || {
        settings_for_locale
            .get()
            .map(|s| s.effective_locale)
            .unwrap_or(SupportedLocale::ZhCn)
    })
    .with_read_mail_html(move || {
        settings_for_html
            .get()
            .is_ok_and(|s| s.settings.assistant.read_html)
    })
    .with_draft_open_check(move |id| open_drafts.contains(id, Instant::now()))
    .without_local_filesystem()
    .with_audit(Arc::new(ServerToolAudit {
        activity: mcp_activity,
    }))
}

type Broadcast = Box<dyn Fn(&CoreEvent, Option<Routes>) + Send + Sync>;

struct RuntimeEvents {
    // Background core tasks may still hold the sink after runtime shutdown.
    notifications: Weak<Notifications>,
    broadcast: Broadcast,
}

impl EventSink for RuntimeEvents {
    fn emit(&self, event: &CoreEvent) {
        if let Some(notifications) = self.notifications.upgrade() {
            notifications.observe(event);
        }
        let routes = matches!(event, CoreEvent::NewMail(_)).then(Routes::silent);
        (self.broadcast)(event, routes);
    }

    fn on_new_mail(&self, mail: NewMail, evidence: NewMailEvidence<'_>) {
        let routes = self
            .notifications
            .upgrade()
            .map_or_else(Routes::silent, |n| n.receive(&mail, evidence));
        (self.broadcast)(&CoreEvent::NewMail(mail), Some(routes));
    }

    fn on_synced_notification_rules_changed(&self) {
        // Rules can change their account scope, including from or to global.
        if let Some(notifications) = self.notifications.upgrade() {
            notifications.invalidate("");
        }
    }
}

pub struct InstanceRuntime {
    pub core: MailxCore,
    pub(crate) notifications: Arc<Notifications>,
    pub settings: Arc<SettingsStore>,
    pub ai: Arc<AiService>,
    pub tools: Arc<Tools>,
    pub mcp_activity: McpActivityLog,
    assistant: Mutex<Option<Assistant>>,
    events: Events,
    pub body_store: Arc<BodyTokenStore>,
    pub staged_images: StagedImageCache,
    open_drafts: Arc<OpenDrafts>,
    sse_tx: Arc<Mutex<Option<broadcast::Sender<SsePayload>>>>,
    sse_seq: Arc<AtomicU64>,
}

impl Drop for InstanceRuntime {
    fn drop(&mut self) {
        self.notifications.stop();
    }
}

impl InstanceRuntime {
    pub(crate) fn open(
        mail_dir: &Path,
        auth: &Arc<AuthStore>,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, AppError> {
        let tokio_handle = tokio::runtime::Handle::current();
        let settings = Arc::new(SettingsStore::open_with_locale(
            mail_dir,
            SupportedLocale::ZhCn,
        )?);
        let instance_id = auth.instance_id;
        let mut snapshot = settings.get()?;
        let recovery = settings.notification_recovery();
        let push_recovery = if recovery == mailx_core::NotificationRecovery::Intact
            && !snapshot.settings.notifications.show_preview
        {
            mailx_core::NotificationRecovery::Preview
        } else {
            recovery
        };
        auth.prepare_notifications(recovery)
            .and_then(|_| auth.prepare_push_grants(push_recovery))
            .map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
        let notifications = Notifications::new(Arc::clone(auth), settings.clone());
        if !snapshot.stored
            || settings.notification_recovery() != mailx_core::NotificationRecovery::Intact
        {
            snapshot = settings.update(snapshot.settings)?;
        }
        let ai = Arc::new(AiService::new(settings.clone(), secrets.clone(), mail_dir));
        let body_store = Arc::new(BodyTokenStore::default());
        let (sse_tx, _) = broadcast::channel::<SsePayload>(SSE_CHANNEL_CAPACITY);
        let sse_tx = Arc::new(Mutex::new(Some(sse_tx)));
        let sse_seq = Arc::new(AtomicU64::new(0));

        let tx_for_events = sse_tx.clone();
        let seq_for_events = Arc::clone(&sse_seq);
        let body_for_events = Arc::clone(&body_store);
        let broadcast: Broadcast = Box::new(move |event: &CoreEvent, routes| {
            if let CoreEvent::AccountRemoved(removed) = event {
                body_for_events.revoke_account(&removed.account_id);
            }
            if let Some((name, payload)) = serialize_core_event(event)
                && let Ok(slot) = tx_for_events.lock()
                && let Some(sender) = slot.as_ref()
            {
                let id = seq_for_events.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = sender.send(SsePayload {
                    id,
                    event: name.to_owned(),
                    data: payload,
                    routes,
                });
            }
        });

        let events: Events = Arc::new(RuntimeEvents {
            notifications: Arc::downgrade(&notifications),
            broadcast,
        });

        // A browser may retry its first save after the server restarts.
        let oldest_editor = chrono::Utc::now()
            - chrono::Duration::seconds(crate::auth::REMEMBERED_SESSION_TTL_SECS);
        let core = MailxCore::open_with_options(
            mail_dir,
            secrets,
            tokio_handle,
            events.clone(),
            CoreOpenOptions {
                database_binding: Some(instance_id),
                retain_blank_drafts_since: Some(oldest_editor),
                pause_sending: true,
            },
        )?;
        core.attach_settings_store(settings.clone());
        let mail = &snapshot.settings.mail;
        core.set_mark_read_on_archive_or_delete(mail.mark_read_on_archive_or_delete);
        core.set_unread_counts_main_list_only(mail.unread_counts_main_list_only);
        let _ = core.set_sync_window(mail.sync_window);
        core.set_sync_interval(mail.sync_interval);
        let _ = core.set_offline_window(mail.offline_window, snapshot.revision);

        let open_drafts = Arc::new(OpenDrafts::default());
        let mcp_activity = McpActivityLog::new();
        let tools = Arc::new(build_tools(
            core.clone(),
            settings.clone(),
            Arc::clone(&open_drafts),
            mcp_activity.clone(),
        ));

        Ok(Arc::new(Self {
            core,
            notifications,
            settings,
            ai,
            tools,
            mcp_activity,
            assistant: Mutex::new(None),
            events,
            body_store,
            staged_images: StagedImageCache::default(),
            open_drafts,
            sse_tx,
            sse_seq,
        }))
    }

    pub fn subscribe_sse(&self) -> broadcast::Receiver<SsePayload> {
        self.sse_tx
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(broadcast::Sender::subscribe))
            .unwrap_or_else(|| broadcast::channel(1).1)
    }

    pub fn emit_sse(&self, event_name: &str, data: Value) {
        if let Ok(slot) = self.sse_tx.lock()
            && let Some(sender) = slot.as_ref()
        {
            let seq = self.sse_seq.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = sender.send(SsePayload {
                id: seq,
                event: event_name.to_owned(),
                data,
                routes: None,
            });
        }
    }

    pub fn request_neighbor_prefetch(self: &Arc<Self>, email_id: String) {
        let runtime = Arc::downgrade(self);
        self.core.request_neighbor_prefetch(email_id, move |ids| {
            if let Some(runtime) = runtime.upgrade() {
                runtime.emit_sse("mailx://inbox-bodies-cached", serde_json::json!(ids));
            }
        });
    }

    pub fn settings_snapshot(&self) -> Option<SettingsSnapshot> {
        self.settings.get().ok()
    }

    pub fn mcp_enabled(&self) -> bool {
        self.settings
            .get()
            .is_ok_and(|snap| snap.settings.mcp.enabled)
    }

    pub fn mcp_allow_trash(&self) -> bool {
        self.settings
            .get()
            .is_ok_and(|snap| snap.settings.mcp.enabled && snap.settings.mcp.allow_trash)
    }

    pub fn mcp_read_html(&self) -> bool {
        self.settings
            .get()
            .is_ok_and(|snap| snap.settings.mcp.enabled && snap.settings.mcp.read_html)
    }

    pub fn mcp_excluded_accounts(&self) -> Result<Vec<String>, AppError> {
        self.settings
            .get()
            .map(|snap| snap.settings.mcp.excluded_accounts)
    }

    pub(crate) fn set_inline_draft(&self, editor: Uuid, sequence: u64, draft_id: Option<Uuid>) {
        self.open_drafts
            .report(editor, sequence, draft_id, Instant::now());
    }

    pub fn assistant(&self) -> Result<Assistant, AppError> {
        let mut slot = self
            .assistant
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.clone());
        }
        let created = Assistant::new(
            self.core.clone(),
            self.ai.clone(),
            self.settings.clone(),
            build_tools(
                self.core.clone(),
                self.settings.clone(),
                Arc::clone(&self.open_drafts),
                self.mcp_activity.clone(),
            ),
            self.events.clone(),
        )
        .without_local_files();
        *slot = Some(created.clone());
        Ok(created)
    }

    pub async fn run_blocking<T, F>(self: &Arc<Self>, op: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&MailxCore) -> Result<T, AppError> + Send + 'static,
    {
        let core = self.core.clone();
        tokio::task::spawn_blocking(move || op(&core))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub async fn run_settings<T, F>(self: &Arc<Self>, op: F) -> Result<T, AppError>
    where
        T: Send + 'static,
        F: FnOnce(&SettingsStore) -> Result<T, AppError> + Send + 'static,
    {
        let store = self.settings.clone();
        tokio::task::spawn_blocking(move || op(&store))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub(crate) fn close_clients(&self) {
        self.notifications.stop();
        // A browser observing the end of its stream must already have lost
        // access to documents prepared by this runtime.
        self.body_store.revoke_all();
        if let Ok(mut slot) = self.sse_tx.lock() {
            slot.take();
        }
    }

    pub(crate) async fn finish_shutdown(&self) -> bool {
        let stopped = self.notifications.drain().await;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.core.shutdown_idle() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // Settling OAuth also stops the send workers. Capture the delivery
        // state first so cancellation cannot be mistaken for a clean drain.
        let drained = self.core.shutdown_idle();
        if !drained {
            eprintln!(
                "[mailx-server] outbox still active at shutdown. Check pending deliveries after restart."
            );
        }
        if let Err(err) = self.core.settle_oauth_authorizations().await {
            eprintln!("[mailx-server] OAuth shutdown failed: {:?}", err.code);
            return false;
        }
        drained && stopped
    }
}

fn serialize_core_event(event: &CoreEvent) -> Option<(&'static str, Value)> {
    let payload = match event {
        CoreEvent::Sync(state) => serde_json::to_value(state).ok()?,
        CoreEvent::FlagWriteBack(written) => serde_json::to_value(written).ok()?,
        CoreEvent::MailStateChanged(change) => serde_json::to_value(change).ok()?,
        CoreEvent::Deletions(deleted) => serde_json::to_value(deleted).ok()?,
        CoreEvent::Moves(moved) => serde_json::to_value(moved).ok()?,
        CoreEvent::Previews(previews) => serde_json::to_value(previews).ok()?,
        CoreEvent::BodyDownloadProgress(progress) => serde_json::to_value(progress).ok()?,
        CoreEvent::SentCopies(changed) => serde_json::to_value(changed).ok()?,
        CoreEvent::Outbox(change) => serde_json::to_value(change).ok()?,
        CoreEvent::AccountRemoved(removed) => serde_json::to_value(removed).ok()?,
        CoreEvent::DraftChanged(change) => serde_json::to_value(change).ok()?,
        CoreEvent::NewMail(mail) => serde_json::to_value(mail).ok()?,
        CoreEvent::Assistant(ev) => serde_json::to_value(ev).ok()?,
        CoreEvent::AssistantConversationsChanged(changed) => serde_json::to_value(changed).ok()?,
        CoreEvent::Backfill(tasks) => serde_json::to_value(tasks).ok()?,
        CoreEvent::SnoozeDue(due) => serde_json::to_value(due).ok()?,
        CoreEvent::RemindersDue(due) => serde_json::to_value(due).ok()?,
        CoreEvent::E2eeSync(changed) => serde_json::to_value(changed).ok()?,
        CoreEvent::OfflineDownload(progress) => serde_json::to_value(progress).ok()?,
        CoreEvent::FolderTransfer(progress) => serde_json::to_value(progress).ok()?,
    };
    Some((event.wire_name(), payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_ordered_per_tab_and_abandoned_editors_expire() {
        let editors = OpenDrafts::default();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let now = Instant::now();
        editors.report(a, 1, Some(first), now);
        editors.report(b, 1, Some(second), now);
        editors.report(a, 3, Some(first), now);
        editors.report(a, 2, None, now);
        assert!(editors.contains(&first.to_string(), now));
        assert!(editors.contains(&second.to_string(), now));

        let later = now + Duration::from_secs(90);
        editors.report(a, 4, Some(second), later);
        editors.report(b, 3, None, later);
        editors.report(b, 2, Some(first), later);
        assert!(!editors.contains(&first.to_string(), later));
        assert!(editors.contains(&second.to_string(), now + EDITOR_TIMEOUT));
        assert!(!editors.contains(&second.to_string(), later + EDITOR_TIMEOUT));
    }
}
