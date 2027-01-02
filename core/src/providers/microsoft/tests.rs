use super::*;
use crate::auth::id_token::fixture_token;
use serde_json::json;
use std::sync::Mutex;

const TENANT: &str = "11111111-2222-3333-4444-555555555555";
const OBJECT: &str = "AAAAAAAA-bbbb-cccc-dddd-eeeeeeeeeeee";

/// Records what the verifier asked for and answers with a fixed result.
struct ScriptedProof {
    result: Result<(), OAuthError>,
    seen: Mutex<Vec<(String, String, u16)>>,
}
impl MailboxProof for ScriptedProof {
    fn prove<'a>(
        &'a self,
        _: &'a NetRoute,
        imap: &'a MailProtocolPolicy,
        mailbox: &'a str,
        _: &'a SecretValue,
    ) -> Pin<Box<dyn Future<Output = Result<(), OAuthError>> + Send + 'a>> {
        self.seen
            .lock()
            .unwrap()
            .push((mailbox.into(), imap.host.clone(), imap.port));
        Box::pin(async move { self.result })
    }
}

fn claims(tid: &str) -> serde_json::Value {
    json!({
        "iss": format!("https://login.microsoftonline.com/{tid}/v2.0"),
        "sub": "pairwise-subject", "aud": CLIENT_ID, "exp": 32_000_000_000u64,
        "nonce": "n-1", "tid": tid, "oid": OBJECT,
        "email": "someone-else@example.com",
    })
}
fn verifier(
    audience: Audience,
    proof: Result<(), OAuthError>,
) -> (MicrosoftLegacyVerifier, Arc<ScriptedProof>) {
    let proof = Arc::new(ScriptedProof {
        result: proof,
        seen: Mutex::default(),
    });
    let provider = MicrosoftLegacyProvider::new(audience);
    (
        MicrosoftLegacyVerifier {
            audience,
            cloud: MicrosoftCloud::Global,
            imap: provider.registration.mail_policy.imap().unwrap().clone(),
            proof: proof.clone(),
        },
        proof,
    )
}
/// The identity check on its own: it never signs in to a mail server.
async fn check(
    audience: Audience,
    claims: serde_json::Value,
) -> (Result<CheckedIdentity, OAuthError>, Arc<ScriptedProof>) {
    let (verifier, proof) = verifier(audience, Ok(()));
    let access = SecretValue::new("access".into());
    let id_token = fixture_token(claims);
    let evidence = IdentityEvidence {
        access_token: &access,
        id_token: Some(&id_token),
        nonce: Some("n-1"),
        client_id: CLIENT_ID,
    };
    let result = verifier.check(&evidence, &NetRoute::default()).await;
    (result, proof)
}

