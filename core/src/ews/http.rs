//! A single HTTP/1.1 connection owns its NTLM context. There is no pool,
//! redirect handler or request retry that could change its authentication peer.
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request, header};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256, Sha384, Sha512};
use sspi::{
    AuthIdentity, AuthIdentityBuffers, BufferType, ClientRequestFlags, CredentialUse, Credentials,
    CredentialsBuffers, DataRepresentation, Negotiate, NegotiateConfig, Ntlm, SecurityBuffer,
    SecurityPackageType, SecurityStatus, Sspi, SspiImpl, Username, ntlm::NtlmConfig,
};

use super::{Endpoint, EwsError, soap};
use crate::net::{self, BoxedStream, NetRoute};
use crate::secrets::SecretValue;
use crate::smtp::DataStarted;

pub(super) const MAX_RESPONSE: usize = 48 * 1024 * 1024;
/// Maximum buffered bytes for a single SOAP envelope on a `GetStreamingEvents`
/// HTTP/1.1 chunked stream before aborting with `EwsError::TooLarge`.
const STREAM_MAX_ENVELOPE: usize = 1024 * 1024;
/// Maximum silence allowed on an open `GetStreamingEvents` stream before
/// treating the connection as dead (Exchange sends heartbeats every ~45 s).
pub(crate) const STREAM_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const MAX_AFFINITY_COOKIES: usize = 16;
const MAX_AFFINITY_COOKIE_BYTES: usize = 4096;
const REQUEST_BUDGET: Duration = Duration::from_secs(30);
/// Delivery allows server processing time plus upload at a slow uplink.
const DELIVERY_BASE: Duration = Duration::from_secs(120);
const DELIVERY_MIN_BYTES_PER_SECOND: u64 = 32 * 1024;

fn delivery_budget(body_len: usize) -> Duration {
    DELIVERY_BASE + Duration::from_secs(body_len as u64 / DELIVERY_MIN_BYTES_PER_SECOND)
}

pub(super) struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(super) struct Connection {
    sender: hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    task: tokio::task::JoinHandle<()>,
    authority: String,
    path: String,
    authorization_scheme: &'static str,
    cookies: Vec<(String, String)>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Cancellation or a failed callback must close the socket promptly.
        self.task.abort();
    }
}

impl Connection {
    pub(super) async fn connect(
        route: &NetRoute,
        endpoint: &Endpoint,
        username: &str,
        password: &SecretValue,
    ) -> Result<Self, EwsError> {
        tokio::time::timeout(Duration::from_secs(60), async {
            let stream = net::connect(route, endpoint.host(), endpoint.port())
                .await
                .map_err(EwsError::Net)?;
            // Plain HTTP was explicitly chosen; NTLM then has no TLS channel
            // to bind to, so the binding is empty.
            let (stream, channel_binding) = if endpoint.secure() {
                let (stream, certificate) = net::upgrade_mail_tls_with_peer_certificate(
                    stream,
                    endpoint.host(),
                    endpoint.trusted_certificate.clone(),
                )
                .await
                .map_err(EwsError::Net)?;
                (stream, channel_binding(&certificate)?)
            } else {
                (stream, Vec::new())
            };
            let mut connection = Self::with_stream(stream, endpoint).await?;
            connection
                .authenticate(username, password, &channel_binding)
                .await?;
            Ok(connection)
        })
        .await
        .map_err(|_| EwsError::Timeout)?
    }

    pub(super) async fn with_stream(
        stream: BoxedStream,
        endpoint: &Endpoint,
    ) -> Result<Self, EwsError> {
        let (sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_headers(64)
            .max_buf_size(32 * 1024)
            .handshake(TokioIo::new(stream))
            .await
            .map_err(|_| EwsError::Protocol)?;
        let task = tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Self {
            sender,
            task,
            authority: endpoint.url[url::Position::BeforeHost..url::Position::AfterPort].to_owned(),
            path: endpoint.url.path().to_owned(),
            authorization_scheme: "NTLM",
            cookies: Vec::new(),
        })
    }

    pub(super) async fn authenticate(
        &mut self,
        username: &str,
        password: &SecretValue,
        channel_binding: &[u8],
    ) -> Result<(), EwsError> {
        let response = self
            .authenticate_request(
                "GetFolder",
                soap::probe(),
                username,
                password,
                channel_binding,
            )
            .await?;
        soap::check(&response.body, "GetFolderResponseMessage")
    }

