//! A recovery document has no routable identity. Each resource read rechecks
//! the displayed version and local MIME reference, including after parsing.
use super::MailxCore;
use crate::{
    AppError, ErrorCode, MoveOriginal,
    mail::render::{self, InlineImage, Rendered},
    storage::{bodies::StoredBlob, moves::recovery::RecoveryKey},
};

#[derive(Clone)]
pub struct MoveBodyBinding {
    key: RecoveryKey,
    blob: StoredBlob,
    partial: bool,
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

impl MoveBodyBinding {
    pub(crate) fn email_id(&self) -> &str {
        &self.key.message
    }
    pub(crate) fn account_id(&self) -> &str {
        &self.key.account
    }

    fn check(&self, core: &MailxCore) -> Result<(), AppError> {
        let (current, partial) = core.read_accounts()?.storage().move_body_ref(&self.key)?;
        if current != self.blob || partial != self.partial {
            return Err(missing());
        }
        Ok(())
    }

    async fn with_rendered<T: Send + 'static>(
        &self,
        core: &MailxCore,
        read: impl FnOnce(Rendered, &[u8]) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let (binding, core) = (self.clone(), core.clone());
        tokio::task::spawn_blocking(move || {
            binding.check(&core)?;
            let blobs = core.read_accounts()?.body_blobs();
            let bytes = blobs.read(&binding.blob).map_err(|_| missing())?;
            let rendered = render::render_stored(&bytes, binding.email_id(), binding.partial)
                .map_err(|_| missing())?;
            let result = read(rendered, &bytes)?;
            binding.check(&core)?;
            Ok(result)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub(crate) async fn document(&self, core: &MailxCore) -> Result<String, AppError> {
        self.with_rendered(core, |body, _| body.sanitized_html.ok_or_else(missing))
            .await
    }
    pub(crate) async fn links(&self, core: &MailxCore) -> Result<Vec<String>, AppError> {
        self.with_rendered(core, |body, _| Ok(body.links)).await
    }
    pub(crate) async fn part(
        &self,
        core: &MailxCore,
        cid: String,
    ) -> Result<InlineImage, AppError> {
        self.with_rendered(core, move |body, bytes| {
            let part = body
                .parts
                .iter()
                .find(|p| {
                    p.content_id
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case(&cid))
                })
                .ok_or_else(missing)?;
            render::inline_image(bytes, part.part_index, &cid).map_err(|_| missing())
        })
        .await
    }
    pub(crate) async fn part_index(
        &self,
        core: &MailxCore,
        index: usize,
    ) -> Result<InlineImage, AppError> {
        self.with_rendered(core, move |body, bytes| {
            if !body.parts.iter().any(|p| p.part_index == index) {
                return Err(missing());
            }
            render::inline_image_at(bytes, index).map_err(|_| missing())
        })
        .await
    }
}

impl MailxCore {
    pub async fn prepare_move_body(
        &self,
        original: MoveOriginal,
    ) -> Result<MoveBodyBinding, AppError> {
        let core = self.clone();
        let key = RecoveryKey::try_from(original)?;
        tokio::task::spawn_blocking(move || {
            let (blob, partial) = core.read_accounts()?.storage().move_body_ref(&key)?;
            Ok(MoveBodyBinding { key, blob, partial })
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))?
    }
}

#[cfg(test)]
mod tests {
    use crate::{BodySource, MailxCore, MoveBatchKey, MoveOriginal, SaveMoveOriginal};

    #[tokio::test]
    async fn recovery_resources_are_local_only_and_expire_with_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let png = MailxCore::body_test_png(1, 1);
        let mime = MailxCore::body_test_picture(&png);
        let (core, ids) =
            MailxCore::body_test_fixture(dir.path(), tokio::runtime::Handle::current(), &[&mime])
                .unwrap();
        let id = ids[0].clone();
        let identity = core.accounts().unwrap().body_identity(&id).unwrap();
        let batch_id = uuid::Uuid::new_v4().to_string();
        {
            let mut service = core.accounts().unwrap();
            let tx = service.storage_mut().db.transaction().unwrap();
            crate::storage::moves::isolate_for_test(&tx, &batch_id, &id);
            tx.execute(
                "UPDATE message_bodies SET is_partial=1 WHERE message_id=?1",
                [&id],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let mut original = MoveOriginal {
            email_id: id.clone(),
            batch: MoveBatchKey {
                account_id: identity.account_id,
                batch_id,
                version: "2".into(),
            },
        };
        assert!(core.body_links(id.clone(), None).await.is_err());
        let details = core
            .move_details(crate::MoveDetailQuery {
                batch: original.batch.clone(),
                after: None,
            })
            .unwrap();
        assert_eq!(details.items.len(), 1);
        assert!(details.items[0].has_body && !details.items[0].complete);
        let source = BodySource::Move(core.prepare_move_body(original.clone()).await.unwrap());
        assert!(source.email().is_err());
        assert!(!source.document(&core).await.unwrap().is_empty());
        assert_eq!(
            source
                .part(&core, "picture@example.invalid".to_owned())
                .await
                .unwrap()
                .bytes,
            png
        );
        assert!(source.part_index(&core, 9999).await.is_err());
        assert!(
            core.save_move_original(SaveMoveOriginal {
                original: original.clone(),
                target_folder_id: "dest".into(),
                request_id: uuid::Uuid::new_v4().to_string()
            })
            .is_err()
        );
        assert!(core.claim_move_notice(original.batch.clone()).unwrap());
        assert!(source.document(&core).await.is_err());
        assert!(source.links(&core).await.is_err());
        assert!(
            source
                .part(&core, "picture@example.invalid".to_owned())
                .await
                .is_err()
        );
        original.batch.version = "3".into();
        let refreshed = BodySource::Move(core.prepare_move_body(original.clone()).await.unwrap());
        original.batch.account_id = "another".into();
        assert!(core.prepare_move_body(original).await.is_err());
        core.accounts()
            .unwrap()
            .storage_mut()
            .db
            .execute("DELETE FROM message_bodies WHERE message_id=?1", [&id])
            .unwrap();
        assert!(refreshed.document(&core).await.is_err());
    }
}
