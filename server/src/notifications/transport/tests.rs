use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn tls_configs() -> (rustls::ServerConfig, ClientConfig) {
    let key = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
    let cert = key.cert.der().clone();
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.clone()],
            rustls::pki_types::PrivateKeyDer::try_from(key.signing_key.serialize_der()).unwrap(),
        )
        .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert).unwrap();
    let client = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    (server, client)
}

async fn read_post(stream: &mut (impl AsyncRead + Unpin), body_len: usize) -> (String, Vec<u8>) {
    let mut input = Vec::new();
    loop {
        assert!(stream.read_buf(&mut input).await.unwrap() > 0 && input.len() <= 4096);
        if let Some(at) = input.windows(4).position(|part| part == b"\r\n\r\n")
            && input.len() >= at + 4 + body_len
        {
            let body = input.split_off(at + 4);
            let headers = String::from_utf8(input).unwrap();
            assert!(headers.contains("\r\naccept-encoding: identity\r\n"));
            assert!(headers.contains(&format!("\r\ncontent-length: {body_len}\r\n")));
            assert_eq!(body.len(), body_len);
            return (headers, body);
        }
    }
}

async fn local_tls(host: &str, response: &[u8]) -> Outcome {
    tls_request(host, Some(response), false).await
}

async fn tls_request(host: &str, response: Option<&[u8]>, push: bool) -> Outcome {
    use crate::notifications::push_wire;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use web_push_native::{
        Auth,
        p256::{
            SecretKey,
            elliptic_curve::{Generate, sec1::ToSec1Point},
        },
    };
    let (server, client) = tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = Url::parse(&format!("https://{host}:{}/test?q=1", addr.port())).unwrap();
    let keys = push.then(|| (SecretKey::generate(), Auth::generate()));
    let (request, context) = if let Some((secret, auth)) = &keys {
        let subscription = push_wire::Subscription {
            endpoint: url.to_string(),
            p256dh: URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(false).as_bytes()),
            auth: URL_SAFE_NO_PAD.encode(auth),
        };
        let test = push_wire::PushNotice::Test {
            display_id: uuid::Uuid::new_v4(),
        };
        (
            subscription
                .prepare(
                    &push_wire::Signatures::default(),
                    &push_wire::generate_key().unwrap(),
                    None,
                    &test,
                    29,
                )
                .unwrap(),
            ResponseContext::WebPush,
        )
    } else {
        (
            PreparedRequest {
                url: url.clone(),
                headers: http::HeaderMap::new(),
                body: b"{}".to_vec(),
            },
            ResponseContext::Webhook,
        )
    };
    let body_len = request.body.len();
    let response = response.map(<[u8]>::to_vec);
    let receiver = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let Ok(mut stream) = tokio_rustls::TlsAcceptor::from(Arc::new(server))
            .accept(tcp)
            .await
        else {
            return;
        };
        let (headers, body) = read_post(&mut stream, body_len).await;
        assert!(headers.starts_with("POST /test?q=1 HTTP/1.1\r\n"));
        if let Some((secret, auth)) = keys {
            assert!(headers.contains("ttl: 29\r\n"));
            assert!(headers.contains("authorization: vapid t="));
            let plain = web_push_native::decrypt(body, &secret, &auth).unwrap();
            let notice: serde_json::Value = serde_json::from_slice(&plain).unwrap();
            assert_eq!(notice["kind"], "test");
            assert_eq!(notice["count"], 2);
        }
        let Some(response) = response else {
            // The peer received the complete POST. Keep TLS open past the request deadline.
            tokio::time::pause();
            tokio::time::advance(REQUEST_TIMEOUT + Duration::from_secs(1)).await;
            tokio::time::resume();
            let mut byte = [0];
            let eof = timeout(Duration::from_secs(2), stream.read(&mut byte)).await;
            assert!(matches!(eof, Ok(Ok(0) | Err(_))));
            return;
        };
        stream.write_all(&response).await.unwrap();
        let _ = stream.shutdown().await;
    });
    let tcp = TcpStream::connect(addr).await.unwrap();
    let outcome = match secure(tcp, &url, Arc::new(client)).await {
        Ok(tls) => exchange(tls, request, context).await,
        Err(outcome) => outcome,
    };
    receiver.await.unwrap();
    outcome
}

