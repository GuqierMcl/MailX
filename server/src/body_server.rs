//! Dedicated isolated origin HTTP server (`body_server.rs`) for email HTML bodies,
//! inline MIME parts, and proxied remote images (`MAILX_BODY_BIND` / `MAILX_BODY_ORIGIN`).
//!
//! Security invariants:
//! - Never reads or sets `mailx_web_session` or any other Cookie.
//! - Access is strictly scoped to short-lived high-entropy `(session, email_id, document_token)`.
//! - Every response sets strict CSP (`default-src 'none'; script-src 'none'; img-src 'self' data: blob:;
//!   style-src 'unsafe-inline' 'self'; font-src 'self' data:; form-action 'none'; base-uri 'none';
//!   frame-ancestors <workbench-origin>; sandbox allow-same-origin`), `X-Content-Type-Options: nosniff`,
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

use crate::auth::AuthError;
#[cfg(test)]
use crate::config::ServerConfig;
use crate::instance_runtime::InstanceRuntime;
use crate::state::{AppState, RequestError};

mod source;
use source::Source;

const MAX_DOCUMENTS: usize = 128;
const MAX_PRINT_JOBS: usize = 32;
const MAX_PRINT_DOCUMENTS: usize = MAX_PRINT_JOBS * mailx_core::mail::print::MAX_PRINT_MESSAGES;

#[derive(Clone)]
struct PrintJobGrant {
    session_hash: String,
    session_expires_at: i64,
    html: String,
    script_sha256: &'static str,
    members: Vec<(String, String)>,
    openpgp_guards: Vec<mailx_core::OpenPgpLiveGuard>,
    account_ids: Vec<String>,
    expires_at: Instant,
}

impl PrintJobGrant {
    fn is_active(&self) -> bool {
        Instant::now() < self.expires_at && chrono::Utc::now().timestamp() < self.session_expires_at
    }
}

#[derive(Clone)]
struct DocumentGrant {
    session_hash: String,
    session_expires_at: i64,
    origin: Option<String>,
    token: String,
    binding: Source,
    expires_at: Instant,
    remote_images: bool,
    explicit_images: bool,
    translation: Option<(String, bool)>,
    actions: Arc<Mutex<Vec<DetectedActionItem>>>,
    delivered: Arc<AtomicBool>,
}

impl DocumentGrant {
    fn is_active(&self) -> bool {
        // A session has an absolute deadline even if the host sleeps during the token's lifetime.
        Instant::now() < self.expires_at && chrono::Utc::now().timestamp() < self.session_expires_at
    }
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
pub struct PreparedPrintDto {
    pub print_token: String,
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

#[derive(Clone, Copy)]
pub(crate) struct BodySession<'a> {
    pub state: &'a AppState,
    pub hash: &'a str,
    pub origin: Option<&'a str>,
    pub(crate) access: &'a crate::access::Access,
}

impl BodySession<'_> {
    async fn grant(
        self,
        register: impl FnOnce(&str, i64) -> Result<PreparedBody, AppError> + Send + 'static,
    ) -> Result<PreparedBody, RequestError> {
        let hash = self.hash.to_owned();
        let checked = self.access.clone();
        self.state
            .run_auth(move |auth| {
                auth.with_active_session(&hash, |expiry| {
                    if auth.settings().values.access != checked {
                        return Err(missing());
                    }
                    register(&hash, expiry)
                })
            })
            .await
            .map_err(RequestError::Auth)?
            .ok_or(RequestError::Auth(AuthError::Unauthenticated))?
            .map_err(RequestError::App)
    }
}

/// Short-lived document tokens and link confirmations for the running mailbox.
#[derive(Default)]
pub struct BodyTokenStore {
    documents: Mutex<HashMap<String, DocumentGrant>>,
    print_documents: Mutex<HashMap<String, DocumentGrant>>,
    print_jobs: Mutex<HashMap<String, PrintJobGrant>>,
    confirmations: Mutex<HashMap<String, PendingConfirmation>>,
}

pub(crate) struct PreparePrintOptions<'a> {
    pub items: &'a [mailx_core::mail::print::PrintEmailItemRequest],
    pub policy: RemoteImagePolicy,
    pub include_quotes: bool,
    pub appearance: &'a mailx_core::AppearanceSettings,
    pub locale: SupportedLocale,
    pub body_origin: &'a str,
}

pub struct ServeDocumentOptions<'a> {
    pub email_id: &'a str,
    pub token: &'a str,
    pub dark: bool,
    pub bilingual: Option<TranslationComparisonStyle>,
    pub base_css: &'a str,
    pub locale: SupportedLocale,
    pub fold_quoted_replies: bool,
    pub detect_action_items: bool,
    pub body_origin: &'a str,
    pub csp: &'a str,
}

impl BodyTokenStore {
    #[cfg(test)]
    fn owns_token(&self, email_id: &str, token: &str) -> bool {
        self.resolve(email_id, token).is_ok()
    }

    async fn issue(
        self: &Arc<Self>,
        session: BodySession<'_>,
        binding: impl Into<Source> + Send + 'static,
        remote_images: bool,
        explicit_images: bool,
        translation: Option<(String, bool)>,
    ) -> Result<PreparedBody, RequestError> {
        let store = Arc::clone(self);
        let origin = session.origin.map(str::to_owned);
        session
            .grant(move |session_hash, session_expires_at| {
                let mut docs = store.documents.lock().map_err(|_| missing())?;
                let now = Instant::now();
                prune_body_tokens(
                    &mut docs,
                    MAX_DOCUMENTS,
                    now,
                    |doc| doc.expires_at,
                    |doc| doc.binding.release_remote_images(),
                );
                let token = Uuid::new_v4().hyphenated().to_string();
                docs.insert(
                    token.clone(),
                    DocumentGrant {
                        session_hash: session_hash.to_owned(),
                        session_expires_at,
                        origin,
                        token: token.clone(),
                        binding: binding.into(),
                        expires_at: now + BODY_TOKEN_LIFETIME,
                        remote_images,
                        explicit_images,
                        translation,
                        actions: Arc::new(Mutex::new(Vec::new())),
                        delivered: Arc::new(AtomicBool::new(false)),
                    },
                );
                Ok(PreparedBody {
                    document_token: token,
                })
            })
            .await
    }

