//! Shared reader body source, theme CSS, and token pruning helpers used by
//! host-isolated body protocols (`desktop`, `server`, `mobile-ffi`).
//!
//! Each host owns its own URL routing, CSP headers, multi-tenant isolation, and
//! platform-specific iframe/WebView mechanics, while sharing the underlying
//! `Email` / `Draft` core binding adapter and appearance/dark-mode CSS helpers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    AppError, AppearanceSettings, BodyBinding, DraftBodyBinding, ErrorCode, MailxCore,
    OpenPgpBodyBinding, SupportedLocale,
    diagnostics::DiagnosticEvent,
    mail::render::{self, EmbeddedImage, InlineImage, OriginalImage},
    settings::mail_body_css,
};

/// Default lifetime of a single-reading isolated body document token.
pub const BODY_TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// Inverts the whole page, then inverts images back so photos keep their colors.
/// The canvas color is the inverse of the app's near-black background.
/// The desktop reader can keep the sender's palette by marking the document root;
/// host-injected quote pills and blocked-image placeholders adapt to dark surfaces
/// when full-page inversion is skipped.
pub const DARK_BODY_CSS: &str = concat!(
    "html:where(:not(.mailx-original-dark)){background:#e8e8e8;filter:invert(1) hue-rotate(180deg)}",
    ":where(html:not(.mailx-original-dark)) img{filter:invert(1) hue-rotate(180deg)}",
    "html:where(.mailx-original-dark){background:#171717}",
    "html:where(.mailx-original-dark) details.mailx-quote>summary{background:#27272a;color:#a1a1aa}",
    "html:where(.mailx-original-dark) details.mailx-quote>summary:hover{background:#3f3f46;color:#e4e4e7}",
    "html:where(.mailx-original-dark) .mailx-blocked-image{background-color:rgba(148,163,184,0.1)!important;border-color:rgba(148,163,184,0.32)!important;color:#94a3b8!important}",
);

/// Returns [`DARK_BODY_CSS`] when `dark_mode` is enabled, or an empty string in light mode.
pub const fn body_dark_css(dark_mode: bool) -> &'static str {
    if dark_mode { DARK_BODY_CSS } else { "" }
}

/// Renders the canonical reader stylesheet from `appearance` plus optional dark-mode inversion.
pub fn render_body_css(appearance: &AppearanceSettings, dark_mode: bool) -> String {
    let mut css = mail_body_css(appearance);
    if dark_mode {
        css.push_str(DARK_BODY_CSS);
    }
    css
}

/// Removes expired entries from a host's document token map and evicts the
/// soonest-to-expire entries until fewer than `max_documents` remain so a new
/// token can be inserted without exceeding capacity.
///
/// Invokes `on_evict` for every removed entry (for example, to release cached
/// remote images held by its [`BodySource`]).
pub fn prune_body_tokens<T>(
    documents: &mut HashMap<String, T>,
    max_documents: usize,
    now: Instant,
    expires_at: impl Fn(&T) -> Instant,
    mut on_evict: impl FnMut(&T),
) {
    documents.retain(|_, document| {
        if now < expires_at(document) {
            true
        } else {
            on_evict(document);
            false
        }
    });
    while max_documents > 0 && documents.len() >= max_documents {
        let Some(oldest) = documents
            .iter()
            .min_by_key(|(_, document)| expires_at(document))
            .map(|(token, _)| token.clone())
        else {
            break;
        };
        if let Some(removed) = documents.remove(&oldest) {
            on_evict(&removed);
        }
    }
}

/// Unified reader source shared across isolated host body protocols.
///
/// Received emails, draft previews and decrypted OpenPGP messages share token
/// lifecycle, CSP, and resource routing while keeping their core bindings
/// distinct; a draft can never fetch remote images or address inline parts by
/// index, and a decrypted message (held only in memory, docs/architecture/openpgp.md)
/// never fetches remote images and is never translated.
#[derive(Clone)]
pub enum BodySource {
    Email(BodyBinding),
    Draft(DraftBodyBinding),
    OpenPgp(OpenPgpBodyBinding),
    /// Isolated original. No image downloads, translation, or ordinary email binding.
    Move(crate::MoveBodyBinding),
}

impl From<BodyBinding> for BodySource {
    fn from(binding: BodyBinding) -> Self {
        Self::Email(binding)
    }
}

