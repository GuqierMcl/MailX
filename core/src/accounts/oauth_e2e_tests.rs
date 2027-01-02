//! Fully local OAuth fixtures. No provider registration or token endpoint is
//! enabled outside cfg(test).
use super::*;
use crate::{
    auth::{
        CheckedIdentity, IdentityVerifier, MailEndpointPolicy, MailLoginPolicy, MailProtocolPolicy,
        OAuthError, ProviderRegistration, TokenManager, TokenSet, credential::ProtocolCredential,
    },
    net::{NetRoute, test_support::loopback_listener},
    secrets::{SecretStore, test_support::MemorySecrets},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use url::Url;

/// Learns the signed-in user from a fixture identity endpoint. The mail server
/// "opens" only the addresses in `accepts`, standing in for the reviewed server.
struct FixtureIdentity {
    port: u16,
    accepts: &'static [&'static str],
}
impl FixtureIdentity {
    fn new(port: u16) -> Self {
        Self {
            port,
            accepts: &["lin@example.com"],
        }
    }
}
impl IdentityVerifier for FixtureIdentity {
    fn check<'a>(
        &'a self,
        evidence: &'a crate::auth::IdentityEvidence<'a>,
        route: &'a NetRoute,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<CheckedIdentity, OAuthError>> + Send + 'a>,
    > {
        Box::pin(async move {
            let mut stream = crate::net::connect(route, "127.0.0.1", self.port)
                .await
                .map_err(|_| OAuthError::Network)?;
            stream.write_all(format!("GET /identity HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",evidence.access_token.expose_secret()).as_bytes()).await.map_err(|_|OAuthError::Network)?;
            let mut response = String::new();
            stream
                .read_to_string(&mut response)
                .await
                .map_err(|_| OAuthError::Network)?;
            let body = response
                .split_once("\r\n\r\n")
                .ok_or(OAuthError::InvalidResponse)?
                .1;
            let identity: serde_json::Value =
                serde_json::from_str(body).map_err(|_| OAuthError::InvalidResponse)?;
            Ok(CheckedIdentity {
                issuer: "https://issuer.fixture.invalid".into(),
                subject: identity["sub"]
                    .as_str()
                    .ok_or(OAuthError::InvalidResponse)?
                    .into(),
                mailbox_hint: identity["email"].as_str().map(Into::into),
            })
        })
    }
    fn prove_mailbox<'a>(
        &'a self,
        _: &'a NetRoute,
        bearer: &'a crate::secrets::SecretValue,
        mailbox: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), OAuthError>> + Send + 'a>>
    {
        Box::pin(async move {
            // The same grant that signed in is the one that is proven.
            assert_eq!(bearer.expose_secret(), "initial-access");
            if self
                .accepts
                .iter()
                .any(|accepted| accepted.eq_ignore_ascii_case(mailbox))
            {
                Ok(())
            } else {
                Err(OAuthError::MailboxRefused)
            }
        })
    }
}
async fn oauth_server(rotating: bool) -> (u16, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let exchanges = Arc::new(AtomicUsize::new(0));
    let count = exchanges.clone();
    let task = tokio::spawn(async move {
        // Code exchange, identity lookup, then one refresh per plan use: the
        // access token is memory-only, so the first use after creation and
        // after a restart both refresh.
        for _ in 0..4 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut head = String::new();
            let mut line = String::new();
            let mut len = 0;
            loop {
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                    len = value.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0; len];
            stream.read_exact(&mut body).await.unwrap();
            let response = if head.starts_with("GET /identity ") {
                assert!(head.contains("Authorization: Bearer initial-access"));
                r#"{"sub":"verified-subject","email":"lin@example.com"}"#.to_owned()
            } else {
                assert!(head.starts_with("POST /token "));
                let n = count.fetch_add(1, Ordering::SeqCst);
                let body = String::from_utf8(body).unwrap();
                assert!(body.contains("resource=urn%3Amail"));
                if n == 0 {
                    assert!(body.contains("code_verifier="));
                    assert!(body.contains("code=fixture-code"));
                    r#"{"access_token":"initial-access","refresh_token":"stable-refresh","token_type":"Bearer","expires_in":3600,"scope":"mail"}"#.to_owned()
                } else {
                    let previous = if rotating && n == 2 {
                        "rotated-refresh-1"
                    } else {
                        "stable-refresh"
                    };
                    assert!(body.contains(&format!("refresh_token={previous}")));
                    format!(
                        r#"{{"access_token":"refreshed-access-{n}","refresh_token":"{}","token_type":"Bearer","expires_in":3600,"scope":"mail"}}"#,
                        if rotating {
                            format!("rotated-refresh-{n}")
                        } else {
                            "stable-refresh".to_owned()
                        }
                    )
                }
            };
            stream.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).as_bytes()).await.unwrap();
        }
    });
    (port, exchanges, task)
}
async fn protocol_servers(
    tls: Arc<rustls::ServerConfig>,
) -> (
    u16,
    u16,
    tokio::task::JoinHandle<()>,
    tokio::task::JoinHandle<()>,
) {
    let imap = loopback_listener().await;
    let smtp = loopback_listener().await;
    let ip = imap.local_addr().unwrap().port();
    let sp = smtp.local_addr().unwrap().port();
    let itls = tls.clone();
    let imap_task = tokio::spawn(async move {
        for token in ["refreshed-access-1", "refreshed-access-2"] {
            let (stream, _) = imap.accept().await.unwrap();
            let stream = tokio_rustls::TlsAcceptor::from(itls.clone())
                .accept(stream)
                .await
                .unwrap();
            let mut stream = BufReader::new(stream);
            stream
                .get_mut()
                .write_all(b"* OK fixture ready\r\n")
                .await
                .unwrap();
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap().to_owned();
            assert!(line.contains("AUTHENTICATE XOAUTH2"));
            stream.get_mut().write_all(b"+ \r\n").await.unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(
                STANDARD.decode(line.trim()).unwrap(),
                format!("user=lin\x01auth=Bearer {token}\x01\x01").as_bytes()
            );
            stream
                .get_mut()
                .write_all(format!("{tag} OK authenticated\r\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap();
            assert!(line.contains("CAPABILITY"));
            stream
                .get_mut()
                .write_all(
                    format!("* CAPABILITY IMAP4rev1 AUTH=XOAUTH2\r\n{tag} OK capability\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let smtp_task = tokio::spawn(async move {
        for token in ["refreshed-access-1", "refreshed-access-2"] {
            let (stream, _) = smtp.accept().await.unwrap();
            let stream = tokio_rustls::TlsAcceptor::from(tls.clone())
                .accept(stream)
                .await
                .unwrap();
            let mut stream = BufReader::new(stream);
            stream
                .get_mut()
                .write_all(b"220 fixture SMTP\r\n")
                .await
                .unwrap();
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("EHLO "));
            stream
                .get_mut()
                .write_all(b"250-fixture\r\n250 AUTH XOAUTH2\r\n")
                .await
                .unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("AUTH XOAUTH2 "));
            let encoded = line.trim().strip_prefix("AUTH XOAUTH2 ").unwrap();
            assert_eq!(
                STANDARD.decode(encoded).unwrap(),
                format!("user=lin\x01auth=Bearer {token}\x01\x01").as_bytes()
            );
            stream
                .get_mut()
                .write_all(b"235 authenticated\r\n")
                .await
                .unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(line, "QUIT\r\n");
            stream.get_mut().write_all(b"221 bye\r\n").await.unwrap();
        }
    });
    (ip, sp, imap_task, smtp_task)
}
async fn authenticate_plans(
    service: &AccountService,
    id: &str,
    tls: &crate::net::test_support::TestTls,
) {
    let plan = service.sync_plan(id).unwrap();
    let _session = crate::imap::test_network_session(&plan.route, &plan.login, tls.client.clone())
        .await
        .unwrap();
    let smtp = service.smtp_plan(id).unwrap();
    crate::smtp::verify_connection(
        &smtp.route,
        &smtp.login,
        &crate::smtp::Timeouts::for_tests(Duration::from_secs(3)),
        &crate::smtp::TlsSource::Test(tls.client.clone()),
    )
    .await
    .unwrap();
}
async fn lifecycle(rotating: bool) {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let (ip, sp, imap_task, smtp_task) = protocol_servers(tls.server.clone()).await;
    let (port, count, oauth_task) = oauth_server(rotating).await;
    let registration = ProviderRegistration {
        id: if rotating {
            "fixture-rotating"
        } else {
            "fixture-stable"
        }
        .into(),
        client_id: "public-client".into(),
        registration_id: uuid::Uuid::new_v4().to_string(),
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: "localhost".into(),
                port: ip,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
            smtp: MailProtocolPolicy {
                host: "localhost".into(),
                port: sp,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
        },
        authorization_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/authorize")).unwrap(),
        token_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap(),
        device_authorization_endpoint: None,
        scopes: vec!["mail".into()],
        resource: Some("urn:mail".into()),
        allowed_targets: vec![],
        redirect_path: "/callback".into(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![],
        login_hint: false,
        requires_client_secret: false,
        omit_refresh_scope: false,
    };
    let coordinator = oauth_sessions::SessionCoordinator::default();
    let start = coordinator
        .begin(
            registration.clone(),
            Arc::new(FixtureIdentity::new(port)),
            NetRoute::default(),
            RouteInput::Direct,
        )
        .await
        .unwrap();
    let authorization = Url::parse(&start.authorization_url).unwrap();
    let params: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    assert_eq!(params["resource"], "urn:mail");
    let mut callback = Url::parse(&params["redirect_uri"]).unwrap();
    callback.query_pairs_mut().extend_pairs([
        ("state", params["state"].as_str()),
        ("code", "fixture-code"),
    ]);
    let mut browser = tokio::net::TcpStream::connect(("127.0.0.1", callback.port().unwrap()))
        .await
        .unwrap();
    browser
        .write_all(
            format!(
                "GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                callback.path(),
                callback.query().unwrap(),
                callback.port().unwrap()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    // No address was asked for: it comes from the sign-in and is proven.
    assert_eq!(
        coordinator.finish(&start.session_id).await.unwrap(),
        oauth_sessions::SignInState::Verified("lin@example.com".into())
    );
    // The browser result is read once; the signed-in session is kept for the
    // longer time the user needs to name the account.
    assert!(coordinator.finish(&start.session_id).await.is_err());
    let remaining = coordinator.remaining(&start.session_id).unwrap();
    assert!(remaining > Duration::from_secs(600) && remaining <= Duration::from_secs(900));
    let target = coordinator.begin_create(&start.session_id).unwrap();
    let request = super::oauth::create_request(
        &target.registration,
        &target.authorization.binding.mailbox,
        target.route,
        uuid::Uuid::new_v4().to_string(),
        serde_json::from_value(serde_json::json!({"displayName":"Work","color":null})).unwrap(),
    );
    let directory = tempfile::TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(directory.path(), secrets.clone()).unwrap();
    let account = service
        .create_oauth(request, target.authorization, target.registration)
        .unwrap();
    coordinator.created(&start.session_id);
    // Consumed once: neither a second account nor the tokens survive.
    assert!(coordinator.begin_create(&start.session_id).is_err());
    assert_eq!(coordinator.session_count(), 0);
    assert_eq!(account.email_address, "lin@example.com");
    authenticate_plans(&service, &account.id, &tls).await;
    let snapshot = service.storage.load(&account.id).unwrap();
    let key = snapshot.profiles[0].secret_ref.clone();
    drop(service);
    // Only the refresh token and its target are stored, never the access token.
    let stored = secrets.get(&key).unwrap().unwrap();
    assert!(!stored.expose_secret().contains("access"));
    let mut reopened = AccountService::open(directory.path(), secrets.clone()).unwrap();
    reopened.trust_test_oauth_policy(&registration);
    authenticate_plans(&reopened, &account.id, &tls).await;
    let saved = TokenSet::decode_secret(&secrets.get(&key).unwrap().unwrap()).unwrap();
    assert_eq!(
        saved.refresh_token.unwrap().expose_secret(),
        if rotating {
            "rotated-refresh-2"
        } else {
            "stable-refresh"
        }
    );
    assert_eq!(count.load(Ordering::SeqCst), 3);
    oauth_task.await.unwrap();
    imap_task.await.unwrap();
    smtp_task.await.unwrap();
}
#[tokio::test]
async fn stable_refresh_fixture_full_lifecycle() {
    lifecycle(false).await;
}
#[tokio::test]
async fn rotating_refresh_fixture_full_lifecycle() {
    lifecycle(true).await;
}

fn pending_fixture(port: u16) -> ProviderRegistration {
    ProviderRegistration {
        id: "negative-fixture".into(),
        client_id: "fixture-client".into(),
        registration_id: "fixture-registration".into(),
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: "imap.example.com".into(),
                port: 993,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
            smtp: MailProtocolPolicy {
                host: "smtp.example.com".into(),
                port: 465,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
        },
        authorization_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/authorize")).unwrap(),
        token_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap(),
        device_authorization_endpoint: None,
        scopes: vec!["mail".into()],
        resource: Some("urn:mail".into()),
        allowed_targets: vec![],
        redirect_path: "/callback".into(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![],
        login_hint: false,
        requires_client_secret: false,
        omit_refresh_scope: false,
    }
}
#[tokio::test]
async fn cancelled_authorization_closes_listener_and_cannot_be_consumed() {
    let registration = pending_fixture(9);
    let coordinator = oauth_sessions::SessionCoordinator::default();
    let start = coordinator
        .begin(
            registration,
            Arc::new(FixtureIdentity::new(9)),
            NetRoute::default(),
            RouteInput::Direct,
        )
        .await
        .unwrap();
    let authorization = Url::parse(&start.authorization_url).unwrap();
    let redirect = Url::parse(
        &authorization
            .query_pairs()
            .find(|(k, _)| k == "redirect_uri")
            .unwrap()
            .1,
    )
    .unwrap();
    coordinator.cancel(&start.session_id).unwrap();
    assert!(coordinator.finish(&start.session_id).await.is_err());
    tokio::task::yield_now().await;
    assert!(
        tokio::net::TcpListener::bind(("127.0.0.1", redirect.port().unwrap()))
            .await
            .is_ok()
    );
}

/// Sends the browser's callback to the session's loopback listener.
async fn return_from_browser(start: &oauth_sessions::OAuthAuthorizationStart) {
    let authorization = Url::parse(&start.authorization_url).unwrap();
    let params: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    let redirect = Url::parse(&params["redirect_uri"]).unwrap();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", redirect.port().unwrap()))
        .await
        .unwrap();
    stream
        .write_all(
            format!(
                "GET {}?state={}&code=fixture-code HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
                redirect.path(),
                params["state"],
                redirect.port().unwrap()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
}
#[tokio::test]
async fn a_refused_sign_in_address_leaves_the_mailbox_to_the_user_and_nothing_is_created() {
    // The fixture identity says `lin@example.com`; make the server refuse it.
    let (port, count, server) = oauth_server(false).await;
    let coordinator = oauth_sessions::SessionCoordinator::default();
    let start = coordinator
        .begin(
            pending_fixture(port),
            Arc::new(FixtureIdentity {
                port,
                accepts: &["real@example.com"],
            }),
            NetRoute::default(),
            RouteInput::Direct,
        )
        .await
        .unwrap();
    return_from_browser(&start).await;
    assert_eq!(
        coordinator.finish(&start.session_id).await.unwrap(),
        oauth_sessions::SignInState::NeedsMailbox(Some("lin@example.com".into()))
    );
    // Until the mail server accepts an address there is no account to create,
    // and asking does not hand out the tokens.
    assert!(matches!(
        coordinator.begin_create(&start.session_id),
        Err(OAuthError::MailboxRefused)
    ));
    // A wrong address is refused, with no second browser trip (the token
    // endpoint was contacted exactly once, for the code exchange).
    assert!(matches!(
        coordinator
            .confirm_mailbox(&start.session_id, "nobody@example.com")
            .await,
        Err(OAuthError::MailboxRefused)
    ));
    assert!(matches!(
        coordinator.begin_create(&start.session_id),
        Err(OAuthError::MailboxRefused)
    ));
    // The accepted address is trusted only now, and then creation is possible.
    assert_eq!(
        coordinator
            .confirm_mailbox(&start.session_id, "real@example.com")
            .await
            .unwrap(),
        oauth_sessions::SignInState::Verified("real@example.com".into())
    );
    let target = coordinator.begin_create(&start.session_id).unwrap();
    assert_eq!(target.authorization.binding.mailbox, "real@example.com");
    // A second creation cannot start while one is running, but a failed one can
    // be retried with the same session.
    assert!(coordinator.begin_create(&start.session_id).is_err());
    coordinator.create_failed(&start.session_id);
    assert!(coordinator.begin_create(&start.session_id).is_ok());
    coordinator.created(&start.session_id);
    assert!(coordinator.begin_create(&start.session_id).is_err());
    // Exchange, then identity: no further token requests were made.
    assert_eq!(count.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn typed_addresses_are_limited_and_the_session_ends_with_the_last_try() {
    let (port, _count, server) = oauth_server(false).await;
    let coordinator = oauth_sessions::SessionCoordinator::default();
    let start = coordinator
        .begin(
            pending_fixture(port),
            Arc::new(FixtureIdentity {
                port,
                accepts: &["real@example.com"],
            }),
            NetRoute::default(),
            RouteInput::Direct,
        )
        .await
        .unwrap();
    return_from_browser(&start).await;
    coordinator.finish(&start.session_id).await.unwrap();
    for attempt in 1..=oauth_sessions::MAX_MAILBOX_ATTEMPTS {
        assert!(
            matches!(
                coordinator
                    .confirm_mailbox(&start.session_id, "nobody@example.com")
                    .await,
                Err(OAuthError::MailboxRefused)
            ),
            "attempt {attempt}"
        );
    }
    // Out of tries: the tokens are gone and the user has to sign in again, so
    // even the right address no longer works.
    assert!(matches!(
        coordinator
            .confirm_mailbox(&start.session_id, "real@example.com")
            .await,
        Err(OAuthError::ExpiredSession)
    ));
    assert_eq!(coordinator.session_count(), 0);
    server.abort();
}

#[tokio::test]
async fn a_signed_in_session_is_dropped_when_its_time_is_up_and_cancel_drops_its_tokens() {
    for cancel in [false, true] {
        let (port, _count, server) = oauth_server(false).await;
        let coordinator = oauth_sessions::SessionCoordinator::default();
        let start = coordinator
            .begin(
                pending_fixture(port),
                Arc::new(FixtureIdentity::new(port)),
                NetRoute::default(),
                RouteInput::Direct,
            )
            .await
            .unwrap();
        // While waiting for the browser the limit is the short one.
        assert!(coordinator.remaining(&start.session_id).unwrap() <= Duration::from_secs(300));
        return_from_browser(&start).await;
        assert!(matches!(
            coordinator.finish(&start.session_id).await,
            Ok(oauth_sessions::SignInState::Verified(_))
        ));
        if cancel {
            coordinator.cancel(&start.session_id).unwrap();
        } else {
            coordinator.expire_now(&start.session_id);
        }
        assert!(coordinator.begin_create(&start.session_id).is_err());
        assert!(
            coordinator
                .confirm_mailbox(&start.session_id, "lin@example.com")
                .await
                .is_err()
        );
        assert_eq!(coordinator.session_count(), 0);
        server.abort();
    }
}

#[tokio::test]
async fn a_reauthorization_accepts_only_the_accounts_own_address() {
    // The account is lin@example.com. The mail server either opens it with the
    // new sign-in or does not; no other address can be offered instead.
    for (accepts, opens) in [
        (&["lin@example.com"][..], true),
        (&["other@example.com"][..], false),
    ] {
        let (port, _count, server) = oauth_server(false).await;
        let registration = pending_fixture(port);
        let mut config = sync_plan::tests::config(serde_json::json!({"kind":"direct"}));
        config["authentication"] = serde_json::json!({"kind":"oauth2","configuration":{"providerId":registration.id,"issuer":"","clientRegistrationId":registration.registration_id,"authorizationSubject":null,"targetMailboxResource":"urn:mail"}});
        let mut request: CreateAccountRequest = serde_json::from_value(
            serde_json::json!({"requestId":uuid::Uuid::new_v4().to_string(),"config":config}),
        )
        .unwrap();
        let (imap, smtp) = registration.mail_connections("lin@example.com");
        request.config.connection = crate::MailConnection::ImapSmtp { imap, smtp };
        let coordinator = oauth_sessions::SessionCoordinator::default();
        let start = coordinator
            .begin_reauthorization(
                registration,
                Arc::new(FixtureIdentity { port, accepts }),
                NetRoute::default(),
                request,
                uuid::Uuid::new_v4().to_string(),
                3,
            )
            .await
            .unwrap();
        return_from_browser(&start).await;
        // The new-account calls do not apply to a reauthorization session.
        assert!(
            coordinator
                .confirm_mailbox(&start.session_id, "lin@example.com")
                .await
                .is_err()
        );
        let finished = coordinator.finish_reauthorization(&start.session_id).await;
        if opens {
            let completed = finished.unwrap();
            assert_eq!(completed.authorization.binding.mailbox, "lin@example.com");
            assert_eq!(completed.expected_revision, 3);
            // Consumed once.
            assert!(
                coordinator
                    .finish_reauthorization(&start.session_id)
                    .await
                    .is_err()
            );
        } else {
            assert!(matches!(finished, Err(OAuthError::MailboxRefused)));
        }
        assert_eq!(coordinator.session_count(), 0);
        server.abort();
    }
}

/// One refresh-token grant returning `access`; yields the request body.
pub(super) async fn refresh_server(access: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        let mut len = 0;
        loop {
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                len = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        stream.read_exact(&mut body).await.unwrap();
        // No `expires_in` and no `scope`: both are optional in RFC 6749 §5.1.
        let response = format!(r#"{{"access_token":"{access}","token_type":"Bearer"}}"#);
        stream.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).as_bytes()).await.unwrap();
        String::from_utf8(body).unwrap()
    });
    (port, task)
}

/// A grant whose cached access token is still fresh locally but has been
/// revoked by the provider.
fn revoked_manager(token_port: u16, imap: u16, smtp: u16) -> Arc<TokenManager> {
    let registration = ProviderRegistration {
        id: "revoked-fixture".into(),
        client_id: "public-client".into(),
        registration_id: "revoked-registration".into(),
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: "localhost".into(),
                port: imap,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
            smtp: MailProtocolPolicy {
                host: "localhost".into(),
                port: smtp,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
        },
        authorization_endpoint: Url::parse(&format!("http://127.0.0.1:{token_port}/authorize"))
            .unwrap(),
        token_endpoint: Url::parse(&format!("http://127.0.0.1:{token_port}/token")).unwrap(),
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
    };
    let mut manager = TokenManager::new(
        registration,
        Arc::new(MemorySecrets::default()),
        "revoked-grant".into(),
    )
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("revoked-access".into()),
            refresh_token: Some(SecretValue::new("still-valid-refresh".into())),
            expires_at: now + 3600,
            target: Some(crate::auth::TokenTarget::new(None, vec!["mail".into()])),
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    Arc::new(manager)
}

/// SMTP server that rejects every bearer except `accepted`.
async fn rejecting_smtp(
    tls: Arc<rustls::ServerConfig>,
    attempts: Vec<&'static str>,
    accepted: Option<&'static str>,
) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = loopback_listener().await;
    let port = listener.local_addr().unwrap().port();
    let task = tokio::spawn(async move {
        for token in attempts {
            let (stream, _) = listener.accept().await.unwrap();
            let stream = tokio_rustls::TlsAcceptor::from(tls.clone())
                .accept(stream)
                .await
                .unwrap();
            let mut stream = BufReader::new(stream);
            stream
                .get_mut()
                .write_all(b"220 fixture\r\n")
                .await
                .unwrap();
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            stream
                .get_mut()
                .write_all(b"250-fixture\r\n250 AUTH XOAUTH2\r\n")
                .await
                .unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            let encoded = line.trim().strip_prefix("AUTH XOAUTH2 ").unwrap();
            assert_eq!(
                STANDARD.decode(encoded).unwrap(),
                format!("user=lin\x01auth=Bearer {token}\x01\x01").as_bytes()
            );
            if Some(token) == accepted {
                stream.get_mut().write_all(b"235 ok\r\n").await.unwrap();
                line.clear();
                stream.read_line(&mut line).await.unwrap();
                assert_eq!(line, "QUIT\r\n");
                stream.get_mut().write_all(b"221 bye\r\n").await.unwrap();
            } else {
                stream
                    .get_mut()
                    .write_all(b"535 5.7.8 token revoked\r\n")
                    .await
                    .unwrap();
            }
        }
    });
    (port, task)
}

#[tokio::test]
async fn smtp_rejection_of_a_locally_fresh_token_refreshes_once_and_retries() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let (token_port, refresh) = refresh_server("replacement-access").await;
    let (smtp, server) = rejecting_smtp(
        tls.server.clone(),
        vec!["revoked-access", "replacement-access"],
        Some("replacement-access"),
    )
    .await;
    let manager = revoked_manager(token_port, 1, smtp);
    let login = crate::smtp::SmtpLogin {
        host: "localhost".into(),
        port: smtp,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager.clone()),
        trusted_certificate: None,
    };
    crate::smtp::verify_connection(
        &NetRoute::default(),
        &login,
        &crate::smtp::Timeouts::for_tests(Duration::from_secs(3)),
        &crate::smtp::TlsSource::Test(tls.client.clone()),
    )
    .await
    .unwrap();
    assert!(
        refresh
            .await
            .unwrap()
            .contains("refresh_token=still-valid-refresh")
    );
    server.await.unwrap();
    assert_eq!(
        manager.cached_token().unwrap().expose_secret(),
        "replacement-access"
    );
    assert!(!manager.needs_reauthorization());
}

#[tokio::test]
async fn smtp_rejection_of_a_refreshed_token_is_reported_without_looping() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let (token_port, refresh) = refresh_server("also-rejected").await;
    let (smtp, server) = rejecting_smtp(
        tls.server.clone(),
        vec!["revoked-access", "also-rejected"],
        None,
    )
    .await;
    let manager = revoked_manager(token_port, 1, smtp);
    let login = crate::smtp::SmtpLogin {
        host: "localhost".into(),
        port: smtp,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager),
        trusted_certificate: None,
    };
    let outcome = crate::smtp::verify_connection(
        &NetRoute::default(),
        &login,
        &crate::smtp::Timeouts::for_tests(Duration::from_secs(3)),
        &crate::smtp::TlsSource::Test(tls.client.clone()),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            &outcome,
            crate::smtp::SmtpOutcome::Permanent(failure)
                if failure.reason == crate::smtp::FailureReason::SignInRequired
        ),
        "{outcome:?}"
    );
    refresh.await.unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn imap_rejection_of_a_locally_fresh_token_refreshes_once_and_retries() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let (token_port, refresh) = refresh_server("replacement-access").await;
    let listener = loopback_listener().await;
    let imap = listener.local_addr().unwrap().port();
    let server_tls = tls.server.clone();
    let server = tokio::spawn(async move {
        for token in ["revoked-access", "replacement-access"] {
            let (stream, _) = listener.accept().await.unwrap();
            let stream = tokio_rustls::TlsAcceptor::from(server_tls.clone())
                .accept(stream)
                .await
                .unwrap();
            let mut stream = BufReader::new(stream);
            stream.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap().to_owned();
            assert!(line.contains("AUTHENTICATE XOAUTH2"));
            stream.get_mut().write_all(b"+ \r\n").await.unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(
                STANDARD.decode(line.trim()).unwrap(),
                format!("user=lin\x01auth=Bearer {token}\x01\x01").as_bytes()
            );
            if token == "revoked-access" {
                stream
                    .get_mut()
                    .write_all(format!("{tag} NO [AUTHENTICATIONFAILED] revoked\r\n").as_bytes())
                    .await
                    .unwrap();
                continue;
            }
            stream
                .get_mut()
                .write_all(format!("{tag} OK authenticated\r\n").as_bytes())
                .await
                .unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap();
            stream
                .get_mut()
                .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let manager = revoked_manager(token_port, imap, 1);
    let login = crate::imap::ImapLogin {
        host: "localhost".into(),
        port: imap,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager.clone()),
        trusted_certificate: None,
    };
    let _session =
        crate::imap::test_network_session(&NetRoute::default(), &login, tls.client.clone())
            .await
            .unwrap();
    assert!(
        refresh
            .await
            .unwrap()
            .contains("refresh_token=still-valid-refresh")
    );
    server.await.unwrap();
    assert_eq!(
        manager.cached_token().unwrap().expose_secret(),
        "replacement-access"
    );
}

/// A provider whose hook treats SMTP `535 5.7.139` and the IMAP code
/// `DISABLEDBYADMIN` as an administrator turning the protocol off.
struct PolicyProvider {
    registration: ProviderRegistration,
}
impl crate::auth::OAuthProvider for PolicyProvider {
    fn registration(&self) -> &ProviderRegistration {
        &self.registration
    }
    fn identity_verifier(&self) -> Arc<dyn IdentityVerifier> {
        Arc::new(FixtureIdentity::new(0))
    }
    fn classify_rejection(
        &self,
        rejection: &crate::auth::MailRejection<'_>,
    ) -> Option<crate::auth::RejectionKind> {
        use crate::auth::{MailProtocol, RejectionKind};
        let hit = match rejection.protocol {
            MailProtocol::Smtp => {
                rejection.smtp_code == Some(535) && rejection.enhanced_status == Some((5, 7, 139))
            }
            MailProtocol::Imap => rejection.imap_code == Some("DISABLEDBYADMIN"),
        };
        hit.then_some(RejectionKind::ProtocolDisabledByAdministrator)
    }
}
/// A grant with a locally fresh access token, wired to the policy provider.
fn policy_manager(token_port: u16) -> Arc<TokenManager> {
    let registration = ProviderRegistration {
        id: "policy-fixture".into(),
        client_id: "public-client".into(),
        registration_id: "policy-registration".into(),
        mail_policy: MailEndpointPolicy::ImapSmtp {
            imap: MailProtocolPolicy {
                host: "localhost".into(),
                port: 1,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
            smtp: MailProtocolPolicy {
                host: "localhost".into(),
                port: 1,
                tls: crate::TlsMode::Implicit,
                login: MailLoginPolicy::Fixed("lin".into()),
            },
        },
        authorization_endpoint: Url::parse(&format!("http://127.0.0.1:{token_port}/authorize"))
            .unwrap(),
        token_endpoint: Url::parse(&format!("http://127.0.0.1:{token_port}/token")).unwrap(),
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
    };
    let provider: &'static PolicyProvider = Box::leak(Box::new(PolicyProvider { registration }));
    let mut manager = TokenManager::new(
        provider.registration.clone(),
        Arc::new(MemorySecrets::default()),
        "policy-grant".into(),
    )
    .unwrap()
    .with_provider(Some(provider));
    manager
        .restore(TokenSet {
            access_token: SecretValue::new("fresh-access".into()),
            refresh_token: Some(SecretValue::new("still-valid-refresh".into())),
            expires_at: u64::MAX / 2,
            target: Some(crate::auth::TokenTarget::new(None, vec!["mail".into()])),
            scopes: vec!["mail".into()],
            client_secret: None,
        })
        .unwrap();
    Arc::new(manager)
}
#[tokio::test]
async fn smtp_policy_rejection_neither_refreshes_nor_marks_the_grant_for_reauthorization() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let listener = loopback_listener().await;
    let smtp = listener.local_addr().unwrap().port();
    let server_tls = tls.server.clone();
    let server = tokio::spawn(async move {
        // Exactly one connection: a retry would hang the test on accept.
        let (stream, _) = listener.accept().await.unwrap();
        let stream = tokio_rustls::TlsAcceptor::from(server_tls)
            .accept(stream)
            .await
            .unwrap();
        let mut stream = BufReader::new(stream);
        stream
            .get_mut()
            .write_all(b"220 fixture\r\n")
            .await
            .unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        stream
            .get_mut()
            .write_all(b"250-fixture\r\n250 AUTH XOAUTH2\r\n")
            .await
            .unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("AUTH XOAUTH2 "));
        stream
            .get_mut()
            .write_all(b"535 5.7.139 SECRET-SERVER-TEXT disabled by your organization\r\n")
            .await
            .unwrap();
        stream.get_mut().flush().await.unwrap();
        // Let the client read the reply before the connection is torn down.
        line.clear();
        let _ = stream.read_line(&mut line).await;
    });
    // The token endpoint is unreachable on purpose: a refresh attempt would fail
    // with a network error and be visible below.
    let manager = policy_manager(9);
    let login = crate::smtp::SmtpLogin {
        host: "localhost".into(),
        port: smtp,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager.clone()),
        trusted_certificate: None,
    };
    let outcome = crate::smtp::verify_connection(
        &NetRoute::default(),
        &login,
        &crate::smtp::Timeouts::for_tests(Duration::from_secs(3)),
        &crate::smtp::TlsSource::Test(tls.client.clone()),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            &outcome,
            crate::smtp::SmtpOutcome::Permanent(failure)
                if failure.reason == crate::smtp::FailureReason::ProviderPolicy
                    && failure.code == Some(535)
                    && failure.text.is_none()
        ),
        "{outcome:?}"
    );
    server.await.unwrap();
    assert!(!manager.needs_reauthorization());
    assert!(manager.is_valid());
    assert_eq!(
        manager.cached_token().unwrap().expose_secret(),
        "fresh-access"
    );
    // The same refusal from a server the hook does not recognize keeps the
    // existing behaviour (see the revoked-token tests above).
}
#[tokio::test]
async fn imap_policy_rejection_is_a_provider_policy_error_without_refresh() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let listener = loopback_listener().await;
    let imap = listener.local_addr().unwrap().port();
    let server_tls = tls.server.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let stream = tokio_rustls::TlsAcceptor::from(server_tls)
            .accept(stream)
            .await
            .unwrap();
        let mut stream = BufReader::new(stream);
        stream.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let tag = line.split_whitespace().next().unwrap().to_owned();
        stream.get_mut().write_all(b"+ \r\n").await.unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        stream
            .get_mut()
            .write_all(format!("{tag} NO [DISABLEDBYADMIN] SECRET-SERVER-TEXT\r\n").as_bytes())
            .await
            .unwrap();
    });
    let manager = policy_manager(9);
    let login = crate::imap::ImapLogin {
        host: "localhost".into(),
        port: imap,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager.clone()),
        trusted_certificate: None,
    };
    let error = crate::imap::test_network_session(&NetRoute::default(), &login, tls.client.clone())
        .await
        .err()
        .expect("login must fail");
    assert!(
        matches!(error, crate::imap::ImapError::ProviderPolicy),
        "{error:?}"
    );
    assert!(!format!("{error}").contains("SECRET-SERVER-TEXT"));
    server.await.unwrap();
    assert!(!manager.needs_reauthorization());
    assert_eq!(
        manager.cached_token().unwrap().expose_secret(),
        "fresh-access"
    );
}