    pub(super) async fn authenticate_request(
        &mut self,
        action: &str,
        body: String,
        username: &str,
        password: &SecretValue,
        channel_binding: &[u8],
    ) -> Result<Reply, EwsError> {
        let response_limit = if action == "Autodiscover" {
            256 * 1024
        } else {
            MAX_RESPONSE
        };
        let response = self
            .exchange(action, body.clone(), None, response_limit)
            .await?;
        if response.status != 401 {
            return Err(if response.status == 403 {
                EwsError::Authentication
            } else {
                EwsError::AuthUnsupported
            });
        }
        let identity = AuthIdentity {
            username: Username::parse(username).map_err(|_| EwsError::Authentication)?,
            password: password.expose_secret().to_owned().into(),
        };
        if !offers(&response.headers, "NTLM") && offers(&response.headers, "Negotiate") {
            return self
                .authenticate_spnego(action, body, identity, channel_binding, response_limit)
                .await;
        }
        if challenge(&response.headers, "NTLM")?.is_some() {
            return Err(EwsError::Protocol);
        }
        // Explicitly omit the machine name. Only caller-supplied credentials
        // are available; SSPI's network clients and credential discovery are off.
        let mut ntlm = Ntlm::with_config(NtlmConfig::new(String::new()));
        if !channel_binding.is_empty() {
            ntlm.set_channel_bindings(channel_binding);
        }
        let mut credentials = ntlm
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Outbound)
            .with_auth_data(&identity)
            .execute(&mut ntlm)
            .map_err(|_| EwsError::Authentication)?
            .credentials_handle;
        let type1 = ntlm_step(&mut ntlm, &mut credentials, None, &self.authority)?;
        let response = self
            .exchange(action, body.clone(), Some(&type1), response_limit)
            .await?;
        if response.status != 401 {
            return Err(EwsError::Authentication);
        }
        let type2 = challenge(&response.headers, "NTLM")?.ok_or(EwsError::Protocol)?;
        // SSPI always emits NTLMv2; refuse a peer that does not offer its
        // required extended-session-security negotiation rather than downgrade.
        if type2.len() < 48 || &type2[..8] != b"NTLMSSP\0" || type2[8..12] != 2u32.to_le_bytes() {
            return Err(EwsError::Protocol);
        }
        let flags = u32::from_le_bytes(type2[20..24].try_into().map_err(|_| EwsError::Protocol)?);
        if flags & 0x0008_0200 != 0x0008_0200 {
            return Err(EwsError::AuthUnsupported);
        }
        let type3 = ntlm_step(&mut ntlm, &mut credentials, Some(type2), &self.authority)?;
        let response = self
            .exchange(action, body, Some(&type3), response_limit)
            .await?;
        status(response.status)?;
        Ok(response)
    }

    async fn authenticate_spnego(
        &mut self,
        action: &str,
        body: String,
        identity: AuthIdentity,
        channel_binding: &[u8],
        response_limit: usize,
    ) -> Result<Reply, EwsError> {
        // The package allow-list is closed. Even a UPN or a peer selecting a
        // Kerberos OID cannot trigger KDC discovery, OS tickets or a fallback.
        let mut negotiate =
            Negotiate::new_client(ntlm_only_config()).map_err(|_| EwsError::AuthUnsupported)?;
        let credentials = Credentials::AuthIdentity(identity);
        let mut handle = negotiate
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Outbound)
            .with_auth_data(&credentials)
            .execute(&mut negotiate)
            .map_err(|_| EwsError::Authentication)?
            .credentials_handle;
        self.authorization_scheme = "Negotiate";
        let (mut output, _) = negotiate_step(
            &mut negotiate,
            &mut handle,
            None,
            channel_binding,
            &self.authority,
        )?;
        // SPNEGO may require an additional mechListMIC exchange after NTLM's
        // Type 3. Every round carries only this read-only authentication probe.
        for _ in 0..6 {
            if output.is_empty() {
                return Err(EwsError::Protocol);
            }
            // SSPI establishes NTLM's session key when it builds AUTHENTICATE,
            // not when it builds NEGOTIATE. Query before sending this output:
            // a key created while reading the reply cannot prove that the
            // authentication token has already travelled to the server.
            let authentication_sent = negotiate.query_context_session_key().is_ok();
            let response = self
                .exchange(action, body.clone(), Some(&output), response_limit)
                .await?;
            if response.status != 401 && !(200..300).contains(&response.status) {
                return Err(if response.status == 403 {
                    EwsError::Authentication
                } else {
                    EwsError::Protocol
                });
            }
            let accepted = (200..300).contains(&response.status);
            if accepted && !authentication_sent {
                return Err(EwsError::Protocol);
            }
            let input = match challenge(&response.headers, "Negotiate") {
                Ok(Some(input)) => input,
                // Only the final token may be absent: AUTHENTICATE was sent
                // and this request was accepted over the verified TLS channel.
                Ok(None) | Err(EwsError::AuthUnsupported) if accepted => return Ok(response),
                Ok(None) => return Err(EwsError::Authentication),
                Err(error) => return Err(error),
            };
            let (next_output, complete) = negotiate_step(
                &mut negotiate,
                &mut handle,
                Some(input),
                channel_binding,
                &self.authority,
            )?;
            output = next_output;
            // A present token must finish SPNEGO, including mechListMIC. A
            // valid but incomplete token cannot replace missing final proof.
            if accepted {
                return if complete && output.is_empty() {
                    Ok(response)
                } else {
                    Err(EwsError::Protocol)
                };
            }
        }
        Err(EwsError::Authentication)
    }

    pub(super) async fn post(&mut self, action: &str, body: String) -> Result<Vec<u8>, EwsError> {
        let reply = self.exchange(action, body, None, MAX_RESPONSE).await?;
        status(reply.status)?;
        Ok(reply.body)
    }

    pub(super) async fn post_delivery(
        &mut self,
        body: String,
        before_delivery: DataStarted,
    ) -> Result<Vec<u8>, EwsError> {
        tokio::time::timeout(REQUEST_BUDGET, self.sender.ready())
            .await
            .map_err(|_| EwsError::Timeout)?
            .map_err(|_| {
                EwsError::Net(net::NetError::Connect(
                    "connection closed before delivery".into(),
                ))
            })?;
        let budget = delivery_budget(body.len());
        let request = self.request("CreateItem", body, None)?;
        before_delivery
            .run()
            .await
            .map_err(|_| EwsError::DataMarkFailed)?;
        // Once handed to hyper, transport errors/timeout/redirects are ambiguous.
        // No retry can be introduced here without risking duplicate delivery.
        let reply = tokio::time::timeout(budget, async {
            let response = self
                .sender
                .send_request(request)
                .await
                .map_err(|_| EwsError::Unknown)?;
            collect(response, MAX_RESPONSE).await
        })
        .await
        .map_err(|_| EwsError::Unknown)?
        .map_err(|_| EwsError::Unknown)?;
        match reply.status {
            200..=299 => Ok(reply.body),
            401 | 403 => Err(EwsError::Authentication),
            // Even a 500 may follow execution (e.g. a proxy error). Parse only
            // a complete, explicit EWS refusal; anything else stays unknown.
            _ => match soap::check(&reply.body, "CreateItemResponseMessage") {
                Err(EwsError::Server { code }) => Err(EwsError::Server { code }),
                _ => Err(EwsError::Unknown),
            },
        }
    }

    pub(super) async fn exchange(
        &mut self,
        action: &str,
        body: String,
        token: Option<&[u8]>,
        limit: usize,
    ) -> Result<Reply, EwsError> {
        let request = self.request(action, body, token)?;
        let reply = tokio::time::timeout(REQUEST_BUDGET, async {
            self.sender.ready().await.map_err(|_| EwsError::Protocol)?;
            let response = self
                .sender
                .send_request(request)
                .await
                .map_err(|_| EwsError::Protocol)?;
            collect(response, limit).await
        })
        .await
        .map_err(|_| EwsError::Timeout)??;
        self.capture_cookies(&reply.headers);
        Ok(reply)
    }

    /// Sends a long-lived `GetStreamingEvents` POST and returns a bounded
    /// chunked-SOAP envelope reader. Preserves the authenticated connection
    /// and CAS affinity cookies (`Set-Cookie` -> `Cookie`).
    pub(super) async fn open_stream(
        &mut self,
        action: &str,
        body: String,
    ) -> Result<EwsEventStream, EwsError> {
        let request = self.request(action, body, None)?;
        let response = tokio::time::timeout(REQUEST_BUDGET, async {
            self.sender.ready().await.map_err(|_| EwsError::Protocol)?;
            self.sender
                .send_request(request)
                .await
                .map_err(|_| EwsError::Protocol)
        })
        .await
        .map_err(|_| EwsError::Timeout)??;
        let code = response.status().as_u16();
        self.capture_cookies(response.headers());
        status(code)?;
        Ok(EwsEventStream {
            body: response.into_body(),
            buffer: Vec::new(),
            pending: Bytes::new(),
            scanner: EnvelopeScanner::default(),
            eof: false,
            max_envelope: STREAM_MAX_ENVELOPE,
        })
    }

    fn capture_cookies(&mut self, headers: &HeaderMap) {
        for raw in headers.get_all(header::SET_COOKIE) {
            let Ok(text) = raw.to_str() else {
                continue;
            };
            let pair = text.split(';').next().unwrap_or("").trim();
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if name.is_empty()
                || name.len() > 256
                || value.len() > 2048
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                || value
                    .bytes()
                    .any(|b| b < 0x20 || b == 0x7f || matches!(b, b';' | b',' | b'\r' | b'\n'))
            {
                continue;
            }
            if let Some(existing) = self
                .cookies
                .iter_mut()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
            {
                if value.is_empty() {
                    existing.1.clear();
                } else {
                    existing.1 = value.to_owned();
                }
            } else if !value.is_empty() && self.cookies.len() < MAX_AFFINITY_COOKIES {
                self.cookies.push((name.to_owned(), value.to_owned()));
            }
            self.cookies.retain(|(_, v)| !v.is_empty());
            // Keep total Cookie header strictly bounded.
            while self.cookie_header_len() > MAX_AFFINITY_COOKIE_BYTES && !self.cookies.is_empty() {
                self.cookies.pop();
            }
        }
    }

    fn cookie_header_len(&self) -> usize {
        self.cookies
            .iter()
            .map(|(k, v)| k.len() + 1 + v.len() + 2)
            .sum()
    }

    fn request(
        &self,
        action: &str,
        body: String,
        token: Option<&[u8]>,
    ) -> Result<Request<Full<Bytes>>, EwsError> {
        let mut request = Request::builder()
            .method("POST")
            .uri(&self.path)
            .header(header::HOST, &self.authority)
            .header(header::CONTENT_TYPE, "text/xml; charset=utf-8");
        if action != "Autodiscover" {
            request = request.header("SOAPAction", format!("\"{}/{action}\"", soap::MESSAGES));
        }
        if !self.cookies.is_empty() {
            let joined = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; ");
            if let Ok(mut value) = hyper::header::HeaderValue::from_str(&joined) {
                value.set_sensitive(true);
                request = request.header(header::COOKIE, value);
            }
        }
        if let Some(token) = token {
            let mut authorization = hyper::header::HeaderValue::from_str(&format!(
                "{} {}",
                self.authorization_scheme,
                STANDARD.encode(token)
            ))
            .map_err(|_| EwsError::Protocol)?;
            authorization.set_sensitive(true);
            request = request.header(header::AUTHORIZATION, authorization);
        }
        request
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| EwsError::Protocol)
    }
}

