//! Whether handing an attachment to the system default program could run code.
//!
//! The sender controls the file name, the declared MIME type and the bytes, so
//! any single signal is easy to forge: a program renamed `invoice.pdf` still
//! starts with `MZ`, and a script can claim `application/pdf`. The decision
//! looks at all three, and uses the union of the three desktop platforms rather
//! than branching on the host, so one attachment is judged the same way on
//! every machine.
use serde::{Deserialize, Serialize};

/// How far into the file the format signature is looked for. A PE header sits
/// at an offset stored at 0x3c, so the first bytes are enough.
const SIGNATURE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentRisk {
    /// Nothing suggests the default program would run code.
    None,
    /// A compiled program, library or installer.
    Binary,
    /// A script the default program would interpret.
    Script,
}

impl AttachmentRisk {
    /// True when opening must be confirmed first.
    pub fn is_risky(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Compiled programs and installers of the three desktop platforms.
const BINARY_EXTENSIONS: &[&str] = &[
    "app",
    "appimage",
    "application",
    "appref-ms",
    "bin",
    "chm",
    "com",
    "cpl",
    "deb",
    "diagcab",
    "dll",
    "dmg",
    "exe",
    "gadget",
    "jar",
    "jnlp",
    "lnk",
    "mpkg",
    "msi",
    "msix",
    "msp",
    "msu",
    "pif",
    "pkg",
    "rpm",
    "run",
    "scr",
];

/// Scripts and shortcuts that a file association would execute.
const SCRIPT_EXTENSIONS: &[&str] = &[
    "bat", "cmd", "command", "csh", "desktop", "hta", "inetloc", "inf", "js", "jse", "pl", "ps1",
    "ps2", "psd1", "psm1", "py", "pyw", "rb", "reg", "scf", "scpt", "sh", "terminal", "tool",
    "url", "vbe", "vbs", "webloc", "workflow", "wsf", "wsh", "zsh",
];

const BINARY_MIME_TYPES: &[&str] = &[
    "application/java-archive",
    "application/vnd.apple.installer+xml",
    "application/vnd.debian.binary-package",
    "application/vnd.microsoft.portable-executable",
    "application/x-apple-diskimage",
    "application/x-dosexec",
    "application/x-elf",
    "application/x-executable",
    "application/x-mach-binary",
    "application/x-ms-installer",
    "application/x-ms-shortcut",
    "application/x-msdownload",
    "application/x-msi",
    "application/x-rpm",
    "application/x-sharedlib",
];

const SCRIPT_MIME_TYPES: &[&str] = &[
    "application/javascript",
    "application/x-bat",
    "application/x-csh",
    "application/x-powershell",
    "application/x-sh",
    "application/x-shellscript",
    "text/javascript",
    "text/x-python",
    "text/x-shellscript",
];

/// The risk of opening `bytes` as the attachment named `file_name` and declared
/// `mime_type`. `bytes` is the decoded attachment; only its first
/// [`SIGNATURE_BYTES`] are read.
pub fn attachment_risk(file_name: &str, mime_type: &str, bytes: &[u8]) -> AttachmentRisk {
    let head = &bytes[..bytes.len().min(SIGNATURE_BYTES)];
    [
        signature_risk(head),
        extension_risk(file_name),
        mime_risk(mime_type),
    ]
    .into_iter()
    .fold(AttachmentRisk::None, strongest)
}

/// The stricter of two verdicts; a compiled format wins over a script claim.
fn strongest(current: AttachmentRisk, next: AttachmentRisk) -> AttachmentRisk {
    match (current, next) {
        (AttachmentRisk::Binary, _) | (_, AttachmentRisk::Binary) => AttachmentRisk::Binary,
        (AttachmentRisk::Script, _) | (_, AttachmentRisk::Script) => AttachmentRisk::Script,
        _ => AttachmentRisk::None,
    }
}

fn extension_risk(file_name: &str) -> AttachmentRisk {
    let Some((_, extension)) = file_name.rsplit_once('.') else {
        return AttachmentRisk::None;
    };
    if BINARY_EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
    {
        return AttachmentRisk::Binary;
    }
    if SCRIPT_EXTENSIONS
        .iter()
        .any(|known| extension.eq_ignore_ascii_case(known))
    {
        return AttachmentRisk::Script;
    }
    AttachmentRisk::None
}

fn mime_risk(mime_type: &str) -> AttachmentRisk {
    let base = mime_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if BINARY_MIME_TYPES.contains(&base.as_str()) {
        return AttachmentRisk::Binary;
    }
    if SCRIPT_MIME_TYPES.contains(&base.as_str()) {
        return AttachmentRisk::Script;
    }
    AttachmentRisk::None
}

/// The format signature, which survives a renamed file.
fn signature_risk(head: &[u8]) -> AttachmentRisk {
    if is_portable_executable(head) || head.starts_with(b"\x7fELF") || is_mach_o(head) {
        return AttachmentRisk::Binary;
    }
    // A shebang is a script even when the extension claims something else.
    if head.starts_with(b"#!") {
        return AttachmentRisk::Script;
    }
    AttachmentRisk::None
}

/// A Windows PE image: `MZ` plus a `PE\0\0` header where `e_lfanew` points.
/// Requiring both keeps text that merely starts with those letters from being
/// reported as a program.
fn is_portable_executable(head: &[u8]) -> bool {
    if head.len() < 0x40 || !head.starts_with(b"MZ") {
        return false;
    }
    let offset = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]) as usize;
    head.get(offset..offset.saturating_add(4)) == Some(b"PE\0\0".as_slice())
}

