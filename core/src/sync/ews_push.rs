//! Per-account Exchange EWS Streaming Notifications push watcher.
//!
//! Mirrors [`super::idle`]: one long-lived authenticated HTTP/1.1 connection
//! subscribes to `inbox` via `Subscribe` (`StreamingSubscriptionRequest`) and
//! holds a 15-minute `GetStreamingEvents` chunked response stream. When
//! Exchange pushes an inbox change event, the watcher wakes the account's
//! regular sync worker (`notify_reconcile_inbox`). The watcher never touches
//! storage directly; if the server does not support streaming subscriptions or
//! drops the connection, the sync worker seamlessly falls back to its normal
//! polling interval.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::idle::{IdleHealth, WatchContext};
use super::manager::{Shared, SyncError, WorkerToken, with_store};
use super::writeback::retry_delay;
use crate::accounts::sync_plan::PlanError;
use crate::error::ErrorCode;
use crate::ews::{EwsClient, EwsError, STREAM_HEARTBEAT_TIMEOUT, StreamingEnvelope};

/// `GetStreamingEvents` `ConnectionTimeout` in minutes (Exchange allows 1..=30).
const STREAM_TIMEOUT_MINUTES: u8 = 15;
/// More change pushes than this per [`RATE_WINDOW`] triggers a disconnect and
/// backoff so a misbehaving server cannot storm the sync worker.
const RATE_LIMIT: usize = 60;
/// Maximum total streaming envelopes (including empty heartbeats) accepted per
/// [`RATE_WINDOW`] before dropping the stream and backing off.
const ENVELOPE_RATE_LIMIT: usize = 120;
/// Maximum consecutive `ConnectionStatus=Closed` in-place re-opens allowed per
/// [`RATE_WINDOW`] (a healthy 15-minute window closes at most once per 15 min).
const CLOSED_REOPEN_LIMIT: usize = 6;
const RATE_WINDOW: Duration = Duration::from_secs(60);

/// Why a connection attempt did not yield an authenticated `EwsClient`.
pub(super) enum ConnectFailure {
    Ews(EwsError),
    Retry,
    Disable,
    Stop,
}

/// Why a single streaming connection ended.
enum Ended {
    Stop,
    Reconnect,
    Retry,
    Disabled,
    Unsupported,
}

/// Production entry: resolves the EWS sync plan and connects through the
/// account's configured route + TLS pin + NTLMv2/SPNEGO on every attempt.
pub(super) async fn run(shared: Arc<Shared>, token: WorkerToken, context: WatchContext) {
    watch(
        || connect(shared.clone(), token.clone()),
        context,
        STREAM_HEARTBEAT_TIMEOUT,
    )
    .await;
}

async fn connect(shared: Arc<Shared>, token: WorkerToken) -> Result<EwsClient, ConnectFailure> {
    let id = token.account_id.clone();
    let plan = match with_store(&shared, &token, move |service| Ok(service.ews_plan(&id))).await {
        Ok(Ok(Some(plan))) if plan.mailbox_source_id == token.source => plan,
        Ok(Ok(_)) => return Err(ConnectFailure::Stop),
        Ok(Err(PlanError::Account(error))) if error.code == ErrorCode::NotFound => {
            return Err(ConnectFailure::Stop);
        }
        Ok(Err(PlanError::Account(error)))
            if matches!(
                error.code,
                ErrorCode::StorageIncompatible | ErrorCode::Validation | ErrorCode::Forbidden
            ) =>
        {
            return Err(ConnectFailure::Disable);
        }
        Ok(Err(PlanError::Account(_))) => return Err(ConnectFailure::Retry),
        Ok(Err(PlanError::CredentialUntrusted | PlanError::CredentialMissing)) => {
            return Err(ConnectFailure::Disable);
        }
        Err(SyncError::Stale | SyncError::Closed) => return Err(ConnectFailure::Stop),
        Err(SyncError::Imap(_) | SyncError::Storage(_)) => return Err(ConnectFailure::Retry),
    };
    EwsClient::connect(&plan.route, &plan.endpoint, &plan.user, &plan.password)
        .await
        .map_err(ConnectFailure::Ews)
}