/// Bounded streaming SOAP envelope reader for EWS `GetStreamingEvents`.
pub(crate) struct EwsEventStream {
    body: hyper::body::Incoming,
    buffer: Vec<u8>,
    pending: Bytes,
    scanner: EnvelopeScanner,
    eof: bool,
    max_envelope: usize,
}

impl EwsEventStream {
    /// Reads and parses the next SOAP envelope from the chunked HTTP/1.1 body.
    /// Returns `Ok(None)` when the server cleanly ends the HTTP body with no
    /// trailing partial envelope, `Err(EwsError::Timeout)` when no complete
    /// envelope arrives within `heartbeat_timeout`, and `Err(EwsError::TooLarge)`
    /// if a single envelope exceeds 1 MiB.
    pub(crate) async fn next_envelope(
        &mut self,
        heartbeat_timeout: Duration,
    ) -> Result<Option<soap::StreamingEnvelope>, EwsError> {
        let deadline = tokio::time::Instant::now() + heartbeat_timeout;
        loop {
            if let Some(end) = self.scanner.scan(&self.buffer) {
                let raw: Vec<u8> = self.buffer.drain(..end).collect();
                self.scanner.reset();
                return soap::parse_streaming_envelope(&raw).map(Some);
            }
            if !self.pending.is_empty() {
                let room = self.max_envelope.saturating_sub(self.buffer.len());
                if room == 0 {
                    return Err(EwsError::TooLarge);
                }
                let take = room.min(self.pending.len());
                let slice = self.pending.split_to(take);
                self.buffer.extend_from_slice(&slice);
                continue;
            }
            if self.eof {
                let leftover = self
                    .buffer
                    .iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace())
                    .count();
                return if leftover == 0 {
                    Ok(None)
                } else {
                    Err(EwsError::Protocol)
                };
            }
            let frame = tokio::time::timeout_at(deadline, self.body.frame())
                .await
                .map_err(|_| EwsError::Timeout)?;
            match frame {
                None => self.eof = true,
                Some(Err(_)) => return Err(EwsError::Protocol),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        self.pending = data;
                    }
                }
            }
        }
    }

    /// Drains the trailing zero-length HTTP/1.1 chunk after a `Closed` envelope
    /// so the underlying authenticated connection can immediately issue the
    /// next `GetStreamingEvents` request without re-authenticating.
    pub(crate) async fn finish_eof(mut self) -> bool {
        if self.buffer.iter().any(|b| !b.is_ascii_whitespace())
            || self.pending.iter().any(|b| !b.is_ascii_whitespace())
        {
            return false;
        }
        if self.eof {
            return true;
        }
        let Ok(result) = tokio::time::timeout(Duration::from_secs(1), async {
            while let Some(frame) = self.body.frame().await {
                let Ok(frame) = frame else {
                    return false;
                };
                if let Ok(data) = frame.into_data()
                    && data.iter().any(|b| !b.is_ascii_whitespace())
                {
                    return false;
                }
            }
            true
        })
        .await
        else {
            return false;
        };
        result
    }
}

