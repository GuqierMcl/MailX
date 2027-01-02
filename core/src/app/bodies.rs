//! Host-only body resources. None of these contents or identities is an IPC DTO.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use super::MailxCore;
use crate::net::images::{ImageFetchError, ImageFetchFailure};
use crate::{
    AppError, ErrorCode,
    accounts::AccountService,
    mail::{
        filename::repair_attachment_name,
        render::{self, InlineImage, RemoteImageRole, RemoteImageSlot, SANITIZER_VERSION},
    },
    storage::bodies::{BodyIdentity, StoredBlob},
};

/// A host can retain this opaque value alongside a random document token. It
/// cannot construct a binding from an untrusted URL or frontend request.
#[derive(Clone)]
pub struct BodyBinding {
    linked: Option<std::sync::Arc<crate::storage::backup::reading::LinkedCopy>>,
    pub(super) identity: BodyIdentity,
    pub(super) raw: StoredBlob,
    pub(super) sanitizer_version: u32,
    remote_slots: Arc<OnceLock<Vec<RemoteImageSlot>>>,
    remote_images: Arc<Mutex<RemoteImages>>,
    remote_cancelled: tokio::sync::watch::Sender<bool>,
}

const MAX_REMOTE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const IMAGE_RETRY_COOLDOWN: Duration = Duration::from_secs(2);
/// A 1x1 transparent PNG served for images hidden by inline CSS (typically
/// tracking pixels), so the reader never contacts their remote host.
const HIDDEN_REMOTE_PIXEL_PNG: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];
/// How long a downloaded message image is reused without asking the sender again.
const REMOTE_IMAGE_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Default)]
struct RemoteImages {
    images: HashMap<String, InlineImage>,
    failures: HashMap<String, ImageFetchFailure>,
    requests: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    statuses: HashMap<usize, RemoteImageStatus>,
    last_retry: Option<Instant>,
    released: bool,
}

/// Safe diagnostics for the trusted reader. No source URL or response text.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
pub struct RemoteImageStatus {
    pub index: usize,
    /// First occurrence of this URL in the bound document.
    pub group: usize,
    pub role: RemoteImageRole,
    pub loading: bool,
    pub error: Option<ImageFetchError>,
}

fn remote_cache_key(binding: &BodyBinding, url: &str) -> String {
    // Account revision includes route and proxy policy changes. Never reuse the
    // previous global URL cache after introducing delegated proxy DNS.
    format!(
        "remote-v3:{}:{}:{}:{url}",
        binding.identity.account_id,
        binding.identity.mailbox_source_id,
        binding.identity.account_revision,
    )
}

fn unavailable<T>(_: T) -> ImageFetchError {
    ImageFetchError::Cancelled
}

fn hidden_remote_pixel() -> InlineImage {
    InlineImage {
        bytes: HIDDEN_REMOTE_PIXEL_PNG.to_vec(),
        mime_type: "image/png".into(),
    }
}

impl BodyBinding {
    pub fn account_id(&self) -> &str {
        &self.identity.account_id
    }

    pub fn email_id(&self) -> &str {
        &self.identity.message_id
    }

    /// Ends image reuse for this reading, including all clones and pending loads.
    pub fn release_remote_images(&self) {
        // Store cancellation even if nobody has subscribed yet. Pending
        // request/dial slots must not turn into new network work after release.
        self.remote_cancelled.send_replace(true);
        if let Ok(mut cache) = self.remote_images.lock() {
            cache.images.clear();
            cache.failures.clear();
            cache.requests.clear();
            cache.statuses.clear();
            cache.released = true;
        }
    }

    fn cached_remote_image(&self, url: &str) -> Result<Option<InlineImage>, AppError> {
        let cache = self.remote_images.lock().map_err(|_| internal())?;
        if cache.released {
            return Err(missing());
        }
        Ok(cache.images.get(url).cloned())
    }