    pub(crate) async fn prepare_email(
        self: &Arc<Self>,
        session: BodySession<'_>,
        core: &MailxCore,
        email_id: String,
        allow_remote: bool,
        explicit_remote: bool,
        translation: Option<(String, bool)>,
    ) -> Result<PreparedBody, RequestError> {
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
            return Err(missing().into());
        }
        self.issue(
            session,
            BodySource::Email(links.binding),
            allow_remote,
            explicit_remote,
            translation,
        )
        .await
    }

    pub(crate) async fn prepare_backup(
        self: &Arc<Self>,
        session: BodySession<'_>,
        binding: mailx_core::BackupBodyBinding,
    ) -> Result<PreparedBody, RequestError> {
        self.issue(session, Source::Backup(binding), false, false, None)
            .await
    }

    pub(crate) fn check_backup_session(&self, hash: &str, token: &str) -> Result<(), AppError> {
        if let Some(doc) = self.documents.lock().map_err(|_| missing())?.get(token)
            && matches!(doc.binding, Source::Backup(_))
            && doc.session_hash != hash
        {
            return Err(missing());
        }
        Ok(())
    }

    pub(crate) async fn prepare_move(
        self: &Arc<Self>,
        session: BodySession<'_>,
        core: &MailxCore,
        original: mailx_core::MoveOriginal,
    ) -> Result<PreparedBody, RequestError> {
        let binding = core.prepare_move_body(original).await?;
        self.issue(session, BodySource::Move(binding), false, false, None)
            .await
    }

    pub(crate) async fn prepare_draft(
        self: &Arc<Self>,
        session: BodySession<'_>,
        core: &MailxCore,
        draft_id: String,
        expected_revision: u32,
    ) -> Result<PreparedBody, RequestError> {
        let binding = core.prepare_draft_body(draft_id, expected_revision).await?;
        self.issue(session, BodySource::Draft(binding), false, false, None)
            .await
    }

    /// A decrypted OpenPGP message: no remote images, no translation.
    pub(crate) async fn prepare_openpgp(
        self: &Arc<Self>,
        session: BodySession<'_>,
        core: &MailxCore,
        email_id: String,
    ) -> Result<PreparedBody, RequestError> {
        let binding = core.prepare_openpgp_body(email_id).await?;
        self.issue(session, BodySource::OpenPgp(binding), false, false, None)
            .await
    }

    async fn issue_print_member(
        self: &Arc<Self>,
        session: BodySession<'_>,
        binding: BodySource,
        remote_images: bool,
        explicit_images: bool,
    ) -> Result<PreparedBody, RequestError> {
        let store = Arc::clone(self);
        let origin = session.origin.map(str::to_owned);
        session
            .grant(move |session_hash, session_expires_at| {
                let mut docs = store.print_documents.lock().map_err(|_| missing())?;
                let now = Instant::now();
                prune_body_tokens(
                    &mut docs,
                    MAX_PRINT_DOCUMENTS,
                    now,
                    |doc| doc.expires_at,
                    |doc| doc.binding.release_remote_images(),
                );
                let token = Uuid::new_v4().hyphenated().to_string();
                docs.insert(
                    token.clone(),
                    DocumentGrant {
                        session_hash: session_hash.to_owned(),
                        session_expires_at,
                        origin,
                        token: token.clone(),
                        binding: binding.into(),
                        expires_at: now + BODY_TOKEN_LIFETIME,
                        remote_images,
                        explicit_images,
                        translation: None,
                        actions: Arc::new(Mutex::new(Vec::new())),
                        delivered: Arc::new(AtomicBool::new(false)),
                    },
                );
                Ok(PreparedBody {
                    document_token: token,
                })
            })
            .await
    }

    fn release_print_member(&self, email_id: &str, token: &str) {
        if let Ok(mut docs) = self.print_documents.lock()
            && let Some(doc) = docs.get(token)
            && doc.binding.email_id() == email_id
        {
            doc.binding.release_remote_images();
            docs.remove(token);
        }
    }

    fn resolve_print_member(&self, email_id: &str, token: &str) -> Result<DocumentGrant, AppError> {
        let doc = self
            .print_documents
            .lock()
            .map_err(|_| missing())?
            .get(token)
            .filter(|d| d.binding.email_id() == email_id && d.is_active())
            .cloned()
            .ok_or_else(missing)?;
        Ok(doc)
    }

    fn resolve_subresource(&self, email_id: &str, token: &str) -> Result<DocumentGrant, AppError> {
        self.resolve(email_id, token)
            .or_else(|_| self.resolve_print_member(email_id, token))
    }

    pub(crate) async fn prepare_print(
        self: &Arc<Self>,
        session: BodySession<'_>,
        core: &MailxCore,
        opts: PreparePrintOptions<'_>,
    ) -> Result<PreparedPrintDto, RequestError> {
        let PreparePrintOptions {
            items,
            policy,
            include_quotes,
            appearance,
            locale,
            body_origin,
        } = opts;
        let sections = mailx_core::mail::print::prepare_print_sections(
            core,
            items,
            policy,
            include_quotes,
            locale,
        )
        .await?;

        let mut members: Vec<(String, String)> = Vec::new();
        let mut openpgp_guards: Vec<mailx_core::OpenPgpLiveGuard> = Vec::new();
        let mut account_ids: Vec<String> = Vec::new();
        let mut bound_sections: Vec<mailx_core::mail::print::BoundPrintSection<'_>> =
            Vec::with_capacity(sections.len());

        for section in &sections {
            if !account_ids.iter().any(|id| id == &section.account_id) {
                account_ids.push(section.account_id.clone());
            }
            if let Some(guard) = &section.openpgp_guard {
                openpgp_guards.push(guard.clone());
            }
            let bound_body_html = if let Some(binding) = &section.binding {
                let issued = match self
                    .issue_print_member(
                        session,
                        binding.clone(),
                        section.allow_remote_images,
                        section.explicit_remote_images,
                    )
                    .await
                {
                    Ok(prepared) => prepared,
                    Err(err) => {
                        for (email_id, member_token) in members {
                            self.release_print_member(&email_id, &member_token);
                        }
                        return Err(err);
                    }
                };
                let member_token = issued.document_token;
                members.push((section.email_id.clone(), member_token.clone()));
                let encoded_email = percent_encoding::utf8_percent_encode(
                    &section.email_id,
                    percent_encoding::NON_ALPHANUMERIC,
                )
                .to_string();
                let encoded_token = percent_encoding::utf8_percent_encode(
                    &member_token,
                    percent_encoding::NON_ALPHANUMERIC,
                )
                .to_string();
                let prefix = format!("{body_origin}/body/{encoded_email}/{encoded_token}");
                let allow_remote = section.allow_remote_images;
                mailx_core::mail::print::bind_print_body_html_with_prefix(
                    section,
                    &prefix,
                    |binding| match binding {
                        ResourceBinding::Remote { index } => {
                            allow_remote.then(|| format!("{prefix}/remote/{index}"))
                        }
                        ResourceBinding::Part { content_id } => {
                            let cid = percent_encoding::utf8_percent_encode(
                                content_id,
                                percent_encoding::NON_ALPHANUMERIC,
                            );
                            Some(format!("{prefix}/part/{cid}"))
                        }
                        ResourceBinding::PartIndex { index } => {
                            Some(format!("{prefix}/partindex/{index}"))
                        }
                        ResourceBinding::Link { .. } | ResourceBinding::Action { .. } => None,
                    },
                )
            } else {
                section.body_html.clone()
            };
            bound_sections.push(mailx_core::mail::print::BoundPrintSection {
                section,
                bound_body_html,
            });
        }

        let rendered = mailx_core::mail::print::render_print_document(
            &bound_sections,
            appearance,
            locale,
            &mailx_core::mail::print::PrintTriggerMode::BrowserWindowPrint,
        );

        let rollback_members = members.clone();
        let store = Arc::clone(self);
        let result = session
            .grant(move |session_hash, session_expires_at| {
                let mut evicted: Vec<(String, String)> = Vec::new();
                let token = {
                    let mut jobs = store.print_jobs.lock().map_err(|_| missing())?;
                    let now = Instant::now();
                    prune_body_tokens(
                        &mut jobs,
                        MAX_PRINT_JOBS,
                        now,
                        |job| job.expires_at,
                        |job| evicted.extend(job.members.iter().cloned()),
                    );
                    let token = Uuid::new_v4().hyphenated().to_string();
                    jobs.insert(
                        token.clone(),
                        PrintJobGrant {
                            session_hash: session_hash.to_owned(),
                            session_expires_at,
                            html: rendered.html,
                            script_sha256: rendered.script_sha256,
                            members,
                            openpgp_guards,
                            account_ids,
                            expires_at: now + BODY_TOKEN_LIFETIME,
                        },
                    );
                    token
                };
                for (email_id, member_token) in evicted {
                    store.release_print_member(&email_id, &member_token);
                }
                Ok(PreparedBody {
                    document_token: token,
                })
            })
            .await;

        match result {
            Ok(prepared) => Ok(PreparedPrintDto {
                print_token: prepared.document_token,
            }),
            Err(err) => {
                for (email_id, member_token) in rollback_members {
                    self.release_print_member(&email_id, &member_token);
                }
                Err(err)
            }
        }
    }

    fn resolve_print(&self, token: &str) -> Result<PrintJobGrant, AppError> {
        let jobs = self.print_jobs.lock().map_err(|_| missing())?;
        let job = jobs.get(token).ok_or_else(missing)?;
        if !job.is_active() {
            return Err(missing());
        }
        Ok(job.clone())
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
        if let Ok(mut docs) = self.print_documents.lock() {
            for doc in docs.values_mut() {
                doc.remote_images = false;
                doc.binding.release_remote_images();
            }
        }
    }

    pub fn revoke_account(&self, account_id: &str) {
        self.revoke_matching(
            |doc| matches!(&doc.binding,Source::Mail(m) if m.account_id()==account_id),
        );
        let mut dropped_members: Vec<(String, String)> = Vec::new();
        if let Ok(mut jobs) = self.print_jobs.lock() {
            jobs.retain(|_, job| {
                if job.account_ids.iter().any(|id| id == account_id) {
                    dropped_members.extend(job.members.iter().cloned());
                    return false;
                }
                true
            });
        }
        for (email_id, token) in dropped_members {
            self.release_print_member(&email_id, &token);
        }
    }

    pub(crate) fn revoke_sessions(&self, revoked: impl Fn(&str) -> bool) {
        self.revoke_matching(|doc| revoked(&doc.session_hash));
        let mut dropped_members: Vec<(String, String)> = Vec::new();
        if let Ok(mut jobs) = self.print_jobs.lock() {
            jobs.retain(|_, job| {
                if revoked(&job.session_hash) {
                    dropped_members.extend(job.members.iter().cloned());
                    return false;
                }
                true
            });
        }
        for (email_id, token) in dropped_members {
            self.release_print_member(&email_id, &token);
        }
    }

    pub fn revoke_all(&self) {
        self.revoke_matching(|_| true);
        if let Ok(mut jobs) = self.print_jobs.lock() {
            jobs.clear();
        }
    }

    fn revoke_matching(&self, revoked: impl Fn(&DocumentGrant) -> bool) {
        if let Ok(mut docs) = self.documents.lock() {
            docs.retain(|_, doc| {
                if revoked(doc) {
                    doc.binding.release_remote_images();
                    return false;
                }
                true
            });
        }
        if let Ok(mut docs) = self.print_documents.lock() {
            docs.retain(|_, doc| {
                if revoked(doc) {
                    doc.binding.release_remote_images();
                    return false;
                }
                true
            });
        }
        if let Ok(mut confs) = self.confirmations.lock() {
            confs.retain(|_, c| !revoked(&c.document));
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

    pub(crate) async fn retry_images(
        self: &Arc<Self>,
        session: BodySession<'_>,
        core: &MailxCore,
        email_id: String,
        token: String,
        policy: RemoteImagePolicy,
    ) -> Result<PreparedBody, RequestError> {
        let binding = async {
            self.image_status(core, &email_id, &token, policy).await?;
            let prev = self.resolve(&email_id, &token)?;
            if prev.session_hash != session.hash {
                return Err(missing());
            }
            core.body_retry_images(prev.binding.email()?).await
        }
        .await;
        let store = Arc::clone(self);
        // A concurrent sign-out can remove the original document during the
        // async lookup. Resolve the session before reporting a missing token.
        session
            .grant(move |_, _| {
                store.replace_for_retry(&email_id, &token, BodySource::Email(binding?))
            })
            .await
    }

    fn replace_for_retry(
        &self,
        email_id: &str,
        token: &str,
        binding: BodySource,
    ) -> Result<PreparedBody, AppError> {
        let next = Uuid::new_v4().hyphenated().to_string();
        {
            let mut docs = self.documents.lock().map_err(|_| missing())?;
            let current = docs
                .get(token)
                .filter(|d| d.binding.email_id() == email_id && d.remote_images && d.is_active())
                .cloned()
                .ok_or_else(missing)?;
            docs.insert(
                next.clone(),
                DocumentGrant {
                    session_hash: current.session_hash.clone(),
                    session_expires_at: current.session_expires_at,
                    origin: current.origin.clone(),
                    token: next.clone(),
                    binding: binding.into(),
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
            .filter(|d| d.binding.email_id() == email_id && d.is_active())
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
        confs.retain(|_, c| c.document.is_active());
        if confs.len() >= MAX_DOCUMENTS {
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
            fold_quoted_replies,
            detect_action_items,
            body_origin,
            csp,
        } = opts;
        let document = self.resolve(email_id, token)?;
        document.delivered.store(false, Ordering::SeqCst);
        let allow_remote = document.remote_images;
        let html = document.binding.document(core).await?;
        self.resolve(email_id, token)?;

        let is_received_email = matches!(document.binding, Source::Mail(BodySource::Email(_)));
        let run_l1 =
            detect_action_items && is_received_email && !email_id.starts_with(LOCAL_SENT_PREFIX);
        let (html, unwrap_quote_after_addons) = if !is_received_email {
            (html, false)
        } else if fold_quoted_replies {
            (
                render::fold_quotes(&html, locale.quoted_text_label()),
                false,
            )
        } else if document.translation.is_some() || run_l1 {
            render::fold_quotes_for_unwrap(&html, locale.quoted_text_label())
        } else {
            (html, false)
        };

        let html = match (&document.translation, &document.binding) {
            (Some((target, include_quotes)), Source::Mail(BodySource::Email(binding))) => {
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
            (Some(_), _) => {
                return Err(missing());
            }
            (None, _) => html,
        };

        let html = if run_l1 {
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
        let html = if unwrap_quote_after_addons {
            render::unwrap_folded_quotes(&html)
        } else {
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
        let doc = self.resolve_subresource(email_id, token)?;
        let image = doc.binding.part(core, cid.to_owned()).await?;
        self.resolve_subresource(email_id, token)?;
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
        let doc = self.resolve_subresource(email_id, token)?;
        let image = doc.binding.part_index(core, index).await?;
        self.resolve_subresource(email_id, token)?;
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
        let doc = self.resolve_subresource(email_id, token)?;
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
        if !self.resolve_subresource(email_id, token)?.remote_images {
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

/// In dual-origin auto mode use the authenticated page that requested this
/// document. An untrusted Host on the body listener cannot widen frame access.
fn resolve_body_csp(headers: &HeaderMap, state: &AppState, embedding: Option<&str>) -> String {
    let settings = state.settings();
    let access = &settings.values.access;
    let explicit = !access.public_origin.is_empty();
    let allowed = access.origins().collect::<Vec<_>>().join(" ");
    if state.config.separate_body_listener {
        let ancestors = if explicit {
            &allowed
        } else {
            embedding.unwrap_or("'none'")
        };
        return sandbox_csp(ancestors);
    }
    let frame_ancestors = if explicit { &allowed } else { "'self'" };
    let img_src = if explicit {
        format!("{allowed} data: blob:")
    } else if let Some(authority) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(sanitize_host_authority)
    {
        format!("https://{authority} http://{authority} data: blob:")
    } else {
        "'self' data: blob:".into()
    };

    format!(
        "default-src 'none'; script-src 'none'; img-src {img_src}; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors {frame_ancestors}; sandbox"
    )
}

pub fn resolve_print_csp(headers: &HeaderMap, state: &AppState, script_sha256: &str) -> String {
    let img_src = if state.config.separate_body_listener {
        format!("{} data: blob:", state.config.body_origin)
    } else {
        let settings = state.settings();
        let access = &settings.values.access;
        let explicit = !access.public_origin.is_empty();
        let allowed = access.origins().collect::<Vec<_>>().join(" ");
        if explicit {
            format!("{allowed} data: blob:")
        } else if let Some(authority) = headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .and_then(sanitize_host_authority)
        {
            format!("https://{authority} http://{authority} data: blob:")
        } else {
            "'self' data: blob:".into()
        }
    };
    format!(
        "default-src 'none'; sandbox allow-scripts allow-modals; script-src {script_sha256}; img-src {img_src}; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors 'none'"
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
    #[serde(default)]
    pub conversation: Option<String>,
}

/// Mountable `/body/*` routes shared between the standalone body listener (dual-origin mode)
/// and the main HTTP router (zero-config single-port opaque-sandbox mode).
pub fn body_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/body/print/{token}", get(handle_print_document))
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

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(body_healthz))
        .merge(body_routes())
        .with_state(state)
}

async fn body_healthz(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let csp = resolve_body_csp(&headers, &state, None);
    sandbox_response_with_csp(
        StatusCode::OK,
        "application/json",
        br#"{"ok":true}"#.to_vec(),
        &csp,
    )
}

fn body_not_found(csp: &str) -> Response {
    sandbox_response_with_csp(
        StatusCode::NOT_FOUND,
        "text/plain; charset=utf-8",
        Vec::new(),
        csp,
    )
}

// A CLI reset commits on another connection, outside the server's in-memory revocation path.
// Check before starting work and again before returning content or emitting an event.
async fn session_active(
    state: &AppState,
    runtime: &InstanceRuntime,
    email_id: &str,
    token: &str,
) -> bool {
    let Ok(grant) = runtime.body_store.resolve(email_id, token) else {
        return false;
    };
    let hash = grant.session_hash;
    let store = Arc::clone(&runtime.body_store);
    state
        .run_auth(move |auth| {
            if !auth.session_is_active(&hash)? {
                store.revoke_sessions(|owner| owner == hash);
                return Ok(false);
            }
            Ok(true)
        })
        .await
        .unwrap_or(false)
}

async fn authorized_runtime(
    state: &AppState,
    email_id: &str,
    token: &str,
) -> Option<Arc<InstanceRuntime>> {
    let runtime = state.ready_runtime()?;
    if !session_active(state, &runtime, email_id, token).await {
        return None;
    }
    Some(runtime)
}

async fn subresource_session_active(
    state: &AppState,
    runtime: &InstanceRuntime,
    email_id: &str,
    token: &str,
) -> bool {
    let Ok(grant) = runtime.body_store.resolve_subresource(email_id, token) else {
        return false;
    };
    let hash = grant.session_hash;
    let store = Arc::clone(&runtime.body_store);
    state
        .run_auth(move |auth| {
            if !auth.session_is_active(&hash)? {
                store.revoke_sessions(|owner| owner == hash);
                return Ok(false);
            }
            Ok(true)
        })
        .await
        .unwrap_or(false)
}

async fn authorized_subresource_runtime(
    state: &AppState,
    email_id: &str,
    token: &str,
) -> Option<Arc<InstanceRuntime>> {
    let runtime = state.ready_runtime()?;
    if !subresource_session_active(state, &runtime, email_id, token).await {
        return None;
    }
    Some(runtime)
}

async fn handle_print_document(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(token): AxumPath<String>,
) -> Response {
    let default_csp = resolve_body_csp(&headers, &state, None);
    let Some(runtime) = state.ready_runtime() else {
        return body_not_found(&default_csp);
    };
    let Ok(job) = runtime.body_store.resolve_print(&token) else {
        return body_not_found(&default_csp);
    };
    let hash = job.session_hash.clone();
    let store = Arc::clone(&runtime.body_store);
    let active = state
        .run_auth(move |auth| {
            if !auth.session_is_active(&hash)? {
                store.revoke_sessions(|owner| owner == hash);
                return Ok(false);
            }
            Ok(true)
        })
        .await
        .unwrap_or(false);
    if !active {
        return body_not_found(&default_csp);
    }
    for (member_email_id, member_token) in &job.members {
        let Ok(doc) = runtime
            .body_store
            .resolve_print_member(member_email_id, member_token)
        else {
            return body_not_found(&default_csp);
        };
        if matches!(doc.binding, Source::Mail(BodySource::OpenPgp(_)))
            && doc.binding.links(&runtime.core).await.is_err()
        {
            return body_not_found(&default_csp);
        }
    }
    for guard in &job.openpgp_guards {
        if runtime
            .core
            .check_openpgp_live_guard(guard.clone())
            .await
            .is_err()
        {
            return body_not_found(&default_csp);
        }
    }
    let csp = resolve_print_csp(&headers, &state, job.script_sha256);
    sandbox_response_with_csp(
        StatusCode::OK,
        "text/html; charset=utf-8",
        job.html.into_bytes(),
        &csp,
    )
}

async fn handle_document(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, token)): AxumPath<(String, String)>,
    Query(query): Query<BodyDocumentQuery>,
) -> Response {
    let embedding = state
        .ready_runtime()
        .and_then(|runtime| runtime.body_store.resolve(&email_id, &token).ok()?.origin);
    let csp = resolve_body_csp(&headers, &state, embedding.as_deref());
    let body_origin = state.config.body_origin.clone();
    let Some(runtime) = authorized_runtime(&state, &email_id, &token).await else {
        return body_not_found(&csp);
    };
    let in_conversation = match query.conversation.as_deref() {
        None => false,
        Some("1") => true,
        Some(_) => return body_not_found(&csp),
    };
    let (base_css, locale, fold_quoted_replies, detect_actions) = runtime
        .settings_snapshot()
        .map(|snap| {
            (
                mailx_core::mail_body_css(&snap.settings.appearance),
                snap.effective_locale,
                snap.settings
                    .appearance
                    .fold_quoted_replies
                    .should_fold(in_conversation),
                snap.settings.mail.detect_action_items,
            )
        })
        .unwrap_or_else(|| {
            (
                mailx_core::mail_body_css(&Default::default()),
                SupportedLocale::default(),
                true,
                true,
            )
        });
    let dark = query.scheme.as_deref() == Some("dark");
    let bilingual = match query.bilingual.as_deref() {
        None => None,
        Some(raw) => match TranslationComparisonStyle::from_query(raw) {
            Some(style) => Some(style),
            None => {
                return body_not_found(&csp);
            }
        },
    };
    if let Ok(resp) = runtime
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
                fold_quoted_replies,
                detect_action_items: detect_actions,
                body_origin: &body_origin,
                csp: &csp,
            },
        )
        .await
        && session_active(&state, &runtime, &email_id, &token).await
    {
        return resp;
    }
    body_not_found(&csp)
}

async fn handle_part(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, token, cid)): AxumPath<(String, String, String)>,
) -> Response {
    let csp = resolve_body_csp(&headers, &state, None);
    let Some(runtime) = authorized_subresource_runtime(&state, &email_id, &token).await else {
        return body_not_found(&csp);
    };
    if let Ok(resp) = runtime
        .body_store
        .serve_part(&runtime.core, &email_id, &token, &cid, &csp)
        .await
        && subresource_session_active(&state, &runtime, &email_id, &token).await
    {
        return resp;
    }
    body_not_found(&csp)
}

async fn handle_part_index(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, &state, None);
    let Some(runtime) = authorized_subresource_runtime(&state, &email_id, &token).await else {
        return body_not_found(&csp);
    };
    if let Ok(response) = runtime
        .body_store
        .serve_part_index(&runtime.core, &email_id, &token, index, &csp)
        .await
        && subresource_session_active(&state, &runtime, &email_id, &token).await
    {
        return response;
    }
    body_not_found(&csp)
}

async fn handle_remote(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, &state, None);
    let Some(runtime) = authorized_subresource_runtime(&state, &email_id, &token).await else {
        return body_not_found(&csp);
    };
    let policy = runtime
        .settings_snapshot()
        .map(|s| s.settings.security.remote_images)
        .unwrap_or(RemoteImagePolicy::Ask);
    if let Ok(resp) = runtime
        .body_store
        .serve_remote(&runtime.core, &email_id, &token, index, policy, &csp)
        .await
        && subresource_session_active(&state, &runtime, &email_id, &token).await
    {
        return resp;
    }
    body_not_found(&csp)
}

async fn handle_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, &state, None);
    let Some(runtime) = authorized_runtime(&state, &email_id, &token).await else {
        return body_not_found(&csp);
    };
    if let Ok((resp, event)) = runtime
        .body_store
        .trigger_link(&runtime.core, &email_id, &token, index, &csp)
        .await
        && session_active(&state, &runtime, &email_id, &token).await
    {
        if let Ok(value) = serde_json::to_value(event) {
            runtime.emit_sse("mailx://link-request", value);
        }
        return resp;
    }
    body_not_found(&csp)
}

