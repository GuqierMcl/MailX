use super::*;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use serde_json::Value;

fn browser() -> (Subscription, SecretKey, Auth) {
    let secret = SecretKey::generate();
    let point = secret.public_key().to_sec1_point(false);
    let auth = Auth::generate();
    let subscription = Subscription {
        endpoint: "https://push.example:8443/path/sample?route=synthetic".into(),
        p256dh: URL_SAFE_NO_PAD.encode(point.as_bytes()),
        auth: URL_SAFE_NO_PAD.encode(auth),
    };
    (subscription, secret, auth)
}

fn sample() -> PushNotice<'static> {
    PushNotice::Test {
        display_id: Uuid::new_v4(),
    }
}

const CONTACT: &str = "https://mail.example";

fn prepare(
    subscription: &Subscription,
    key: &[u8],
    notice: &PushNotice<'_>,
    ttl: u32,
) -> Result<PreparedRequest, AuthError> {
    subscription.prepare(&Signatures::default(), key, Some(CONTACT), notice, ttl)
}

#[test]
fn signing_identity_survives_key_reload_and_rejects_invalid_scalars() {
    let key = generate_key().unwrap();
    assert_eq!(key.len(), 32);
    let public = public_key(&key).unwrap();
    assert_eq!(public.len(), 87);
    let raw = URL_SAFE_NO_PAD.decode(&public).unwrap();
    assert_eq!(raw.len(), 65);
    assert_eq!(raw[0], 4);
    PublicKey::from_sec1_bytes(&raw).unwrap();
    let reloaded = Zeroizing::new(key.to_vec());
    assert!(public_key(&reloaded).unwrap() == public);
    assert!(public_key(&generate_key().unwrap()).unwrap() != public);
    assert!(public_key(&key[1..]).is_err());
    assert!(public_key(&[0; 32]).is_err());
    assert!(public_key(&[255; 32]).is_err());
}

#[test]
fn subscription_requires_serialized_https_and_browser_key_material() {
    let (subscription, secret, _) = browser();
    subscription.validate().unwrap();
    let stored = Zeroizing::new(serde_json::to_vec(&subscription).unwrap());
    assert!(serde_json::from_slice::<Subscription>(&stored).unwrap() == subscription);
    for endpoint in [
        "http://push.example/path",
        "https:push.example/path",
        "https://@push.example/path",
        "https://user@push.example/path",
        "https://push.example:0/path",
        "https://push.example/path#fragment",
        "https://push.example/path\n",
        "https://push.example/a/../b",
        "https://push.example\\path",
        &format!("https://push.example/{}", "x".repeat(4096)),
    ] {
        let mut invalid = subscription.clone();
        invalid.endpoint = endpoint.to_owned();
        assert!(invalid.validate().is_err());
    }
    for point in [
        URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(true).as_bytes()),
        URL_SAFE_NO_PAD.encode([4; 65]),
        "?".repeat(87),
        format!("{}=", subscription.p256dh),
    ] {
        let mut invalid = subscription.clone();
        invalid.p256dh = point;
        assert!(invalid.validate().is_err());
    }
    for auth in [
        URL_SAFE_NO_PAD.encode([1; 15]),
        "*".repeat(22),
        format!("{}==", subscription.auth),
    ] {
        let mut invalid = subscription.clone();
        invalid.auth = auth;
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn vapid_es256_proves_application_identity_and_scopes_audience_to_push_origin() {
    let key = generate_key().unwrap();
    let (subscription, _, _) = browser();
    let before = Utc::now().timestamp();
    let request = prepare(&subscription, &key, &sample(), 200).unwrap();
    let authorization = &request.headers[header::AUTHORIZATION];
    assert!(authorization.is_sensitive());
    let (token, public) = authorization
        .to_str()
        .unwrap()
        .strip_prefix("vapid t=")
        .unwrap()
        .split_once(", k=")
        .unwrap();
    assert!(public == public_key(&key).unwrap());
    let public = URL_SAFE_NO_PAD.decode(public).unwrap();
    let (input, signature) = token.rsplit_once('.').unwrap();
    let signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
    assert_eq!(signature.len(), 64);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &public)
        .verify(input.as_bytes(), &signature)
        .unwrap();
    let (header, claims) = input.split_once('.').unwrap();
    let decode = |text: &str| {
        serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(text).unwrap()).unwrap()
    };
    assert_eq!(decode(header), json!({"typ":"JWT", "alg":"ES256"}));
    let claims = decode(claims);
    let expires = claims["exp"].as_i64().unwrap();
    assert!(
        (before + JWT_LIFETIME_SECONDS..=Utc::now().timestamp() + JWT_LIFETIME_SECONDS)
            .contains(&expires)
    );
    assert_eq!(
        claims,
        json!({"aud":"https://push.example:8443", "exp":expires, "sub":CONTACT})
    );
    // The ephemeral ECDH key is distinct from the application signing key.
    assert!(&request.body[21..86] != public.as_slice());
}

