//! Dedicated isolated origin HTTP server (`body_server.rs`) for email HTML bodies,
//! inline MIME parts, and proxied remote images (`MAILX_BODY_BIND` / `MAILX_BODY_ORIGIN`).
//!
//! Security invariants:
//! - Never reads or sets `mailx_web_session` or any other Cookie.
//! - Access is strictly scoped to short-lived high-entropy `(user_id, email_id, document_token)`.
//! - Every response sets strict CSP (`default-src 'none'; script-src 'none'; img-src 'self' data: blob:;
//!   style-src 'unsafe-inline' 'self'; font-src 'self' data:; form-action 'none'; base-uri 'none';
//!   frame-ancestors <MAILX_PUBLIC_ORIGIN>; sandbox allow-same-origin`), `X-Content-Type-Options: nosniff`,
//!   `Referrer-Policy: no-referrer`, and `Cache-Control: private, no-store`.

use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::response::Response;
use axum::routing::get;
use http::{HeaderMap, StatusCode, header};
use mailx_core::mail::render::{self, ResourceBinding};
use mailx_core::mail::{
    BODY_TOKEN_LIFETIME, BodySource, action_detect, body_dark_css, prune_body_tokens,
};
use mailx_core::{
    AppError, DetectedActionItem, ErrorCode, LOCAL_SENT_PREFIX, MailxCore, RemoteImagePolicy,
    RemoteImageStatus, SupportedLocale, TranslationComparisonStyle, translate,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::config::ServerConfig;
use crate::tenant_manager::TenantManager;

const MAX_DOCUMENTS_PER_USER: usize = 128;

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
    pub bilingual: Option<TranslationComparisonStyle>,
    pub base_css: &'a str,
    pub locale: SupportedLocale,
    pub detect_action_items: bool,
    pub body_origin: &'a str,
    pub csp: &'a str,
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
        let now = Instant::now();
        prune_body_tokens(
            &mut docs,
            MAX_DOCUMENTS_PER_USER,
            now,
            |doc| doc.expires_at,
            |doc| doc.binding.release_remote_images(),
        );
        let token = Uuid::new_v4().hyphenated().to_string();
        docs.insert(
            token.clone(),
            DocumentGrant {
                user_id: self.user_id.clone(),
                token: token.clone(),
                binding,
                expires_at: now + BODY_TOKEN_LIFETIME,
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
        let sender_blocked = {
            let core = core.clone();
            let id_check = email_id.clone();
            tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id_check))
                .await
                .map_err(|_| missing())??
        };
        let allow_remote = allow_remote && !sender_blocked;
        let explicit_remote = explicit_remote && !sender_blocked;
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

    /// A decrypted OpenPGP message: no remote images, no translation.
    pub async fn prepare_openpgp(
        &self,
        core: &MailxCore,
        email_id: String,
    ) -> Result<PreparedBody, AppError> {
        let binding = core.prepare_openpgp_body(email_id).await?;
        let token = self.issue(BodySource::OpenPgp(binding), false, false, None)?;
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
        let sender_blocked = {
            let core = core.clone();
            let id_check = email_id.to_owned();
            tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id_check))
                .await
                .map_err(|_| missing())??
        };
        if sender_blocked {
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
                    expires_at: Instant::now() + BODY_TOKEN_LIFETIME,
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
            bilingual,
            base_css,
            locale,
            detect_action_items,
            body_origin,
            csp,
        } = opts;
        let document = self.resolve(email_id, token)?;
        document.delivered.store(false, Ordering::SeqCst);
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
                match bilingual {
                    Some(style) => translate::apply_bilingual(
                        &html,
                        *include_quotes,
                        &translations,
                        style,
                        Some(target.as_str()),
                    )
                    .ok_or_else(missing)?,
                    None => translate::apply(&html, *include_quotes, &translations)
                        .ok_or_else(missing)?,
                }
            }
            (Some(_), BodySource::Draft(_) | BodySource::OpenPgp(_)) => return Err(missing()),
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

        // Web documents run no script, so the notice explains without an action.
        let html = document
            .binding
            .explain_oversized_images(core, html, locale, false)
            .await;
        self.resolve(email_id, token)?;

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
        let lang = match (&document.translation, bilingual) {
            (Some((target, _)), None) => format!(" lang=\"{target}\""),
            _ => String::new(),
        };
        let dark_css = body_dark_css(dark);
        let full_doc = format!(
            "<!doctype html><html{lang}><head><meta charset=\"utf-8\"><style>{base_css}{dark_css}</style></head><body><div class=\"mailx-page\">{html}</div></body></html>"
        );
        document.delivered.store(true, Ordering::SeqCst);
        Ok(sandbox_response_with_csp(
            StatusCode::OK,
            "text/html; charset=utf-8",
            full_doc.into_bytes(),
            csp,
        ))
    }

    pub async fn serve_part(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        cid: &str,
        csp: &str,
    ) -> Result<Response, AppError> {
        let doc = self.resolve(email_id, token)?;
        let image = doc.binding.part(core, cid.to_owned()).await?;
        self.resolve(email_id, token)?;
        Ok(sandbox_response_with_csp(
            StatusCode::OK,
            &image.mime_type,
            image.bytes,
            csp,
        ))
    }

    pub async fn serve_part_index(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
        csp: &str,
    ) -> Result<Response, AppError> {
        let doc = self.resolve(email_id, token)?;
        let image = doc.binding.part_index(core, index).await?;
        self.resolve(email_id, token)?;
        Ok(sandbox_response_with_csp(
            StatusCode::OK,
            &image.mime_type,
            image.bytes,
            csp,
        ))
    }

    pub async fn serve_remote(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
        policy: RemoteImagePolicy,
        csp: &str,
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
        Ok(sandbox_response_with_csp(
            StatusCode::OK,
            &image.mime_type,
            image.bytes,
            csp,
        ))
    }

    pub async fn trigger_link(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
        csp: &str,
    ) -> Result<(Response, LinkRequestEvent), AppError> {
        let doc = self.resolve(email_id, token)?;
        let event = self
            .prepare_link(core, doc, email_id.to_owned(), index)
            .await?;
        Ok((
            sandbox_response_with_csp(
                StatusCode::NO_CONTENT,
                "text/plain; charset=utf-8",
                Vec::new(),
                csp,
            ),
            event,
        ))
    }

    pub fn trigger_action(
        &self,
        email_id: &str,
        token: &str,
        index: usize,
        csp: &str,
    ) -> Result<(Response, ActionItemRequestEvent), AppError> {
        let event = self.prepare_action(email_id, token, index)?;
        Ok((
            sandbox_response_with_csp(
                StatusCode::NO_CONTENT,
                "text/plain; charset=utf-8",
                Vec::new(),
                csp,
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

fn sanitize_host_authority(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('@')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains(';')
        || trimmed.contains(',')
        || trimmed.contains('%')
        || trimmed.contains('*')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let parsed = url::Url::parse(&format!("http://{trimmed}")).ok()?;
    if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    let host = match parsed.host()? {
        url::Host::Ipv4(ip) => ip.to_string(),
        url::Host::Ipv6(ip) => format!("[{ip}]"),
        url::Host::Domain(domain) => {
            if domain.is_empty()
                || domain.starts_with('.')
                || domain.ends_with('.')
                || !domain.split('.').all(|label| {
                    !label.is_empty()
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                })
            {
                return None;
            }
            domain.to_owned()
        }
    };
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

/// Computes the hardened CSP for `/body/*` responses:
/// - Explicit dual-origin mode (`MAILX_BODY_ORIGIN` set): keeps `sandbox allow-same-origin`
///   and restricts `frame-ancestors` to the configured public origin(s).
/// - Zero-config single-port mode (`body_origin` empty): emits opaque `sandbox` WITHOUT
///   `allow-same-origin` or `allow-scripts`, locking `img-src` to this server's own host
///   (plus `data:` and `blob:`) so external tracking pixels remain blocked.
pub fn resolve_body_csp(headers: &HeaderMap, config: &ServerConfig) -> String {
    let frame_ancestors = if config.public_origin_explicit {
        config.allowed_public_origins.join(" ")
    } else if config.separate_body_listener {
        config.public_origin.clone()
    } else {
        "'self'".to_owned()
    };

    if config.separate_body_listener {
        return sandbox_csp(&frame_ancestors);
    }

    let img_src = if config.public_origin_explicit {
        format!("{} data: blob:", config.allowed_public_origins.join(" "))
    } else if let Some(authority) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(sanitize_host_authority)
    {
        format!("https://{authority} http://{authority} data: blob:")
    } else {
        format!("{} data: blob:", config.public_origin)
    };

    format!(
        "default-src 'none'; script-src 'none'; img-src {img_src}; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors {frame_ancestors}; sandbox"
    )
}

pub fn sandbox_response_with_csp(
    status: StatusCode,
    content_type: &str,
    bytes: Vec<u8>,
    csp: &str,
) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_SECURITY_POLICY, csp)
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
    sandbox_response_with_csp(status, content_type, bytes, &sandbox_csp(public_origin))
}

#[derive(Deserialize, Default)]
pub struct BodyDocumentQuery {
    #[serde(default)]
    pub scheme: Option<String>,
    #[serde(default)]
    pub bilingual: Option<String>,
}

/// Mountable `/body/*` routes shared between the standalone body listener (dual-origin mode)
/// and the main HTTP router (zero-config single-port opaque-sandbox mode).
pub fn body_routes() -> Router<Arc<TenantManager>> {
    Router::new()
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
}

pub fn router(tenants: Arc<TenantManager>) -> Router {
    Router::new()
        .route("/healthz", get(body_healthz))
        .merge(body_routes())
        .with_state(tenants)
}

async fn body_healthz(State(tenants): State<Arc<TenantManager>>, headers: HeaderMap) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    sandbox_response_with_csp(
        StatusCode::OK,
        "application/json",
        br#"{"ok":true}"#.to_vec(),
        &csp,
    )
}

async fn handle_document(
    State(tenants): State<Arc<TenantManager>>,
    headers: HeaderMap,
    AxumPath((email_id, token)): AxumPath<(String, String)>,
    Query(query): Query<BodyDocumentQuery>,
) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    let body_origin = tenants.config().body_origin.clone();
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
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
    let bilingual = match query.bilingual.as_deref() {
        None => None,
        Some(raw) => match TranslationComparisonStyle::from_query(raw) {
            Some(style) => Some(style),
            None => {
                return sandbox_response_with_csp(
                    StatusCode::NOT_FOUND,
                    "text/plain; charset=utf-8",
                    Vec::new(),
                    &csp,
                );
            }
        },
    };
    match runtime
        .body_store
        .serve_document(
            &runtime.core,
            ServeDocumentOptions {
                email_id: &email_id,
                token: &token,
                dark,
                bilingual,
                base_css: &base_css,
                locale,
                detect_action_items: detect_actions,
                body_origin: &body_origin,
                csp: &csp,
            },
        )
        .await
    {
        Ok(resp) => resp,
        Err(_) => sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        ),
    }
}

