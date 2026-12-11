//! Finding a correspondent's public key online (docs/architecture/openpgp.md):
//! first the Web Key Directory of the address's own domain (advanced, then
//! direct method), then keys.openpgp.org. Only keys with a User ID for the
//! exact address are kept. Runs only when the user asks; nothing is looked
//! up automatically.
use std::time::Duration;

use hyper::Method;
use sha1::{Digest, Sha1};
use url::Url;

use super::{OpenPgpLookupSource, ParsedKey, armored_public, parse_keys, summarize};
use crate::net::NetRoute;
use crate::net::http::{self, HttpError, HttpRequest};
use crate::{AppError, ErrorCode};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_KEY_BYTES: usize = 1024 * 1024;
pub(crate) const KEYS_OPENPGP_ORG: &str = "https://keys.openpgp.org";

/// z-base-32 (RFC 6189 alphabet), as WKD uses for the hashed local part.
pub(crate) fn zbase32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// A lowercased address split into local part and domain, if it is plausible.
pub(crate) fn split_address(address: &str) -> Option<(String, String)> {
    let address = address.trim().to_lowercase();
    let (local, domain) = address.rsplit_once('@')?;
    if local.is_empty()
        || domain.is_empty()
        || local.contains(['/', '?', '#', ' '])
        || domain.contains(['/', '?', '#', ' ', '@', ':'])
    {
        return None;
    }
    // The domain must be something a URL accepts as a host.
    Url::parse(&format!("https://{domain}/")).ok()?;
    Some((local.to_owned(), domain.to_owned()))
}

/// The advanced and direct WKD URLs for an address (draft-koch-openpgp-webkey-service).
pub(crate) fn wkd_urls(local: &str, domain: &str) -> Vec<Url> {
    let hash = zbase32(&Sha1::digest(local.as_bytes()));
    let mut urls = Vec::new();
    for base in [
        format!("https://openpgpkey.{domain}/.well-known/openpgpkey/{domain}/hu/{hash}"),
        format!("https://{domain}/.well-known/openpgpkey/hu/{hash}"),
    ] {
        if let Ok(mut url) = Url::parse(&base) {
            url.query_pairs_mut().append_pair("l", local);
            urls.push(url);
        }
    }
    urls
}

/// The keys.openpgp.org by-email lookup URL.
pub(crate) fn vks_url(base: &str, address: &str) -> Option<Url> {
    let mut url = Url::parse(base).ok()?;
    url.path_segments_mut()
        .ok()?
        .extend(["vks", "v1", "by-email", address]);
    Some(url)
}

/// Keys in `bytes` that carry a valid User ID for `address`.
pub(crate) fn keys_for(bytes: &[u8], address: &str) -> Vec<ParsedKey> {
    let Ok((keys, _)) = parse_keys(bytes) else {
        return Vec::new();
    };
    let now = chrono::Utc::now().timestamp();
    keys.into_iter()
        .filter(|key| {
            summarize(&key.public, false, None, now)
                .user_ids
                .iter()
                .any(|id| !id.revoked && id.email.as_deref() == Some(address))
        })
        // Never take a secret key from a directory.
        .map(|key| ParsedKey {
            public: key.public,
            secret: None,
        })
        .collect()
}

/// What one directory answered.
enum Answer {
    Found(Vec<u8>),
    /// A definite "no key here" (404, or keys for other addresses only).
    Missing,
    /// Could not ask: the network, the proxy or the server failed.
    Failed,
}

async fn fetch(route: &NetRoute, url: &Url) -> Answer {
    let reply = http::send(HttpRequest {
        method: Method::GET,
        url,
        route,
        headers: Vec::new(),
        body: None,
        timeout: TIMEOUT,
        max_response_bytes: MAX_KEY_BYTES,
    })
    .await;
    match reply {
        Ok(reply) if reply.status == 200 && !reply.body.is_empty() => Answer::Found(reply.body),
        Ok(reply) if reply.status == 404 || reply.status == 410 => Answer::Missing,
        Ok(_) | Err(HttpError::TooLarge) => Answer::Failed,
        Err(_) => Answer::Failed,
    }
}

/// Looks up `address`: the WKD of its domain, then keys.openpgp.org (at
/// `vks_base`). Returns the armored public keys found and their source.
pub(crate) async fn lookup(
    route: &NetRoute,
    address: &str,
    vks_base: &str,
) -> Result<Option<(OpenPgpLookupSource, String)>, AppError> {
    let (local, domain) = split_address(address).ok_or_else(|| AppError::validation("address"))?;
    let address = format!("{local}@{domain}");
    let mut sources: Vec<(OpenPgpLookupSource, Url)> = wkd_urls(&local, &domain)
        .into_iter()
        .map(|url| (OpenPgpLookupSource::Wkd, url))
        .collect();
    if let Some(url) = vks_url(vks_base, &address) {
        sources.push((OpenPgpLookupSource::KeysOpenpgpOrg, url));
    }
    let mut reached_any = false;
    for (source, url) in sources {
        match fetch(route, &url).await {
            Answer::Found(bytes) => {
                reached_any = true;
                let keys = keys_for(&bytes, &address);
                if keys.is_empty() {
                    continue;
                }
                let mut armored = String::new();
                for key in &keys {
                    armored.push_str(&armored_public(&key.public)?);
                }
                return Ok(Some((source, armored)));
            }
            Answer::Missing => reached_any = true,
            // The WKD advanced host often does not exist; keep going.
            Answer::Failed => {}
        }
    }
    if reached_any {
        Ok(None)
    } else {
        Err(AppError::new(ErrorCode::OpenPgpLookupFailed))
    }
}
