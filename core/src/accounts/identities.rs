//! Sending addresses: managing aliases and resolving which address a draft
//! is sent from (docs/architecture/identities.md).
use super::{AccountService, new_id, normalize_sender_name, now, validate_uuid};
use crate::{
    AccountTemplateMode, AppError, DraftKind, ErrorCode,
    drafts::validate::valid_address,
    identities::{
        IdentityReplySignature, IdentitySignature, IdentityTemplateDefault, ResolvedSender,
        SaveIdentityRequest, SavePrimaryIdentityRequest, SenderIdentity, SetDefaultIdentityRequest,
        sender_identity,
    },
    storage::identities::IdentityRow,
};

fn clean_address(value: &str, field: &str) -> Result<String, AppError> {
    let value = value.trim();
    if valid_address(value) {
        Ok(value.to_owned())
    } else {
        Err(AppError::validation(field))
    }
}

fn clean_reply_to(value: Option<&str>) -> Result<Option<String>, AppError> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|address| clean_address(address, "replyTo"))
        .transpose()
}

fn clean_bcc(input: &[String]) -> Result<Vec<String>, AppError> {
    let mut result: Vec<String> = Vec::new();
    for value in input {
        let address = clean_address(value, "bcc")?;
        if !result.iter().any(|a| a.eq_ignore_ascii_case(&address)) {
            result.push(address);
            if result.len() > 5 {
                return Err(AppError::validation("bcc"));
            }
        }
    }
    Ok(result)
}

fn clean_identity_templates(
    input: &[IdentityTemplateDefault],
) -> Result<Vec<IdentityTemplateDefault>, AppError> {
    let mut result: Vec<IdentityTemplateDefault> = Vec::new();
    for item in input {
        if result.iter().any(|existing| existing.kind == item.kind) {
            return Err(AppError::validation("template"));
        }
        if let AccountTemplateMode::Specific { template_id } = &item.selection {
            validate_uuid(template_id, "templateId")?;
        }
        result.push(item.clone());
    }
    Ok(result)
}

impl AccountService {
    pub fn identities_suggestions(&self) -> Result<Vec<crate::IdentitySuggestion>, AppError> {
        self.storage.identity_suggestions()
    }

    pub fn identities_dismiss_suggestion(
        &mut self,
        account_id: &str,
        address: &str,
    ) -> Result<Vec<crate::IdentitySuggestion>, AppError> {
        self.check_account(account_id)?;
        let address = address.trim().to_ascii_lowercase();
        if !crate::identities::valid_sender_address(&address) {
            return Err(AppError::validation("address"));
        }
        self.storage
            .dismiss_identity_suggestion(account_id, &address, &now())?;
        self.identities_suggestions()
    }

    pub fn identities_list(&self) -> Result<Vec<SenderIdentity>, AppError> {
        self.identity_views(true)
    }

    pub(super) fn identities_after_change(&self) -> Result<Vec<SenderIdentity>, AppError> {
        self.identity_views(false)
    }

    fn identity_views(&self, require_keychain: bool) -> Result<Vec<SenderIdentity>, AppError> {
        let mut identities = self.storage.sender_identities(None)?;
        let mut servers = std::collections::HashMap::new();
        for (id, connection, profile) in self.storage.all_alias_smtp()? {
            let endpoint = super::model::TrustEndpoint::mail("smtp", &connection);
            let password_configured = match self.secrets.get(&profile.secret_ref) {
                Ok(secret) => secret.is_some(),
                Err(error) if require_keychain => return Err(error.into()),
                // A temporary keychain failure cannot undo the mutation. Report the
                // committed profile in the broadcast until a fresh read can check it.
                Err(_) => true,
            };
            servers.insert(
                id,
                crate::IdentitySmtpSummary {
                    connection,
                    password_configured,
                    trust: profile.trust(&endpoint),
                },
            );
        }
        for identity in &mut identities {
            if let Some(id) = &identity.id {
                identity.smtp = servers.remove(id);
            }
        }
        Ok(identities)
    }

