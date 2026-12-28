//! Certificates that fail verification on IMAP and SMTP connections.
//!
//! The operating system decides whether a certificate is trusted. When it
//! refuses, the presented end-entity certificate is described so the user can
//! decide whether to trust exactly that certificate for one account endpoint.
//! A trusted certificate is remembered by its SHA-256 fingerprint; any other
//! certificate, including a renewal, is refused again.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;

/// Most names and characters kept from a certificate. Its content comes from
/// the server and is shown to the user, never interpreted.
const MAX_NAMES: usize = 20;
const MAX_TEXT_CHARS: usize = 256;

/// SHA-256 fingerprint of a DER certificate. Boxed so an absent pin costs a
/// login no more than a pointer.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CertificatePin(Box<[u8; 32]>);

impl CertificatePin {
    pub(crate) fn of(der: &[u8]) -> Self {
        Self(Box::new(Sha256::digest(der).into()))
    }

    /// Accepts the stored form: 64 lower-case hexadecimal characters.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        if text.len() != 64
            || !text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        let mut bytes = [0; 32];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(Self(Box::new(bytes)))
    }

    pub(crate) fn to_hex(&self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

impl fmt::Debug for CertificatePin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "CertificatePin({})", self.to_hex())
    }
}

/// Why the operating system refused the certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum CertificateProblem {
    /// The certificate does not name the server address that was dialled.
    NameMismatch,
    Expired,
    NotYetValid,
    /// Self-signed, or signed by an authority the system does not trust.
    UntrustedIssuer,
    /// Withdrawn by its issuer. Trusting it needs the strongest warning.
    Revoked,
    /// Its signature does not verify. Trusting it needs the strongest warning.
    BadSignature,
    /// Not issued for server authentication, or carries a requirement the
    /// system cannot honour. Trusting it needs the strongest warning.
    WrongPurpose,
    Other,
}

impl CertificateProblem {
    /// Problems that indicate tampering or a withdrawn/misused certificate
    /// rather than a transient rotation or captive portal.
    pub const fn is_serious(self) -> bool {
        matches!(
            self,
            Self::Revoked | Self::BadSignature | Self::WrongPurpose
        )
    }
}

/// The certificate a server presented and why it was refused. Every text
/// field comes from the server; it is shown as plain text and never logged.
#[derive(Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CertificateDetails {
    pub problem: CertificateProblem,
    pub subject: String,
    pub issuer: String,
    /// DNS names and IP addresses the certificate is valid for.
    pub names: Vec<String>,
    /// RFC 3339; empty when the certificate cannot be parsed.
    pub not_before: String,
    pub not_after: String,
    pub self_signed: bool,
    /// Lower-case hexadecimal SHA-256 of the DER certificate.
    pub sha256: String,
}

impl fmt::Debug for CertificateDetails {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Peer names stay out of diagnostics, like other TLS failures.
        formatter
            .debug_struct("CertificateDetails")
            .field("problem", &self.problem)
            .finish_non_exhaustive()
    }
}

