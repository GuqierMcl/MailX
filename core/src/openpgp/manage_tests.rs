use pgp::composed::{Deserializable, SignedSecretKey};
use pgp::types::Password;

use super::lookup::{self, split_address, wkd_urls, zbase32};
use super::manage;
use super::tests::armored_public as armored_public_of;
use super::*;
use crate::net::NetRoute;
use crate::net::test_support::{MockReply, dead_port, mock_http};

const DAY: i64 = 86_400;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn info(key: &SignedSecretKey, at: i64) -> OpenPgpKeyInfo {
    let public = clean(key.to_public_key()).expect("a valid self-signed key");
    summarize(&public, true, None, at)
}

fn expiry_secs(info: &OpenPgpKeyInfo) -> Option<i64> {
    info.expires_at.as_deref().map(|at| {
        chrono::DateTime::parse_from_rfc3339(at)
            .unwrap()
            .timestamp()
    })
}

#[test]
fn generates_a_curve25519_key_that_gnupg_style_readers_accept() {
    let now = now();
    let key = manage::generate(
        "Lin Wei <lin@example.com>",
        OpenPgpKeyAlgorithm::Curve25519,
        Some(now + 365 * DAY),
        now,
    )
    .unwrap();
    // Round-trips through the stored form and keeps only valid self-signatures.
    let reread = secret_from_bytes(&secret_to_bytes(&key).unwrap()).unwrap();
    let info = info(&reread, now);
    assert_eq!(info.status, OpenPgpKeyStatus::Valid);
    assert!(info.can_sign && info.can_encrypt);
    assert_eq!(info.user_ids.len(), 1);
    assert_eq!(info.user_ids[0].email.as_deref(), Some("lin@example.com"));
    assert_eq!(info.user_ids[0].name.as_deref(), Some("Lin Wei"));
    assert_eq!(info.subkeys.len(), 1);
    assert!(info.subkeys[0].can_encrypt);
    let expires = expiry_secs(&info).unwrap();
    assert!((expires - (now + 365 * DAY)).abs() <= 1, "{expires}");
    // The subkey expires with the key.
    assert!(info.subkeys[0].expires_at.is_some());
    // Expired a year and a day later.
    assert_eq!(
        summarize(
            &clean(key.to_public_key()).unwrap(),
            true,
            None,
            now + 366 * DAY
        )
        .status,
        OpenPgpKeyStatus::Expired
    );
}

#[test]
fn a_key_without_expiry_never_expires() {
    let now = now();
    let key =
        manage::generate("x@example.com", OpenPgpKeyAlgorithm::Curve25519, None, now).unwrap();
    let info = info(&key, now + 50 * 365 * DAY);
    assert_eq!(info.status, OpenPgpKeyStatus::Valid);
    assert!(info.expires_at.is_none());
}

#[test]
fn extends_and_shortens_the_expiry_of_a_protected_key() {
    let now = now();
    let protection = new_protection_passphrase();
    let key = manage::generate(
        "x@example.com",
        OpenPgpKeyAlgorithm::Curve25519,
        Some(now + 30 * DAY),
        now,
    )
    .unwrap();
    let key = reprotect(key, None, &protection).unwrap();
    let password = Password::from(protection.expose_secret());

    // A later signature, so the newest one wins.
    let later = now + 10;
    let extended =
        manage::set_expiration(key.clone(), &password, Some(later + 730 * DAY), later).unwrap();
    let info = info(&extended, later);
    let expires = expiry_secs(&info).unwrap();
    assert!((expires - (later + 730 * DAY)).abs() <= 1);
    assert_eq!(
        expiry_secs(&info).unwrap(),
        info.subkeys[0]
            .expires_at
            .as_deref()
            .map(|at| chrono::DateTime::parse_from_rfc3339(at)
                .unwrap()
                .timestamp())
            .unwrap()
    );

    let forever = manage::set_expiration(extended, &password, None, later + 10).unwrap();
    assert!(info_at(&forever, later + 10).expires_at.is_none());

    // The wrong passphrase signs nothing.
    let wrong = Password::from("not it");
    assert_eq!(
        manage::set_expiration(key, &wrong, None, later)
            .err()
            .unwrap()
            .code,
        ErrorCode::OpenPgpWrongPassphrase
    );
}

fn info_at(key: &SignedSecretKey, at: i64) -> OpenPgpKeyInfo {
    info(key, at)
}

#[test]
fn an_expiry_in_the_past_is_refused() {
    let now = now();
    let key =
        manage::generate("x@example.com", OpenPgpKeyAlgorithm::Curve25519, None, now).unwrap();
    let error = manage::set_expiration(key, &Password::empty(), Some(now - DAY), now)
        .err()
        .unwrap();
    assert_eq!(error.code, ErrorCode::Validation);
}

#[test]
fn revoking_marks_the_key_revoked_for_everyone_who_gets_it() {
    let now = now();
    let key =
        manage::generate("x@example.com", OpenPgpKeyAlgorithm::Curve25519, None, now).unwrap();
    let revoked = manage::revoke(
        key,
        &Password::empty(),
        OpenPgpRevocationReason::Retired,
        now,
    )
    .unwrap();
    assert_eq!(info(&revoked, now).status, OpenPgpKeyStatus::Revoked);
    // The exported public key carries the revocation.
    let shared = armored_public_of(&revoked);
    let (keys, _) = parse_keys(shared.as_bytes()).unwrap();
    assert_eq!(
        summarize(&keys[0].public, false, None, now).status,
        OpenPgpKeyStatus::Revoked
    );
}