#[test]
fn all_notice_kinds_decrypt_to_fixed_size_json_with_the_same_headers() {
    let (subscription, secret, auth) = browser();
    let key = generate_key().unwrap();
    let display_id = Uuid::new_v4();
    let mut previous_body = Vec::new();
    let expires_at = Utc::now().timestamp_millis() + 300_000;
    for (notice, expected) in [
        (
            PushNotice::Test { display_id },
            json!({"version":1,"kind":"test","count":2,"displayId":display_id}),
        ),
        (
            PushNotice::Mail {
                display_id,
                count: 1,
                hint: false,
            },
            json!({"version":1,"kind":"newMail","count":1,"displayId":display_id}),
        ),
        (
            PushNotice::Mail {
                display_id,
                count: MAX_MESSAGES,
                hint: true,
            },
            json!({"version":1,"kind":"verificationMail","count":MAX_MESSAGES,"displayId":display_id}),
        ),
        (
            PushNotice::Code {
                display_id,
                code: "0aZ1",
                expires_at,
            },
            json!({"version":2,"kind":"verificationCode","count":1,"displayId":display_id,"code":"0aZ1","expiresAt": expires_at}),
        ),
        (
            PushNotice::Code {
                display_id,
                code: "00A12b34",
                expires_at,
            },
            json!({"version":2,"kind":"verificationCode","count":1,"displayId":display_id,"code":"00A12b34","expiresAt":expires_at}),
        ),
    ] {
        let request = prepare(&subscription, &key, &notice, 300).unwrap();
        assert!(request.url.as_str() == subscription.endpoint);
        assert_eq!(request.headers.len(), 5);
        assert_eq!(request.headers["urgency"], "high");
        assert_eq!(
            request.headers[header::CONTENT_TYPE],
            "application/octet-stream"
        );
        assert_eq!(request.headers[header::CONTENT_ENCODING], "aes128gcm");
        assert_eq!(request.headers["ttl"], "300");
        assert_eq!(request.body.len(), 86 + PADDED_BYTES + 17);
        assert_eq!(request.body[16..20], RECORD_SIZE.to_be_bytes());
        assert_eq!(request.body[20], 65);
        assert_eq!(request.body[21], 4);
        assert!(request.body != previous_body);
        let plaintext = web_push_native::decrypt(request.body.clone(), &secret, &auth).unwrap();
        assert_eq!(plaintext.len(), PADDED_BYTES);
        assert!(serde_json::from_slice::<Value>(&plaintext).unwrap() == expected);
        previous_body = request.body;
    }
}

