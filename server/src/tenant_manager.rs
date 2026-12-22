//! Per-user `MailxCore` runtime lifecycle manager (`TenantManager`).
//!
//! Enforces strict physical multi-tenant isolation under `/data/users/<user_id>/` (UUID v4 only,
//! canonicalized within `/data/users/`), per-user AEAD `EncryptedVaultStore`, isolated SSE
//! `broadcast::Sender` so User A's events never cross into User B's stream, per-user async
//! initialization locks, `MAILX_MAX_ACTIVE_USERS` + `MAILX_IDLE_EVICT_SECS` eviction, and
//! ordered graceful shutdown on `SIGTERM`/`SIGINT`.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex, OnceLock, RwLock, Weak,
    atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

use chrono::Utc;
use mailx_core::secrets::SecretStore;
use mailx_core::tools::{ToolAudit, ToolCallRecord, Tools};
use mailx_core::{
    AiService, AppError, Assistant, CoreEvent, ErrorCode, Events, MailxCore, SettingsSnapshot,
    SettingsStore, SupportedLocale,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::body_server::BodyTokenStore;
use crate::config::ServerConfig;
use crate::secret_store::EncryptedVaultStore;

const SSE_CHANNEL_CAPACITY: usize = 256;
const MAX_STAGED_PREVIEWS: usize = 64;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SsePayload {
    pub id: u64,
    pub event: String,
    pub data: Value,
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
    user_id: String,
}

impl ToolAudit for ServerToolAudit {
    fn record(&self, call: &ToolCallRecord) {
        eprintln!(
            "[mailx-server:mcp] user={} tool={} ok={}",
            self.user_id,
            call.tool_id,
            call.error.is_none()
        );
    }
}

fn inline_draft_matches(slot: &Arc<Mutex<Option<Uuid>>>, draft_id: &str) -> bool {
    slot.lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|u| u.hyphenated().to_string() == draft_id)
}

fn build_user_tools(
    core: MailxCore,
    settings: Arc<SettingsStore>,
    inline_draft: Arc<Mutex<Option<Uuid>>>,
    user_id: &str,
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
    .with_draft_open_check(move |draft_id| inline_draft_matches(&inline_draft, draft_id))
    .without_local_filesystem()
    .with_audit(Arc::new(ServerToolAudit {
        user_id: user_id.to_owned(),
    }))
}

pub struct UserRuntime {
    pub user_id: String,
    #[cfg_attr(not(test), allow(dead_code))]
    pub user_dir: PathBuf,
    pub core: MailxCore,
    pub settings: Arc<SettingsStore>,
    pub ai: Arc<AiService>,
    pub tools: Arc<Tools>,
    assistant: Mutex<Option<Assistant>>,
    events: Events,
    pub body_store: Arc<BodyTokenStore>,
    pub staged_images: StagedImageCache,
    inline_draft: Arc<Mutex<Option<Uuid>>>,
    sse_tx: Arc<Mutex<Option<broadcast::Sender<SsePayload>>>>,
    sse_seq: Arc<AtomicU64>,
    active_sse_clients: Arc<AtomicUsize>,
    last_active: AtomicI64,
    last_shrunk_active: AtomicI64,
}

const SOFT_IDLE_SHRINK_SECS: u64 = 300;

impl UserRuntime {
    pub fn touch(&self) {
        self.last_active
            .store(Utc::now().timestamp(), Ordering::Relaxed);
    }

    pub fn last_active_unix(&self) -> i64 {
        self.last_active.load(Ordering::Relaxed)
    }