    fn cache_remote_image(&self, url: String, image: &InlineImage) -> Result<(), ImageFetchError> {
        let mut cache = self.remote_images.lock().map_err(unavailable)?;
        if cache.released {
            return Err(ImageFetchError::Cancelled);
        }
        let retained: usize = cache.images.values().map(|image| image.bytes.len()).sum();
        if !cache.images.contains_key(&url) {
            // Every successful response remains available for a retry even if
            // the optional disk cache cannot retain it. Budget exhaustion is a
            // visible failure, never a silently uncached successful response.
            if image.bytes.len() > MAX_REMOTE_CACHE_BYTES.saturating_sub(retained) {
                cache.failures.insert(url, ImageFetchError::TooLarge.into());
                return Err(ImageFetchError::TooLarge);
            }
            cache.images.insert(url, image.clone());
        }
        Ok(())
    }

    fn start_image(
        &self,
        index: usize,
        group: usize,
        role: RemoteImageRole,
    ) -> Result<(), AppError> {
        let mut cache = self.remote_images.lock().map_err(|_| internal())?;
        if cache.released {
            return Err(missing());
        }
        cache.statuses.insert(
            index,
            RemoteImageStatus {
                index,
                group,
                role,
                loading: true,
                error: None,
            },
        );
        Ok(())
    }

    fn finish_image(&self, index: usize, error: Option<ImageFetchError>) {
        if let Ok(mut cache) = self.remote_images.lock()
            && let Some(status) = cache.statuses.get_mut(&index)
        {
            status.loading = false;
            status.error = error;
        }
    }

    fn remote_slots(&self, core: &MailxCore) -> Result<&[RemoteImageSlot], AppError> {
        // Recheck identity even on a cached lookup. Parsing happens once per
        // document, outside the account-service lock, only after an image request.
        let html = {
            let service = core.read_accounts()?;
            check(&service, self)?;
            if let Some(slots) = self.remote_slots.get() {
                return Ok(slots);
            }
            service
                .body_cache(&self.identity)?
                .and_then(|body| body.rendered.sanitized_html)
                .ok_or_else(missing)?
        };
        Ok(self
            .remote_slots
            .get_or_init(|| render::remote_image_slots(&html)))
    }
}

/// HTML is deliberately neither Debug nor Serialize. Serve only through the
/// isolated protocol, after resolving renderer-created DOM resource bindings.
pub struct BodyDocument {
    pub html: String,
    pub binding: BodyBinding,
}

/// Host-only numbered links retain the exact database order and an opaque
/// binding. This is not a serializable application DTO or an opener grant.
pub struct BodyLinks {
    pub links: Vec<String>,
    pub binding: BodyBinding,
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}
fn internal() -> AppError {
    AppError::new(ErrorCode::Internal)
}

pub(super) fn check_stamp(
    service: &AccountService,
    binding: &BodyBinding,
) -> Result<StoredBlob, AppError> {
    if let Some(expected) = &binding.linked
        && service.storage().reading_copy(binding.email_id())?.as_ref() != Some(expected.as_ref())
    {
        return Err(missing());
    }
    if binding.sanitizer_version != SANITIZER_VERSION {
        return Err(missing());
    }
    let Some((current, version, upgraded_from)) =
        service.body_stamp_with_upgrade(&binding.identity)?
    else {
        return Err(missing());
    };
    if version != binding.sanitizer_version
        || (current != binding.raw && upgraded_from.as_ref() != Some(&binding.raw))
    {
        return Err(missing());
    }
    Ok(current)
}

pub(super) fn check(service: &AccountService, binding: &BodyBinding) -> Result<(), AppError> {
    check_stamp(service, binding).map(|_| ())
}

/// `None` requests one local sanitizer refresh; missing/invisible bodies fail.
fn read_links(
    service: &AccountService,
    email_id: &str,
    binding: Option<&BodyBinding>,
) -> Result<Option<BodyLinks>, AppError> {
    let identity = service.body_identity(email_id)?;
    if let Some(binding) = binding {
        if binding.email_id() != email_id {
            return Err(missing());
        }
        check(service, binding)?;
    }
    let Some((raw, sanitizer_version)) = service.body_stamp(&identity)? else {
        return if binding.is_some() {
            Err(missing())
        } else {
            Ok(None)
        };
    };
    if sanitizer_version != SANITIZER_VERSION {
        return if binding.is_some() {
            Err(missing())
        } else {
            Ok(None)
        };
    }
    let links = service.body_links(&identity)?.ok_or_else(missing)?;
    // Dropping an invalid item would renumber every subsequent link. Reject the
    // whole list instead; confirmation must keep the original database indices.
    if links.iter().any(|url| !render::is_allowed_link(url)) {
        return Err(missing());
    }
    Ok(Some(BodyLinks {
        links,
        binding: BodyBinding {
            linked: service
                .storage()
                .reading_copy(&identity.message_id)?
                .map(std::sync::Arc::new),
            identity,
            raw,
            sanitizer_version,
            remote_slots: Arc::default(),
            remote_images: Arc::default(),
            remote_cancelled: tokio::sync::watch::channel(false).0,
        },
    }))
}