#[derive(Clone, Debug, Default)]
enum XmlScanState {
    #[default]
    Text,
    AfterLt,
    AfterBang {
        matched: usize,
        comment: bool,
    },
    Comment {
        dashes: u8,
    },
    Cdata {
        brackets: u8,
    },
    Pi {
        prev_q: bool,
    },
    Tag {
        quote: Option<u8>,
    },
    ClosingTag {
        name_start: usize,
    },
}

/// Single-pass incremental scanner that locates the closing `</Envelope>` or
/// `</prefix:Envelope>` tag while ignoring XML comments (`<!-- ... -->`),
/// CDATA sections (`<![CDATA[ ... ]]>`), processing instructions (`<? ... ?>`),
/// and quoted tag attributes.
#[derive(Clone, Debug, Default)]
struct EnvelopeScanner {
    pos: usize,
    state: XmlScanState,
}

impl EnvelopeScanner {
    fn reset(&mut self) {
        self.pos = 0;
        self.state = XmlScanState::Text;
    }

    fn scan(&mut self, buf: &[u8]) -> Option<usize> {
        const CDATA_PREFIX: &[u8; 7] = b"[CDATA[";
        while self.pos < buf.len() {
            let i = self.pos;
            let b = buf[i];
            self.pos += 1;
            match self.state {
                XmlScanState::Text => {
                    if b == b'<' {
                        self.state = XmlScanState::AfterLt;
                    }
                }
                XmlScanState::AfterLt => {
                    self.state = match b {
                        b'/' => XmlScanState::ClosingTag { name_start: i + 1 },
                        b'!' => XmlScanState::AfterBang {
                            matched: 0,
                            comment: false,
                        },
                        b'?' => XmlScanState::Pi { prev_q: false },
                        b'>' => XmlScanState::Text,
                        b'"' | b'\'' => XmlScanState::Tag { quote: Some(b) },
                        _ => XmlScanState::Tag { quote: None },
                    };
                }
                XmlScanState::AfterBang { matched, comment } => {
                    if matched == 0 && b == b'-' {
                        self.state = XmlScanState::AfterBang {
                            matched: 1,
                            comment: true,
                        };
                    } else if comment {
                        self.state = if b == b'-' {
                            XmlScanState::Comment { dashes: 0 }
                        } else if b == b'>' {
                            XmlScanState::Text
                        } else {
                            XmlScanState::Tag { quote: None }
                        };
                    } else if matched < CDATA_PREFIX.len() && b == CDATA_PREFIX[matched] {
                        let next = matched + 1;
                        self.state = if next == CDATA_PREFIX.len() {
                            XmlScanState::Cdata { brackets: 0 }
                        } else {
                            XmlScanState::AfterBang {
                                matched: next,
                                comment: false,
                            }
                        };
                    } else {
                        self.state = match b {
                            b'>' => XmlScanState::Text,
                            b'"' | b'\'' => XmlScanState::Tag { quote: Some(b) },
                            _ => XmlScanState::Tag { quote: None },
                        };
                    }
                }
                XmlScanState::Comment { dashes } => {
                    self.state = if b == b'-' {
                        XmlScanState::Comment {
                            dashes: (dashes + 1).min(2),
                        }
                    } else if b == b'>' && dashes >= 2 {
                        XmlScanState::Text
                    } else {
                        XmlScanState::Comment { dashes: 0 }
                    };
                }
                XmlScanState::Cdata { brackets } => {
                    self.state = if b == b']' {
                        XmlScanState::Cdata {
                            brackets: (brackets + 1).min(2),
                        }
                    } else if b == b'>' && brackets >= 2 {
                        XmlScanState::Text
                    } else {
                        XmlScanState::Cdata { brackets: 0 }
                    };
                }
                XmlScanState::Pi { prev_q } => {
                    self.state = if b == b'>' && prev_q {
                        XmlScanState::Text
                    } else {
                        XmlScanState::Pi { prev_q: b == b'?' }
                    };
                }
                XmlScanState::Tag { quote } => {
                    self.state = match (quote, b) {
                        (None, b'>') => XmlScanState::Text,
                        (None, b'"' | b'\'') => XmlScanState::Tag { quote: Some(b) },
                        (Some(q), b) if b == q => XmlScanState::Tag { quote: None },
                        (q, _) => XmlScanState::Tag { quote: q },
                    };
                }
                XmlScanState::ClosingTag { name_start } => {
                    if b == b'>' {
                        let raw = &buf[name_start..i];
                        let trimmed_end = raw
                            .iter()
                            .rposition(|byte| !byte.is_ascii_whitespace())
                            .map_or(0, |idx| idx + 1);
                        let name = &raw[..trimmed_end];
                        let valid = !name.is_empty()
                            && name.iter().all(|byte| {
                                byte.is_ascii_alphanumeric()
                                    || matches!(byte, b'_' | b'-' | b'.' | b':')
                            });
                        let local = match name.iter().rposition(|&byte| byte == b':') {
                            Some(colon) => &name[colon + 1..],
                            None => name,
                        };
                        self.state = XmlScanState::Text;
                        if valid && local.eq_ignore_ascii_case(b"envelope") {
                            return Some(i + 1);
                        }
                    }
                }
            }
        }
        None
    }
}