impl CertificateDetails {
    pub(crate) fn describe(der: &[u8], problem: CertificateProblem) -> Self {
        let sha256 = CertificatePin::of(der).to_hex();
        let Ok((_, certificate)) = x509_parser::parse_x509_certificate(der) else {
            return Self {
                problem,
                subject: String::new(),
                issuer: String::new(),
                names: Vec::new(),
                not_before: String::new(),
                not_after: String::new(),
                self_signed: false,
                sha256,
            };
        };
        let mut names = Vec::new();
        if let Ok(Some(extension)) = certificate.subject_alternative_name() {
            for name in &extension.value.general_names {
                let text = match name {
                    x509_parser::extensions::GeneralName::DNSName(name) => clean(name),
                    x509_parser::extensions::GeneralName::IPAddress(bytes) => {
                        match <[u8; 4]>::try_from(*bytes) {
                            Ok(v4) => std::net::Ipv4Addr::from(v4).to_string(),
                            Err(_) => match <[u8; 16]>::try_from(*bytes) {
                                Ok(v6) => std::net::Ipv6Addr::from(v6).to_string(),
                                Err(_) => continue,
                            },
                        }
                    }
                    _ => continue,
                };
                if names.len() == MAX_NAMES {
                    break;
                }
                names.push(text);
            }
        }
        let time = |time: x509_parser::time::ASN1Time| {
            chrono::DateTime::from_timestamp(time.timestamp(), 0)
                .map(|time| time.to_rfc3339())
                .unwrap_or_default()
        };
        let subject = clean(&certificate.subject().to_string());
        let issuer = clean(&certificate.issuer().to_string());
        let self_signed = certificate.subject() == certificate.issuer();
        // A generic refusal is explained by what the certificate itself shows.
        let problem = match problem {
            CertificateProblem::Other => {
                let now = x509_parser::time::ASN1Time::now();
                let validity = certificate.validity();
                if validity.not_after < now {
                    CertificateProblem::Expired
                } else if validity.not_before > now {
                    CertificateProblem::NotYetValid
                } else if self_signed {
                    CertificateProblem::UntrustedIssuer
                } else {
                    CertificateProblem::Other
                }
            }
            known => known,
        };
        Self {
            problem,
            self_signed,
            subject,
            issuer,
            names,
            not_before: time(certificate.validity().not_before),
            not_after: time(certificate.validity().not_after),
            sha256,
        }
    }
}

/// Describes a leaf certificate that the operating system TLS stack refused on
/// a fallback connection. Returns `None` when the DER bytes cannot be parsed
/// (so unparsable certificates are never offered for trust), or when
/// `reject_if_verified` is `true` and `verifier` itself trusts the leaf for
/// `host` (e.g. a transient drop on an unpinned handshake to a valid server).
pub(super) fn describe_platform_rejected(
    der: &[u8],
    host: &str,
    verifier: Option<&dyn ServerCertVerifier>,
    reject_if_verified: bool,
) -> Option<CertificateDetails> {
    let (_, certificate) = x509_parser::parse_x509_certificate(der).ok()?;
    let problem = classify_platform_problem(&certificate, der, host, verifier, reject_if_verified)?;
    Some(CertificateDetails::describe(der, problem))
}

fn classify_platform_problem(
    certificate: &x509_parser::certificate::X509Certificate<'_>,
    der: &[u8],
    host: &str,
    verifier: Option<&dyn ServerCertVerifier>,
    reject_if_verified: bool,
) -> Option<CertificateProblem> {
    // Check serious problems first so a revoked, badly signed or wrong-purpose
    // certificate is never downgraded to a milder warning.
    if let Ok(Some(eku)) = certificate.extended_key_usage()
        && !eku.value.any
        && !eku.value.server_auth
    {
        return Some(CertificateProblem::WrongPurpose);
    }
    let host = super::bare_host(host);
    // Only take serious findings (or an outright `Ok`) from the platform
    // verifier here: `native_tls` only exposes the leaf certificate without
    // intermediates, so `UnknownIssuer` against an empty intermediate list
    // would falsely flag valid public CAs.
    if let Some(verifier) = verifier
        && let Ok(server_name) = ServerName::try_from(host.to_owned())
    {
        match verifier.verify_server_cert(
            &CertificateDer::from(der),
            &[],
            &server_name,
            &[],
            UnixTime::now(),
        ) {
            Ok(_) if reject_if_verified => return None,
            Err(rustls::Error::InvalidCertificate(cert_error)) => {
                if let Some(
                    serious @ (CertificateProblem::Revoked
                    | CertificateProblem::BadSignature
                    | CertificateProblem::WrongPurpose),
                ) = problem_of(&cert_error)
                {
                    return Some(serious);
                }
            }
            _ => {}
        }
    }
    let now = x509_parser::time::ASN1Time::now();
    let validity = certificate.validity();
    if validity.not_after < now {
        return Some(CertificateProblem::Expired);
    }
    if validity.not_before > now {
        return Some(CertificateProblem::NotYetValid);
    }
    if !certificate_matches_host(certificate, host) {
        return Some(CertificateProblem::NameMismatch);
    }
    Some(CertificateProblem::Other)
}

