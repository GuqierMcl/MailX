use super::*;
/// Knows one mailbox: the sign-in names it, and only it opens.
struct Identity;
impl IdentityVerifier for Identity {
    fn check<'a>(
        &'a self,
        _: &'a IdentityEvidence<'a>,
        _: &'a NetRoute,
    ) -> BoxFuture<'a, Result<CheckedIdentity, OAuthError>> {
        Box::pin(async {
            Ok(CheckedIdentity {
                issuer: "https://issuer.fixture.invalid".into(),
                subject: "subject".into(),
                mailbox_hint: Some("test@example.com".into()),
            })
        })
    }
    fn prove_mailbox<'a>(
        &'a self,
        _: &'a NetRoute,
        _: &'a SecretValue,
        mailbox: &'a str,
    ) -> BoxFuture<'a, Result<(), OAuthError>> {
        Box::pin(async move {
            if mailbox.eq_ignore_ascii_case("test@example.com") {
                Ok(())
            } else {
                Err(OAuthError::MailboxRefused)
            }
        })
    }
}
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn registration(port: u16) -> ProviderRegistration {
    ProviderRegistration {
        id: "test".into(),
        client_id: "public-client".into(),
        registration_id: "test-registration".into(),
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: "imap.example.com".into(),
                port: 993,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Mailbox,
            },
            smtp: MailProtocolPolicy {
                host: "smtp.example.com".into(),
                port: 465,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Mailbox,
            },
        },
        authorization_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/authorize")).unwrap(),
        token_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap(),
        device_authorization_endpoint: None,
        scopes: vec!["mail".into()],
        resource: None,
        allowed_targets: vec![],
        redirect_path: "/callback".into(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![],
        login_hint: false,
        requires_client_secret: false,
        omit_refresh_scope: false,
    }
}
#[test]
fn mail_connections_come_from_the_registration_not_the_caller() {
    let mut registration = registration(1);
    registration.mail_policy.smtp_mut().login = MailLoginPolicy::Fixed("relay".into());
    let (imap, smtp) = registration.mail_connections("  Lin@Example.com ");
    assert_eq!(imap.host, "imap.example.com");
    assert_eq!((imap.port, imap.tls), (993, crate::TlsMode::Implicit));
    assert_eq!(imap.username, "Lin@Example.com");
    assert_eq!(smtp.host, "smtp.example.com");
    assert_eq!((smtp.port, smtp.tls), (465, crate::TlsMode::Implicit));
    assert_eq!(smtp.username, "relay");
    registration
        .validate_mail_target("lin@example.com", &imap, &smtp)
        .unwrap();
}
async fn server(response: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
    server_status(response, "200 OK").await
}
async fn server_status(
    response: &'static str,
    status: &'static str,
) -> (u16, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        loop {
            let mut chunk = [0; 4096];
            let n = stream.read(&mut chunk).await.unwrap();
            assert_ne!(n, 0);
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let header = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                let len: usize = header
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= end + 4 + len {
                    break;
                }
            }
        }
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response.len(),
            response
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8(bytes).unwrap()
    });
    (port, task)
}
#[tokio::test]
async fn code_exchange_has_pkce_and_one_shot_state() {
    let (port, task) = server(r#"{"access_token":"access-marker","refresh_token":"refresh-marker","token_type":"Bearer","expires_in":3600}"#).await;
    let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();
    let (session, authorization) =
        OAuthSession::begin(registration(port), redirect.as_str(), None).unwrap();
    let params: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["redirect_uri"], redirect.as_str());
    let mut callback = redirect;
    callback
        .query_pairs_mut()
        .extend_pairs([("state", params["state"].as_str()), ("code", "code-marker")]);
    let authorization = session
        .complete(
            &callback,
            &NetRoute::default(),
            &Identity,
            Some("test@example.com"),
        )
        .await
        .unwrap();
    let tokens = authorization.authorization().unwrap().tokens;
    assert_eq!(tokens.access_token.expose_secret(), "access-marker");
    assert!(!format!("{tokens:?}").contains("access-marker"));
    let request = task.await.unwrap();
    assert!(request.contains("code_verifier="));
    assert!(request.contains("grant_type=authorization_code"));
    // Byte-identical to the authorization request's value.
    assert!(request.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A41234%2Fcallback&"));
}
#[tokio::test]
async fn mismatched_and_duplicate_state_reject_before_network() {
    let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();
    let (session, _) = OAuthSession::begin(registration(9), redirect.as_str(), None).unwrap();
    let callback = Url::parse("http://127.0.0.1:41234/callback?state=wrong&code=secret").unwrap();
    assert_eq!(
        session
            .complete(
                &callback,
                &NetRoute::default(),
                &Identity,
                Some("test@example.com")
            )
            .await
            .err()
            .unwrap(),
        OAuthError::InvalidCallback
    );
    let (session, authorization) =
        OAuthSession::begin(registration(9), redirect.as_str(), None).unwrap();
    let state = authorization
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let mut callback = redirect;
    callback.query_pairs_mut().extend_pairs([
        ("state", state.as_str()),
        ("state", state.as_str()),
        ("code", "secret"),
    ]);
    assert_eq!(
        session
            .complete(
                &callback,
                &NetRoute::default(),
                &Identity,
                Some("test@example.com")
            )
            .await
            .err()
            .unwrap(),
        OAuthError::InvalidCallback
    );
}
#[tokio::test]
async fn concurrent_refresh_is_singleflight_and_persists_rotation() {
    use crate::secrets::test_support::MemorySecrets;
    let (port, task) = server(r#"{"access_token":"new-access","refresh_token":"rotated-refresh","token_type":"Bearer","expires_in":3600}"#).await;
    let store = Arc::new(MemorySecrets::default());
    store
        .set(
            "test-grant",
            &TokenSet {
                access_token: SecretValue::new("expired".into()),
                refresh_token: Some(SecretValue::new("old-refresh".into())),
                expires_at: 0,
                target: None,
                scopes: vec!["mail".into()],
                client_secret: None,
            }
            .encode_secret()
            .unwrap(),
        )
        .unwrap();
    let manager = Arc::new(
        TokenManager::new(registration(port), store.clone(), "test-grant".into()).unwrap(),
    );
    let route = NetRoute::default();
    let (a, b) = tokio::join!(manager.access_token(&route), manager.access_token(&route));
    assert_eq!(a.unwrap().expose_secret(), "new-access");
    assert_eq!(b.unwrap().expose_secret(), "new-access");
    assert_eq!(
        TokenSet::decode_secret(&store.get("test-grant").unwrap().unwrap())
            .unwrap()
            .refresh_token
            .unwrap()
            .expose_secret(),
        "rotated-refresh"
    );
    assert!(task.await.unwrap().contains("refresh_token=old-refresh"));
}
#[test]
fn untrusted_registration_is_rejected() {
    let mut reg = registration(1);
    reg.token_endpoint = Url::parse("http://example.com/token").unwrap();
    assert_eq!(reg.validate(), Err(OAuthError::InvalidRegistration));
}

#[tokio::test]
async fn concurrent_failed_refreshes_share_one_attempt() {
    use crate::secrets::test_support::MemorySecrets;
    let (port, task) =
        server(r#"{"access_token":"bad","token_type":"mac","expires_in":3600}"#).await;
    let store = Arc::new(MemorySecrets::default());
    let mut manager = TokenManager::new(registration(port), store, "failure-grant".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    let route = NetRoute::default();
    let (a, b) = tokio::join!(manager.access_token(&route), manager.access_token(&route));
    assert_eq!(a.unwrap_err(), OAuthError::InvalidResponse);
    assert_eq!(b.unwrap_err(), OAuthError::InvalidResponse);
    task.await.unwrap();
}

#[tokio::test]
async fn cancelled_waiter_does_not_lose_rotated_refresh_token() {
    use crate::secrets::test_support::MemorySecrets;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (received_tx, received_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        assert!(stream.read(&mut request).await.unwrap() > 0);
        received_tx.send(()).unwrap();
        release_rx.await.unwrap();
        let body = r#"{"access_token":"new-access","refresh_token":"rotated","token_type":"Bearer","expires_in":3600}"#;
        stream
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });
    let store = Arc::new(MemorySecrets::default());
    let mut manager =
        TokenManager::new(registration(port), store.clone(), "cancel-grant".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    let waiter_manager = manager.clone();
    let waiter =
        tokio::spawn(async move { waiter_manager.access_token(&NetRoute::default()).await });
    received_rx.await.unwrap();
    waiter.abort();
    release_tx.send(()).unwrap();
    manager.drain().await;
    server.await.unwrap();
    let saved = TokenSet::decode_secret(&store.get("cancel-grant").unwrap().unwrap()).unwrap();
    assert_eq!(saved.refresh_token.unwrap().expose_secret(), "rotated");
    manager.invalidate();
    assert!(manager.cached_token().is_none());
    assert_eq!(
        manager
            .access_token(&NetRoute::default())
            .await
            .unwrap_err(),
        OAuthError::ReauthenticationRequired
    );
}

#[tokio::test]
async fn loopback_callback_is_bound_and_consumed() {
    let callback = super::loopback::LoopbackCallback::bind("/callback")
        .await
        .unwrap();
    let redirect = Url::parse(callback.redirect_uri()).unwrap();
    let receiver = tokio::spawn(callback.receive());
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", redirect.port().unwrap()))
        .await
        .unwrap();
    stream
        .write_all(
            format!(
                "GET {}?code=one&state=two HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                redirect.path(),
                redirect.port().unwrap()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let result = receiver.await.unwrap().unwrap();
    assert_eq!(result.path(), redirect.path());
    assert_eq!(result.query(), Some("code=one&state=two"));
}

/// A callback for a fresh session of `registration(port)`, with a token endpoint
/// that answers one exchange.
async fn callback_for(port: u16) -> (OAuthSession, Url) {
    let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();
    let (session, authorization) =
        OAuthSession::begin(registration(port), redirect.as_str(), None).unwrap();
    let state = authorization
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let mut callback = redirect;
    callback
        .query_pairs_mut()
        .extend_pairs([("state", state.as_str()), ("code", "code")]);
    (session, callback)
}
const EXCHANGE: &str = r#"{"access_token":"user-token","refresh_token":"refresh","token_type":"Bearer","expires_in":3600}"#;

#[tokio::test]
async fn a_known_mailbox_must_be_accepted_by_the_mail_server() {
    let (port, server) = server(EXCHANGE).await;
    let (session, callback) = callback_for(port).await;
    assert_eq!(
        session
            .complete(
                &callback,
                &NetRoute::default(),
                &Identity,
                Some("other@example.com")
            )
            .await
            .err(),
        Some(OAuthError::MailboxRefused)
    );
    server.await.unwrap();
}

#[tokio::test]
async fn a_new_account_takes_the_signed_in_address_once_the_mail_server_accepts_it() {
    let (port, server) = server(EXCHANGE).await;
    let (session, callback) = callback_for(port).await;
    let signed = session
        .complete(&callback, &NetRoute::default(), &Identity, None)
        .await
        .unwrap();
    assert_eq!(signed.mailbox(), Some("test@example.com"));
    let authorization = signed.authorization().unwrap();
    assert_eq!(authorization.binding.mailbox, "test@example.com");
    assert_eq!(authorization.binding.subject, "subject");
    server.await.unwrap();
}

/// Names an address the mail server refuses, and accepts only `lin@example.com`.
struct HintRefused(Option<&'static str>);
impl IdentityVerifier for HintRefused {
    fn check<'a>(
        &'a self,
        _: &'a IdentityEvidence<'a>,
        _: &'a NetRoute,
    ) -> BoxFuture<'a, Result<CheckedIdentity, OAuthError>> {
        Box::pin(async move {
            Ok(CheckedIdentity {
                issuer: "https://issuer.fixture.invalid".into(),
                subject: "subject".into(),
                mailbox_hint: self.0.map(Into::into),
            })
        })
    }
    fn prove_mailbox<'a>(
        &'a self,
        _: &'a NetRoute,
        _: &'a SecretValue,
        mailbox: &'a str,
    ) -> BoxFuture<'a, Result<(), OAuthError>> {
        Box::pin(async move {
            if mailbox == "lin@example.com" {
                Ok(())
            } else {
                Err(OAuthError::MailboxRefused)
            }
        })
    }
}

#[tokio::test]
async fn a_refused_or_missing_hint_leaves_the_mailbox_open_and_a_typed_address_is_only_trusted_after_proof()
 {
    for hint in [Some("alias@example.com"), None] {
        let (port, server) = server(EXCHANGE).await;
        let (session, callback) = callback_for(port).await;
        let verifier = HintRefused(hint);
        let mut signed = session
            .complete(&callback, &NetRoute::default(), &verifier, None)
            .await
            .unwrap();
        server.await.unwrap();
        assert_eq!(signed.mailbox(), None);
        assert_eq!(signed.identity().mailbox_hint.as_deref(), hint);
        // Without a proven mailbox there is nothing to create an account from.
        assert_eq!(
            signed.authorization().err(),
            Some(OAuthError::MailboxRefused)
        );
        // A typed address is refused, and nothing is recorded.
        for typed in ["", "not an address", "nobody@example.com"] {
            assert_eq!(
                signed
                    .prove(&verifier, &NetRoute::default(), typed)
                    .await
                    .err(),
                Some(OAuthError::MailboxRefused),
                "{typed:?}"
            );
            assert_eq!(signed.mailbox(), None);
        }
        // The right one is accepted with the token the session already holds.
        signed
            .prove(&verifier, &NetRoute::default(), " lin@example.com ")
            .await
            .unwrap();
        assert_eq!(signed.mailbox(), Some("lin@example.com"));
        assert_eq!(
            signed.authorization().unwrap().binding.mailbox,
            "lin@example.com"
        );
    }
}

#[tokio::test]
async fn post_auth_mailbox_proof_transport_errors_are_separated_from_oauth_sign_in_errors() {
    struct FailingProof(OAuthError);
    impl IdentityVerifier for FailingProof {
        fn check<'a>(
            &'a self,
            _: &'a IdentityEvidence<'a>,
            _: &'a NetRoute,
        ) -> BoxFuture<'a, Result<CheckedIdentity, OAuthError>> {
            Box::pin(async {
                Ok(CheckedIdentity {
                    issuer: "https://issuer.fixture.invalid".into(),
                    subject: "subject".into(),
                    mailbox_hint: Some("lin@example.com".into()),
                })
            })
        }
        fn prove_mailbox<'a>(
            &'a self,
            _: &'a NetRoute,
            _: &'a SecretValue,
            _: &'a str,
        ) -> BoxFuture<'a, Result<(), OAuthError>> {
            let err = self.0;
            Box::pin(async move { Err(err) })
        }
    }

    for (raw, expected) in [
        (OAuthError::Network, OAuthError::MailboxNetwork),
        (OAuthError::Proxy, OAuthError::MailboxProxy),
        (OAuthError::Tls, OAuthError::MailboxTls),
        (OAuthError::Timeout, OAuthError::MailboxTimeout),
    ] {
        let (port, server) = server(EXCHANGE).await;
        let (session, callback) = callback_for(port).await;
        let verifier = FailingProof(raw);
        let result = session
            .complete(&callback, &NetRoute::default(), &verifier, None)
            .await;
        server.await.unwrap();
        assert_eq!(result.err(), Some(expected), "{raw:?}");
    }

    // Graph (HTTPS 443) registrations share the HTTPS transport channel, so
    // proof transport errors must stay OAuthError::{Network,Proxy,Tls,Timeout}
    // instead of claiming mail ports (993/465) are blocked.
    for raw in [
        OAuthError::Network,
        OAuthError::Proxy,
        OAuthError::Tls,
        OAuthError::Timeout,
    ] {
        let (port, server) = server(EXCHANGE).await;
        let mut graph_reg = registration(port);
        graph_reg.mail_policy = MailEndpointPolicy::Graph {
            graph_base_url: Url::parse("https://graph.microsoft.com/v1.0").unwrap(),
        };
        let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();
        let (session, url) = OAuthSession::begin(graph_reg, redirect.as_str(), None).unwrap();
        let state = url
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
        let mut callback = redirect;
        callback
            .query_pairs_mut()
            .extend_pairs([("state", state.as_str()), ("code", "code")]);
        let verifier = FailingProof(raw);
        let result = session
            .complete(&callback, &NetRoute::default(), &verifier, None)
            .await;
        server.await.unwrap();
        assert_eq!(result.err(), Some(raw), "graph {raw:?}");
    }
}