#[test]
fn registrations_are_valid_and_match_the_reviewed_facts() {
    let personal = legacy_registration(Audience::Personal);
    let work = legacy_registration(Audience::Organization);
    for r in [&personal, &work] {
        r.validate().unwrap();
        assert_eq!(r.client_id, "44a7bc3e-d9fd-4af9-90a6-a03b62013b40");
        assert_eq!(r.redirect_path, "");
        assert_eq!(r.redirect_uri(5000), "http://127.0.0.1:5000");
        assert_eq!(r.resource, None);
        assert!(r.login_hint);
        assert_eq!(
            r.extra_authorize_params,
            [("prompt".to_owned(), "select_account".to_owned())]
        );
        assert_eq!(r.scopes.len(), 6);
        assert!(
            r.scopes
                .contains(&"https://outlook.office.com/SMTP.Send".into())
        );
        assert!(
            r.scopes
                .contains(&"https://outlook.office.com/IMAP.AccessAsUser.All".into())
        );
        let imap = r.mail_policy.imap().unwrap();
        assert_eq!(
            (imap.host.as_str(), imap.port),
            ("outlook.office365.com", 993)
        );
        assert_eq!(imap.tls, TlsMode::Implicit);
        let smtp = r.mail_policy.smtp().unwrap();
        assert_eq!(smtp.port, 587);
        assert_eq!(smtp.tls, TlsMode::StartTls);
        assert_eq!(smtp.login, MailLoginPolicy::Mailbox);
    }
    assert_eq!(personal.id, "microsoft-personal");
    assert_eq!(work.id, "microsoft-work");
    assert_ne!(personal.registration_id, work.registration_id);
    assert_eq!(
        personal.mail_policy.smtp().unwrap().host,
        "smtp-mail.outlook.com"
    );
    assert_eq!(work.mail_policy.smtp().unwrap().host, "smtp.office365.com");
    assert_eq!(
        personal.authorization_endpoint.as_str(),
        "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize"
    );
    assert_eq!(
        personal.token_endpoint.as_str(),
        "https://login.microsoftonline.com/consumers/oauth2/v2.0/token"
    );
    assert_eq!(
        work.authorization_endpoint.as_str(),
        "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize"
    );
    assert_eq!(
        work.token_endpoint.as_str(),
        "https://login.microsoftonline.com/organizations/oauth2/v2.0/token"
    );

    let g_personal = graph_registration(Audience::Personal);
    let g_work = graph_registration(Audience::Organization);
    for r in [&g_personal, &g_work] {
        r.validate().unwrap();
        assert_eq!(r.client_id, "44a7bc3e-d9fd-4af9-90a6-a03b62013b40");
        assert_eq!(
            r.authorization_endpoint.as_str(),
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize"
        );
        assert_eq!(
            r.token_endpoint.as_str(),
            "https://login.microsoftonline.com/common/oauth2/v2.0/token"
        );
        assert_eq!(
            r.graph_base_url().map(Url::as_str),
            Some("https://graph.microsoft.com/v1.0")
        );
        assert!(
            r.scopes
                .contains(&"https://graph.microsoft.com/Mail.ReadWrite".into())
        );
        assert!(
            r.scopes
                .contains(&"https://graph.microsoft.com/Mail.Send".into())
        );
        assert!(
            r.scopes
                .contains(&"https://graph.microsoft.com/User.Read".into())
        );
    }
    assert_eq!(g_personal.registration_id, "microsoft-personal-graph-v1");
    assert_eq!(g_work.registration_id, "microsoft-work-graph-v1");
}

#[test]
fn reviewed_servers_fill_the_account_settings() {
    for audience in [Audience::Personal, Audience::Organization] {
        let registration = legacy_registration(audience);
        let (imap, smtp) = registration.mail_connections("  Lin@Outlook.com ");
        assert_eq!(
            (imap.host.as_str(), imap.port),
            ("outlook.office365.com", 993)
        );
        assert_eq!(imap.username, "Lin@Outlook.com");
        assert_eq!(smtp.host, registration.mail_policy.smtp().unwrap().host);
        assert_eq!((smtp.port, smtp.tls), (587, TlsMode::StartTls));
        registration
            .validate_mail_target("Lin@Outlook.com", &imap, &smtp)
            .unwrap();
    }
}

#[test]
fn authorization_url_has_no_path_and_asks_for_account_selection() {
    let (_, url) = crate::auth::OAuthSession::begin(
        graph_registration(Audience::Personal),
        "http://127.0.0.1:5000",
        Some("lin@outlook.com"),
    )
    .unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query["redirect_uri"], "http://127.0.0.1:5000");
    assert_eq!(query["prompt"], "select_account");
    assert_eq!(query["login_hint"], "lin@outlook.com");
    assert!(query.contains_key("nonce"));
    assert!(!query.contains_key("resource"));
}

