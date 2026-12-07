//! Link classification and clipboard-safe targets for a bound body link.
//!
//! Both hosts resolve the real address behind a `/link/{n}` slot before doing
//! anything with it: the desktop host writes it to the system clipboard or hands
//! it to the opener, and the web host returns it to the page, which has no
//! clipboard access to the pristine address otherwise. Keeping the `mailto:`
//! rules here means the two hosts cannot disagree about what "copy this link"
//! puts on the clipboard.
//!
//! Nothing here reads a document token or performs I/O.

use serde::Serialize;

/// How a body link should be presented: a web address opens, a mail address
/// composes and copies as a bare address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkKind {
    Web,
    Mailto,
}

pub fn is_mailto(url: &str) -> bool {
    url.get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mailto:"))
}

/// Percent-decodes one `mailto:` segment, dropping control characters and
/// surrounding whitespace. A malformed escape is kept verbatim rather than
/// rejecting the whole link: senders emit broken encodings constantly.
fn clean_segment(raw: &str) -> String {
    String::from_utf8_lossy(&percent_decode_lossy(raw))
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn percent_decode_lossy(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    out
}

/// The bare address a `mailto:` link points at, preferring the path and falling
/// back to a `to=` query parameter. `None` for a web link or a `mailto:` with no
/// address at all, such as a share link that only carries a subject.
pub fn mailto_copy_address(url: &str) -> Option<String> {
    if !is_mailto(url) {
        return None;
    }
    let after_scheme = &url[7..];
    let without_hash = after_scheme.split('#').next().unwrap_or("");
    let (path, query) = without_hash.split_once('?').unwrap_or((without_hash, ""));
    let decoded_path = clean_segment(path);
    if !decoded_path.is_empty() {
        return Some(decoded_path);
    }
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = part.split_once('=').unwrap_or((part, ""));
        if !clean_segment(raw_key).eq_ignore_ascii_case("to") {
            continue;
        }
        let decoded_to = clean_segment(raw_value);
        if !decoded_to.is_empty() {
            return Some(decoded_to);
        }
    }
    None
}

pub fn link_kind(url: &str) -> LinkKind {
    if mailto_copy_address(url).is_some() {
        LinkKind::Mailto
    } else {
        LinkKind::Web
    }
}

/// What "copy link" must put on the clipboard. Never the internal
/// `mailx-body` / body-origin address or the document token, because the caller
/// always resolves the real target first; a `mailto:` link copies as a bare
/// address so it can be pasted into an address field.
pub fn copyable_link_target(url: &str) -> String {
    if !is_mailto(url) {
        return url.to_owned();
    }
    mailto_copy_address(url).unwrap_or_else(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_web_and_mail_links() {
        assert_eq!(link_kind("https://example.com/a"), LinkKind::Web);
        assert_eq!(link_kind("MAILTO:user@example.com"), LinkKind::Mailto);
        assert_eq!(
            link_kind("mailto:?to=alice%40example.com&subject=Hi"),
            LinkKind::Mailto
        );
        // A share link with no address is still only a web target.
        assert_eq!(link_kind("mailto:?subject=Share"), LinkKind::Web);
    }

    #[test]
    fn copies_a_web_link_verbatim() {
        assert_eq!(
            copyable_link_target("https://example.com/path?a=1"),
            "https://example.com/path?a=1"
        );
    }

    #[test]
    fn copies_a_mail_link_as_its_bare_address() {
        assert_eq!(
            copyable_link_target("MAILTO:%20alice@example.com%20?subject=Hi#frag"),
            "alice@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:alice%0A@example.com"),
            "alice@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:alice@example.com,bob@example.com?cc=c@example.com"),
            "alice@example.com,bob@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:?subject=Share"),
            "mailto:?subject=Share",
            "a link with no address stays a web target"
        );
    }

    #[test]
    fn keeps_a_malformed_escape_instead_of_dropping_the_link() {
        assert_eq!(
            copyable_link_target("mailto:alice%zz@example.com"),
            "alice%zz@example.com"
        );
        assert_eq!(
            copyable_link_target("mailto:%E4%BD%A0@example.com"),
            "你@example.com"
        );
    }
}
