//! Web Push wire format. Only the host transport opens the HTTPS connection.

#[cfg(test)]
mod tests;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use http::{HeaderMap, HeaderValue, StatusCode, header};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex};
use url::Url;
use uuid::Uuid;
use web_push_native::{
    Auth,
    p256::{
        PublicKey, SecretKey,
        elliptic_curve::{Generate, sec1::ToSec1Point},
    },
};
use zeroize::{ZeroizeOnDrop, Zeroizing};

use super::{
    MAX_MESSAGES,
    channels::{Outcome, PreparedRequest},
};
use crate::auth::AuthError;

pub(super) const PADDED_BYTES: usize = 192;
const RECORD_SIZE: u32 = 4096;
// Services accept at most 24 hours. Apple asks senders not to refresh a token
// more than once per hour, so keep each one for half of its lifetime.
const JWT_LIFETIME_SECONDS: i64 = 12 * 3600;
const JWT_REUSE_SECONDS: i64 = JWT_LIFETIME_SECONDS / 2;
const MAX_SIGNATURES: usize = 64;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
pub(crate) struct Subscription {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

pub(crate) fn generate_key() -> Result<Zeroizing<Vec<u8>>, AuthError> {
    let secret = SecretKey::try_generate()
        .map_err(|_| AuthError::Internal("Cannot generate Web Push signing key".into()))?;
    let raw = Zeroizing::new(secret.to_bytes());
    Ok(Zeroizing::new(raw.to_vec()))
}

fn signing_public_key(key: &[u8]) -> Result<PublicKey, AuthError> {
    if key.len() != 32 {
        return Err(AuthError::InvalidSetting("vapidKey"));
    }
    let secret = SecretKey::from_slice(key).map_err(|_| AuthError::InvalidSetting("vapidKey"))?;
    Ok(secret.public_key())
}

pub(crate) fn public_key(key: &[u8]) -> Result<String, AuthError> {
    let point = signing_public_key(key)?.to_sec1_point(false);
    Ok(URL_SAFE_NO_PAD.encode(point.as_bytes()))
}

/// The signed application identity for each push service. Process-local, like
/// every other delivery state.
#[derive(Default)]
pub(super) struct Signatures(Mutex<HashMap<[u8; 32], (i64, HeaderValue)>>);

impl Signatures {
    fn authorization(
        &self,
        key: &[u8],
        contact: Option<&str>,
        url: &Url,
        now: i64,
    ) -> Result<HeaderValue, AuthError> {
        let audience = url.origin().unicode_serialization();
        let mut hash = Sha256::new();
        for part in [key, audience.as_bytes(), contact.unwrap_or("").as_bytes()] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        let id = hash.finalize().into();
        let mut signed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // A clock moved backwards must not keep a token that now expires too late.
        signed.retain(|_, (issued, _)| (0..JWT_REUSE_SECONDS).contains(&(now - *issued)));
        if let Some((_, header)) = signed.get(&id) {
            return Ok(header.clone());
        }
        let header = sign(key, contact, &audience, now)?;
        if signed.len() >= MAX_SIGNATURES
            && let Some(oldest) = signed
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(id, _)| *id)
        {
            signed.remove(&oldest);
        }
        signed.insert(id, (now, header.clone()));
        Ok(header)
    }
}

fn sign(
    key: &[u8],
    contact: Option<&str>,
    audience: &str,
    now: i64,
) -> Result<HeaderValue, AuthError> {
    let rng = SystemRandom::new();
    let point = signing_public_key(key)?.to_sec1_point(false);
    let signer = EcdsaKeyPair::from_private_key_and_public_key(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        key,
        point.as_bytes(),
        &rng,
    )
    .map_err(|_| AuthError::InvalidSetting("vapidKey"))?;

    let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let mut claims = json!({"aud": audience, "exp": now + JWT_LIFETIME_SECONDS});
    // RFC 8292 §2.1 leaves the operator contact optional, but Apple rejects a
    // subject that is not a URL or mailto address.
    if let Some(contact) = contact {
        claims["sub"] = json!(contact);
    }
    let claims = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signing_input = format!("{header}.{claims}");
    let signature = signer
        .sign(&rng, signing_input.as_bytes())
        .map_err(|_| AuthError::Internal("Cannot sign Web Push request".into()))?;
    let signature = Zeroizing::new(URL_SAFE_NO_PAD.encode(signature.as_ref()));
    let public = URL_SAFE_NO_PAD.encode(point.as_bytes());
    let value = Zeroizing::new(format!(
        "vapid t={signing_input}.{}, k={public}",
        signature.as_str()
    ));
    let mut header = HeaderValue::from_str(&value)
        .map_err(|_| AuthError::Internal("Cannot encode Web Push authorization".into()))?;
    header.set_sensitive(true);
    Ok(header)
}

pub(super) fn showable(code: &str) -> bool {
    (4..=8).contains(&code.len())
        && code.bytes().all(|b| b.is_ascii_alphanumeric())
        && code.bytes().any(|b| b.is_ascii_digit())
}

pub(super) enum PushNotice<'a> {
    Test {
        display_id: Uuid,
    },
    Mail {
        display_id: Uuid,
        count: usize,
        hint: bool,
    },
    Code {
        display_id: Uuid,
        code: &'a str,
        expires_at: i64,
    },
}

