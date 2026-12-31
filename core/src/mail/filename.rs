//! File names for saved attachments. The sender chooses the name, so it is
//! treated as hostile: it must never leave the folder the user picked, hide its
//! real extension behind a text direction trick, or name a Windows device.

use std::borrow::Cow;

use mail_parser::parsers::MessageStream;

/// UTF-8 bytes. Common file systems allow 255; the rest is room for a suffix
/// such as " (1)" that a host may add to avoid a clash.
const MAX_NAME_BYTES: usize = 200;
const MAX_EXTENSION_BYTES: usize = 16;
const FALLBACK: &str = "attachment";
/// RFC 2047 allows 75 bytes, but real senders put a whole name in one word.
/// The cap keeps a name full of unfinished words from being scanned repeatedly.
const MAX_ENCODED_WORD_BYTES: usize = 2048;

fn is_unsafe(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        // Text direction controls and invisible characters that can disguise
        // `photo\u{202e}fdp.exe` as `photoexe.pdf`.
        || matches!(
            ch,
            '\u{061c}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
}

fn is_reserved_device(stem: &str) -> bool {
    let stem = stem.trim_end_matches([' ', '.']).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|rest| {
            // The superscript digits are device names to Windows too.
            matches!(
                rest,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// Passive document, media, archive and mail-data extensions that may safely
/// have MIME header-folding whitespace collapsed inside them (e.g. `.pd f` ->
/// `.pdf`). Never include executable, script, installer or active-browser
/// extensions (`.exe`, `.msi`, `.bat`, `.ps1`, `.js`, `.html`, `.svg`, etc.).
const SAFE_PASSIVE_EXTENSIONS: &[&str] = &[
    "pdf", "ofd", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "wps", "et", "dps", "odt", "ods",
    "odp", "pages", "numbers", "key", "rtf", "txt", "csv", "tsv", "md", "json", "xml", "yaml",
    "yml", "ics", "vcf", "eml", "jpg", "jpeg", "png", "gif", "webp", "avif", "heic", "heif", "bmp",
    "tif", "tiff", "ico", "mp3", "wav", "m4a", "flac", "ogg", "mp4", "mov", "avi", "mkv", "webm",
    "zip", "rar", "7z", "gz", "tgz", "bz2", "xz", "tar", "epub",
];

fn mime_essence(mime_type: &str) -> String {
    mime_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

fn extension_matches_mime(ext_lower: &str, mime_type: &str) -> bool {
    let essence = mime_essence(mime_type);
    match essence.as_str() {
        "application/pdf" => ext_lower == "pdf",
        "application/ofd" => ext_lower == "ofd",
        "application/msword" => ext_lower == "doc",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
            ext_lower == "docx"
        }
        "application/vnd.ms-excel" => ext_lower == "xls",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ext_lower == "xlsx",
        "application/vnd.ms-powerpoint" => ext_lower == "ppt",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
            ext_lower == "pptx"
        }
        "application/zip" | "application/x-zip-compressed" => ext_lower == "zip",
        "application/x-rar-compressed" | "application/vnd.rar" => ext_lower == "rar",
        "application/x-7z-compressed" => ext_lower == "7z",
        "application/gzip" | "application/x-gzip" => matches!(ext_lower, "gz" | "tgz"),
        "image/jpeg" => matches!(ext_lower, "jpg" | "jpeg"),
        "image/png" => ext_lower == "png",
        "image/gif" => ext_lower == "gif",
        "image/webp" => ext_lower == "webp",
        "image/avif" => ext_lower == "avif",
        "image/heic" => ext_lower == "heic",
        "image/heif" => ext_lower == "heif",
        "image/bmp" => ext_lower == "bmp",
        "image/x-icon" | "image/vnd.microsoft.icon" => ext_lower == "ico",
        "image/tiff" => matches!(ext_lower, "tif" | "tiff"),
        "text/plain" => matches!(ext_lower, "txt" | "csv" | "md"),
        "text/csv" => ext_lower == "csv",
        "text/calendar" => ext_lower == "ics",
        "message/rfc822" => ext_lower == "eml",
        "application/json" => ext_lower == "json",
        "application/xml" | "text/xml" => ext_lower == "xml",
        _ => false,
    }
}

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
/// One pass on purpose: nested words could otherwise inflate a name.
fn decode_leftover_words(name: &str) -> Cow<'_, str> {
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

/// The attachment name the sender meant, for display and for recognizing its
/// type. It is still untrusted: only `safe_file_name` makes it safe to create.
/// Stored names go through this when read, so a message cached before a repair
/// was added shows the right name without rendering its body again.
pub fn repair_attachment_name(name: &str, mime_type: &str) -> String {
    repair_folded_extension(&decode_leftover_words(name), mime_type)
}

/// Repairs ASCII horizontal whitespace (`' '` / `'\t'`) inserted inside a safe
/// passive file extension by non-compliant MIME header line folding (such as
/// `filename="报告.pd\r\n f"` or an RFC 2047 word followed by folded ASCII `f`).
fn repair_folded_extension(name: &str, mime_type: &str) -> String {
    let trimmed = name.trim_end_matches([' ', '\t']);
    let Some(dot) = trimmed.rfind('.') else {
        return name.to_owned();
    };
    if dot == 0 {
        return name.to_owned();
    }
    let raw_ext = &trimmed[dot + 1..];
    if raw_ext.is_empty()
        || raw_ext.len() > MAX_EXTENSION_BYTES
        || !raw_ext.contains([' ', '\t'])
        || !raw_ext
            .bytes()
            .all(|b| b == b' ' || b == b'\t' || b.is_ascii_alphanumeric())
    {
        return name.to_owned();
    }
    let collapsed: String = raw_ext
        .chars()
        .filter(|&ch| ch != ' ' && ch != '\t')
        .collect();
    if !(2..=8).contains(&collapsed.len()) {
        return name.to_owned();
    }
    let lower = collapsed.to_ascii_lowercase();
    if !SAFE_PASSIVE_EXTENSIONS.contains(&lower.as_str()) {
        return name.to_owned();
    }
    if raw_ext.starts_with([' ', '\t']) && !extension_matches_mime(&lower, mime_type) {
        return name.to_owned();
    }
    format!("{}.{collapsed}", &trimmed[..dot])
}

fn guessed_extension(mime_type: &str) -> Option<&'static str> {
    let essence = mime_essence(mime_type);
    Some(match essence.as_str() {
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/json" => "json",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/heic" => "heic",
        "image/heif" => "heif",
        "image/bmp" => "bmp",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "image/tiff" => "tiff",
        "text/plain" => "txt",
        "text/html" => "html",
        "text/csv" => "csv",
        "message/rfc822" => "eml",
        _ => return None,
    })
}

fn truncate(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// A single path component that is safe to create on Windows, macOS and Linux.
/// `mime_type` only supplies an extension when the sender gave no usable name.
pub fn safe_file_name(name: Option<&str>, mime_type: &str) -> String {
    // Decode first: an encoded word can hide separators and unsafe characters.
    let decoded = decode_leftover_words(name.unwrap_or(""));
    // Only the last component counts, whatever separator the sender used.
    let last = decoded.rsplit(['/', '\\']).next().unwrap_or("");
    let repaired = repair_folded_extension(last, mime_type);
    let cleaned: String = repaired
        .chars()
        .map(|ch| if is_unsafe(ch) { '_' } else { ch })
        .collect();
    // No hidden files, no trailing dots or spaces (Windows drops them silently).
    let cleaned = cleaned.trim_matches([' ', '.']);
    let meaningful = cleaned.chars().any(|ch| !matches!(ch, '_' | ' ' | '.'));
    if cleaned.is_empty() || !meaningful {
        return match guessed_extension(mime_type) {
            Some(extension) => format!("{FALLBACK}.{extension}"),
            None => FALLBACK.to_owned(),
        };
    }
    let (stem, extension) = match cleaned.rfind('.') {
        Some(dot)
            if dot > 0
                && cleaned.len() - dot - 1 > 0
                && cleaned.len() - dot - 1 <= MAX_EXTENSION_BYTES
                && !cleaned[dot + 1..].contains(' ') =>
        {
            (&cleaned[..dot], Some(&cleaned[dot + 1..]))
        }
        _ => (cleaned, None),
    };
    // Device names are reserved with or without an extension (`NUL.txt`).
    let first_label = stem.split('.').next().unwrap_or(stem);
    let prefix = if is_reserved_device(first_label) {
        "_"
    } else {
        ""
    };
    let budget = MAX_NAME_BYTES
        .saturating_sub(prefix.len())
        .saturating_sub(extension.map_or(0, |e| e.len() + 1));
    let stem = truncate(stem, budget).trim_end_matches([' ', '.']);
    let stem = if stem.is_empty() { FALLBACK } else { stem };
    match extension {
        Some(extension) => format!("{prefix}{stem}.{extension}"),
        None => format!("{prefix}{stem}"),
    }
}

/// Appends `.{extension}` unless the name already ends with it. A subject is
/// not a file name, so `报告.pdf` becomes `报告.pdf.eml`: the file holds a
/// message and should open as one.
pub fn ensure_extension(name: String, extension: &str) -> String {
    let suffix = format!(".{extension}");
    if name.to_ascii_lowercase().ends_with(&suffix) {
        name
    } else {
        format!("{name}{suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(value: &str) -> String {
        safe_file_name(Some(value), "application/octet-stream")
    }

    #[test]
    fn ordinary_names_pass_through_unchanged() {
        for plain in [
            "report.pdf",
            "报告 2026 年度.pdf",
            "a.tar.gz",
            "Makefile",
            "x (1).docx",
        ] {
            assert_eq!(name(plain), plain);
        }
    }

    #[test]
    fn only_the_last_path_component_survives_whatever_the_separator() {
        assert_eq!(name("../../etc/passwd"), "passwd");
        assert_eq!(name("..\\..\\Windows\\win.ini"), "win.ini");
        assert_eq!(name("C:\\Users\\a\\b.txt"), "b.txt");
        assert_eq!(name("/abs/path/file.pdf"), "file.pdf");
        assert_eq!(name("dir/"), "attachment");
        assert_eq!(name(".."), "attachment");
        assert_eq!(name("../"), "attachment");
    }

    #[test]
    fn unsafe_characters_become_underscores_and_hidden_or_trailing_dots_go() {
        assert_eq!(name("a<b>c:d\"e|f?g*h.txt"), "a_b_c_d_e_f_g_h.txt");
        assert_eq!(name("line\nbreak\u{0}.txt"), "line_break_.txt");
        assert_eq!(name(".bashrc"), "bashrc");
        assert_eq!(name("report.pdf. . "), "report.pdf");
        assert_eq!(name("   spaced   "), "spaced");
    }

    #[test]
    fn text_direction_tricks_cannot_disguise_the_extension() {
        let tricked = name("invoice\u{202e}fdp.exe");
        assert!(!tricked.contains('\u{202e}'), "{tricked}");
        assert!(tricked.ends_with(".exe"), "{tricked}");
        for control in ['\u{200b}', '\u{200e}', '\u{2066}', '\u{feff}', '\u{061c}'] {
            assert_eq!(name(&format!("a{control}b.txt")), "a_b.txt");
        }
    }

    #[test]
    fn windows_device_names_are_defused_with_or_without_an_extension() {
        for device in [
            "CON",
            "con.txt",
            "NUL",
            "Aux.tar.gz",
            "COM1",
            "lpt9.log",
            "COM¹.txt",
            "CONIN$",
            "prn . txt",
        ] {
            assert!(
                name(device).starts_with('_'),
                "{device} -> {}",
                name(device)
            );
        }
        for fine in ["COM10.txt", "console.txt", "NULL", "CONFIG.sys", "com.txt"] {
            assert_eq!(name(fine), fine);
        }
    }

    #[test]
    fn long_names_are_cut_on_a_character_boundary_and_keep_their_extension() {
        let long = format!("{}.pdf", "报".repeat(500));
        let cut = name(&long);
        assert!(cut.len() <= MAX_NAME_BYTES, "{}", cut.len());
        assert!(cut.ends_with(".pdf"));
        assert!(cut.starts_with('报'));
        let odd_extension = format!("{}.{}", "a".repeat(300), "x".repeat(40));
        assert!(name(&odd_extension).len() <= MAX_NAME_BYTES);
    }

    #[test]
    fn a_missing_or_empty_name_falls_back_with_an_extension_guessed_from_the_type() {
        assert_eq!(safe_file_name(None, "application/pdf"), "attachment.pdf");
        assert_eq!(
            safe_file_name(Some(""), "image/jpeg; name=x"),
            "attachment.jpg"
        );
        assert_eq!(
            safe_file_name(Some("___"), "message/rfc822"),
            "attachment.eml"
        );
        assert_eq!(
            safe_file_name(Some("..."), "application/x-unknown"),
            "attachment"
        );
        assert_eq!(safe_file_name(None, ""), "attachment");
    }

    #[test]
    fn an_exported_name_keeps_exactly_one_extension() {
        for (subject, expected) in [
            ("测试邮件", "测试邮件.eml"),
            ("报告.pdf", "报告.pdf.eml"),
            ("Already.EML", "Already.EML"),
            ("Photo.EmL", "Photo.EmL"),
            ("", "attachment.eml"),
            ("...", "attachment.eml"),
            ("dir/", "attachment.eml"),
            ("../../etc/passwd", "passwd.eml"),
        ] {
            let named = ensure_extension(safe_file_name(Some(subject), "message/rfc822"), "eml");
            assert_eq!(named, expected, "{subject:?}");
        }
        let long = ensure_extension(name(&"报".repeat(500)), "eml");
        assert!(long.ends_with(".eml"), "{}", long.len());
        assert!(long.len() <= MAX_NAME_BYTES + ".eml".len());
    }

    #[test]
    fn every_result_is_a_single_nonempty_component() {
        for hostile in [
            "",
            ".",
            "..",
            "////",
            "\\\\",
            "a/b\\c",
            "\u{202e}",
            "NUL",
            "x".repeat(1000).as_str(),
            "..\u{0}/..",
        ] {
            let result = name(hostile);
            assert!(!result.is_empty());
            assert!(
                !result.contains(['/', '\\', ':', '\u{0}']),
                "{hostile:?} -> {result:?}"
            );
            assert_ne!(result, ".");
            assert_ne!(result, "..");
            assert!(result.len() <= MAX_NAME_BYTES);
        }
    }

    #[test]
    fn encoded_words_glued_to_plain_text_are_decoded() {
        for (sent, expected) in [
            // The invoice mail from #987: no space before the encoded word.
            (
                "中国联通数电发票11 张2026122226=?GBK?Q?517000000934091294=2Ezip?=",
                "中国联通数电发票11 张2026122226517000000934091294.zip",
            ),
            // The same name folded before the word.
            ("发票2026 =?GBK?Q?5170=2Ezip?=", "发票2026 5170.zip"),
            ("发票=?UTF-8?B?5oql5ZGKLnBkZg==?=", "发票报告.pdf"),
            ("a=?utf-8?q?_b=2Etxt?=", "a b.txt"),
            // White space between two words is only a separator.
            ("a=?GBK?Q?51=2Ez?= =?GBK?Q?ip?=", "a51.zip"),
            ("a=?GBK?Q?51=2Ez?=\r\n\t=?GBK?Q?ip?=", "a51.zip"),
            ("a=?GBK?Q?51?= b=?GBK?Q?=2Ezip?=", "a51 b.zip"),
            // Folding inside the extension is still repaired after decoding.
            ("发票=?GBK?Q?51=2Epd?= f", "发票51.pdf"),
        ] {
            assert_eq!(
                repair_attachment_name(sent, "application/octet-stream"),
                expected,
                "{sent:?}"
            );
            assert_eq!(name(sent), expected, "{sent:?}");
        }
    }

    #[test]
    fn incomplete_or_invalid_encoded_words_stay_as_sent() {
        let oversized = format!("a=?GBK?Q?{}?=", "x".repeat(MAX_ENCODED_WORD_BYTES));
        for sent in [
            "a=?b.txt",
            "a=?GBK?Q?51=2Ezip",
            "a=?GBK?Q?=ZZ?=.txt",
            "a=?GBK?X?51?=.txt",
            "a=?GBK?Q?发票=2Ezip?=",
            "=?=?=?",
            "报告 2026.pdf",
            oversized.as_str(),
        ] {
            assert_eq!(
                repair_attachment_name(sent, "application/octet-stream"),
                sent
            );
        }
        // An invalid word does not hide a valid one after it.
        assert_eq!(name("a=?b=?GBK?Q?51=2Ezip?="), "a=_b51.zip");
        // Decoding happens once, so nested words cannot inflate a name.
        assert_eq!(
            repair_attachment_name(
                "a=?UTF-8?Q?=3D=3FUTF-8=3FQ=3Fb=3F=3D?=",
                "application/octet-stream"
            ),
            "a=?UTF-8?Q?b?="
        );
    }

    #[test]
    fn decoded_words_are_cleaned_like_any_other_name() {
        for (sent, expected) in [
            // Path separators and a drive letter.
            ("a=?UTF-8?Q?=2E=2E=2Fx=2Eexe?=", "x.exe"),
            ("a=?UTF-8?Q?C=3A=5Cx=2Eexe?=", "x.exe"),
            ("a=?UTF-8?Q?=E2=80=AEfdp=2Eexe?=", "a_fdp.exe"),
            ("a/=?UTF-8?Q?NUL=2Etxt?=", "_NUL.txt"),
            ("a=?UTF-8?Q?=00=0D=0A=2Etxt?=", "a___.txt"),
            // A `/` in the Base64 text is not a path separator.
            ("a=?UTF-8?B?Pz8/LnppcA==?=", "a___.zip"),
        ] {
            assert_eq!(name(sent), expected, "{sent:?}");
        }
    }

    #[test]
    fn folded_passive_extensions_are_repaired_without_escalating_active_types() {
        assert_eq!(
            repair_folded_extension("某某报告.pd f", "application/pdf"),
            "某某报告.pdf"
        );
        assert_eq!(
            repair_folded_extension("某某报告.PD F", "application/octet-stream"),
            "某某报告.PDF"
        );
        assert_eq!(
            repair_folded_extension("某某报告.\tpdf", "application/pdf"),
            "某某报告.pdf"
        );
        assert_eq!(
            repair_folded_extension("合同 2026.doc x", "application/octet-stream"),
            "合同 2026.docx"
        );
        assert_eq!(
            repair_folded_extension("电子发票.of d", "application/octet-stream"),
            "电子发票.ofd"
        );
        assert_eq!(
            safe_file_name(Some("报告 2026 年度.pd f"), "application/pdf"),
            "报告 2026 年度.pdf"
        );

        // Non-extension dotted text and active/executable extensions stay untouched.
        for (input, mime) in [
            ("Dr. John", "application/octet-stream"),
            ("v1.2 final", "application/octet-stream"),
            ("报告. pdf", "application/octet-stream"),
            ("invoice.ex e", "application/octet-stream"),
            ("page.ht ml", "text/html"),
            ("icon.sv g", "image/svg+xml"),
            ("installer.ms i", "application/octet-stream"),
            (".pd f", "application/pdf"),
        ] {
            assert_eq!(repair_folded_extension(input, mime), input, "{input:?}");
        }
    }
}