    /// Sending addresses of the given accounts only.
    pub(crate) fn identities_of(
        &self,
        account_ids: &[String],
    ) -> Result<Vec<SenderIdentity>, AppError> {
        self.storage.sender_identities(Some(account_ids))
    }

    pub fn identity_save(
        &mut self,
        request: SaveIdentityRequest,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        if let Some(id) = &request.id {
            validate_uuid(id, "id")?;
        }
        let address = clean_address(&request.address, "address")?;
        let bcc = request.bcc.as_deref().map(clean_bcc).transpose()?;
        let sender_name = match request.sender_name.as_deref() {
            None => None,
            Some(value) => {
                normalize_sender_name(value).ok_or_else(|| AppError::validation("senderName"))?
            }
        };
        let reply_to = clean_reply_to(request.reply_to.as_deref())?;
        let signature = request.signature.unwrap_or_default();
        if let IdentitySignature::Specific { signature_id } = &signature {
            validate_uuid(signature_id, "signatureId")?;
        }
        if let Some(IdentityReplySignature::Specific { signature_id }) = &request.reply_signature {
            validate_uuid(signature_id, "signatureId")?;
        }
        let template = request
            .template
            .as_deref()
            .map(clean_identity_templates)
            .transpose()?;
        let primary = self.storage.account_address(&request.account_id)?;
        if primary.eq_ignore_ascii_case(&address) {
            return Err(AppError::validation("address"));
        }
        let id = request.id.clone().unwrap_or_else(new_id);
        self.storage.save_sender_identity(
            &IdentityRow {
                sent_folder: request.sent_folder.as_ref().map(Option::as_deref),
                id: &id,
                account_id: &request.account_id,
                address: &address,
                sender_name: sender_name.as_deref(),
                reply_to: reply_to.as_deref(),
                bcc: bcc.as_deref(),
                signature: &signature,
                reply_signature: request.reply_signature.as_ref(),
                template: template.as_deref(),
                hidden: request.hidden.unwrap_or(false),
                now: &now(),
            },
            request.id.is_none(),
        )?;
        self.identities_after_change()
    }

    pub fn identity_save_primary(
        &mut self,
        request: SavePrimaryIdentityRequest,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        let reply_to = request
            .reply_to
            .as_ref()
            .map(|value| clean_reply_to(value.as_deref()))
            .transpose()?;
        let bcc = request.bcc.as_deref().map(clean_bcc).transpose()?;
        self.storage.save_primary_identity(
            &request.account_id,
            reply_to.as_ref().map(Option::as_deref),
            bcc.as_deref(),
            request.sent_folder.as_ref().map(Option::as_deref),
        )?;
        self.identities_after_change()
    }

    pub fn identity_delete(&mut self, id: &str) -> Result<Vec<SenderIdentity>, AppError> {
        validate_uuid(id, "id")?;
        self.storage.delete_sender_identity(id)?;
        self.cleanup_removed_secrets().ok();
        self.identities_after_change()
    }

    pub fn identity_set_default(
        &mut self,
        request: SetDefaultIdentityRequest,
    ) -> Result<Vec<SenderIdentity>, AppError> {
        validate_uuid(&request.account_id, "accountId")?;
        if let Some(id) = &request.identity_id {
            validate_uuid(id, "identityId")?;
        }
        self.storage
            .set_default_sender_identity(&request.account_id, request.identity_id.as_deref())?;
        self.identities_after_change()
    }

