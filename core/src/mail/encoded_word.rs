//! RFC 2047 encoded words that `mail-parser` leaves undecoded in names.
//!
//! Decoded text is as untrusted as any other sender-chosen name: a caller that
//! needs a safe value, such as a file name, cleans it after decoding.

use std::borrow::Cow;

use mail_parser::parsers::MessageStream;

/// RFC 2047 allows 75 bytes, but real senders put a whole name in one word.
/// The cap keeps a name full of unfinished words from being scanned repeatedly.
pub(crate) const MAX_ENCODED_WORD_BYTES: usize = 2048;

/// Decodes the RFC 2047 encoded word at the start of `value` and returns it with
/// its length. An encoded word is ASCII; anything else is left as it is.
fn decode_encoded_word(value: &str) -> Option<(String, usize)> {
    let bytes = value.as_bytes();
    let word = bytes[..bytes.len().min(MAX_ENCODED_WORD_BYTES)].strip_prefix(b"=")?;
    let mut stream = MessageStream::new(word);
    let decoded = stream.decode_rfc2047()?;
    let length = 1 + stream.offset();
    bytes[..length].is_ascii().then_some((decoded, length))
}

/// Decodes complete encoded words that the MIME parser left in a name. The
/// parser only looks for them after white space, a quote or another word, so it
/// returns `发票2026=?GBK?Q?51=2Ezip?=` as sent and the extension stays hidden.
/// Each call scans left-to-right in a single non-recursive pass and returns
/// `Cow::Borrowed` when no `=?` remains, so repeated calls across read-time
/// repair and `safe_file_name` are idempotent for ordinary single-layer names
/// (while nested encoded words strictly shrink and are still sanitized).
pub(crate) fn decode_leftover_words(name: &str) -> Cow<'_, str> {
    if !name.contains("=?") {
        return Cow::Borrowed(name);
    }
    let mut decoded = String::with_capacity(name.len());
    let mut rest = name;
    let mut after_word = false;
    while let Some(start) = rest.find("=?") {
        let (text, candidate) = rest.split_at(start);
        let word = decode_encoded_word(candidate);
        // White space between two encoded words only separates them.
        let separator = after_word
            && word.is_some()
            && text
                .bytes()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
        if !separator {
            decoded.push_str(text);
        }
        after_word = word.is_some();
        if let Some((value, length)) = word {
            decoded.push_str(&value);
            rest = &candidate[length..];
        } else {
            decoded.push_str("=?");
            rest = &candidate[2..];
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// The display name of a sender or recipient, without surrounding white space.
/// `None` when nothing is left to show.
pub(crate) fn decode_display_name(name: &str) -> Option<String> {
    let decoded = decode_leftover_words(name);
    let name = decoded.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_are_decoded_and_trimmed() {
        for (sent, expected) in [
            ("Example=?UTF-8?B?5a6i5pyN?=", Some("Example客服")),
            ("=?GBK?Q?A?==?UTF-8?B?5a6i5pyN?=", Some("A客服")),
            ("  Lin Xiao ", Some("Lin Xiao")),
            ("林晓", Some("林晓")),
            ("Example=?UTF-8?B?5a6i", Some("Example=?UTF-8?B?5a6i")),
            ("What=?", Some("What=?")),
            ("=?UTF-8?Q?_?=", None),
            (" ", None),
        ] {
            assert_eq!(decode_display_name(sent).as_deref(), expected, "{sent:?}");
        }
    }
}
