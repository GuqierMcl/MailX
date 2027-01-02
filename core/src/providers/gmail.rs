//! Gmail IMAP compatibility and BYO desktop OAuth policy.
//!
//! Gmail IMAP exposes labels as folders. Deleting a user label folder removes
//! only the label while preserving its messages in `[Gmail]/All Mail`, and the
//! `[Gmail]` / `[Google Mail]` namespace tree is provider-managed.
//!
//! Gmail OAuth uses a fixed Google provider policy (reviewed authorization,
//! token, IMAP and SMTP endpoints, scopes and identity verifier) paired with
//! per-account Desktop OAuth client credentials supplied by the user from
//! their own Google Cloud Console project.

use crate::{
    accounts::types::TlsMode,
    auth::{
        CheckedIdentity, IdentityEvidence, IdentityVerifier, MailEndpointPolicy, MailLoginPolicy,
        MailProtocolPolicy, OAuthError, ProviderRegistration, address_shaped,
    },
    mail::compatibility::ProviderCompatibility,
    net::NetRoute,
    secrets::SecretValue,
};
use sha2::{Digest, Sha256};
use std::{future::Future, pin::Pin, sync::Arc};
use url::Url;

pub(crate) const PROVIDER_ID: &str = "gmail";
pub(crate) const CANONICAL_ISSUER: &str = "https://accounts.google.com";
const LEGACY_ISSUER: &str = "accounts.google.com";
const AUTHORIZATION_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const IMAP_HOST: &str = "imap.gmail.com";
const SMTP_HOST: &str = "smtp.gmail.com";
const CLIENT_ID_SUFFIX: &str = ".apps.googleusercontent.com";
const SCOPES: [&str; 3] = ["openid", "email", "https://mail.google.com/"];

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

    fn uses_all_mail_for_archive(&self) -> bool {
        true
    }
}

/// Validates and normalizes a Google Cloud OAuth 2.0 Client ID.
pub(crate) fn validate_client_id(raw: &str) -> Result<String, OAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || !c.is_ascii())
    {
        return Err(OAuthError::InvalidRegistration);
    }
    let suffix_start = trimmed
        .len()
        .checked_sub(CLIENT_ID_SUFFIX.len())
        .ok_or(OAuthError::InvalidRegistration)?;
    let (prefix, suffix) = trimmed.split_at(suffix_start);
    if !suffix.eq_ignore_ascii_case(CLIENT_ID_SUFFIX)
        || prefix.is_empty()
        || !prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(format!("{prefix}{CLIENT_ID_SUFFIX}"))
}

/// Validates a Google Cloud OAuth 2.0 Client Secret.
pub(crate) fn validate_client_secret(raw: &SecretValue) -> Result<SecretValue, OAuthError> {
    let trimmed = raw.expose_secret().trim();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(OAuthError::InvalidRegistration);
    }
    Ok(SecretValue::new(trimmed.to_owned()))
}

/// Deterministic registration identifier derived from the validated client ID.
pub(crate) fn registration_id_for_client(client_id: &str) -> String {
    let digest = Sha256::digest(client_id.as_bytes());
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("gmail-custom-v1-{hex}")
}

/// Builds a reviewed Gmail OAuth registration bound to Google's fixed endpoints
/// and mail servers, parameterized solely by the user's Google Cloud Client ID.
pub(crate) fn custom_registration(client_id: &str) -> Result<ProviderRegistration, OAuthError> {
    let client_id = validate_client_id(client_id)?;
    let registration = ProviderRegistration {
        id: PROVIDER_ID.into(),
        registration_id: registration_id_for_client(&client_id),
        client_id,
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: IMAP_HOST.into(),
                port: 993,
                tls: TlsMode::Implicit,
                login: MailLoginPolicy::Mailbox,
            },
            smtp: MailProtocolPolicy {
                host: SMTP_HOST.into(),
                port: 465,
                tls: TlsMode::Implicit,
                login: MailLoginPolicy::Mailbox,
            },
        },
        authorization_endpoint: Url::parse(AUTHORIZATION_ENDPOINT)
            .expect("static Google authorization endpoint"),
        token_endpoint: Url::parse(TOKEN_ENDPOINT).expect("static Google token endpoint"),
        // Google's Device Code Flow blocks https://mail.google.com/ with invalid_scope.
        device_authorization_endpoint: None,
        scopes: SCOPES.iter().map(|scope| (*scope).to_owned()).collect(),
        resource: None,
        allowed_targets: vec![],
        redirect_path: String::new(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![
            ("access_type".into(), "offline".into()),
            ("prompt".into(), "consent select_account".into()),
        ],
        login_hint: true,
        requires_client_secret: true,
        omit_refresh_scope: true,
    };
    registration.validate()?;
    Ok(registration)
}

