//! A backup is never an ordinary message. In particular it cannot acquire
//! remote images, translation, action items, print or a mailbox id.
use super::{AppError, BodySource, MailxCore, SupportedLocale, missing};
use mailx_core::{BackupBodyBinding, BodyBinding, mail::render::InlineImage};

#[derive(Clone)]
pub(super) enum Source {
    Mail(BodySource),
    Backup(BackupBodyBinding),
}
impl From<BodySource> for Source {
    fn from(source: BodySource) -> Self {
        Self::Mail(source)
    }
}
impl Source {
    pub(super) fn email_id(&self) -> &str {
        match self {
            Self::Mail(m) => m.email_id(),
            Self::Backup(b) => b.copy_id(),
        }
    }
    pub(super) fn email(&self) -> Result<BodyBinding, AppError> {
        match self {
            Self::Mail(m) => m.email(),
            Self::Backup(_) => Err(missing()),
        }
    }
    pub(super) fn release_remote_images(&self) {
        if let Self::Mail(m) = self {
            m.release_remote_images()
        }
    }
    pub(super) async fn document(&self, core: &MailxCore) -> Result<String, AppError> {
        match self {
            Self::Mail(m) => m.document(core).await,
            Self::Backup(b) => b.document(core).await,
        }
    }
    pub(super) async fn links(&self, core: &MailxCore) -> Result<Vec<String>, AppError> {
        match self {
            Self::Mail(m) => m.links(core).await,
            Self::Backup(b) => b.links(core).await,
        }
    }
    pub(super) async fn link(&self, core: &MailxCore, index: usize) -> Result<String, AppError> {
        // Backup links are listed to the issuing session directly. Never
        // broadcast a historical document token or its URLs on mailbox SSE.
        match self {
            Self::Mail(m) => m.link(core, index).await,
            Self::Backup(_) => Err(missing()),
        }
    }
    pub(super) async fn part(
        &self,
        core: &MailxCore,
        cid: String,
    ) -> Result<InlineImage, AppError> {
        match self {
            Self::Mail(m) => m.part(core, cid).await,
            Self::Backup(b) => b.part(core, cid).await,
        }
    }
    pub(super) async fn part_index(
        &self,
        core: &MailxCore,
        index: usize,
    ) -> Result<InlineImage, AppError> {
        match self {
            Self::Mail(m) => m.part_index(core, index).await,
            Self::Backup(b) => b.part_index(core, index).await,
        }
    }
    pub(super) async fn explain_oversized_images(
        &self,
        core: &MailxCore,
        html: String,
        locale: SupportedLocale,
        save: bool,
    ) -> String {
        match self {
            Self::Mail(m) => m.explain_oversized_images(core, html, locale, save).await,
            Self::Backup(_) => html,
        }
    }
}
