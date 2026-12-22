use super::*;
use crate::net::test_support::TestTls;
use http_body_util::Full;
use hyper::{Response, service::service_fn};
use std::convert::Infallible;
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
use tokio_rustls::TlsAcceptor;

const HOST: &str = "images.example.invalid";

async fn h2_exchange(response: Response<Full<Bytes>>) -> Result<ImageReply, ImageFetchFailure> {
    let mut tls = TestTls::for_names(&[HOST]);
    Arc::make_mut(&mut tls.server).alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let (client, server) = duplex(65536);
    let task = tokio::spawn(async move {
        let stream = TlsAcceptor::from(tls.server).accept(server).await.unwrap();
        let service = service_fn(move |request: Request<hyper::body::Incoming>| {
            assert_eq!(request.version(), Version::HTTP_2);
            assert_eq!(request.method(), "GET");
            assert_eq!(request.uri(), "https://images.example.invalid:8443/a?b=1");
            for name in [
                header::CONNECTION,
                header::COOKIE,
                header::AUTHORIZATION,
                header::PROXY_AUTHORIZATION,
                header::REFERER,
            ] {
                assert!(!request.headers().contains_key(name));
            }
            std::future::ready(Ok::<_, Infallible>(response.clone()))
        });
        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(stream), service)
            .await;
    });
    let url = checked_url("https://images.example.invalid:8443/a?b=1#local").unwrap();
    let (stream, version) = image_tls(Box::new(client), &url, tls.client.clone())
        .await
        .unwrap();
    assert_eq!(version, Version::HTTP_2);
    assert!(tls.client.alpn_protocols.is_empty());
    let result = exchange(stream, &url, version).await;
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    result
}

#[tokio::test]
async fn negotiated_h2_decodes_image_and_enforces_response_policy() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 3)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let response = Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .body(Full::new(Bytes::from(png.into_inner())))
        .unwrap();
    let ImageReply::Image(image) = h2_exchange(response).await.unwrap() else {
        panic!("expected image")
    };
    assert_eq!(image::load_from_memory(&image.bytes).unwrap().height(), 3);
    let downgrade = Response::builder()
        .status(302)
        .header(header::LOCATION, "http://images.example.invalid/b")
        .body(Full::default())
        .unwrap();
    assert_eq!(
        h2_exchange(downgrade).await.err().unwrap().code,
        ImageFetchError::TargetBlocked
    );
    let forbidden = Response::builder()
        .status(403)
        .body(Full::default())
        .unwrap();
    assert_eq!(
        h2_exchange(forbidden).await.err().unwrap().code,
        ImageFetchError::HttpStatus
    );
}

#[tokio::test]
async fn http11_with_or_without_alpn_keeps_origin_form() {
    for protocols in [vec![], vec![b"http/1.1".to_vec()]] {
        let mut tls = TestTls::for_names(&[HOST]);
        Arc::make_mut(&mut tls.server).alpn_protocols = protocols;
        let (client, server) = duplex(4096);
        let task = tokio::spawn(async move {
            let mut stream = TlsAcceptor::from(tls.server).accept(server).await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            assert!(request.starts_with(b"GET /a?b=1 HTTP/1.1\r\n"));
            stream
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        });
        let url = checked_url("https://images.example.invalid/a?b=1").unwrap();
        let (stream, version) = image_tls(Box::new(client), &url, tls.client).await.unwrap();
        assert_eq!(version, Version::HTTP_11);
        assert_eq!(
            exchange(stream, &url, version).await.err().unwrap().code,
            ImageFetchError::NotFound
        );
        task.await.unwrap();
    }
}
