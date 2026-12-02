//! Which of an account's addresses a reply or forward is sent from
//! (identities.md section 5). Pure functions; no storage.
use mail_parser::{HeaderValue, MessageParser};

/// Headers that name the address a message was delivered to, in the order
/// they are consulted after `To` and `Cc`.
const DELIVERY_HEADERS: [&str; 3] = ["Delivered-To", "X-Original-To", "Envelope-To"];

/// Most addresses read from the delivery headers; a message can carry many
/// `Delivered-To` lines after several forwards.
const MAX_DELIVERY_ADDRESSES: usize = 20;

/// `local+tag@domain` → `local@domain`, lowercased. `None` when the address
/// has no tag.
fn without_tag(address: &str) -> Option<String> {
    let (local, domain) = address.rsplit_once('@')?;
    let (base, _) = local.split_once('+')?;
    (!base.is_empty()).then(|| format!("{base}@{domain}").to_ascii_lowercase())
}

/// The own address `candidate` is, if any: exactly (case-insensitively),
/// else once its `+tag` is removed. Returns the own address as spelled there.
fn matching<'a>(own: &'a [String], candidate: &str) -> Option<&'a str> {
    let candidate = candidate.trim();
    if let Some(found) = own
        .iter()
        .find(|address| address.eq_ignore_ascii_case(candidate))
    {
        return Some(found);
    }
    let base = without_tag(candidate)?;
    own.iter()
        .find(|address| address.to_ascii_lowercase() == base)
        .map(String::as_str)
}

/// Whether `address` is one of `own`, also as a `+tag` sub-address.
pub(crate) fn is_own(own: &[String], address: &str) -> bool {
    matching(own, address).is_some()
}

/// The own address to answer from: the sender when the message is the
/// user's own, else the first of `recipients` (To, Cc, then delivery headers)
/// that is one. `None` leaves the choice to the account default.
pub(crate) fn pick<'a, 'b>(
    own: &'a [String],
    from: Option<&'b str>,
    recipients: impl IntoIterator<Item = &'b str>,
) -> Option<&'a str> {
    from.into_iter()
        .chain(recipients)
        .find_map(|candidate| matching(own, candidate))
}

/// Addresses from `Delivered-To`, `X-Original-To` and `Envelope-To`, in that
/// order and in header order within each. Unparsable values are skipped.
pub(crate) fn delivery_addresses(raw: &[u8]) -> Vec<String> {
    let Some(message) = MessageParser::default().parse_headers(raw) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for name in DELIVERY_HEADERS {
        for header in message
            .headers()
            .iter()
            .filter(|header| header.name().eq_ignore_ascii_case(name))
        {
            let text = match header.value() {
                HeaderValue::Text(text) => text.to_string(),
                HeaderValue::TextList(list) => list.join(","),
                HeaderValue::Address(address) => address
                    .iter()
                    .filter_map(|item| item.address())
                    .collect::<Vec<_>>()
                    .join(","),
                _ => continue,
            };
            for part in text.split(',') {
                // `Name <addr>` keeps only what is inside the brackets.
                let part = part.trim();
                let address = match (part.rfind('<'), part.rfind('>')) {
                    (Some(open), Some(close)) if open < close => &part[open + 1..close],
                    _ => part,
                }
                .trim();
                if address.contains('@')
                    && !address.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    found.push(address.to_owned());
                }
                if found.len() >= MAX_DELIVERY_ADDRESSES {
                    return found;
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own() -> Vec<String> {
        vec!["me@example.com".into(), "Sales@Example.com".into()]
    }

    #[test]
    fn the_sender_comes_first_then_recipients_in_order() {
        let own = own();
        assert_eq!(
            pick(&own, Some("me@example.com"), ["sales@example.com"]),
            Some("me@example.com")
        );
        assert_eq!(
            pick(
                &own,
                Some("friend@other.org"),
                ["x@y.z", "SALES@example.com"]
            ),
            Some("Sales@Example.com")
        );
        assert_eq!(pick(&own, Some("friend@other.org"), ["x@y.z"]), None);
    }

    #[test]
    fn a_plus_sub_address_matches_its_base_but_an_exact_alias_wins() {
        let own = vec!["me@example.com".into(), "me+news@example.com".into()];
        assert_eq!(
            pick(&own, None, ["me+shop@example.com"]),
            Some("me@example.com")
        );
        assert_eq!(
            pick(&own, None, ["ME+NEWS@example.com"]),
            Some("me+news@example.com")
        );
        assert!(is_own(&own, "me+anything@EXAMPLE.com"));
        assert!(!is_own(&own, "+tag@example.com"));
        assert!(!is_own(&own, "someone@example.com"));
    }

    #[test]
    fn delivery_headers_are_read_in_a_fixed_order() {
        let raw = b"Envelope-To: c@example.com\r\nX-Original-To: b@example.com\r\nDelivered-To: a@example.com\r\nDelivered-To: <a2@example.com>\r\nSubject: hi\r\n\r\nbody";
        assert_eq!(
            delivery_addresses(raw),
            [
                "a@example.com",
                "a2@example.com",
                "b@example.com",
                "c@example.com"
            ]
        );
    }

    #[test]
    fn junk_in_delivery_headers_is_skipped() {
        let raw =
            b"Delivered-To: not an address\r\nX-Original-To: x@example.com, Why <y@example.com>\r\n\r\n";
        assert_eq!(delivery_addresses(raw), ["x@example.com", "y@example.com"]);
        assert!(delivery_addresses(b"").is_empty());
    }
}