impl MailxCore {
    /// Enumerate already-cached links for a trusted host without loading HTML.
    /// An unbound outdated cache may rebuild locally; a supplied document binding
    /// must still be current and is never silently rebound. Missing bodies never download.
    pub async fn body_links(
        &self,
        email_id: String,
        binding: Option<BodyBinding>,
    ) -> Result<BodyLinks, AppError> {
        let read = || {
            let core = self.clone();
            let email_id = email_id.clone();
            let binding = binding.clone();
            tokio::task::spawn_blocking(move || {
                read_links(&*core.read_accounts()?, &email_id, binding.as_ref())
            })
        };
        if let Some(links) = read().await.map_err(|_| internal())?? {
            return Ok(links);
        }
        self.bodies.refresh(email_id.clone()).await?;
        read().await.map_err(|_| internal())??.ok_or_else(missing)
    }

    /// A URL read never authorizes a new download. Only already-cached bodies
    /// can be served; an older sanitizer version is rebuilt from the local blob.
    pub async fn body_document(&self, email_id: String) -> Result<BodyDocument, AppError> {
        self.bodies.refresh(email_id.clone()).await?;
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts()?;
            let identity = service.body_identity(&email_id)?;
            let body = service.body_cache(&identity)?.ok_or_else(missing)?;
            if body.sanitizer_version != SANITIZER_VERSION {
                return Err(missing());
            }
            Ok(BodyDocument {
                html: body.rendered.sanitized_html.ok_or_else(missing)?,
                binding: BodyBinding {
                    linked: service
                        .storage()
                        .reading_copy(&identity.message_id)?
                        .map(std::sync::Arc::new),
                    identity,
                    raw: body.raw,
                    sanitizer_version: body.sanitizer_version,
                    remote_slots: Arc::default(),
                    remote_images: Arc::default(),
                    remote_cancelled: tokio::sync::watch::channel(false).0,
                },
            })
        })
        .await
        .map_err(|_| internal())?
    }

    /// Serve a previously prepared document without refreshing or rebinding it.
    /// Identity validation and the HTML read share the account-service lock.
    pub async fn body_document_bound(
        &self,
        binding: BodyBinding,
    ) -> Result<BodyDocument, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts()?;
            let current_raw = check_stamp(&service, &binding)?;
            let body = service.body_cache(&binding.identity)?.ok_or_else(missing)?;
            if body.raw != current_raw || body.sanitizer_version != binding.sanitizer_version {
                return Err(missing());
            }
            Ok(BodyDocument {
                html: body.rendered.sanitized_html.ok_or_else(missing)?,
                binding,
            })
        })
        .await
        .map_err(|_| internal())?
    }

    /// The raw message behind a prepared document. Blocking file I/O that never
    /// holds the service mutex; a body replaced meanwhile is refused.
    pub(crate) fn body_raw_bound(&self, binding: &BodyBinding) -> Result<Vec<u8>, AppError> {
        let (blobs, raw) = {
            let service = self.read_accounts()?;
            (service.body_blobs(), check_stamp(&service, binding)?)
        };
        let raw = blobs.read(&raw)?;
        check(&*self.read_accounts()?, binding)?;
        Ok(raw)
    }

    /// Records why an add-on of the reader gave up; the message still shows.
    pub(crate) fn emit_diagnostic(&self, event: crate::diagnostics::DiagnosticEvent) {
        if let Some(sink) = self.events.diagnostics() {
            sink(event);
        }
    }

    pub async fn body_part(
        &self,
        binding: BodyBinding,
        content_id: String,
    ) -> Result<InlineImage, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let (blobs, raw, part) = {
                let service = core.read_accounts()?;
                check(&service, &binding)?;
                let (raw, part) = service
                    .body_part(&binding.identity, &content_id)?
                    .ok_or_else(missing)?;
                (service.body_blobs(), raw, part)
            };
            // Full decoding and filesystem I/O never hold the service mutex.
            let raw = blobs.read(&raw)?;
            let image =
                render::inline_image(&raw, part.part_index, &content_id).map_err(|_| missing())?;
            check(&*core.read_accounts()?, &binding)?;
            Ok(image)
        })
        .await
        .map_err(|_| internal())?
    }

    /// Serve a part referenced by its stable index instead of a Content-ID. Used
    /// for messages that name a related part by file name or Content-Location.
    pub async fn body_part_at(
        &self,
        binding: BodyBinding,
        part_index: usize,
    ) -> Result<InlineImage, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let (blobs, raw, part) = {
                let service = core.read_accounts()?;
                check(&service, &binding)?;
                let (raw, part) = service
                    .body_attachment(&binding.identity, part_index)?
                    .ok_or_else(missing)?;
                (service.body_blobs(), raw, part)
            };
            let raw = blobs.read(&raw)?;
            let image = render::inline_image_at(&raw, part.part_index).map_err(|_| missing())?;
            check(&*core.read_accounts()?, &binding)?;
            Ok(image)
        })
        .await
        .map_err(|_| internal())?
    }

    /// Returns the original `http(s)` URL for a remote image slot strictly from
    /// the local sanitized cache without making any network request.
    pub async fn body_remote_image_url(
        &self,
        binding: BodyBinding,
        index: usize,
    ) -> Result<String, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let slots = binding.remote_slots(&core)?;
            let url = slots
                .get(index)
                .map(|slot| slot.url.clone())
                .ok_or_else(missing)?;
            let parsed = url::Url::parse(&url).map_err(|_| missing())?;
            if !matches!(parsed.scheme(), "http" | "https")
                || parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
                || url.chars().any(char::is_control)
            {
                return Err(missing());
            }
            Ok(url)
        })
        .await
        .map_err(|_| internal())?
    }

    /// Best-effort original filename for a MIME inline part, used to suggest a
    /// save-as filename for body images.
    pub async fn body_part_filename(
        &self,
        binding: BodyBinding,
        cid: Option<String>,
        part_index: Option<usize>,
    ) -> Option<String> {
        let core = self.clone();
        let original_name = |part: render::RenderedPart| {
            let name = part.filename?;
            Some(repair_attachment_name(&name, &part.mime_type))
        };
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts().ok()?;
            check(&service, &binding).ok()?;
            if let Some(cid) = cid {
                let (_, part) = service.body_part(&binding.identity, &cid).ok()??;
                return original_name(part);
            }
            if let Some(index) = part_index {
                let (_, part) = service.body_attachment(&binding.identity, index).ok()??;
                return original_name(part);
            }
            None
        })
        .await
        .ok()
        .flatten()
    }

    pub async fn body_remote_image(
        &self,
        binding: BodyBinding,
        index: usize,
    ) -> Result<InlineImage, AppError> {
        self.body_remote_image_detailed(binding, index)
            .await
            .map_err(Into::into)
    }

    pub async fn body_remote_image_detailed(
        &self,
        binding: BodyBinding,
        index: usize,
    ) -> Result<InlineImage, ImageFetchError> {
        // A caller that drops this future mid-flight would otherwise leave the
        // image `loading` forever and block every later retry.
        struct DropGuard<'a> {
            binding: &'a BodyBinding,
            index: usize,
            finished: bool,
        }
        impl Drop for DropGuard<'_> {
            fn drop(&mut self) {
                if !self.finished {
                    self.binding
                        .finish_image(self.index, Some(ImageFetchError::Cancelled));
                }
            }
        }
        let mut guard = DropGuard {
            binding: &binding,
            index,
            finished: false,
        };
        let mut cancelled = binding.remote_cancelled.subscribe();
        let result = if *cancelled.borrow() {
            Err(ImageFetchFailure::from(ImageFetchError::Cancelled))
        } else {
            tokio::select! {
                biased;
                _ = cancelled.changed() => Err(ImageFetchFailure::from(ImageFetchError::Cancelled)),
                result = self.load_remote_image(&binding, index) => result,
            }
        };
        // Released bindings cannot regain status through a late completion.
        binding.finish_image(index, result.as_ref().err().map(|failure| failure.code));
        guard.finished = true;
        // One record per failed image group (later copies of the same URL share
        // the first slot's outcome); never a URL or any other remote detail.
        if let Some(failure) = result.as_ref().err()
            && failure.code != ImageFetchError::Cancelled
        {
            let role = binding.remote_images.lock().ok().and_then(|cache| {
                cache
                    .statuses
                    .get(&index)
                    .filter(|status| status.group == index)
                    .map(|status| status.role)
            });
            if let Some(role) = role
                && let Some(sink) = self.events.diagnostics()
            {
                sink(crate::diagnostics::DiagnosticEvent::RemoteImageFailure {
                    code: failure.code,
                    role,
                    content_type: failure.content_type,
                });
            }
        }
        result.map_err(|failure| failure.code)
    }

    /// A read-only snapshot for a trusted host, not for the mail iframe.
    pub async fn body_image_status(
        &self,
        binding: BodyBinding,
    ) -> Result<Vec<RemoteImageStatus>, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            check(&*core.read_accounts()?, &binding)?;
            let cache = binding.remote_images.lock().map_err(|_| internal())?;
            if cache.released {
                return Err(missing());
            }
            let mut statuses: Vec<_> = cache.statuses.values().cloned().collect();
            statuses.sort_by_key(|status| status.index);
            Ok(statuses)
        })
        .await
        .map_err(|_| internal())?
    }

    /// A trusted host can issue a fresh document token for this independent
    /// reading. Only failed resources become eligible for a new fetch; already
    /// successful images survive without relying on the optional disk cache.
    pub async fn body_retry_images(&self, binding: BodyBinding) -> Result<BodyBinding, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            check(&*core.read_accounts()?, &binding)?;
            let mut cache = binding.remote_images.lock().map_err(|_| internal())?;
            if cache.released || *binding.remote_cancelled.borrow() {
                return Err(missing());
            }
            if cache.statuses.values().any(|status| status.loading)
                || cache
                    .last_retry
                    .is_some_and(|last| last.elapsed() < IMAGE_RETRY_COOLDOWN)
            {
                return Err(AppError::validation("imageRetry"));
            }
            let now = Instant::now();
            cache.last_retry = Some(now);
            let images = RemoteImages {
                images: cache.images.clone(),
                statuses: cache
                    .statuses
                    .iter()
                    .filter(|(_, status)| status.error.is_none())
                    .map(|(&index, status)| (index, status.clone()))
                    .collect(),
                last_retry: Some(now),
                ..Default::default()
            };
            Ok(BodyBinding {
                linked: binding.linked.clone(),
                identity: binding.identity.clone(),
                raw: binding.raw.clone(),
                sanitizer_version: binding.sanitizer_version,
                remote_slots: binding.remote_slots.clone(),
                remote_images: Arc::new(Mutex::new(images)),
                remote_cancelled: tokio::sync::watch::channel(false).0,
            })
        })
        .await
        .map_err(|_| internal())?
    }

    async fn load_remote_image(
        &self,
        binding: &BodyBinding,
        index: usize,
    ) -> Result<InlineImage, ImageFetchFailure> {
        let core = self.clone();
        let saved = binding.clone();
        let (url, group, role, hidden_tracking) = tokio::task::spawn_blocking(move || {
            let slots = saved.remote_slots(&core)?;
            let slot = slots.get(index).ok_or_else(missing)?;
            // A skipped tracking pixel is never requested, so it must not claim
            // the group of a later visible image that shares its URL: that
            // would hide the visible image's failure from diagnostics.
            let group = slots[..index]
                .iter()
                .position(|other| !other.hidden_tracking && other.url == slot.url)
                .unwrap_or(index);
            Ok::<_, AppError>((slot.url.clone(), group, slot.role, slot.hidden_tracking))
        })
        .await
        .map_err(unavailable)?
        .map_err(unavailable)?;
        // Tracking pixels — a side at or below 2px, or a hidden `<img>` that
        // declares no visible size — cannot be seen. Do not contact their
        // remote host or surface a load failure.
        if hidden_tracking {
            if binding.remote_images.lock().map_err(unavailable)?.released {
                return Err(ImageFetchError::Cancelled.into());
            }
            return Ok(hidden_remote_pixel());
        }
        binding
            .start_image(index, group, role)
            .map_err(unavailable)?;
        let request = {
            let mut cache = binding.remote_images.lock().map_err(unavailable)?;
            if cache.released {
                return Err(ImageFetchError::Cancelled.into());
            }
            cache.requests.entry(url.clone()).or_default().clone()
        };
        let _request = request.lock().await;
        let verify_not_blocked = |core: MailxCore, saved: BodyBinding| async move {
            tokio::task::spawn_blocking(move || {
                let service = core.read_accounts().map_err(unavailable)?;
                check(&service, &saved).map_err(unavailable)?;
                if service
                    .is_message_sender_blocked(&saved.identity.message_id)
                    .map_err(unavailable)?
                {
                    return Err(ImageFetchError::Cancelled);
                }
                Ok(())
            })
            .await
            .map_err(unavailable)?
            .map_err(ImageFetchFailure::from)
        };
        if let Some(image) = binding.cached_remote_image(&url).map_err(unavailable)? {
            verify_not_blocked(self.clone(), binding.clone()).await?;
            return Ok(image);
        }
        if let Some(failure) = binding
            .remote_images
            .lock()
            .map_err(unavailable)?
            .failures
            .get(&url)
        {
            return Err(*failure);
        }
        let cache_key = remote_cache_key(binding, &url);
        if let Some(image) = self.images.get(&cache_key, REMOTE_IMAGE_TTL) {
            verify_not_blocked(self.clone(), binding.clone()).await?;
            binding.cache_remote_image(url, &image)?;
            return Ok(image);
        }
        let core = self.clone();
        let saved = binding.clone();
        let route = tokio::task::spawn_blocking(move || {
            let service = core.read_accounts().map_err(unavailable)?;
            check(&service, &saved).map_err(unavailable)?;
            if service
                .is_message_sender_blocked(&saved.identity.message_id)
                .map_err(unavailable)?
            {
                return Err(ImageFetchError::Cancelled);
            }
            service
                .image_route(&saved.identity.account_id)
                .map_err(|error| match error {
                    crate::accounts::sync_plan::PlanError::CredentialMissing
                    | crate::accounts::sync_plan::PlanError::CredentialUntrusted => {
                        ImageFetchError::Proxy
                    }
                    crate::accounts::sync_plan::PlanError::Account(_) => ImageFetchError::Cancelled,
                })
        })
        .await
        .map_err(unavailable)??;
        let image = match crate::net::images::fetch_detailed(&route, url.clone()).await {
            Ok(image) => image,
            Err(failure) => {
                let mut cache = binding.remote_images.lock().map_err(unavailable)?;
                if !cache.released {
                    cache.failures.insert(url, failure);
                }
                return Err(failure);
            }
        };
        verify_not_blocked(self.clone(), binding.clone()).await?;
        binding.cache_remote_image(url, &image)?;
        self.images.put(&cache_key, &image);
        Ok(image)
    }

    /// Protocol requests supply their opaque binding. The trusted confirmation
    /// command can omit it, but still re-reads identity, index and allowed scheme.
    pub async fn body_link(
        &self,
        email_id: String,
        index: usize,
        binding: Option<BodyBinding>,
    ) -> Result<String, AppError> {
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            let service = core.read_accounts()?;
            let identity = service.body_identity(&email_id)?;
            if let Some(binding) = binding {
                if binding.email_id() != email_id {
                    return Err(missing());
                }
                check(&service, &binding)?;
            }
            let stamp = service.body_stamp(&identity)?.ok_or_else(missing)?;
            if stamp.1 != SANITIZER_VERSION {
                return Err(missing());
            }
            service
                .body_link(&identity, index)?
                .filter(|url| render::is_allowed_link(url))
                .ok_or_else(missing)
        })
        .await
        .map_err(|_| internal())?
    }
}

#[cfg(test)]
mod tests;