#[tokio::test]
async fn disconnect_during_tls_handshake_is_definitely_unsent() {
    let (_, client) = tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tcp = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let url = Url::parse("https://localhost/test").unwrap();
    let disconnect = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        // Consume the first handshake record, then close before sending a ServerHello.
        let mut header = [0; 5];
        peer.read_exact(&mut header).await.unwrap();
        assert_eq!(header[0], 22);
        let mut hello = vec![0; u16::from_be_bytes([header[3], header[4]]) as usize];
        peer.read_exact(&mut hello).await.unwrap();
        peer.shutdown().await.unwrap();
    };
    let (attempt, ()) = tokio::join!(secure(tcp, &url, Arc::new(client)), disconnect);
    assert_eq!(attempt.err(), Some(Outcome::NotSent));
}

#[tokio::test]
async fn tls_uses_original_name_and_closes_without_following_redirects() {
    let ok = b"HTTP/1.1 204 No Content\r\n\r\n";
    assert_eq!(local_tls("localhost", ok).await, Outcome::Accepted);
    assert_eq!(
        local_tls("mismatch.example", ok).await,
        Outcome::Rejected("certificate")
    );
    assert_eq!(
        local_tls(
            "localhost",
            b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n"
        )
        .await,
        Outcome::Rejected("redirect")
    );
    assert_eq!(
        local_tls(
            "localhost",
            b"HTTP/1.1 429 Limited\r\nRetry-After: 15\r\nContent-Length: 0\r\n\r\n"
        )
        .await,
        Outcome::RateLimited(Some(15))
    );
    assert_eq!(local_tls("localhost", b"").await, Outcome::Unknown);
    assert_eq!(
        local_tls(
            "localhost",
            b"HTTP/1.1 200 OK\r\nContent-Length: 70000\r\n\r\nx"
        )
        .await,
        Outcome::Unknown
    );
}

#[tokio::test]
async fn tls_timeout_after_the_post_closes_the_connection_with_unknown_delivery() {
    assert_eq!(
        tls_request("localhost", None, false).await,
        Outcome::Unknown
    );
}

#[tokio::test]
async fn tls_requires_a_complete_bounded_response_before_acknowledging_delivery() {
    for (size, expected) in [
        (MAX_BODY, Outcome::Accepted),
        (MAX_BODY + 1, Outcome::Unknown),
    ] {
        let mut response =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n").into_bytes();
        response.resize(response.len() + size, b'x');
        assert_eq!(local_tls("localhost", &response).await, expected);
    }
    assert_eq!(
        local_tls(
            "localhost",
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"
        )
        .await,
        Outcome::Rejected("forbidden")
    );
    assert_eq!(
        local_tls(
            "localhost",
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx"
        )
        .await,
        Outcome::Unknown
    );
}

#[tokio::test]
async fn controlled_web_push_service_decrypts_only_the_signed_test_request() {
    let response = b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n";
    assert_eq!(
        tls_request("localhost", Some(response), true).await,
        Outcome::Accepted
    );
}