fn certificate_matches_host(
    certificate: &x509_parser::certificate::X509Certificate<'_>,
    host: &str,
) -> bool {
    let host = super::bare_host(host);
    if host.is_empty() {
        return false;
    }
    if let Ok(target_ip) = host.parse::<std::net::IpAddr>() {
        let target_ip = target_ip.to_canonical();
        let Ok(Some(san)) = certificate.subject_alternative_name() else {
            return false;
        };
        return san.value.general_names.iter().any(|name| match name {
            x509_parser::extensions::GeneralName::IPAddress(bytes) => {
                let parsed = match bytes.len() {
                    4 => <[u8; 4]>::try_from(*bytes)
                        .ok()
                        .map(|octets| std::net::IpAddr::V4(std::net::Ipv4Addr::from(octets))),
                    16 => <[u8; 16]>::try_from(*bytes)
                        .ok()
                        .map(|octets| std::net::IpAddr::V6(std::net::Ipv6Addr::from(octets))),
                    _ => None,
                };
                parsed.is_some_and(|ip| ip.to_canonical() == target_ip)
            }
            _ => false,
        });
    }

    let mut has_san_names = false;
    if let Ok(Some(san)) = certificate.subject_alternative_name() {
        for name in &san.value.general_names {
            match name {
                x509_parser::extensions::GeneralName::DNSName(pattern) => {
                    has_san_names = true;
                    if dns_name_matches(pattern, host) {
                        return true;
                    }
                }
                x509_parser::extensions::GeneralName::IPAddress(_) => {
                    has_san_names = true;
                }
                _ => {}
            }
        }
    }
    if has_san_names {
        return false;
    }
    certificate
        .subject()
        .iter_common_name()
        .filter_map(|cn| cn.as_str().ok())
        .any(|cn| dns_name_matches(cn, host))
}

fn dns_name_matches(pattern: &str, host: &str) -> bool {
    let pattern = pattern.trim_end_matches('.');
    let host = host.trim_end_matches('.');
    if pattern.is_empty()
        || host.is_empty()
        || pattern.starts_with('.')
        || host.starts_with('.')
        || pattern.contains("..")
        || host.contains("..")
    {
        return false;
    }
    if pattern.eq_ignore_ascii_case(host) {
        return true;
    }
    let Some(suffix) = pattern.strip_prefix('*') else {
        return false;
    };
    if !suffix.starts_with('.')
        || !suffix[1..].contains('.')
        || suffix.contains('*')
        || host.len() <= suffix.len()
    {
        return false;
    }
    let split = host.len() - suffix.len();
    if !host.is_char_boundary(split) {
        return false;
    }
    let (prefix, rest) = host.split_at(split);
    !prefix.is_empty() && !prefix.contains('.') && rest.eq_ignore_ascii_case(suffix)
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(MAX_TEXT_CHARS)
        .collect()
}

/// Names the certificate error the user is asked about. Custom servers are
/// the user's decision, so every certificate that can be shown may be
/// trusted; revoked, badly signed and wrong-purpose ones are named so the
/// interface can warn hardest. Only a certificate that does not parse is
/// never offered. The macOS verifier reports self-signed and expired
/// certificates as `Other`; [`CertificateDetails::describe`] then reads the
/// real problem from the certificate.
fn problem_of(error: &CertificateError) -> Option<CertificateProblem> {
    use CertificateError as E;
    Some(match error {
        // Nothing meaningful can be shown about a certificate that does not parse.
        E::BadEncoding => return None,
        E::NotValidForName | E::NotValidForNameContext { .. } => CertificateProblem::NameMismatch,
        E::Expired | E::ExpiredContext { .. } => CertificateProblem::Expired,
        E::NotValidYet | E::NotValidYetContext { .. } => CertificateProblem::NotYetValid,
        E::UnknownIssuer => CertificateProblem::UntrustedIssuer,
        E::Revoked => CertificateProblem::Revoked,
        E::BadSignature
        | E::UnsupportedSignatureAlgorithmContext { .. }
        | E::UnsupportedSignatureAlgorithmForPublicKeyContext { .. } => {
            CertificateProblem::BadSignature
        }
        E::InvalidPurpose | E::InvalidPurposeContext { .. } | E::UnhandledCriticalExtension => {
            CertificateProblem::WrongPurpose
        }
        _ => CertificateProblem::Other,
    })
}