    pub fn subscribe_sse(&self) -> (broadcast::Receiver<SsePayload>, OwnedSseGuard) {
        self.touch();
        self.active_sse_clients.fetch_add(1, Ordering::AcqRel);
        let receiver = self
            .sse_tx
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(broadcast::Sender::subscribe))
            // A request can race eviction after it has obtained the runtime.
            .unwrap_or_else(|| broadcast::channel(1).1);
        (
            receiver,
            OwnedSseGuard {
                counter: Arc::clone(&self.active_sse_clients),
            },
        )
    }

    pub fn active_sse_count(&self) -> usize {
        self.active_sse_clients.load(Ordering::Acquire)
    }

    fn idle_evictable(&self, cutoff: i64, stale_sse_cutoff: i64) -> bool {
        let last_active = self.last_active_unix();
        (last_active <= stale_sse_cutoff || (last_active <= cutoff && self.active_sse_count() == 0))
            && self.core.shutdown_idle()
    }

    fn should_shrink_memory(&self, shrink_cutoff: i64) -> Option<i64> {
        let last_active = self.last_active_unix();
        if last_active <= shrink_cutoff
            && self.last_shrunk_active.load(Ordering::Acquire) < last_active
        {
            Some(last_active)
        } else {
            None
        }
    }

    fn mark_shrunk(&self, shrunk_for_active: i64) {
        self.last_shrunk_active
            .fetch_max(shrunk_for_active, Ordering::Release);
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

    pub fn set_inline_draft(&self, draft_id: Option<Uuid>) {
        if let Ok(mut guard) = self.inline_draft.lock() {
            *guard = draft_id;
        }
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
            build_user_tools(
                self.core.clone(),
                self.settings.clone(),
                Arc::clone(&self.inline_draft),
                &self.user_id,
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
        self.touch();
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
        self.touch();
        let store = self.settings.clone();
        tokio::task::spawn_blocking(move || op(&store))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    async fn graceful_stop(&self) {
        if let Ok(mut slot) = self.sse_tx.lock() {
            slot.take();
        }
        self.body_store.revoke_all();
        self.core.begin_shutdown();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.core.shutdown_idle() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let _ = self.core.settle_oauth_authorizations().await;
    }
}

pub struct OwnedSseGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for OwnedSseGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub enum TenantError {
    InvalidUserId,
    ServerBusy,
    ShuttingDown,
    Core(AppError),
}

impl TenantError {
    pub fn into_app_error(self) -> AppError {
        match self {
            Self::InvalidUserId => AppError::validation("userId"),
            Self::ServerBusy | Self::ShuttingDown => AppError::new(ErrorCode::CoreNotReady),
            Self::Core(err) => err,
        }
    }
}

pub struct TenantManager {
    config: Arc<ServerConfig>,
    users_root_canonical: PathBuf,
    runtimes: RwLock<HashMap<String, Arc<UserRuntime>>>,
    init_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    capacity_lock: tokio::sync::Mutex<()>,
    shutting_down: AtomicBool,
}

impl TenantManager {
    pub fn new(config: Arc<ServerConfig>) -> Result<Arc<Self>, String> {
        let users_dir = config.users_dir();
        fs::create_dir_all(&users_dir).map_err(|e| {
            format!(
                "failed to create users directory '{}': {e}",
                users_dir.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&users_dir, fs::Permissions::from_mode(0o700));
        }
        let users_root_canonical = users_dir.canonicalize().map_err(|e| {
            format!(
                "canonicalize users directory '{}': {e}",
                users_dir.display()
            )
        })?;

        let manager = Arc::new(Self {
            config,
            users_root_canonical,
            runtimes: RwLock::new(HashMap::new()),
            init_locks: Mutex::new(HashMap::new()),
            capacity_lock: tokio::sync::Mutex::new(()),
            shutting_down: AtomicBool::new(false),
        });

        Self::spawn_idle_evictor(Arc::clone(&manager));
        Ok(manager)
    }

    pub fn config(&self) -> &Arc<ServerConfig> {
        &self.config
    }

    pub fn get_if_open(&self, user_id: &str) -> Option<Arc<UserRuntime>> {
        let canonical_uid = validate_uuid_v4_user_id(user_id).ok()?;
        self.runtimes
            .read()
            .ok()
            .and_then(|map| map.get(&canonical_uid).cloned())
    }

    fn user_init_lock(
        &self,
        canonical_uid: &str,
    ) -> Result<Arc<tokio::sync::Mutex<()>>, TenantError> {
        let mut locks = self
            .init_locks
            .lock()
            .map_err(|_| TenantError::Core(AppError::new(ErrorCode::Internal)))?;
        Ok(locks
            .entry(canonical_uid.to_owned())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone())
    }

    pub fn find_runtime_for_body_token(
        &self,
        email_id: &str,
        document_token: &str,
    ) -> Option<Arc<UserRuntime>> {
        let guard = self.runtimes.read().ok()?;
        for runtime in guard.values() {
            if runtime.body_store.owns_token(email_id, document_token) {
                return Some(Arc::clone(runtime));
            }
        }
        None
    }

    pub async fn get_or_open(&self, user_id: &str) -> Result<Arc<UserRuntime>, TenantError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(TenantError::ShuttingDown);
        }
        let canonical_uid = validate_uuid_v4_user_id(user_id)?;

        if let Ok(map) = self.runtimes.read()
            && let Some(existing) = map.get(&canonical_uid)
        {
            existing.touch();
            return Ok(Arc::clone(existing));
        }

        let user_lock = self.user_init_lock(&canonical_uid)?;
        let _init_guard = user_lock.lock().await;

        if self.shutting_down.load(Ordering::Acquire) {
            return Err(TenantError::ShuttingDown);
        }
        if let Ok(map) = self.runtimes.read()
            && let Some(existing) = map.get(&canonical_uid)
        {
            existing.touch();
            return Ok(Arc::clone(existing));
        }

        // Serialize capacity check + tenant admission so concurrent logins cannot exceed
        // MAILX_MAX_ACTIVE_USERS or reopen an evicted tenant before graceful_stop completes.
        let _cap_guard = self.capacity_lock.lock().await;
        self.evict_one_if_at_capacity(&canonical_uid).await?;

        let user_dir = self.prepare_isolated_user_dir(&canonical_uid)?;
        let master_key = *self.config.master_key;
        let tokio_handle = tokio::runtime::Handle::current();
        let uid_for_open = canonical_uid.clone();

        let opened = tokio::task::spawn_blocking(move || -> Result<Arc<UserRuntime>, AppError> {
            let secrets: Arc<dyn SecretStore> = Arc::new(
                EncryptedVaultStore::new(&master_key, &uid_for_open, &user_dir)
                    .map_err(|_| AppError::new(ErrorCode::SecretStoreUnavailable))?,
            );
            let settings = Arc::new(SettingsStore::open_with_locale(
                &user_dir,
                SupportedLocale::ZhCn,
            )?);
            if let Ok(snap) = settings.get()
                && !snap.stored
            {
                let _ = settings.update(snap.settings);
            }
            let ai = Arc::new(AiService::new(settings.clone(), secrets.clone(), &user_dir));
            let body_store = Arc::new(BodyTokenStore::new(uid_for_open.clone()));
            let (sse_tx, _) = broadcast::channel::<SsePayload>(SSE_CHANNEL_CAPACITY);
            let sse_tx = Arc::new(Mutex::new(Some(sse_tx)));
            let sse_seq = Arc::new(AtomicU64::new(0));

            let tx_for_events = sse_tx.clone();
            let seq_for_events = Arc::clone(&sse_seq);
            let body_for_events = Arc::clone(&body_store);
            let runtime_slot = Arc::new(OnceLock::<Weak<UserRuntime>>::new());
            let events: Events = Arc::new(move |event: &CoreEvent| {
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
                    });
                }
            });

            let core = MailxCore::open_with_tuning(
                &user_dir,
                secrets,
                tokio_handle,
                events.clone(),
                mailx_core::StorageTuning::multi_tenant_server(),
            )?;
            core.attach_settings_store(settings.clone());
            if let Ok(snap) = settings.get() {
                core.set_mark_read_on_archive_or_delete(
                    snap.settings.mail.mark_read_on_archive_or_delete,
                );
                core.set_unread_counts_main_list_only(
                    snap.settings.mail.unread_counts_main_list_only,
                );
                let _ = core.set_sync_window(snap.settings.mail.sync_window);
                let _ = core.set_offline_window(snap.settings.mail.offline_window, snap.revision);
            }

            let inline_draft_ref = Arc::new(Mutex::new(None::<Uuid>));
            let tools = Arc::new(build_user_tools(
                core.clone(),
                settings.clone(),
                Arc::clone(&inline_draft_ref),
                &uid_for_open,
            ));

            let runtime = Arc::new(UserRuntime {
                user_id: uid_for_open,
                user_dir,
                core,
                settings,
                ai,
                tools,
                assistant: Mutex::new(None),
                events,
                body_store,
                staged_images: StagedImageCache::default(),
                inline_draft: inline_draft_ref,
                sse_tx,
                sse_seq,
                active_sse_clients: Arc::new(AtomicUsize::new(0)),
                last_active: AtomicI64::new(Utc::now().timestamp()),
                last_shrunk_active: AtomicI64::new(0),
            });
            let _ = runtime_slot.set(Arc::downgrade(&runtime));
            Ok(runtime)
        })
        .await
        .map_err(|_| TenantError::Core(AppError::new(ErrorCode::Internal)))?
        .map_err(TenantError::Core)?;

        if let Ok(mut map) = self.runtimes.write() {
            map.insert(canonical_uid, Arc::clone(&opened));
        }
        Ok(opened)
    }

    async fn evict_one_if_at_capacity(&self, opening_uid: &str) -> Result<(), TenantError> {
        let idle_secs = self.config.idle_evict_secs;
        let stale_sse_cutoff =
            (idle_secs > 0).then(|| eviction_cutoff(Utc::now().timestamp(), idle_secs));
        let candidates = {
            let Ok(map) = self.runtimes.read() else {
                return Err(TenantError::Core(AppError::new(ErrorCode::Internal)));
            };
            if map.len() < self.config.max_active_users {
                return Ok(());
            }
            let mut list: Vec<_> = map
                .iter()
                .filter_map(|(uid, rt)| {
                    let has_sse = rt.active_sse_count() > 0;
                    let last_active = rt.last_active_unix();
                    (uid != opening_uid
                        && (!has_sse
                            || stale_sse_cutoff.is_some_and(|cutoff| last_active <= cutoff))
                        && rt.core.shutdown_idle())
                    .then(|| (uid.clone(), has_sse, last_active))
                })
                .collect();
            // Try idle tenants without streams first, then the oldest stale SSE tenant.
            list.sort_by_key(|(_, has_sse, ts)| (*has_sse, *ts));
            list
        };

        for (victim_uid, had_sse, _) in candidates {
            let Ok(victim_lock) = self.user_init_lock(&victim_uid) else {
                continue;
            };
            let Ok(_victim_init_guard) = victim_lock.try_lock_owned() else {
                continue;
            };
            let removed = {
                let Ok(mut map) = self.runtimes.write() else {
                    return Err(TenantError::Core(AppError::new(ErrorCode::Internal)));
                };
                if map.len() < self.config.max_active_users {
                    return Ok(());
                }
                let still_idle = map.get(&victim_uid).is_some_and(|rt| {
                    (rt.active_sse_count() == 0
                        || (had_sse
                            && stale_sse_cutoff
                                .is_some_and(|cutoff| rt.last_active_unix() <= cutoff)))
                        && rt.core.shutdown_idle()
                });
                if still_idle {
                    map.remove(&victim_uid)
                } else {
                    None
                }
            };
            if let Some(rt) = removed {
                rt.graceful_stop().await;
                drop(rt);
                return Ok(());
            }
        }
        Err(TenantError::ServerBusy)
    }

    fn spawn_idle_evictor(manager: Arc<Self>) {
        let idle_secs = manager.config.idle_evict_secs;
        if idle_secs == 0 {
            return;
        }
        let stale_sse_secs = idle_secs.saturating_mul(2).max(3600);
        let manager = Arc::downgrade(&manager);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(30));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let Some(manager) = manager.upgrade() else {
                    break;
                };
                if manager.shutting_down.load(Ordering::Acquire) {
                    break;
                }
                let now = Utc::now().timestamp();
                manager
                    .evict_idle(
                        eviction_cutoff(now, idle_secs),
                        eviction_cutoff(now, stale_sse_secs),
                    )
                    .await;
                manager
                    .shrink_idle_memory(eviction_cutoff(now, SOFT_IDLE_SHRINK_SECS))
                    .await;
            }
        });
    }

    async fn shrink_idle_memory(&self, shrink_cutoff: i64) {
        let targets: Vec<(Arc<UserRuntime>, i64)> = self
            .runtimes
            .read()
            .ok()
            .map(|map| {
                map.values()
                    .filter_map(|rt| {
                        rt.should_shrink_memory(shrink_cutoff)
                            .map(|last_active| (Arc::clone(rt), last_active))
                    })
                    .collect()
            })
            .unwrap_or_default();

        for (rt, last_active) in targets {
            let rt_for_task = Arc::clone(&rt);
            let _ = tokio::task::spawn_blocking(move || {
                rt_for_task.core.shrink_memory();
                rt_for_task.mark_shrunk(last_active);
            })
            .await;
        }
    }

    async fn evict_idle(&self, cutoff: i64, stale_sse_cutoff: i64) {
        let idle_uids: Vec<String> = self
            .runtimes
            .read()
            .ok()
            .map(|map| {
                map.iter()
                    .filter(|(_, rt)| rt.idle_evictable(cutoff, stale_sse_cutoff))
                    .map(|(uid, _)| uid.clone())
                    .collect()
            })
            .unwrap_or_default();

        for uid in idle_uids {
            let Ok(user_lock) = self.user_init_lock(&uid) else {
                continue;
            };
            let _user_init_guard = user_lock.lock().await;
            let removed = self.runtimes.write().ok().and_then(|mut map| {
                if map
                    .get(&uid)
                    .is_some_and(|rt| rt.idle_evictable(cutoff, stale_sse_cutoff))
                {
                    map.remove(&uid)
                } else {
                    None
                }
            });
            if let Some(rt) = removed {
                rt.graceful_stop().await;
            }
        }
    }

    pub async fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let drained: Vec<Arc<UserRuntime>> = self
            .runtimes
            .write()
            .ok()
            .map(|mut map| map.drain().map(|(_, rt)| rt).collect())
            .unwrap_or_default();
        for rt in drained {
            rt.graceful_stop().await;
            drop(rt);
        }
    }

    fn prepare_isolated_user_dir(&self, canonical_uid: &str) -> Result<PathBuf, TenantError> {
        let candidate = self.users_root_canonical.join(canonical_uid);
        fs::create_dir_all(&candidate)
            .map_err(|_| TenantError::Core(AppError::new(ErrorCode::StorageUnavailable)))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700));
        }
        let resolved = candidate
            .canonicalize()
            .map_err(|_| TenantError::Core(AppError::new(ErrorCode::StorageUnavailable)))?;
        if !resolved.starts_with(&self.users_root_canonical)
            || resolved.parent() != Some(self.users_root_canonical.as_path())
        {
            return Err(TenantError::InvalidUserId);
        }
        Ok(resolved)
    }
}