// Exercise Hyper's real response header parsing without resolving a provider hostname.
async fn provider_reply(
    context: ResponseContext,
    status: u16,
    headers: &str,
    body: &str,
) -> Outcome {
    let (stream, mut peer) = tokio::io::duplex(2048);
    let request = PreparedRequest {
        url: Url::parse("https://example.test/send").unwrap(),
        headers: http::HeaderMap::new(),
        body: b"{}".to_vec(),
    };
    let reply = async {
        let (_, body_bytes) = read_post(&mut peer, 2).await;
        assert_eq!(body_bytes, b"{}");
        let raw = format!(
            "HTTP/1.1 {status} Test\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        peer.write_all(raw.as_bytes()).await.unwrap();
    };
    tokio::join!(exchange(stream, request, context), reply).0
}

#[tokio::test]
async fn provider_limits_respect_the_applicable_longest_wait() {
    use ResponseContext::{Feishu, Wecom};
    let reset = "X-Ogw-Ratelimit-Reset: 52\r\nRetry-After: 2\r\n";
    for status in [429, 400] {
        assert_eq!(
            provider_reply(Feishu, status, reset, r#"{"code":99991400}"#).await,
            Outcome::RateLimited(Some(52))
        );
    }
    assert_eq!(
        provider_reply(Feishu, 200, reset, r#"{"code":11232}"#).await,
        Outcome::RateLimited(Some(52))
    );
    assert_eq!(
        provider_reply(
            Feishu,
            429,
            "x-ogw-ratelimit-reset: 3\r\nRetry-After: 80\r\n",
            "{}"
        )
        .await,
        Outcome::RateLimited(Some(80))
    );
    assert_eq!(
        provider_reply(Feishu, 400, reset, r#"{"code":19021}"#).await,
        Outcome::Rejected("feishuSignature")
    );
    assert_eq!(
        provider_reply(
            Feishu,
            200,
            "x-ogw-ratelimit-reset: -2\r\n",
            r#"{"code":11232}"#
        )
        .await,
        Outcome::RateLimited(None)
    );
    assert_eq!(
        provider_reply(Wecom, 429, reset, "{}").await,
        Outcome::RateLimited(Some(2))
    );
    assert_eq!(
        provider_reply(Wecom, 200, "Retry-After: 72\r\n", r#"{"errcode":45009}"#).await,
        Outcome::RateLimited(Some(72))
    );
    assert_eq!(
        provider_reply(Wecom, 400, reset, r#"{"errcode":45009}"#).await,
        Outcome::Unknown
    );
}

#[test]
fn retry_after_supports_all_http_dates_without_rounding_down() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_millis(784_111_725_500);
    let parse = |s: &'static str| retry_after(&http::HeaderValue::from_static(s), now);
    for date in [
        "Sun, 06 Nov 1994 08:49:37 GMT",
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
    ] {
        assert_eq!(parse(date), Some(52));
    }
    assert_eq!(parse("Sun, 06 Nov 1994 08:48:00 GMT"), None);
    assert_eq!(parse("60"), Some(60));
    assert_eq!(parse("0"), Some(0));
    assert_eq!(parse("18446744073709551616"), Some(u64::MAX));
    for invalid in ["-1", "+2", "1.1", "tomorrow", ""] {
        assert_eq!(parse(invalid), None);
    }
}

#[tokio::test]
async fn unreadable_encoded_success_is_not_retried_or_accepted() {
    assert_eq!(
        provider_reply(
            ResponseContext::Feishu,
            200,
            "Content-Encoding: gzip\r\n",
            "unreadable"
        )
        .await,
        Outcome::Unknown
    );
}

#[tokio::test]
async fn bot_posts_match_the_provider_contract_over_isolated_tls() {
    use crate::notifications::channels::{Destination, Template};
    use serde_json::{Value, json};

    let notice = Template {
        title: "MailX".into(),
        text: "有 {{count}} 封新邮件".into(),
    }
    .render("internal-id", 0, true)
    .unwrap();
    let text = "[Test] MailX\n有 2 封新邮件";
    for (config, host, path, expected, response, outcome) in [
        (
            json!({"kind":"feishu","url":"https://open.feishu.cn/open-apis/bot/v2/hook/synthetic","signingKey":"synthetic-signing-key"}),
            "open.feishu.cn",
            "/open-apis/bot/v2/hook/synthetic",
            json!({"msg_type":"text","content":{"text":text},"timestamp":"1700000000","sign":"CfsjKkk/N10N4lTgUGC0Bc2ApREWup+8ePyAM6/V9I4="}),
            json!({"StatusCode":0,"code":0,"data":{},"msg":"success"}),
            Outcome::Accepted,
        ),
        (
            json!({"kind":"wecom","url":"https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=synthetic"}),
            "qyapi.weixin.qq.com",
            "/cgi-bin/webhook/send?key=synthetic",
            json!({"msgtype":"text","text":{"content":text}}),
            json!({"errcode":45009,"errmsg":"synthetic"}),
            Outcome::RateLimited(Some(60)),
        ),
        (
            json!({"kind":"telegram","token":"42:synthetic","chatId":"-10001"}),
            "api.telegram.org",
            "/bot42:synthetic/sendMessage",
            json!({"chat_id":-10001,"text":text,"link_preview_options":{"is_disabled":true}}),
            json!({"ok":true,"result":{"message_id":0,"chat":{"id":-10001,"type":"group"}}}),
            Outcome::Accepted,
        ),
    ] {
        let destination: Destination = serde_json::from_value(config).unwrap();
        let (request, context) = destination.prepare(&notice, 1_700_000_000).unwrap();
        assert_eq!(request.url.scheme(), "https");
        let length = request.body.len();
        // Only the HTTP request uses the official host. TLS terminates on an
        // in-memory localhost peer with a certificate trusted only by this test.
        let (server, client) = tls_configs();
        let (stream, peer) = tokio::io::duplex(4096);
        let receiver = async {
            let mut peer = tokio_rustls::TlsAcceptor::from(Arc::new(server))
                .accept(peer)
                .await
                .unwrap();
            let (head, body) = read_post(&mut peer, length).await;
            assert!(head.starts_with(&format!("POST {path} HTTP/1.1\r\n")));
            assert!(head.contains(&format!("\r\nhost: {host}\r\n")));
            assert!(head.contains("\r\ncontent-type: application/json\r\n"));
            assert!(!head.contains("authorization:"));
            assert!(
                serde_json::from_slice::<Value>(&body).unwrap() == expected,
                "unexpected JSON payload for {host}"
            );
            let reply = response.to_string();
            let raw = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
                reply.len()
            );
            peer.write_all(raw.as_bytes()).await.unwrap();
            peer.shutdown().await.unwrap();
        };
        let sender = async {
            let tls = TlsConnector::from(Arc::new(client))
                .connect(ServerName::try_from("localhost").unwrap(), stream)
                .await
                .unwrap();
            exchange(tls, request, context).await
        };
        let (result, ()) = tokio::join!(sender, receiver);
        assert_eq!(result, outcome);
    }
}

/// Apply the documented APNs token rules. This only stands in for the service,
/// it does not establish that a real iPhone receives the notification.
fn apple_reply(headers: &str, origin: &str, public: &str) -> (u16, &'static str) {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
    let rejected = (403, r#"{"reason":"BadJwtToken"}"#);
    let Some((token, key)) = headers
        .lines()
        .find_map(|line| line.strip_prefix("authorization: vapid t="))
        .and_then(|value| value.split_once(", k="))
    else {
        return rejected;
    };
    let (input, signature) = token.rsplit_once('.').unwrap();
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text).unwrap();
    let claims: serde_json::Value =
        serde_json::from_slice(&decode(input.split_once('.').unwrap().1)).unwrap();
    let now = chrono::Utc::now().timestamp();
    let subject = claims["sub"].as_str().unwrap_or_default();
    let valid = key == public
        && UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, decode(key))
            .verify(input.as_bytes(), &decode(signature))
            .is_ok()
        && claims["aud"] == origin
        && claims["exp"]
            .as_i64()
            .is_some_and(|exp| (now + 1..=now + 86_400).contains(&exp))
        && (subject.starts_with("mailto:") || Url::parse(subject).is_ok());
    if valid { (201, "") } else { rejected }
}

#[tokio::test]
async fn simulated_apple_service_accepts_only_tokens_naming_the_operator() {
    use crate::notifications::push_wire::{PushNotice, Signatures, Subscription};
    use crate::notifications::push_wire::{generate_key, public_key};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use web_push_native::{
        Auth,
        p256::{
            SecretKey,
            elliptic_curve::{Generate, sec1::ToSec1Point},
        },
    };
    let origin = "https://web.push.example";
    let key = generate_key().unwrap();
    let public = public_key(&key).unwrap();
    let signatures = Signatures::default();
    let mut tokens = Vec::new();
    for (contact, expected) in [
        (Some("https://mail.example"), Outcome::Accepted),
        (Some("https://mail.example"), Outcome::Accepted),
        (None, Outcome::Rejected("pushIdentity")),
    ] {
        let secret = SecretKey::generate();
        let subscription = Subscription {
            endpoint: format!("{origin}/{}", uuid::Uuid::new_v4()),
            p256dh: URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_point(false).as_bytes()),
            auth: URL_SAFE_NO_PAD.encode(Auth::generate()),
        };
        let notice = PushNotice::Test {
            display_id: uuid::Uuid::new_v4(),
        };
        let request = subscription
            .prepare(&signatures, &key, contact, &notice, 60)
            .unwrap();
        tokens.push(request.headers[header::AUTHORIZATION].clone());
        let length = request.body.len();
        let (stream, mut peer) = tokio::io::duplex(4096);
        let reply = async {
            let (head, _) = read_post(&mut peer, length).await;
            assert!(head.contains("\r\nurgency: high\r\n"));
            let (status, body) = apple_reply(&head, origin, &public);
            let raw = format!(
                "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            peer.write_all(raw.as_bytes()).await.unwrap();
        };
        let (outcome, ()) =
            tokio::join!(exchange(stream, request, ResponseContext::WebPush), reply);
        assert_eq!(outcome, expected);
    }
    assert_eq!(tokens[0], tokens[1]);
}
