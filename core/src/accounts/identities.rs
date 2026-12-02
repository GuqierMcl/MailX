//! Sending addresses: managing aliases and resolving which address a draft
//! is sent from (docs/architecture/identities.md).
use super::{AccountService, new_id, normalize_sender_name, now, validate_uuid};
use crate::{
    AppError, ErrorCode,
    drafts::validate::valid_address,
    identities::{
        IdentitySignature, ResolvedSender, SaveIdentityRequest, SenderIdentity,
        SetDefaultIdentityRequest,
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

/// The identity of `identities` whose address is `address`, ignoring case.
fn find<'a>(identities: &'a [SenderIdentity], address: &str) -> Option<&'a SenderIdentity> {
    identities
        .iter()
        .find(|identity| identity.address.eq_ignore_ascii_case(address.trim()))
}

impl AccountService {
    pub fn identities_list(&self) -> Result<Vec<SenderIdentity>, AppError> {
        self.storage.sender_identities(None)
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
        let sender_name = match request.sender_name.as_deref() {
            None => None,
            Some(value) => {
                normalize_sender_name(value).ok_or_else(|| AppError::validation("senderName"))?
            }
        };
        let reply_to = match request.reply_to.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(value) => Some(clean_address(value, "replyTo")?),
        };
        let signature = request.signature.unwrap_or_default();
        if let IdentitySignature::Specific { signature_id } = &signature {
            validate_uuid(signature_id, "signatureId")?;
        }
        let primary = self.storage.account_address(&request.account_id)?;
        if primary.eq_ignore_ascii_case(&address) {
            return Err(AppError::validation("address"));
        }
        let id = request.id.clone().unwrap_or_else(new_id);
        self.storage.save_sender_identity(
            &IdentityRow {
                id: &id,
                account_id: &request.account_id,
                address: &address,
                sender_name: sender_name.as_deref(),
                reply_to: reply_to.as_deref(),
                signature: &signature,
                hidden: request.hidden.unwrap_or(false),
                now: &now(),
            },
            request.id.is_none(),
        )?;
        self.identities_list()
    }

    pub fn identity_delete(&mut self, id: &str) -> Result<Vec<SenderIdentity>, AppError> {
        validate_uuid(id, "id")?;
        self.storage.delete_sender_identity(id)?;
        self.identities_list()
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
        self.identities_list()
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
        let mut owners: Vec<String> = self
            .storage
            .sender_identities(among)?
            .into_iter()
            .filter(|identity| identity.address.eq_ignore_ascii_case(address.trim()))
            .map(|identity| identity.account_id)
            .collect();
        owners.dedup();
        match owners.len() {
            0 => Err(AppError::new(ErrorCode::SenderUnavailable)),
            1 => Ok(owners.remove(0)),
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
        let identity = match requested {
            Some(address) => find(&identities, address)
                .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?,
            None => identities
                .iter()
                .find(|identity| identity.is_default)
                .unwrap_or(&identities[0]),
        };
        Ok((!identity.is_primary).then(|| identity.address.clone()))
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
        let identity = match sender {
            None => primary,
            Some(address) => find(&identities, address)
                .ok_or_else(|| AppError::new(ErrorCode::SenderUnavailable))?,
        };
        Ok(ResolvedSender {
            address: identity.address.clone(),
            name: identity
                .sender_name
                .clone()
                .or_else(|| primary.sender_name.clone()),
            reply_to: identity.reply_to.clone(),
        })
    }

    /// The signature a new draft from `sender` starts with when the request
    /// asks for the default: the alias's override, else the account's.
    pub(crate) fn sender_signature_id(
        &self,
        account_id: &str,
        sender: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let override_ = match sender {
            Some(address) => self.storage.identity_signature(account_id, address)?,
            None => IdentitySignature::FollowAccount,
        };
        match override_ {
            IdentitySignature::None => Ok(None),
            IdentitySignature::Specific { signature_id } => Ok(Some(signature_id)),
            IdentitySignature::FollowAccount => {
                self.storage.account_default_signature_id(account_id)
            }
        }
    }
}
