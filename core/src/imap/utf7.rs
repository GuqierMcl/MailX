//! IMAP's modified UTF-7 for mailbox names (RFC 3501 §5.1.3).
//!
//! Printable ASCII stands for itself, `&-` is a literal `&`, and other text is
//! UTF-16BE in base64 using `,` instead of `/`, between `&` and `-`.

/// Encodes a Unicode mailbox name into IMAP modified UTF-7 (RFC 3501 §5.1.3).
pub(crate) fn encode(name: &str) -> String {
    let mut output = String::with_capacity(name.len());
    let mut shifted: Vec<u16> = Vec::new();
    let flush = |shifted: &mut Vec<u16>, output: &mut String| {
        if shifted.is_empty() {
            return;
        }
        output.push('&');
        encode_shifted(shifted, output);
        output.push('-');
        shifted.clear();
    };
    for ch in name.chars() {
        if ch == '&' {
            flush(&mut shifted, &mut output);
            output.push_str("&-");
        } else if matches!(ch, '\u{20}'..='\u{7e}') {
            flush(&mut shifted, &mut output);
            output.push(ch);
        } else {
            let mut units = [0u16; 2];
            shifted.extend_from_slice(ch.encode_utf16(&mut units));
        }
    }
    flush(&mut shifted, &mut output);
    output
}

fn encode_shifted(units: &[u16], output: &mut String) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";
    let mut buffer = 0u32;
    let mut bits = 0u8;
    for &unit in units {
        for byte in unit.to_be_bytes() {
            buffer = (buffer << 8) | u32::from(byte);
            bits += 8;
            while bits >= 6 {
                bits -= 6;
                let index = ((buffer >> bits) & 0x3f) as usize;
                output.push(ALPHABET[index] as char);
            }
        }
    }
    if bits > 0 {
        let index = ((buffer << (6 - bits)) & 0x3f) as usize;
        output.push(ALPHABET[index] as char);
    }
}

/// Decodes a mailbox name; `None` when the name is not valid modified UTF-7,
/// so callers can fall back to the raw name instead of showing garbage.
pub(crate) fn decode(name: &str) -> Option<String> {
    let mut output = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        let shifted = &rest[start + 1..];
        let end = shifted.find('-')?;
        if end == 0 {
            output.push('&');
        } else {
            output.push_str(&decode_shifted(&shifted[..end])?);
        }
        rest = &shifted[end + 1..];
    }
    output.push_str(rest);
    Some(output)
}

fn decode_shifted(encoded: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(encoded.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for character in encoded.bytes() {
        buffer = (buffer << 6) | u32::from(sextet(character)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
        }
    }
    // Leftover bits are padding and must be zero.
    if buffer & ((1 << bits) - 1) != 0 || bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

fn sextet(character: u8) -> Option<u8> {
    match character {
        b'A'..=b'Z' => Some(character - b'A'),
        b'a'..=b'z' => Some(character - b'a' + 26),
        b'0'..=b'9' => Some(character - b'0' + 52),
        b'+' => Some(62),
        b',' => Some(63),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn encodes_names_to_rfc3501_modified_utf7() {
        assert_eq!(encode("INBOX"), "INBOX");
        assert_eq!(encode("已发送"), "&XfJT0ZAB-");
        assert_eq!(encode("草稿箱"), "&g0l6P3ux-");
        assert_eq!(encode("已删除"), "&XfJSIJZk-");
        assert_eq!(encode("垃圾邮件"), "&V4NXPpCuTvY-");
        assert_eq!(encode("Tom & Jerry"), "Tom &- Jerry");
        assert_eq!(encode("😀"), "&2D3eAA-");
        assert_eq!(encode("Projects/日本語"), "Projects/&ZeVnLIqe-");
        assert_eq!(encode("A&B"), "A&-B");
        assert_eq!(encode("&&"), "&-&-");
    }

    #[test]
    fn round_trips_ascii_cjk_ampersands_and_surrogate_pairs() {
        for name in [
            "",
            "Work",
            "Archive 2026",
            "Tom & Jerry",
            "R&D & 测试",
            "已发送",
            "项目/2026-重要",
            "日本語テスト",
            "Folder 😀🚀 Name",
            "Mixed 中文 & English 😀 end",
            "&-",
        ] {
            let encoded = encode(name);
            assert!(
                encoded.is_ascii(),
                "modified UTF-7 must be pure ASCII for {name:?}: {encoded:?}"
            );
            assert_eq!(decode(&encoded).as_deref(), Some(name), "{name:?}");
        }
    }

    #[test]
    fn decodes_names_used_by_real_servers() {
        assert_eq!(decode("INBOX").as_deref(), Some("INBOX"));
        assert_eq!(decode("&XfJT0ZAB-").as_deref(), Some("已发送"));
        assert_eq!(decode("&g0l6P3ux-").as_deref(), Some("草稿箱"));
        assert_eq!(decode("&XfJSIJZk-").as_deref(), Some("已删除"));
        assert_eq!(decode("&V4NXPpCuTvY-").as_deref(), Some("垃圾邮件"));
        assert_eq!(
            decode("[Gmail]/&V4NXPpCuTvY-").as_deref(),
            Some("[Gmail]/垃圾邮件")
        );
        assert_eq!(
            decode("Projects/&ZeVnLIqe-").as_deref(),
            Some("Projects/日本語")
        );
    }

    #[test]
    fn handles_literal_ampersands_and_surrogate_pairs() {
        assert_eq!(decode("Tom &- Jerry").as_deref(), Some("Tom & Jerry"));
        assert_eq!(decode("&2D3eAA-").as_deref(), Some("😀"));
    }

    #[test]
    fn rejects_malformed_names() {
        assert_eq!(decode("&XfJT0ZAB"), None, "unterminated shift");
        assert_eq!(decode("&Xf!-"), None, "character outside the alphabet");
        assert_eq!(decode("&2D0-"), None, "unpaired surrogate");
        assert_eq!(decode("&AB-"), None, "odd byte count");
    }
}