fn ntlm_step(
    ntlm: &mut Ntlm,
    credentials: &mut Option<AuthIdentityBuffers>,
    token: Option<Vec<u8>>,
    authority: &str,
) -> Result<Vec<u8>, EwsError> {
    let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
    let mut input = token.map(|token| [SecurityBuffer::new(token, BufferType::Token)]);
    let target = format!("HTTP/{authority}");
    let builder = ntlm
        .initialize_security_context()
        .with_credentials_handle(credentials)
        .with_context_requirements(ClientRequestFlags::ALLOCATE_MEMORY)
        .with_target_data_representation(DataRepresentation::Native)
        .with_target_name(&target)
        .with_output(&mut output);
    let result = if let Some(input) = &mut input {
        let mut builder = builder.with_input(input);
        ntlm.initialize_security_context_impl(&mut builder)
            .and_then(|mut result| result.resolve_to_result())
    } else {
        let mut builder = builder;
        ntlm.initialize_security_context_impl(&mut builder)
            .and_then(|mut result| result.resolve_to_result())
    };
    result.map_err(|_| EwsError::Authentication)?;
    Ok(std::mem::take(&mut output[0].buffer))
}

pub(super) async fn collect(
    response: hyper::Response<hyper::body::Incoming>,
    limit: usize,
) -> Result<Reply, EwsError> {
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| EwsError::Protocol)?;
        if let Ok(data) = frame.into_data() {
            if data.len() > limit.saturating_sub(bytes.len()) {
                return Err(EwsError::TooLarge);
            }
            bytes.extend_from_slice(&data);
        }
    }
    Ok(Reply {
        status,
        headers,
        body: bytes,
    })
}