    /// The one account (of `among`, or of all when `None`) that has
    /// `address` among its sending addresses. No match is
    /// `senderUnavailable`; several accounts with it is a `senderAddress`
    /// validation error, since the caller must name the account.
    pub(crate) fn account_of_address(
        &self,
        address: &str,
        among: Option<&[String]>,
    ) -> Result<String, AppError> {
        let identities = self.storage.sender_identities(among)?;
        let (concrete, wildcard): (Vec<_>, Vec<_>) = identities
            .chunk_by(|a, b| a.account_id == b.account_id)
            .filter_map(|account| sender_identity(account, address))
            .partition(|identity| !identity.is_wildcard);
        match if concrete.is_empty() {
            &wildcard[..]
        } else {
            &concrete[..]
        } {
            [] => Err(AppError::new(ErrorCode::SenderUnavailable)),
            [owner] => Ok(owner.account_id.clone()),
            _ => Err(AppError::validation("senderAddress")),
        }
    }

    /// The draft value for `requested` on `account_id`: `None` for the
    /// primary address, else the alias as spelled in the account. An address
    /// the account does not have is `senderUnavailable`. Nothing requested
    /// gives the account's default address.
    pub(crate) fn draft_sender(
        &self,
        account_id: &str,
        requested: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let identities = self.storage.identities_of_account(account_id)?;
        Self::select_draft_sender(&identities, requested)
    }

    pub(super) fn select_draft_sender(
        identities: &[SenderIdentity],
        requested: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let address = requested.unwrap_or_else(|| {
            &identities
                .iter()
                .find(|identity| identity.is_default)
                .unwrap_or(&identities[0])
                .address
        });
        let identity = sender_identity(identities, address)
            .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?;
        Ok((!identity.is_primary).then(|| identity.concrete_address(address)))
    }

    /// What `From` and `Reply-To` are built from for a draft of `account_id`
    /// sending from `sender` (`None`: the primary address).
    pub(crate) fn resolve_sender(
        &self,
        account_id: &str,
        sender: Option<&str>,
    ) -> Result<ResolvedSender, AppError> {
        let identities = self.storage.identities_of_account(account_id)?;
        let primary = &identities[0];
        let address = sender.unwrap_or(&primary.address);
        let identity = sender_identity(&identities, address)
            .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?;
        Ok(ResolvedSender {
            address: identity.concrete_address(address),
            name: identity
                .sender_name
                .clone()
                .or_else(|| primary.sender_name.clone()),
            reply_to: identity.reply_to.clone(),
            bcc: identity.bcc.clone(),
            is_wildcard: identity.is_wildcard,
        })
    }

    /// The signature a draft of `kind` from `sender` starts with when the request
    /// asks for the default: the alias's override, else the account's.
    pub(crate) fn sender_signature_id(
        &self,
        account_id: &str,
        sender: Option<&str>,
        kind: DraftKind,
    ) -> Result<Option<String>, AppError> {
        let Some(address) = sender else {
            return self
                .storage
                .account_default_signature_id_for_kind(account_id, kind);
        };
        let identities = self.storage.identities_of_account(account_id)?;
        let identity = sender_identity(&identities, address)
            .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?;
        let resolve_new = || match &identity.signature {
            IdentitySignature::None => Ok(None),
            IdentitySignature::Specific { signature_id } => Ok(Some(signature_id.clone())),
            IdentitySignature::FollowAccount => {
                self.storage.account_default_signature_id(account_id)
            }
        };
        if matches!(kind, DraftKind::New) {
            return resolve_new();
        }
        match &identity.reply_signature {
            IdentityReplySignature::None => Ok(None),
            IdentityReplySignature::Specific { signature_id } => Ok(Some(signature_id.clone())),
            IdentityReplySignature::SameAsNew => resolve_new(),
            IdentityReplySignature::FollowAccount => self
                .storage
                .account_default_signature_id_for_kind(account_id, kind),
            IdentityReplySignature::Auto => {
                if !matches!(identity.signature, IdentitySignature::FollowAccount) {
                    resolve_new()
                } else {
                    self.storage
                        .account_default_signature_id_for_kind(account_id, kind)
                }
            }
        }
    }
}