/// Watcher loop shared between production and mocked-stream tests.
pub(super) async fn watch<C, F>(mut connect: C, context: WatchContext, heartbeat_timeout: Duration)
where
    C: FnMut() -> F,
    F: Future<Output = Result<EwsClient, ConnectFailure>>,
{
    let mut failures = 0u32;
    loop {
        let attempt = tokio::select! {
            biased;
            () = context.control.stop.notified() => return,
            attempt = connect() => attempt,
        };
        let client = match attempt {
            Ok(client) => client,
            Err(ConnectFailure::Stop) => return,
            Err(ConnectFailure::Disable) => {
                context.set_health(IdleHealth::Disabled);
                return;
            }
            Err(ConnectFailure::Ews(error)) if disables(&error) => {
                context.set_health(IdleHealth::Disabled);
                return;
            }
            Err(ConnectFailure::Ews(error)) if is_unsupported(&error) => {
                context.set_health(IdleHealth::Unsupported);
                return;
            }
            Err(ConnectFailure::Ews(_) | ConnectFailure::Retry) => {
                if !backoff(&context, &mut failures).await {
                    return;
                }
                continue;
            }
        };
        let started = Instant::now();
        let ended = serve(client, &context, heartbeat_timeout).await;
        if started.elapsed() >= context.timing.stable_after {
            failures = 0;
        }
        match ended {
            Ended::Stop => return,
            Ended::Unsupported => {
                context.set_health(IdleHealth::Unsupported);
                return;
            }
            Ended::Disabled => {
                context.set_health(IdleHealth::Disabled);
                return;
            }
            Ended::Reconnect => context.set_health(IdleHealth::Reconnecting),
            Ended::Retry => {
                if !backoff(&context, &mut failures).await {
                    return;
                }
            }
        }
    }
}

fn disables(error: &EwsError) -> bool {
    match error {
        EwsError::Authentication
        | EwsError::AuthUnsupported
        | EwsError::Net(crate::net::NetError::Certificate(_)) => true,
        EwsError::Server { code } => matches!(
            code.as_str(),
            "ErrorSubscriptionAccessDenied" | "ErrorNonExistentMailbox"
        ),
        _ => false,
    }
}

fn is_unsupported(error: &EwsError) -> bool {
    match error {
        EwsError::NotFound => true,
        EwsError::Server { code } => matches!(
            code.as_str(),
            "ErrorInvalidSubscriptionRequest"
                | "ErrorSchemaValidation"
                | "ErrorInvalidServerVersion"
                | "ErrorInvalidRequest"
        ),
        _ => false,
    }
}

fn is_subscription_expired(error: &EwsError) -> bool {
    matches!(
        error,
        EwsError::Server { code }
            if matches!(
                code.as_str(),
                "ErrorSubscriptionNotFound" | "ErrorInvalidSubscription"
            )
    )
}

fn end_for(error: &EwsError) -> Ended {
    if disables(error) {
        Ended::Disabled
    } else if is_unsupported(error) {
        Ended::Unsupported
    } else {
        Ended::Retry
    }
}

async fn backoff(context: &WatchContext, failures: &mut u32) -> bool {
    context.set_health(IdleHealth::Reconnecting);
    let delay = retry_delay(*failures);
    *failures = failures.saturating_add(1);
    tokio::select! {
        biased;
        () = context.control.stop.notified() => false,
        () = context.control.reconnect.notified() => true,
        () = tokio::time::sleep(delay) => true,
    }
}