fn status(code: u16) -> Result<(), EwsError> {
    match code {
        200..=299 => Ok(()),
        401 | 403 => Err(EwsError::Authentication),
        404 => Err(EwsError::NotFound),
        _ => Err(EwsError::Protocol),
    }
}

fn offers(headers: &HeaderMap, scheme: &str) -> bool {
    headers
        .get_all(header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| {
            value
                .split_whitespace()
                .next()
                .is_some_and(|value| value.eq_ignore_ascii_case(scheme))
        })
}

fn challenge(headers: &HeaderMap, scheme: &str) -> Result<Option<Vec<u8>>, EwsError> {
    let mut offered = false;
    for value in headers.get_all(header::WWW_AUTHENTICATE) {
        let text = value.to_str().map_err(|_| EwsError::Protocol)?;
        for part in text.split(',') {
            let mut words = part.split_whitespace();
            if !words
                .next()
                .is_some_and(|value| value.eq_ignore_ascii_case(scheme))
            {
                continue;
            }
            offered = true;
            if let Some(encoded) = words.next() {
                if encoded.len() > 16 * 1024 || words.next().is_some() {
                    return Err(EwsError::Protocol);
                }
                return STANDARD
                    .decode(encoded)
                    .map(Some)
                    .map_err(|_| EwsError::Protocol);
            }
        }
    }
    if offered {
        Ok(None)
    } else {
        Err(EwsError::AuthUnsupported)
    }
}

pub(super) fn ntlm_only_config() -> NegotiateConfig {
    NegotiateConfig::new(
        Box::new(NtlmConfig::new(String::new())),
        Some("ntlm,!kerberos,!pku2u".into()),
        String::new(),
    )
}

/// SEC_CHANNEL_BINDINGS with empty initiator/acceptor addresses. ASN.1/SPNEGO
/// and its MIC tokens are entirely constructed and parsed by SSPI.
pub(super) fn channel_binding_buffer(binding: &[u8]) -> Result<Vec<u8>, EwsError> {
    let length = u32::try_from(binding.len()).map_err(|_| EwsError::TooLarge)?;
    let mut bytes = vec![0; 32];
    bytes[24..28].copy_from_slice(&length.to_le_bytes());
    bytes[28..32].copy_from_slice(&32u32.to_le_bytes());
    bytes.extend_from_slice(binding);
    Ok(bytes)
}