#[test]
fn a_backup_opens_with_the_new_passphrase_only() {
    let now = now();
    let protection = new_protection_passphrase();
    let key =
        manage::generate("x@example.com", OpenPgpKeyAlgorithm::Curve25519, None, now).unwrap();
    let key = reprotect(key, None, &protection).unwrap();
    let public = clean(key.to_public_key()).unwrap();

    let short = SecretValue::new("short".into());
    assert_eq!(
        manage::backup(key.clone(), &public, &protection, &short)
            .err()
            .unwrap()
            .code,
        ErrorCode::Validation
    );

    let chosen = SecretValue::new("correct horse battery".into());
    let armored = manage::backup(key, &public, &protection, &chosen).unwrap();
    assert!(armored.starts_with("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
    let (keys, _) = parse_keys(armored.as_bytes()).unwrap();
    let secret = keys[0].secret.clone().unwrap();
    assert!(secret_is_locked(&secret));
    // MailX's own passphrase does not open it; the chosen one does.
    assert_eq!(
        reprotect(
            secret.clone(),
            Some(&protection),
            &new_protection_passphrase()
        )
        .err()
        .unwrap()
        .code,
        ErrorCode::OpenPgpWrongPassphrase
    );
    reprotect(secret, Some(&chosen), &new_protection_passphrase()).unwrap();
}

#[test]
fn a_backup_carries_signatures_merged_into_the_public_key() {
    let now = now();
    let key =
        manage::generate("x@example.com", OpenPgpKeyAlgorithm::Curve25519, None, now).unwrap();
    // Revoked on another device: only the public row knows.
    let revoked = manage::revoke(
        key.clone(),
        &Password::empty(),
        OpenPgpRevocationReason::Superseded,
        now,
    )
    .unwrap();
    let public = merge(
        clean(key.to_public_key()).unwrap(),
        clean(revoked.to_public_key()).unwrap(),
    );
    let combined = manage::with_public_details(key, &public);
    assert_eq!(info(&combined, now).status, OpenPgpKeyStatus::Revoked);
    // Still a working secret key.
    assert!(SignedSecretKey::from_bytes(&secret_to_bytes(&combined).unwrap()[..]).is_ok());
}

#[test]
fn wkd_hashes_the_local_part_like_the_specification() {
    // draft-koch-openpgp-webkey-service, section 3.1.
    assert_eq!(
        zbase32(&<sha1::Sha1 as sha1::Digest>::digest(b"joe.doe")),
        "iy9q119eutrkn8s1mk4r39qejnbu3n5q"
    );
    let (local, domain) = split_address(" Joe.Doe@Example.ORG ").unwrap();
    assert_eq!(
        (local.as_str(), domain.as_str()),
        ("joe.doe", "example.org")
    );
    let urls = wkd_urls(&local, &domain);
    assert_eq!(
        urls[0].as_str(),
        "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=joe.doe"
    );
    assert_eq!(
        urls[1].as_str(),
        "https://example.org/.well-known/openpgpkey/hu/iy9q119eutrkn8s1mk4r39qejnbu3n5q?l=joe.doe"
    );
    for bad in [
        "no-at-sign",
        "@example.org",
        "a@",
        "a@exa mple.org",
        "a/b@example.org",
    ] {
        assert!(split_address(bad).is_none(), "{bad}");
    }
}

#[tokio::test]
async fn looks_up_keys_openpgp_org_when_the_domain_has_no_directory() {
    let wanted = manage::generate(
        "Found <found@example.invalid>",
        OpenPgpKeyAlgorithm::Curve25519,
        None,
        now(),
    )
    .unwrap();
    let other = manage::generate(
        "other@example.invalid",
        OpenPgpKeyAlgorithm::Curve25519,
        None,
        now(),
    )
    .unwrap();
    let body = format!(
        "{}{}",
        armored_public_of(&wanted),
        armored_public_of(&other)
    );
    let server = mock_http(move |request| {
        if request
            .target
            .ends_with("/vks/v1/by-email/found@example.invalid")
        {
            MockReply {
                status: 200,
                headers: Vec::new(),
                body: body.clone().into_bytes(),
            }
        } else {
            MockReply::status(404)
        }
    })
    .await;
    let route = NetRoute::default();
    // `.invalid` never resolves, so both WKD requests fail and the lookup moves on.
    let (source, armored) = lookup::lookup(&route, "Found@Example.invalid", &server.url())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(source, OpenPgpLookupSource::KeysOpenpgpOrg);
    // Only the key for the address asked about.
    let (keys, _) = parse_keys(armored.as_bytes()).unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(
        keys[0].fingerprint(),
        fingerprint_hex(&wanted.to_public_key())
    );
    assert!(keys[0].secret.is_none());

    assert!(
        lookup::lookup(&route, "nobody@example.invalid", &server.url())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_lookup_that_reaches_nothing_is_an_error() {
    let base = format!("http://127.0.0.1:{}", dead_port().await);
    let error = lookup::lookup(&NetRoute::default(), "a@example.invalid", &base)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::OpenPgpLookupFailed);
}