/// Runs one authenticated EWS connection: subscribes to Inbox streaming
/// notifications and loops 15-minute `GetStreamingEvents` windows until
/// stopped, reconnected, expired beyond retry budget, or errored.
async fn serve(
    mut client: EwsClient,
    context: &WatchContext,
    heartbeat_timeout: Duration,
) -> Ended {
    // Consume any sleep/reconnect permit emitted while dialing this brand-new
    // connection so `Subscribe` is not needlessly aborted right after connect.
    let _ = tokio::time::timeout(Duration::ZERO, context.control.reconnect.notified()).await;
    let mut subscription_id = match subscribe_cancellable(&mut client, context).await {
        Ok(id) => id,
        Err(ended) => return ended,
    };
    context.set_health(IdleHealth::Live);
    context.sync_wake.notify_reconcile_inbox();

    let mut events: VecDeque<Instant> = VecDeque::new();
    let mut all_envelopes: VecDeque<Instant> = VecDeque::new();
    let mut closed_reopens: VecDeque<Instant> = VecDeque::new();
    let mut resubscribe_attempts = 0u8;

    loop {
        let mut stream = tokio::select! {
            biased;
            () = context.control.stop.notified() => {
                best_effort_unsubscribe(&mut client, &subscription_id, context).await;
                return Ended::Stop;
            }
            () = context.control.reconnect.notified() => {
                best_effort_unsubscribe(&mut client, &subscription_id, context).await;
                return Ended::Reconnect;
            }
            opened = client.open_streaming_events(&subscription_id, STREAM_TIMEOUT_MINUTES) => {
                match opened {
                    Ok(stream) => stream,
                    Err(error) if is_subscription_expired(&error) && resubscribe_attempts == 0 => {
                        resubscribe_attempts = 1;
                        match subscribe_cancellable(&mut client, context).await {
                            Ok(fresh) => {
                                subscription_id = fresh;
                                context.sync_wake.notify_reconcile_inbox();
                                continue;
                            }
                            Err(ended) => return ended,
                        }
                    }
                    Err(error) => return end_for(&error),
                }
            }
        };

        let mut quiet_until: Option<Instant> = None;
        let mut stream_deadline = Instant::now() + heartbeat_timeout;
        let mut saw_closed = false;
        let mut expired = false;

        loop {
            let remaining = stream_deadline.saturating_duration_since(Instant::now());
            let next = tokio::select! {
                biased;
                () = context.control.stop.notified() => {
                    // HTTP/1.1 cannot multiplex `Unsubscribe` onto an in-flight
                    // chunked response body; dropping `stream` + `client` closes
                    // the TCP socket, and Exchange expires the streaming subscription.
                    drop(stream);
                    return Ended::Stop;
                }
                () = context.control.reconnect.notified() => {
                    // Same HTTP/1.1 stream constraint on sleep/network reconnect:
                    // closing the stale socket tears down the server-side stream.
                    drop(stream);
                    return Ended::Reconnect;
                }
                () = async {
                    match quiet_until {
                        Some(deadline) => tokio::time::sleep_until(deadline).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    quiet_until = None;
                    context.sync_wake.notify_reconcile_inbox();
                    continue;
                }
                envelope = stream.next_envelope(remaining) => envelope,
            };

            if matches!(next, Ok(Some(_))) {
                let now = Instant::now();
                all_envelopes.push_back(now);
                while all_envelopes
                    .front()
                    .is_some_and(|first| now.duration_since(*first) > RATE_WINDOW)
                {
                    all_envelopes.pop_front();
                }
                if all_envelopes.len() > ENVELOPE_RATE_LIMIT {
                    drop(stream);
                    return Ended::Retry;
                }
            }

            match next {
                Ok(Some(StreamingEnvelope::Heartbeat)) => {
                    resubscribe_attempts = 0;
                    stream_deadline = Instant::now() + heartbeat_timeout;
                }
                Ok(Some(StreamingEnvelope::Changed)) => {
                    resubscribe_attempts = 0;
                    let now = Instant::now();
                    stream_deadline = now + heartbeat_timeout;
                    events.push_back(now);
                    while events
                        .front()
                        .is_some_and(|first| now.duration_since(*first) > RATE_WINDOW)
                    {
                        events.pop_front();
                    }
                    if events.len() > RATE_LIMIT {
                        drop(stream);
                        return Ended::Retry;
                    }
                    quiet_until.get_or_insert(now + context.timing.debounce);
                }
                Ok(Some(StreamingEnvelope::Closed { changed })) => {
                    resubscribe_attempts = 0;
                    if changed || quiet_until.take().is_some() {
                        context.sync_wake.notify_reconcile_inbox();
                    }
                    saw_closed = true;
                    break;
                }
                Ok(None) => {
                    if quiet_until.take().is_some() {
                        context.sync_wake.notify_reconcile_inbox();
                    }
                    break;
                }
                Err(error) if is_subscription_expired(&error) && resubscribe_attempts == 0 => {
                    resubscribe_attempts = 1;
                    expired = true;
                    break;
                }
                Err(error) => {
                    drop(stream);
                    return end_for(&error);
                }
            }
        }

        if expired {
            if !stream.finish_eof().await {
                return Ended::Retry;
            }
            match subscribe_cancellable(&mut client, context).await {
                Ok(fresh) => {
                    subscription_id = fresh;
                    context.sync_wake.notify_reconcile_inbox();
                    continue;
                }
                Err(ended) => return ended,
            }
        }

        if !saw_closed {
            // Unexpected EOF without `ConnectionStatus=Closed`: reconnect with
            // backoff so a proxy that terminates responses immediately cannot spin.
            return Ended::Retry;
        }
        let now = Instant::now();
        closed_reopens.push_back(now);
        while closed_reopens
            .front()
            .is_some_and(|first| now.duration_since(*first) > RATE_WINDOW)
        {
            closed_reopens.pop_front();
        }
        if closed_reopens.len() > CLOSED_REOPEN_LIMIT {
            return Ended::Retry;
        }
        if !stream.finish_eof().await {
            return Ended::Retry;
        }
    }
}

async fn subscribe_cancellable(
    client: &mut EwsClient,
    context: &WatchContext,
) -> Result<String, Ended> {
    tokio::select! {
        biased;
        () = context.control.stop.notified() => Err(Ended::Stop),
        () = context.control.reconnect.notified() => Err(Ended::Reconnect),
        sub = client.subscribe_streaming_inbox() => sub.map_err(|error| end_for(&error)),
    }
}

async fn best_effort_unsubscribe(
    client: &mut EwsClient,
    subscription_id: &str,
    context: &WatchContext,
) {
    let _ = tokio::time::timeout(
        context.timing.cleanup,
        client.unsubscribe_streaming(subscription_id),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::idle::{IdleControl, Timing};
    use crate::sync::manager::SyncWake;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::watch;

    const SOAP_MESSAGES: &str = "http://schemas.microsoft.com/exchange/services/2006/messages";
    const SOAP_TYPES: &str = "http://schemas.microsoft.com/exchange/services/2006/types";

    fn soap_response(op: &str, inner: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
            <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
            xmlns:m=\"{SOAP_MESSAGES}\" xmlns:t=\"{SOAP_TYPES}\">\
            <s:Body><m:{op}Response><m:ResponseMessages>\
            <m:{op}ResponseMessage ResponseClass=\"Success\">\
            <m:ResponseCode>NoError</m:ResponseCode>{inner}\
            </m:{op}ResponseMessage></m:ResponseMessages></m:{op}Response></s:Body></s:Envelope>"
        )
    }

    fn soap_error(op: &str, code: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
            <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
            xmlns:m=\"{SOAP_MESSAGES}\" xmlns:t=\"{SOAP_TYPES}\">\
            <s:Body><m:{op}Response><m:ResponseMessages>\
            <m:{op}ResponseMessage ResponseClass=\"Error\">\
            <m:ResponseCode>{code}</m:ResponseCode>\
            </m:{op}ResponseMessage></m:ResponseMessages></m:{op}Response></s:Body></s:Envelope>"
        )
    }

    fn chunk(data: &str) -> Vec<u8> {
        format!("{:x}\r\n{data}\r\n", data.len()).into_bytes()
    }

    async fn read_http_request(stream: &mut tokio::io::DuplexStream) -> (String, String) {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0, "client disconnected before full request");
            bytes.extend_from_slice(&buf[..n]);
            if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8(bytes[..pos].to_vec()).unwrap();
                let len = head
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if bytes.len() >= pos + 4 + len {
                    let body = String::from_utf8(bytes[pos + 4..pos + 4 + len].to_vec()).unwrap();
                    return (head, body);
                }
            }
        }
    }

    async fn write_reply(stream: &mut tokio::io::DuplexStream, extra_headers: &str, body: &str) {
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/xml; charset=utf-8\r\n{extra_headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).await.unwrap();
    }

    async fn write_chunked_headers(stream: &mut tokio::io::DuplexStream) {
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/xml; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .unwrap();
    }

    fn test_context() -> (
        WatchContext,
        watch::Receiver<IdleHealth>,
        Arc<SyncWake>,
        Arc<IdleControl>,
    ) {
        let (health_tx, health_rx) = watch::channel(IdleHealth::Starting);
        let wake = Arc::new(SyncWake::default());
        let control = Arc::new(IdleControl::default());
        let ctx = WatchContext {
            health: Arc::new(health_tx),
            sync_wake: wake.clone(),
            control: control.clone(),
            timing: Timing {
                reidle: Duration::from_secs(240),
                debounce: Duration::from_millis(50),
                stable_after: Duration::from_secs(60),
                cleanup: Duration::from_millis(200),
            },
            diagnostics: None,
        };
        (ctx, health_rx, wake, control)
    }

    #[tokio::test]
    async fn ews_streaming_forwards_affinity_cookie_wakes_on_events_and_reopens_after_closed() {
        let (client_io, mut server_io) = tokio::io::duplex(64 * 1024);
        let client = EwsClient::test_stream(Box::new(client_io)).await;
        let server = tokio::spawn(async move {
            // 1. Subscribe returns SubscriptionId + CAS affinity Set-Cookie.
            let (head, body) = read_http_request(&mut server_io).await;
            assert!(head.contains("Subscribe"));
            assert!(body.contains("StreamingSubscriptionRequest"));
            write_reply(
                &mut server_io,
                "Set-Cookie: X-BackEndCookie=mailbox-node-1; Path=/ews; HttpOnly\r\n",
                &soap_response("Subscribe", "<m:SubscriptionId>sub-001</m:SubscriptionId>"),
            )
            .await;

            // 2. First GetStreamingEvents MUST carry the Cookie header.
            let (head, body) = read_http_request(&mut server_io).await;
            assert!(head.contains("GetStreamingEvents"));
            assert!(
                head.to_ascii_lowercase()
                    .contains("cookie: x-backendcookie=mailbox-node-1"),
                "CAS affinity cookie missing: {head}"
            );
            assert!(body.contains("<t:SubscriptionId>sub-001</t:SubscriptionId>"));
            write_chunked_headers(&mut server_io).await;

            // Heartbeat (no wake), NewMailEvent (wakes after debounce), then Closed.
            let heartbeat = soap_response(
                "GetStreamingEvents",
                "<m:ConnectionStatus>OK</m:ConnectionStatus>",
            );
            server_io.write_all(&chunk(&heartbeat)).await.unwrap();
            let new_mail = soap_response(
                "GetStreamingEvents",
                "<m:Notifications><t:Notification><t:SubscriptionId>sub-001</t:SubscriptionId><t:NewMailEvent/></t:Notification></m:Notifications><m:ConnectionStatus>OK</m:ConnectionStatus>",
            );
            server_io.write_all(&chunk(&new_mail)).await.unwrap();
            let closed = soap_response(
                "GetStreamingEvents",
                "<m:ConnectionStatus>Closed</m:ConnectionStatus>",
            );
            server_io.write_all(&chunk(&closed)).await.unwrap();
            server_io.write_all(b"0\r\n\r\n").await.unwrap();

            // 3. Watcher immediately re-opens GetStreamingEvents on the same connection.
            let (head, body) = read_http_request(&mut server_io).await;
            assert!(head.contains("GetStreamingEvents"));
            assert!(body.contains("<t:SubscriptionId>sub-001</t:SubscriptionId>"));
            write_chunked_headers(&mut server_io).await;
            let modified = soap_response(
                "GetStreamingEvents",
                "<m:Notifications><t:Notification><t:SubscriptionId>sub-001</t:SubscriptionId><t:ModifiedEvent/></t:Notification></m:Notifications><m:ConnectionStatus>OK</m:ConnectionStatus>",
            );
            server_io.write_all(&chunk(&modified)).await.unwrap();
            // Hold open until client stops.
            let mut drain = [0u8; 64];
            let _ = server_io.read(&mut drain).await;
        });

        let (ctx, health_rx, wake, control) = test_context();
        let clients = Arc::new(Mutex::new(VecDeque::from([client])));
        let watcher = tokio::spawn(watch(
            move || {
                let next = clients.lock().unwrap().pop_front();
                async move { next.ok_or(ConnectFailure::Stop) }
            },
            ctx,
            Duration::from_secs(5),
        ));

        // Initial connect wake.
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .unwrap();
        assert_eq!(*health_rx.borrow(), IdleHealth::Live);

        // NewMailEvent + ModifiedEvent across re-opened stream wake sync.
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .unwrap();

        control.stop.notify_one();
        tokio::time::timeout(Duration::from_secs(2), watcher)
            .await
            .unwrap()
            .unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn ews_streaming_resubscribes_on_expired_subscription_and_handles_unsupported() {
        // 1. Expired subscription triggers in-place re-subscribe.
        let (client_io, mut server_io) = tokio::io::duplex(64 * 1024);
        let client = EwsClient::test_stream(Box::new(client_io)).await;
        let server = tokio::spawn(async move {
            let _ = read_http_request(&mut server_io).await;
            write_reply(
                &mut server_io,
                "",
                &soap_response("Subscribe", "<m:SubscriptionId>sub-old</m:SubscriptionId>"),
            )
            .await;

            let (_, body) = read_http_request(&mut server_io).await;
            assert!(body.contains("sub-old"));
            write_chunked_headers(&mut server_io).await;
            let expired = soap_error("GetStreamingEvents", "ErrorSubscriptionNotFound");
            server_io.write_all(&chunk(&expired)).await.unwrap();
            server_io.write_all(b"0\r\n\r\n").await.unwrap();

            // Watcher re-subscribes cleanly.
            let (head, _) = read_http_request(&mut server_io).await;
            assert!(head.contains("Subscribe"));
            write_reply(
                &mut server_io,
                "",
                &soap_response("Subscribe", "<m:SubscriptionId>sub-new</m:SubscriptionId>"),
            )
            .await;

            let (_, body) = read_http_request(&mut server_io).await;
            assert!(body.contains("sub-new"));
            write_chunked_headers(&mut server_io).await;
            let hb = soap_response(
                "GetStreamingEvents",
                "<m:ConnectionStatus>OK</m:ConnectionStatus>",
            );
            server_io.write_all(&chunk(&hb)).await.unwrap();
            let mut drain = [0u8; 64];
            let _ = server_io.read(&mut drain).await;
        });

        let (ctx, health_rx, wake, control) = test_context();
        let clients = Arc::new(Mutex::new(VecDeque::from([client])));
        let watcher = tokio::spawn(watch(
            move || {
                let next = clients.lock().unwrap().pop_front();
                async move { next.ok_or(ConnectFailure::Stop) }
            },
            ctx,
            Duration::from_secs(5),
        ));
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .unwrap();
        // Second wake arrives after re-subscribe succeeds.
        tokio::time::timeout(Duration::from_secs(2), wake.notified())
            .await
            .unwrap();
        assert_eq!(*health_rx.borrow(), IdleHealth::Live);
        control.stop.notify_one();
        watcher.await.unwrap();
        server.await.unwrap();

        // 2. Unsupported subscription sets IdleHealth::Unsupported and stops cleanly.
        let (client_io, mut server_io) = tokio::io::duplex(64 * 1024);
        let client = EwsClient::test_stream(Box::new(client_io)).await;
        let server = tokio::spawn(async move {
            let _ = read_http_request(&mut server_io).await;
            write_reply(
                &mut server_io,
                "",
                &soap_error("Subscribe", "ErrorInvalidSubscriptionRequest"),
            )
            .await;
        });
        let (ctx, health_rx, _wake, _control) = test_context();
        let clients = Arc::new(Mutex::new(VecDeque::from([client])));
        watch(
            move || {
                let next = clients.lock().unwrap().pop_front();
                async move { next.ok_or(ConnectFailure::Stop) }
            },
            ctx,
            Duration::from_secs(5),
        )
        .await;
        assert_eq!(*health_rx.borrow(), IdleHealth::Unsupported);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn ews_streaming_enforces_heartbeat_timeout_and_envelope_size_cap() {
        // 1. Silence past heartbeat timeout drops stream and enters Reconnecting.
        let (client_io, mut server_io) = tokio::io::duplex(64 * 1024);
        let client = EwsClient::test_stream(Box::new(client_io)).await;
        let server = tokio::spawn(async move {
            let _ = read_http_request(&mut server_io).await;
            write_reply(
                &mut server_io,
                "",
                &soap_response(
                    "Subscribe",
                    "<m:SubscriptionId>sub-quiet</m:SubscriptionId>",
                ),
            )
            .await;
            let _ = read_http_request(&mut server_io).await;
            write_chunked_headers(&mut server_io).await;
            // Send nothing; let heartbeat timeout fire.
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let (ctx, mut health_rx, _wake, control) = test_context();
        let clients = Arc::new(Mutex::new(VecDeque::from([client])));
        let watcher = tokio::spawn(watch(
            move || {
                let next = clients.lock().unwrap().pop_front();
                async move { next.ok_or(ConnectFailure::Stop) }
            },
            ctx,
            Duration::from_millis(80),
        ));
        tokio::time::timeout(Duration::from_secs(2), async {
            while *health_rx.borrow() != IdleHealth::Reconnecting {
                health_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        control.stop.notify_one();
        watcher.await.unwrap();
        server.abort();

        // 2. Oversized (> 1 MiB) streaming envelope is rejected with TooLarge.
        let (client_io, mut server_io) = tokio::io::duplex(256 * 1024);
        let mut client = EwsClient::test_stream(Box::new(client_io)).await;
        let server = tokio::spawn(async move {
            let _ = read_http_request(&mut server_io).await;
            write_chunked_headers(&mut server_io).await;
            let huge = "A".repeat(128 * 1024);
            for _ in 0..10 {
                if server_io.write_all(&chunk(&huge)).await.is_err() {
                    break;
                }
            }
        });
        let mut stream = client
            .open_streaming_events("sub-huge", STREAM_TIMEOUT_MINUTES)
            .await
            .unwrap();
        let err = stream
            .next_envelope(Duration::from_secs(5))
            .await
            .unwrap_err();
        assert_eq!(err, EwsError::TooLarge);
        drop(stream);
        drop(client);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn ews_streaming_backs_off_on_rapid_repeated_closed_reopens() {
        let (client_io, mut server_io) = tokio::io::duplex(64 * 1024);
        let client = EwsClient::test_stream(Box::new(client_io)).await;
        let server = tokio::spawn(async move {
            let _ = read_http_request(&mut server_io).await;
            write_reply(
                &mut server_io,
                "",
                &soap_response("Subscribe", "<m:SubscriptionId>sub-spin</m:SubscriptionId>"),
            )
            .await;
            let closed = soap_response(
                "GetStreamingEvents",
                "<m:ConnectionStatus>Closed</m:ConnectionStatus>",
            );
            for _ in 0..=CLOSED_REOPEN_LIMIT {
                let _ = read_http_request(&mut server_io).await;
                write_chunked_headers(&mut server_io).await;
                server_io.write_all(&chunk(&closed)).await.unwrap();
                server_io.write_all(b"0\r\n\r\n").await.unwrap();
            }
        });
        let (ctx, mut health_rx, _wake, control) = test_context();
        let clients = Arc::new(Mutex::new(VecDeque::from([client])));
        let watcher = tokio::spawn(watch(
            move || {
                let next = clients.lock().unwrap().pop_front();
                async move { next.ok_or(ConnectFailure::Stop) }
            },
            ctx,
            Duration::from_secs(5),
        ));
        tokio::time::timeout(Duration::from_secs(2), async {
            while *health_rx.borrow() != IdleHealth::Reconnecting {
                health_rx.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        control.stop.notify_one();
        watcher.await.unwrap();
        server.await.unwrap();
    }
}