trait MailboxProof: Send + Sync {
    fn prove<'a>(
        &'a self,
        route: &'a NetRoute,
        mailbox: &'a str,
        bearer: &'a SecretValue,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>>;
}

struct GmailImapProof;

impl MailboxProof for GmailImapProof {
    fn prove<'a>(
        &'a self,
        route: &'a NetRoute,
        mailbox: &'a str,
        bearer: &'a SecretValue,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
        Box::pin(crate::imap::prove_mailbox_access(
            route,
            IMAP_HOST,
            993,
            TlsMode::Implicit,
            mailbox,
            bearer,
        ))
    }
}

pub(crate) struct GmailOAuthVerifier {
    proof: Arc<dyn MailboxProof>,
}

pub(crate) fn identity_verifier() -> Arc<dyn IdentityVerifier> {
    Arc::new(GmailOAuthVerifier {
        proof: Arc::new(GmailImapProof),
    })
}

impl IdentityVerifier for GmailOAuthVerifier {
    fn check<'a>(
        &'a self,
        evidence: &'a IdentityEvidence<'a>,
        _route: &'a NetRoute,
    ) -> Pin<Box<dyn Future<Output = Result<CheckedIdentity, OAuthError>> + Send + 'a>> {
        Box::pin(async move {
            let claims = evidence.id_token_claims()?;
            if claims.issuer != CANONICAL_ISSUER && claims.issuer != LEGACY_ISSUER {
                return Err(OAuthError::InvalidResponse);
            }
            if claims.subject.is_empty()
                || claims.subject.len() > 256
                || claims.subject.chars().any(char::is_control)
            {
                return Err(OAuthError::InvalidResponse);
            }
            let hint = claims.string("email").and_then(address_shaped);
            Ok(CheckedIdentity {
                issuer: CANONICAL_ISSUER.to_owned(),
                subject: claims.subject,
                mailbox_hint: hint,
            })
        })
    }

    fn prove_mailbox<'a>(
        &'a self,
        route: &'a NetRoute,
        bearer: &'a SecretValue,
        mailbox: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
        self.proof.prove(route, mailbox, bearer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::id_token::fixture_token;
    use serde_json::json;

    struct StaticProof(Result<(), OAuthError>);
    impl MailboxProof for StaticProof {
        fn prove<'a>(
            &'a self,
            _route: &'a NetRoute,
            _mailbox: &'a str,
            _bearer: &'a SecretValue,
        ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
            let result = self.0;
            Box::pin(async move { result })
        }
    }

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

    #[test]
    fn validates_google_client_id_and_builds_fixed_registration() {
        let valid = "fixture-abcDEF_123.apps.googleusercontent.com";
        assert_eq!(validate_client_id(&format!("  {valid}  ")).unwrap(), valid);
        assert_eq!(
            validate_client_id("fixture-abc.APPS.GOOGLEUSERCONTENT.COM").unwrap(),
            "fixture-abc.apps.googleusercontent.com"
        );
        for bad in [
            "",
            "   ",
            ".apps.googleusercontent.com",
            "not-a-google-client.example.com",
            "fixture.apps.googleusercontent.com.evil.example",
            "fixture/abc.apps.googleusercontent.com",
            "fixture abc.apps.googleusercontent.com",
        ] {
            assert_eq!(
                validate_client_id(bad).err(),
                Some(OAuthError::InvalidRegistration),
                "{bad}"
            );
        }
        assert_eq!(
            validate_client_secret(&SecretValue::new("  synthetic-abc123  ".into()))
                .unwrap()
                .expose_secret(),
            "synthetic-abc123"
        );
        assert!(validate_client_secret(&SecretValue::new("   ".into())).is_err());
        assert!(validate_client_secret(&SecretValue::new("bad secret".into())).is_err());

        let reg = custom_registration(valid).unwrap();
        assert_eq!(reg.id, "gmail");
        assert!(reg.registration_id.starts_with("gmail-custom-v1-"));
        assert_eq!(reg.authorization_endpoint.as_str(), AUTHORIZATION_ENDPOINT);
        assert_eq!(reg.token_endpoint.as_str(), TOKEN_ENDPOINT);
        assert!(reg.device_authorization_endpoint.is_none());
        assert!(reg.requires_client_secret);
        assert!(reg.omit_refresh_scope);
        assert!(reg.login_hint);
        assert_eq!(
            reg.extra_authorize_params,
            vec![
                ("access_type".into(), "offline".into()),
                ("prompt".into(), "consent select_account".into()),
            ]
        );
        let (imap, smtp) = reg.mail_connections("user@gmail.com");
        assert_eq!(
            (imap.host.as_str(), imap.port, imap.tls),
            (IMAP_HOST, 993, TlsMode::Implicit)
        );
        assert_eq!(
            (smtp.host.as_str(), smtp.port, smtp.tls),
            (SMTP_HOST, 465, TlsMode::Implicit)
        );
    }

    #[tokio::test]
    async fn verifier_normalizes_google_issuer_and_checks_mailbox_proof() {
        let client_id = "fixture-verifier.apps.googleusercontent.com";
        let verifier = GmailOAuthVerifier {
            proof: Arc::new(StaticProof(Ok(()))),
        };
        let exp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600;
        for issuer in ["https://accounts.google.com", "accounts.google.com"] {
            let id_token = fixture_token(json!({
                "iss": issuer,
                "sub": "109876543210987654321",
                "aud": client_id,
                "exp": exp,
                "nonce": "nonce-1",
                "email": "alice@gmail.com",
            }));
            let checked = verifier
                .check(
                    &IdentityEvidence {
                        access_token: &SecretValue::new("access".into()),
                        id_token: Some(&id_token),
                        nonce: Some("nonce-1"),
                        client_id,
                    },
                    &NetRoute::default(),
                )
                .await
                .unwrap();
            assert_eq!(checked.issuer, CANONICAL_ISSUER);
            assert_eq!(checked.subject, "109876543210987654321");
            assert_eq!(checked.mailbox_hint.as_deref(), Some("alice@gmail.com"));
        }

        // Wrong issuer is rejected.
        let wrong_issuer = fixture_token(json!({
            "iss": "https://evil.example",
            "sub": "109876543210987654321",
            "aud": client_id,
            "exp": exp,
            "nonce": "nonce-1",
        }));
        assert_eq!(
            verifier
                .check(
                    &IdentityEvidence {
                        access_token: &SecretValue::new("access".into()),
                        id_token: Some(&wrong_issuer),
                        nonce: Some("nonce-1"),
                        client_id,
                    },
                    &NetRoute::default(),
                )
                .await
                .err(),
            Some(OAuthError::InvalidResponse)
        );

        // Missing email leaves mailbox_hint empty.
        let no_email = fixture_token(json!({
            "iss": "https://accounts.google.com",
            "sub": "109876543210987654321",
            "aud": client_id,
            "exp": exp,
            "nonce": "nonce-1",
        }));
        let checked = verifier
            .check(
                &IdentityEvidence {
                    access_token: &SecretValue::new("access".into()),
                    id_token: Some(&no_email),
                    nonce: Some("nonce-1"),
                    client_id,
                },
                &NetRoute::default(),
            )
            .await
            .unwrap();
        assert_eq!(checked.mailbox_hint, None);

        // Refused IMAP proof maps to MailboxRefused.
        let refused = GmailOAuthVerifier {
            proof: Arc::new(StaticProof(Err(OAuthError::MailboxRefused))),
        };
        assert_eq!(
            refused
                .prove_mailbox(
                    &NetRoute::default(),
                    &SecretValue::new("access".into()),
                    "alice@gmail.com"
                )
                .await
                .err(),
            Some(OAuthError::MailboxRefused)
        );
    }
}
