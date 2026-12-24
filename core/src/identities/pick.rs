//! Which of an account's addresses a reply or forward is sent from
//! (identities.md section 5). Pure functions; no storage.
use super::{SenderIdentity, valid_sender_address};
use mail_parser::{HeaderValue, MessageParser};

/// Headers that name the address a message was delivered to, in the order
/// they are consulted after `To` and `Cc`.
const DELIVERY_HEADERS: [&str; 3] = ["Delivered-To", "X-Original-To", "Envelope-To"];

/// Most addresses read from the delivery headers; a message can carry many
/// `Delivered-To` lines after several forwards.
const MAX_DELIVERY_ADDRESSES: usize = 20;

/// Preserve the spelling of the concrete address when removing a tag.
pub(crate) fn without_tag(address: &str) -> Option<String> {
    let (local, domain) = address.rsplit_once('@')?;
    let (base, _) = local.split_once('+')?;
    (!base.is_empty()).then(|| format!("{base}@{domain}"))
}

/// The account's identity that authorizes this concrete sender. Storage
/// returns the primary first. A concrete alias always beats a wildcard.
pub(crate) fn sender_identity<'a>(
    identities: &'a [SenderIdentity],
    address: &str,
) -> Option<&'a SenderIdentity> {
    let address = address.trim();
    if let Some(identity) = identities
        .iter()
        .find(|i| !i.is_wildcard && i.address.eq_ignore_ascii_case(address))
    {
        return Some(identity);
    }
    if address.contains('*') || !valid_sender_address(address) {
        return None;
    }
    let (_, domain) = address.split_once('@')?;
    identities.iter().find(|i| {
        i.is_wildcard
            && i.address
                .strip_prefix("*@")
                .is_some_and(|d| d.eq_ignore_ascii_case(domain))
    })
}

/// Whether `address` is one of `own`, also as a `+tag` sub-address.
pub(crate) fn is_own(own: &[String], address: &str) -> bool {
    let address = address.trim();
    let base = without_tag(address);
    own.iter().any(|a| {
        a.eq_ignore_ascii_case(address)
            || base
                .as_ref()
                .is_some_and(|base| a.eq_ignore_ascii_case(base))
    })
}

fn candidate_match<'a>(
    identities: &'a [SenderIdentity],
    address: &str,
) -> Option<(&'a SenderIdentity, String)> {
    let address = address.trim();
    let direct = sender_identity(identities, address);
    if let Some(exact) = direct.filter(|i| !i.is_wildcard) {
        return Some((exact, address.to_owned()));
    }
    if !valid_sender_address(address) {
        return None;
    }
    if let Some(base) = without_tag(address) {
        return sender_identity(identities, &base)
            .filter(|i| !i.is_wildcard || !address.contains('*'))
            .map(|i| (i, base));
    }
    direct.map(|i| (i, address.to_owned()))
}

/// Across candidates, a concrete match (including a sub-address) wins over
/// the first wildcard.
pub(crate) fn pick<'a, 'b>(
    identities: &'a [SenderIdentity],
    recipients: impl IntoIterator<Item = &'b str>,
) -> Option<(&'a SenderIdentity, String)> {
    let mut wildcard = None;
    for (identity, address) in recipients
        .into_iter()
        .filter_map(|a| candidate_match(identities, a))
    {
        if !identity.is_wildcard {
            return Some((identity, address));
        }
        wildcard.get_or_insert((identity, address));
    }
    wildcard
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

    fn identity(address: &str) -> SenderIdentity {
        SenderIdentity {
            id: None,
            smtp: None,
            sent_folder: None,
            account_id: String::new(),
            address: address.into(),
            sender_name: None,
            reply_to: None,
            bcc: vec![],
            is_wildcard: false,
            signature: Default::default(),
            reply_signature: Default::default(),
            template: vec![],
            hidden: false,
            is_primary: false,
            is_default: false,
        }
    }

    #[test]
    fn concrete_candidates_match_in_order() {
        let own = [identity("me@example.com"), identity("Sales@Example.com")];
        assert_eq!(
            pick(&own, ["me@example.com", "sales@example.com"]).map(|(i, _)| i.address.as_str()),
            Some("me@example.com")
        );
        assert_eq!(
            pick(&own, ["friend@other.org", "x@y.z", "SALES@example.com"])
                .map(|(i, _)| i.address.as_str()),
            Some("Sales@Example.com")
        );
        assert_eq!(pick(&own, ["friend@other.org", "x@y.z"]), None);
    }

    #[test]
    fn a_plus_sub_address_matches_its_base_but_an_exact_alias_wins() {
        let own = [identity("me@example.com"), identity("me+news@example.com")];
        assert_eq!(
            pick(&own, ["me+shop@example.com"]).map(|(i, _)| i.address.as_str()),
            Some("me@example.com")
        );
        assert_eq!(
            pick(&own, ["ME+NEWS@example.com"]).map(|(i, _)| i.address.as_str()),
            Some("me+news@example.com")
        );
        let own = own.map(|i| i.address);
        assert!(is_own(&own, "me+anything@EXAMPLE.com"));
        assert!(!is_own(&own, "+tag@example.com"));
        assert!(!is_own(&own, "someone@example.com"));
        let literal = [identity("ops*desk@example.com")];
        assert_eq!(
            pick(&literal, ["ops*desk+tag@example.com"]).unwrap().1,
            "ops*desk@example.com"
        );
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
