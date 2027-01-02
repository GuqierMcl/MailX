//! One request per connection. Only failures known to precede the handoff
//! to HTTP can be classified as definitely unsent.
#[cfg(test)]
mod tests;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use http::{Request, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use rustls::{ClientConfig, pki_types::ServerName};
use rustls_platform_verifier::BuilderVerifierExt;
use std::{
    io::ErrorKind,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use tokio_rustls::TlsConnector;
use url::{Position, Url};

use super::{
    channels::{Outcome, PreparedRequest, ResponseContext},
    scheduler::Transport,
};
use mailx_core::{ErrorCode, MailxCore, NotificationRoute};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
// A proxy adds its own handshake. With TLS and the request this still ends
// before a manual test stops waiting.
const PROXY_TIMEOUT: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 64 * 1024;
const MAX_HEADERS: usize = 16 * 1024;

/// Resolve the current default route for one attempt, before taking the auth store.
pub(super) fn open(core: &MailxCore) -> Result<Transport, Outcome> {
    let route = core
        .notification_route()
        .map_err(|error| match error.code {
            ErrorCode::SecretMissing => Outcome::Rejected("proxyPassword"),
            _ => Outcome::NotSent,
        })?;
    Ok(Arc::new(move |request, context| {
        send(route.clone(), request, context)
    }))
}

fn send(
    route: NotificationRoute,
    request: PreparedRequest,
    context: ResponseContext,
) -> BoxFuture<'static, Outcome> {
    Box::pin(async move {
        let address = &request.url;
        if request.body.len() > MAX_BODY {
            return Outcome::Rejected("configuration");
        }
        let limit = if route.is_proxied() {
            PROXY_TIMEOUT
        } else {
            CONNECT_TIMEOUT
        };
        let connection = timeout(limit, mailx_core::connect_notification(&route, address)).await;
        let stream = match connection {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) if error.kind() == ErrorKind::PermissionDenied => {
                return Outcome::Rejected("blocked");
            }
            _ => return Outcome::NotSent,
        };
        if address.scheme() == "https" {
            let builder = ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ));
            let Ok(config) = builder
                .with_safe_default_protocol_versions()
                .and_then(|builder| builder.with_platform_verifier())
            else {
                return Outcome::Rejected("certificate");
            };
            let config = Arc::new(config.with_no_client_auth());
            let stream = match secure(stream, address, config).await {
                Ok(stream) => stream,
                Err(result) => return result,
            };
            exchange(stream, request, context).await
        } else {
            exchange(stream, request, context).await
        }
    })
}

async fn secure<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    url: &Url,
    config: Arc<ClientConfig>,
) -> Result<tokio_rustls::client::TlsStream<S>, Outcome> {
    let host = url
        .host_str()
        .ok_or(Outcome::Rejected("configuration"))?
        .trim_matches(['[', ']']);
    let name =
        ServerName::try_from(host.to_owned()).map_err(|_| Outcome::Rejected("certificate"))?;
    timeout(
        CONNECT_TIMEOUT,
        TlsConnector::from(config).connect(name, stream),
    )
    .await
    .map_err(|_| Outcome::NotSent)?
    // Only transient socket errors before HTTP handoff are safe to retry.
    // A handshake protocol or certificate failure stays terminal.
    .map_err(|error| match error.kind() {
        ErrorKind::UnexpectedEof
        | ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::BrokenPipe
        | ErrorKind::Interrupted
        | ErrorKind::TimedOut
        | ErrorKind::NetworkDown
        | ErrorKind::HostUnreachable
        | ErrorKind::NetworkUnreachable => Outcome::NotSent,
        _ => Outcome::Rejected("certificate"),
    })
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: S,
    request: PreparedRequest,
    context: ResponseContext,
) -> Outcome {
    let PreparedRequest { url, headers, body } = request;
    let builder = Request::post(&url[Position::BeforePath..])
        .header(
            header::HOST,
            &url[Position::BeforeHost..Position::AfterPort],
        )
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONNECTION, "close");
    let Ok(mut request) = builder.body(Full::new(Bytes::from(body))) else {
        return Outcome::Rejected("configuration");
    };
    request.headers_mut().extend(headers);
    let mut builder = http1::Builder::new();
    builder.max_buf_size(MAX_HEADERS);
    let Ok((mut sender, connection)) = builder.handshake(TokioIo::new(stream)).await else {
        return Outcome::NotSent;
    };
    // Poll both halves in this task so cancellation always closes the stream.
    let read = async {
        let response = sender.send_request(request).await.ok()?;
        let status = response.status();
        let headers = response.headers();
        let reset = context.reset_seconds(headers).and_then(delay_seconds);
        let retry_after = headers
            .get(header::RETRY_AFTER)
            .and_then(|value| retry_after(value, SystemTime::now()))
            .max(reset);
        let body = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .ok()?
            .to_bytes();
        Some(context.classify(status, &body, retry_after))
    };
    let drive = async {
        tokio::pin!(read);
        tokio::select! {
            result = &mut read => result,
            _ = connection => read.await,
        }
    };
    timeout(REQUEST_TIMEOUT, drive)
        .await
        .ok()
        .flatten()
        .unwrap_or(Outcome::Unknown)
}

fn delay_seconds(value: &http::HeaderValue) -> Option<u64> {
    let raw = value.to_str().ok()?;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(raw.parse().unwrap_or(u64::MAX))
}

fn retry_after(value: &http::HeaderValue, now: SystemTime) -> Option<u64> {
    if let Some(seconds) = delay_seconds(value) {
        return Some(seconds);
    }
    let date = httpdate::parse_http_date(value.to_str().ok()?).ok()?;
    let wait = date.duration_since(now).ok()?;
    Some(wait.as_secs() + u64::from(wait.subsec_nanos() != 0))
}
