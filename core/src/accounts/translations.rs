//! Translation cache operations. Nothing here sees a service key or mail text
//! that has not already been stored.
use super::AccountService;
use crate::{
    AppError,
    storage::{
        bodies::{BodyIdentity, StoredBlob},
        translations::{NewTranslation, StoredTranslation, TranslationKey, TranslationStats},
    },
};

impl AccountService {
    pub(crate) fn translation_subject(&self, email_id: &str) -> Result<Option<String>, AppError> {
        self.storage.translation_subject(email_id)
    }

    pub(crate) fn translation_get(
        &self,
        key: &TranslationKey<'_>,
    ) -> Result<Option<StoredTranslation>, AppError> {
        self.storage.translation_get(key)
    }

    /// Writes only while the message still has the body the translation was
    /// made from (or transparently upgraded from that partial cache with
    /// unchanged HTML/links); `false` means it changed in the meantime and
    /// nothing was written.
    pub(crate) fn translation_put(
        &mut self,
        identity: &BodyIdentity,
        expected: &(StoredBlob, u32),
        row: &NewTranslation<'_>,
    ) -> Result<bool, AppError> {
        let Some((current, version, upgraded_from)) =
            self.storage.body_stamp_with_upgrade(identity)?
        else {
            return Ok(false);
        };
        if version != expected.1
            || (current != expected.0 && upgraded_from.as_ref() != Some(&expected.0))
        {
            return Ok(false);
        }
        let target = NewTranslation {
            raw_sha256: &current.sha256,
            ..*row
        };
        self.storage.translation_put(&target)?;
        Ok(true)
    }

    pub(crate) fn translation_delete_message(&mut self, email_id: &str) -> Result<(), AppError> {
        super::validate_email_id(email_id)?;
        self.storage.translation_delete_message(email_id)
    }

    pub(crate) fn translation_delete_all(&mut self) -> Result<(), AppError> {
        self.storage.translation_delete_all()
    }

    pub(crate) fn translation_stats(&self) -> Result<TranslationStats, AppError> {
        self.storage.translation_stats()
    }
}
