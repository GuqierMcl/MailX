//! What a failed sign-in may tell the diagnostic log: how far it got and one
//! fixed reason. The server's own wording is only matched here, never kept.

use std::sync::{Mutex, PoisonError};

use super::{ImapError, LOGIN_DISCONNECTED};
use crate::auth::OAuthError;
use crate::diagnostics::{ImapLoginReason, ImapLoginStage};
use crate::net::NetError;

/// Follows one sign-in. Shared by reference because a refused OAuth bearer
/// repeats the attempt; the trace then describes the last one.
#[derive(Debug, Default)]
pub(crate) struct LoginTrace(Mutex<Progress>);

#[derive(Clone, Copy, Debug)]
struct Progress {
    stage: ImapLoginStage,
    reason: Option<ImapLoginReason>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            stage: ImapLoginStage::Credential,
            reason: None,
        }
    }
}

impl LoginTrace {
    pub(super) fn enter(&self, stage: ImapLoginStage) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Progress {
            stage,
            reason: None,
        };
    }

    /// Keeps a reason the resulting [`ImapError`] is too coarse to carry.
    pub(super) fn note(&self, reason: ImapLoginReason) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).reason = Some(reason);
    }

    /// Where and why the sign-in that returned `error` stopped.
    pub(crate) fn failure(&self, error: &ImapError) -> (ImapLoginStage, ImapLoginReason) {
        let progress = *self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let reason = match error {
            ImapError::ProviderPolicy => ImapLoginReason::ProviderPolicy,
            _ => progress.reason.unwrap_or_else(|| general_reason(error)),
        };
        (progress.stage, reason)
    }
}

fn general_reason(error: &ImapError) -> ImapLoginReason {
    match error {
        ImapError::Net(NetError::Connect(reason)) if reason == LOGIN_DISCONNECTED => {
            ImapLoginReason::Disconnected
        }
        ImapError::Net(NetError::Connect(_)) => ImapLoginReason::Network,
        ImapError::Net(NetError::Proxy(_)) => ImapLoginReason::Proxy,
        ImapError::Net(NetError::Tls(_)) => ImapLoginReason::Tls,
        ImapError::Net(NetError::Certificate(_)) => ImapLoginReason::Certificate,
        ImapError::Net(NetError::Timeout) | ImapError::Timeout => ImapLoginReason::Timeout,
        ImapError::SignInRequired => ImapLoginReason::SignInRequired,
        ImapError::ProviderPolicy => ImapLoginReason::ProviderPolicy,
        ImapError::Unsupported(_) => ImapLoginReason::Unsupported,
        ImapError::Authentication(_)
        | ImapError::OAuthRejected
        | ImapError::ServerBusy
        | ImapError::Rejected
        | ImapError::AlreadyExists => ImapLoginReason::NoCode,
        ImapError::Protocol(_) | ImapError::Mailbox(_) | ImapError::TooLarge => {
            ImapLoginReason::UnusableReply
        }
    }
}

/// The reason for a token request that failed without naming a network cause.
pub(super) fn token_reason(error: OAuthError) -> ImapLoginReason {
    match error {
        OAuthError::RateLimited => ImapLoginReason::TokenRateLimited,
        OAuthError::ServerUnavailable => ImapLoginReason::TokenServerUnavailable,
        OAuthError::InvalidResponse => ImapLoginReason::TokenInvalidResponse,
        _ => ImapLoginReason::TokenOther,
    }
}