/// Whether a TLS 1.2 / 1.3 handshake signature verification error indicates
/// that `rustls` (`webpki` / `ring`) cannot process the server's certificate or
/// signature algorithm (for example X.509 v1, RSA < 2048 bits, ECDSA P-521,
/// non-strict DER, or an unadvertised legacy signature scheme such as SHA-1)
/// even though certificate trust verification already succeeded.
fn is_signature_stack_incompatible(error: &rustls::Error) -> bool {
    matches!(
        error,
        rustls::Error::InvalidCertificate(_)
            | rustls::Error::PeerIncompatible(_)
            | rustls::Error::PeerMisbehaved(
                rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme
            )
    )
}

/// Delegates every decision to `inner`, except that a certificate refused by
/// `inner` is accepted when its fingerprint equals `pin`. Otherwise the
/// refused certificate is recorded so the caller can describe it.
///
/// Also records when certificate trust succeeded (via the system store or an
/// exact `pin`) yet `rustls` subsequently rejected the handshake signature due
/// to `webpki` / `ring` certificate or algorithm limits, so the caller can
/// fall back once to the platform TLS stack where OS signature verification
/// and exact pin checking still apply.
#[derive(Debug)]
pub(super) struct MailVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    pin: Option<CertificatePin>,
    rejected: Mutex<Option<CertificateDetails>>,
    signature_incompatible: AtomicBool,
}

impl MailVerifier {
    pub(super) fn new(inner: Arc<dyn ServerCertVerifier>, pin: Option<CertificatePin>) -> Self {
        Self {
            inner,
            pin,
            rejected: Mutex::new(None),
            signature_incompatible: AtomicBool::new(false),
        }
    }