#[tokio::test]
async fn imap_persistent_rejection_returns_oauth_rejected_and_keeps_grant_valid() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let (token_port, refresh) = refresh_server("replacement-access").await;
    let listener = loopback_listener().await;
    let imap = listener.local_addr().unwrap().port();
    let server_tls = tls.server.clone();
    let server = tokio::spawn(async move {
        for token in ["revoked-access", "replacement-access", "replacement-access"] {
            let (stream, _) = listener.accept().await.unwrap();
            let stream = tokio_rustls::TlsAcceptor::from(server_tls.clone())
                .accept(stream)
                .await
                .unwrap();
            let mut stream = BufReader::new(stream);
            stream.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            let tag = line.split_whitespace().next().unwrap().to_owned();
            stream.get_mut().write_all(b"+ \r\n").await.unwrap();
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            assert_eq!(
                STANDARD.decode(line.trim()).unwrap(),
                format!("user=lin\x01auth=Bearer {token}\x01\x01").as_bytes()
            );
            stream
                .get_mut()
                .write_all(
                    format!("{tag} BAD User is authenticated but not connected.\r\n").as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let manager = revoked_manager(token_port, imap, 1);
    let login = crate::imap::ImapLogin {
        host: "localhost".into(),
        port: imap,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager.clone()),
        trusted_certificate: None,
    };
    let error = crate::imap::test_network_session(&NetRoute::default(), &login, tls.client.clone())
        .await
        .err()
        .expect("refused login must fail");
    assert_eq!(error, crate::imap::ImapError::OAuthRejected);
    assert!(!manager.needs_reauthorization());
    assert!(manager.is_valid());
    assert_eq!(
        manager.cached_token().unwrap().expose_secret(),
        "replacement-access"
    );
    assert!(
        refresh
            .await
            .unwrap()
            .contains("refresh_token=still-valid-refresh")
    );

    // An immediate second connection within the cooldown window reuses the
    // cached token without hitting the token endpoint again.
    let second_error =
        crate::imap::test_network_session(&NetRoute::default(), &login, tls.client.clone())
            .await
            .err()
            .expect("refused login must fail");
    assert_eq!(second_error, crate::imap::ImapError::OAuthRejected);
    assert!(!manager.needs_reauthorization());
    server.await.unwrap();
}

#[tokio::test]
async fn imap_invalid_grant_refresh_returns_signin_required_and_marks_reauthorization() {
    let tls = crate::net::test_support::TestTls::for_names(&["localhost"]);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_port = listener.local_addr().unwrap().port();
    let token_server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        let mut len = 0;
        loop {
            line.clear();
            stream.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                len = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; len];
        stream.read_exact(&mut body).await.unwrap();
        let response = r#"{"error":"invalid_grant"}"#;
        stream
            .get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let imap_listener = loopback_listener().await;
    let imap = imap_listener.local_addr().unwrap().port();
    let server_tls = tls.server.clone();
    let imap_server = tokio::spawn(async move {
        let (stream, _) = imap_listener.accept().await.unwrap();
        let stream = tokio_rustls::TlsAcceptor::from(server_tls)
            .accept(stream)
            .await
            .unwrap();
        let mut stream = BufReader::new(stream);
        stream.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let tag = line.split_whitespace().next().unwrap().to_owned();
        stream.get_mut().write_all(b"+ \r\n").await.unwrap();
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        stream
            .get_mut()
            .write_all(format!("{tag} NO [AUTHENTICATIONFAILED] expired\r\n").as_bytes())
            .await
            .unwrap();
    });

    let manager = revoked_manager(token_port, imap, 1);
    let login = crate::imap::ImapLogin {
        host: "localhost".into(),
        port: imap,
        tls: crate::TlsMode::Implicit,
        username: "lin".into(),
        credential: ProtocolCredential::ManagedOAuth2(manager.clone()),
        trusted_certificate: None,
    };
    let error = crate::imap::test_network_session(&NetRoute::default(), &login, tls.client.clone())
        .await
        .err()
        .expect("revoked grant must fail");
    assert_eq!(error, crate::imap::ImapError::SignInRequired);
    assert!(manager.needs_reauthorization());
    token_server.await.unwrap();
    imap_server.await.unwrap();
}

#[tokio::test]
async fn session_coordinator_device_poll_preserves_pending_session_until_granted() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let registration = ProviderRegistration {
        id: "device-fixture".into(),
        client_id: "public-client".into(),
        registration_id: "device-fixture-v1".into(),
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
        device_authorization_endpoint: Some(
            Url::parse(&format!("http://127.0.0.1:{port}/devicecode")).unwrap(),
        ),
        scopes: vec!["mail".into()],
        resource: None,
        allowed_targets: vec![],
        redirect_path: "/callback".into(),
        mobile_redirect_uri: None,
        extra_authorize_params: vec![],
        login_hint: false,
        requires_client_secret: false,
        omit_refresh_scope: false,
    };

    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let mut gate_rx = Some(gate_rx);
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            loop {
                let mut chunk = [0_u8; 2048];
                let n = stream.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&bytes[..end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .unwrap_or("0")
                        .trim()
                        .parse()
                        .unwrap();
                    if bytes.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let head = String::from_utf8_lossy(&bytes);
            let target = head.lines().next().unwrap_or("");
            if target.starts_with("POST /devicecode ") {
                let body = serde_json::json!({
                    "device_code": "dc-session-1",
                    "user_code": "WXYZ-5678",
                    "verification_uri": format!("http://127.0.0.1:{port}/link"),
                    "expires_in": 300,
                    "interval": 5
                })
                .to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            } else if target.starts_with("GET /identity ") {
                let body = r#"{"sub":"subject-1","email":"lin@example.com"}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
                break;
            } else {
                let grant_now = gate_rx.as_mut().is_some_and(|rx| rx.try_recv().is_ok());
                let (status, body) = if grant_now {
                    gate_rx = None;
                    (
                        "200 OK",
                        serde_json::json!({
                            "access_token": "initial-access",
                            "refresh_token": "session-refresh",
                            "token_type": "Bearer",
                            "expires_in": 3600,
                            "scope": "mail"
                        })
                        .to_string(),
                    )
                } else {
                    (
                        "400 Bad Request",
                        r#"{"error":"authorization_pending"}"#.into(),
                    )
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        }
    });

    let coordinator = oauth_sessions::SessionCoordinator::default();
    let start = coordinator
        .begin_device(
            registration,
            Arc::new(FixtureIdentity::new(port)),
            NetRoute::default(),
            crate::accounts::types::RouteInput::Direct,
        )
        .await
        .unwrap();
    assert_eq!(start.user_code, "WXYZ-5678");

    // Short poll returns Pending without consuming or aborting the session.
    assert_eq!(
        coordinator
            .poll_finish(&start.session_id, Duration::from_millis(30))
            .await
            .unwrap(),
        None
    );

    gate_tx.send(()).unwrap();
    let mut final_state = None;
    for _ in 0..20 {
        if let Some(state) = coordinator
            .poll_finish(&start.session_id, Duration::from_millis(50))
            .await
            .unwrap()
        {
            final_state = Some(state);
            break;
        }
    }
    assert_eq!(
        final_state,
        Some(oauth_sessions::SignInState::Verified(
            "lin@example.com".into()
        ))
    );
    server.await.unwrap();
}

#[tokio::test]
async fn gmail_custom_oauth_stores_secret_only_in_secret_store_rotates_client_and_syncs_e2ee() {
    use crate::accounts::types::{AccountAuthenticationSummary, OAuthAuthenticationState};
    use crate::auth::{GrantBinding, TokenSet, VerifiedAuthorization};
    use crate::providers::gmail;
    use crate::secrets::{SecretStore, SecretValue};

    let client_a = "fixture-client-a.apps.googleusercontent.com";
    let secret_a = "synthetic-secret-alpha-never-in-sqlite";
    let client_b = "fixture-client-b.apps.googleusercontent.com";
    let secret_b = "synthetic-secret-beta-never-in-sqlite";

    let reg_a = gmail::custom_registration(client_a).unwrap();
    let dir = tempfile::TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();

    let request = crate::accounts::oauth::create_request(
        &reg_a,
        "alice@gmail.com",
        crate::accounts::types::RouteInput::Inherit,
        uuid::Uuid::new_v4().to_string(),
        crate::accounts::types::AccountProfileInput {
            display_name: "Personal Gmail".into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            sync_window: None,
            sync_interval: None,
            offline_window: None,
        },
    );
    let auth_a = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_a.id.clone(),
            issuer: gmail::CANONICAL_ISSUER.into(),
            client_registration_id: reg_a.registration_id.clone(),
            client_id: reg_a.client_id.clone(),
            subject: "109876543210987654321".into(),
            mailbox: "alice@gmail.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_a.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("gmail-access-a".into()),
            refresh_token: Some(SecretValue::new("gmail-refresh-a".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_a.scopes.clone(),
            client_secret: Some(SecretValue::new(secret_a.into())),
        },
    };
    let account = service
        .create_oauth(request, auth_a, reg_a.clone())
        .unwrap();

    // 1. Account DTO exposes customClientId (non-secret) and NEVER client_secret.
    let account_json = serde_json::to_string(&account).unwrap();
    assert!(!account_json.contains(secret_a), "{account_json}");
    let AccountAuthenticationSummary::OAuth2(ref auth_summary) = account.authentication else {
        panic!("expected oauth2 summary");
    };
    assert_eq!(
        auth_summary.configuration.custom_client_id.as_deref(),
        Some(client_a)
    );
    assert_eq!(auth_summary.state, OAuthAuthenticationState::Connected);
    assert!(auth_summary.imap.credential_configured);

    // 2. SQLite oauth_client_registrations NEVER contains client_secret.
    let reg_json: String = service
        .storage
        .db
        .query_row(
            "SELECT configuration_json FROM oauth_client_registrations WHERE id=?1",
            [&reg_a.registration_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!reg_json.contains(secret_a), "{reg_json}");

    // 3. Clearing refresh_token while keeping client_secret marks NeedsReauthorization
    //    yet keeps credential_configured=true and prepare_oauth_reauthorization returns client_secret.
    let secret_ref = service.storage.load(&account.id).unwrap().profiles[0]
        .secret_ref
        .clone();
    secrets
        .set(
            &secret_ref,
            &TokenSet {
                access_token: SecretValue::new(String::new()),
                refresh_token: None,
                expires_at: 0,
                target: None,
                scopes: reg_a.scopes.clone(),
                client_secret: Some(SecretValue::new(secret_a.into())),
            }
            .encode_secret()
            .unwrap(),
        )
        .unwrap();
    let expired = service.get(&account.id).unwrap();
    let AccountAuthenticationSummary::OAuth2(ref expired_auth) = expired.authentication else {
        panic!("expected oauth2 summary");
    };
    assert_eq!(
        expired_auth.state,
        OAuthAuthenticationState::NeedsReauthorization
    );
    assert!(expired_auth.imap.credential_configured);
    assert!(!service.oauth_grant_usable(&account.id));
    let (_, _, binding_a, stored_secret) = service
        .prepare_oauth_reauthorization(&account.id, account.revision)
        .unwrap();
    assert_eq!(binding_a.client_id, client_a);
    assert_eq!(
        stored_secret.as_ref().map(SecretValue::expose_secret),
        Some(secret_a)
    );

    // 4. Reauthorization with a different Google subject is rejected even when rotating client.
    let reg_b = gmail::custom_registration(client_b).unwrap();
    let wrong_sub = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_b.id.clone(),
            issuer: gmail::CANONICAL_ISSUER.into(),
            client_registration_id: reg_b.registration_id.clone(),
            client_id: reg_b.client_id.clone(),
            subject: "different-google-sub".into(),
            mailbox: "alice@gmail.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_b.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("gmail-access-b".into()),
            refresh_token: Some(SecretValue::new("gmail-refresh-b".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_b.scopes.clone(),
            client_secret: Some(SecretValue::new(secret_b.into())),
        },
    };
    assert!(
        service
            .reauthorize_oauth(&account.id, account.revision, wrong_sub, reg_b.clone())
            .is_err()
    );

    // 5. Reauthorization with the SAME Google subject + mailbox rotates (client_id, client_secret).
    let rotated_auth = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_b.id.clone(),
            issuer: gmail::CANONICAL_ISSUER.into(),
            client_registration_id: reg_b.registration_id.clone(),
            client_id: reg_b.client_id.clone(),
            subject: "109876543210987654321".into(),
            mailbox: "alice@gmail.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_b.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("gmail-access-b".into()),
            refresh_token: Some(SecretValue::new("gmail-refresh-b".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_b.scopes.clone(),
            client_secret: Some(SecretValue::new(secret_b.into())),
        },
    };
    let rotated = service
        .reauthorize_oauth(&account.id, account.revision, rotated_auth, reg_b.clone())
        .unwrap();
    let AccountAuthenticationSummary::OAuth2(ref rotated_summary) = rotated.authentication else {
        panic!("expected oauth2 summary");
    };
    assert_eq!(
        rotated_summary.configuration.custom_client_id.as_deref(),
        Some(client_b)
    );
    assert_eq!(rotated_summary.state, OAuthAuthenticationState::Connected);
    assert!(service.oauth_grant_usable(&account.id));

    // 6. E2EE sync restoration on a second device seeds oauth_client_registrations without
    //    copying secrets, leaving credential_configured=false and customClientId populated.
    let (synced_payload, _) = service
        .storage
        .export_synced_accounts()
        .unwrap()
        .into_iter()
        .find(|(p, _)| p.id == account.id)
        .unwrap();
    let dir_b = tempfile::TempDir::new().unwrap();
    let secrets_b = Arc::new(MemorySecrets::default());
    let mut service_b = AccountService::open(dir_b.path(), secrets_b).unwrap();
    service_b
        .storage
        .apply_synced_account(&synced_payload, "2026-12-23T00:00:00Z")
        .unwrap();
    let synced_account = service_b.get(&account.id).unwrap();
    let AccountAuthenticationSummary::OAuth2(ref synced_auth) = synced_account.authentication
    else {
        panic!("expected oauth2 summary on device B");
    };
    assert_eq!(
        synced_auth.configuration.custom_client_id.as_deref(),
        Some(client_b)
    );
    assert_eq!(
        synced_auth.state,
        OAuthAuthenticationState::NeedsReauthorization
    );
    assert!(!synced_auth.imap.credential_configured);

    // 7. Tampering with SQLite oauth_client_registrations (token_endpoint) is rejected
    //    when opening the account on restart (CredentialUntrusted).
    let mut tampered_reg = reg_b.clone();
    tampered_reg.token_endpoint = url::Url::parse("https://evil.example/token").unwrap();
    service
        .storage
        .db
        .execute(
            "UPDATE oauth_client_registrations SET configuration_json=?1 WHERE id=?2",
            rusqlite::params![
                serde_json::to_string(&tampered_reg).unwrap(),
                reg_b.registration_id
            ],
        )
        .unwrap();
    drop(service);
    let reopened = AccountService::open(dir.path(), secrets).unwrap();
    assert!(matches!(
        reopened.sync_plan(&account.id),
        Err(crate::accounts::sync_plan::PlanError::CredentialUntrusted)
    ));
}

#[tokio::test]
async fn session_coordinator_mobile_redirect_delivers_once_strips_bare_hash_and_rejects_replay() {
    let (port, _count, oauth_task) = oauth_server(false).await;
    let mut registration = pending_fixture(port);
    registration.mobile_redirect_uri = Some("mailx://oauth/callback".into());

    let coordinator = oauth_sessions::SessionCoordinator::default();
    let start = coordinator
        .begin_mobile(
            registration,
            Arc::new(FixtureIdentity::new(port)),
            NetRoute::default(),
            RouteInput::Direct,
        )
        .await
        .unwrap();
    let authorization = Url::parse(&start.authorization_url).unwrap();
    let params: std::collections::HashMap<_, _> =
        authorization.query_pairs().into_owned().collect();
    assert_eq!(params["redirect_uri"], "mailx://oauth/callback");

    // Oversized callback URLs (> 16 KiB) are rejected before consuming the one-shot sender.
    let huge = format!("mailx://oauth/callback?pad={}", "a".repeat(17 * 1024));
    assert_eq!(
        coordinator.deliver_mobile_redirect(&start.session_id, &huge),
        Err(OAuthError::InvalidCallback)
    );

    // Valid callback with a bare trailing `#` is accepted and completes token exchange.
    let callback_with_trailing_hash = format!(
        "mailx://oauth/callback?code=fixture-code&state={}#",
        params["state"]
    );
    coordinator
        .deliver_mobile_redirect(&start.session_id, &callback_with_trailing_hash)
        .unwrap();

    // Replay on the same session is rejected atomically.
    assert_eq!(
        coordinator.deliver_mobile_redirect(&start.session_id, &callback_with_trailing_hash),
        Err(OAuthError::InvalidCallback)
    );

    assert_eq!(
        coordinator.finish(&start.session_id).await.unwrap(),
        oauth_sessions::SignInState::Verified("lin@example.com".into())
    );
    coordinator.created(&start.session_id);
    oauth_task.abort();
}

#[tokio::test]
async fn microsoft_imported_token_lifecycle_capabilities_reauth_and_e2ee_restore() {
    use crate::accounts::types::{
        AccountProfileInput, OAuthReauthorizationMode, RemoveAccountRequest,
    };
    use crate::auth::{GrantBinding, VerifiedAuthorization};
    use crate::providers::microsoft::token_import::{
        MicrosoftTokenScopeProfile, custom_token_registration,
    };

    let client_a = "11111111-2222-3333-4444-555555555555";
    let client_b = "66666666-7777-8888-9999-aaaaaaaaaaaa";
    let raw_refresh_a = "M.C500_SECRET_REFRESH_TOKEN_A";
    let raw_secret_b = "CONFIDENTIAL_SECRET_VALUE_B";

    let dir = tempfile::TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();

    // 1. Insert verified Graph read-only (g-r, public client) token into SessionCoordinator and create account.
    let reg_ro = custom_token_registration(
        "microsoft-personal",
        MicrosoftTokenScopeProfile::GraphReadOnly,
        false,
        "consumers",
        client_a,
    )
    .unwrap();
    let auth_ro = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_ro.id.clone(),
            issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
            client_registration_id: reg_ro.registration_id.clone(),
            client_id: reg_ro.client_id.clone(),
            subject: "graph-inbox:INBOX-STABLE-1".into(),
            mailbox: "alice@outlook.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_ro.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("access-ro".into()),
            refresh_token: Some(SecretValue::new(raw_refresh_a.into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_ro.scopes.clone(),
            client_secret: None,
        },
    };

    let coordinator = oauth_sessions::SessionCoordinator::default();
    let session_id = coordinator
        .insert_verified_ready(
            reg_ro.clone(),
            auth_ro,
            NetRoute::default(),
            RouteInput::Direct,
        )
        .unwrap();
    let pending = coordinator.begin_create(&session_id).unwrap();
    let req_id = uuid::Uuid::new_v4().to_string();
    let create_req = super::oauth::create_request(
        &pending.registration,
        &pending.authorization.binding.mailbox,
        pending.route,
        req_id.clone(),
        AccountProfileInput {
            display_name: "Alice Outlook".into(),
            color: Some("#2563eb".into()),
            sender_name: None,
            use_provider_icon: true,
            sync_window: None,
            sync_interval: None,
            offline_window: None,
        },
    );
    let account = service
        .create_oauth(create_req, pending.authorization, pending.registration)
        .unwrap();
    coordinator.created(&session_id);

    // Verify DTO capabilities, secret hygiene, and read-only clamping.
    let account_json = serde_json::to_string(&account).unwrap();
    assert!(!account_json.contains(raw_refresh_a), "{account_json}");
    assert!(!account.can_send());
    let AccountAuthenticationSummary::OAuth2(ref auth_summary) = account.authentication else {
        panic!("expected oauth2 summary");
    };
    assert_eq!(
        auth_summary.configuration.reauthorization,
        OAuthReauthorizationMode::ImportedToken
    );
    assert!(!auth_summary.configuration.can_send);
    assert!(!auth_summary.configuration.can_write);
    assert_eq!(
        auth_summary.configuration.custom_client_id.as_deref(),
        Some(client_a)
    );
    assert_eq!(auth_summary.state, OAuthAuthenticationState::Connected);

    // Verify Storage::account_backend clamps send & writeback flags for g-r
    // while keeping supports_server_folders=true (offline special folder role overrides still work)
    // and rejecting remote folder mutations.
    let backend = service.storage.account_backend(&account.id).unwrap();
    assert!(!backend.capabilities.supports_send);
    assert!(!backend.capabilities.supports_flag_writeback);
    assert!(!backend.capabilities.supports_server_move);
    assert!(!backend.capabilities.supports_server_delete);
    assert!(backend.capabilities.supports_server_folders);
    assert_eq!(
        service
            .storage
            .prepare_remote_folder_create(&account.id, "Projects", None)
            .unwrap_err()
            .code,
        crate::ErrorCode::Unsupported
    );
    assert_eq!(
        service.get(&account.id).unwrap().email_address,
        "alice@outlook.com"
    );

    // 2. Request-ID idempotent replay returns the same account without hitting network.
    let replayed = service
        .check_imported_token_create_replay(&req_id, "ALICE@outlook.com")
        .unwrap()
        .expect("matching request_id should replay");
    assert_eq!(replayed.id, account.id);
    // Different email with same request_id conflicts.
    assert_eq!(
        service
            .check_imported_token_create_replay(&req_id, "other@outlook.com")
            .unwrap_err()
            .code,
        crate::ErrorCode::IdempotencyConflict
    );

    // 3. Reopen storage: public client (pub, client_secret: None) stays Connected!
    let original_source_id = account.mailbox_source_id.clone();
    drop(service);
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
    let reopened = service.get(&account.id).unwrap();
    let AccountAuthenticationSummary::OAuth2(ref reopened_auth) = reopened.authentication else {
        panic!("expected oauth2");
    };
    assert_eq!(reopened_auth.state, OAuthAuthenticationState::Connected);

    // 4. Reauthorize in place: different graph-inbox subject fails closed!
    let reg_upgraded = custom_token_registration(
        "microsoft-personal",
        MicrosoftTokenScopeProfile::GraphReadWriteSend,
        true,
        "consumers",
        client_b,
    )
    .unwrap();
    let wrong_subject = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_upgraded.id.clone(),
            issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
            client_registration_id: reg_upgraded.registration_id.clone(),
            client_id: reg_upgraded.client_id.clone(),
            subject: "graph-inbox:DIFFERENT-INBOX".into(),
            mailbox: "alice@outlook.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_upgraded.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("access-b".into()),
            refresh_token: Some(SecretValue::new("rt-b".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_upgraded.scopes.clone(),
            client_secret: Some(SecretValue::new(raw_secret_b.into())),
        },
    };
    assert!(
        service
            .reauthorize_imported_token(
                &account.id,
                reopened.revision,
                wrong_subject,
                reg_upgraded.clone()
            )
            .is_err()
    );

    // 5. Same graph-inbox subject succeeds: rotates client_id, switches pub->sec, upgrades g-r -> g-rws,
    //    preserves account.id and mailbox_source_id, and never leaks client_secret into DTO/SQLite.
    let same_subject = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_upgraded.id.clone(),
            issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
            client_registration_id: reg_upgraded.registration_id.clone(),
            client_id: reg_upgraded.client_id.clone(),
            subject: "graph-inbox:INBOX-STABLE-1".into(),
            mailbox: "alice@outlook.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_upgraded.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("access-b".into()),
            refresh_token: Some(SecretValue::new("rt-b".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_upgraded.scopes.clone(),
            client_secret: Some(SecretValue::new(raw_secret_b.into())),
        },
    };
    let updated = service
        .reauthorize_imported_token(
            &account.id,
            reopened.revision,
            same_subject,
            reg_upgraded.clone(),
        )
        .unwrap();
    assert_eq!(updated.id, account.id);
    assert_eq!(updated.mailbox_source_id, original_source_id);
    assert!(updated.can_send());
    let updated_json = serde_json::to_string(&updated).unwrap();
    assert!(!updated_json.contains(raw_secret_b), "{updated_json}");
    let reg_json: String = service
        .storage
        .db
        .query_row(
            "SELECT configuration_json FROM oauth_client_registrations WHERE id=?1",
            [&reg_upgraded.registration_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!reg_json.contains(raw_secret_b), "{reg_json}");
    let upgraded_backend = service.storage.account_backend(&account.id).unwrap();
    assert!(upgraded_backend.capabilities.supports_send);
    assert!(upgraded_backend.capabilities.supports_flag_writeback);

    // 5b. Create a draft while upgraded, then downgrade back to g-r and verify prepare_send_scoped
    //     rejects sending with SenderUnavailable while reading the account keeps working.
    let draft = service
        .draft_create(
            crate::CreateDraftRequest {
                account_id: Some(account.id.clone()),
                sender_address: None,
                to: vec![crate::MailAddress {
                    name: None,
                    address: "dest@example.com".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: "Hello".into(),
                body_html: "<p>Body</p>".into(),
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            "",
            crate::DraftOrigin::User,
        )
        .unwrap();
    let downgraded_auth = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_ro.id.clone(),
            issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
            client_registration_id: reg_ro.registration_id.clone(),
            client_id: reg_ro.client_id.clone(),
            subject: "graph-inbox:INBOX-STABLE-1".into(),
            mailbox: "alice@outlook.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_ro.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("access-ro2".into()),
            refresh_token: Some(SecretValue::new("rt-ro2".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_ro.scopes.clone(),
            client_secret: None,
        },
    };
    let downgraded = service
        .reauthorize_imported_token(
            &account.id,
            updated.revision,
            downgraded_auth,
            reg_ro.clone(),
        )
        .unwrap();
    let send_err = service
        .prepare_send_scoped(
            &crate::QueueSendRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            0,
            chrono::Utc::now(),
            None,
        )
        .err()
        .expect("receive-only token must fail prepare_send_scoped");
    assert_eq!(send_err.code, crate::ErrorCode::SenderUnavailable);
    assert_eq!(
        service.get(&account.id).unwrap().email_address,
        "alice@outlook.com"
    );

    // Re-upgrade to confidential client (`sec`) for step 6 & 7.
    let reupgraded_auth = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_upgraded.id.clone(),
            issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
            client_registration_id: reg_upgraded.registration_id.clone(),
            client_id: reg_upgraded.client_id.clone(),
            subject: "graph-inbox:INBOX-STABLE-1".into(),
            mailbox: "alice@outlook.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_upgraded.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("access-b2".into()),
            refresh_token: Some(SecretValue::new("rt-b2".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_upgraded.scopes.clone(),
            client_secret: Some(SecretValue::new(raw_secret_b.into())),
        },
    };
    let _ = service
        .reauthorize_imported_token(
            &account.id,
            downgraded.revision,
            reupgraded_auth,
            reg_upgraded.clone(),
        )
        .unwrap();

    // 6. Confidential (`sec`) token without stored client_secret degrades to NeedsReauthorization.
    let secret_ref = service.storage.load(&account.id).unwrap().profiles[0]
        .secret_ref
        .clone();
    secrets
        .set(
            &secret_ref,
            &TokenSet {
                access_token: SecretValue::new("access-b".into()),
                refresh_token: Some(SecretValue::new("rt-b".into())),
                expires_at: u64::MAX / 2,
                target: None,
                scopes: reg_upgraded.scopes.clone(),
                client_secret: None,
            }
            .encode_secret()
            .unwrap(),
        )
        .unwrap();
    let missing_sec = service.get(&account.id).unwrap();
    let AccountAuthenticationSummary::OAuth2(ref missing_sec_auth) = missing_sec.authentication
    else {
        panic!("expected oauth2");
    };
    assert_eq!(
        missing_sec_auth.state,
        OAuthAuthenticationState::NeedsReauthorization
    );

    // 7. Create an IMAP-only (`i-r`) token account and verify E2EE export/restore for BOTH Graph & IMAP tokens.
    let reg_imap = custom_token_registration(
        "microsoft-personal",
        MicrosoftTokenScopeProfile::ImapOnly,
        false,
        "consumers",
        client_a,
    )
    .unwrap();
    let auth_imap = VerifiedAuthorization {
        binding: GrantBinding {
            provider_id: reg_imap.id.clone(),
            issuer: "https://login.microsoftonline.com/consumers/v2.0".into(),
            client_registration_id: reg_imap.registration_id.clone(),
            client_id: reg_imap.client_id.clone(),
            subject: "imap-mailbox:bob@outlook.com".into(),
            mailbox: "bob@outlook.com".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: reg_imap.scopes.clone(),
        },
        tokens: TokenSet {
            access_token: SecretValue::new("access-imap".into()),
            refresh_token: Some(SecretValue::new("rt-imap".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: reg_imap.scopes.clone(),
            client_secret: None,
        },
    };
    let imap_req_id = uuid::Uuid::new_v4().to_string();
    let imap_account = service
        .create_oauth(
            super::oauth::create_request(
                &reg_imap,
                "bob@outlook.com",
                RouteInput::Direct,
                imap_req_id.clone(),
                AccountProfileInput {
                    display_name: "Bob IMAP".into(),
                    color: None,
                    sender_name: None,
                    use_provider_icon: true,
                    sync_window: None,
                    sync_interval: None,
                    offline_window: None,
                },
            ),
            auth_imap,
            reg_imap,
        )
        .unwrap();
    assert!(!imap_account.can_send());
    assert!(
        !service
            .storage
            .account_backend(&imap_account.id)
            .unwrap()
            .capabilities
            .supports_send
    );

    // E2EE sync export -> restore on device B reconstructs BOTH Graph and IMAP ms-token-v1:* accounts cleanly.
    let exported = service.storage.export_synced_accounts().unwrap();
    let dir_b = tempfile::TempDir::new().unwrap();
    let secrets_b = Arc::new(MemorySecrets::default());
    let mut service_b = AccountService::open(dir_b.path(), secrets_b).unwrap();
    for (payload, _) in exported {
        service_b
            .storage
            .apply_synced_account(&payload, "2027-01-02T00:00:00Z")
            .unwrap();
    }
    for (id, expected_client) in [(&account.id, client_b), (&imap_account.id, client_a)] {
        let restored = service_b.get(id).unwrap();
        let AccountAuthenticationSummary::OAuth2(ref auth) = restored.authentication else {
            panic!("expected oauth2 on device B");
        };
        assert_eq!(
            auth.configuration.reauthorization,
            OAuthReauthorizationMode::ImportedToken
        );
        assert_eq!(
            auth.configuration.custom_client_id.as_deref(),
            Some(expected_client)
        );
        assert_eq!(auth.state, OAuthAuthenticationState::NeedsReauthorization);
    }

    // 8. Removing an account records a tombstone so replaying its create request_id fails with IdempotencyConflict.
    service
        .remove(RemoveAccountRequest {
            account_id: imap_account.id.clone(),
            expected_revision: imap_account.revision,
            confirm_authoritative_destroy: false,
        })
        .unwrap();
    assert_eq!(
        service
            .check_imported_token_create_replay(&imap_req_id, "bob@outlook.com")
            .unwrap_err()
            .code,
        crate::ErrorCode::IdempotencyConflict
    );
}

#[test]
fn v0_10_1_synced_china_21vianet_graph_accounts_heal_on_load_reauth_and_profile_sync() {
    use crate::accounts::types::{
        AccountAuthenticationSummary, CredentialTrust, MailConnection, RouteConfig,
    };
    use crate::auth::{GrantBinding, TokenSet, VerifiedAuthorization};
    use crate::providers::microsoft::{
        CHINA_GRAPH_BASE_URL, GRAPH_BASE_URL, china_byo_graph_registration,
        token_import::{MicrosoftTokenScopeProfile, custom_token_registration_for_cloud},
    };
    use crate::secrets::SecretValue;
    use crate::storage::e2ee_sync::SyncedAccountPayload;

    let client_id = "11111111-2222-3333-4444-555555555555";
    let secret_val = "cn-byo-secret-upgrade-test";
    let byo_pub_reg =
        china_byo_graph_registration(client_id, Some("contoso.partner.onmschina.cn"), false)
            .unwrap();
    let byo_sec_reg =
        china_byo_graph_registration(client_id, Some("contoso.partner.onmschina.cn"), true)
            .unwrap();
    let token_reg = custom_token_registration_for_cloud(
        crate::MicrosoftCloud::China21Vianet,
        "microsoft-work",
        MicrosoftTokenScopeProfile::GraphReadWriteSend,
        false,
        "contoso.partner.onmschina.cn",
        client_id,
    )
    .unwrap();

    let global_url = url::Url::parse(GRAPH_BASE_URL).unwrap();
    let china_url = url::Url::parse(CHINA_GRAPH_BASE_URL).unwrap();

    let poison_like_v0_10_1 = |service: &AccountService, account_id: &str, email: &str| {
        let stale_trust =
            crate::storage::encode(&vec![TrustEndpoint::graph(&global_url, email)]).unwrap();
        service
            .storage
            .db
            .execute(
                "UPDATE graph_connections SET base_url=?1 WHERE account_id=?2",
                rusqlite::params![GRAPH_BASE_URL, account_id],
            )
            .unwrap();
        service
            .storage
            .db
            .execute(
                "UPDATE auth_profiles SET trusted_endpoints_json=?1 WHERE account_id=?2",
                rusqlite::params![stale_trust, account_id],
            )
            .unwrap();
    };

    let raw_graph_row = |service: &AccountService, account_id: &str| {
        let base_url: String = service
            .storage
            .db
            .query_row(
                "SELECT base_url FROM graph_connections WHERE account_id=?1",
                [account_id],
                |r| r.get(0),
            )
            .unwrap();
        let trust_json: String = service
            .storage
            .db
            .query_row(
                "SELECT trusted_endpoints_json FROM auth_profiles WHERE account_id=?1",
                [account_id],
                |r| r.get(0),
            )
            .unwrap();
        let trust: Vec<TrustEndpoint> = serde_json::from_str(&trust_json).unwrap();
        (base_url, trust)
    };

    let make_payload =
        |id: &str, display_name: &str, email: &str, binding: GrantBinding| SyncedAccountPayload {
            id: id.into(),
            display_name: display_name.into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            icon: None,
            icon_blob_size: None,
            sync_window: None,
            sync_interval: None,
            email_address: email.into(),
            provider_id: Some("microsoft-work".into()),
            reply_to: None,
            bcc: vec![],
            connection: MailConnection::Graph {
                backend: crate::accounts::types::GraphBackend::Graph,
            },
            shared_password: true,
            oauth_binding: Some(binding),
            route: RouteConfig::Direct,
            has_dangerous_connection: false,
            certificate_pins_synced: true,
        };

    let byo_pub_binding = GrantBinding {
        provider_id: "microsoft-work".into(),
        issuer:
            "https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0"
                .into(),
        client_registration_id: byo_pub_reg.registration_id.clone(),
        client_id: client_id.into(),
        subject: "11111111-2222-3333-4444-555555555555/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
        mailbox: "pub@contoso.partner.onmschina.cn".into(),
        grant_id: uuid::Uuid::new_v4().to_string(),
        generation: 1,
        resource: None,
        scopes: byo_pub_reg.scopes.clone(),
    };
    let byo_sec_binding = GrantBinding {
        provider_id: "microsoft-work".into(),
        issuer:
            "https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0"
                .into(),
        client_registration_id: byo_sec_reg.registration_id.clone(),
        client_id: client_id.into(),
        subject: "11111111-2222-3333-4444-555555555555/bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
        mailbox: "sec@contoso.partner.onmschina.cn".into(),
        grant_id: uuid::Uuid::new_v4().to_string(),
        generation: 1,
        resource: None,
        scopes: byo_sec_reg.scopes.clone(),
    };
    let token_binding = GrantBinding {
        provider_id: "microsoft-work".into(),
        issuer: "https://login.partner.microsoftonline.cn/organizations/v2.0".into(),
        client_registration_id: token_reg.registration_id.clone(),
        client_id: client_id.into(),
        subject: "graph-inbox:CN-V0101-INBOX".into(),
        mailbox: "ops@contoso.partner.onmschina.cn".into(),
        grant_id: uuid::Uuid::new_v4().to_string(),
        generation: 1,
        resource: None,
        scopes: token_reg.scopes.clone(),
    };

    let dir = tempfile::TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();

    let pub_payload = make_payload(
        "10000000-0000-4000-8000-000000000001",
        "China BYO Pub",
        "pub@contoso.partner.onmschina.cn",
        byo_pub_binding.clone(),
    );
    let sec_payload = make_payload(
        "10000000-0000-4000-8000-000000000002",
        "China BYO Sec",
        "sec@contoso.partner.onmschina.cn",
        byo_sec_binding.clone(),
    );
    let tok_payload = make_payload(
        "10000000-0000-4000-8000-000000000003",
        "China Token",
        "ops@contoso.partner.onmschina.cn",
        token_binding.clone(),
    );
    for p in [&pub_payload, &sec_payload, &tok_payload] {
        service
            .storage
            .apply_synced_account(p, "2027-01-01T00:00:00.000Z")
            .unwrap();
        poison_like_v0_10_1(&service, &p.id, &p.email_address);
    }
    drop(service);

    // Reopen (simulating upgrade from v0.10.1 -> HEAD).
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();

    // 1. Storage::load immediately heals in-memory graph_base_url & CredentialTrust::Trusted.
    for p in [&pub_payload, &sec_payload, &tok_payload] {
        let snap = service.storage.load(&p.id).unwrap();
        assert_eq!(snap.graph_base_url.as_deref(), Some(CHINA_GRAPH_BASE_URL));
        let AccountAuthenticationSummary::OAuth2(ref auth) = snap.account.authentication else {
            panic!("expected oauth2 summary");
        };
        assert_eq!(auth.imap.trust, CredentialTrust::Trusted);
        assert_eq!(auth.smtp.trust, CredentialTrust::Trusted);
    }

    // 2. Profile-only E2EE sync preserves mailbox_source_id (no spurious server_changed)
    //    and permanently heals SQLite graph_connections.base_url + trusted_endpoints_json.
    let mut pub_profile_edit = pub_payload.clone();
    pub_profile_edit.display_name = "China BYO Pub Renamed".into();
    pub_profile_edit.color = Some("#0284c7".into());
    let pub_source_before = service
        .storage
        .load(&pub_payload.id)
        .unwrap()
        .account
        .mailbox_source_id;
    service
        .storage
        .apply_synced_account(&pub_profile_edit, "2027-01-02T00:00:00.000Z")
        .unwrap();
    let pub_after_sync = service.storage.load(&pub_payload.id).unwrap();
    assert_eq!(pub_after_sync.account.mailbox_source_id, pub_source_before);
    let (pub_base, pub_trust) = raw_graph_row(&service, &pub_payload.id);
    assert_eq!(pub_base, CHINA_GRAPH_BASE_URL);
    assert_eq!(
        pub_trust,
        vec![TrustEndpoint::graph(&china_url, &pub_payload.email_address)]
    );

    // 3. Without any E2EE resync, SignInAgain (reauthorize_oauth) on poisoned v0.10.1
    //    ms-cn-byo-v1:sec:* succeeds, heals SQLite permanently, and graph_plan() passes.
    let sec_before = service.storage.load(&sec_payload.id).unwrap();
    let sec_reauth = VerifiedAuthorization {
        binding: byo_sec_binding,
        tokens: TokenSet {
            access_token: SecretValue::new("cn-sec-access".into()),
            refresh_token: Some(SecretValue::new("cn-sec-refresh".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: byo_sec_reg.scopes.clone(),
            client_secret: Some(SecretValue::new(secret_val.into())),
        },
    };
    let sec_updated = service
        .reauthorize_oauth(
            &sec_payload.id,
            sec_before.account.revision,
            sec_reauth,
            byo_sec_reg.clone(),
        )
        .expect("reauthorize_oauth must heal poisoned v0.10.1 China BYO account");
    assert_eq!(
        sec_updated.mailbox_source_id,
        sec_before.account.mailbox_source_id
    );
    let (sec_base, sec_trust) = raw_graph_row(&service, &sec_payload.id);
    assert_eq!(sec_base, CHINA_GRAPH_BASE_URL);
    assert_eq!(
        sec_trust,
        vec![TrustEndpoint::graph(&china_url, &sec_payload.email_address)]
    );
    let sec_plan = service
        .graph_plan(&sec_payload.id)
        .expect("graph_plan must succeed after healing")
        .expect("expected GraphPlan");
    assert_eq!(sec_plan.base_url.as_str(), CHINA_GRAPH_BASE_URL);

    // 4. Without any E2EE resync, UpdateToken (reauthorize_imported_token) on poisoned v0.10.1
    //    ms-token-cn-v1:work:g-rws:* succeeds, heals SQLite permanently, and graph_plan() passes.
    let tok_before = service.storage.load(&tok_payload.id).unwrap();
    let tok_reauth = VerifiedAuthorization {
        binding: token_binding,
        tokens: TokenSet {
            access_token: SecretValue::new("cn-tok-access".into()),
            refresh_token: Some(SecretValue::new("cn-tok-refresh".into())),
            expires_at: u64::MAX / 2,
            target: None,
            scopes: token_reg.scopes.clone(),
            client_secret: None,
        },
    };
    let tok_updated = service
        .reauthorize_imported_token(
            &tok_payload.id,
            tok_before.account.revision,
            tok_reauth,
            token_reg.clone(),
        )
        .expect("reauthorize_imported_token must heal poisoned v0.10.1 China token account");
    assert_eq!(
        tok_updated.mailbox_source_id,
        tok_before.account.mailbox_source_id
    );
    let (tok_base, tok_trust) = raw_graph_row(&service, &tok_payload.id);
    assert_eq!(tok_base, CHINA_GRAPH_BASE_URL);
    assert_eq!(
        tok_trust,
        vec![TrustEndpoint::graph(&china_url, &tok_payload.email_address)]
    );
    let tok_plan = service
        .graph_plan(&tok_payload.id)
        .expect("graph_plan must succeed after healing")
        .expect("expected GraphPlan");
    assert_eq!(tok_plan.base_url.as_str(), CHINA_GRAPH_BASE_URL);

    // 5. Re-poison pub with attacker URL (not v0.10.1 global fallback) and ensure fail-closed!
    let attacker_url = "https://attacker.invalid/v1.0";
    let attacker_parsed = url::Url::parse(attacker_url).unwrap();
    let attacker_trust = crate::storage::encode(&vec![TrustEndpoint::graph(
        &attacker_parsed,
        &pub_payload.email_address,
    )])
    .unwrap();
    service
        .storage
        .db
        .execute(
            "UPDATE graph_connections SET base_url=?1 WHERE account_id=?2",
            rusqlite::params![attacker_url, pub_payload.id],
        )
        .unwrap();
    service
        .storage
        .db
        .execute(
            "UPDATE auth_profiles SET trusted_endpoints_json=?1 WHERE account_id=?2",
            rusqlite::params![attacker_trust, pub_payload.id],
        )
        .unwrap();
    assert_eq!(
        service
            .storage
            .load(&pub_payload.id)
            .unwrap()
            .graph_base_url
            .as_deref(),
        Some(attacker_url)
    );
    assert!(matches!(
        service.graph_plan(&pub_payload.id),
        Err(crate::accounts::sync_plan::PlanError::CredentialUntrusted)
    ));
}

#[tokio::test]
async fn china_21vianet_device_code_create_and_reauthorize_rotates_keep_clear_and_replace() {
    use crate::OAuthClientSecretUpdate;
    use crate::accounts::types::{AccountAuthenticationSummary, OAuthAuthenticationState};
    use crate::auth::id_token::fixture_token;
    use crate::providers::microsoft::{MicrosoftGraphVerifier, china_byo_graph_registration};
    use crate::secrets::{SecretStore, SecretValue};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let client_id = "11111111-2222-3333-4444-555555555555";
    let tenant_id = "11111111-1111-1111-1111-111111111111";
    let object_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let secret_a = "cn-dc-e2e-secret-alpha";
    let secret_b = "cn-dc-e2e-secret-beta";

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let base_url = url::Url::parse(&format!("http://127.0.0.1:{port}/v1.0")).unwrap();
    let device_url = url::Url::parse(&format!("http://127.0.0.1:{port}/devicecode")).unwrap();
    let token_url = url::Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap();

    let override_endpoints = |mut reg: crate::auth::ProviderRegistration| {
        reg.device_authorization_endpoint = Some(device_url.clone());
        reg.token_endpoint = token_url.clone();
        reg.mail_policy = crate::auth::MailEndpointPolicy::Graph {
            graph_base_url: base_url.clone(),
        };
        reg
    };
    let sec_reg = override_endpoints(
        china_byo_graph_registration(client_id, Some("contoso.partner.onmschina.cn"), true)
            .unwrap(),
    );
    let pub_reg = override_endpoints(
        china_byo_graph_registration(client_id, Some("contoso.partner.onmschina.cn"), false)
            .unwrap(),
    );

    let id_token = fixture_token(serde_json::json!({
        "iss": format!("https://login.partner.microsoftonline.cn/{tenant_id}/v2.0"),
        "sub": "pairwise-cn-e2e",
        "aud": client_id,
        "exp": u64::MAX / 4,
        "tid": tenant_id,
        "oid": object_id,
        "email": "lin@contoso.partner.onmschina.cn"
    }));
    let scope_str = sec_reg.scopes.join(" ");
    let device_ok = serde_json::json!({
        "device_code": "dc-e2e",
        "user_code": "E2EC-5678",
        "verification_uri": format!("http://127.0.0.1:{port}/link"),
        "expires_in": 300,
        "interval": 2
    })
    .to_string();
    let token_ok = serde_json::json!({
        "access_token": "cn-e2e-access",
        "refresh_token": "cn-e2e-refresh",
        "token_type": "Bearer",
        "expires_in": 3600,
        "scope": scope_str,
        "id_token": id_token.expose_secret(),
    })
    .to_string();
    let me_ok = r#"{"mail":"lin@contoso.partner.onmschina.cn","userPrincipalName":"lin@contoso.partner.onmschina.cn"}"#.to_owned();
    let inbox_ok = r#"{"id":"inbox-cn-e2e"}"#.to_owned();

    let token_bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorded_tokens = token_bodies.clone();
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let recorded_tokens = recorded_tokens.clone();
            let device_ok = device_ok.clone();
            let token_ok = token_ok.clone();
            let me_ok = me_ok.clone();
            let inbox_ok = inbox_ok.clone();
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 2048];
                let (method, path, body) = loop {
                    let Ok(n) = stream.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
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
                            let body = String::from_utf8(bytes[end + 4..end + 4 + len].to_vec())
                                .unwrap_or_default();
                            break (method, path, body);
                        }
                    }
                };
                let (status, resp_body) = match (method.as_str(), path.as_str()) {
                    ("POST", "/devicecode") => ("200 OK", device_ok),
                    ("POST", "/token") => {
                        recorded_tokens.lock().unwrap().push(body);
                        ("200 OK", token_ok)
                    }
                    ("GET", p) if p.starts_with("/v1.0/me?") => ("200 OK", me_ok),
                    ("GET", p) if p.starts_with("/v1.0/me/mailFolders/inbox") => {
                        ("200 OK", inbox_ok)
                    }
                    _ => ("404 Not Found", "{}".into()),
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });

    let dir = tempfile::TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let mut service = AccountService::open(dir.path(), secrets.clone()).unwrap();
    let verifier = Arc::new(MicrosoftGraphVerifier {
        graph_base_url: base_url,
        cloud: crate::MicrosoftCloud::China21Vianet,
    });
    let coordinator = Arc::new(oauth_sessions::SessionCoordinator::default());

    let wait_verified = |session_id: String| {
        let coordinator = coordinator.clone();
        async move {
            for _ in 0..50 {
                if let Some(state) = coordinator
                    .poll_finish(&session_id, Duration::from_millis(50))
                    .await
                    .unwrap()
                {
                    return state;
                }
            }
            panic!("device-code session did not complete in time");
        }
    };

    // 1. Create confidential (`sec`) China BYO account via device-code flow.
    let start_create = coordinator
        .begin_device_with_secret(
            sec_reg.clone(),
            verifier.clone(),
            Some(SecretValue::new(secret_a.into())),
            NetRoute::default(),
            RouteInput::Direct,
        )
        .await
        .unwrap();
    assert_eq!(
        wait_verified(start_create.session_id.clone()).await,
        oauth_sessions::SignInState::Verified("lin@contoso.partner.onmschina.cn".into())
    );
    let pending = coordinator.begin_create(&start_create.session_id).unwrap();
    let req = super::oauth::create_request(
        &pending.registration,
        &pending.authorization.binding.mailbox,
        pending.route,
        uuid::Uuid::new_v4().to_string(),
        AccountProfileInput {
            display_name: "China DC Sec".into(),
            color: None,
            sender_name: None,
            use_provider_icon: true,
            sync_window: None,
            sync_interval: None,
            offline_window: None,
        },
    );
    let account = service
        .create_oauth(req, pending.authorization, pending.registration)
        .unwrap();
    coordinator.created(&start_create.session_id);
    let original_source_id = account.mailbox_source_id.clone();

    let account_json = serde_json::to_string(&account).unwrap();
    assert!(!account_json.contains(secret_a));
    let reg_json: String = service
        .storage
        .db
        .query_row(
            "SELECT configuration_json FROM oauth_client_registrations WHERE id=?1",
            [&sec_reg.registration_id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!reg_json.contains(secret_a));
    let AccountAuthenticationSummary::OAuth2(ref auth_summary) = account.authentication else {
        panic!("expected oauth2");
    };
    assert_eq!(auth_summary.state, OAuthAuthenticationState::Connected);
    assert!(auth_summary.imap.credential_configured);
    assert!(
        auth_summary
            .configuration
            .client_registration_id
            .starts_with("ms-cn-byo-v1:sec:")
    );

    // Helper for running device-code reauthorization using the selected secret update mode.
    let run_reauth = |service: &mut AccountService,
                      current: &Account,
                      mode: OAuthClientSecretUpdate,
                      target_reg: crate::auth::ProviderRegistration| {
        let coordinator = coordinator.clone();
        let verifier = verifier.clone();
        let (reauth_req, route, _old_binding, stored_secret) = service
            .prepare_oauth_reauthorization(&current.id, current.revision)
            .unwrap();
        let effective_secret = match mode {
            OAuthClientSecretUpdate::Keep => {
                if target_reg.requires_client_secret {
                    Some(stored_secret.expect("stored secret for Keep"))
                } else {
                    None
                }
            }
            OAuthClientSecretUpdate::Clear => None,
            OAuthClientSecretUpdate::Replace { value } => Some(value),
        };
        let account_id = current.id.clone();
        let revision = current.revision;
        async move {
            let start = coordinator
                .begin_reauthorization_device_with_secret(
                    target_reg,
                    verifier,
                    effective_secret,
                    route,
                    reauth_req,
                    account_id,
                    revision,
                )
                .await
                .unwrap();
            coordinator
                .finish_reauthorization(&start.session_id)
                .await
                .unwrap()
        }
    };

    // 2. Keep (`sec` -> `sec`): reuses stored secret_a on poll and preserves `sec` registration ID.
    service.trust_test_oauth_policy(&sec_reg);
    let kept_done = run_reauth(
        &mut service,
        &account,
        OAuthClientSecretUpdate::Keep,
        sec_reg.clone(),
    )
    .await;
    let kept = service
        .reauthorize_oauth(
            &account.id,
            account.revision,
            kept_done.authorization,
            kept_done.registration,
        )
        .unwrap();
    assert_eq!(kept.mailbox_source_id, original_source_id);
    let kept_sref = service.storage.load(&kept.id).unwrap().profiles[0]
        .secret_ref
        .clone();
    assert_eq!(
        TokenSet::decode_secret(&secrets.get(&kept_sref).unwrap().unwrap())
            .unwrap()
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some(secret_a)
    );

    // 3. Clear (`sec` -> `pub`): drops secret from poll body & SecretStore, rotates to `ms-cn-byo-v1:pub:*`.
    service.trust_test_oauth_policy(&pub_reg);
    let cleared_done = run_reauth(
        &mut service,
        &kept,
        OAuthClientSecretUpdate::Clear,
        pub_reg.clone(),
    )
    .await;
    let cleared = service
        .reauthorize_oauth(
            &kept.id,
            kept.revision,
            cleared_done.authorization,
            cleared_done.registration,
        )
        .unwrap();
    assert_eq!(cleared.id, account.id);
    assert_eq!(cleared.mailbox_source_id, original_source_id);
    let AccountAuthenticationSummary::OAuth2(ref cleared_auth) = cleared.authentication else {
        panic!("expected oauth2");
    };
    assert_eq!(cleared_auth.state, OAuthAuthenticationState::Connected);
    assert!(cleared_auth.imap.credential_configured);
    assert!(
        cleared_auth
            .configuration
            .client_registration_id
            .starts_with("ms-cn-byo-v1:pub:")
    );
    let cleared_sref = service.storage.load(&cleared.id).unwrap().profiles[0]
        .secret_ref
        .clone();
    assert!(
        TokenSet::decode_secret(&secrets.get(&cleared_sref).unwrap().unwrap())
            .unwrap()
            .client_secret
            .is_none()
    );

    // 4. Replace (`pub` -> `sec`): sends secret_b on poll, persists secret_b, rotates back to `ms-cn-byo-v1:sec:*`.
    service.trust_test_oauth_policy(&sec_reg);
    let replaced_done = run_reauth(
        &mut service,
        &cleared,
        OAuthClientSecretUpdate::Replace {
            value: SecretValue::new(secret_b.into()),
        },
        sec_reg.clone(),
    )
    .await;
    let replaced = service
        .reauthorize_oauth(
            &cleared.id,
            cleared.revision,
            replaced_done.authorization,
            replaced_done.registration,
        )
        .unwrap();
    assert_eq!(replaced.id, account.id);
    assert_eq!(replaced.mailbox_source_id, original_source_id);
    let AccountAuthenticationSummary::OAuth2(ref replaced_auth) = replaced.authentication else {
        panic!("expected oauth2");
    };
    assert_eq!(replaced_auth.state, OAuthAuthenticationState::Connected);
    assert!(replaced_auth.imap.credential_configured);
    assert!(
        replaced_auth
            .configuration
            .client_registration_id
            .starts_with("ms-cn-byo-v1:sec:")
    );
    let replaced_sref = service.storage.load(&replaced.id).unwrap().profiles[0]
        .secret_ref
        .clone();
    assert_eq!(
        TokenSet::decode_secret(&secrets.get(&replaced_sref).unwrap().unwrap())
            .unwrap()
            .client_secret
            .as_ref()
            .map(SecretValue::expose_secret),
        Some(secret_b)
    );

    // 5. Verify recorded /token poll bodies match create(secret_a), Keep(secret_a), Clear(none), Replace(secret_b).
    let bodies = token_bodies.lock().unwrap().clone();
    assert_eq!(bodies.len(), 4, "expected 4 /token poll calls: {bodies:?}");
    assert!(bodies[0].contains(&format!("client_secret={secret_a}")));
    assert!(bodies[1].contains(&format!("client_secret={secret_a}")));
    assert!(!bodies[2].contains("client_secret="));
    assert!(bodies[3].contains(&format!("client_secret={secret_b}")));

    // 6. Verify MailxCore::begin_oauth_reauthorization_device with Keep fails early with SecretMissing
    //    when SecretStore lacks the secret (synced Device B on self-hosted Web).
    let dir_core = tempfile::TempDir::new().unwrap();
    let secrets_core = Arc::new(MemorySecrets::default());
    let core = crate::MailxCore::open(
        dir_core.path(),
        secrets_core,
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let synced_sec = crate::storage::e2ee_sync::SyncedAccountPayload {
        id: uuid::Uuid::new_v4().to_string(),
        display_name: "Synced China Sec".into(),
        color: None,
        sender_name: None,
        use_provider_icon: true,
        icon: None,
        icon_blob_size: None,
        sync_window: None,
        sync_interval: None,
        email_address: "sec@contoso.partner.onmschina.cn".into(),
        provider_id: Some("microsoft-work".into()),
        reply_to: None,
        bcc: vec![],
        connection: crate::accounts::types::MailConnection::Graph {
            backend: crate::accounts::types::GraphBackend::Graph,
        },
        shared_password: true,
        oauth_binding: Some(crate::auth::GrantBinding {
            provider_id: "microsoft-work".into(),
            issuer: format!("https://login.partner.microsoftonline.cn/{tenant_id}/v2.0"),
            client_registration_id: sec_reg.registration_id.clone(),
            client_id: client_id.into(),
            subject: format!("{tenant_id}/{object_id}"),
            mailbox: "sec@contoso.partner.onmschina.cn".into(),
            grant_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            resource: None,
            scopes: sec_reg.scopes.clone(),
        }),
        route: crate::accounts::types::RouteConfig::Direct,
        has_dangerous_connection: false,
        certificate_pins_synced: true,
    };
    let synced_sec_id = synced_sec.id.clone();
    core.accounts()
        .unwrap()
        .storage_mut()
        .apply_synced_account(&synced_sec, "2027-01-02T00:00:00.000Z")
        .unwrap();
    let synced_loaded = core.get_account(&synced_sec_id).unwrap();
    let keep_err = core
        .begin_oauth_reauthorization_device(crate::BeginOAuthReauthorization {
            provider_id: "microsoft-work".into(),
            account_id: synced_sec_id,
            expected_revision: synced_loaded.revision,
            custom_client: None,
            client_id: None,
            tenant: None,
            client_secret: Some(OAuthClientSecretUpdate::Keep),
        })
        .await
        .err()
        .expect("device-code reauth Keep without stored secret must fail early");
    assert_eq!(keep_err.code, crate::ErrorCode::SecretMissing);
    core.settle_oauth_authorizations().await.unwrap();

    server.abort();
}