fn eviction_cutoff(now: i64, age_secs: u64) -> i64 {
    now.saturating_sub(i64::try_from(age_secs).unwrap_or(i64::MAX))
}

pub fn validate_uuid_v4_user_id(raw: &str) -> Result<String, TenantError> {
    let parsed = Uuid::parse_str(raw.trim()).map_err(|_| TenantError::InvalidUserId)?;
    let formatted = parsed.hyphenated().to_string();
    if formatted != raw.trim() {
        return Err(TenantError::InvalidUserId);
    }
    Ok(formatted)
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
        CoreEvent::E2eeSync(changed) => serde_json::to_value(changed).ok()?,
        CoreEvent::OfflineDownload(progress) => serde_json::to_value(progress).ok()?,
        CoreEvent::FolderTransfer(progress) => serde_json::to_value(progress).ok()?,
    };
    Some((event.wire_name(), payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn test_manager(dir: &Path, max_users: &str) -> Arc<TenantManager> {
        let cfg = ServerConfig::from_lookup(|k| match k {
            "MAILX_DATA_DIR" => Some(dir.to_string_lossy().into_owned()),
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            "MAILX_MAX_ACTIVE_USERS" => Some(max_users.to_owned()),
            _ => None,
        })
        .unwrap();
        TenantManager::new(Arc::new(cfg)).unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn soft_idle_memory_shrink_runs_once_per_activity_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(
            ServerConfig::from_lookup(|k| match k {
                "MAILX_DATA_DIR" => Some(dir.path().to_string_lossy().into_owned()),
                "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
                "MAILX_IDLE_EVICT_SECS" => Some("0".to_owned()),
                _ => None,
            })
            .unwrap(),
        );
        let mgr = TenantManager::new(cfg).unwrap();
        let uid = Uuid::new_v4().hyphenated().to_string();
        let rt = mgr.get_or_open(&uid).await.unwrap();

        let now = Utc::now().timestamp();
        let cutoff = eviction_cutoff(now, SOFT_IDLE_SHRINK_SECS);
        let past = cutoff - 60;
        rt.last_active.store(past, Ordering::Release);
        assert_eq!(rt.should_shrink_memory(cutoff), Some(past));
        mgr.shrink_idle_memory(cutoff).await;
        assert_eq!(rt.last_shrunk_active.load(Ordering::Acquire), past);
        assert_eq!(rt.should_shrink_memory(cutoff), None);

        // Fresh activity allows shrinking again after the next idle window.
        let newer = past + 10;
        rt.last_active.store(newer, Ordering::Release);
        assert_eq!(rt.should_shrink_memory(cutoff), Some(newer));

        mgr.shutdown_all().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn idle_eviction_waits_longer_for_sse_and_closes_stale_streams() {
        let dir = tempfile::tempdir().unwrap();
        let manager = test_manager(dir.path(), "3");
        let regular = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        let connected = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        let stale = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        let (mut connected_rx, _connected_guard) = connected.subscribe_sse();
        let (mut stale_rx, _stale_guard) = stale.subscribe_sse();
        let now = Utc::now().timestamp();
        regular.last_active.store(now - 1800, Ordering::Relaxed);
        connected.last_active.store(now - 3599, Ordering::Relaxed);
        stale.last_active.store(now - 3600, Ordering::Relaxed);
        let stale_id = stale.user_id.clone();
        let stale_weak = Arc::downgrade(&stale);
        drop(stale);

        manager.evict_idle(now - 1800, now - 3600).await;

        assert!(manager.get_if_open(&regular.user_id).is_none());
        assert!(manager.get_if_open(&connected.user_id).is_some());
        assert!(matches!(
            connected_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        assert!(manager.get_if_open(&stale_id).is_none());
        assert!(matches!(
            stale_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        ));
        assert!(stale_weak.upgrade().is_none());
        assert!(manager.get_or_open(&stale_id).await.is_ok());
        manager.shutdown_all().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn capacity_eviction_prefers_no_sse_then_uses_oldest_idle_sse() {
        let dir = tempfile::tempdir().unwrap();
        let manager = test_manager(dir.path(), "3");
        let oldest = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        let newer = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        let regular = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        let (mut oldest_rx, _oldest_guard) = oldest.subscribe_sse();
        let (mut newer_rx, _newer_guard) = newer.subscribe_sse();
        let now = Utc::now().timestamp();
        oldest.last_active.store(now - 2000, Ordering::Relaxed);
        newer.last_active.store(now - 1800, Ordering::Relaxed);
        let recent = manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();
        assert!(manager.get_if_open(&regular.user_id).is_none());
        assert!(manager.get_if_open(&oldest.user_id).is_some());
        let (_recent_rx, _recent_guard) = recent.subscribe_sse();

        manager
            .get_or_open(&Uuid::new_v4().to_string())
            .await
            .unwrap();

        assert!(manager.get_if_open(&oldest.user_id).is_none());
        assert!(matches!(
            oldest_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        ));
        assert!(manager.get_if_open(&newer.user_id).is_some());
        assert!(matches!(
            newer_rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        manager.shutdown_all().await;
    }

    #[test]
    fn path_traversal_and_non_uuid_user_ids_are_rejected() {
        assert!(validate_uuid_v4_user_id("../etc/passwd").is_err());
        assert!(validate_uuid_v4_user_id("1001").is_err());
        let valid = Uuid::new_v4().hyphenated().to_string();
        assert_eq!(validate_uuid_v4_user_id(&valid).unwrap(), valid);
        assert!(validate_uuid_v4_user_id(&valid.to_uppercase()).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn multi_user_runtimes_stay_physically_and_sse_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(
            ServerConfig::from_lookup(|k| match k {
                "MAILX_DATA_DIR" => Some(dir.path().to_string_lossy().into_owned()),
                "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
                _ => None,
            })
            .unwrap(),
        );
        let mgr = TenantManager::new(cfg).unwrap();
        let uid_a = Uuid::new_v4().hyphenated().to_string();
        let uid_b = Uuid::new_v4().hyphenated().to_string();

        assert!(mgr.get_if_open(&uid_a).is_none());
        let rt_a = mgr.get_or_open(&uid_a).await.unwrap();
        let rt_b = mgr.get_or_open(&uid_b).await.unwrap();
        assert!(mgr.get_if_open(&uid_a).is_some());

        assert_ne!(rt_a.user_dir, rt_b.user_dir);
        assert!(rt_a.user_dir.join("mailx.sqlite3").is_file());
        assert!(rt_b.user_dir.join("mailx.sqlite3").is_file());

        let (mut rx_a, _guard_a) = rt_a.subscribe_sse();
        let (mut rx_b, _guard_b) = rt_b.subscribe_sse();
        rt_a.emit_sse("mailx://drafts", serde_json::json!({"draftId": "secret-a"}));
        rt_a.events.emit(&CoreEvent::Backfill(Vec::new()));
        let first_ev = rx_a.try_recv().unwrap();
        let second_ev = rx_a.try_recv().unwrap();
        assert!(first_ev.id >= 1);
        assert_eq!(second_ev.id, first_ev.id + 1);
        assert!(rx_b.try_recv().is_err());

        mgr.shutdown_all().await;
    }

    #[allow(dead_code)]
    fn _assert_path_ref(_p: &Path) {}
}