#[test]
fn retry_uses_fresh_encryption_and_the_reduced_delivery_budget() {
    let (subscription, secret, auth) = browser();
    let key = generate_key().unwrap();
    let display_id = Uuid::new_v4();
    let notice = PushNotice::Code {
        display_id,
        code: "001234",
        expires_at: Utc::now().timestamp_millis() + 300_000,
    };
    let first = prepare(&subscription, &key, &notice, 300).unwrap();
    let retry = prepare(&subscription, &key, &notice, 270).unwrap();
    assert_eq!(retry.headers["ttl"], "270");
    assert!(first.body[..16] != retry.body[..16]);
    assert!(first.body[21..86] != retry.body[21..86]);
    assert!(
        web_push_native::decrypt(first.body, &secret, &auth).unwrap()
            == web_push_native::decrypt(retry.body, &secret, &auth).unwrap()
    );
    assert!(prepare(&subscription, &key, &notice, 0).is_err());
    assert!(prepare(&subscription, &key, &notice, 301).is_err());
    for count in [0, MAX_MESSAGES + 1] {
        assert!(
            PushNotice::Mail {
                display_id,
                count,
                hint: false
            }
            .payload()
            .is_err()
        );
    }
}

#[test]
fn wire_rejects_noncanonical_codes_and_invalid_expiry() {
    let display_id = Uuid::new_v4();
    let expires_at = Utc::now().timestamp_millis() + 300_000;
    for code in ["", "123", "123456789", "ABCD", "AB C1", "123４", "12\n34"] {
        assert!(
            PushNotice::Code {
                display_id,
                code,
                expires_at
            }
            .payload()
            .is_err()
        );
    }
    for expires_at in [Utc::now().timestamp_millis(), i64::MAX] {
        assert!(
            PushNotice::Code {
                display_id,
                code: "0aZ1",
                expires_at
            }
            .payload()
            .is_err()
        );
    }
}

#[test]
fn only_expired_push_endpoints_are_suspended() {
    for (code, expected) in [
        (201, Outcome::Accepted),
        (202, Outcome::Accepted),
        (307, Outcome::Rejected("redirect")),
        (401, Outcome::Rejected("pushIdentity")),
        (403, Outcome::Rejected("pushIdentity")),
        (404, Outcome::Suspend("expired")),
        (410, Outcome::Suspend("expired")),
        (413, Outcome::Rejected("payload")),
        (429, Outcome::RateLimited(Some(17))),
        (408, Outcome::Unknown),
        (503, Outcome::Unknown),
    ] {
        assert_eq!(
            classify(StatusCode::from_u16(code).unwrap(), Some(17)),
            expected
        );
    }
}

#[test]
fn one_signature_serves_a_push_service_until_half_of_its_lifetime() {
    let signatures = Signatures::default();
    let (key, other_key) = (generate_key().unwrap(), generate_key().unwrap());
    let first = Url::parse("https://push.example/first").unwrap();
    let same_service = Url::parse("https://push.example/second").unwrap();
    let other_service = Url::parse("https://other.example/first").unwrap();
    let now = 1_800_000_000;
    let sign = |key: &[u8], contact, url: &Url, at| {
        signatures.authorization(key, contact, url, at).unwrap()
    };
    let token = sign(&key, Some(CONTACT), &first, now);
    assert!(token.is_sensitive());
    let reused = sign(
        &key,
        Some(CONTACT),
        &same_service,
        now + JWT_REUSE_SECONDS - 1,
    );
    assert_eq!(reused, token);
    for changed in [
        sign(&other_key, Some(CONTACT), &first, now),
        sign(&key, Some("https://new.example"), &first, now),
        sign(&key, None, &first, now),
        sign(&key, Some(CONTACT), &other_service, now),
    ] {
        assert_ne!(changed, token);
    }
    assert_eq!(sign(&key, Some(CONTACT), &first, now), token);
    assert_ne!(sign(&key, Some(CONTACT), &first, now - 1), token);
    let renewed = sign(&key, Some(CONTACT), &first, now + JWT_REUSE_SECONDS);
    assert_ne!(renewed, token);

    for index in 0..MAX_SIGNATURES * 2 {
        let url = Url::parse(&format!("https://push{index}.example/")).unwrap();
        sign(&key, None, &url, now + JWT_REUSE_SECONDS);
    }
    assert_eq!(signatures.0.lock().unwrap().len(), MAX_SIGNATURES);
}
