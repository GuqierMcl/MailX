//! RFC 6238 TOTP (HMAC-SHA1, 6 digits, 30-second step) and Base32 / recovery code utilities.

use hmac::{Hmac, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;

type HmacSha1 = Hmac<Sha1>;

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const TOTP_STEP_SECS: u64 = 30;
const TOTP_DIGITS: u32 = 6;

pub fn generate_totp_secret_base32() -> Result<String, String> {
    let mut raw = [0_u8; 20];
    getrandom::fill(&mut raw).map_err(|e| format!("RNG error: {e}"))?;
    Ok(base32_encode(&raw))
}

pub fn generate_recovery_codes() -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(8);
    for _ in 0..8 {
        // 80 bits of CSPRNG entropy (10 bytes -> 16 Base32 characters).
        let mut buf = [0_u8; 10];
        getrandom::fill(&mut buf).map_err(|e| format!("RNG error: {e}"))?;
        let encoded = base32_encode(&buf);
        out.push(format!(
            "{}-{}-{}-{}",
            &encoded[..4],
            &encoded[4..8],
            &encoded[8..12],
            &encoded[12..16]
        ));
    }
    Ok(out)
}

pub fn normalize_recovery_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn build_otpauth_uri(issuer: &str, account_email: &str, secret_base32: &str) -> String {
    let label = format!(
        "{}:{}",
        percent_encoding::utf8_percent_encode(issuer, percent_encoding::NON_ALPHANUMERIC),
        percent_encoding::utf8_percent_encode(account_email, percent_encoding::NON_ALPHANUMERIC)
    );
    let iss = percent_encoding::utf8_percent_encode(issuer, percent_encoding::NON_ALPHANUMERIC);
    format!(
        "otpauth://totp/{label}?secret={secret_base32}&issuer={iss}&algorithm=SHA1&digits=6&period=30"
    )
}

#[cfg(test)]
pub(crate) fn compute_totp_at(secret_base32: &str, unix_secs: u64) -> Result<String, String> {
    let secret = base32_decode(secret_base32)?;
    let counter = unix_secs / TOTP_STEP_SECS;
    hotp_sha1(&secret, counter)
}

/// Verifies a 6-digit TOTP code and returns the matched 30-second step counter if valid
/// and strictly newer than `last_used_step` (RFC 6238 §5.2 replay protection).
pub fn verify_totp_step(
    secret_base32: &str,
    candidate: &str,
    now_unix_secs: u64,
    last_used_step: Option<i64>,
) -> Option<i64> {
    let normalized: String = candidate.chars().filter(|c| !c.is_whitespace()).collect();
    if normalized.len() != TOTP_DIGITS as usize || !normalized.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secret = base32_decode(secret_base32).ok()?;
    let step = now_unix_secs / TOTP_STEP_SECS;
    for offset in [-1_i64, 0, 1] {
        let Some(counter) = step.checked_add_signed(offset) else {
            continue;
        };
        let Ok(counter_i64) = i64::try_from(counter) else {
            continue;
        };
        if last_used_step.is_some_and(|prev| counter_i64 <= prev) {
            continue;
        }
        if let Ok(expected) = hotp_sha1(&secret, counter)
            && expected.as_bytes().ct_eq(normalized.as_bytes()).into()
        {
            return Some(counter_i64);
        }
    }
    None
}

#[cfg(test)]
pub fn verify_totp(secret_base32: &str, candidate: &str, now_unix_secs: u64) -> bool {
    verify_totp_step(secret_base32, candidate, now_unix_secs, None).is_some()
}

fn hotp_sha1(secret: &[u8], counter: u64) -> Result<String, String> {
    let mut mac = HmacSha1::new_from_slice(secret).map_err(|_| "invalid HMAC key".to_owned())?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let bin_code = ((u32::from(digest[offset] & 0x7f)) << 24)
        | ((u32::from(digest[offset + 1])) << 16)
        | ((u32::from(digest[offset + 2])) << 8)
        | u32::from(digest[offset + 3]);
    let otp = bin_code % 10_u32.pow(TOTP_DIGITS);
    Ok(format!("{otp:06}"))
}

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
    let mut buffer = 0_u32;
    let mut bits_left = 0_u32;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits_left += 8;
        while bits_left >= 5 {
            bits_left -= 5;
            let idx = ((buffer >> bits_left) & 0x1f) as usize;
            out.push(BASE32_ALPHABET[idx] as char);
        }
    }
    if bits_left > 0 {
        let idx = ((buffer << (5 - bits_left)) & 0x1f) as usize;
        out.push(BASE32_ALPHABET[idx] as char);
    }
    out
}

pub fn base32_decode(encoded: &str) -> Result<Vec<u8>, String> {
    let mut buffer = 0_u32;
    let mut bits_left = 0_u32;
    let mut out = Vec::new();
    for ch in encoded.chars() {
        if ch == '=' || ch == ' ' || ch == '-' {
            continue;
        }
        let val = match ch.to_ascii_uppercase() {
            'A'..='Z' => (ch.to_ascii_uppercase() as u8) - b'A',
            '2'..='7' => (ch as u8) - b'2' + 26,
            _ => return Err("invalid base32 character".to_owned()),
        };
        buffer = (buffer << 5) | u32::from(val);
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xff) as u8);
        }
    }
    if out.is_empty() {
        return Err("empty base32 secret".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vector_and_skew_verification() {
        // RFC 6238 SHA1 test secret: "12345678901234567890" -> Base32 "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        let secret = base32_encode(b"12345678901234567890");
        assert_eq!(secret, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        // At T = 59 (counter = 1), 8-digit RFC vector ends with 287082 -> 6-digit is "287082"
        assert_eq!(compute_totp_at(&secret, 59).unwrap(), "287082");
        assert_eq!(verify_totp_step(&secret, "287082", 59, None), Some(1));
        // Replay at the same or earlier step is rejected
        assert_eq!(verify_totp_step(&secret, "287082", 59, Some(1)), None);
        // +/- 1 step window allowed when not replayed
        assert!(verify_totp(&secret, "287082", 89));
        // 2 steps away rejected
        assert!(!verify_totp(&secret, "287082", 125));

        let codes = generate_recovery_codes().unwrap();
        assert_eq!(codes.len(), 8);
        assert_eq!(normalize_recovery_code(&codes[0]).len(), 16);
    }
}