impl PushNotice<'_> {
    fn payload(&self) -> Result<Vec<u8>, AuthError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Payload<'a> {
            version: u8,
            kind: &'static str,
            display_id: Uuid,
            count: usize,
            #[serde(skip_serializing_if = "Option::is_none")]
            code: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            expires_at: Option<i64>,
        }
        let now = Utc::now().timestamp_millis();
        let latest = now + super::display::LIFETIME.as_millis() as i64;
        let value = match *self {
            Self::Test { display_id } => Payload {
                version: 1,
                kind: "test",
                display_id,
                count: 2,
                code: None,
                expires_at: None,
            },
            Self::Mail {
                display_id,
                count,
                hint,
            } if (1..=MAX_MESSAGES).contains(&count) => Payload {
                version: 1,
                kind: if hint { "verificationMail" } else { "newMail" },
                display_id,
                count,
                code: None,
                expires_at: None,
            },
            Self::Code {
                display_id,
                code,
                expires_at,
            } if showable(code) && (now + 1..=latest).contains(&expires_at) => Payload {
                version: 2,
                kind: "verificationCode",
                display_id,
                count: 1,
                code: Some(code),
                expires_at: Some(expires_at),
            },
            _ => return Err(AuthError::InvalidSetting("pushNotice")),
        };
        // Write once into the buffer consumed by encryption. All versions and
        // categories have the same padded length, even for the shortest code.
        let mut payload = Vec::with_capacity(PADDED_BYTES + 17);
        serde_json::to_writer(&mut payload, &value)
            .map_err(|_| AuthError::InvalidSetting("pushNotice"))?;
        if payload.len() > PADDED_BYTES {
            return Err(AuthError::InvalidSetting("pushNotice"));
        }
        payload.resize(PADDED_BYTES, b' ');
        Ok(payload)
    }
}

impl Subscription {
    fn parts(&self) -> Result<(Url, PublicKey, Zeroizing<Auth>), AuthError> {
        if self.endpoint.len() > 4096 || self.p256dh.len() != 87 || self.auth.len() != 22 {
            return Err(AuthError::InvalidSetting("pushSubscription"));
        }
        let url =
            Url::parse(&self.endpoint).map_err(|_| AuthError::InvalidSetting("pushEndpoint"))?;
        // Browser subscriptions contain serialized URLs. Reject changes of identity
        // through normalization before comparing or persisting endpoints.
        if url.scheme() != "https"
            || url.as_str() != self.endpoint
            || !url.has_host()
            || url.port() == Some(0)
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(AuthError::InvalidSetting("pushEndpoint"));
        }
        let point = URL_SAFE_NO_PAD
            .decode(&self.p256dh)
            .map_err(|_| AuthError::InvalidSetting("p256dh"))?;
        if point.len() != 65 || point[0] != 4 {
            return Err(AuthError::InvalidSetting("p256dh"));
        }
        let public =
            PublicKey::from_sec1_bytes(&point).map_err(|_| AuthError::InvalidSetting("p256dh"))?;
        let mut auth = Zeroizing::new(Auth::default());
        let len = URL_SAFE_NO_PAD
            .decode_slice(&self.auth, &mut *auth)
            .map_err(|_| AuthError::InvalidSetting("auth"))?;
        if len != auth.len() {
            return Err(AuthError::InvalidSetting("auth"));
        }
        Ok((url, public, auth))
    }

    pub(crate) fn validate(&self) -> Result<(), AuthError> {
        self.parts().map(|_| ())
    }

    pub(super) fn prepare(
        &self,
        signatures: &Signatures,
        key: &[u8],
        contact: Option<&str>,
        notice: &PushNotice<'_>,
        ttl: u32,
    ) -> Result<PreparedRequest, AuthError> {
        if !(1..=300).contains(&ttl) {
            return Err(AuthError::InvalidSetting("pushTtl"));
        }
        let (url, public, auth) = self.parts()?;
        let mut body = web_push_native::encrypt(notice.payload()?, &public, &auth)
            .map_err(|_| AuthError::Internal("Cannot encrypt Web Push payload".into()))?;
        // RFC 8291 §4 requires rs to exceed the single encrypted record length.
        // web-push-native 0.6 sets it to exactly that length. Set the RFC 8188
        // framing field after the 16-byte salt to the standard 4096-byte size.
        body.get_mut(16..20)
            .ok_or_else(|| AuthError::Internal("Invalid Web Push record".into()))?
            .copy_from_slice(&RECORD_SIZE.to_be_bytes());
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );
        headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static("aes128gcm"),
        );
        headers.insert("ttl", HeaderValue::from(ttl));
        // A dozing phone may otherwise hold the message beyond its short lifetime.
        headers.insert("urgency", HeaderValue::from_static("high"));
        headers.insert(
            header::AUTHORIZATION,
            signatures.authorization(key, contact, &url, Utc::now().timestamp())?,
        );
        Ok(PreparedRequest { url, headers, body })
    }
}

pub(crate) fn classify(status: StatusCode, retry_after: Option<u64>) -> Outcome {
    match status {
        StatusCode::CREATED | StatusCode::ACCEPTED => Outcome::Accepted,
        StatusCode::NOT_FOUND | StatusCode::GONE => Outcome::Suspend("expired"),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Outcome::Rejected("pushIdentity"),
        StatusCode::PAYLOAD_TOO_LARGE => Outcome::Rejected("payload"),
        StatusCode::TOO_MANY_REQUESTS => Outcome::RateLimited(retry_after),
        StatusCode::REQUEST_TIMEOUT => Outcome::Unknown,
        _ if status.is_redirection() => Outcome::Rejected("redirect"),
        _ if status.is_client_error() => Outcome::Rejected("rejected"),
        _ => Outcome::Unknown,
    }
}
