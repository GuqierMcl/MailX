//! One change is scoped to an explicit subset of one browser's registered sources.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub(crate) enum VerificationMode {
    #[default]
    Off = 0,
    Hint = 1,
    Code = 2,
}

impl VerificationMode {
    pub(super) fn legacy(hint: bool) -> Self {
        if hint { Self::Hint } else { Self::Off }
    }

    pub(super) fn from_index(value: u8) -> rusqlite::Result<Self> {
        match value {
            0 => Ok(Self::Off),
            1 => Ok(Self::Hint),
            2 => Ok(Self::Code),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

// Older sealed records only have verificationHint. Never accept persisted grant
// fields in a registration or treat a missing ceiling as permission to show codes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SavedSource {
    account_id: String,
    mailbox_source_id: String,
    verification_hint: Option<bool>,
    verification_mode: Option<VerificationMode>,
    verification_grant: Option<VerificationMode>,
}

impl TryFrom<SavedSource> for PushSource {
    type Error = &'static str;
    fn try_from(raw: SavedSource) -> Result<Self, Self::Error> {
        let (mode, grant) = match (
            raw.verification_hint,
            raw.verification_mode,
            raw.verification_grant,
        ) {
            (hint, None, None) => {
                let mode = VerificationMode::legacy(hint.unwrap_or(false));
                (mode, mode)
            }
            (None, Some(mode), Some(grant)) if mode <= grant => (mode, grant),
            _ => return Err("invalid verification settings"),
        };
        Ok(Self {
            account_id: raw.account_id,
            mailbox_source_id: raw.mailbox_source_id,
            verification_mode: mode,
            verification_grant: grant,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ModeChange {
    id: String,
    revision: u32,
    sources: Vec<Source>,
    mode: VerificationMode,
    #[serde(default)]
    revoke: bool,
    proof: Option<LocalProof>,
    worker_version: Option<u32>,
    endpoint_hash: Option<String>,
}

impl ModeChange {
    fn apply(
        &self,
        grant: &mut PushGrant,
        remote: bool,
        verified: bool,
    ) -> Result<bool, AuthError> {
        let mut changed = false;
        for selected in &self.sources {
            let item = grant
                .sources
                .iter_mut()
                .find(|s| {
                    s.account_id == selected.account_id
                        && s.mailbox_source_id == selected.mailbox_source_id
                })
                .ok_or(AuthError::RevisionConflict)?;
            let (mode, ceiling) = if remote {
                // A group may already include muted sources. Never raise any one of them.
                (
                    item.verification_mode.min(self.mode),
                    item.verification_grant.min(self.mode),
                )
            } else if self.revoke {
                (VerificationMode::Off, VerificationMode::Off)
            } else {
                if self.mode > item.verification_grant && !verified {
                    return Err(AuthError::InvalidSetting("proof"));
                }
                (self.mode, item.verification_grant.max(self.mode))
            };
            changed |= (item.verification_mode, item.verification_grant) != (mode, ceiling);
            item.verification_mode = mode;
            item.verification_grant = ceiling;
        }
        Ok(changed)
    }
}

impl AuthStore {
    pub(crate) fn change_push_mode(
        &self,
        session: &ValidatedSession,
        origin: &str,
        ip: &str,
        runtime: &crate::instance_runtime::InstanceRuntime,
        mut change: ModeChange,
        remote: bool,
    ) -> Result<Value, AuthError> {
        if (change.revoke && change.mode != VerificationMode::Off)
            || (remote
                && (change.mode == VerificationMode::Code
                    || change.proof.is_some()
                    || change.endpoint_hash.is_some()
                    || change.revoke))
            || (change.mode == VerificationMode::Code && change.worker_version != Some(2))
        {
            return Err(AuthError::InvalidSetting("verificationMode"));
        }
        change.sources.sort();
        let apply = |tx: Transaction<'_>, verified: bool| {
            let now = Utc::now();
            session.require_current(&tx, now.timestamp())?;
            self.require_push_origin(origin)?;
            self.rejected_pushes.check(&change.id, change.revision)?;
            let identity = self
                .push_identity(&tx)?
                .ok_or(AuthError::RevisionConflict)?;
            let mut record = self
                .push_record(&tx, &change.id, &identity.version, now.timestamp_millis())?
                .ok_or(AuthError::RevisionConflict)?;
            let grant = &record.grant;
            let local = grant.session_hash == session.session_hash && grant.origin == origin;
            let hash = sha256_hex(&record.subscription.endpoint);
            if grant.revision != change.revision
                || remote == local
                || (local && change.endpoint_hash.as_ref() != Some(&hash))
            {
                return Err(AuthError::RevisionConflict);
            }
            validate_sources(&runtime.core, &change.sources)?;
            if local
                && change.mode != VerificationMode::Off
                && !runtime
                    .settings
                    .get()
                    .is_ok_and(|s| s.settings.notifications.show_preview)
            {
                return Err(AuthError::InvalidSetting("verificationHint"));
            }
            if change.apply(&mut record.grant, remote, verified)? {
                record.grant.revision = change
                    .revision
                    .checked_add(1)
                    .ok_or(AuthError::RevisionConflict)?;
                self.write_push_record(&tx, &record)?;
                let action = if remote {
                    "web_push_visibility_reduced"
                } else if change.revoke {
                    "web_push_verification_revoked"
                } else {
                    "web_push_visibility_changed"
                };
                audit(&tx, action, &change.id)?;
            }
            let mut view = record.grant.view(&tx, local)?;
            if local {
                view["endpointHash"] = json!(hash);
            }
            self.commit_push_grants(tx, false)?;
            Ok(view)
        };
        if let Some(proof) = &change.proof {
            self.with_proof_transaction(session, proof, ip, |tx, _| apply(tx, true))
        } else {
            let mut conn = self.lock_conn()?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(database_error)?;
            apply(tx, false)
        }
    }
}