/// The fixed reason behind a refused login. `text` is what async-imap builds
/// for a NO/BAD; a code outside the known list is reported only as unlisted,
/// and `otherwise` stands for a refusal that names no cause at all.
pub(super) fn refusal_reason(
    text: &str,
    code: Option<&str>,
    otherwise: ImapLoginReason,
) -> ImapLoginReason {
    match code {
        Some("AUTHENTICATIONFAILED") => ImapLoginReason::AuthenticationFailed,
        Some("AUTHORIZATIONFAILED") => ImapLoginReason::AuthorizationFailed,
        Some("EXPIRED") => ImapLoginReason::Expired,
        Some("PRIVACYREQUIRED") => ImapLoginReason::PrivacyRequired,
        Some("NOPERM") => ImapLoginReason::NoPermission,
        Some("CONTACTADMIN") => ImapLoginReason::ContactAdmin,
        // Says more than the code beside it, usually LIMIT or none.
        _ if super::is_connection_limit_info(text) => ImapLoginReason::ConnectionLimit,
        Some("UNAVAILABLE") => ImapLoginReason::Unavailable,
        Some("SERVERBUG") => ImapLoginReason::ServerBug,
        Some("INUSE") => ImapLoginReason::InUse,
        Some("LIMIT") => ImapLoginReason::Limit,
        Some("OVERQUOTA") => ImapLoginReason::OverQuota,
        _ if super::is_transient_login_info(text) => ImapLoginReason::BusyWording,
        Some(_) => ImapLoginReason::OtherCode,
        // imap-proto recognizes ALERT itself, so it is not in the text.
        None if text.starts_with("code: Some(Alert)") => ImapLoginReason::Alert,
        None => otherwise,
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::super::{
        ImapLogin, ProtocolCredential, login_disconnected, open_session_traced, test_session_traced,
    };
    use super::*;
    use crate::accounts::types::TlsMode;
    use crate::net::NetRoute;
    use crate::secrets::SecretValue;

    fn login(port: u16, tls: TlsMode) -> ImapLogin {
        ImapLogin {
            host: "127.0.0.1".into(),
            port,
            tls,
            username: "user@example.test".into(),
            credential: ProtocolCredential::Password(SecretValue::new("password".into())),
            trusted_certificate: None,
        }
    }

    /// Greets, answers one command per reply and hangs up.
    async fn sign_in(
        greeting: &'static str,
        replies: &'static [&'static str],
    ) -> (ImapError, ImapLoginStage, ImapLoginReason) {
        let (client, server) = tokio::io::duplex(4096);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            server.write_all(greeting.as_bytes()).await.unwrap();
            for reply in replies {
                let mut command = String::new();
                server.read_line(&mut command).await.unwrap();
                let tag = command.split_whitespace().next().unwrap();
                server
                    .write_all(reply.replace("{tag}", tag).as_bytes())
                    .await
                    .unwrap();
            }
        });
        let trace = LoginTrace::default();
        let error = test_session_traced(Box::new(client), &login(993, TlsMode::Implicit), &trace)
            .await
            .err()
            .expect("the sign-in must fail");
        peer.await.unwrap();
        let (stage, reason) = trace.failure(&error);
        (error, stage, reason)
    }

    #[tokio::test]
    async fn a_lost_connection_is_a_network_failure_at_every_step() {
        use ImapLoginStage as Stage;
        const READY: &str = "* OK ready\r\n";
        for (greeting, replies, stage) in [
            ("", &[][..], Stage::Greeting),
            ("* OK rea", &[], Stage::Greeting),
            (READY, &[], Stage::Login),
            (READY, &["* BYE going down\r\n"], Stage::Login),
            (READY, &["{tag} OK\r\n"], Stage::Capabilities),
            (
                READY,
                &["{tag} OK\r\n", "* BYE going down\r\n"],
                Stage::Capabilities,
            ),
            (
                READY,
                &["{tag} OK\r\n", "* CAPABILITY IMAP4rev1 ID\r\n{tag} OK\r\n"],
                Stage::Capabilities,
            ),
            (
                READY,
                &[
                    "{tag} OK\r\n",
                    "* CAPABILITY IMAP4rev1 ID\r\n{tag} OK\r\n",
                    "* BYE going down\r\n",
                ],
                Stage::Capabilities,
            ),
        ] {
            let failure = sign_in(greeting, replies).await;
            assert_eq!(
                failure,
                (login_disconnected(), stage, ImapLoginReason::Disconnected),
                "{greeting:?} {replies:?}"
            );
        }
    }

    #[tokio::test]
    async fn refusals_keep_a_fixed_reason_and_no_server_text() {
        use ImapLoginReason as Reason;
        use ImapLoginStage as Stage;
        const READY: &str = "* OK ready\r\n";
        let rejected = || ImapError::Authentication("credentials were rejected".into());
        let bad = || ImapError::Protocol("IMAP server rejected LOGIN command".into());
        for (greeting, replies, error, stage, reason) in [
            (
                "* BYE Too many connections from secret-marker\r\n",
                &[][..],
                ImapError::ServerBusy,
                Stage::Greeting,
                Reason::ConnectionLimit,
            ),
            (
                "* BYE [UNAVAILABLE] secret-marker\r\n",
                &[],
                ImapError::ServerBusy,
                Stage::Greeting,
                Reason::Unavailable,
            ),
            (
                "* BYE secret-marker\r\n",
                &[],
                ImapError::ServerBusy,
                Stage::Greeting,
                Reason::Goodbye,
            ),
            (
                READY,
                &["{tag} NO [LIMIT] secret-marker\r\n"],
                ImapError::ServerBusy,
                Stage::Login,
                Reason::Limit,
            ),
            (
                READY,
                &["{tag} NO [ALERT] Too many simultaneous connections. secret-marker\r\n"],
                ImapError::ServerBusy,
                Stage::Login,
                Reason::ConnectionLimit,
            ),
            (
                READY,
                &["{tag} NO [LIMIT] Maximum number of connections: secret-marker\r\n"],
                ImapError::ServerBusy,
                Stage::Login,
                Reason::ConnectionLimit,
            ),
            (
                READY,
                &["{tag} NO Rate limit reached, secret-marker\r\n"],
                ImapError::ServerBusy,
                Stage::Login,
                Reason::BusyWording,
            ),
            (
                READY,
                &["{tag} NO [ALERT] Temporary system problem. Try again later. secret-marker\r\n"],
                ImapError::ServerBusy,
                Stage::Login,
                Reason::BusyWording,
            ),
            (
                READY,
                &[
                    "{tag} NO [ALERT] Account exceeded command or bandwidth limits. secret-marker\r\n",
                ],
                ImapError::ServerBusy,
                Stage::Login,
                Reason::BusyWording,
            ),
            (
                READY,
                &["{tag} NO [ALERT] Please log in via your web browser: secret-marker\r\n"],
                rejected(),
                Stage::Login,
                Reason::Alert,
            ),
            (
                READY,
                &["{tag} NO [AUTHENTICATIONFAILED] secret-marker\r\n"],
                rejected(),
                Stage::Login,
                Reason::AuthenticationFailed,
            ),
            (
                READY,
                &["{tag} NO [SECRETMARKER] secret-marker\r\n"],
                rejected(),
                Stage::Login,
                Reason::OtherCode,
            ),
            (
                READY,
                &["{tag} NO secret-marker\r\n"],
                rejected(),
                Stage::Login,
                Reason::NoCode,
            ),
            (
                READY,
                &["{tag} BAD secret-marker\r\n"],
                bad(),
                Stage::Login,
                Reason::BadCommand,
            ),
        ] {
            let failure = sign_in(greeting, replies).await;
            assert_eq!(failure, (error, stage, reason), "{greeting:?} {replies:?}");
            let logged =
                serde_json::to_string(&crate::diagnostics::DiagnosticEvent::ImapLoginFailure {
                    account: 1,
                    channel: crate::diagnostics::ImapLoginChannel::Sync,
                    stage,
                    reason,
                })
                .unwrap();
            let shown = format!("{:?} {} {logged}", failure.0, failure.0).to_ascii_lowercase();
            assert!(!shown.contains("secret"), "{shown}");
        }
    }

    #[tokio::test]
    async fn an_unusable_greeting_is_not_mistaken_for_a_lost_connection() {
        let (error, stage, reason) = sign_in("220 this is not IMAP\r\n", &[]).await;
        assert!(matches!(error, ImapError::Protocol(_)), "{error:?}");
        assert_eq!(
            (stage, reason),
            (ImapLoginStage::Greeting, ImapLoginReason::UnusableReply)
        );
    }

    #[tokio::test]
    async fn losing_the_connection_at_starttls_does_not_mean_it_is_unsupported() {
        for (reply, expected) in [
            (None, login_disconnected()),
            (
                Some("{tag} BAD unknown command\r\n"),
                ImapError::Unsupported("STARTTLS".into()),
            ),
        ] {
            let listener = crate::net::test_support::loopback_listener().await;
            let port = listener.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                socket.write_all(b"* OK ready\r\n").await.unwrap();
                let mut command = String::new();
                socket.read_line(&mut command).await.unwrap();
                let (tag, verb) = command.trim_end().split_once(' ').unwrap();
                assert_eq!(verb, "STARTTLS");
                if let Some(reply) = reply {
                    socket
                        .write_all(reply.replace("{tag}", tag).as_bytes())
                        .await
                        .unwrap();
                }
            });
            let trace = LoginTrace::default();
            let error = open_session_traced(
                &NetRoute::default(),
                &login(port, TlsMode::StartTls),
                &trace,
            )
            .await
            .err()
            .unwrap();
            server.await.unwrap();
            assert_eq!(error, expected);
            assert_eq!(trace.failure(&error).0, ImapLoginStage::Connect);
        }
    }

    #[test]
    fn a_new_attempt_forgets_the_reason_of_the_last_one() {
        let trace = LoginTrace::default();
        trace.enter(ImapLoginStage::Login);
        trace.note(ImapLoginReason::NoCode);
        trace.enter(ImapLoginStage::Credential);
        assert_eq!(
            trace.failure(&ImapError::Net(NetError::Connect("refused".into()))),
            (ImapLoginStage::Credential, ImapLoginReason::Network)
        );
        trace.note(token_reason(OAuthError::RateLimited));
        assert_eq!(
            trace.failure(&ImapError::ServerBusy),
            (
                ImapLoginStage::Credential,
                ImapLoginReason::TokenRateLimited
            )
        );
    }
}
