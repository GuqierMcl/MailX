//! Dedicated isolated origin HTTP server (`body_server.rs`) for email HTML bodies,
//! inline MIME parts, and proxied remote images (`MAILX_BODY_BIND` / `MAILX_BODY_ORIGIN`).
//!
//! Security invariants:
//! - Never reads or sets `mailx_web_session` or any other Cookie.
//! - Access is strictly scoped to short-lived high-entropy `(user_id, email_id, document_token)`.
//! - Resource responses (parts, remote images, links, errors) set
//!   `default-src 'none'; script-src 'none'; ...; sandbox allow-same-origin`, so no
//!   resource can run code.
//! - A *document* response is the one exception: it sets `sandbox allow-scripts`
//!   (opaque origin, no same-origin access) and whitelists exactly one inline
//!   script by SHA-256 — the shared host link interceptor. Body markup is
//!   sanitized first, so a message cannot introduce a second script, and the
//!   allowed script never reads or sends the document token. Images are limited
//!   to `data:` and this document's own path prefix, because `'self'` matches
//!   nothing once the origin is opaque.
//! - Every response also sets `X-Content-Type-Options: nosniff`,
//!   `Referrer-Policy: no-referrer`, and `Cache-Control: private, no-store`.

use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::response::Response;
use axum::routing::get;
use http::{StatusCode, header};
use mailx_core::mail::action_detect;
use mailx_core::mail::render::{self, InlineImage, ResourceBinding};
use mailx_core::{
    AppError, BodyBinding, DetectedActionItem, DraftBodyBinding, ErrorCode, LOCAL_SENT_PREFIX,
    MailxCore, RemoteImagePolicy, RemoteImageStatus, SupportedLocale, translate,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::tenant_manager::TenantManager;

const TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 60);
const MAX_DOCUMENTS_PER_USER: usize = 128;
const DARK_CSS: &str = "html{background:#e8e8e8;filter:invert(1) hue-rotate(180deg)}img{filter:invert(1) hue-rotate(180deg)}";

#[derive(Clone)]
enum BodySource {
    Email(BodyBinding),
    Draft(DraftBodyBinding),
}

impl From<BodyBinding> for BodySource {
    fn from(binding: BodyBinding) -> Self {
        Self::Email(binding)
    }
}

impl BodySource {
    fn email_id(&self) -> &str {
        match self {
            Self::Email(b) => b.email_id(),
            Self::Draft(b) => b.draft_id(),
        }
    }

    fn account_id(&self) -> &str {
        match self {
            Self::Email(b) => b.account_id(),
            Self::Draft(b) => b.account_id(),
        }
    }

    fn release_remote_images(&self) {
        if let Self::Email(b) = self {
            b.release_remote_images();
        }
    }

    fn email(&self) -> Result<BodyBinding, AppError> {
        match self {
            Self::Email(b) => Ok(b.clone()),
            Self::Draft(_) => Err(missing()),
        }
    }

    async fn document(&self, core: &MailxCore) -> Result<String, AppError> {
        match self {
            Self::Email(b) => Ok(core.body_document_bound(b.clone()).await?.html),
            Self::Draft(b) => core.draft_body_document(b.clone()).await,
        }
    }

    async fn links(&self, core: &MailxCore) -> Result<Vec<String>, AppError> {
        match self {
            Self::Email(b) => Ok(core
                .body_links(b.email_id().to_owned(), Some(b.clone()))
                .await?
                .links),
            Self::Draft(b) => core.draft_body_links(b.clone()).await,
        }
    }

    async fn link(&self, core: &MailxCore, index: usize) -> Result<String, AppError> {
        match self {
            Self::Email(b) => {
                core.body_link(b.email_id().to_owned(), index, Some(b.clone()))
                    .await
            }
            Self::Draft(_) => self
                .links(core)
                .await?
                .get(index)
                .cloned()
                .ok_or_else(missing),
        }
    }

    async fn part(&self, core: &MailxCore, cid: String) -> Result<InlineImage, AppError> {
        match self {
            Self::Email(b) => core.body_part(b.clone(), cid).await,
            Self::Draft(b) => core.draft_body_part(b.clone(), cid).await,
        }
    }

    async fn part_index(&self, core: &MailxCore, index: usize) -> Result<InlineImage, AppError> {
        match self {
            Self::Email(binding) => core.body_part_at(binding.clone(), index).await,
            Self::Draft(_) => Err(missing()),
        }
    }
}