fn negotiate_step(
    negotiate: &mut Negotiate,
    credentials: &mut Option<CredentialsBuffers>,
    token: Option<Vec<u8>>,
    binding: &[u8],
    authority: &str,
) -> Result<(Vec<u8>, bool), EwsError> {
    let mut input = vec![SecurityBuffer::new(
        token.unwrap_or_default(),
        BufferType::Token,
    )];
    // Over plain HTTP there is no TLS channel to bind to.
    if !binding.is_empty() {
        input.push(SecurityBuffer::new(
            channel_binding_buffer(binding)?,
            BufferType::ChannelBindings,
        ));
    }
    let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
    let target = format!("HTTP/{authority}");
    let mut builder = negotiate
        .initialize_security_context()
        .with_credentials_handle(credentials)
        .with_context_requirements(
            ClientRequestFlags::ALLOCATE_MEMORY
                | ClientRequestFlags::INTEGRITY
                | ClientRequestFlags::USE_SESSION_KEY,
        )
        .with_target_data_representation(DataRepresentation::Native)
        .with_target_name(&target)
        .with_input(&mut input)
        .with_output(&mut output);
    let result = negotiate
        .initialize_security_context_impl(&mut builder)
        .and_then(|mut generator| generator.resolve_to_result())
        .map_err(|_| EwsError::AuthUnsupported)?;
    if !matches!(
        negotiate
            .query_context_negotiation_package()
            .map_err(|_| EwsError::AuthUnsupported)?
            .name,
        SecurityPackageType::Ntlm
    ) {
        return Err(EwsError::AuthUnsupported);
    }
    let complete = match result.status {
        SecurityStatus::Ok => true,
        SecurityStatus::ContinueNeeded => false,
        _ => return Err(EwsError::Protocol),
    };
    Ok((std::mem::take(&mut output[0].buffer), complete))
}