#[tokio::test]
async fn work_account_is_bound_to_tenant_and_object_with_the_claim_address_as_a_hint() {
    let (result, proof) = check(Audience::Organization, claims(TENANT)).await;
    let identity = result.unwrap();
    assert_eq!(
        identity.issuer,
        format!("https://login.microsoftonline.com/{TENANT}/v2.0")
    );
    assert_eq!(
        identity.subject,
        format!("{TENANT}/{}", OBJECT.to_ascii_lowercase())
    );
    assert_eq!(
        identity.mailbox_hint.as_deref(),
        Some("someone-else@example.com")
    );
    // Reading claims never opens a mail connection.
    assert!(proof.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_hint_is_email_then_preferred_username_and_only_when_address_shaped() {
    let hint = |email: Option<&str>, upn: Option<&str>| {
        let mut value = claims(TENANT);
        let object = value.as_object_mut().unwrap();
        object.remove("email");
        if let Some(email) = email {
            object.insert("email".into(), json!(email));
        }
        if let Some(upn) = upn {
            object.insert("preferred_username".into(), json!(upn));
        }
        value
    };
    for (email, upn, expected) in [
        (
            Some("lin@contoso.com"),
            Some("lin@contoso.onmicrosoft.com"),
            Some("lin@contoso.com"),
        ),
        (
            None,
            Some("lin@contoso.onmicrosoft.com"),
            Some("lin@contoso.onmicrosoft.com"),
        ),
        (
            Some("not an address"),
            Some("lin@contoso.com"),
            Some("lin@contoso.com"),
        ),
        (Some("a@b@c"), None, None),
        (None, Some("just-a-name"), None),
        (None, None, None),
    ] {
        let (result, _) = check(Audience::Organization, hint(email, upn)).await;
        assert_eq!(
            result.unwrap().mailbox_hint.as_deref(),
            expected,
            "{email:?} {upn:?}"
        );
    }
}

#[tokio::test]
async fn a_mailbox_is_proven_only_through_the_reviewed_imap_server() {
    let (verifier, proof) = verifier(Audience::Organization, Ok(()));
    let bearer = SecretValue::new("access".into());
    verifier
        .prove_mailbox(&NetRoute::default(), &bearer, "Lin@Outlook.com")
        .await
        .unwrap();
    assert_eq!(
        *proof.seen.lock().unwrap(),
        [(
            "Lin@Outlook.com".into(),
            "outlook.office365.com".into(),
            993
        )]
    );
}

#[tokio::test]
async fn personal_account_needs_the_consumer_tenant() {
    let (result, _) = check(Audience::Personal, claims(CONSUMER_TENANT)).await;
    assert!(result.unwrap().subject.starts_with(CONSUMER_TENANT));
    let (result, _) = check(Audience::Personal, claims(TENANT)).await;
    assert_eq!(result.err(), Some(OAuthError::UseOrganizationEntry));
    let (result, _) = check(Audience::Organization, claims(CONSUMER_TENANT)).await;
    assert_eq!(result.err(), Some(OAuthError::UsePersonalEntry));
}

#[tokio::test]
async fn malformed_identity_claims_are_rejected() {
    let mut other_issuer = claims(TENANT);
    other_issuer["iss"] = json!("https://login.microsoftonline.com/other/v2.0");
    let mut foreign_issuer = claims(TENANT);
    foreign_issuer["iss"] = json!(format!("https://evil.example/{TENANT}/v2.0"));
    let mut v1_issuer = claims(TENANT);
    v1_issuer["iss"] = json!(format!("https://sts.windows.net/{TENANT}/"));
    let mut bad_tid = claims("not-a-guid");
    bad_tid["tid"] = json!("not-a-guid");
    let mut braced_tid = claims(TENANT);
    braced_tid["tid"] = json!(format!("{{{TENANT}}}"));
    let mut no_tid = claims(TENANT);
    no_tid.as_object_mut().unwrap().remove("tid");
    let mut no_oid = claims(TENANT);
    no_oid.as_object_mut().unwrap().remove("oid");
    let mut bad_oid = claims(TENANT);
    bad_oid["oid"] = json!("user@example.com");
    let mut wrong_audience = claims(TENANT);
    wrong_audience["aud"] = json!("someone-else");
    let mut wrong_nonce = claims(TENANT);
    wrong_nonce["nonce"] = json!("n-2");
    for (name, value) in [
        ("other issuer", other_issuer),
        ("foreign issuer", foreign_issuer),
        ("v1 issuer", v1_issuer),
        ("bad tid", bad_tid),
        ("braced tid", braced_tid),
        ("no tid", no_tid),
        ("no oid", no_oid),
        ("bad oid", bad_oid),
        ("audience", wrong_audience),
        ("nonce", wrong_nonce),
    ] {
        let (result, proof) = check(Audience::Organization, value).await;
        assert_eq!(result.err(), Some(OAuthError::InvalidResponse), "{name}");
        assert!(proof.seen.lock().unwrap().is_empty(), "{name}");
    }
}

#[tokio::test]
async fn a_missing_id_token_is_not_identity() {
    let access = SecretValue::new("access".into());
    let verifier = MicrosoftLegacyVerifier {
        audience: Audience::Organization,
        cloud: MicrosoftCloud::Global,
        imap: legacy_registration(Audience::Organization)
            .mail_policy
            .imap()
            .unwrap()
            .clone(),
        proof: Arc::new(ScriptedProof {
            result: Ok(()),
            seen: Mutex::default(),
        }),
    };
    let evidence = IdentityEvidence {
        access_token: &access,
        id_token: None,
        nonce: Some("n-1"),
        client_id: CLIENT_ID,
    };
    let result = verifier.check(&evidence, &NetRoute::default()).await;
    assert_eq!(result.err(), Some(OAuthError::InvalidResponse));
}

#[tokio::test]
async fn proof_failures_pass_through_unchanged() {
    for error in [
        OAuthError::MailboxRefused,
        OAuthError::Network,
        OAuthError::Proxy,
        OAuthError::Timeout,
    ] {
        let (verifier, _) = verifier(Audience::Organization, Err(error));
        let bearer = SecretValue::new("access".into());
        let result = verifier
            .prove_mailbox(&NetRoute::default(), &bearer, "lin@contoso.com")
            .await;
        assert_eq!(result.err(), Some(error));
    }
}

#[test]
fn only_smtp_535_5_7_139_means_the_administrator_turned_it_off() {
    let provider = MicrosoftLegacyProvider::new(Audience::Organization);
    let smtp = |code, status| MailRejection {
        protocol: MailProtocol::Smtp,
        smtp_code: code,
        enhanced_status: status,
        imap_code: None,
    };
    assert_eq!(
        provider.classify_rejection(&smtp(Some(535), Some((5, 7, 139)))),
        Some(RejectionKind::ProtocolDisabledByAdministrator)
    );
    for rejection in [
        smtp(Some(535), Some((5, 7, 3))),
        smtp(Some(535), Some((5, 7, 8))),
        smtp(Some(535), None),
        smtp(Some(554), Some((5, 7, 139))),
        smtp(None, Some((5, 7, 139))),
        MailRejection {
            protocol: MailProtocol::Imap,
            smtp_code: Some(535),
            enhanced_status: Some((5, 7, 139)),
            imap_code: None,
        },
        MailRejection {
            protocol: MailProtocol::Imap,
            smtp_code: None,
            enhanced_status: None,
            imap_code: Some("AUTHENTICATIONFAILED"),
        },
    ] {
        assert_eq!(
            provider.classify_rejection(&rejection),
            None,
            "{rejection:?}"
        );
    }
}

#[test]
fn guids_must_use_the_canonical_form() {
    assert!(is_guid(TENANT));
    assert!(is_guid(OBJECT));
    for text in [
        "",
        "abc",
        "11111111222233334444555555555555",
        "{11111111-2222-3333-4444-555555555555}",
        "urn:uuid:11111111-2222-3333-4444-555555555555",
    ] {
        assert!(!is_guid(text), "{text}");
    }
}

#[test]
fn graph_verifier_adapts_common_entry_by_tenant_and_filters_ext_upns() {
    assert_eq!(
        clean_mailbox_candidate(Some("12345_qq.com#EXT#@tenant.onmicrosoft.com")),
        None
    );
    assert_eq!(
        clean_mailbox_candidate(Some("lin@outlook.com")),
        Some("lin@outlook.com".into())
    );
    let verifier = MicrosoftGraphVerifier {
        graph_base_url: Url::parse(GRAPH_BASE_URL).unwrap(),
        cloud: MicrosoftCloud::Global,
    };
    let personal_reg = graph_registration(Audience::Personal);
    let work_reg = graph_registration(Audience::Organization);
    let work_identity = CheckedIdentity {
        issuer: format!("https://login.microsoftonline.com/{TENANT}/v2.0"),
        subject: format!("{TENANT}/{}", OBJECT.to_ascii_lowercase()),
        mailbox_hint: Some("lin@contoso.com".into()),
    };
    let personal_identity = CheckedIdentity {
        issuer: format!("https://login.microsoftonline.com/{CONSUMER_TENANT}/v2.0"),
        subject: format!("{CONSUMER_TENANT}/{}", OBJECT.to_ascii_lowercase()),
        mailbox_hint: Some("lin@outlook.com".into()),
    };
    // Signing in with a work account on the personal entry adapts to microsoft-work-graph-v1.
    let adapted_work = verifier
        .adapt_registration(&personal_reg, &work_identity)
        .unwrap();
    assert_eq!(adapted_work.id, "microsoft-work");
    assert_eq!(adapted_work.registration_id, "microsoft-work-graph-v1");
    assert!(
        verifier
            .adapt_registration(&work_reg, &work_identity)
            .is_none()
    );

    // Signing in with a personal account on the work entry adapts to microsoft-personal-graph-v1.
    let adapted_personal = verifier
        .adapt_registration(&work_reg, &personal_identity)
        .unwrap();
    assert_eq!(adapted_personal.id, "microsoft-personal");
    assert_eq!(
        adapted_personal.registration_id,
        "microsoft-personal-graph-v1"
    );
    assert!(
        verifier
            .adapt_registration(&personal_reg, &personal_identity)
            .is_none()
    );
}

#[test]
fn china_byo_registration_locks_21vianet_endpoints_and_rejects_consumer_or_common_authorities() {
    let client_id = "11111111-2222-3333-4444-555555555555";
    // Default blank/None authority -> organizations, public client (`requires_client_secret = false`).
    let reg =
        china_byo_graph_registration(&format!("  {}  ", client_id.to_uppercase()), None, false)
            .unwrap();
    assert_eq!(reg.id, "microsoft-work");
    assert_eq!(reg.client_id, client_id);
    assert!(
        reg.registration_id
            .starts_with("ms-cn-byo-v1:pub:organizations:")
    );
    assert!(!reg.requires_client_secret);
    assert_eq!(
        reg.authorization_endpoint.as_str(),
        "https://login.partner.microsoftonline.cn/organizations/oauth2/v2.0/authorize"
    );
    assert_eq!(
        reg.token_endpoint.as_str(),
        "https://login.partner.microsoftonline.cn/organizations/oauth2/v2.0/token"
    );
    assert_eq!(
        reg.device_authorization_endpoint.as_ref().map(Url::as_str),
        Some("https://login.partner.microsoftonline.cn/organizations/oauth2/v2.0/devicecode")
    );
    assert_eq!(
        reg.graph_base_url().map(Url::as_str),
        Some("https://microsoftgraph.chinacloudapi.cn/v1.0")
    );
    assert!(
        reg.scopes
            .contains(&"https://microsoftgraph.chinacloudapi.cn/User.Read".into())
    );
    assert!(
        reg.scopes
            .contains(&"https://microsoftgraph.chinacloudapi.cn/Mail.ReadWrite".into())
    );
    assert!(
        reg.scopes
            .contains(&"https://microsoftgraph.chinacloudapi.cn/Mail.Send".into())
    );

    // Confidential China BYO with single-tenant domain round-trips via reconstruct_trusted_registration.
    let domain_reg =
        china_byo_graph_registration(client_id, Some("Contoso.Partner.OnMsChina.cn"), true)
            .unwrap();
    assert!(
        domain_reg
            .registration_id
            .starts_with("ms-cn-byo-v1:sec:contoso.partner.onmschina.cn:")
    );
    assert!(domain_reg.requires_client_secret);
    let reconstructed = crate::providers::oauth::reconstruct_trusted_registration(
        "microsoft-work",
        &domain_reg.registration_id,
        client_id,
    )
    .unwrap();
    assert_eq!(reconstructed.registration_id, domain_reg.registration_id);
    assert_eq!(
        reconstructed.authorization_endpoint,
        domain_reg.authorization_endpoint
    );
    assert_eq!(reconstructed.graph_base_url(), domain_reg.graph_base_url());
    assert!(reconstructed.requires_client_secret);

    // Tampered client_id, wrong provider_id, or forbidden authorities (`common`, `consumers`, CONSUMER_TENANT) fail.
    assert!(
        crate::providers::oauth::reconstruct_trusted_registration(
            "microsoft-personal",
            &domain_reg.registration_id,
            client_id,
        )
        .is_err()
    );
    assert!(
        crate::providers::oauth::reconstruct_trusted_registration(
            "microsoft-work",
            &domain_reg.registration_id,
            "22222222-2222-3333-4444-555555555555",
        )
        .is_err()
    );
    // Non-canonical mixed-case authority must be rejected even with matching lowercase hash16.
    let mixed_case_byo_id = domain_reg.registration_id.replace(
        "contoso.partner.onmschina.cn",
        "CONTOSO.PARTNER.ONMSCHINA.CN",
    );
    assert_eq!(
        reconstruct_china_byo_registration("microsoft-work", &mixed_case_byo_id, client_id).err(),
        Some(OAuthError::InvalidRegistration)
    );
    let token_reg = token_import::custom_token_registration_for_cloud(
        MicrosoftCloud::China21Vianet,
        "microsoft-work",
        token_import::MicrosoftTokenScopeProfile::GraphReadWriteSend,
        false,
        "contoso.partner.onmschina.cn",
        client_id,
    )
    .unwrap();
    let mixed_case_token_id = token_reg.registration_id.replace(
        "contoso.partner.onmschina.cn",
        "CONTOSO.PARTNER.ONMSCHINA.CN",
    );
    assert_eq!(
        token_import::reconstruct_token_registration(
            "microsoft-work",
            &mixed_case_token_id,
            client_id,
        )
        .err(),
        Some(OAuthError::InvalidRegistration)
    );
    for forbidden in [
        "common",
        "consumers",
        "COMMON",
        "CONSUMERS",
        CONSUMER_TENANT,
        "https://evil.example",
        "localhost",
    ] {
        assert_eq!(
            china_byo_graph_registration(client_id, Some(forbidden), false).err(),
            Some(OAuthError::InvalidRegistration),
            "{forbidden}"
        );
    }
}

#[tokio::test]
async fn china_and_global_verifiers_enforce_strict_cross_cloud_issuer_isolation_and_preserve_byo_registration()
 {
    let china_client_id = "11111111-2222-3333-4444-555555555555";
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let body = r#"{"mail":"lin@contoso.partner.onmschina.cn","userPrincipalName":"lin@contoso.partner.onmschina.cn"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let china_verifier = MicrosoftGraphVerifier {
        graph_base_url: Url::parse(&format!("http://127.0.0.1:{port}/v1.0")).unwrap(),
        cloud: MicrosoftCloud::China21Vianet,
    };
    let global_verifier = MicrosoftGraphVerifier {
        graph_base_url: Url::parse(&format!("http://127.0.0.1:{port}/v1.0")).unwrap(),
        cloud: MicrosoftCloud::Global,
    };
    let access = SecretValue::new("access".into());

    // 1. Valid 21Vianet issuer succeeds on China verifier and is REJECTED on Global verifier.
    let china_token = fixture_token(json!({
        "iss": format!("https://login.partner.microsoftonline.cn/{TENANT}/v2.0"),
        "sub": "pairwise-cn",
        "aud": china_client_id,
        "exp": 32_000_000_000u64,
        "nonce": "n-cn",
        "tid": TENANT,
        "oid": OBJECT,
    }));
    let checked_cn = china_verifier
        .check(
            &IdentityEvidence {
                access_token: &access,
                id_token: Some(&china_token),
                nonce: Some("n-cn"),
                client_id: china_client_id,
            },
            &NetRoute::default(),
        )
        .await
        .expect("China verifier accepts canonical 21Vianet issuer");
    assert_eq!(
        checked_cn.issuer,
        format!("https://login.partner.microsoftonline.cn/{TENANT}/v2.0")
    );
    assert_eq!(
        checked_cn.mailbox_hint.as_deref(),
        Some("lin@contoso.partner.onmschina.cn")
    );
    assert_eq!(
        global_verifier
            .check(
                &IdentityEvidence {
                    access_token: &access,
                    id_token: Some(&china_token),
                    nonce: Some("n-cn"),
                    client_id: china_client_id,
                },
                &NetRoute::default(),
            )
            .await
            .err(),
        Some(OAuthError::InvalidResponse),
        "Global verifier must reject China 21Vianet issuer"
    );

    // 2. Global issuer is REJECTED on China verifier.
    let global_token = fixture_token(json!({
        "iss": format!("https://login.microsoftonline.com/{TENANT}/v2.0"),
        "sub": "pairwise-global",
        "aud": china_client_id,
        "exp": 32_000_000_000u64,
        "nonce": "n-g",
        "tid": TENANT,
        "oid": OBJECT,
    }));
    assert_eq!(
        china_verifier
            .check(
                &IdentityEvidence {
                    access_token: &access,
                    id_token: Some(&global_token),
                    nonce: Some("n-g"),
                    client_id: china_client_id,
                },
                &NetRoute::default(),
            )
            .await
            .err(),
        Some(OAuthError::InvalidResponse),
        "China verifier must reject global issuer"
    );

    // 3. Consumer MSA tenant GUID is REJECTED on China verifier even if `.cn` issuer is forged.
    let forged_consumer_cn = fixture_token(json!({
        "iss": format!("https://login.partner.microsoftonline.cn/{CONSUMER_TENANT}/v2.0"),
        "sub": "pairwise-consumer",
        "aud": china_client_id,
        "exp": 32_000_000_000u64,
        "nonce": "n-c",
        "tid": CONSUMER_TENANT,
        "oid": OBJECT,
    }));
    assert_eq!(
        china_verifier
            .check(
                &IdentityEvidence {
                    access_token: &access,
                    id_token: Some(&forged_consumer_cn),
                    nonce: Some("n-c"),
                    client_id: china_client_id,
                },
                &NetRoute::default(),
            )
            .await
            .err(),
        Some(OAuthError::InvalidResponse)
    );

    // 4. `adapt_registration` MUST NEVER rewrite or downgrade a China BYO registration!
    let china_reg = china_byo_graph_registration(china_client_id, None, false).unwrap();
    assert!(
        china_verifier
            .adapt_registration(&china_reg, &checked_cn)
            .is_none()
    );
    assert!(
        global_verifier
            .adapt_registration(&china_reg, &checked_cn)
            .is_none()
    );

    server.abort();
}