async fn handle_part(
    State(tenants): State<Arc<TenantManager>>,
    headers: HeaderMap,
    AxumPath((email_id, token, cid)): AxumPath<(String, String, String)>,
) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        );
    };
    runtime.touch();
    match runtime
        .body_store
        .serve_part(&runtime.core, &email_id, &token, &cid, &csp)
        .await
    {
        Ok(resp) => resp,
        Err(_) => sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        ),
    }
}

async fn handle_part_index(
    State(tenants): State<Arc<TenantManager>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    if let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) {
        runtime.touch();
        if let Ok(response) = runtime
            .body_store
            .serve_part_index(&runtime.core, &email_id, &token, index, &csp)
            .await
        {
            return response;
        }
    }
    sandbox_response_with_csp(
        StatusCode::NOT_FOUND,
        "text/plain; charset=utf-8",
        Vec::new(),
        &csp,
    )
}

async fn handle_remote(
    State(tenants): State<Arc<TenantManager>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        );
    };
    runtime.touch();
    let policy = runtime
        .settings_snapshot()
        .map(|s| s.settings.security.remote_images)
        .unwrap_or(RemoteImagePolicy::Ask);
    match runtime
        .body_store
        .serve_remote(&runtime.core, &email_id, &token, index, policy, &csp)
        .await
    {
        Ok(resp) => resp,
        Err(_) => sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        ),
    }
}