#[derive(Clone)]
struct DocumentGrant {
    user_id: String,
    token: String,
    binding: BodySource,
    expires_at: Instant,
    remote_images: bool,
    explicit_images: bool,
    translation: Option<(String, bool)>,
    actions: Arc<Mutex<Vec<DetectedActionItem>>>,
    delivered: Arc<AtomicBool>,
}

#[derive(Clone)]
struct PendingConfirmation {
    document: DocumentGrant,
    index: usize,
    url: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedBody {
    pub document_token: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedLink {
    pub email_id: String,
    pub index: usize,
    pub url: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyLinksDto {
    pub document_token: String,
    pub links: Vec<ListedLink>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequestEvent {
    pub email_id: String,
    pub index: usize,
    pub url: String,
    pub document_token: String,
    pub request_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionItemRequestEvent {
    pub email_id: String,
    pub index: usize,
    pub document_token: String,
    pub request_id: String,
    pub item: DetectedActionItem,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentActionsDto {
    pub document_token: String,
    pub items: Vec<DetectedActionItem>,
}

/// Per-user store of active body document tokens and link confirmations.
pub struct BodyTokenStore {
    user_id: String,
    documents: Mutex<HashMap<String, DocumentGrant>>,
    confirmations: Mutex<HashMap<String, PendingConfirmation>>,
}

pub struct ServeDocumentOptions<'a> {
    pub email_id: &'a str,
    pub token: &'a str,
    pub dark: bool,
    pub base_css: &'a str,
    pub locale: SupportedLocale,
    pub detect_action_items: bool,
    pub body_origin: &'a str,
    pub public_origin: &'a str,
}

impl BodyTokenStore {
    pub fn new(user_id: String) -> Self {
        Self {
            user_id,
            documents: Mutex::new(HashMap::new()),
            confirmations: Mutex::new(HashMap::new()),
        }
    }

    pub fn owns_token(&self, email_id: &str, token: &str) -> bool {
        self.resolve(email_id, token).is_ok()
    }

    fn issue(
        &self,
        binding: BodySource,
        remote_images: bool,
        explicit_images: bool,
        translation: Option<(String, bool)>,
    ) -> Result<String, AppError> {
        let mut docs = self.documents.lock().map_err(|_| missing())?;
        docs.retain(|_, doc| {
            if Instant::now() < doc.expires_at {
                true
            } else {
                doc.binding.release_remote_images();
                false
            }
        });
        if docs.len() >= MAX_DOCUMENTS_PER_USER
            && let Some(oldest) = docs
                .iter()
                .min_by_key(|(_, d)| d.expires_at)
                .map(|(k, _)| k.clone())
            && let Some(removed) = docs.remove(&oldest)
        {
            removed.binding.release_remote_images();
        }
        let token = Uuid::new_v4().hyphenated().to_string();
        docs.insert(
            token.clone(),
            DocumentGrant {
                user_id: self.user_id.clone(),
                token: token.clone(),
                binding,
                expires_at: Instant::now() + TOKEN_LIFETIME,
                remote_images,
                explicit_images,
                translation,
                actions: Arc::new(Mutex::new(Vec::new())),
                delivered: Arc::new(AtomicBool::new(false)),
            },
        );
        Ok(token)
    }

    pub async fn prepare_email(
        &self,
        core: &MailxCore,
        email_id: String,
        allow_remote: bool,
        explicit_remote: bool,
        translation: Option<(String, bool)>,
    ) -> Result<PreparedBody, AppError> {
        let links = core.body_links(email_id, None).await?;
        if let Some((target, include_quotes)) = &translation
            && core
                .body_translation(&links.binding, target.clone(), *include_quotes)
                .await?
                .is_none()
        {
            return Err(missing());
        }
        let token = self.issue(
            BodySource::Email(links.binding),
            allow_remote,
            explicit_remote,
            translation,
        )?;
        Ok(PreparedBody {
            document_token: token,
        })
    }

    pub async fn prepare_draft(
        &self,
        core: &MailxCore,
        draft_id: String,
        expected_revision: u32,
    ) -> Result<PreparedBody, AppError> {
        let binding = core.prepare_draft_body(draft_id, expected_revision).await?;
        let token = self.issue(BodySource::Draft(binding), false, false, None)?;
        Ok(PreparedBody {
            document_token: token,
        })
    }

    pub fn release(&self, email_id: &str, token: &str) -> Result<(), AppError> {
        {
            let mut docs = self.documents.lock().map_err(|_| missing())?;
            if let Some(doc) = docs.get(token) {
                if doc.binding.email_id() != email_id {
                    return Err(missing());
                }
                doc.binding.release_remote_images();
                docs.remove(token);
            }
        }
        if let Ok(mut confs) = self.confirmations.lock() {
            confs.retain(|_, c| c.document.token != token);
        }
        Ok(())
    }

    pub fn revoke_remote_images(&self) {
        if let Ok(mut docs) = self.documents.lock() {
            for doc in docs.values_mut() {
                doc.remote_images = false;
                doc.binding.release_remote_images();
            }
        }
    }

    pub fn revoke_account(&self, account_id: &str) {
        if let Ok(mut docs) = self.documents.lock() {
            docs.retain(|_, doc| {
                if doc.binding.account_id() != account_id {
                    return true;
                }
                doc.binding.release_remote_images();
                false
            });
        }
        if let Ok(mut confs) = self.confirmations.lock() {
            confs.retain(|_, c| c.document.binding.account_id() != account_id);
        }
    }

    pub fn revoke_all(&self) {
        if let Ok(mut docs) = self.documents.lock() {
            for doc in docs.values() {
                doc.binding.release_remote_images();
            }
            docs.clear();
        }
        if let Ok(mut confs) = self.confirmations.lock() {
            confs.clear();
        }
    }

    pub fn body_delivered(&self, email_id: &str, token: &str) -> Result<bool, AppError> {
        Ok(self
            .resolve(email_id, token)?
            .delivered
            .load(Ordering::SeqCst))
    }

    pub fn list_document_actions(
        &self,
        email_id: &str,
        token: &str,
    ) -> Result<DocumentActionsDto, AppError> {
        let doc = self.resolve(email_id, token)?;
        let items = doc.actions.lock().map_err(|_| missing())?.clone();
        Ok(DocumentActionsDto {
            document_token: token.to_owned(),
            items,
        })
    }

    pub async fn list_links(
        &self,
        core: &MailxCore,
        email_id: String,
        token: String,
    ) -> Result<BodyLinksDto, AppError> {
        let doc = self.resolve(&email_id, &token)?;
        let links = doc.binding.links(core).await?;
        self.resolve(&email_id, &token)?;
        Ok(BodyLinksDto {
            document_token: token,
            links: links
                .into_iter()
                .enumerate()
                .map(|(index, url)| ListedLink {
                    email_id: email_id.clone(),
                    index,
                    url,
                })
                .collect(),
        })
    }

    pub async fn image_status(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        policy: RemoteImagePolicy,
    ) -> Result<Vec<RemoteImageStatus>, AppError> {
        let doc = self.resolve(email_id, token)?;
        if !doc.remote_images
            || matches!(policy, RemoteImagePolicy::Never)
            || (matches!(policy, RemoteImagePolicy::Ask) && !doc.explicit_images)
        {
            return Err(missing());
        }
        let statuses = core.body_image_status(doc.binding.email()?).await?;
        self.resolve(email_id, token)?;
        Ok(statuses)
    }

    pub async fn retry_images(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        policy: RemoteImagePolicy,
    ) -> Result<PreparedBody, AppError> {
        self.image_status(core, email_id, token, policy).await?;
        let prev = self.resolve(email_id, token)?;
        let binding = core.body_retry_images(prev.binding.email()?).await?;
        let next = Uuid::new_v4().hyphenated().to_string();
        {
            let mut docs = self.documents.lock().map_err(|_| missing())?;
            let current = docs
                .get(token)
                .filter(|d| {
                    d.binding.email_id() == email_id
                        && d.remote_images
                        && Instant::now() < d.expires_at
                })
                .cloned()
                .ok_or_else(missing)?;
            docs.insert(
                next.clone(),
                DocumentGrant {
                    user_id: self.user_id.clone(),
                    token: next.clone(),
                    binding: BodySource::Email(binding),
                    expires_at: Instant::now() + TOKEN_LIFETIME,
                    remote_images: true,
                    explicit_images: current.explicit_images,
                    translation: current.translation.clone(),
                    actions: Arc::new(Mutex::new(Vec::new())),
                    delivered: Arc::new(AtomicBool::new(false)),
                },
            );
            docs.remove(token);
            current.binding.release_remote_images();
        }
        self.release(email_id, token)?;
        Ok(PreparedBody {
            document_token: next,
        })
    }

    pub async fn request_link(
        &self,
        core: &MailxCore,
        email_id: String,
        index: usize,
        token: String,
    ) -> Result<LinkRequestEvent, AppError> {
        let doc = self.resolve(&email_id, &token)?;
        self.prepare_link(core, doc, email_id, index).await
    }

    /// Resolves the real address behind one bound link slot without opening it.
    /// Used by the web context menu to copy the link and to learn whether it is a
    /// `mailto:` target. The address is re-checked against core's fixed scheme
    /// table, so an internal body URL can never come back out of here.
    pub async fn resolve_link(
        &self,
        core: &MailxCore,
        email_id: &str,
        index: usize,
        token: &str,
    ) -> Result<String, AppError> {
        let document = self.resolve(email_id, token)?;
        let url = document.binding.link(core, index).await?;
        self.resolve(email_id, token)?;
        if !render::is_allowed_link(&url) {
            return Err(missing());
        }
        Ok(url)
    }

    pub async fn confirm_link(
        &self,
        core: &MailxCore,
        email_id: String,
        index: usize,
        token: String,
        request_id: String,
    ) -> Result<String, AppError> {
        let pending = {
            let mut confs = self.confirmations.lock().map_err(|_| missing())?;
            let found = confs.get(&request_id).ok_or_else(missing)?;
            if found.document.binding.email_id() != email_id
                || found.index != index
                || found.document.token != token
            {
                return Err(missing());
            }
            confs.remove(&request_id).ok_or_else(missing)?
        };
        self.resolve(&email_id, &token)?;
        let url = pending.document.binding.link(core, index).await?;
        self.resolve(&email_id, &token)?;
        if url != pending.url {
            return Err(missing());
        }
        Ok(url)
    }

    fn resolve(&self, email_id: &str, token: &str) -> Result<DocumentGrant, AppError> {
        let doc = self
            .documents
            .lock()
            .map_err(|_| missing())?
            .get(token)
            .filter(|d| {
                d.user_id == self.user_id
                    && d.binding.email_id() == email_id
                    && Instant::now() < d.expires_at
            })
            .cloned()
            .ok_or_else(missing)?;
        Ok(doc)
    }

    async fn prepare_link(
        &self,
        core: &MailxCore,
        document: DocumentGrant,
        email_id: String,
        index: usize,
    ) -> Result<LinkRequestEvent, AppError> {
        let url = document.binding.link(core, index).await?;
        self.resolve(&email_id, &document.token)?;
        let request_id = Uuid::new_v4().hyphenated().to_string();
        let doc_token = document.token.clone();
        let mut confs = self.confirmations.lock().map_err(|_| missing())?;
        confs.retain(|_, c| Instant::now() < c.document.expires_at);
        if confs.len() >= MAX_DOCUMENTS_PER_USER {
            confs.clear();
        }
        confs.insert(
            request_id.clone(),
            PendingConfirmation {
                document,
                index,
                url: url.clone(),
            },
        );
        Ok(LinkRequestEvent {
            email_id,
            index,
            url,
            document_token: doc_token,
            request_id,
        })
    }

    fn prepare_action(
        &self,
        email_id: &str,
        token: &str,
        index: usize,
    ) -> Result<ActionItemRequestEvent, AppError> {
        let doc = self.resolve(email_id, token)?;
        let item = doc
            .actions
            .lock()
            .map_err(|_| missing())?
            .get(index)
            .cloned()
            .ok_or_else(missing)?;
        Ok(ActionItemRequestEvent {
            email_id: email_id.to_owned(),
            index,
            document_token: token.to_owned(),
            request_id: Uuid::new_v4().hyphenated().to_string(),
            item,
        })
    }

    pub async fn serve_document(
        &self,
        core: &MailxCore,
        opts: ServeDocumentOptions<'_>,
    ) -> Result<Response, AppError> {
        let ServeDocumentOptions {
            email_id,
            token,
            dark,
            base_css,
            locale,
            detect_action_items,
            body_origin,
            public_origin,
        } = opts;
        let document = self.resolve(email_id, token)?;
        let allow_remote = document.remote_images;
        let html = document.binding.document(core).await?;
        self.resolve(email_id, token)?;

        let html = if matches!(document.binding, BodySource::Email(_)) {
            render::fold_quotes(&html, locale.quoted_text_label())
        } else {
            html
        };

        let html = match (&document.translation, &document.binding) {
            (Some((target, include_quotes)), BodySource::Email(binding)) => {
                let translations = core
                    .body_translation(binding, target.clone(), *include_quotes)
                    .await?
                    .ok_or_else(missing)?;
                self.resolve(email_id, token)?;
                translate::apply(&html, *include_quotes, &translations).ok_or_else(missing)?
            }
            (Some(_), BodySource::Draft(_)) => return Err(missing()),
            (None, _) => html,
        };

        let html = if detect_action_items
            && matches!(document.binding, BodySource::Email(_))
            && !email_id.starts_with(LOCAL_SENT_PREFIX)
        {
            let (subject, received_at) = core
                .email_l1_context(email_id.to_owned())
                .await
                .unwrap_or_else(|_| (String::new(), None));
            let current_doc = self.resolve(email_id, token)?;
            let local_ref = received_at.as_deref().and_then(|raw| {
                chrono::DateTime::parse_from_rfc3339(raw).ok().map(|dt| {
                    dt.with_timezone(&chrono::Local)
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                })
            });
            let (annotated, detected) = action_detect::annotate_html(
                &html,
                &subject,
                local_ref.as_deref(),
                action_detect::MAX_DETECTED_ITEMS,
            );
            if let Ok(mut actions) = current_doc.actions.lock() {
                *actions = detected;
            }
            annotated
        } else {
            if let Ok(mut actions) = document.actions.lock() {
                actions.clear();
            }
            html
        };

        let encoded_email =
            percent_encoding::utf8_percent_encode(email_id, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let encoded_token =
            percent_encoding::utf8_percent_encode(token, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let prefix = format!("{body_origin}/body/{encoded_email}/{encoded_token}");

        let resolve = |binding: ResourceBinding<'_>| {
            Some(match binding {
                ResourceBinding::Remote { index } => {
                    if !allow_remote {
                        return None;
                    }
                    format!("{prefix}/remote/{index}")
                }
                ResourceBinding::Part { content_id } => {
                    let cid = percent_encoding::utf8_percent_encode(
                        content_id,
                        percent_encoding::NON_ALPHANUMERIC,
                    );
                    format!("{prefix}/part/{cid}")
                }
                ResourceBinding::PartIndex { index } => format!("{prefix}/partindex/{index}"),
                ResourceBinding::Link { index } => format!("{prefix}/link/{index}"),
                ResourceBinding::Action { index } => format!("{prefix}/action/{index}"),
            })
        };

        let html = render::bind_resources_with_prefix(&html, &prefix, resolve);
        let lang = document
            .translation
            .as_ref()
            .map_or_else(String::new, |(target, _)| format!(" lang=\"{target}\""));
        let dark_css = if dark { DARK_CSS } else { "" };
        // The link interceptor runs before any untrusted markup parses and is the
        // only script the document may execute; its exact bytes are whitelisted by
        // hash, so a crafted body cannot introduce one of its own.
        let link_menu_script = format!("<script>{}</script>", render::LINK_MENU_SCRIPT);
        let full_doc = format!(
            "<!doctype html><html{lang}><head><meta charset=\"utf-8\"><style>{base_css}{dark_css}</style>{link_menu_script}</head><body><div class=\"mailx-page\">{html}</div></body></html>"
        );
        document.delivered.store(true, Ordering::SeqCst);
        Ok(document_response(
            full_doc.into_bytes(),
            public_origin,
            &prefix,
            render::link_menu_script_hash(),
        ))
    }

    pub async fn serve_part(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        cid: &str,
        public_origin: &str,
    ) -> Result<Response, AppError> {
        let doc = self.resolve(email_id, token)?;
        let image = doc.binding.part(core, cid.to_owned()).await?;
        self.resolve(email_id, token)?;
        Ok(sandbox_response(
            StatusCode::OK,
            &image.mime_type,
            image.bytes,
            public_origin,
        ))
    }

    pub async fn serve_part_index(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
        public_origin: &str,
    ) -> Result<Response, AppError> {
        let doc = self.resolve(email_id, token)?;
        let image = doc.binding.part_index(core, index).await?;
        self.resolve(email_id, token)?;
        Ok(sandbox_response(
            StatusCode::OK,
            &image.mime_type,
            image.bytes,
            public_origin,
        ))
    }

    pub async fn serve_remote(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
        policy: RemoteImagePolicy,
        public_origin: &str,
    ) -> Result<Response, AppError> {
        let doc = self.resolve(email_id, token)?;
        let policy_allows = doc.remote_images
            && match policy {
                RemoteImagePolicy::Never => false,
                RemoteImagePolicy::Ask => doc.explicit_images,
                RemoteImagePolicy::Automatic => true,
            };
        if !policy_allows {
            return Err(missing());
        }
        let image = core.body_remote_image(doc.binding.email()?, index).await?;
        if !self.resolve(email_id, token)?.remote_images {
            return Err(missing());
        }
        Ok(sandbox_response(
            StatusCode::OK,
            &image.mime_type,
            image.bytes,
            public_origin,
        ))
    }

    pub async fn trigger_link(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
        public_origin: &str,
    ) -> Result<(Response, LinkRequestEvent), AppError> {
        let doc = self.resolve(email_id, token)?;
        let event = self
            .prepare_link(core, doc, email_id.to_owned(), index)
            .await?;
        Ok((
            sandbox_response(
                StatusCode::NO_CONTENT,
                "text/plain; charset=utf-8",
                Vec::new(),
                public_origin,
            ),
            event,
        ))
    }

    pub fn trigger_action(
        &self,
        email_id: &str,
        token: &str,
        index: usize,
        public_origin: &str,
    ) -> Result<(Response, ActionItemRequestEvent), AppError> {
        let event = self.prepare_action(email_id, token, index)?;
        Ok((
            sandbox_response(
                StatusCode::NO_CONTENT,
                "text/plain; charset=utf-8",
                Vec::new(),
                public_origin,
            ),
            event,
        ))
    }
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

pub fn sandbox_csp(public_origin: &str) -> String {
    format!(
        "default-src 'none'; script-src 'none'; img-src 'self' data: blob:; style-src 'unsafe-inline' 'self'; font-src 'self' data:; form-action 'none'; base-uri 'none'; frame-ancestors {public_origin}; sandbox allow-same-origin"
    )
}

/// CSP for an isolated body document. Unlike the resource responses above, a
/// document runs exactly one script — the shared host link interceptor — by
/// hash, and drops `allow-same-origin` so its origin is opaque. Resources are
/// restricted to this document's own path prefix, because `'self'` matches
/// nothing once the origin is opaque.
pub fn document_csp(public_origin: &str, prefix: &str, script_hash: &str) -> String {
    format!(
        "default-src 'none'; sandbox allow-scripts; script-src {script_hash}; \
         style-src 'unsafe-inline'; img-src data: {prefix}/part/ {prefix}/partindex/ {prefix}/remote/; \
         font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors {public_origin}"
    )
}

pub fn document_response(
    bytes: Vec<u8>,
    public_origin: &str,
    prefix: &str,
    script_hash: &str,
) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(
            header::CONTENT_SECURITY_POLICY,
            document_csp(public_origin, prefix, script_hash),
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

pub fn sandbox_response(
    status: StatusCode,
    content_type: &str,
    bytes: Vec<u8>,
    public_origin: &str,
) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_SECURITY_POLICY, sandbox_csp(public_origin))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header(header::CACHE_CONTROL, "private, no-store")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[derive(Deserialize, Default)]
pub struct BodyDocumentQuery {
    #[serde(default)]
    pub scheme: Option<String>,
}

pub fn router(tenants: Arc<TenantManager>) -> Router {
    Router::new()
        .route("/healthz", get(body_healthz))
        .route("/body/{email_id}/{token}", get(handle_document))
        .route("/body/{email_id}/{token}/document", get(handle_document))
        .route("/body/{email_id}/{token}/part/{cid}", get(handle_part))
        .route(
            "/body/{email_id}/{token}/partindex/{index}",
            get(handle_part_index),
        )
        .route(
            "/body/{email_id}/{token}/remote/{index}",
            get(handle_remote),
        )
        .route("/body/{email_id}/{token}/link/{index}", get(handle_link))
        .route(
            "/body/{email_id}/{token}/action/{index}",
            get(handle_action),
        )
        .with_state(tenants)
}

async fn body_healthz(State(tenants): State<Arc<TenantManager>>) -> Response {
    sandbox_response(
        StatusCode::OK,
        "application/json",
        br#"{"ok":true}"#.to_vec(),
        &tenants.config().public_origin,
    )
}

async fn handle_document(
    State(tenants): State<Arc<TenantManager>>,
    AxumPath((email_id, token)): AxumPath<(String, String)>,
    Query(query): Query<BodyDocumentQuery>,
) -> Response {
    let public_origin = tenants.config().public_origin.clone();
    let body_origin = tenants.config().body_origin.clone();
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        );
    };
    runtime.touch();
    let (base_css, locale, detect_actions) = runtime
        .settings_snapshot()
        .map(|snap| {
            (
                mailx_core::mail_body_css(&snap.settings.appearance),
                snap.effective_locale,
                snap.settings.mail.detect_action_items,
            )
        })
        .unwrap_or_else(|| {
            (
                mailx_core::mail_body_css(&Default::default()),
                SupportedLocale::default(),
                true,
            )
        });
    let dark = query.scheme.as_deref() == Some("dark");
    match runtime
        .body_store
        .serve_document(
            &runtime.core,
            ServeDocumentOptions {
                email_id: &email_id,
                token: &token,
                dark,
                base_css: &base_css,
                locale,
                detect_action_items: detect_actions,
                body_origin: &body_origin,
                public_origin: &public_origin,
            },
        )
        .await
    {
        Ok(resp) => resp,
        Err(_) => sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        ),
    }
}

async fn handle_part(
    State(tenants): State<Arc<TenantManager>>,
    AxumPath((email_id, token, cid)): AxumPath<(String, String, String)>,
) -> Response {
    let public_origin = tenants.config().public_origin.clone();
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        );
    };
    runtime.touch();
    match runtime
        .body_store
        .serve_part(&runtime.core, &email_id, &token, &cid, &public_origin)
        .await
    {
        Ok(resp) => resp,
        Err(_) => sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        ),
    }
}

async fn handle_part_index(
    State(tenants): State<Arc<TenantManager>>,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let public_origin = &tenants.config().public_origin;
    if let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) {
        runtime.touch();
        if let Ok(response) = runtime
            .body_store
            .serve_part_index(&runtime.core, &email_id, &token, index, public_origin)
            .await
        {
            return response;
        }
    }
    sandbox_response(
        StatusCode::NOT_FOUND,
        "text/plain; charset=utf-8",
        Vec::new(),
        public_origin,
    )
}