    pub(super) fn take_rejected(&self) -> Option<CertificateDetails> {
        self.rejected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub(super) fn signature_incompatible(&self) -> bool {
        self.signature_incompatible.load(Ordering::Relaxed)
    }
}

impl ServerCertVerifier for MailVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let error = match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => return Ok(verified),
            Err(error) => error,
        };
        let rustls::Error::InvalidCertificate(certificate_error) = &error else {
            return Err(error);
        };
        let Some(problem) = problem_of(certificate_error) else {
            return Err(error);
        };
        if self.pin.as_ref() == Some(&CertificatePin::of(end_entity.as_ref())) {
            return Ok(ServerCertVerified::assertion());
        }
        *self
            .rejected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some(CertificateDetails::describe(end_entity.as_ref(), problem));
        Err(error)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let result = self.inner.verify_tls12_signature(message, cert, dss);
        if let Err(error) = &result
            && is_signature_stack_incompatible(error)
        {
            self.signature_incompatible.store(true, Ordering::Relaxed);
        }
        result
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let result = self.inner.verify_tls13_signature(message, cert, dss);
        if let Err(error) = &result
            && is_signature_stack_incompatible(error)
        {
            self.signature_incompatible.store(true, Ordering::Relaxed);
        }
        result
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_round_trip_only_in_their_stored_form() {
        let pin = CertificatePin::of(b"certificate");
        assert_eq!(CertificatePin::parse(&pin.to_hex()), Some(pin.clone()));
        for text in [
            "",
            "abc",
            &pin.to_hex().to_ascii_uppercase(),
            &format!("{}0", pin.to_hex()),
            &format!("{}g", &pin.to_hex()[..63]),
        ] {
            assert_eq!(CertificatePin::parse(text), None, "{text}");
        }
    }

    #[test]
    fn details_describe_the_presented_certificate_and_redact_debug_output() {
        let key = rcgen::generate_simple_self_signed(vec![
            "*.example.test".to_owned(),
            "192.0.2.7".to_owned(),
        ])
        .unwrap();
        let der = key.cert.der().to_vec();
        // A generic system refusal of a self-signed certificate is explained.
        let generic = CertificateDetails::describe(&der, CertificateProblem::Other);
        assert_eq!(generic.problem, CertificateProblem::UntrustedIssuer);
        let details = CertificateDetails::describe(&der, CertificateProblem::NameMismatch);
        assert_eq!(details.names, ["*.example.test", "192.0.2.7"]);
        assert!(details.self_signed);
        assert_eq!(details.sha256, CertificatePin::of(&der).to_hex());
        assert!(!details.not_after.is_empty());
        assert!(!format!("{details:?}").contains("example.test"));

        let garbage = CertificateDetails::describe(b"not a certificate", CertificateProblem::Other);
        assert!(garbage.subject.is_empty() && garbage.names.is_empty());
        assert_eq!(garbage.sha256.len(), 64);
    }

    #[test]
    fn every_parsable_certificate_problem_can_be_trusted_and_is_named() {
        assert_eq!(
            problem_of(&CertificateError::NotValidForName),
            Some(CertificateProblem::NameMismatch)
        );
        assert_eq!(
            problem_of(&CertificateError::UnknownIssuer),
            Some(CertificateProblem::UntrustedIssuer)
        );
        assert_eq!(problem_of(&CertificateError::BadEncoding), None);
        // Serious problems stay the user's decision, labelled as such.
        assert_eq!(
            problem_of(&CertificateError::Revoked),
            Some(CertificateProblem::Revoked)
        );
        assert_eq!(
            problem_of(&CertificateError::BadSignature),
            Some(CertificateProblem::BadSignature)
        );
        assert_eq!(
            problem_of(&CertificateError::InvalidPurpose),
            Some(CertificateProblem::WrongPurpose)
        );
        assert_eq!(
            problem_of(&CertificateError::ApplicationVerificationFailure),
            Some(CertificateProblem::Other)
        );
    }

    #[test]
    fn platform_rejected_certificates_classify_name_dates_purpose_and_unparsable_der() {
        use chrono::{Datelike, Duration as ChronoDuration, Utc};

        let ymd = |offset_days: i64| {
            let date = (Utc::now() + ChronoDuration::days(offset_days)).date_naive();
            rcgen::date_time_ymd(date.year(), date.month() as u8, date.day() as u8)
        };
        let make_cert = |sans: Vec<String>,
                         cn: &str,
                         not_before_days: i64,
                         not_after_days: i64,
                         ekus: Vec<rcgen::ExtendedKeyUsagePurpose>,
                         signed_by_ca: bool| {
            let mut params = rcgen::CertificateParams::new(sans).unwrap();
            params.distinguished_name = {
                let mut dn = rcgen::DistinguishedName::new();
                dn.push(rcgen::DnType::CommonName, cn);
                dn
            };
            params.not_before = ymd(not_before_days);
            params.not_after = ymd(not_after_days);
            params.extended_key_usages = ekus;
            let key = rcgen::KeyPair::generate().unwrap();
            if signed_by_ca {
                let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
                ca_params.distinguished_name = {
                    let mut dn = rcgen::DistinguishedName::new();
                    dn.push(rcgen::DnType::CommonName, "Example Root CA");
                    dn
                };
                ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
                let ca_key = rcgen::KeyPair::generate().unwrap();
                let issuer = rcgen::Issuer::new(ca_params, ca_key);
                params.signed_by(&key, &issuer).unwrap().der().to_vec()
            } else {
                params.self_signed(&key).unwrap().der().to_vec()
            }
        };

        // Wildcard provider certificate served on a customer CNAME -> NameMismatch.
        let hosted_der = make_cert(
            vec!["*.global-mail.cn".into(), "global-mail.cn".into()],
            "*.global-mail.cn",
            -7,
            30,
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
            true,
        );
        let mismatch =
            describe_platform_rejected(&hosted_der, "imap.infox.com.cn", None, true).unwrap();
        assert_eq!(mismatch.problem, CertificateProblem::NameMismatch);
        assert_eq!(mismatch.names, ["*.global-mail.cn", "global-mail.cn"]);
        assert!(!mismatch.self_signed);

        // Matching wildcard host (single label) -> not NameMismatch, stays Other for CA-signed.
        let matched =
            describe_platform_rejected(&hosted_der, "IMAP-U.global-mail.cn.", None, true).unwrap();
        assert_eq!(matched.problem, CertificateProblem::Other);

        // Multi-level subdomain does not match single-label wildcard.
        let deep =
            describe_platform_rejected(&hosted_der, "a.b.global-mail.cn", None, true).unwrap();
        assert_eq!(deep.problem, CertificateProblem::NameMismatch);

        // SAN takes precedence over a matching CN when SAN entries exist.
        let san_overrides_cn = make_cert(
            vec!["other.example.test".into()],
            "imap.example.test",
            -7,
            30,
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
            true,
        );
        assert_eq!(
            describe_platform_rejected(&san_overrides_cn, "imap.example.test", None, true)
                .unwrap()
                .problem,
            CertificateProblem::NameMismatch
        );

        // Legacy certificate without SAN falls back to CN.
        let cn_only = make_cert(
            Vec::new(),
            "imap.legacy.test",
            -7,
            30,
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
            false,
        );
        assert_eq!(
            describe_platform_rejected(&cn_only, "imap.legacy.test", None, true)
                .unwrap()
                .problem,
            CertificateProblem::UntrustedIssuer
        );
        assert_eq!(
            describe_platform_rejected(&cn_only, "other.legacy.test", None, true)
                .unwrap()
                .problem,
            CertificateProblem::NameMismatch
        );

        // Top-level, partial, multi-wildcard patterns and non-ASCII hosts never match or panic.
        assert!(!dns_name_matches("*.cn", "imap.cn"));
        assert!(!dns_name_matches("a*.example.com", "ab.example.com"));
        assert!(!dns_name_matches("*.*.example.com", "a.b.example.com"));
        assert!(!dns_name_matches("*.example.com", "测试测试test.com"));

        // IP literal only matches IP SAN (IPv4 and IPv6), never DNS or CN.
        let ip_cert = make_cert(
            vec!["192.0.2.7".into(), "2001:db8::1".into()],
            "192.0.2.9",
            -7,
            30,
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
            false,
        );
        assert_eq!(
            describe_platform_rejected(&ip_cert, "192.0.2.7", None, true)
                .unwrap()
                .problem,
            CertificateProblem::UntrustedIssuer
        );
        assert_eq!(
            describe_platform_rejected(&ip_cert, "[2001:db8::1]", None, true)
                .unwrap()
                .problem,
            CertificateProblem::UntrustedIssuer
        );
        assert_eq!(
            describe_platform_rejected(&ip_cert, "192.0.2.9", None, true)
                .unwrap()
                .problem,
            CertificateProblem::NameMismatch
        );

        // Expired, NotYetValid, WrongPurpose (clientAuth-only EKU), and unparsable DER.
        let expired = make_cert(
            vec!["imap.example.test".into()],
            "imap.example.test",
            -30,
            -2,
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
            false,
        );
        assert_eq!(
            describe_platform_rejected(&expired, "imap.example.test", None, true)
                .unwrap()
                .problem,
            CertificateProblem::Expired
        );
        let future = make_cert(
            vec!["imap.example.test".into()],
            "imap.example.test",
            5,
            30,
            vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth],
            false,
        );
        assert_eq!(
            describe_platform_rejected(&future, "imap.example.test", None, true)
                .unwrap()
                .problem,
            CertificateProblem::NotYetValid
        );
        let wrong_purpose = make_cert(
            vec!["imap.example.test".into()],
            "imap.example.test",
            -7,
            30,
            vec![rcgen::ExtendedKeyUsagePurpose::ClientAuth],
            false,
        );
        assert_eq!(
            describe_platform_rejected(&wrong_purpose, "other.example.test", None, true)
                .unwrap()
                .problem,
            CertificateProblem::WrongPurpose
        );
        assert!(
            describe_platform_rejected(b"not-a-certificate", "imap.example.test", None, true)
                .is_none()
        );

        // Serious verifier error (e.g. Revoked) overrides milder host/date classification,
        // and an outright verifier `Ok` returns `None` when `reject_if_verified` is true
        // (avoiding a fake certificate error on a transient handshake drop) while still
        // returning `Other` when `reject_if_verified` is false (pinned cert rotation).
        #[derive(Debug)]
        struct ScriptedVerifier(Result<(), CertificateError>);
        impl ServerCertVerifier for ScriptedVerifier {
            fn verify_server_cert(
                &self,
                _: &CertificateDer<'_>,
                _: &[CertificateDer<'_>],
                _: &ServerName<'_>,
                _: &[u8],
                _: UnixTime,
            ) -> Result<ServerCertVerified, rustls::Error> {
                match &self.0 {
                    Ok(()) => Ok(ServerCertVerified::assertion()),
                    Err(error) => Err(rustls::Error::InvalidCertificate(error.clone())),
                }
            }
            fn verify_tls12_signature(
                &self,
                _: &[u8],
                _: &CertificateDer<'_>,
                _: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                unreachable!()
            }
            fn verify_tls13_signature(
                &self,
                _: &[u8],
                _: &CertificateDer<'_>,
                _: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                unreachable!()
            }
            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                Vec::new()
            }
        }
        assert_eq!(
            describe_platform_rejected(
                &hosted_der,
                "imap.infox.com.cn",
                Some(&ScriptedVerifier(Err(CertificateError::Revoked))),
                true,
            )
            .unwrap()
            .problem,
            CertificateProblem::Revoked
        );
        assert!(
            describe_platform_rejected(
                &hosted_der,
                "imap.global-mail.cn",
                Some(&ScriptedVerifier(Ok(()))),
                true,
            )
            .is_none()
        );
        assert_eq!(
            describe_platform_rejected(
                &hosted_der,
                "imap.global-mail.cn",
                Some(&ScriptedVerifier(Ok(()))),
                false,
            )
            .unwrap()
            .problem,
            CertificateProblem::Other
        );
    }

    #[test]
    fn signature_stack_incompatibility_matches_only_expected_errors() {
        for error in [
            rustls::Error::InvalidCertificate(CertificateError::BadSignature),
            rustls::Error::InvalidCertificate(CertificateError::BadEncoding),
            rustls::Error::InvalidCertificate(CertificateError::Other(rustls::OtherError(
                Arc::new(std::io::Error::other("unsupported cert version")),
            ))),
            rustls::Error::InvalidCertificate(
                CertificateError::UnsupportedSignatureAlgorithmContext {
                    signature_algorithm_id: Vec::new(),
                    supported_algorithms: Vec::new(),
                },
            ),
            rustls::Error::InvalidCertificate(
                CertificateError::UnsupportedSignatureAlgorithmForPublicKeyContext {
                    signature_algorithm_id: Vec::new(),
                    public_key_algorithm_id: Vec::new(),
                },
            ),
            rustls::Error::PeerIncompatible(rustls::PeerIncompatible::NoCipherSuitesInCommon),
            rustls::Error::PeerMisbehaved(
                rustls::PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme,
            ),
        ] {
            assert!(is_signature_stack_incompatible(&error), "{error:?}");
        }

        for error in [
            rustls::Error::General("transient".into()),
            rustls::Error::PeerMisbehaved(rustls::PeerMisbehaved::UnsolicitedCertExtension),
            rustls::Error::InappropriateMessage {
                expect_types: Vec::new(),
                got_type: rustls::ContentType::Alert,
            },
        ] {
            assert!(!is_signature_stack_incompatible(&error), "{error:?}");
        }
    }
}