impl From<DraftBodyBinding> for BodySource {
    fn from(binding: DraftBodyBinding) -> Self {
        Self::Draft(binding)
    }
}

impl From<OpenPgpBodyBinding> for BodySource {
    fn from(binding: OpenPgpBodyBinding) -> Self {
        Self::OpenPgp(binding)
    }
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

impl BodySource {
    pub fn email_id(&self) -> &str {
        match self {
            Self::Email(binding) => binding.email_id(),
            Self::Draft(binding) => binding.draft_id(),
            Self::Move(binding) => binding.email_id(),
            Self::OpenPgp(binding) => binding.email_id(),
        }
    }

    pub fn account_id(&self) -> &str {
        match self {
            Self::Email(binding) => binding.account_id(),
            Self::Draft(binding) => binding.account_id(),
            Self::Move(binding) => binding.account_id(),
            Self::OpenPgp(binding) => binding.account_id(),
        }
    }

    pub fn release_remote_images(&self) {
        if let Self::Email(binding) = self {
            binding.release_remote_images();
        }
    }

    pub fn email(&self) -> Result<BodyBinding, AppError> {
        match self {
            Self::Email(binding) => Ok(binding.clone()),
            Self::Draft(_) | Self::OpenPgp(_) | Self::Move(_) => Err(missing()),
        }
    }

    pub async fn document(&self, core: &MailxCore) -> Result<String, AppError> {
        match self {
            Self::Email(binding) => Ok(core.body_document_bound(binding.clone()).await?.html),
            Self::Draft(binding) => core.draft_body_document(binding.clone()).await,
            Self::Move(binding) => binding.document(core).await,
            Self::OpenPgp(binding) => core.openpgp_body_document(binding.clone()).await,
        }
    }

    pub async fn links(&self, core: &MailxCore) -> Result<Vec<String>, AppError> {
        match self {
            Self::Email(binding) => Ok(core
                .body_links(binding.email_id().to_owned(), Some(binding.clone()))
                .await?
                .links),
            Self::Draft(binding) => core.draft_body_links(binding.clone()).await,
            Self::Move(binding) => binding.links(core).await,
            Self::OpenPgp(binding) => core.openpgp_body_links(binding.clone()).await,
        }
    }

    pub async fn link(&self, core: &MailxCore, index: usize) -> Result<String, AppError> {
        match self {
            Self::Email(binding) => {
                core.body_link(binding.email_id().to_owned(), index, Some(binding.clone()))
                    .await
            }
            Self::Draft(_) | Self::OpenPgp(_) | Self::Move(_) => self
                .links(core)
                .await?
                .get(index)
                .cloned()
                .ok_or_else(missing),
        }
    }

    pub async fn part(&self, core: &MailxCore, cid: String) -> Result<InlineImage, AppError> {
        match self {
            Self::Email(binding) => core.body_part(binding.clone(), cid).await,
            Self::Draft(binding) => core.draft_body_part(binding.clone(), cid).await,
            Self::Move(binding) => binding.part(core, cid).await,
            Self::OpenPgp(binding) => core.openpgp_body_part(binding.clone(), cid).await,
        }
    }

    pub async fn part_index(
        &self,
        core: &MailxCore,
        index: usize,
    ) -> Result<InlineImage, AppError> {
        match self {
            Self::Email(binding) => core.body_part_at(binding.clone(), index).await,
            // Drafts always name their images by Content-ID.
            Self::Draft(_) => Err(missing()),
            Self::Move(binding) => binding.part_index(core, index).await,
            Self::OpenPgp(binding) => core.openpgp_body_part_at(binding.clone(), index).await,
        }
    }

    /// The raw message the document was rendered from. Blocking.
    fn raw(&self, core: &MailxCore) -> Result<Arc<Vec<u8>>, AppError> {
        match self {
            Self::Email(binding) => core.body_raw_bound(binding).map(Arc::new),
            // Draft images are checked when they are inserted.
            Self::Draft(_) => Err(missing()),
            Self::OpenPgp(binding) => core.openpgp_body_raw(binding),
            Self::Move(_) => Err(missing()),
        }
    }

