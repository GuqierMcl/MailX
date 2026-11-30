//! Certificates that fail verification on IMAP and SMTP connections.
//!
//! The operating system decides whether a certificate is trusted. When it
//! refuses, the presented end-entity certificate is described so the user can
//! decide whether to trust exactly that certificate for one account endpoint.
//! A trusted certificate is remembered by its SHA-256 fingerprint; any other
//! certificate, including a renewal, is refused again.

use std::fmt;
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use serde::Serialize;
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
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

/// Delegates every decision to `inner`, except that a certificate refused by
/// `inner` is accepted when its fingerprint equals `pin`. Otherwise the
/// refused certificate is recorded so the caller can describe it.
#[derive(Debug)]
pub(super) struct MailVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    pin: Option<CertificatePin>,
    rejected: Mutex<Option<CertificateDetails>>,
}

impl MailVerifier {
    pub(super) fn new(inner: Arc<dyn ServerCertVerifier>, pin: Option<CertificatePin>) -> Self {
        Self {
            inner,
            pin,
            rejected: Mutex::new(None),
        }
    }

    pub(super) fn take_rejected(&self) -> Option<CertificateDetails> {
        self.rejected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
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
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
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
}