async fn handle_action(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath((email_id, token, index)): AxumPath<(String, String, usize)>,
) -> Response {
    let csp = resolve_body_csp(&headers, &state, None);
    let Some(runtime) = authorized_runtime(&state, &email_id, &token).await else {
        return body_not_found(&csp);
    };
    if let Ok((resp, event)) = runtime
        .body_store
        .trigger_action(&email_id, &token, index, &csp)
        && session_active(&state, &runtime, &email_id, &token).await
    {
        if let Ok(value) = serde_json::to_value(event) {
            runtime.emit_sse("mailx://action-item-request", value);
        }
        return resp;
    }
    body_not_found(&csp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn body_session(dir: &std::path::Path) -> (Arc<AppState>, crate::auth::ValidatedSession) {
        let config = ServerConfig::from_lookup(|key| match key {
            "MAILX_DATA_DIR" => Some(dir.join("instance").to_string_lossy().into_owned()),
            "MAILX_MASTER_KEY" => Some("ab".repeat(32)),
            _ => None,
        })
        .unwrap();
        let state = AppState::new(config).unwrap();
        let first = state.test_owner().await;
        (state, first.validated())
    }

    #[tokio::test]
    async fn changed_proxy_trust_prevents_a_previously_started_document_grant() {
        let dir = crate::test_support::instance_dir();
        let (state, session) = body_session(dir.path()).await;
        let mut checked = state.settings().values.access.clone();
        checked.trusted_proxies.clear();
        let stale = BodySession {
            state: &state,
            hash: &session.session_hash,
            origin: None,
            access: &checked,
        };
        let result = stale
            .grant(|_, _| panic!("the old policy cannot issue grants"))
            .await;
        assert!(matches!(result, Err(RequestError::App(_))));
    }

    #[tokio::test]
    async fn revoking_one_session_preserves_another_sessions_document_and_confirmation() {
        let dir = crate::test_support::instance_dir();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[b"Content-Type: text/html\r\n\r\n<a href=\"https://sender.example/\">Link</a>"],
        )
        .unwrap();
        let (state, first) = body_session(dir.path()).await;
        let second = state
            .run_auth(|auth| {
                auth.login_local(
                    "owner@example.test",
                    crate::auth::TEST_OWNER_PASSPHRASE,
                    None,
                    "test",
                    None,
                )
            })
            .await
            .unwrap();
        let runtime = state.ready_runtime().unwrap();
        let store = &runtime.body_store;
        let email = &ids[0];
        let prepare = async |hash: &str| {
            let session = BodySession {
                state: &state,
                origin: None,
                access: &state.settings().values.access,
                hash,
            };
            let token = store
                .prepare_email(session, &core, email.clone(), false, false, None)
                .await
                .unwrap()
                .document_token;
            let link = store
                .request_link(&core, email.clone(), 0, token.clone())
                .await
                .unwrap();
            (token, link.request_id)
        };
        let (current, current_link) = prepare(&first.session_hash).await;
        let old_hash = second.validated().session_hash;
        let (other, other_link) = prepare(&old_hash).await;
        state
            .run_login(Some(second.cookie_value), |auth, previous| {
                auth.login_local(
                    "owner@example.test",
                    crate::auth::TEST_OWNER_PASSPHRASE,
                    None,
                    "test",
                    previous,
                )
            })
            .await
            .unwrap();
        let stale = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &old_hash,
        };
        assert!(matches!(
            store
                .prepare_email(stale, &core, email.clone(), false, false, None)
                .await,
            Err(RequestError::Auth(AuthError::Unauthenticated))
        ));
        assert!(matches!(
            store
                .retry_images(
                    stale,
                    &core,
                    email.clone(),
                    other.clone(),
                    RemoteImagePolicy::Automatic
                )
                .await,
            Err(RequestError::Auth(AuthError::Unauthenticated))
        ));
        assert!(!store.owns_token(email, &other));
        assert!(
            !store
                .confirmations
                .lock()
                .unwrap()
                .contains_key(&other_link)
        );
        assert!(store.owns_token(email, &current));
        assert_eq!(
            store
                .confirm_link(&core, email.clone(), 0, current, current_link)
                .await
                .unwrap(),
            "https://sender.example/"
        );
    }

    #[tokio::test]
    async fn document_and_image_retry_tokens_expire_with_the_session() {
        let dir = crate::test_support::instance_dir();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[b"Content-Type: text/html\r\n\r\n<p>Test</p>"],
        )
        .unwrap();
        let (state, first) = body_session(dir.path()).await;
        let store = Arc::clone(&state.ready_runtime().unwrap().body_store);
        let email = &ids[0];
        let session = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &first.session_hash,
        };
        let original = store
            .prepare_email(session, &core, email.clone(), true, false, None)
            .await
            .unwrap()
            .document_token;
        let grant = store.resolve(email, &original).unwrap();
        assert_eq!(grant.session_expires_at, first.expires_at);
        let Source::Mail(binding) = grant.binding else {
            panic!("ordinary email must retain the original image authorization");
        };
        let retry = store
            .replace_for_retry(email, &original, binding.clone())
            .unwrap()
            .document_token;
        assert_eq!(
            store.resolve(email, &retry).unwrap().session_expires_at,
            first.expires_at
        );

        // Reach the session deadline while the document's own timer is still valid.
        store
            .documents
            .lock()
            .unwrap()
            .get_mut(&retry)
            .unwrap()
            .session_expires_at = chrono::Utc::now().timestamp();
        assert!(!store.owns_token(email, &retry));
        assert!(store.replace_for_retry(email, &retry, binding).is_err());
    }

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
        let dir = crate::test_support::instance_dir();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_bytes(), raw.as_bytes()],
        )
        .unwrap();
        let (state, first) = body_session(dir.path()).await;
        let store = Arc::clone(&state.ready_runtime().unwrap().body_store);
        let session = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &first.session_hash,
        };
        let email_id = &ids[0];
        let prepared = store
            .prepare_email(session, &core, email_id.clone(), false, false, None)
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
                        fold_quoted_replies: true,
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
        let dir = crate::test_support::instance_dir();
        let fine = MailxCore::body_test_picture(&MailxCore::body_test_png(6000, 6000));
        let large = MailxCore::body_test_picture(&MailxCore::body_test_png(6000, 6100));
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[&fine, &large],
        )
        .unwrap();
        let (state, first) = body_session(dir.path()).await;
        let store = Arc::clone(&state.ready_runtime().unwrap().body_store);
        let session = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &first.session_hash,
        };
        let csp = sandbox_csp("https://mail.example");
        let mut served = Vec::new();
        for email_id in &ids {
            let prepared = store
                .prepare_email(session, &core, email_id.clone(), false, false, None)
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
                        fold_quoted_replies: true,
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
        let dir = crate::test_support::instance_dir();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_slice()],
        )
        .unwrap();
        let email_id = &ids[0];
        core.body_test_translation(email_id, "en", false).unwrap();

        let (state, first) = body_session(dir.path()).await;
        let store = Arc::clone(&state.ready_runtime().unwrap().body_store);
        let session = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &first.session_hash,
        };
        let prepared = store
            .prepare_email(
                session,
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
            fold_quoted_replies: true,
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

    #[tokio::test]
    async fn serve_document_honors_fold_quoted_replies_preference() {
        let raw = concat!(
            "From: alice@example.com\r\n",
            "To: bob@example.com\r\n",
            "Date: Tue, 29 Dec 2026 09:00:00 +0800\r\n",
            "Subject: Re: Quote\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<div>Reply body tomorrow at 10:00.</div>",
            "<div class=\"gmail_quote\"><div>On Mon Bob wrote:</div>",
            "<blockquote><p>Quoted body next Friday at 15:00.</p></blockquote></div>"
        )
        .as_bytes();
        let dir = crate::test_support::instance_dir();
        let (core, ids) =
            MailxCore::body_test_fixture(dir.path(), tokio::runtime::Handle::current(), &[raw])
                .unwrap();
        let email_id = &ids[0];
        let (state, first) = body_session(dir.path()).await;
        let store = Arc::clone(&state.ready_runtime().unwrap().body_store);
        let session = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &first.session_hash,
        };
        let prepared = store
            .prepare_email(session, &core, email_id.clone(), false, false, None)
            .await
            .unwrap();
        let csp = sandbox_csp("https://mail.example");

        let folded_resp = store
            .serve_document(
                &core,
                ServeDocumentOptions {
                    email_id,
                    token: &prepared.document_token,
                    dark: false,
                    bilingual: None,
                    base_css: "",
                    locale: SupportedLocale::En,
                    fold_quoted_replies: true,
                    detect_action_items: true,
                    body_origin: "",
                    csp: &csp,
                },
            )
            .await
            .unwrap();
        let folded_bytes = folded_resp.into_body().collect().await.unwrap().to_bytes();
        let folded_html = std::str::from_utf8(&folded_bytes).unwrap();
        assert!(
            folded_html.contains("<details class=\"mailx-quote\">"),
            "{folded_html}"
        );

        let expanded_resp = store
            .serve_document(
                &core,
                ServeDocumentOptions {
                    email_id,
                    token: &prepared.document_token,
                    dark: false,
                    bilingual: None,
                    base_css: "",
                    locale: SupportedLocale::En,
                    fold_quoted_replies: false,
                    detect_action_items: true,
                    body_origin: "",
                    csp: &csp,
                },
            )
            .await
            .unwrap();
        let expanded_bytes = expanded_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let expanded_html = std::str::from_utf8(&expanded_bytes).unwrap();
        assert!(
            !expanded_html.contains("<details class=\"mailx-quote\""),
            "{expanded_html}"
        );
        assert!(!expanded_html.contains("data-mailx-"), "{expanded_html}");
        assert!(expanded_html.contains("Reply body"), "{expanded_html}");
        assert!(
            expanded_html.contains("Quoted body next Friday at 15:00."),
            "{expanded_html}"
        );
        // ConversationOnly resolves via should_fold(in_conversation) and handle_document honors `?conversation=1`.
        assert!(!mailx_core::QuoteFoldMode::ConversationOnly.should_fold(false));
        assert!(mailx_core::QuoteFoldMode::ConversationOnly.should_fold(true));
        let runtime = state.ready_runtime().unwrap();
        let eml_path = dir.path().join("conv-only.eml");
        std::fs::write(&eml_path, raw).unwrap();
        let local_folder = runtime.core.create_local_folder("Quotes", None).unwrap();
        runtime
            .core
            .import_local_messages(&local_folder.id, &[eml_path])
            .unwrap();
        let imported_page = runtime
            .core
            .list_emails(&mailx_core::EmailListQuery {
                folder_id: Some(local_folder.id),
                ..Default::default()
            })
            .unwrap();
        let runtime_email_id = &imported_page.items[0].id;
        let runtime_prepared = store
            .prepare_email(
                session,
                &runtime.core,
                runtime_email_id.clone(),
                false,
                false,
                None,
            )
            .await
            .unwrap();
        runtime
            .run_settings(|s| {
                s.patch(mailx_core::SettingsPatch {
                    appearance: Some(mailx_core::AppearanceSettings {
                        fold_quoted_replies: mailx_core::QuoteFoldMode::ConversationOnly,
                        ..mailx_core::AppearanceSettings::default()
                    }),
                    ..mailx_core::SettingsPatch::default()
                })
            })
            .await
            .unwrap();
        let app = body_routes().with_state(Arc::clone(&state));
        let single_req = axum::http::Request::builder()
            .uri(format!(
                "/body/{runtime_email_id}/{}/document",
                runtime_prepared.document_token
            ))
            .body(Body::empty())
            .unwrap();
        let single_resp = tower::ServiceExt::oneshot(app.clone(), single_req)
            .await
            .unwrap();
        assert_eq!(single_resp.status(), StatusCode::OK);
        let single_bytes = single_resp.into_body().collect().await.unwrap().to_bytes();
        let single_html = std::str::from_utf8(&single_bytes).unwrap();
        assert!(
            !single_html.contains("<details class=\"mailx-quote\""),
            "{single_html}"
        );

        let conv_req = axum::http::Request::builder()
            .uri(format!(
                "/body/{runtime_email_id}/{}/document?conversation=1",
                runtime_prepared.document_token
            ))
            .body(Body::empty())
            .unwrap();
        let conv_resp = tower::ServiceExt::oneshot(app.clone(), conv_req)
            .await
            .unwrap();
        assert_eq!(conv_resp.status(), StatusCode::OK);
        let conv_bytes = conv_resp.into_body().collect().await.unwrap().to_bytes();
        let conv_html = std::str::from_utf8(&conv_bytes).unwrap();
        assert!(
            conv_html.contains("<details class=\"mailx-quote\">"),
            "{conv_html}"
        );

        let bad_req = axum::http::Request::builder()
            .uri(format!(
                "/body/{runtime_email_id}/{}/document?conversation=bogus",
                runtime_prepared.document_token
            ))
            .body(Body::empty())
            .unwrap();
        let bad_resp = tower::ServiceExt::oneshot(app, bad_req).await.unwrap();
        assert_eq!(bad_resp.status(), StatusCode::NOT_FOUND);
        // L1 action detection still annotates the reply while skipping the expanded quoted history.
        let actions = store
            .list_document_actions(email_id, &prepared.document_token)
            .unwrap();
        assert!(!actions.items.is_empty(), "expected reply L1 action");
        assert!(
            actions.items.iter().all(|item| {
                !item
                    .matched_text
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .contains("friday")
            }),
            "quoted history should not create server L1 actions: {:?}",
            actions.items
        );

        // Cached translation & inline bilingual views also unwrap quotes cleanly.
        for include_quotes in [false, true] {
            core.body_test_translation(email_id, "zh-Hans", include_quotes)
                .unwrap();
            let tr_prepared = store
                .prepare_email(
                    session,
                    &core,
                    email_id.clone(),
                    false,
                    false,
                    Some(("zh-Hans".into(), include_quotes)),
                )
                .await
                .unwrap();
            for bilingual in [None, Some(mailx_core::TranslationComparisonStyle::Quote)] {
                let tr_resp = store
                    .serve_document(
                        &core,
                        ServeDocumentOptions {
                            email_id,
                            token: &tr_prepared.document_token,
                            dark: false,
                            bilingual,
                            base_css: "",
                            locale: SupportedLocale::En,
                            fold_quoted_replies: false,
                            detect_action_items: true,
                            body_origin: "",
                            csp: &csp,
                        },
                    )
                    .await
                    .unwrap();
                let tr_bytes = tr_resp.into_body().collect().await.unwrap().to_bytes();
                let tr_html = std::str::from_utf8(&tr_bytes).unwrap();
                assert!(
                    !tr_html.contains("<details class=\"mailx-quote\""),
                    "{tr_html}"
                );
                assert!(!tr_html.contains("data-mailx-"), "{tr_html}");
                assert!(tr_html.contains("[zh-Hans] Reply body"), "{tr_html}");
                if bilingual.is_some() {
                    assert!(tr_html.contains("Reply body"), "{tr_html}");
                }
                if include_quotes {
                    assert!(tr_html.contains("[zh-Hans] Quoted body"), "{tr_html}");
                } else {
                    assert!(tr_html.contains("Quoted body"), "{tr_html}");
                    assert!(!tr_html.contains("[zh-Hans] Quoted body"), "{tr_html}");
                }
            }
        }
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

    #[tokio::test]
    async fn print_job_prepares_serves_with_modal_csp_and_revokes_with_session() {
        let raw = concat!(
            "From: Alice <alice@example.com>\r\n",
            "To: Bob <bob@example.com>\r\n",
            "Subject: Web Print Report\r\n",
            "Date: Wed, 01 Apr 2026 10:30:00 +0000\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<p>Quarterly summary</p><a href=\"https://example.com/view\">View</a>"
        )
        .as_bytes();
        let dir = crate::test_support::instance_dir();
        let (core, ids) =
            MailxCore::body_test_fixture(dir.path(), tokio::runtime::Handle::current(), &[raw])
                .unwrap();
        let (state, session_info) = body_session(dir.path()).await;
        let store = Arc::clone(&state.ready_runtime().unwrap().body_store);
        let session = BodySession {
            state: &state,
            origin: None,
            access: &state.settings().values.access,
            hash: &session_info.session_hash,
        };
        let prepared = store
            .prepare_print(
                session,
                &core,
                PreparePrintOptions {
                    items: &[mailx_core::mail::print::PrintEmailItemRequest {
                        email_id: ids[0].clone(),
                        load_remote_images: false,
                        translation: None,
                        comparison_layout: None,
                        comparison_style: None,
                        openpgp_decrypted: false,
                    }],
                    policy: RemoteImagePolicy::Ask,
                    include_quotes: false,
                    appearance: &mailx_core::AppearanceSettings::default(),
                    locale: SupportedLocale::En,
                    body_origin: "",
                },
            )
            .await
            .unwrap();
        let expected_subject = core.get_email(&ids[0]).unwrap().summary.subject;
        let job = store.resolve_print(&prepared.print_token).unwrap();
        assert!(job.html.contains(&expected_subject));
        assert!(job.html.contains("Quarterly summary"));
        assert!(job.html.contains("href=\"https://example.com/view\""));
        assert!(!job.html.contains("filter:invert(1)"));
        let csp = resolve_print_csp(&HeaderMap::new(), &state, job.script_sha256);
        assert!(csp.contains("sandbox allow-scripts allow-modals;"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains(job.script_sha256));

        // Print member tokens live in print_documents and cannot resolve as reader documents.
        let (member_email_id, member_token) = job.members[0].clone();
        assert!(store.resolve(&member_email_id, &member_token).is_err());
        assert!(
            store
                .resolve_print_member(&member_email_id, &member_token)
                .is_ok()
        );

        store.revoke_sessions(|hash| hash == session_info.session_hash);
        assert!(store.resolve_print(&prepared.print_token).is_err());
        assert!(
            store
                .resolve_print_member(&member_email_id, &member_token)
                .is_err()
        );
    }

    #[test]
    fn resolve_print_csp_uses_explicit_body_origin_in_dual_origin_mode() {
        let dir = crate::test_support::instance_dir();
        let mut config = ServerConfig::from_lookup(|key| match key {
            "MAILX_BODY_ORIGIN" => Some("https://body.mailx.example".to_owned()),
            _ => None,
        })
        .unwrap();
        config.data_dir = dir.path().to_path_buf();
        let state = AppState::new(config).unwrap();
        let hash = mailx_core::mail::print::print_host_script_hash();
        let csp = resolve_print_csp(&HeaderMap::new(), &state, hash);
        assert!(csp.contains("sandbox allow-scripts allow-modals;"));
        assert!(csp.contains("img-src https://body.mailx.example data: blob:;"));
        assert!(!csp.contains("img-src 'self'"));
        assert!(csp.contains("frame-ancestors 'none'"));
    }
}