/// Mach-O thin and fat headers, in both byte orders.
fn is_mach_o(head: &[u8]) -> bool {
    let Some(four) = head.get(..4) else {
        return false;
    };
    matches!(
        u32::from_be_bytes([four[0], four[1], four[2], four[3]]),
        0xfeed_face
            | 0xfeed_facf
            | 0xcefa_edfe
            | 0xcffa_edfe
            | 0xcafe_babe
            | 0xcafe_babf
            | 0xbeba_feca
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pe() -> Vec<u8> {
        let mut bytes = vec![0u8; 0x100];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes
    }

    #[test]
    fn ordinary_documents_are_not_risky() {
        for name in ["report.pdf", "notes", "photo.PNG", "archive.tar.gz", ".env"] {
            assert_eq!(
                attachment_risk(name, "application/octet-stream", b"%PDF-1.7"),
                AttachmentRisk::None,
                "{name}"
            );
        }
    }

    #[test]
    fn executable_extensions_are_recognized_case_insensitively() {
        assert_eq!(
            attachment_risk("setup.exe", "application/pdf", b""),
            AttachmentRisk::Binary
        );
        assert_eq!(
            attachment_risk("Install.MSI", "application/pdf", b""),
            AttachmentRisk::Binary
        );
        assert_eq!(
            attachment_risk("deploy.command", "text/plain", b""),
            AttachmentRisk::Script
        );
        assert_eq!(
            attachment_risk("script.sh", "text/plain", b""),
            AttachmentRisk::Script
        );
    }

    #[test]
    fn a_renamed_program_is_caught_by_its_signature() {
        assert_eq!(
            attachment_risk("invoice.pdf", "application/pdf", &pe()),
            AttachmentRisk::Binary
        );
        assert_eq!(
            attachment_risk("invoice.pdf", "application/pdf", b"\x7fELF\x02\x01\x01"),
            AttachmentRisk::Binary
        );
        assert_eq!(
            attachment_risk(
                "invoice.pdf",
                "application/pdf",
                b"\xcf\xfa\xed\xfe\x07\0\0\x01"
            ),
            AttachmentRisk::Binary
        );
        assert_eq!(
            attachment_risk("invoice.pdf", "application/pdf", b"#!/bin/sh\nrm -rf ~\n"),
            AttachmentRisk::Script
        );
    }

    #[test]
    fn a_script_claiming_a_document_type_is_still_risky() {
        assert_eq!(
            attachment_risk("report.pdf", "application/x-msdownload", b"%PDF-1.7"),
            AttachmentRisk::Binary
        );
        assert_eq!(
            attachment_risk("notes", "text/x-shellscript; charset=utf-8", b"echo hi"),
            AttachmentRisk::Script
        );
    }

    #[test]
    fn text_that_merely_starts_with_mz_is_not_a_program() {
        assert_eq!(
            attachment_risk("letter.txt", "text/plain", b"MZ is a nice abbreviation"),
            AttachmentRisk::None
        );
        let mut truncated = vec![0u8; 0x100];
        truncated[..2].copy_from_slice(b"MZ");
        assert_eq!(
            attachment_risk("letter.txt", "text/plain", &truncated),
            AttachmentRisk::None
        );
    }
}
