//! Gmail IMAP exposes labels as folders. Deleting a user label folder removes
//! only the label while preserving its messages in `[Gmail]/All Mail`, and the
//! `[Gmail]` / `[Google Mail]` namespace tree is provider-managed.

use crate::mail::compatibility::ProviderCompatibility;

pub(super) struct GmailCompatibility;

impl ProviderCompatibility for GmailCompatibility {
    fn policy_key(&self) -> &'static str {
        // Keep the standard header policy key so existing Gmail caches are not
        // forced to re-fetch headers.
        "default:v2"
    }

    fn extra_header_fields(&self) -> &'static [&'static str] {
        &[]
    }

    fn original_message_id(&self, _message: &mail_parser::Message<'_>) -> Option<String> {
        None
    }

    fn folder_delete_preserves_messages(&self) -> bool {
        true
    }

    fn is_protected_namespace_folder(&self, remote_name: &str) -> bool {
        const ROOTS: [&str; 2] = ["[gmail]", "[google mail]"];
        let lower = remote_name.to_ascii_lowercase();
        ROOTS
            .iter()
            .any(|root| lower == *root || lower.starts_with(&format!("{root}/")))
    }

    fn uses_overlapping_label_folders(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_protected_gmail_namespace_folders() {
        let compat = GmailCompatibility;
        assert!(compat.folder_delete_preserves_messages());
        assert!(compat.uses_overlapping_label_folders());
        for protected in [
            "[Gmail]",
            "[gmail]",
            "[Gmail]/All Mail",
            "[Gmail]/Trash",
            "[Google Mail]",
            "[Google Mail]/Sent Mail",
        ] {
            assert!(
                compat.is_protected_namespace_folder(protected),
                "{protected}"
            );
        }
        for user_folder in ["INBOX", "Projects", "Projects/2026", "[Gmail]Notes", "Work"] {
            assert!(
                !compat.is_protected_namespace_folder(user_folder),
                "{user_folder}"
            );
        }
    }
}