/// RFC 5929 tls-server-end-point. MD5/SHA1 certificate signatures use SHA256;
/// RSA-PSS parameters select its hash. Unknown algorithms fail closed.
pub(super) fn channel_binding(der: &[u8]) -> Result<Vec<u8>, EwsError> {
    let (rest, certificate) =
        x509_parser::parse_x509_certificate(der).map_err(|_| EwsError::Protocol)?;
    if !rest.is_empty() {
        return Err(EwsError::Protocol);
    }
    let signature = &certificate.signature_algorithm;
    let oid = signature.algorithm.to_id_string();
    let digest_oid = if oid == "1.2.840.113549.1.1.10" {
        x509_parser::signature_algorithm::RsaSsaPssParams::try_from(
            signature.parameters.as_ref().ok_or(EwsError::Protocol)?,
        )
        .map_err(|_| EwsError::Protocol)?
        .hash_algorithm_oid()
        .to_id_string()
    } else {
        oid
    };
    let hash = match digest_oid.as_str() {
        "1.2.840.113549.1.1.4"
        | "1.2.840.113549.1.1.5"
        | "1.2.840.10045.4.1"
        | "1.3.14.3.2.26"
        | "2.16.840.1.101.3.4.2.1"
        | "1.2.840.113549.1.1.11"
        | "1.2.840.10045.4.3.2" => Sha256::digest(der).to_vec(),
        "2.16.840.1.101.3.4.2.2" | "1.2.840.113549.1.1.12" | "1.2.840.10045.4.3.3" => {
            Sha384::digest(der).to_vec()
        }
        "2.16.840.1.101.3.4.2.3" | "1.2.840.113549.1.1.13" | "1.2.840.10045.4.3.4" => {
            Sha512::digest(der).to_vec()
        }
        _ => return Err(EwsError::AuthUnsupported),
    };
    let mut binding = b"tls-server-end-point:".to_vec();
    binding.extend_from_slice(&hash);
    Ok(binding)
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn delivery_budget_grows_with_the_upload_size() {
        assert_eq!(delivery_budget(0), DELIVERY_BASE);
        // A maximum-size (~43 MB base64) message is not cut at a fixed 30 s.
        let large = delivery_budget(43 * 1024 * 1024);
        assert!(large >= DELIVERY_BASE + Duration::from_secs(1300));
        assert!(large > REQUEST_BUDGET * 10);
    }

    #[test]
    fn envelope_scanner_ignores_comments_cdata_and_quoted_attributes() {
        let mut scanner = EnvelopeScanner::default();
        let doc = concat!(
            "<s:Envelope attr=\"</s:Envelope>\">",
            "<!-- </s:Envelope> -->",
            "<![CDATA[</s:Envelope>]]>",
            "<?pi </s:Envelope> ?>",
            "<s:Body/></s:Envelope>",
            "<s:Envelope><s:Body/></s:Envelope>"
        )
        .as_bytes();
        let end = scanner.scan(doc).unwrap();
        assert_eq!(
            &doc[..end],
            concat!(
                "<s:Envelope attr=\"</s:Envelope>\">",
                "<!-- </s:Envelope> -->",
                "<![CDATA[</s:Envelope>]]>",
                "<?pi </s:Envelope> ?>",
                "<s:Body/></s:Envelope>"
            )
            .as_bytes()
        );
    }

    #[tokio::test]
    async fn cookie_jar_sanitizes_bounds_and_marks_header_sensitive() {
        let (client_io, _server_io) = tokio::io::duplex(4096);
        let endpoint = Endpoint::parse("https://controlled.example/EWS/Exchange.asmx").unwrap();
        let mut conn = Connection::with_stream(Box::new(client_io), &endpoint)
            .await
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.append(
            header::SET_COOKIE,
            "X-BackEndCookie=node1; Path=/ews; HttpOnly"
                .parse()
                .unwrap(),
        );
        headers.append(
            header::SET_COOKIE,
            "x-backendcookie=node2; Path=/ews".parse().unwrap(),
        );
        headers.append(header::SET_COOKIE, "bad;name=val".parse().unwrap());
        headers.append(header::SET_COOKIE, "badval=a,b".parse().unwrap());
        for i in 0..25 {
            headers.append(header::SET_COOKIE, format!("c{i}=v{i}").parse().unwrap());
        }
        conn.capture_cookies(&headers);
        assert_eq!(conn.cookies.len(), MAX_AFFINITY_COOKIES);
        assert_eq!(conn.cookies[0], ("X-BackEndCookie".into(), "node2".into()));
        assert!(conn.cookie_header_len() <= MAX_AFFINITY_COOKIE_BYTES);
        let req = conn.request("GetFolder", "<b/>".into(), None).unwrap();
        let cookie_header = req.headers().get(header::COOKIE).unwrap();
        assert!(cookie_header.is_sensitive());
        assert!(
            cookie_header
                .to_str()
                .unwrap()
                .starts_with("X-BackEndCookie=node2")
        );
    }

    #[tokio::test]
    async fn event_stream_handles_split_chunks_bom_and_large_concatenated_envelopes() {
        let env = |pad_len: usize| {
            let pad = "x".repeat(pad_len);
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
                <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
                xmlns:m=\"{}\" xmlns:t=\"{}\">\
                <!-- {pad} </s:Envelope> -->\
                <s:Body><m:GetStreamingEventsResponse><m:ResponseMessages>\
                <m:GetStreamingEventsResponseMessage ResponseClass=\"Success\">\
                <m:ResponseCode>NoError</m:ResponseCode>\
                <m:ConnectionStatus>OK</m:ConnectionStatus>\
                </m:GetStreamingEventsResponseMessage>\
                </m:ResponseMessages></m:GetStreamingEventsResponse></s:Body></s:Envelope>",
                soap::MESSAGES,
                soap::TYPES
            )
        };
        let env1 = env(600 * 1024);
        let env2 = format!("\u{FEFF}{}", env(600 * 1024));
        let combined = format!("{env1}{env2}");
        assert!(combined.len() > STREAM_MAX_ENVELOPE);

        let (client_io, mut server_io) = tokio::io::duplex(256 * 1024);
        let endpoint = Endpoint::parse("https://controlled.example/EWS/Exchange.asmx").unwrap();
        let mut conn = Connection::with_stream(Box::new(client_io), &endpoint)
            .await
            .unwrap();
        let server = tokio::spawn(async move {
            let mut req = vec![0u8; 4096];
            let _ = server_io.read(&mut req).await.unwrap();
            server_io
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nTransfer-Encoding: chunked\r\n\r\n",
                )
                .await
                .unwrap();
            // Send both 600 KiB envelopes in a single HTTP chunk, followed by a
            // third small envelope whose closing tag is split 1 byte at a time.
            let chunk_head = format!("{:x}\r\n", combined.len());
            server_io.write_all(chunk_head.as_bytes()).await.unwrap();
            server_io.write_all(combined.as_bytes()).await.unwrap();
            server_io.write_all(b"\r\n").await.unwrap();

            let env3 = env(0);
            for byte in env3.as_bytes() {
                server_io.write_all(b"1\r\n").await.unwrap();
                server_io.write_all(&[*byte]).await.unwrap();
                server_io.write_all(b"\r\n").await.unwrap();
            }
            server_io.write_all(b"0\r\n\r\n").await.unwrap();
        });

        let mut stream = conn
            .open_stream("GetStreamingEvents", "<b/>".into())
            .await
            .unwrap();
        assert_eq!(
            stream.next_envelope(Duration::from_secs(5)).await.unwrap(),
            Some(soap::StreamingEnvelope::Heartbeat)
        );
        assert_eq!(
            stream.next_envelope(Duration::from_secs(5)).await.unwrap(),
            Some(soap::StreamingEnvelope::Heartbeat)
        );
        assert_eq!(
            stream.next_envelope(Duration::from_secs(5)).await.unwrap(),
            Some(soap::StreamingEnvelope::Heartbeat)
        );
        assert_eq!(
            stream.next_envelope(Duration::from_secs(5)).await.unwrap(),
            None
        );
        assert!(stream.finish_eof().await);
        server.await.unwrap();
    }
}
