use super::{
    AccountService, backend::MailBackend, model::*, new_id, types::*, validate_mail_endpoint,
    validate_secret, validate_uuid,
};
use crate::{AppError, ErrorCode, IdentitySmtpTarget, SaveIdentitySmtpRequest, SenderIdentity};
use rusqlite::{OptionalExtension, params};

impl AccountService {
    pub(crate) fn validate_alias_smtp_target(
        &self,
        account_id: &str,
        identity_id: &str,
    ) -> Result<String, AppError> {
        validate_uuid(account_id, "accountId")?;
        validate_uuid(identity_id, "identityId")?;
        if identity_id == account_id {
            return Err(AppError::validation("identityId"));
        }
        let profile = self.storage.account_backend(account_id)?;
        if profile.backend != MailBackend::ImapSmtp {
            return Err(AppError::new(ErrorCode::Unsupported));
        }
        let address: Option<String> = self
            .storage
            .db
            .query_row(
                "SELECT i.address FROM accounts a
             LEFT JOIN sender_identities i ON i.account_id=a.id AND i.id=?2
             AND lower(i.address)<>lower(a.email_address) WHERE a.id=?1",
                params![account_id, identity_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        address.ok_or_else(|| AppError::new(ErrorCode::NotFound))
    }

    pub(crate) fn validate_alias_smtp_config(
        &self,
        account_id: &str,
        identity_id: &str,
        smtp: &mut ConnectionConfig,
    ) -> Result<(), AppError> {
        let address = self.validate_alias_smtp_target(account_id, identity_id)?;
        validate_mail_endpoint(smtp, "smtp", &address)?;
        if smtp.trusted_certificate.is_some()
            && let Some((previous, _)) = self.storage.alias_smtp(identity_id)?
            && previous.trusted_certificate == smtp.trusted_certificate
            && (previous.host != smtp.host
                || previous.port != smtp.port
                || previous.tls != smtp.tls)
        {
            return Err(AppError::validation("smtp.trustedCertificate"));
        }
        Ok(())
    }

    pub fn identity_save_smtp(
        &mut self,
        mut request: SaveIdentitySmtpRequest,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        self.recover()?;
        self.validate_alias_smtp_config(
            &request.account_id,
            &request.identity_id,
            &mut request.smtp,
        )?;
        let previous = self.storage.alias_smtp(&request.identity_id)?;
        match &request.password {
            SecretUpdate::Replace { value } => validate_secret(value, "password")?,
            SecretUpdate::Keep if previous.is_none() => {
                return Err(AppError::validation("password"));
            }
            SecretUpdate::Keep => {}
        }
        let mut writes = Vec::new();
        let endpoint = TrustEndpoint::mail("smtp", &request.smtp);
        let profile = self.build_profile(
            &request.account_id,
            previous.as_ref().map(|(_, p)| p),
            request.password,
            &[endpoint],
            false,
            &mut writes,
        )?;
        let retired_refs = previous
            .into_iter()
            .map(|(_, p)| p.secret_ref)
            .filter(|key| key != &profile.secret_ref)
            .collect();
        let revision = self.storage.account_revision(&request.account_id)?;
        let journal = Journal {
            id: new_id(),
            expected_revision: Some(revision),
            new_refs: writes.iter().map(|(key, _)| key.clone()).collect(),
            retired_refs,
            snapshot: CredentialSnapshot::Alias(Box::new(AliasSmtpSnapshot {
                account_id: request.account_id,
                identity_id: request.identity_id,
                smtp: request.smtp,
                profile,
            })),
            create_request: None,
            applied: false,
        };
        self.commit_credentials(&journal, writes)?;
        self.identities_after_change()
    }

    pub fn identity_remove_smtp(
        &mut self,
        target: IdentitySmtpTarget,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        self.validate_alias_smtp_target(&target.account_id, &target.identity_id)?;
        self.storage.remove_alias_smtp(&target.identity_id)?;
        self.cleanup_removed_secrets().ok();
        self.identities_after_change()
    }
}