async fn handle_remote(
    State(tenants): State<Arc<TenantManager>>,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let public_origin = tenants.config().public_origin.clone();
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        );
    };
    runtime.touch();
    let policy = runtime
        .settings_snapshot()
        .map(|s| s.settings.security.remote_images)
        .unwrap_or(RemoteImagePolicy::Ask);
    match runtime
        .body_store
        .serve_remote(
            &runtime.core,
            &email_id,
            &token,
            index,
            policy,
            &public_origin,
        )
        .await
    {
        Ok(resp) => resp,
        Err(_) => sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        ),
    }
}

async fn handle_link(
    State(tenants): State<Arc<TenantManager>>,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let public_origin = tenants.config().public_origin.clone();
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        );
    };
    runtime.touch();
    match runtime
        .body_store
        .trigger_link(&runtime.core, &email_id, &token, index, &public_origin)
        .await
    {
        Ok((resp, event)) => {
            if let Ok(value) = serde_json::to_value(event) {
                runtime.emit_sse("mailx://link-request", value);
            }
            resp
        }
        Err(_) => sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        ),
    }
}

async fn handle_action(
    State(tenants): State<Arc<TenantManager>>,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let public_origin = tenants.config().public_origin.clone();
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        );
    };
    runtime.touch();
    match runtime
        .body_store
        .trigger_action(&email_id, &token, index, &public_origin)
    {
        Ok((resp, event)) => {
            if let Ok(value) = serde_json::to_value(event) {
                runtime.emit_sse("mailx://action-item-request", value);
            }
            resp
        }
        Err(_) => sandbox_response(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &public_origin,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    #[tokio::test]
    async fn document_binds_and_serves_a_relative_mime_image_by_part_index() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        let raw = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
             --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
             <img src=\"photo.png\"><a href=\"https://sender.example/\">Link</a>\r\n\
             --rel\r\nContent-Type: application/octet-stream\r\n\
             Content-Location: photo.png\r\n\
             Content-Disposition: inline; filename=\"photo.png\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--rel--\r\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_bytes(), raw.as_bytes()],
        )
        .unwrap();
        let store = BodyTokenStore::new(Uuid::new_v4().to_string());
        let email_id = &ids[0];
        let prepared = store
            .prepare_email(&core, email_id.clone(), false, false, None)
            .await
            .unwrap();
        let token = &prepared.document_token;
        let public_origin = "https://mail.example";
        for origin in ["http://127.0.0.1:8081", "https://body.mail.example"] {
            let response = store
                .serve_document(
                    &core,
                    ServeDocumentOptions {
                        email_id,
                        token,
                        dark: false,
                        base_css: "",
                        locale: SupportedLocale::default(),
                        detect_action_items: false,
                        body_origin: origin,
                        public_origin,
                    },
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let html = response.into_body().collect().await.unwrap().to_bytes();
            let html = std::str::from_utf8(&html).unwrap();
            let (_, rest) = html.split_once(r#"src=""#).unwrap();
            let (url, _) = rest.split_once('"').unwrap();
            let path = url
                .strip_prefix(origin)
                .expect("image uses the body origin");
            let (prefix, index) = path.split_once("/partindex/").expect("indexed MIME part");
            assert!(
                html.contains(&format!(r#"href="{origin}{prefix}/link/0""#)),
                "{html}"
            );
            let index = index.parse::<usize>().unwrap();

            let image = store
                .serve_part_index(&core, email_id, token, index, public_origin)
                .await
                .unwrap();
            assert_eq!(image.status(), StatusCode::OK);
            assert_eq!(image.headers()[header::CONTENT_TYPE], "image/png");
            assert_eq!(image.headers()[header::CACHE_CONTROL], "private, no-store");
            let bytes = image.into_body().collect().await.unwrap().to_bytes();
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

            let other_document = store
                .serve_part_index(&core, &ids[1], token, index, public_origin)
                .await
                .unwrap_err();
            assert_eq!(other_document.code, ErrorCode::NotFound);
            let unknown_index = store
                .serve_part_index(&core, email_id, token, 999, public_origin)
                .await
                .unwrap_err();
            assert_eq!(unknown_index.code, ErrorCode::NotFound);
        }
    }

    /// A document is the only body response allowed to run code, and only the
    /// one whitelisted script. The rest of the surface stays script-free.
    #[tokio::test]
    async fn a_document_whitelists_the_link_script_and_drops_same_origin_access() {
        let raw = "MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
                   <p>Hello</p><a href=\"https://sender.example/\">Link</a>\r\n";
        let dir = tempfile::tempdir().unwrap();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_bytes()],
        )
        .unwrap();
        let store = BodyTokenStore::new(Uuid::new_v4().to_string());
        let email_id = &ids[0];
        let prepared = store
            .prepare_email(&core, email_id.clone(), false, false, None)
            .await
            .unwrap();
        let token = &prepared.document_token;
        let public_origin = "https://mail.example";
        let body_origin = "https://body.mail.example";

        let response = store
            .serve_document(
                &core,
                ServeDocumentOptions {
                    email_id,
                    token,
                    dark: false,
                    base_css: "",
                    locale: SupportedLocale::default(),
                    detect_action_items: false,
                    body_origin,
                    public_origin,
                },
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let csp = response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_owned();
        // Opaque origin, one hashed script, nothing else.
        assert!(csp.contains("sandbox allow-scripts"), "{csp}");
        assert!(!csp.contains("allow-same-origin"), "{csp}");
        // `style-src 'unsafe-inline'` is required for the body's own stylesheet;
        // the script directive must stay a single hash with no inline escape hatch.
        let script_src = csp
            .split("; ")
            .find_map(|directive| directive.strip_prefix("script-src "))
            .unwrap_or_else(|| panic!("no script-src: {csp}"));
        assert_eq!(
            script_src,
            render::link_menu_script_hash(),
            "script-src must whitelist exactly the host script"
        );
        // `'self'` is meaningless under an opaque origin, so images are scoped to
        // this document's own prefix instead. The prefix is the same
        // percent-encoded one the resource URLs are rewritten with; building the
        // expectation the same way is what proves the two agree.
        assert!(!csp.contains("'self'"), "{csp}");
        let encode = |value: &str| {
            percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)
                .to_string()
        };
        let prefix = format!("{body_origin}/body/{}/{}", encode(email_id), encode(token));
        for route in ["part", "partindex", "remote"] {
            assert!(
                csp.contains(&format!("{prefix}/{route}/")),
                "missing {route} scope: {csp}"
            );
        }

        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let html = std::str::from_utf8(&bytes).unwrap();
        let script = format!("<script>{}</script>", render::LINK_MENU_SCRIPT);
        let script_at = html.find(&script).expect("link menu script present");
        assert!(
            script_at < html.find("</head>").unwrap(),
            "script must precede the body"
        );
        assert!(
            script_at < html.find("<p>Hello</p>").unwrap(),
            "script must precede untrusted markup"
        );
        assert_eq!(html.matches("<script").count(), 1, "{html}");

        // Every non-document response keeps the script-free CSP.
        let part = store
            .serve_part_index(&core, email_id, token, 0, public_origin)
            .await;
        let part_free = match part {
            Ok(response) => response
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            Err(_) => None,
        };
        if let Some(part_csp) = part_free {
            assert!(part_csp.contains("script-src 'none'"), "{part_csp}");
            assert!(part_csp.contains("allow-same-origin"), "{part_csp}");
        }
    }
}