    /// Puts a notice in place of every embedded image that is too large to show,
    /// so a message made of one such picture does not look empty. Hosts call it
    /// after translation and before binding. `can_save` offers the original file
    /// and belongs to hosts that handle that action.
    ///
    /// An add-on of reading: whatever goes wrong is logged and the document comes
    /// back as it was. Only a document that shows embedded images costs a read of
    /// the raw message.
    pub async fn explain_oversized_images(
        &self,
        core: &MailxCore,
        html: String,
        locale: SupportedLocale,
        can_save: bool,
    ) -> String {
        if matches!(self, Self::Draft(_) | Self::Move(_)) || !render::has_embedded_images(&html) {
            return html;
        }
        let html = Arc::new(html);
        let (source, opened, served) = (self.clone(), core.clone(), Arc::clone(&html));
        let internal = || AppError::new(ErrorCode::Internal);
        let explained = tokio::task::spawn_blocking(move || {
            let raw = source.raw(&opened)?;
            render::explain_oversized_images(&served, &raw, locale, can_save)
                .map_err(|_| internal())
        })
        .await
        .unwrap_or_else(|_| Err(internal()))
        .unwrap_or_else(|error| {
            core.emit_diagnostic(DiagnosticEvent::OversizedImageFailure { code: error.code });
            None
        });
        explained.unwrap_or_else(|| Arc::unwrap_or_clone(html))
    }

