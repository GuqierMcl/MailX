use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use uuid::Uuid;

use crate::error::AppError;

use super::normalize_accent_color;

const MAX_SHORTCUT_SLOTS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailProfile {
    #[ts(type = "string")]
    pub id: Uuid,
    pub name: String,
    pub color: String,
    #[ts(type = "string[]")]
    pub account_ids: Vec<Uuid>,
    #[ts(type = "string | null")]
    pub default_sender_account_id: Option<Uuid>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", from = "StoredProfilesSettings")]
pub struct ProfilesSettings {
    pub profiles: Vec<MailProfile>,
    /// `None` selects the built-in All Accounts view.
    #[ts(type = "string | null")]
    pub active_profile_id: Option<Uuid>,
    /// Index zero is Command-1. Empty positions keep their number after deletion.
    #[ts(type = "(string | null)[]")]
    pub shortcut_slots: Vec<Option<Uuid>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredProfilesSettings {
    profiles: Vec<MailProfile>,
    active_profile_id: Option<Uuid>,
    shortcut_slots: Option<Vec<Option<Uuid>>>,
}

impl From<StoredProfilesSettings> for ProfilesSettings {
    fn from(stored: StoredProfilesSettings) -> Self {
        let mut shortcut_slots = stored.shortcut_slots.unwrap_or_else(|| {
            stored
                .profiles
                .iter()
                .take(MAX_SHORTCUT_SLOTS)
                .map(|profile| Some(profile.id))
                .collect()
        });
        // Repair stale saved shortcuts without discarding the profiles themselves.
        shortcut_slots.truncate(MAX_SHORTCUT_SLOTS);
        let ids: HashSet<_> = stored.profiles.iter().map(|profile| profile.id).collect();
        let mut seen = HashSet::new();
        for slot in &mut shortcut_slots {
            if slot.is_some_and(|id| !ids.contains(&id) || !seen.insert(id)) {
                *slot = None;
            }
        }
        Self {
            profiles: stored.profiles,
            active_profile_id: stored.active_profile_id,
            shortcut_slots,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilesSettingsPatch {
    #[ts(optional)]
    pub profiles: Option<Vec<MailProfile>>,
    /// Omit to preserve the current selection. Send null to select All Accounts.
    #[serde(default, deserialize_with = "present_profile_id")]
    #[ts(optional, type = "string | null")]
    pub active_profile_id: Option<Option<Uuid>>,
    #[ts(optional, type = "(string | null)[]")]
    pub shortcut_slots: Option<Vec<Option<Uuid>>>,
}

fn present_profile_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<Uuid>>, D::Error> {
    Option::<Uuid>::deserialize(deserializer).map(Some)
}

impl ProfilesSettingsPatch {
    pub(super) fn merge(self, current: &ProfilesSettings) -> Result<ProfilesSettings, AppError> {
        if self.profiles.as_ref().is_some_and(|profiles| {
            profiles.iter().any(|profile| {
                profile.account_ids.is_empty()
                    && !current
                        .profiles
                        .iter()
                        .any(|old| old.id == profile.id && old.account_ids.is_empty())
            })
        }) {
            return Err(AppError::validation("profiles.accountIds"));
        }
        let profiles = self.profiles.unwrap_or_else(|| current.profiles.clone());
        let ids: HashSet<_> = profiles.iter().map(|profile| profile.id).collect();
        let mut shortcut_slots = if let Some(slots) = self.shortcut_slots {
            let mut seen = HashSet::new();
            if slots.len() > MAX_SHORTCUT_SLOTS
                || slots
                    .iter()
                    .flatten()
                    .any(|id| !ids.contains(id) || !seen.insert(id))
            {
                return Err(AppError::validation("profiles.shortcutSlots"));
            }
            slots
        } else {
            let mut slots = current.shortcut_slots.clone();
            for slot in &mut slots {
                if slot.is_some_and(|id| !ids.contains(&id)) {
                    *slot = None;
                }
            }
            let previous_ids: HashSet<_> =
                current.profiles.iter().map(|profile| profile.id).collect();
            let remaining = MAX_SHORTCUT_SLOTS - slots.len();
            slots.extend(
                profiles
                    .iter()
                    .filter(|profile| !previous_ids.contains(&profile.id))
                    .take(remaining)
                    .map(|profile| Some(profile.id)),
            );
            slots
        };
        shortcut_slots.resize(shortcut_slots.len().max(current.shortcut_slots.len()), None);
        Ok(ProfilesSettings {
            profiles,
            active_profile_id: self.active_profile_id.unwrap_or(current.active_profile_id),
            shortcut_slots,
        })
    }
}

impl ProfilesSettings {
    pub(crate) fn normalized(mut self) -> Result<Self, AppError> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        for profile in &mut self.profiles {
            if !ids.insert(profile.id) {
                return Err(AppError::validation("profiles.id"));
            }
            profile.name = profile.name.trim().to_owned();
            let folded = profile.name.to_lowercase();
            if profile.name.is_empty()
                || profile.name.chars().count() > 80
                || profile.name.chars().any(char::is_control)
                || matches!(folded.as_str(), "all accounts" | "全部账号")
                || !names.insert(folded)
            {
                return Err(AppError::validation("profiles.name"));
            }
            profile.color = normalize_accent_color(&profile.color)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::validation("profiles.color"))?;
            profile.account_ids.sort_unstable();
            profile.account_ids.dedup();
            if profile
                .default_sender_account_id
                .is_some_and(|id| !profile.account_ids.contains(&id))
            {
                return Err(AppError::validation("profiles.defaultSenderAccountId"));
            }
        }
        if self.active_profile_id.is_some_and(|id| !ids.contains(&id)) {
            self.active_profile_id = None;
        }
        Ok(self)
    }

    pub(super) fn remove_account(&mut self, account_id: Uuid) -> bool {
        let mut changed = false;
        for profile in &mut self.profiles {
            let original_len = profile.account_ids.len();
            profile.account_ids.retain(|id| *id != account_id);
            changed |= profile.account_ids.len() != original_len;
            if profile.default_sender_account_id == Some(account_id) {
                profile.default_sender_account_id = None;
                changed = true;
            }
        }
        changed
    }
}
