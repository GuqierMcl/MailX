//! Stable message identity for POP3 servers that cannot report UIDLs.
//!
//! A session's message number is not an identity: it changes as soon as
//! anything is deleted. RFC 1939 offers `UIDL` for exactly this reason, but
//! some providers answer `CAPA` without it. For those, MailX computes a
//! deterministic fingerprint from the header block `TOP n 0` returns and the
//! size `LIST` reports:
//!
//! ```text
//! seqfp:<sha256(normalized Message-ID | Date | From | Subject | size)>
//! ```
//!
//! Normalization lowercases, collapses runs of whitespace and removes the
//! angle brackets around message identifiers, so a server that re-wraps or
//! re-cases its headers does not change a message's identity. The cost is
//! real: two messages whose headers and size are byte-identical after
//! normalization are indistinguishable to POP3 and are treated as one.

use sha2::{Digest, Sha256};

use mail_parser::{Address, MessageParser};

/// Prefix of every fingerprint identity stored in `pop3_uidl_state.uidl`.
pub(crate) const FINGERPRINT_PREFIX: &str = "seqfp:";

/// The identity of a message with no server-supplied UIDL.
pub(crate) fn sequence_fingerprint(header: &[u8], size: u64) -> String {
    let parsed = MessageParser::default().parse_headers(header);
    let message_id = parsed
        .as_ref()
        .and_then(|message| message.message_id())
        .unwrap_or_default();
    let date = parsed
        .as_ref()
        .and_then(|message| message.date())
        .map(|date| date.to_rfc3339())
        .unwrap_or_default();
    let from = parsed
        .as_ref()
        .and_then(|message| message.from())
        .and_then(|from| match from {
            Address::List(list) => list.first().map(first_address),
            Address::Group(groups) => groups
                .iter()
                .flat_map(|group| group.addresses.iter())
                .next()
                .map(first_address),
        })
        .unwrap_or_default();
    let subject = parsed
        .as_ref()
        .and_then(|message| message.subject())
        .unwrap_or_default();
    let size_text = size.to_string();
    fingerprint_of(&[message_id, &date, &from, subject, &size_text])
}

/// Uses the name exactly as the parser returns it. Decoding what it leaves
/// undecoded would change the fingerprint of mail that is already stored, and
/// the next session would download it again as new.
fn first_address(address: &mail_parser::Addr<'_>) -> String {
    format!(
        "{}|{}",
        address.name().unwrap_or_default(),
        address.address().unwrap_or_default()
    )
}

/// The fingerprint of already-extracted parts. Kept separate so the
/// normalization is testable without building MIME.
pub(crate) fn fingerprint_of(parts: &[&str]) -> String {
    let normalized: Vec<String> = parts.iter().map(|part| normalize(part)).collect();
    let mut hasher = Sha256::new();
    for part in &normalized {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    format!("{FINGERPRINT_PREFIX}{:x}", hasher.finalize())
}

/// The normalized `Message-ID` of a header block, or an empty string when it
/// has none. Drift matching compares these, so the same rule that keeps a
/// fingerprint stable keeps a rename identifiable.
pub(crate) fn normalized_message_id(header: &[u8]) -> String {
    MessageParser::default()
        .parse_headers(header)
        .as_ref()
        .and_then(|message| message.message_id())
        .map(normalize)
        .unwrap_or_default()
}

/// Whether two identifiers name the same message under the normalization
/// above. Two empty identifiers never match: a message without a `Message-ID`
/// cannot be recognised across a renumbering.
pub(crate) fn same_message(left: &str, right: &str) -> bool {
    let (left, right) = (normalize(left), normalize(right));
    !left.is_empty() && left == right
}

/// Case, surrounding angle brackets and runs of whitespace do not belong to a
/// message's identity; everything else does.
pub(crate) fn normalize(value: &str) -> String {
    let value = value.trim().trim_matches(['<', '>']);
    let mut normalized = String::with_capacity(value.len());
    let mut space = false;
    for character in value.chars() {
        if character.is_whitespace() {
            space = true;
            continue;
        }
        if space && !normalized.is_empty() {
            normalized.push(' ');
        }
        space = false;
        for lowered in character.to_lowercase() {
            normalized.push(lowered);
        }
    }
    normalized
}

/// Whether a stored identity came from a fingerprint rather than a UIDL.
pub(crate) fn is_fingerprint(uidl: &str) -> bool {
    uidl.starts_with(FINGERPRINT_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_ignores_case_brackets_and_spacing() {
        assert_eq!(
            fingerprint_of(&[
                "<ABC@Example.COM>",
                "Tue, 3 Mar 2026",
                "Alice",
                "Hello   World",
                "10"
            ]),
            fingerprint_of(&[
                "abc@example.com",
                "tue, 3 mar 2026",
                "alice",
                " hello world ",
                "10"
            ])
        );
    }

    #[test]
    fn a_different_size_or_identifier_is_a_different_message() {
        let base = fingerprint_of(&["id@example.com", "date", "from", "subject", "10"]);
        assert_ne!(
            base,
            fingerprint_of(&["id@example.com", "date", "from", "subject", "11"])
        );
        assert_ne!(
            base,
            fingerprint_of(&["other@example.com", "date", "from", "subject", "10"])
        );
    }

    #[test]
    fn fingerprints_are_marked_and_stable() {
        let first = fingerprint_of(&["id@example.com", "date", "from", "subject", "10"]);
        assert!(is_fingerprint(&first));
        assert_eq!(
            first,
            fingerprint_of(&["id@example.com", "date", "from", "subject", "10"])
        );
        assert!(!is_fingerprint("1a2b3c"));
    }

    #[test]
    fn an_undecoded_name_keeps_its_stored_fingerprint() {
        let header = b"Subject: hi\r\nFrom: Example=?UTF-8?B?5a6i5pyN?= <a@example.com>\r\n\r\n";
        assert_eq!(
            sequence_fingerprint(header, 42),
            fingerprint_of(&[
                "",
                "",
                "Example=?UTF-8?B?5a6i5pyN?=|a@example.com",
                "hi",
                "42"
            ])
        );
    }

    #[test]
    fn a_header_block_without_identifiers_still_fingerprints() {
        let header = b"Subject: no id here\r\nFrom: Alice <alice@example.com>\r\n\r\n";
        let first = sequence_fingerprint(header, 42);
        assert!(is_fingerprint(&first));
        assert_eq!(first, sequence_fingerprint(header, 42));
        assert_ne!(first, sequence_fingerprint(header, 43));
    }
}