async fn handle_link(
    State(tenants): State<Arc<TenantManager>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        );
    };
    runtime.touch();
    match runtime
        .body_store
        .trigger_link(&runtime.core, &email_id, &token, index, &csp)
        .await
    {
        Ok((resp, event)) => {
            if let Ok(value) = serde_json::to_value(event) {
                runtime.emit_sse("mailx://link-request", value);
            }
            resp
        }
        Err(_) => sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        ),
    }
}

async fn handle_action(
    State(tenants): State<Arc<TenantManager>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, tenants.config());
    let Some(runtime) = tenants.find_runtime_for_body_token(&email_id, &token) else {
        return sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
        );
    };
    runtime.touch();
    match runtime
        .body_store
        .trigger_action(&email_id, &token, index, &csp)
    {
        Ok((resp, event)) => {
            if let Ok(value) = serde_json::to_value(event) {
                runtime.emit_sse("mailx://action-item-request", value);
            }
            resp
        }
        Err(_) => sandbox_response_with_csp(
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Vec::new(),
            &csp,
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
        let csp = sandbox_csp(public_origin);
        for origin in ["http://127.0.0.1:8081", "https://body.mail.example", ""] {
            let response = store
                .serve_document(
                    &core,
                    ServeDocumentOptions {
                        email_id,
                        token,
                        dark: false,
                        bilingual: None,
                        base_css: "",
                        locale: SupportedLocale::default(),
                        detect_action_items: false,
                        body_origin: origin,
                        csp: &csp,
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
                .serve_part_index(&core, email_id, token, index, &csp)
                .await
                .unwrap();
            assert_eq!(image.status(), StatusCode::OK);
            assert_eq!(image.headers()[header::CONTENT_TYPE], "image/png");
            assert_eq!(image.headers()[header::CACHE_CONTROL], "private, no-store");
            let bytes = image.into_body().collect().await.unwrap().to_bytes();
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

            let other_document = store
                .serve_part_index(&core, &ids[1], token, index, &csp)
                .await
                .unwrap_err();
            assert_eq!(other_document.code, ErrorCode::NotFound);
            let unknown_index = store
                .serve_part_index(&core, email_id, token, 999, &csp)
                .await
                .unwrap_err();
            assert_eq!(unknown_index.code, ErrorCode::NotFound);
        }
    }

    #[tokio::test]
    async fn an_embedded_picture_over_the_pixel_limit_is_explained_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let fine = MailxCore::body_test_picture(&MailxCore::body_test_png(6000, 6000));
        let large = MailxCore::body_test_picture(&MailxCore::body_test_png(6000, 6100));
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[&fine, &large],
        )
        .unwrap();
        let store = BodyTokenStore::new(Uuid::new_v4().to_string());
        let csp = sandbox_csp("https://mail.example");
        let mut served = Vec::new();
        for email_id in &ids {
            let prepared = store
                .prepare_email(&core, email_id.clone(), false, false, None)
                .await
                .unwrap();
            let response = store
                .serve_document(
                    &core,
                    ServeDocumentOptions {
                        email_id,
                        token: &prepared.document_token,
                        dark: false,
                        bilingual: None,
                        base_css: "",
                        locale: SupportedLocale::ZhCn,
                        detect_action_items: false,
                        body_origin: "",
                        csp: &csp,
                    },
                )
                .await
                .unwrap();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            served.push(String::from_utf8(bytes.to_vec()).unwrap());
        }
        let [fine, large] = served.try_into().unwrap();
        assert!(fine.contains("/part/picture%40example%2Einvalid"), "{fine}");
        assert!(!fine.contains("mailx-blocked-image"), "{fine}");

        assert!(large.contains("Picture below"), "{large}");
        assert!(large.contains("图片分辨率过高，无法直接预览"), "{large}");
        assert!(!large.contains("<img"), "{large}");
        // The page has no script and no Save As, so it must not offer one.
        assert!(!large.contains("role=\"button\""), "{large}");
        assert!(!large.contains("保存原图"), "{large}");
    }

    #[tokio::test]
    async fn a_failed_reload_of_a_served_token_is_not_reported_as_delivered() {
        let raw = b"Subject: Hello\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hello</p>";
        let dir = tempfile::tempdir().unwrap();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_slice()],
        )
        .unwrap();
        let email_id = &ids[0];
        core.body_test_translation(email_id, "en", false).unwrap();

        let store = BodyTokenStore::new(Uuid::new_v4().to_string());
        let prepared = store
            .prepare_email(
                &core,
                email_id.clone(),
                false,
                false,
                Some(("en".into(), false)),
            )
            .await
            .unwrap();
        let token = &prepared.document_token;
        let csp = sandbox_csp("https://mail.example");
        let opts = || ServeDocumentOptions {
            email_id,
            token,
            dark: false,
            bilingual: None,
            base_css: "",
            locale: SupportedLocale::default(),
            detect_action_items: false,
            body_origin: "",
            csp: &csp,
        };

        let first = store.serve_document(&core, opts()).await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        assert!(store.body_delivered(email_id, token).unwrap());

        // The cached translation disappeared after the token was issued: reloading
        // the reused token now fails, and `body_delivered` must clear the old flag.
        core.clear_translation(email_id.clone()).await.unwrap();
        let second = store.serve_document(&core, opts()).await.unwrap_err();
        assert_eq!(second.code, ErrorCode::NotFound);
        assert!(!store.body_delivered(email_id, token).unwrap());
    }

    #[test]
    fn sanitize_host_authority_blocks_csp_injection_wildcards_and_accepts_valid_hosts() {
        for bad in [
            "",
            "a%3Bdefault-src",
            "a,b",
            "*",
            "*.example.com",
            "evil.com/path",
            "evil.com;script-src 'unsafe-inline'",
            "user@evil.com",
            "evil.com?x=1",
            "evil.com#frag",
            "bad host",
            ".leading.dot",
            "trailing.dot.",
        ] {
            assert_eq!(sanitize_host_authority(bad), None, "should reject {bad:?}");
        }
        assert_eq!(
            sanitize_host_authority("localhost:8080").as_deref(),
            Some("localhost:8080")
        );
        assert_eq!(
            sanitize_host_authority("192.168.1.50:8080").as_deref(),
            Some("192.168.1.50:8080")
        );
        assert_eq!(
            sanitize_host_authority("[::1]:8080").as_deref(),
            Some("[::1]:8080")
        );
        assert_eq!(
            sanitize_host_authority("my-nas.fnid.5ddd.com").as_deref(),
            Some("my-nas.fnid.5ddd.com")
        );
    }
}