#[test]
fn only_address_shaped_text_is_a_mailbox_hint() {
    for good in ["lin@example.com", " lin@contoso.onmicrosoft.com ", "a@b"] {
        assert_eq!(address_shaped(good).as_deref(), Some(good.trim()), "{good}");
    }
    for bad in [
        "",
        "lin",
        "@example.com",
        "lin@",
        "a@b@c",
        "lin smith@example.com",
        "lin@exa\u{1}mple.com",
        &format!("{}@example.com", "x".repeat(260)),
    ] {
        assert_eq!(address_shaped(bad), None, "{bad:?}");
    }
}

#[tokio::test]
async fn insufficient_scope_is_rejected() {
    let (port, server) = server(r#"{"access_token":"access","refresh_token":"refresh","token_type":"Bearer","expires_in":3600,"scope":"profile"}"#).await;
    let error = transport::exchange(
        &NetRoute::default(),
        &registration(port).token_endpoint,
        "grant_type=refresh_token".into(),
        None,
        &["mail".into()],
    )
    .await
    .unwrap_err();
    assert_eq!(error, OAuthError::InvalidResponse);
    server.await.unwrap();
}

#[tokio::test]
async fn registered_loopback_path_rejects_unrelated_requests_and_cancels() {
    let callback = loopback::LoopbackCallback::bind("/callback").await.unwrap();
    let redirect = Url::parse(callback.redirect_uri()).unwrap();
    assert_eq!(redirect.path(), "/callback");
    let port = redirect.port().unwrap();
    let receiver = tokio::spawn(callback.receive());
    let mut wrong = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    wrong
        .write_all(format!("GET /unrelated HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = [0; 16];
    assert_eq!(wrong.read(&mut response).await.unwrap(), 0);
    assert!(!receiver.is_finished());
    receiver.abort();
    let _ = receiver.await;
    assert!(
        tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn empty_callback_path_has_no_trailing_slash_and_accepts_the_root_request() {
    let callback = loopback::LoopbackCallback::bind("").await.unwrap();
    let uri = callback.redirect_uri().to_owned();
    let port = Url::parse(&uri).unwrap().port().unwrap();
    assert_eq!(uri, format!("http://127.0.0.1:{port}"));
    let receiver = tokio::spawn(callback.receive());
    let mut browser = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    browser
        .write_all(
            format!("GET /?code=one&state=two HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut page = String::new();
    browser.read_to_string(&mut page).await.unwrap();
    assert_eq!(
        receiver.await.unwrap().unwrap().query(),
        Some("code=one&state=two")
    );
    assert!(page.contains("text/html"));
    assert!(page.contains("Sign-in complete") && page.contains("登录完成"));
}

#[tokio::test]
async fn callback_page_is_script_free_and_differs_when_the_provider_reports_an_error() {
    let callback = loopback::LoopbackCallback::bind("/callback").await.unwrap();
    let port = Url::parse(callback.redirect_uri()).unwrap().port().unwrap();
    let receiver = tokio::spawn(callback.receive());
    let mut browser = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    browser
        .write_all(
            format!(
                "GET /callback?error=access_denied&state=s HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut page = String::new();
    browser.read_to_string(&mut page).await.unwrap();
    receiver.await.unwrap().unwrap();
    assert!(page.contains("Sign-in was not completed") && page.contains("未能完成登录"));
    assert!(!page.contains("access_denied"));
    assert!(!page.to_lowercase().contains("<script"));
    assert!(page.contains("Content-Security-Policy: default-src 'none'"));
    assert!(!page.contains("script-src"));
}

#[test]
fn redirect_uri_text_is_built_once_from_the_registration() {
    let mut reg = registration(1);
    assert_eq!(reg.redirect_uri(53124), "http://127.0.0.1:53124/callback");
    reg.redirect_path = String::new();
    assert_eq!(reg.redirect_uri(53124), "http://127.0.0.1:53124");
    assert_eq!(reg.validate(), Ok(()));
    for bad in ["callback", "//x", "/a b", "/a?b", "/a#b", "/a\\b"] {
        reg.redirect_path = bad.into();
        assert_eq!(
            reg.validate(),
            Err(OAuthError::InvalidRegistration),
            "{bad}"
        );
    }
    // A redirect that differs from the registered value is refused.
    let reg = registration(1);
    assert_eq!(
        OAuthSession::begin(reg.clone(), "http://127.0.0.1:41234/other", None).err(),
        Some(OAuthError::InvalidRegistration)
    );
    assert_eq!(
        OAuthSession::begin(reg, "http://127.0.0.1:41234/callback/", None).err(),
        Some(OAuthError::InvalidRegistration)
    );
}

#[test]
fn authorize_extras_are_static_and_the_login_hint_is_opt_in() {
    let mut reg = registration(1);
    reg.extra_authorize_params = vec![("prompt".into(), "select_account".into())];
    let uri = "http://127.0.0.1:41234/callback";
    let (_, url) = OAuthSession::begin(reg.clone(), uri, Some("lin@example.com")).unwrap();
    let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(params["prompt"], "select_account");
    assert!(!params.contains_key("login_hint"));
    reg.login_hint = true;
    let (_, url) = OAuthSession::begin(reg.clone(), uri, Some("lin@example.com")).unwrap();
    let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(params["login_hint"], "lin@example.com");
    assert_eq!(params["redirect_uri"], uri);
    assert_eq!(
        OAuthSession::begin(reg.clone(), uri, Some("a\nb@example.com")).err(),
        Some(OAuthError::InvalidRegistration)
    );
    // Extras cannot override parameters the flow owns.
    for key in [
        "state",
        "redirect_uri",
        "scope",
        "code_challenge",
        "login_hint",
    ] {
        let mut reg = registration(1);
        reg.extra_authorize_params = vec![(key.into(), "x".into())];
        assert_eq!(
            reg.validate(),
            Err(OAuthError::InvalidRegistration),
            "{key}"
        );
    }
}

#[tokio::test]
async fn speculative_empty_connection_does_not_block_callback() {
    let callback = loopback::LoopbackCallback::bind("/callback").await.unwrap();
    let redirect = Url::parse(callback.redirect_uri()).unwrap();
    let port = redirect.port().unwrap();
    let receiver = tokio::spawn(callback.receive());
    let _empty = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let mut valid = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    valid
        .write_all(
            format!(
                "GET {}?code=one&state=two HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
                redirect.path()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), receiver)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .query(),
        Some("code=one&state=two")
    );
}

#[derive(Default)]
struct FallibleSecrets {
    memory: crate::secrets::test_support::MemorySecrets,
    fail_set: std::sync::atomic::AtomicBool,
}
impl SecretStore for FallibleSecrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, crate::secrets::SecretStoreError> {
        self.memory.get(key)
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), crate::secrets::SecretStoreError> {
        if self.fail_set.load(std::sync::atomic::Ordering::SeqCst) {
            Err(crate::secrets::SecretStoreError::Locked)
        } else {
            self.memory.set(key, value)
        }
    }
    fn delete(&self, key: &str) -> Result<(), crate::secrets::SecretStoreError> {
        self.memory.delete(key)
    }
}
#[tokio::test]
async fn keychain_failure_retains_unpublished_rotation_for_durable_retry() {
    let (port, server)=server(r#"{"access_token":"new-access","refresh_token":"rotated","token_type":"Bearer","expires_in":3600}"#).await;
    let store = Arc::new(FallibleSecrets::default());
    let mut manager =
        TokenManager::new(registration(port), store.clone(), "failed-keychain".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("old-refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    store
        .fail_set
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        manager
            .access_token(&NetRoute::default())
            .await
            .unwrap_err(),
        OAuthError::Storage
    );
    manager.drain().await;
    server.await.unwrap();
    assert!(!manager.needs_reauthorization());
    assert!(manager.cached_token().is_none());
    store
        .fail_set
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        manager
            .access_token(&NetRoute::default())
            .await
            .unwrap()
            .expose_secret(),
        "new-access"
    );
    assert_eq!(
        TokenSet::decode_secret(&store.get("failed-keychain").unwrap().unwrap())
            .unwrap()
            .refresh_token
            .unwrap()
            .expose_secret(),
        "rotated"
    );
}
#[tokio::test]
async fn proxy_failure_never_falls_back_to_direct_token_endpoint() {
    for kind in [crate::ProxyKind::HttpConnect, crate::ProxyKind::Socks5] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let dead = crate::net::test_support::dead_port().await;
        let route = crate::net::test_support::proxy_route(kind, dead);
        assert_eq!(
            transport::exchange(
                &route,
                &registration(port).token_endpoint,
                "secret-marker".into(),
                None,
                &["mail".into()]
            )
            .await
            .unwrap_err(),
            OAuthError::Proxy
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn definitive_invalid_grant_is_persisted_and_survives_restart() {
    let (port, server) = server_status(
        r#"{"error":"invalid_grant","error_description":"Bearer raw-secret-and-encoded-marker"}"#,
        "400 Bad Request",
    )
    .await;
    let store = Arc::new(crate::secrets::test_support::MemorySecrets::default());
    let mut manager =
        TokenManager::new(registration(port), store.clone(), "revoked-grant".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("old-refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    let error = manager
        .access_token(&NetRoute::default())
        .await
        .unwrap_err();
    assert_eq!(error, OAuthError::ReauthenticationRequired);
    assert!(!format!("{error:?}").contains("raw-secret"));
    manager.drain().await;
    server.await.unwrap();
    assert!(manager.needs_reauthorization());
    let saved = TokenSet::decode_secret(&store.get("revoked-grant").unwrap().unwrap()).unwrap();
    assert!(saved.refresh_token.is_none());
    let mut reopened =
        TokenManager::new(registration(port), store, "revoked-grant".into()).unwrap();
    reopened.restore(saved).unwrap();
    assert!(reopened.needs_reauthorization());
    assert!(reopened.cached_token().is_none());
}
#[tokio::test]
async fn transient_http_errors_are_distinct_and_never_contain_peer_text() {
    for (status, expected) in [
        ("429 Too Many Requests", OAuthError::RateLimited),
        ("503 Unavailable", OAuthError::ServerUnavailable),
    ] {
        let (port, server) = server_status(
            r#"{"error":"invalid_grant","error_description":"raw-secret-marker"}"#,
            status,
        )
        .await;
        let error = transport::exchange(
            &NetRoute::default(),
            &registration(port).token_endpoint,
            "grant_type=refresh_token".into(),
            None,
            &["mail".into()],
        )
        .await
        .unwrap_err();
        assert_eq!(error, expected);
        assert!(!format!("{error:?}").contains("raw-secret"));
        server.await.unwrap();
    }
}

#[derive(Default)]
struct BlockingSecrets {
    memory: crate::secrets::test_support::MemorySecrets,
    started: tokio::sync::Notify,
    release: (std::sync::Mutex<bool>, std::sync::Condvar),
    fail_delete: std::sync::atomic::AtomicBool,
}
impl SecretStore for BlockingSecrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, crate::secrets::SecretStoreError> {
        self.memory.get(key)
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), crate::secrets::SecretStoreError> {
        self.started.notify_one();
        let mut ready = self.release.0.lock().unwrap();
        while !*ready {
            ready = self.release.1.wait(ready).unwrap();
        }
        self.memory.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), crate::secrets::SecretStoreError> {
        if self.fail_delete.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(crate::secrets::SecretStoreError::Unavailable);
        }
        self.memory.delete(key)
    }
}
#[tokio::test]
async fn invalidated_grant_cannot_resurrect_during_blocked_keychain_write() {
    let(port,server)=server(r#"{"access_token":"new-access","refresh_token":"rotated","token_type":"Bearer","expires_in":3600}"#).await;
    let store = Arc::new(BlockingSecrets::default());
    let mut manager = TokenManager::new(
        registration(port),
        store.clone(),
        "old-generation-grant".into(),
    )
    .unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    let worker = manager.clone();
    let waiter = tokio::spawn(async move { worker.access_token(&NetRoute::default()).await });
    store.started.notified().await;
    manager.invalidate();
    *store.release.0.lock().unwrap() = true;
    store.release.1.notify_all();
    assert_eq!(
        waiter.await.unwrap().unwrap_err(),
        OAuthError::ReauthenticationRequired
    );
    manager.drain().await;
    server.await.unwrap();
    assert!(store.get("old-generation-grant").unwrap().is_none());
    assert!(manager.cached_token().is_none());
}

#[tokio::test]
async fn one_grant_isolates_resource_scope_caches_and_shares_rotations() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let mut records = vec![];
        for n in 1..=2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = tokio::io::BufReader::new(stream);
            use tokio::io::AsyncBufReadExt;
            let mut line = String::new();
            let mut len = 0;
            loop {
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut bytes = vec![0; len];
            stream.read_exact(&mut bytes).await.unwrap();
            let form: std::collections::HashMap<_, _> =
                url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert_eq!(
                form["refresh_token"],
                if n == 1 {
                    "original-refresh"
                } else {
                    "rotation-1"
                }
            );
            let resource = form["resource"].clone();
            let scope = form["scope"].clone();
            let body=serde_json::json!({"access_token":format!("access-{resource}"),"refresh_token":format!("rotation-{n}"),"token_type":"Bearer","expires_in":3600,"scope":scope}).to_string();
            stream
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            records.push(form);
        }
        records
    });
    let mut registration = registration(port);
    registration.resource = Some("urn:imap".into());
    registration.scopes = vec!["read".into(), "mail".into()];
    let imap = TokenTarget::new(Some("urn:imap".into()), vec!["mail".into(), "read".into()]);
    let smtp = TokenTarget::new(Some("urn:smtp".into()), vec!["smtp".into()]);
    registration.allowed_targets = vec![smtp.clone()];
    let store = Arc::new(crate::secrets::test_support::MemorySecrets::default());
    let mut manager = TokenManager::new(
        registration.clone(),
        store.clone(),
        "multi-target-grant".into(),
    )
    .unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("original-refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into(), "read".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    let route = NetRoute::default();
    let (a, a2, b) = tokio::join!(
        manager.access_token_for(imap.clone(), &route),
        manager.access_token_for(imap.clone(), &route),
        manager.access_token_for(smtp.clone(), &route)
    );
    assert_eq!(a.unwrap().expose_secret(), "access-urn:imap");
    assert_eq!(a2.unwrap().expose_secret(), "access-urn:imap");
    assert_eq!(b.unwrap().expose_secret(), "access-urn:smtp");
    manager.drain().await;
    assert_eq!(
        manager
            .access_token_for(imap, &route)
            .await
            .unwrap()
            .expose_secret(),
        "access-urn:imap"
    );
    assert_eq!(manager.cached.read().unwrap().len(), 2);
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["scope"], "mail read");
    assert_eq!(requests[1]["resource"], "urn:smtp");
    let saved =
        TokenSet::decode_secret(&store.get("multi-target-grant").unwrap().unwrap()).unwrap();
    assert_eq!(saved.target, Some(smtp));
    assert_eq!(
        saved.refresh_token.as_ref().unwrap().expose_secret(),
        "rotation-2"
    );
    let mut reopened = TokenManager::new(registration, store, "multi-target-grant".into()).unwrap();
    reopened.restore(saved).unwrap();
    assert!(reopened.cached_token().is_none());
    assert_eq!(
        manager
            .access_token_for(
                TokenTarget::new(Some("urn:untrusted".into()), vec!["mail".into()]),
                &route
            )
            .await
            .unwrap_err(),
        OAuthError::InvalidRegistration
    );
}

#[tokio::test]
async fn failed_compensation_remains_a_storage_failure_until_account_cleanup() {
    let(port,server)=server(r#"{"access_token":"new-access","refresh_token":"rotated","token_type":"Bearer","expires_in":3600}"#).await;
    let store = Arc::new(BlockingSecrets::default());
    let mut manager =
        TokenManager::new(registration(port), store.clone(), "retired-grant".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    let worker = manager.clone();
    let waiter = tokio::spawn(async move { worker.access_token(&NetRoute::default()).await });
    store.started.notified().await;
    assert!(!manager.is_drained());
    manager.invalidate();
    store
        .fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *store.release.0.lock().unwrap() = true;
    store.release.1.notify_all();
    assert_eq!(waiter.await.unwrap().unwrap_err(), OAuthError::Storage);
    manager.drain().await;
    assert!(manager.is_drained());
    server.await.unwrap();
    // Failure is not silently acknowledged. The account's durable cleanup
    // intent must retain this unique retired key for retry after drain.
    assert!(store.get("retired-grant").unwrap().is_some());
    assert!(manager.cached_token().is_none());
    store
        .fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    store.delete("retired-grant").unwrap();
}
#[tokio::test]
async fn closed_admission_prevents_old_plan_refresh_without_revoking_stored_grant() {
    let store = Arc::new(crate::secrets::test_support::MemorySecrets::default());
    let tokens = TokenSet {
        access_token: SecretValue::new("expired".into()),
        refresh_token: Some(SecretValue::new("refresh".into())),
        expires_at: 0,
        target: None,
        scopes: vec!["mail".into()],
        client_secret: None,
    };
    store
        .set("shutdown-grant", &tokens.encode_secret().unwrap())
        .unwrap();
    let mut manager =
        TokenManager::new(registration(9), store.clone(), "shutdown-grant".into()).unwrap();
    manager.restore(tokens).unwrap();
    let manager = Arc::new(manager);
    let old_plan = super::credential::ProtocolCredential::ManagedOAuth2(manager.clone());
    manager.close_admission().unwrap();
    manager.drain().await;
    assert!(old_plan.resolve(&NetRoute::default()).await.is_err());
    assert!(manager.is_drained());
    assert!(manager.is_valid());
    assert!(!manager.needs_reauthorization());
    assert!(store.get("shutdown-grant").unwrap().is_some());
}

#[test]
fn trusted_mail_policy_binds_servers_tls_and_both_sasl_identities() {
    let registration = registration(9);
    let imap = crate::ConnectionConfig {
        host: "imap.example.com".into(),
        port: 993,
        tls: crate::TlsMode::Implicit,
        username: "lin@example.com".into(),
        trusted_certificate: None,
    };
    let smtp = crate::ConnectionConfig {
        host: "smtp.example.com".into(),
        port: 465,
        tls: crate::TlsMode::Implicit,
        username: "lin@example.com".into(),
        trusted_certificate: None,
    };
    assert!(
        registration
            .validate_mail_target("  Lin@EXAMPLE.COM  ", &imap, &smtp)
            .is_ok()
    );
    let mut equivalent_case = imap.clone();
    equivalent_case.username = "Lin@EXAMPLE.COM".into();
    assert!(
        registration
            .validate_mail_target("lin@example.com", &equivalent_case, &smtp)
            .is_ok()
    );
    for attack in 0..5 {
        let mut imap = imap.clone();
        let mut smtp = smtp.clone();
        match attack {
            0 => smtp.host = "attacker.example".into(),
            1 => imap.host = "attacker.example".into(),
            2 => smtp.port = 587,
            3 => smtp.tls = crate::TlsMode::StartTls,
            _ => smtp.username = "other@example.com".into(),
        }
        assert_eq!(
            registration.validate_mail_target("lin@example.com", &imap, &smtp),
            Err(OAuthError::InvalidRegistration)
        );
    }
    let mut wrong_imap = imap.clone();
    wrong_imap.username = "other@example.com".into();
    assert_eq!(
        registration.validate_mail_target("lin@example.com", &wrong_imap, &smtp),
        Err(OAuthError::InvalidRegistration)
    );
    let mut fixed = registration.clone();
    fixed.mail_policy.imap_mut().login = MailLoginPolicy::Fixed("tenant-specific-login".into());
    assert!(
        fixed
            .validate_mail_target("lin@example.com", &imap, &smtp)
            .is_err()
    );
    wrong_imap.username = "tenant-specific-login".into();
    assert!(
        fixed
            .validate_mail_target("lin@example.com", &wrong_imap, &smtp)
            .is_ok()
    );
}

#[tokio::test]
async fn shutdown_waits_for_keychain_recovery_before_discarding_a_received_rotation() {
    let (port,server)=server(r#"{"access_token":"new-access","refresh_token":"rotated-on-shutdown","token_type":"Bearer","expires_in":3600}"#).await;
    let store = Arc::new(FallibleSecrets::default());
    let mut manager =
        TokenManager::new(registration(port), store.clone(), "shutdown-pending".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("previous".into())),
            expires_at: 0,
            scopes: vec!["mail".into()],
            target: None,
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    store
        .fail_set
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        manager
            .access_token(&NetRoute::default())
            .await
            .unwrap_err(),
        OAuthError::Storage
    );
    server.await.unwrap();
    manager.close_admission().unwrap();
    let owned = manager.clone();
    let settling = tokio::spawn(async move { owned.settle_persistence().await });
    tokio::task::yield_now().await;
    assert!(!settling.is_finished());
    store
        .fail_set
        .store(false, std::sync::atomic::Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(3), settling)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let saved = TokenSet::decode_secret(&store.get("shutdown-pending").unwrap().unwrap()).unwrap();
    assert_eq!(
        saved.refresh_token.unwrap().expose_secret(),
        "rotated-on-shutdown"
    );
    assert!(manager.is_drained());
}

#[tokio::test]
async fn persistent_keychain_failure_during_shutdown_has_bounded_retries() {
    let store = Arc::new(FallibleSecrets::default());
    let mut manager =
        TokenManager::new(registration(9), store.clone(), "persistently-locked".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("unpublished-access".into()),
            refresh_token: Some(SecretValue::new("unpublished-rotation".into())),
            expires_at: 0,
            scopes: vec!["mail".into()],
            target: None,
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    manager
        .pending_persistence
        .store(true, std::sync::atomic::Ordering::SeqCst);
    store
        .fail_set
        .store(true, std::sync::atomic::Ordering::SeqCst);
    manager.close_admission().unwrap();
    let result = tokio::time::timeout(Duration::from_secs(4), manager.settle_persistence())
        .await
        .unwrap();
    assert_eq!(result, Err(OAuthError::Storage));
    assert!(manager.is_drained());
    assert!(
        manager
            .pending_persistence
            .load(std::sync::atomic::Ordering::SeqCst)
    );
}

#[tokio::test]
async fn cancelling_a_shutdown_waiter_does_not_mark_an_in_progress_write_drained() {
    let store = Arc::new(BlockingSecrets::default());
    let mut manager =
        TokenManager::new(registration(9), store.clone(), "cancelled-shutdown".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("unpublished".into()),
            refresh_token: Some(SecretValue::new("rotation".into())),
            expires_at: 0,
            scopes: vec!["mail".into()],
            target: None,
            client_secret: None,
        })
        .unwrap();
    manager
        .pending_persistence
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let manager = Arc::new(manager);
    manager.close_admission().unwrap();
    let waiting = manager.clone();
    let waiter = tokio::spawn(async move { waiting.settle_persistence().await });
    store.started.notified().await;
    waiter.abort();
    let _ = waiter.await;
    assert!(!manager.is_drained());
    *store.release.0.lock().unwrap() = true;
    store.release.1.notify_all();
    tokio::time::timeout(Duration::from_secs(3), manager.drain())
        .await
        .unwrap();
    assert!(store.get("cancelled-shutdown").unwrap().is_some());
}

#[tokio::test]
async fn an_unpolled_shutdown_owner_is_registered_before_its_waiter_can_be_cancelled() {
    use std::future::Future;
    let store = Arc::new(BlockingSecrets::default());
    let mut manager =
        TokenManager::new(registration(9), store.clone(), "queued-shutdown".into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("unpublished".into()),
            refresh_token: Some(SecretValue::new("rotation".into())),
            expires_at: 0,
            scopes: vec!["mail".into()],
            target: None,
            client_secret: None,
        })
        .unwrap();
    manager
        .pending_persistence
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let manager = Arc::new(manager);
    let mut waiting = Box::pin(manager.settle_persistence());
    let waker = futures_util::task::noop_waker();
    assert!(
        waiting
            .as_mut()
            .poll(&mut std::task::Context::from_waker(&waker))
            .is_pending()
    );
    assert!(!manager.is_drained());
    drop(waiting);
    assert!(!manager.is_drained());
    store.started.notified().await;
    *store.release.0.lock().unwrap() = true;
    store.release.1.notify_all();
    tokio::time::timeout(Duration::from_secs(3), manager.drain())
        .await
        .unwrap();
    assert!(store.get("queued-shutdown").unwrap().is_some());
}

#[test]
fn granted_scope_echo_may_omit_meta_scopes_but_not_resource_scopes() {
    let required = vec!["mail".to_owned(), "offline_access".to_owned()];
    assert_eq!(
        transport::granted_scopes(None, &required).unwrap(),
        required
    );
    let granted = transport::granted_scopes(Some(vec!["mail".into()]), &required).unwrap();
    assert!(granted.contains(&"mail".to_owned()));
    assert!(granted.contains(&"offline_access".to_owned()));
    assert_eq!(
        transport::granted_scopes(Some(vec!["offline_access".into()]), &required),
        Err(OAuthError::InvalidResponse)
    );
}

#[tokio::test]
async fn missing_expires_in_uses_a_short_default_lifetime() {
    let (port, server) =
        server(r#"{"access_token":"access","refresh_token":"refresh","token_type":"Bearer"}"#)
            .await;
    let tokens = transport::exchange(
        &NetRoute::default(),
        &registration(port).token_endpoint,
        "grant_type=refresh_token".into(),
        None,
        &["mail".into()],
    )
    .await
    .unwrap()
    .tokens;
    let lifetime = tokens.expires_at - now();
    assert!((1700..=1800).contains(&lifetime), "{lifetime}");
    server.await.unwrap();
}

#[tokio::test]
async fn rejected_access_token_is_forgotten_and_the_next_resolution_refreshes() {
    use crate::secrets::test_support::MemorySecrets;
    let (port, server) =
        server(r#"{"access_token":"replacement","token_type":"Bearer","expires_in":3600}"#).await;
    let mut manager = TokenManager::new(
        registration(port),
        Arc::new(MemorySecrets::default()),
        "rejected-grant".into(),
    )
    .unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("revoked".into()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: now() + 3600,
            target: Some(TokenTarget::new(None, vec!["mail".into()])),
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);
    // An unrelated value leaves the cache alone.
    manager.reject_access_token(&SecretValue::new("other".into()));
    assert_eq!(manager.cached_token().unwrap().expose_secret(), "revoked");
    let credential = credential::ProtocolCredential::ManagedOAuth2(manager.clone())
        .resolve(&NetRoute::default())
        .await
        .unwrap();
    assert!(credential.reject());
    assert!(manager.cached_token().is_none());
    let token = manager.access_token(&NetRoute::default()).await.unwrap();
    assert_eq!(token.expose_secret(), "replacement");
    assert!(server.await.unwrap().contains("refresh_token=refresh"));
    // Password credentials have nothing to refresh.
    assert!(!credential::ProtocolCredential::Password(SecretValue::new("p".into())).reject());
}

#[tokio::test]
async fn rejection_cooldown_suppresses_immediate_re_refresh_and_inflight_clears_before_return() {
    use crate::secrets::test_support::MemorySecrets;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_for_server = hits.clone();
    let server_task = tokio::spawn(async move {
        for next in ["access-1", "access-2"] {
            let (mut stream, _) = listener.accept().await.unwrap();
            hits_for_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buf)
                .await
                .unwrap();
            let body =
                format!(r#"{{"access_token":"{next}","token_type":"Bearer","expires_in":3600}}"#);
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            tokio::io::AsyncWriteExt::write_all(&mut stream, reply.as_bytes())
                .await
                .unwrap();
        }
    });
    let mut manager = TokenManager::new(
        registration(port),
        Arc::new(MemorySecrets::default()),
        "cooldown-grant".into(),
    )
    .unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("initial".into()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: now() + 3600,
            target: Some(TokenTarget::new(None, vec!["mail".into()])),
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    let manager = Arc::new(manager);

    // First rejection evicts and refreshes immediately; in_flight must be
    // cleared before access_token returns so the next refresh does not reuse
    // the finished Shared future.
    assert!(manager.reject_access_token(&SecretValue::new("initial".into())));
    let first = manager.access_token(&NetRoute::default()).await.unwrap();
    assert_eq!(first.expose_secret(), "access-1");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    // Rejecting a stale token while a newer one is cached stays true without
    // consuming or resetting the cooldown, and keeps the newer token cached.
    assert!(manager.reject_access_token(&SecretValue::new("stale-token".into())));
    assert_eq!(manager.cached_token().unwrap().expose_secret(), "access-1");

    // Rejecting the freshly issued token within cooldown keeps it cached and
    // skips another refresh.
    assert!(!manager.reject_access_token(&first));
    assert_eq!(manager.cached_token().unwrap().expose_secret(), "access-1");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    // After the cooldown passes, rejection evicts and triggers a fresh refresh.
    manager.clear_rejection_cooldown();
    assert!(manager.reject_access_token(&first));
    assert!(manager.cached_token().is_none());
    let second = manager.access_token(&NetRoute::default()).await.unwrap();
    assert_eq!(second.expose_secret(), "access-2");
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    server_task.await.unwrap();
}

/// Reads identity from the `id_token` only, as providers whose access tokens
/// the client must not parse require.
struct IdTokenIdentity;
impl IdentityVerifier for IdTokenIdentity {
    fn check<'a>(
        &'a self,
        evidence: &'a IdentityEvidence<'a>,
        _: &'a NetRoute,
    ) -> BoxFuture<'a, Result<CheckedIdentity, OAuthError>> {
        Box::pin(async move {
            let claims = evidence.id_token_claims()?;
            Ok(CheckedIdentity {
                issuer: claims.issuer.clone(),
                subject: claims.subject.clone(),
                mailbox_hint: claims.string("email").map(Into::into),
            })
        })
    }
    fn prove_mailbox<'a>(
        &'a self,
        _: &'a NetRoute,
        _: &'a SecretValue,
        _: &'a str,
    ) -> BoxFuture<'a, Result<(), OAuthError>> {
        Box::pin(async { Ok(()) })
    }
}
fn openid_registration(port: u16) -> ProviderRegistration {
    let mut reg = registration(port);
    reg.scopes = vec!["openid".into(), "email".into(), "mail".into()];
    reg
}
/// Runs a full code exchange whose token endpoint returns an `id_token` built
/// by `claims(nonce)`; returns the session result and the token request body.
async fn id_token_login(
    claims: impl Fn(&str) -> serde_json::Value,
    expected_mailbox: &str,
) -> (Result<VerifiedAuthorization, OAuthError>, String) {
    // The nonce is only known after `begin`, so serve the response lazily.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();
    let (session, authorization) =
        OAuthSession::begin(openid_registration(port), redirect.as_str(), None).unwrap();
    let params: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    let nonce = params["nonce"].clone();
    let id_token = id_token::fixture_token(claims(&nonce));
    let body = serde_json::json!({
        "access_token": "opaque-access-the-client-must-not-parse",
        "refresh_token": "refresh-marker",
        "token_type": "Bearer", "expires_in": 3600,
        "scope": "openid email mail",
        "id_token": id_token.expose_secret(),
    })
    .to_string();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        loop {
            let mut chunk = [0; 4096];
            let n = stream.read(&mut chunk).await.unwrap();
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= end + 4 + len {
                    break;
                }
            }
        }
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
        String::from_utf8(bytes).unwrap()
    });
    let mut callback = redirect;
    callback
        .query_pairs_mut()
        .extend_pairs([("state", params["state"].as_str()), ("code", "code")]);
    let result = session
        .complete(
            &callback,
            &NetRoute::default(),
            &IdTokenIdentity,
            Some(expected_mailbox),
        )
        .await
        .and_then(|signed| signed.authorization());
    (result, server.await.unwrap())
}
fn good_claims(nonce: &str) -> serde_json::Value {
    serde_json::json!({
        "iss": "https://login.fixture.invalid/tenant-42/v2.0", "sub": "subject-42",
        "aud": "public-client", "exp": now() + 3600, "nonce": nonce,
        "email": "test@example.com"
    })
}
#[tokio::test]
async fn identity_comes_from_the_id_token_with_a_per_tenant_issuer() {
    let (result, request) = id_token_login(good_claims, "test@example.com").await;
    let authorization = result.unwrap();
    assert_eq!(
        authorization.binding.issuer,
        "https://login.fixture.invalid/tenant-42/v2.0"
    );
    assert_eq!(authorization.binding.subject, "subject-42");
    assert_eq!(authorization.binding.mailbox, "test@example.com");
    // The id_token is neither part of the token set nor of its stored form.
    let stored = authorization.tokens.encode_secret().unwrap();
    assert!(!stored.expose_secret().contains("tenant-42"));
    assert!(!format!("{:?}", authorization.tokens).contains("tenant-42"));
    assert!(request.contains("grant_type=authorization_code"));
}
#[tokio::test]
async fn id_token_nonce_audience_and_expiry_are_enforced() {
    type Tamper = fn(&str) -> serde_json::Value;
    let cases: [(&str, Tamper); 3] = [
        ("nonce", |_| {
            let mut c = good_claims("other-nonce");
            c["nonce"] = "other-nonce".into();
            c
        }),
        ("audience", |n| {
            let mut c = good_claims(n);
            c["aud"] = "another-client".into();
            c
        }),
        ("expiry", |n| {
            let mut c = good_claims(n);
            c["exp"] = 1.into();
            c
        }),
    ];
    for (name, claims) in cases {
        let (result, _) = id_token_login(claims, "test@example.com").await;
        assert_eq!(result.err(), Some(OAuthError::InvalidResponse), "{name}");
    }
}
#[tokio::test]
async fn openid_requests_carry_a_fresh_nonce_and_others_do_not() {
    let redirect = "http://127.0.0.1:41234/callback";
    let nonce_of = |reg: ProviderRegistration| {
        let (_, url) = OAuthSession::begin(reg, redirect, None).unwrap();
        url.query_pairs()
            .find(|(k, _)| k == "nonce")
            .map(|(_, v)| v.into_owned())
    };
    let first = nonce_of(openid_registration(1)).unwrap();
    assert!(first.len() >= 20);
    assert_ne!(Some(first), nonce_of(openid_registration(1)));
    assert_eq!(nonce_of(registration(1)), None);
}

/// Models Windows Credential Manager through keyring: at most 2560 bytes per
/// item, stored as UTF-16, so 1280 characters. An oversized write fails and
/// stores nothing.
#[derive(Default)]
struct WindowsLimitSecrets {
    memory: crate::secrets::test_support::MemorySecrets,
}
impl SecretStore for WindowsLimitSecrets {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, crate::secrets::SecretStoreError> {
        self.memory.get(key)
    }
    fn set(&self, key: &str, value: &SecretValue) -> Result<(), crate::secrets::SecretStoreError> {
        if value.expose_secret().encode_utf16().count() * 2 > 2560 {
            return Err(crate::secrets::SecretStoreError::Failed);
        }
        self.memory.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), crate::secrets::SecretStoreError> {
        self.memory.delete(key)
    }
}
fn expired_grant(store: &Arc<WindowsLimitSecrets>, key: &str, port: u16) -> Arc<TokenManager> {
    let mut manager = TokenManager::new(registration(port), store.clone(), key.into()).unwrap();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("expired".into()),
            refresh_token: Some(SecretValue::new("old-refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    Arc::new(manager)
}
fn token_body(access: &str, refresh: &str) -> &'static str {
    Box::leak(
        serde_json::json!({"access_token":access,"refresh_token":refresh,"token_type":"Bearer","expires_in":3600})
            .to_string()
            .into_boxed_str(),
    )
}
#[tokio::test]
async fn long_access_tokens_are_not_persisted_so_the_grant_fits_a_1280_character_item() {
    let access = "a".repeat(2000);
    let refresh = "r".repeat(900);
    let (port, server) = server(token_body(&access, &refresh)).await;
    let store = Arc::new(WindowsLimitSecrets::default());
    let manager = expired_grant(&store, "windows-grant", port);
    let token = manager.access_token(&NetRoute::default()).await.unwrap();
    assert_eq!(token.expose_secret(), access);
    manager.drain().await;
    server.await.unwrap();
    let stored = store.get("windows-grant").unwrap().unwrap();
    assert!(stored.expose_secret().encode_utf16().count() <= 1280);
    assert!(!stored.expose_secret().contains(&access[..50]));
    let restored = TokenSet::decode_secret(&stored).unwrap();
    assert_eq!(restored.refresh_token.unwrap().expose_secret(), refresh);
    // After a restart the access token is gone and the first use refreshes.
    let mut reopened = TokenManager::new(registration(1), store, "windows-grant".into()).unwrap();
    reopened
        .restore(TokenSet::decode_secret(&stored).unwrap())
        .unwrap();
    assert!(reopened.cached_token().is_none());
}
#[tokio::test]
async fn a_refresh_token_larger_than_the_store_limit_fails_with_storage_and_is_never_truncated() {
    let refresh = "r".repeat(2000);
    let (port, server) = server(token_body("short-access", &refresh)).await;
    let store = Arc::new(WindowsLimitSecrets::default());
    store
        .set("windows-grant", &expired_secret("old-refresh"))
        .unwrap();
    let manager = expired_grant(&store, "windows-grant", port);
    assert_eq!(
        manager
            .access_token(&NetRoute::default())
            .await
            .unwrap_err(),
        OAuthError::Storage
    );
    manager.drain().await;
    server.await.unwrap();
    // The previous value is intact: nothing was cut to fit.
    let kept = TokenSet::decode_secret(&store.get("windows-grant").unwrap().unwrap()).unwrap();
    assert_eq!(kept.refresh_token.unwrap().expose_secret(), "old-refresh");
    // The rotation stays in memory for a later write; no access token escaped.
    assert!(manager.cached_token().is_none());
    assert!(!manager.needs_reauthorization());
}
fn expired_secret(refresh: &str) -> SecretValue {
    TokenSet {
        access_token: SecretValue::new("expired".into()),
        refresh_token: Some(SecretValue::new(refresh.into())),
        expires_at: 0,
        target: None,
        scopes: vec!["mail".into()],
        client_secret: None,
    }
    .encode_secret()
    .unwrap()
}
#[test]
fn stored_grants_hold_no_access_token_and_old_records_are_rejected_safely() {
    let tokens = TokenSet {
        access_token: SecretValue::new("access-marker".into()),
        refresh_token: Some(SecretValue::new("refresh-marker".into())),
        expires_at: 123,
        target: Some(TokenTarget::new(None, vec!["mail".into()])),
        scopes: vec!["mail".into()],
        client_secret: None,
    };
    let stored = tokens.encode_secret().unwrap();
    assert!(!stored.expose_secret().contains("access-marker"));
    assert!(!stored.expose_secret().contains("expires_at"));
    let restored = TokenSet::decode_secret(&stored).unwrap();
    assert_eq!(restored.expires_at, 0);
    assert!(restored.access_token.expose_secret().is_empty());
    assert_eq!(restored.target, tokens.target);
    // The earlier layout (unreleased) fails closed instead of being half read.
    let legacy = SecretValue::new(
        r#"{"access_token":"a","refresh_token":"r","expires_at":1,"scopes":["mail"]}"#.into(),
    );
    assert_eq!(
        TokenSet::decode_secret(&legacy).err(),
        Some(OAuthError::Storage)
    );
}
#[tokio::test]
async fn token_endpoint_reports_reauthentication_for_interaction_errors() {
    for error in [
        "invalid_grant",
        "interaction_required",
        "consent_required",
        "login_required",
    ] {
        let body: &'static str = Box::leak(format!(r#"{{"error":"{error}"}}"#).into_boxed_str());
        let (port, server) = server_status(body, "400 Bad Request").await;
        let outcome = transport::exchange(
            &NetRoute::default(),
            &registration(port).token_endpoint,
            "grant_type=refresh_token".into(),
            None,
            &["mail".into()],
        )
        .await;
        assert_eq!(
            outcome.err(),
            Some(OAuthError::ReauthenticationRequired),
            "{error}"
        );
        server.await.unwrap();
    }
    let (port, server) = server_status(r#"{"error":"invalid_client"}"#, "400 Bad Request").await;
    let outcome = transport::exchange(
        &NetRoute::default(),
        &registration(port).token_endpoint,
        "grant_type=refresh_token".into(),
        None,
        &["mail".into()],
    )
    .await;
    assert_eq!(outcome.err(), Some(OAuthError::InvalidResponse));
    server.await.unwrap();
}

async fn read_http_post_body(stream: &mut tokio::net::TcpStream) -> (String, String) {
    let mut bytes = Vec::new();
    loop {
        let mut chunk = [0; 4096];
        let n = stream.read(&mut chunk).await.unwrap();
        assert!(n > 0);
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).to_string();
            let len: usize = head
                .to_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .unwrap_or("0")
                .trim()
                .parse()
                .unwrap();
            if bytes.len() >= end + 4 + len {
                let path = head
                    .lines()
                    .next()
                    .unwrap()
                    .split(' ')
                    .nth(1)
                    .unwrap()
                    .to_owned();
                let body = String::from_utf8(bytes[end + 4..end + 4 + len].to_vec()).unwrap();
                return (path, body);
            }
        }
    }
}

#[tokio::test]
async fn device_code_flow_handles_pending_slow_down_and_completes_without_nonce() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut reg = openid_registration(port);
    reg.device_authorization_endpoint =
        Some(Url::parse(&format!("http://127.0.0.1:{port}/devicecode")).unwrap());

    let id_token = id_token::fixture_token(serde_json::json!({
        "iss": "https://login.fixture.invalid/tenant-42/v2.0",
        "sub": "subject-42",
        "aud": "public-client",
        "exp": now() + 3600,
        "email": "test@example.com"
    }));
    let token_ok = serde_json::json!({
        "access_token": "device-access",
        "refresh_token": "device-refresh",
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": "openid email mail",
        "id_token": id_token.expose_secret(),
    })
    .to_string();

    let server = tokio::spawn(async move {
        let mut seen = Vec::new();
        let responses = [
            (
                "200 OK",
                serde_json::json!({
                    "device_code": "dc-secret-1",
                    "user_code": "ABCD-1234",
                    "verification_uri": format!("http://127.0.0.1:{port}/link"),
                    "verification_uri_complete": format!("http://127.0.0.1:{port}/link?otc=ABCD-1234"),
                    "expires_in": 300,
                    "interval": 5
                })
                .to_string(),
            ),
            ("400 Bad Request", r#"{"error":"authorization_pending"}"#.into()),
            ("400 Bad Request", r#"{"error":"slow_down"}"#.into()),
            ("200 OK", token_ok),
        ];
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (path, req_body) = read_http_post_body(&mut stream).await;
            seen.push((path, req_body));
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
        seen
    });

    let (session, prompt) = DeviceCodeSession::begin(reg, &NetRoute::default())
        .await
        .unwrap();
    assert_eq!(prompt.user_code, "ABCD-1234");
    assert_eq!(
        prompt.verification_uri,
        format!("http://127.0.0.1:{port}/link")
    );
    assert_eq!(
        prompt.verification_uri_complete.as_deref(),
        Some(format!("http://127.0.0.1:{port}/link?otc=ABCD-1234").as_str())
    );
    let signed = session
        .poll_complete(
            &NetRoute::default(),
            &IdTokenIdentity,
            Some("test@example.com"),
        )
        .await
        .unwrap();
    let authorization = signed.authorization().unwrap();
    assert_eq!(authorization.binding.mailbox, "test@example.com");

    let seen = server.await.unwrap();
    assert_eq!(seen[0].0, "/devicecode");
    assert!(seen[0].1.contains("client_id=public-client"));
    assert_eq!(seen[1].0, "/token");
    assert!(
        seen[1]
            .1
            .contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code")
    );
    assert!(seen[3].1.contains("device_code=dc-secret-1"));
}

#[tokio::test]
async fn device_code_flow_maps_access_denied_and_expired_token() {
    for (err_code, expected) in [
        ("access_denied", OAuthError::AuthorizationDenied),
        ("expired_token", OAuthError::ExpiredSession),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut reg = openid_registration(port);
        reg.device_authorization_endpoint =
            Some(Url::parse(&format!("http://127.0.0.1:{port}/devicecode")).unwrap());

        let err_body = format!(r#"{{"error":"{err_code}"}}"#);
        let server = tokio::spawn(async move {
            let responses = [
                (
                    "200 OK",
                    serde_json::json!({
                        "device_code": "dc-fail",
                        "user_code": "FAIL-9999",
                        "verification_uri": format!("http://127.0.0.1:{port}/link"),
                        "expires_in": 300,
                        "interval": 5
                    })
                    .to_string(),
                ),
                ("400 Bad Request", err_body),
            ];
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = read_http_post_body(&mut stream).await;
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });

        let (session, _) = DeviceCodeSession::begin(reg, &NetRoute::default())
            .await
            .unwrap();
        let err = session
            .poll_complete(
                &NetRoute::default(),
                &IdTokenIdentity,
                Some("test@example.com"),
            )
            .await
            .err();
        assert_eq!(err, Some(expected), "{err_code}");
        server.await.unwrap();
    }
}

#[tokio::test]
async fn confidential_session_sends_client_secret_and_rejects_missing_secret() {
    let (port, task) = server(
        r#"{"access_token":"access-secret","refresh_token":"refresh-secret","token_type":"Bearer","expires_in":3600,"scope":"mail"}"#,
    )
    .await;
    let mut reg = registration(port);
    reg.requires_client_secret = true;
    let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();

    // Missing secret is rejected before opening any browser URL.
    assert!(matches!(
        OAuthSession::begin_with_secret(reg.clone(), None, redirect.as_str(), None),
        Err(OAuthError::InvalidRegistration)
    ));
    // Public registration rejects a supplied secret.
    assert!(matches!(
        OAuthSession::begin_with_secret(
            registration(port),
            Some(SecretValue::new("unexpected".into())),
            redirect.as_str(),
            None
        ),
        Err(OAuthError::InvalidRegistration)
    ));

    let (session, authorization) = OAuthSession::begin_with_secret(
        reg,
        Some(SecretValue::new("synthetic-test-secret".into())),
        redirect.as_str(),
        None,
    )
    .unwrap();
    let params: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    let mut callback = redirect;
    callback
        .query_pairs_mut()
        .extend_pairs([("code", "auth-code-1"), ("state", params["state"].as_str())]);
    let signed = session
        .complete(&callback, &NetRoute::default(), &Identity, None)
        .await
        .unwrap();
    let auth = signed.authorization().unwrap();
    assert_eq!(
        auth.tokens
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some("synthetic-test-secret")
    );
    let request_text = task.await.unwrap();
    assert!(
        request_text.contains("client_secret=synthetic-test-secret"),
        "{request_text}"
    );
}

#[test]
fn stored_grants_roundtrip_client_secret_and_omit_when_absent() {
    let public = TokenSet {
        access_token: SecretValue::new("access".into()),
        refresh_token: Some(SecretValue::new("refresh".into())),
        expires_at: 100,
        target: None,
        scopes: vec!["mail".into()],
        client_secret: None,
    };
    let public_encoded = public.encode_secret().unwrap();
    assert!(!public_encoded.expose_secret().contains("client_secret"));
    assert!(
        TokenSet::decode_secret(&public_encoded)
            .unwrap()
            .client_secret
            .is_none()
    );

    let confidential = TokenSet {
        client_secret: Some(SecretValue::new("synthetic-roundtrip".into())),
        ..public
    };
    let encoded = confidential.encode_secret().unwrap();
    assert!(!encoded.expose_secret().contains("access"));
    let restored = TokenSet::decode_secret(&encoded).unwrap();
    assert_eq!(
        restored
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some("synthetic-roundtrip")
    );
}

#[tokio::test]
async fn confidential_refresh_sends_client_secret_omits_scope_and_preserves_secret_on_invalid_grant()
 {
    use crate::secrets::test_support::MemorySecrets;
    let (port, task) =
        server(r#"{"access_token":"refreshed-access","token_type":"Bearer","expires_in":3600}"#)
            .await;
    let mut reg = registration(port);
    reg.requires_client_secret = true;
    reg.omit_refresh_scope = true;
    let store = Arc::new(MemorySecrets::default());
    store
        .set(
            "gmail-grant",
            &TokenSet {
                access_token: SecretValue::new(String::new()),
                refresh_token: Some(SecretValue::new("gmail-refresh".into())),
                expires_at: 0,
                target: None,
                scopes: vec!["mail".into()],
                client_secret: Some(SecretValue::new("synthetic-keep-me".into())),
            }
            .encode_secret()
            .unwrap(),
        )
        .unwrap();
    let manager =
        Arc::new(TokenManager::new(reg.clone(), store.clone(), "gmail-grant".into()).unwrap());
    let access = manager.access_token(&NetRoute::default()).await.unwrap();
    assert_eq!(access.expose_secret(), "refreshed-access");
    let request_text = task.await.unwrap();
    assert!(
        request_text.contains("client_secret=synthetic-keep-me"),
        "{request_text}"
    );
    assert!(
        !request_text.contains("scope="),
        "omit_refresh_scope should omit scope on default target: {request_text}"
    );
    let stored = TokenSet::decode_secret(&store.get("gmail-grant").unwrap().unwrap()).unwrap();
    assert_eq!(
        stored
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some("synthetic-keep-me")
    );

    // On invalid_grant, refresh_token is cleared but client_secret stays persisted
    // so same-device re-sign-in can reuse it.
    let (revoked_port, revoked_task) =
        server_status(r#"{"error":"invalid_grant"}"#, "400 Bad Request").await;
    let mut revoked_reg = reg.clone();
    revoked_reg.token_endpoint =
        Url::parse(&format!("http://127.0.0.1:{revoked_port}/token")).unwrap();
    let revoked_manager =
        Arc::new(TokenManager::new(revoked_reg, store.clone(), "gmail-grant".into()).unwrap());
    let err = revoked_manager
        .access_token(&NetRoute::default())
        .await
        .err();
    assert_eq!(err, Some(OAuthError::ReauthenticationRequired));
    revoked_task.await.unwrap();
    let after_revoke =
        TokenSet::decode_secret(&store.get("gmail-grant").unwrap().unwrap()).unwrap();
    assert!(after_revoke.refresh_token.is_none());
    assert_eq!(
        after_revoke
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some("synthetic-keep-me")
    );

    // Restoring a grant without client_secret when required marks reauthorization needed.
    let mut missing_secret = TokenManager::new(
        reg.clone(),
        Arc::new(MemorySecrets::default()),
        "missing".into(),
    )
    .unwrap();
    missing_secret
        .restore(TokenSet {
            access_token: SecretValue::new(String::new()),
            refresh_token: Some(SecretValue::new("refresh".into())),
            expires_at: 0,
            target: None,
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    assert!(missing_secret.needs_reauthorization());

    // Loading a grant from SecretStore without client_secret during refresh_owned
    // also marks needs_reauthorization and returns ReauthenticationRequired.
    let missing_store = Arc::new(MemorySecrets::default());
    missing_store
        .set(
            "missing-on-disk",
            &TokenSet {
                access_token: SecretValue::new(String::new()),
                refresh_token: Some(SecretValue::new("refresh".into())),
                expires_at: 0,
                target: None,
                scopes: vec!["mail".into()],
                client_secret: None,
            }
            .encode_secret()
            .unwrap(),
        )
        .unwrap();
    let lazy_manager =
        Arc::new(TokenManager::new(reg, missing_store, "missing-on-disk".into()).unwrap());
    assert_eq!(
        lazy_manager.access_token(&NetRoute::default()).await.err(),
        Some(OAuthError::ReauthenticationRequired)
    );
    assert!(lazy_manager.needs_reauthorization());
}

#[tokio::test]
async fn google_scope_echo_and_device_flow_rejection_for_confidential_clients() {
    let (port, task) = server(
        r#"{"access_token":"g-access","refresh_token":"g-refresh","token_type":"Bearer","expires_in":3600,"scope":"https://mail.google.com/ https://www.googleapis.com/auth/userinfo.email openid"}"#,
    )
    .await;
    let mut reg = registration(port);
    reg.requires_client_secret = true;
    reg.scopes = vec![
        "openid".into(),
        "email".into(),
        "https://mail.google.com/".into(),
    ];
    let redirect = Url::parse("http://127.0.0.1:41234/callback").unwrap();
    let (session, auth_url) = OAuthSession::begin_with_secret(
        reg.clone(),
        Some(SecretValue::new("synthetic-scope-test".into())),
        redirect.as_str(),
        None,
    )
    .unwrap();
    let params: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
    let mut callback = redirect.clone();
    callback
        .query_pairs_mut()
        .extend_pairs([("code", "code-1"), ("state", params["state"].as_str())]);
    let signed = session
        .complete(&callback, &NetRoute::default(), &Identity, None)
        .await
        .unwrap();
    let auth = signed.authorization().unwrap();
    let mut manager = TokenManager::new(
        reg.clone(),
        Arc::new(crate::secrets::test_support::MemorySecrets::default()),
        "google-scopes".into(),
    )
    .unwrap();
    manager.restore(auth.tokens).unwrap();
    task.await.unwrap();

    // Missing required resource scope https://mail.google.com/ is rejected.
    let (missing_port, missing_task) = server(
        r#"{"access_token":"g-access","refresh_token":"g-refresh","token_type":"Bearer","expires_in":3600,"scope":"https://www.googleapis.com/auth/userinfo.email openid"}"#,
    )
    .await;
    let mut missing_reg = reg.clone();
    missing_reg.token_endpoint =
        Url::parse(&format!("http://127.0.0.1:{missing_port}/token")).unwrap();
    let (session, auth_url) = OAuthSession::begin_with_secret(
        missing_reg,
        Some(SecretValue::new("synthetic-scope-test".into())),
        redirect.as_str(),
        None,
    )
    .unwrap();
    let params: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
    let mut callback = redirect;
    callback
        .query_pairs_mut()
        .extend_pairs([("code", "code-2"), ("state", params["state"].as_str())]);
    assert_eq!(
        session
            .complete(&callback, &NetRoute::default(), &Identity, None)
            .await
            .err(),
        Some(OAuthError::InvalidResponse)
    );
    missing_task.await.unwrap();

    // DeviceCodeSession rejects registrations requiring client_secret.
    let mut device_reg = reg;
    device_reg.device_authorization_endpoint =
        Some(Url::parse(&format!("http://127.0.0.1:{port}/device")).unwrap());
    assert_eq!(
        DeviceCodeSession::begin(device_reg, &NetRoute::default())
            .await
            .err(),
        Some(OAuthError::UnsupportedProvider)
    );
}

#[test]
fn mobile_redirect_uri_validation_accepts_custom_scheme_and_rejects_unsafe_forms() {
    let mut valid = registration(1);
    valid.mobile_redirect_uri = Some("mailx://oauth/callback".into());
    valid.validate().unwrap();

    for bad in [
        "",
        "http://127.0.0.1/callback",
        "https://example.com/callback",
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,hi",
        "mailx://user@oauth/callback",
        "mailx://oauth/callback?foo=bar",
        "mailx://oauth/callback#frag",
        "mailx://oauth/callback\n",
        "mailx://",
        "not a url",
    ] {
        let mut reg = registration(1);
        reg.mobile_redirect_uri = Some(bad.into());
        assert_eq!(
            reg.validate().err(),
            Some(OAuthError::InvalidRegistration),
            "expected InvalidRegistration for {bad:?}"
        );
    }
}

#[tokio::test]
async fn mobile_custom_scheme_session_completes_and_enforces_exact_target() {
    let (port, task) = server(
        r#"{"access_token":"m-access","refresh_token":"m-refresh","token_type":"Bearer","expires_in":3600,"scope":"mail"}"#,
    )
    .await;
    let mut reg = registration(port);
    reg.mobile_redirect_uri = Some("mailx://oauth/callback".into());

    let (session, auth_url) = OAuthSession::begin_mobile(reg.clone(), None).unwrap();
    let params: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
    assert_eq!(params["redirect_uri"], "mailx://oauth/callback");
    assert_eq!(params["code_challenge_method"], "S256");

    let callback = Url::parse(&format!(
        "mailx://oauth/callback?code=m-code&state={}&session_state=abc",
        params["state"]
    ))
    .unwrap();
    let signed = session
        .complete(&callback, &NetRoute::default(), &Identity, None)
        .await
        .unwrap();
    let auth = signed.authorization().unwrap();
    assert_eq!(auth.tokens.access_token.expose_secret(), "m-access");
    let body = task.await.unwrap();
    assert!(body.contains("redirect_uri=mailx%3A%2F%2Foauth%2Fcallback"));

    for bad_callback in [
        "other://oauth/callback?code=c&state=STATE",
        "mailx://evil/callback?code=c&state=STATE",
        "mailx://oauth/other?code=c&state=STATE",
        "mailx://oauth/callback?code=c&state=STATE#access_token=injected",
    ] {
        let (session, auth_url) = OAuthSession::begin_mobile(reg.clone(), None).unwrap();
        let params: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
        let url = Url::parse(&bad_callback.replace("STATE", &params["state"])).unwrap();
        assert_eq!(
            session
                .complete(&url, &NetRoute::default(), &Identity, None)
                .await
                .err(),
            Some(OAuthError::InvalidCallback),
            "expected InvalidCallback for {bad_callback}"
        );
    }

    // Registrations without mobile_redirect_uri return UnsupportedProvider.
    let mut no_mobile = reg;
    no_mobile.mobile_redirect_uri = None;
    assert_eq!(
        OAuthSession::begin_mobile(no_mobile, None).err(),
        Some(OAuthError::UnsupportedProvider)
    );
}

#[test]
fn granted_scopes_normalizes_single_resource_short_names_and_rejects_cross_origin() {
    let required_graph = vec![
        "offline_access".to_owned(),
        "https://graph.microsoft.com/Mail.ReadWrite".to_owned(),
        "https://graph.microsoft.com/Mail.Send".to_owned(),
    ];
    // Microsoft Graph commonly echoes relative short names like `Mail.ReadWrite Mail.Send`.
    let granted = transport::granted_scopes(
        Some(vec!["Mail.ReadWrite".to_owned(), "Mail.Send".to_owned()]),
        &required_graph,
    )
    .expect("relative short names should match single-resource URI scopes");
    assert!(
        granted
            .iter()
            .any(|s| s == "https://graph.microsoft.com/Mail.ReadWrite")
    );
    assert!(
        granted
            .iter()
            .any(|s| s == "https://graph.microsoft.com/Mail.Send")
    );

    // Case-insensitive relative short names and outlook.office365.com alias match outlook.office.com scopes.
    let required_imap = vec![
        "offline_access".to_owned(),
        "https://outlook.office.com/IMAP.AccessAsUser.All".to_owned(),
    ];
    assert!(
        transport::granted_scopes(
            Some(vec!["imap.accessasuser.all".to_owned()]),
            &required_imap
        )
        .is_ok()
    );
    assert!(
        transport::granted_scopes(
            Some(vec![
                "https://outlook.office365.com/IMAP.AccessAsUser.All".to_owned()
            ]),
            &required_imap
        )
        .is_ok()
    );
    // Look-alike host prefix must still be rejected.
    assert_eq!(
        transport::granted_scopes(
            Some(vec![
                "https://outlook.office365.com.evil.example/IMAP.AccessAsUser.All".to_owned()
            ]),
            &required_imap
        ),
        Err(OAuthError::InvalidResponse)
    );

    // Cross-origin full URI is NEVER normalized to match a different resource origin.
    assert_eq!(
        transport::granted_scopes(
            Some(vec![
                "https://evil.example/Mail.ReadWrite".to_owned(),
                "https://evil.example/Mail.Send".to_owned(),
            ]),
            &required_graph,
        ),
        Err(OAuthError::InvalidResponse)
    );

    // Mixed-resource required scopes refuse relative short-name normalization (ambiguous origin).
    let mixed = vec![
        "https://graph.microsoft.com/Mail.Read".to_owned(),
        "https://outlook.office.com/SMTP.Send".to_owned(),
    ];
    assert_eq!(
        transport::granted_scopes(
            Some(vec!["Mail.Read".to_owned(), "SMTP.Send".to_owned()]),
            &mixed,
        ),
        Err(OAuthError::InvalidResponse)
    );

    // 21Vianet China Cloud prefixes normalize short relative echoes and reject global cross-cloud echoes.
    let required_cn_graph = vec![
        "offline_access".to_owned(),
        "https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite".to_owned(),
        "https://microsoftgraph.chinacloudapi.cn/Mail.Send".to_owned(),
    ];
    let normalized_cn_graph = transport::granted_scopes(
        Some(vec!["Mail.ReadWrite".to_owned(), "Mail.Send".to_owned()]),
        &required_cn_graph,
    )
    .unwrap();
    assert!(
        normalized_cn_graph
            .contains(&"https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite".to_owned())
    );
    assert_eq!(
        transport::granted_scopes(
            Some(vec![
                "https://graph.microsoft.com/Mail.ReadWrite".to_owned(),
                "https://graph.microsoft.com/Mail.Send".to_owned(),
            ]),
            &required_cn_graph,
        ),
        Err(OAuthError::InvalidResponse)
    );

    let required_cn_imap = vec![
        "offline_access".to_owned(),
        "https://partner.outlook.cn/IMAP.AccessAsUser.All".to_owned(),
        "https://partner.outlook.cn/SMTP.Send".to_owned(),
    ];
    assert!(
        transport::granted_scopes(
            Some(vec![
                "IMAP.AccessAsUser.All".to_owned(),
                "SMTP.Send".to_owned()
            ]),
            &required_cn_imap,
        )
        .is_ok()
    );
    assert_eq!(
        transport::granted_scopes(
            Some(vec![
                "https://outlook.office.com/IMAP.AccessAsUser.All".to_owned(),
                "https://outlook.office.com/SMTP.Send".to_owned(),
            ]),
            &required_cn_imap,
        ),
        Err(OAuthError::InvalidResponse)
    );
}

#[tokio::test]
async fn refresh_probe_extracts_aadsts_codes_and_never_retains_error_description() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sentinel = "SENSITIVE_UPN_alice@contoso.com_TRACE_999";
    let body = format!(
        r#"{{"error":"invalid_grant","error_description":"AADSTS65001: {sentinel}","error_codes":[65001,70000],"suberror":"consent_required"}}"#
    );
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = stream.read(&mut buf).await.unwrap();
        let resp = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).await.unwrap();
    });

    let endpoint = Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap();
    let err = transport::refresh_probe(
        &NetRoute::default(),
        &endpoint,
        "grant_type=refresh_token&refresh_token=rt-1".to_owned(),
    )
    .await
    .unwrap_err();
    task.await.unwrap();

    let debug_text = format!("{err:?}");
    assert!(
        !debug_text.contains(sentinel),
        "error_description must never be retained: {debug_text}"
    );
    match err {
        transport::ProbeEndpointError::OAuthRejected {
            error,
            error_codes,
            suberror,
        } => {
            assert_eq!(error, "invalid_grant");
            assert_eq!(error_codes, vec![65001, 70000]);
            assert_eq!(suberror.as_deref(), Some("consent_required"));
        }
        other => panic!("expected OAuthRejected, got {other:?}"),
    }
}

#[tokio::test]
async fn confidential_device_code_session_sends_client_secret_preserves_secret_and_refreshes() {
    let client_id = "11111111-2222-3333-4444-555555555555";
    let tenant_id = "11111111-1111-1111-1111-111111111111";
    let object_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let secret_value = "cn-device-secret-1";

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = Url::parse(&format!("http://127.0.0.1:{port}/v1.0")).unwrap();
    let device_url = Url::parse(&format!("http://127.0.0.1:{port}/devicecode")).unwrap();
    let token_url = Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap();

    let mut sec_reg = crate::providers::microsoft::china_byo_graph_registration(
        client_id,
        Some("contoso.partner.onmschina.cn"),
        true,
    )
    .unwrap();
    sec_reg.device_authorization_endpoint = Some(device_url.clone());
    sec_reg.token_endpoint = token_url.clone();
    sec_reg.mail_policy = MailEndpointPolicy::Graph {
        graph_base_url: base_url.clone(),
    };

    let mut pub_reg = crate::providers::microsoft::china_byo_graph_registration(
        client_id,
        Some("contoso.partner.onmschina.cn"),
        false,
    )
    .unwrap();
    pub_reg.device_authorization_endpoint = Some(device_url);
    pub_reg.token_endpoint = token_url;
    pub_reg.mail_policy = MailEndpointPolicy::Graph {
        graph_base_url: base_url.clone(),
    };

    // 1. Early validation: `sec` without secret fails; `pub` with secret is rejected.
    assert!(matches!(
        DeviceCodeSession::begin_with_secret(sec_reg.clone(), None, &NetRoute::default()).await,
        Err(OAuthError::InvalidRegistration)
    ));
    assert!(matches!(
        DeviceCodeSession::begin_with_secret(
            pub_reg.clone(),
            Some(SecretValue::new("unexpected".into())),
            &NetRoute::default(),
        )
        .await,
        Err(OAuthError::InvalidRegistration)
    ));

    let id_token = id_token::fixture_token(serde_json::json!({
        "iss": format!("https://login.partner.microsoftonline.cn/{tenant_id}/v2.0"),
        "sub": "pairwise-cn-dc",
        "aud": client_id,
        "exp": now() + 3600,
        "tid": tenant_id,
        "oid": object_id,
        "email": "lin@contoso.partner.onmschina.cn"
    }));
    let scope_str = sec_reg.scopes.join(" ");
    let device_ok = serde_json::json!({
        "device_code": "dc-cn-1",
        "user_code": "CNDC-1234",
        "verification_uri": format!("http://127.0.0.1:{port}/link"),
        "expires_in": 300,
        "interval": 2
    })
    .to_string();
    let token_ok = serde_json::json!({
        "access_token": "cn-access-1",
        "refresh_token": "cn-refresh-1",
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": scope_str,
        "id_token": id_token.expose_secret(),
    })
    .to_string();
    let refresh_ok = serde_json::json!({
        "access_token": "cn-access-refreshed",
        "refresh_token": "cn-refresh-2",
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": scope_str,
    })
    .to_string();
    let me_ok = r#"{"mail":"lin@contoso.partner.onmschina.cn","userPrincipalName":"lin@contoso.partner.onmschina.cn"}"#.to_owned();
    let inbox_ok = r#"{"id":"inbox-cn-1"}"#.to_owned();

    let server = tokio::spawn(async move {
        let mut seen = Vec::new();
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut bytes = Vec::new();
            let mut chunk = [0u8; 2048];
            let (method, path, body) = loop {
                let n = stream.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break (String::new(), String::new(), String::new());
                }
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_string();
                    let first = head.lines().next().unwrap_or("");
                    let mut parts = first.split(' ');
                    let method = parts.next().unwrap_or("").to_owned();
                    let path = parts.next().unwrap_or("").to_owned();
                    let len: usize = head
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .unwrap_or("0")
                        .trim()
                        .parse()
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + len {
                        let body =
                            String::from_utf8(bytes[end + 4..end + 4 + len].to_vec()).unwrap();
                        break (method, path, body);
                    }
                }
            };
            if method.is_empty() {
                continue;
            }
            let (status, resp_body) = match (method.as_str(), path.as_str()) {
                ("POST", "/devicecode") => {
                    seen.push((path, body));
                    ("200 OK", device_ok.clone())
                }
                ("POST", "/token") => {
                    let token_calls = seen.iter().filter(|(p, _)| p == "/token").count();
                    let is_refresh = body.contains("grant_type=refresh_token");
                    seen.push((path, body));
                    if is_refresh {
                        ("200 OK", refresh_ok.clone())
                    } else if token_calls == 1 {
                        // Pending poll for confidential client (`pub` poll is index 0).
                        (
                            "400 Bad Request",
                            r#"{"error":"authorization_pending"}"#.into(),
                        )
                    } else {
                        ("200 OK", token_ok.clone())
                    }
                }
                ("GET", p) if p.starts_with("/v1.0/me?") => ("200 OK", me_ok.clone()),
                ("GET", p) if p.starts_with("/v1.0/me/mailFolders/inbox") => {
                    ("200 OK", inbox_ok.clone())
                }
                _ => ("404 Not Found", "{}".into()),
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                resp_body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            if seen
                .iter()
                .any(|(_, b)| b.contains("grant_type=refresh_token"))
            {
                break;
            }
        }
        seen
    });

    let verifier = crate::providers::microsoft::MicrosoftGraphVerifier {
        graph_base_url: base_url,
        cloud: crate::MicrosoftCloud::China21Vianet,
    };

    // 2. Public client device-code flow omits `client_secret` and stores None.
    let (pub_session, _) =
        DeviceCodeSession::begin_with_secret(pub_reg, None, &NetRoute::default())
            .await
            .unwrap();
    let pub_auth = pub_session
        .poll_complete(
            &NetRoute::default(),
            &verifier,
            Some("lin@contoso.partner.onmschina.cn"),
        )
        .await
        .unwrap()
        .authorization()
        .unwrap();
    assert!(pub_auth.tokens.client_secret.is_none());

    // 3. Confidential client device-code flow sends `client_secret` on polls, preserves it, and refreshes with it.
    let (sec_session, _) = DeviceCodeSession::begin_with_secret(
        sec_reg.clone(),
        Some(SecretValue::new(secret_value.into())),
        &NetRoute::default(),
    )
    .await
    .unwrap();
    let sec_auth = sec_session
        .poll_complete(
            &NetRoute::default(),
            &verifier,
            Some("lin@contoso.partner.onmschina.cn"),
        )
        .await
        .unwrap()
        .authorization()
        .unwrap();
    assert_eq!(
        sec_auth
            .tokens
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some(secret_value)
    );

    let store: Arc<dyn crate::secrets::SecretStore> =
        Arc::new(crate::secrets::test_support::MemorySecrets::default());
    let mut expired = sec_auth.tokens;
    expired.expires_at = 0;
    store
        .set("cn-dc-grant", &expired.encode_secret().unwrap())
        .unwrap();
    let manager = Arc::new(TokenManager::new(sec_reg, store, "cn-dc-grant".into()).unwrap());
    let refreshed = manager.access_token(&NetRoute::default()).await.unwrap();
    assert_eq!(refreshed.expose_secret(), "cn-access-refreshed");

    let seen = server.await.unwrap();
    // Request 0: pub /devicecode, Request 1: pub /token (no client_secret)
    assert_eq!(seen[0].0, "/devicecode");
    assert!(!seen[0].1.contains("client_secret="));
    assert_eq!(seen[1].0, "/token");
    assert!(!seen[1].1.contains("client_secret="));
    // Request 2: sec /devicecode (no client_secret)
    assert_eq!(seen[2].0, "/devicecode");
    assert!(!seen[2].1.contains("client_secret="));
    // Request 3: sec /token pending poll, Request 4: sec /token granted poll, Request 5: sec /token refresh
    for idx in [3, 4, 5] {
        assert_eq!(seen[idx].0, "/token", "request {idx}");
        assert!(
            seen[idx]
                .1
                .contains(&format!("client_secret={secret_value}")),
            "request {idx} missing client_secret: {}",
            seen[idx].1
        );
    }
}