    /// The original file of an embedded image that is too large to show, to be
    /// saved and never displayed. Refuses every other part.
    pub async fn oversized_image(
        &self,
        core: &MailxCore,
        image: EmbeddedImage,
    ) -> Result<OriginalImage, AppError> {
        let (source, core) = (self.clone(), core.clone());
        tokio::task::spawn_blocking(move || {
            render::oversized_original(&source.raw(&core)?, &image).map_err(|_| missing())
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreateDraftRequest;
    use uuid::Uuid;

    #[test]
    fn dark_body_css_and_render_body_css_compose_appearance_and_dark_mode() {
        assert_eq!(body_dark_css(false), "");
        assert_eq!(body_dark_css(true), DARK_BODY_CSS);
        assert!(DARK_BODY_CSS.contains("filter:invert(1) hue-rotate(180deg)"));
        assert!(
            DARK_BODY_CSS.contains("details.mailx-quote>summary{background:#27272a;color:#a1a1aa}")
        );
        assert!(DARK_BODY_CSS.contains(".mailx-blocked-image{"));

        let appearance = AppearanceSettings {
            mail_font: "Georgia".into(),
            mail_font_size: 16,
            accent_color: "#0ea5e9".into(),
            ..AppearanceSettings::default()
        };
        let expected_base = mail_body_css(&appearance);
        let light = render_body_css(&appearance, false);
        assert_eq!(light, expected_base);
        assert!(!light.contains(DARK_BODY_CSS));

        let dark = render_body_css(&appearance, true);
        assert_eq!(dark, format!("{expected_base}{DARK_BODY_CSS}"));
        assert!(dark.contains("\"Georgia\""));
        assert!(dark.contains("font-size:16px"));
        assert!(dark.contains(DARK_BODY_CSS));
    }

    #[test]
    fn prune_body_tokens_removes_expired_and_evicts_oldest_at_capacity() {
        let now = Instant::now();
        let mut docs: HashMap<String, (Instant, &'static str)> = HashMap::new();
        docs.insert("expired".into(), (now, "expired"));
        docs.insert(
            "oldest-live".into(),
            (now + Duration::from_secs(10), "oldest-live"),
        );
        docs.insert(
            "newer-live".into(),
            (now + Duration::from_secs(60), "newer-live"),
        );

        let mut evicted = Vec::new();
        prune_body_tokens(
            &mut docs,
            2,
            now,
            |(expires_at, _)| *expires_at,
            |(_, label)| evicted.push(*label),
        );

        assert_eq!(docs.len(), 1);
        assert!(docs.contains_key("newer-live"));
        assert!(evicted.contains(&"expired"));
        assert!(evicted.contains(&"oldest-live"));
        assert_eq!(evicted.len(), 2);
    }

    #[tokio::test]
    async fn body_source_dispatches_email_and_draft_bindings() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        let raw = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
             --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
             <p>Hello</p><img src=\"cid:logo@example.invalid\"><img src=\"photo.png\">\
             <a href=\"https://sender.example/read\">Read</a>\r\n\
             --rel\r\nContent-Type: image/png\r\n\
             Content-ID: <logo@example.invalid>\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
             --rel\r\nContent-Type: image/png\r\n\
             Content-Location: photo.png\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--rel--\r\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_bytes()],
        )
        .unwrap();

        // Email BodySource
        let email_id = ids[0].clone();
        let links_info = core.body_links(email_id.clone(), None).await.unwrap();
        let email_source = BodySource::from(links_info.binding);
        assert_eq!(email_source.email_id(), email_id);
        assert!(!email_source.account_id().is_empty());
        assert!(email_source.email().is_ok());
        let html = email_source.document(&core).await.unwrap();
        assert!(html.contains("Hello"));
        assert_eq!(
            email_source.links(&core).await.unwrap(),
            vec!["https://sender.example/read".to_owned()]
        );
        assert_eq!(
            email_source.link(&core, 0).await.unwrap(),
            "https://sender.example/read"
        );
        let cid_img = email_source
            .part(&core, "logo@example.invalid".into())
            .await
            .unwrap();
        assert_eq!(cid_img.mime_type, "image/png");
        let idx_img = email_source.part_index(&core, 2).await.unwrap();
        assert_eq!(idx_img.mime_type, "image/png");
        email_source.release_remote_images();

        // Draft BodySource
        let draft = core
            .draft_create(
                CreateDraftRequest {
                    sender_address: None,
                    account_id: None,
                    to: vec![],
                    cc: vec![],
                    bcc: vec![],
                    subject: "Draft body source test".into(),
                    body_html: "<p>Draft text</p><a href=\"https://draft.example/go\">Go</a>"
                        .into(),
                    client_mutation_id: Uuid::new_v4().to_string(),
                    signature: None,
                    template: None,
                },
                "",
            )
            .unwrap();
        let draft_binding = core
            .prepare_draft_body(draft.id.clone(), draft.revision)
            .await
            .unwrap();
        let draft_source = BodySource::from(draft_binding);
        assert_eq!(draft_source.email_id(), draft.id);
        assert_eq!(draft_source.account_id(), draft.account_id);
        assert_eq!(
            draft_source.email().err().map(|e| e.code),
            Some(ErrorCode::NotFound)
        );
        assert!(
            draft_source
                .document(&core)
                .await
                .unwrap()
                .contains("Draft text")
        );
        assert_eq!(
            draft_source.links(&core).await.unwrap(),
            vec!["https://draft.example/go".to_owned()]
        );
        assert_eq!(
            draft_source.link(&core, 0).await.unwrap(),
            "https://draft.example/go"
        );
        assert_eq!(
            draft_source.link(&core, 1).await.unwrap_err().code,
            ErrorCode::NotFound
        );
        assert_eq!(
            draft_source
                .part_index(&core, 0)
                .await
                .err()
                .map(|e| e.code),
            Some(ErrorCode::NotFound)
        );
        draft_source.release_remote_images();

        // Draft images were checked when they were inserted: nothing to explain.
        let page = r#"<img data-mailx-cid="logo@example.invalid">"#.to_owned();
        assert_eq!(
            draft_source
                .explain_oversized_images(&core, page.clone(), SupportedLocale::En, true)
                .await,
            page
        );
        assert!(
            draft_source
                .oversized_image(
                    &core,
                    EmbeddedImage::ContentId("logo@example.invalid".into())
                )
                .await
                .is_err()
        );
    }

    #[derive(Default)]
    struct RecordedDiagnostics(std::sync::Mutex<Vec<DiagnosticEvent>>);

    struct RecordingEvents(Arc<RecordedDiagnostics>);

    impl crate::EventSink for RecordingEvents {
        fn emit(&self, _: &crate::CoreEvent) {}
        fn diagnostics(&self) -> Option<crate::diagnostics::DiagnosticSink> {
            let recorded = Arc::clone(&self.0);
            Some(Arc::new(move |event| {
                recorded.0.lock().unwrap().push(event);
            }))
        }
    }

    impl RecordedDiagnostics {
        fn oversized_image_failures(&self) -> Vec<serde_json::Value> {
            let events = self.0.lock().unwrap();
            events
                .iter()
                .filter(|event| matches!(event, DiagnosticEvent::OversizedImageFailure { .. }))
                .map(|event| serde_json::to_value(event).unwrap())
                .collect()
        }
    }

    async fn picture_source(
        dir: &std::path::Path,
        picture: &[u8],
    ) -> (MailxCore, BodySource, String, Arc<RecordedDiagnostics>) {
        let raw = MailxCore::body_test_picture(picture);
        let recorded = Arc::new(RecordedDiagnostics::default());
        let (core, ids) = MailxCore::body_test_fixture_with_events(
            dir,
            tokio::runtime::Handle::current(),
            &[&raw],
            Arc::new(RecordingEvents(Arc::clone(&recorded))),
        )
        .unwrap();
        let links = core.body_links(ids[0].clone(), None).await.unwrap();
        let source = BodySource::from(links.binding);
        let html = source.document(&core).await.unwrap();
        (core, source, html, recorded)
    }

    fn picture_reference() -> EmbeddedImage {
        EmbeddedImage::ContentId("picture@example.invalid".into())
    }

    #[tokio::test]
    async fn an_oversized_picture_is_explained_saved_unchanged_and_never_served() {
        let dir = tempfile::tempdir().unwrap();
        let picture = MailxCore::body_test_png(6000, 6100);
        let (core, source, html, recorded) = picture_source(dir.path(), &picture).await;

        let shown = source
            .explain_oversized_images(&core, html.clone(), SupportedLocale::ZhCn, true)
            .await;
        assert!(shown.contains("Picture below"), "{shown}");
        assert!(shown.contains("图片分辨率过高，无法直接预览"), "{shown}");
        assert!(
            shown.contains("data-oversized-cid=\"picture@example.invalid\""),
            "{shown}"
        );
        assert!(!shown.contains("<img"), "{shown}");

        let original = source
            .oversized_image(&core, picture_reference())
            .await
            .unwrap();
        assert_eq!(original.bytes, picture);
        assert_eq!(original.mime_type, "image/png");
        assert_eq!(
            source
                .part(&core, "picture@example.invalid".into())
                .await
                .err()
                .map(|error| error.code),
            Some(ErrorCode::NotFound)
        );
        assert!(recorded.oversized_image_failures().is_empty());
    }

    #[tokio::test]
    async fn a_picture_within_the_limit_is_served_and_has_no_original_to_save() {
        let dir = tempfile::tempdir().unwrap();
        let picture = MailxCore::body_test_png(6000, 6000);
        let (core, source, html, _) = picture_source(dir.path(), &picture).await;
        assert_eq!(
            source
                .explain_oversized_images(&core, html.clone(), SupportedLocale::ZhCn, true)
                .await,
            html
        );
        let served = source
            .part(&core, "picture@example.invalid".into())
            .await
            .unwrap();
        assert_eq!(served.bytes, picture);
        assert!(
            source
                .oversized_image(&core, picture_reference())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn the_text_stays_readable_when_an_oversized_picture_cannot_be_checked() {
        let dir = tempfile::tempdir().unwrap();
        let picture = MailxCore::body_test_png(6000, 6100);
        let (core, source, html, recorded) = picture_source(dir.path(), &picture).await;

        // The raw message is gone from disk; the sanitized text is still cached.
        let mut folders = vec![dir.path().to_path_buf()];
        let mut removed = 0;
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                if entry.file_type().unwrap().is_dir() {
                    folders.push(entry.path());
                } else if name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    std::fs::remove_file(entry.path()).unwrap();
                    removed += 1;
                }
            }
        }
        assert_eq!(removed, 1, "the fixture stores one raw message");

        assert_eq!(source.document(&core).await.unwrap(), html);
        assert_eq!(
            source
                .explain_oversized_images(&core, html.clone(), SupportedLocale::ZhCn, true)
                .await,
            html
        );
        // The log says that it happened and why, and nothing about the message.
        let failures = recorded.oversized_image_failures();
        let [failure] = failures.as_slice() else {
            panic!("one failure is one record: {failures:?}");
        };
        let fields = failure.as_object().unwrap();
        assert_eq!(fields["event"], "oversized_image_failure");
        assert!(fields["code"].is_string(), "{failure}");
        assert_eq!(fields.len(), 2, "{failure}");
        assert!(
            source
                .oversized_image(&core, picture_reference())
                .await
                .is_err()
        );
    }
}
