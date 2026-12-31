use rusqlite::Connection;
use tempfile::TempDir;

use super::*;

mod drafts;
mod translation;

const APP_ORIGIN: &str = "tauri://localhost";
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

fn mime() -> Vec<u8> {
    format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
         --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Synthetic protocol fixture</p><img src=\"cid:pixel\">\
         <a href=\"https://example.invalid/full/path?x=1&amp;y=2\">link</a>\
         <script>window.untrustedExecuted=true</script>\r\n\
         --fixture\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <pixel>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
         --fixture--\r\n"
    )
    .into_bytes()
}

fn fixture() -> (TempDir, MailxCore, Vec<String>, Connection) {
    let directory = TempDir::new().unwrap();
    let raw = mime();
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[&raw, &raw],
    )
    .unwrap();
    let db = Connection::open(directory.path().join("mailx.sqlite3")).unwrap();
    (directory, core, ids, db)
}

fn request(method: Method, url: &str) -> Request<Vec<u8>> {
    Request::builder()
        .method(method)
        .uri(url)
        .body(vec![])
        .unwrap()
}

fn attribute(html: &str, name: &str) -> String {
    html.split_once(&format!("{name}=\""))
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
        .replace("&amp;", "&")
}

fn response_headers(
    response: &Response<Vec<u8>>,
    mime: &str,
    app: &str,
    image_scope: Option<&str>,
) {
    let headers = response.headers();
    assert_eq!(headers["Content-Type"], mime);
    assert_eq!(headers["X-Content-Type-Options"], "nosniff");
    assert_eq!(headers["Referrer-Policy"], "no-referrer");
    assert_eq!(headers["Cache-Control"], "no-store");
    let images = image_scope.map_or_else(|| "data:".to_owned(), |scope| format!("data: {scope}"));
    let script_directives = if image_scope.is_some() {
        format!(
            " sandbox allow-scripts; script-src {};",
            link_menu_script_hash()
        )
    } else {
        String::new()
    };
    assert_eq!(
        headers["Content-Security-Policy"],
        format!(
            "default-src 'none';{script_directives} style-src 'unsafe-inline'; img-src {images}; font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors {app}"
        )
    );
    assert!(!headers.contains_key("Access-Control-Allow-Origin"));
    assert!(!headers.contains_key("Location"));
}

async fn document(
    protocol: &BodyProtocol,
    core: &MailxCore,
    origin: &str,
    id: &str,
) -> (String, String) {
    let prepared = protocol.prepare(core, id.to_owned()).await.unwrap();
    let document_url = format!("{origin}/document/{id}?token={}", prepared.document_token);
    let (response, event) = protocol
        .serve(core, request(Method::GET, &document_url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(event.is_none());
    response_headers(
        &response,
        "text/html; charset=utf-8",
        APP_ORIGIN,
        Some(&format!(
            "{BODY_ORIGIN}/part/{id}/ {BODY_ORIGIN}/partindex/{id}/ {BODY_ORIGIN}/remote/{id}/"
        )),
    );
    let html = String::from_utf8(response.into_body()).unwrap();
    assert!(html.contains("Synthetic protocol fixture"));
    assert!(!html.contains("untrustedExecuted"));
    let (src, href) = (attribute(&html, "src"), attribute(&html, "href"));
    // Whichever form the request arrived in, bound URLs use the origin the
    // frame actually loads from on this platform.
    assert!(
        src.starts_with(&format!("{BODY_ORIGIN}/part/{id}/")),
        "{src}"
    );
    assert!(
        href.starts_with(&format!("{BODY_ORIGIN}/link/{id}/")),
        "{href}"
    );
    (src, href)
}

#[test]
fn both_platform_forms_round_trip_encoded_cids_and_canonical_links() {
    let id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    for origin in ["mailx-body://localhost", "http://mailx-body.localhost"] {
        assert_eq!(
            parse_route(&format!("{origin}/document/{id}?token={token}")),
            Some((
                Route::Document {
                    id: id.clone(),
                    token: token.clone(),
                    dark: false,
                    autosize: false,
                    bilingual: None,
                    conversation: false,
                },
                BODY_ORIGIN.into()
            ))
        );
        for cid in ["pixel", "中文/section?x=#% @mail"] {
            let encoded = resource_url(origin, "part", &id, cid, &token);
            assert_eq!(
                parse_route(&encoded),
                Some((
                    Route::Part {
                        id: id.clone(),
                        cid: cid.into(),
                        token: token.clone()
                    },
                    BODY_ORIGIN.into()
                ))
            );
        }
        assert_eq!(
            parse_route(&resource_url(origin, "partindex", &id, "7", &token)),
            Some((
                Route::PartIndex {
                    id: id.clone(),
                    index: 7,
                    token: token.clone()
                },
                BODY_ORIGIN.into()
            ))
        );
        assert_eq!(
            parse_route(&resource_url(origin, "link", &id, "0", &token)),
            Some((
                Route::Link {
                    id: id.clone(),
                    index: 0,
                    token: token.clone()
                },
                BODY_ORIGIN.into()
            ))
        );
    }
}

#[test]
fn only_documents_accept_the_dark_scheme_and_autosize_hints() {
    let id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}&scheme=dark"
        )),
        Some((
            Route::Document {
                id: id.clone(),
                token: token.clone(),
                dark: true,
                autosize: false,
                bilingual: None,
                conversation: false,
            },
            BODY_ORIGIN.into()
        ))
    );
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}&autosize=1"
        )),
        Some((
            Route::Document {
                id: id.clone(),
                token: token.clone(),
                dark: false,
                autosize: true,
                bilingual: None,
                conversation: false,
            },
            BODY_ORIGIN.into()
        ))
    );
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}&scheme=dark&autosize=1"
        )),
        Some((
            Route::Document {
                id: id.clone(),
                token: token.clone(),
                dark: true,
                autosize: true,
                bilingual: None,
                conversation: false,
            },
            BODY_ORIGIN.into()
        ))
    );
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}&bilingual=quote"
        )),
        Some((
            Route::Document {
                id: id.clone(),
                token: token.clone(),
                dark: false,
                autosize: false,
                bilingual: Some(TranslationComparisonStyle::Quote),
                conversation: false,
            },
            BODY_ORIGIN.into()
        ))
    );
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}&scheme=dark&autosize=1&bilingual=dashed"
        )),
        Some((
            Route::Document {
                id: id.clone(),
                token: token.clone(),
                dark: true,
                autosize: true,
                bilingual: Some(TranslationComparisonStyle::Dashed),
                conversation: false,
            },
            BODY_ORIGIN.into()
        ))
    );
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}&scheme=dark&autosize=1&bilingual=dashed&conversation=1"
        )),
        Some((
            Route::Document {
                id,
                token,
                dark: true,
                autosize: true,
                bilingual: Some(TranslationComparisonStyle::Dashed),
                conversation: true,
            },
            BODY_ORIGIN.into()
        ))
    );
}

#[test]
fn local_sent_copy_ids_are_routable_but_only_in_exact_form() {
    let outbox = Uuid::new_v4().to_string();
    let id = format!("local-sent:{outbox}");
    let token = Uuid::new_v4().to_string();
    assert_eq!(
        parse_route(&format!(
            "mailx-body://localhost/document/{id}?token={token}"
        )),
        Some((
            Route::Document {
                id: id.clone(),
                token: token.clone(),
                dark: false,
                autosize: false,
                bilingual: None,
                conversation: false,
            },
            BODY_ORIGIN.into()
        ))
    );
    for bad in [
        "local-sent:".to_owned(),
        "local-sent:nope".to_owned(),
        format!("local-sent:{}", outbox.to_uppercase()),
        format!("other:{outbox}"),
        format!("local-sent:local-sent:{outbox}"),
    ] {
        assert!(
            parse_route(&format!(
                "mailx-body://localhost/document/{bad}?token={token}"
            ))
            .is_none(),
            "{bad}"
        );
    }
}

#[test]
fn malformed_routes_cannot_create_an_authorized_resource() {
    let id = Uuid::new_v4().to_string();
    let token = Uuid::new_v4().to_string();
    for url in [
        format!("https://mailx-body.localhost/document/{id}"),
        format!("http://mailx-body.localhost:81/document/{id}"),
        format!("mailx-body://attacker.invalid/document/{id}"),
        format!("mailx-body://user@localhost/document/{id}"),
        format!("mailx-body://localhost/document/{id}#fragment"),
        format!("mailx-body://localhost/document/{id}"),
        format!("mailx-body://localhost/document/{id}?token=bad"),
        format!("mailx-body://localhost/document/{id}/extra"),
        "mailx-body://localhost/document/not-a-uuid".into(),
        format!("mailx-body://localhost/part/{id}/pixel"),
        format!("mailx-body://localhost/part/{id}/pixel?token=bad"),
        format!("mailx-body://localhost/part/{id}/pixel?token={token}&token={token}"),
        format!("mailx-body://localhost/part/{id}/pixel?other={token}"),
        format!("mailx-body://localhost/part/{id}/?token={token}"),
        format!("mailx-body://localhost/part/{id}/bad%?token={token}"),
        format!("mailx-body://localhost/part/{id}/%GG?token={token}"),
        format!("mailx-body://localhost/part/{id}/%FF?token={token}"),
        format!("mailx-body://localhost/part/{id}/%0A?token={token}"),
        format!("mailx-body://localhost/link/{id}/-1?token={token}"),
        format!("mailx-body://localhost/link/{id}/01?token={token}"),
        format!("mailx-body://localhost/link/{id}/999999999999999999999999999999?token={token}"),
        format!("mailx-body://localhost/unknown/{id}"),
        format!("mailx-body://localhost/document/{id}?token={token}&scheme=light"),
        format!("mailx-body://localhost/document/{id}?token={token}&scheme=dark&x=1"),
        format!("mailx-body://localhost/document/{id}?scheme=dark&token={token}"),
        format!("mailx-body://localhost/part/{id}/pixel?token={token}&scheme=dark"),
        format!("mailx-body://localhost/document/{id}?token={token}&autosize=0"),
        format!("mailx-body://localhost/document/{id}?token={token}&autosize=true"),
        format!("mailx-body://localhost/document/{id}?token={token}&autosize=1&scheme=dark"),
        format!("mailx-body://localhost/document/{id}?token={token}&autosize=1&autosize=1"),
        format!("mailx-body://localhost/document/{id}?token={token}&scheme=dark&autosize=1&x=1"),
        format!("mailx-body://localhost/part/{id}/pixel?token={token}&autosize=1"),
        format!("mailx-body://localhost/remote/{id}/0?token={token}&autosize=1"),
        format!("mailx-body://localhost/link/{id}/0?token={token}&autosize=1"),
        format!("mailx-body://localhost/action/{id}/0?token={token}&autosize=1"),
        format!("mailx-body://localhost/document/{id}?token={token}&bilingual=evil"),
        format!(
            "mailx-body://localhost/document/{id}?token={token}&bilingual=quote&bilingual=tint"
        ),
        format!("mailx-body://localhost/document/{id}?token={token}&bilingual=quote&autosize=1"),
        format!("mailx-body://localhost/part/{id}/pixel?token={token}&bilingual=quote"),
    ] {
        assert!(
            parse_route(&url).is_none(),
            "accepted malformed route: {url}"
        );
    }
}

#[test]
fn frame_ancestors_are_this_builds_application_origins() {
    let origins: Vec<_> = FRAME_ANCESTORS.split(' ').collect();
    let mut expected = vec!["tauri://localhost", "http://tauri.localhost"];
    if cfg!(debug_assertions) {
        expected.push("http://localhost:5173");
    }
    assert_eq!(origins, expected);
}

#[tokio::test]
async fn delivery_is_reported_only_after_the_document_is_served() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(false);
    let token = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;
    assert!(!protocol.body_delivered(&ids[0], &token).unwrap());
    assert!(protocol.body_delivered(&ids[1], &token).is_err());
    let url = format!("{BODY_ORIGIN}/document/{}?token={token}", ids[0]);
    let (response, _) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(protocol.body_delivered(&ids[0], &token).unwrap());
    protocol.release(&ids[0], &token).unwrap();
    assert!(protocol.body_delivered(&ids[0], &token).is_err());
}

#[tokio::test]
async fn a_failed_reload_of_a_served_token_is_not_reported_as_delivered() {
    let (_directory, core, ids, db) = fixture();
    let protocol = BodyProtocol::new(false);
    let token = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;
    let url = format!("{BODY_ORIGIN}/document/{}?token={token}", ids[0]);
    let (response, _) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(protocol.body_delivered(&ids[0], &token).unwrap());

    // The cached body changed after the token was issued: reloading the same
    // token now fails, and the UI must learn that rather than trust the first load.
    db.execute(
        "UPDATE message_bodies SET sanitizer_version = sanitizer_version + 1 WHERE message_id = ?1",
        [&ids[0]],
    )
    .unwrap();
    let (response, _) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(!protocol.body_delivered(&ids[0], &token).unwrap());
}

#[tokio::test]
async fn document_loads_real_png_with_current_message_only_csp_and_new_tokens() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(false);
    for origin in ["mailx-body://localhost", "http://mailx-body.localhost"] {
        let (part_url, link_url) = document(&protocol, &core, origin, &ids[0]).await;
        let (Route::Part { token, .. }, _) = parse_route(&part_url).unwrap() else {
            panic!("part route")
        };
        assert!(Uuid::parse_str(&token).is_ok());
        assert!(link_url.contains(&format!("/link/{}/0", ids[0])));
        let (image, event) = protocol
            .serve(&core, request(Method::GET, &part_url), APP_ORIGIN)
            .await;
        assert_eq!(image.status(), StatusCode::OK);
        response_headers(&image, "image/png", APP_ORIGIN, None);
        assert!(image.body().starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(event.is_none());
        let (second_part_url, _) = document(&protocol, &core, origin, &ids[0]).await;
        assert_ne!(second_part_url, part_url);
    }
    assert!(protocol.confirmations.lock().unwrap().is_empty());
}

#[tokio::test]
async fn part_index_route_serves_relative_references_under_the_document_csp() {
    let directory = TempDir::new().unwrap();
    let raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
         --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Relative reference</p><img src=\"photo.png\">\r\n\
         --rel\r\nContent-Type: application/octet-stream\r\n\
         Content-Location: photo.png\r\n\
         Content-Disposition: inline; filename=\"photo.png\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
         --rel--\r\n"
    )
    .into_bytes();
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[&raw, &raw],
    )
    .unwrap();
    let protocol = BodyProtocol::new(false);
    let origin = "mailx-body://localhost";
    let prepared = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let url = format!(
        "{origin}/document/{}?token={}",
        ids[0], prepared.document_token
    );
    let (response, event) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(event.is_none());
    let csp = response.headers()["Content-Security-Policy"]
        .to_str()
        .unwrap_or_default()
        .to_owned();
    let html = String::from_utf8(response.into_body()).unwrap();
    let src = attribute(&html, "src");
    assert!(src.contains(&format!("/partindex/{}/", ids[0])), "{src}");
    assert!(
        csp.contains(&format!("/partindex/{}/", ids[0])),
        "the image scope must allow the route it emits: {csp}"
    );
    let (image, event) = protocol
        .serve(&core, request(Method::GET, &src), APP_ORIGIN)
        .await;
    assert_eq!(image.status(), StatusCode::OK);
    response_headers(&image, "image/png", APP_ORIGIN, None);
    assert!(image.body().starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(event.is_none());
}

#[tokio::test]
async fn invalid_unready_cross_message_and_non_get_requests_fail_without_events() {
    let (_directory, core, ids, db) = fixture();
    let protocol = BodyProtocol::new(false);
    let origin = "mailx-body://localhost";
    let (part, link) = document(&protocol, &core, origin, &ids[0]).await;
    let (Route::Part { token, .. }, _) = parse_route(&part).unwrap() else {
        panic!("part route")
    };
    for bad in [
        format!("{origin}/document/{}", Uuid::new_v4()),
        resource_url(origin, "part", &ids[1], "pixel", &token),
        resource_url(origin, "link", &ids[1], "0", &token),
        resource_url(origin, "part", &ids[0], "unknown", &token),
        resource_url(
            origin,
            "part",
            &ids[0],
            "pixel",
            &Uuid::new_v4().to_string(),
        ),
        resource_url(origin, "link", &ids[0], "99", &token),
    ] {
        let (response, event) = protocol
            .serve(&core, request(Method::GET, &bad), APP_ORIGIN)
            .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        response_headers(&response, "text/plain; charset=utf-8", APP_ORIGIN, None);
        assert!(response.body().is_empty() && event.is_none());
    }
    for method in [
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::HEAD,
        Method::OPTIONS,
    ] {
        let (response, event) = protocol
            .serve(&core, request(method, &link), APP_ORIGIN)
            .await;
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(response.headers()["Allow"], "GET");
        response_headers(&response, "text/plain; charset=utf-8", APP_ORIGIN, None);
        assert!(response.body().is_empty() && event.is_none());
    }
    for state in ["missing", "fetching", "failed"] {
        db.execute("UPDATE messages SET body_state = ?1", [state])
            .unwrap();
        let (response, event) = protocol
            .serve(
                &core,
                request(
                    Method::GET,
                    &format!("{origin}/document/{}?token={token}", ids[0]),
                ),
                APP_ORIGIN,
            )
            .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        response_headers(&response, "text/plain; charset=utf-8", APP_ORIGIN, None);
        assert!(event.is_none());
    }
    assert!(protocol.confirmations.lock().unwrap().is_empty());
}

#[tokio::test]
async fn link_get_only_requests_confirmation_and_confirmation_is_consumed_once() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(false);
    let (part, link) = document(&protocol, &core, "mailx-body://localhost", &ids[0]).await;
    let (Route::Part { token, .. }, _) = parse_route(&part).unwrap() else {
        panic!("part route")
    };
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                token.clone(),
                Uuid::new_v4().to_string(),
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    let (response, event) = protocol
        .serve(&core, request(Method::GET, &link), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(response.body().is_empty());
    response_headers(&response, "text/plain; charset=utf-8", APP_ORIGIN, None);
    let event = event.and_then(ProtocolEvent::into_link).unwrap();
    assert_eq!(event.email_id, ids[0]);
    assert_eq!(event.index, 0);
    assert_eq!(event.url, "https://example.invalid/full/path?x=1&y=2");
    assert_eq!(event.document_token, token);
    assert!(Uuid::parse_str(&event.request_id).is_ok());
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        serde_json::json!({
            "emailId": ids[0],
            "index": 0,
            "url": event.url,
            "documentToken": event.document_token,
            "requestId": event.request_id,
        })
    );
    assert_eq!(protocol.confirmations.lock().unwrap().len(), 1);
    // The protocol returns a target only after this explicit trusted call. No
    // opener is involved in GET or in these tests.
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                event.document_token.clone(),
                event.request_id.clone(),
            )
            .await
            .unwrap(),
        event.url
    );
    assert!(protocol.confirmations.lock().unwrap().is_empty());
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                event.document_token,
                event.request_id,
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn edits_and_changed_link_mapping_revoke_pending_confirmations() {
    for mutation in [
        "UPDATE accounts SET revision = revision + 1",
        "UPDATE folder_sync_cursors SET uid_validity = 18; UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET remote_state = 'deleted'",
        "UPDATE message_bodies SET links = '[\"https://example.invalid/different\"]'",
        "UPDATE message_bodies SET links = '[\"javascript:alert(1)\"]'",
    ] {
        let (_directory, core, ids, db) = fixture();
        let protocol = BodyProtocol::new(false);
        let (part, link) = document(&protocol, &core, "mailx-body://localhost", &ids[0]).await;
        let (_, event) = protocol
            .serve(&core, request(Method::GET, &link), APP_ORIGIN)
            .await;
        let event = event.and_then(ProtocolEvent::into_link).unwrap();
        db.execute_batch(mutation).unwrap();
        assert_eq!(
            protocol
                .confirm_link(
                    &core,
                    ids[0].clone(),
                    0,
                    event.document_token,
                    event.request_id,
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert!(protocol.confirmations.lock().unwrap().is_empty());
        if !mutation.contains("SET links") {
            let (response, event) = protocol
                .serve(&core, request(Method::GET, &part), APP_ORIGIN)
                .await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(event.is_none());
        }
    }
}

#[tokio::test]
async fn expired_tokens_and_pending_confirmations_are_rejected() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(false);
    let (part, link) = document(&protocol, &core, "mailx-body://localhost", &ids[0]).await;
    let (_, event) = protocol
        .serve(&core, request(Method::GET, &link), APP_ORIGIN)
        .await;
    let event = event.and_then(ProtocolEvent::into_link).unwrap();
    // A freshly booted Windows runner may have less than TOKEN_LIFETIME of
    // monotonic history. An elapsed deadline needs no subtraction from Instant.
    let expired = Instant::now();
    for document in protocol.documents.lock().unwrap().values_mut() {
        document.expires_at = expired;
    }
    for confirmation in protocol.confirmations.lock().unwrap().values_mut() {
        confirmation.document.expires_at = expired;
    }
    for url in [&part, &link] {
        let (response, event) = protocol
            .serve(&core, request(Method::GET, url), APP_ORIGIN)
            .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(event.is_none());
    }
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                event.document_token,
                event.request_id,
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

async fn numbered_document(
    protocol: &BodyProtocol,
    core: &MailxCore,
    id: &str,
) -> (String, String) {
    let prepared = protocol.prepare(core, id.to_owned()).await.unwrap();
    let (response, event) = protocol
        .serve(
            core,
            request(
                Method::GET,
                &format!(
                    "mailx-body://localhost/document/{id}?token={}",
                    prepared.document_token
                ),
            ),
            APP_ORIGIN,
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(event.is_none());
    let html = String::from_utf8(response.into_body()).unwrap();
    assert!(!html.contains("href="));
    assert!(html.contains("[1]"));
    (html, prepared.document_token)
}

#[test]
fn all_platforms_use_inline_links() {
    assert!(!BodyProtocol::default().numbered_links);
}

#[tokio::test]
async fn numbered_links_require_a_loaded_bound_document_and_never_navigate() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(true);
    assert!(
        protocol
            .list_links(&core, ids[0].clone(), Uuid::new_v4().to_string())
            .await
            .is_err()
    );
    let (html, token) = numbered_document(&protocol, &core, &ids[0]).await;
    let listing = protocol
        .list_links(&core, ids[0].clone(), token.clone())
        .await
        .unwrap();
    assert_eq!(listing.document_token, token);
    assert_eq!(listing.links.len(), 1);
    assert_eq!(listing.links[0].index, 0);
    assert_eq!(
        listing.links[0].url,
        "https://example.invalid/full/path?x=1&y=2"
    );
    assert!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                token.clone(),
                Uuid::new_v4().to_string(),
            )
            .await
            .is_err()
    );
    let metadata = serde_json::to_value(&listing).unwrap();
    assert_eq!(metadata.as_object().unwrap().len(), 2);
    assert!(metadata.get("html").is_none());
    let (image, _) = protocol
        .serve(
            &core,
            request(Method::GET, &attribute(&html, "src")),
            APP_ORIGIN,
        )
        .await;
    assert_eq!(image.status(), StatusCode::OK);
    let direct = resource_url("mailx-body://localhost", "link", &ids[0], "0", &token);
    let (response, event) = protocol
        .serve(&core, request(Method::GET, &direct), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(event.is_none());
    for (id, index, bad_token) in [
        (ids[1].clone(), 0, token.clone()),
        (ids[0].clone(), 1, token.clone()),
        (ids[0].clone(), 0, Uuid::new_v4().to_string()),
    ] {
        assert!(
            protocol
                .request_link(&core, id, index, bad_token)
                .await
                .is_err()
        );
    }
    let event = protocol
        .request_link(&core, ids[0].clone(), 0, token.clone())
        .await
        .unwrap();
    assert_eq!(event.url, listing.links[0].url);
    assert_eq!(event.document_token, token);
    assert!(Uuid::parse_str(&event.request_id).is_ok());
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                event.document_token.clone(),
                event.request_id.clone(),
            )
            .await
            .unwrap(),
        event.url
    );
    assert!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                event.document_token,
                event.request_id,
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn numbered_link_lists_and_confirmations_stay_bound_to_their_document_token() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(true);
    let (_, old_token) = numbered_document(&protocol, &core, &ids[0]).await;
    let old_listing = protocol
        .list_links(&core, ids[0].clone(), old_token.clone())
        .await
        .unwrap();
    let old_event = protocol
        .request_link(&core, ids[0].clone(), 0, old_token.clone())
        .await
        .unwrap();
    let (_, new_token) = numbered_document(&protocol, &core, &ids[0]).await;
    assert_ne!(old_token, new_token);
    let new_listing = protocol
        .list_links(&core, ids[0].clone(), new_token.clone())
        .await
        .unwrap();
    assert_eq!(old_listing.document_token, old_event.document_token);
    assert_eq!(new_listing.document_token, new_token);
    assert_ne!(old_listing.document_token, new_listing.document_token);
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                new_token,
                old_event.request_id.clone(),
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        protocol
            .confirm_link(&core, ids[0].clone(), 0, old_token, old_event.request_id,)
            .await
            .unwrap(),
        old_event.url
    );
}

#[tokio::test]
async fn same_token_and_index_have_independent_request_ids() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(true);
    let (_, token) = numbered_document(&protocol, &core, &ids[0]).await;
    let first = protocol
        .request_link(&core, ids[0].clone(), 0, token.clone())
        .await
        .unwrap();
    let second = protocol
        .request_link(&core, ids[0].clone(), 0, token.clone())
        .await
        .unwrap();
    assert_eq!(first.document_token, token);
    assert_eq!(second.document_token, first.document_token);
    assert_ne!(first.request_id, second.request_id);

    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                Uuid::new_v4().to_string(),
                second.request_id.clone(),
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                second.document_token.clone(),
                second.request_id.clone(),
            )
            .await
            .unwrap(),
        second.url
    );
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                first.document_token,
                first.request_id,
            )
            .await
            .unwrap(),
        first.url
    );
}

#[tokio::test]
async fn a_to_b_to_a_prepares_keep_exact_tokens_for_late_requests() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::new(true);
    let token_a_old = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;
    let token_b = protocol
        .prepare(&core, ids[1].clone())
        .await
        .unwrap()
        .document_token;
    let token_a_current = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;
    assert_ne!(token_a_old, token_b);
    assert_ne!(token_b, token_a_current);
    assert_ne!(token_a_old, token_a_current);

    for (id, token) in [
        (ids[0].clone(), token_a_old.clone()),
        (ids[1].clone(), token_b.clone()),
        (ids[0].clone(), token_a_current.clone()),
    ] {
        let listing = protocol.list_links(&core, id, token.clone()).await.unwrap();
        assert_eq!(listing.document_token, token);
    }
    let old_request = protocol
        .request_link(&core, ids[0].clone(), 0, token_a_old.clone())
        .await
        .unwrap();
    let current_request = protocol
        .request_link(&core, ids[0].clone(), 0, token_a_current.clone())
        .await
        .unwrap();

    // A late request from the old A view cannot be confirmed under the newer
    // A token, and the failed mismatch does not consume its pending grant.
    assert!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                token_a_current,
                old_request.request_id.clone(),
            )
            .await
            .is_err()
    );
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                current_request.document_token,
                current_request.request_id,
            )
            .await
            .unwrap(),
        current_request.url
    );
    assert_eq!(
        protocol
            .confirm_link(
                &core,
                ids[0].clone(),
                0,
                old_request.document_token,
                old_request.request_id,
            )
            .await
            .unwrap(),
        old_request.url
    );
}

#[tokio::test]
async fn numbered_links_recheck_identity_mapping_and_binding_before_confirmation() {
    for mutation in [
        "UPDATE accounts SET revision = revision + 1",
        "UPDATE folder_sync_cursors SET uid_validity = 18; UPDATE messages SET remote_state = 'stale'",
        "UPDATE messages SET remote_state = 'deleted'",
        "UPDATE message_bodies SET raw_sha256 = printf('%064d', 0)",
        "UPDATE message_bodies SET sanitizer_version = 0",
        "UPDATE message_bodies SET links = '[\"https://example.invalid/changed\"]'",
        "UPDATE message_bodies SET links = '[\"javascript:alert(1)\"]'",
    ] {
        let (_directory, core, ids, db) = fixture();
        let protocol = BodyProtocol::new(true);
        let (_, token) = numbered_document(&protocol, &core, &ids[0]).await;
        let token = protocol
            .list_links(&core, ids[0].clone(), token)
            .await
            .unwrap()
            .document_token;
        let event = protocol
            .request_link(&core, ids[0].clone(), 0, token.clone())
            .await
            .unwrap();
        db.execute_batch(mutation).unwrap();
        assert!(
            protocol
                .confirm_link(
                    &core,
                    ids[0].clone(),
                    0,
                    event.document_token,
                    event.request_id,
                )
                .await
                .is_err()
        );
        if !mutation.contains("SET links") {
            assert!(
                protocol
                    .list_links(&core, ids[0].clone(), token.clone())
                    .await
                    .is_err()
            );
            assert!(
                protocol
                    .request_link(&core, ids[0].clone(), 0, token)
                    .await
                    .is_err()
            );
        }
    }
}

#[tokio::test]
async fn remote_routes_require_a_current_document_grant_and_policy() {
    use mailx_core::RemoteImagePolicy::{Ask, Automatic, Never};
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://example.invalid/image\">";
    let directory = TempDir::new().unwrap();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    let id = &ids[0];
    let blocked = protocol.prepare(&core, id.clone()).await.unwrap();
    let remote = |token: &str| format!("{BODY_ORIGIN}/remote/{id}/0?token={token}");
    let (reply, _) = protocol
        .serve(
            &core,
            request(Method::GET, &remote(&blocked.document_token)),
            APP_ORIGIN,
        )
        .await;
    assert_eq!(reply.status(), StatusCode::NOT_FOUND);
    let one_time = protocol
        .prepare_with_images(&core, id.clone(), true, true, None)
        .await
        .unwrap();
    assert!(protocol.permits_remote_request(&remote(&one_time.document_token), Ask));
    assert!(
        protocol
            .image_status(&core, id, &one_time.document_token, Ask)
            .await
            .is_ok()
    );
    assert!(
        protocol
            .image_status(&core, id, &blocked.document_token, Ask)
            .await
            .is_err()
    );
    assert!(
        protocol
            .image_status(&core, id, &one_time.document_token, Never)
            .await
            .is_err()
    );
    assert!(
        protocol
            .image_status(&core, "another-message", &one_time.document_token, Ask)
            .await
            .is_err()
    );
    assert!(!protocol.permits_remote_request(&remote(&one_time.document_token), Never));
    let automatic = protocol
        .prepare_with_images(&core, id.clone(), true, false, None)
        .await
        .unwrap();
    assert!(protocol.permits_remote_request(&remote(&automatic.document_token), Automatic));
    assert!(!protocol.permits_remote_request(&remote(&automatic.document_token), Ask));
    assert!(
        protocol
            .image_status(&core, id, &automatic.document_token, Ask)
            .await
            .is_err()
    );
    let (reply, _) = protocol
        .serve(
            &core,
            request(
                Method::GET,
                &format!(
                    "{BODY_ORIGIN}/document/{id}?token={}",
                    one_time.document_token
                ),
            ),
            APP_ORIGIN,
        )
        .await;
    let html = String::from_utf8(reply.into_body()).unwrap();
    assert!(html.contains(&remote(&one_time.document_token)));
    assert!(!html.contains("https://example.invalid/image"));
    protocol.revoke_remote_images();
    assert!(!protocol.permits_remote_request(&remote(&one_time.document_token), Ask));
    assert!(!protocol.permits_remote_request(&remote(&automatic.document_token), Automatic));
    assert!(
        protocol
            .image_status(&core, id, &one_time.document_token, Ask)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn image_retry_rotates_only_an_existing_valid_grant() {
    use mailx_core::RemoteImagePolicy::Ask;
    let raw = b"Content-Type: text/html\r\n\r\n<img src=\"https://127.0.0.1/private\">";
    let directory = TempDir::new().unwrap();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    let id = &ids[0];
    let blocked = protocol.prepare(&core, id.clone()).await.unwrap();
    assert!(
        protocol
            .retry_images(&core, id, &blocked.document_token, Ask)
            .await
            .is_err()
    );
    let granted = protocol
        .prepare_with_images(&core, id.clone(), true, true, None)
        .await
        .unwrap();
    let resource = format!(
        "{BODY_ORIGIN}/remote/{id}/0?token={}",
        granted.document_token
    );
    let (reply, _) = protocol
        .serve(&core, request(Method::GET, &resource), APP_ORIGIN)
        .await;
    assert_eq!(reply.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        protocol
            .image_status(&core, id, &granted.document_token, Ask)
            .await
            .unwrap()
            .len(),
        1
    );
    let retry = protocol
        .retry_images(&core, id, &granted.document_token, Ask)
        .await
        .unwrap();
    assert_ne!(retry.document_token, granted.document_token);
    assert!(protocol.resolve(id, &granted.document_token).is_err());
    assert!(
        protocol
            .image_status(&core, id, &retry.document_token, Ask)
            .await
            .is_ok()
    );
    protocol.revoke_remote_images();
    assert!(
        protocol
            .retry_images(&core, id, &retry.document_token, Ask)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn changing_an_accounts_connection_revokes_its_readers_and_confirmations() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let first = protocol
        .prepare_with_images(&core, ids[0].clone(), true, true, None)
        .await
        .unwrap();
    let second = protocol.prepare(&core, ids[1].clone()).await.unwrap();
    let document = protocol.resolve(&ids[0], &first.document_token).unwrap();
    let account_id = document.binding.account_id().to_owned();
    let retained = document.binding.clone();
    protocol
        .prepare_link(&core, document, ids[0].clone(), 0)
        .await
        .unwrap();

    protocol.revoke_account("unrelated-account");
    assert!(protocol.resolve(&ids[0], &first.document_token).is_ok());
    assert_eq!(protocol.confirmations.lock().unwrap().len(), 1);
    protocol.revoke_account(&account_id);
    assert!(protocol.resolve(&ids[0], &first.document_token).is_err());
    assert!(protocol.resolve(&ids[1], &second.document_token).is_err());
    assert!(protocol.confirmations.lock().unwrap().is_empty());
    assert!(
        core.body_image_status(retained.email().unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn releasing_a_reading_revokes_its_resources_and_pending_links_only() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let first = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let current = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let token = &first.document_token;
    let event = protocol
        .prepare_link(
            &core,
            protocol.resolve(&ids[0], token).unwrap(),
            ids[0].clone(),
            0,
        )
        .await
        .unwrap();
    assert!(protocol.release(&ids[1], token).is_err());
    assert!(protocol.resolve(&ids[0], token).is_ok());
    protocol.release(&ids[0], token).unwrap();
    protocol.release(&ids[0], token).unwrap();
    assert!(protocol.confirmations.lock().unwrap().is_empty());
    assert!(protocol.resolve(&ids[0], token).is_err());
    assert!(protocol.resolve(&ids[0], &current.document_token).is_ok());
    assert!(
        protocol
            .confirm_link(&core, ids[0].clone(), 0, token.clone(), event.request_id)
            .await
            .is_err()
    );
    for path in [
        format!("document/{}", ids[0]),
        format!("part/{}/pixel", ids[0]),
        format!("remote/{}/0", ids[0]),
    ] {
        let (reply, _) = protocol
            .serve(
                &core,
                request(Method::GET, &format!("{BODY_ORIGIN}/{path}?token={token}")),
                APP_ORIGIN,
            )
            .await;
        assert_eq!(reply.status(), StatusCode::NOT_FOUND);
    }
}

fn quoted_mime() -> Vec<u8> {
    format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=fixture\r\n\r\n\
         --fixture\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <div>Reply text</div><div>On 2026-11-03, Bob wrote:</div>\
         <blockquote><p>Quoted line</p><img src=\"cid:pixel\"></blockquote>\r\n\
         --fixture\r\nContent-Type: image/png\r\nContent-Disposition: inline\r\n\
         Content-ID: <pixel>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
         --fixture--\r\n"
    )
    .into_bytes()
}

#[tokio::test]
async fn reader_documents_fold_the_trailing_quote_without_scripts_and_still_bind_resources() {
    let directory = TempDir::new().unwrap();
    let raw = quoted_mime();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[&raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    let id = &ids[0];
    for (locale, label) in [
        (mailx_core::SupportedLocale::En, "Show quoted text"),
        (mailx_core::SupportedLocale::ZhCn, "显示引用内容"),
    ] {
        protocol.set_locale(locale);
        let prepared = protocol.prepare(&core, id.clone()).await.unwrap();
        let url = format!(
            "{BODY_ORIGIN}/document/{id}?token={}",
            prepared.document_token
        );
        let (response, _) = protocol
            .serve(&core, request(Method::GET, &url), APP_ORIGIN)
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        let html = String::from_utf8(response.into_body()).unwrap();
        assert!(
            html.contains(&format!("<summary>{label}</summary>")),
            "{html}"
        );
        assert!(html.contains("<details class=\"mailx-quote\">"));
        let body_start = html.find("<body>").expect("body start");
        assert!(!html[body_start..].contains("<script"));
        // Reply text stays outside; the image inside the fold is bound.
        let (before, folded) = html.split_once("<details").unwrap();
        assert!(before.contains("Reply text") && !before.contains("Quoted line"));
        assert!(folded.contains("Quoted line"));
        assert!(
            folded.contains(&format!("src=\"{BODY_ORIGIN}/part/{id}/")),
            "{folded}"
        );
        assert!(!html.contains("data-mailx-"));
    }
}

#[tokio::test]
async fn disabling_fold_quoted_replies_serves_expanded_quote_for_original_and_translated_mail() {
    let directory = TempDir::new().unwrap();
    let raw = quoted_mime();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[&raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    protocol.set_locale(mailx_core::SupportedLocale::En);
    protocol.set_appearance(mailx_core::AppearanceSettings {
        fold_quoted_replies: mailx_core::QuoteFoldMode::Never,
        ..mailx_core::AppearanceSettings::default()
    });
    let id = &ids[0];

    let prepared = protocol.prepare(&core, id.clone()).await.unwrap();
    let url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}",
        prepared.document_token
    );
    let (response, _) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let html = String::from_utf8(response.into_body()).unwrap();
    assert!(!html.contains("<details class=\"mailx-quote\""), "{html}");
    assert!(
        !html.contains("<summary>Show quoted text</summary>"),
        "{html}"
    );
    assert!(!html.contains("data-mailx-"), "{html}");
    assert!(html.contains("Reply text"), "{html}");
    assert!(html.contains("Quoted line"), "{html}");
    assert!(
        html.contains(&format!("src=\"{BODY_ORIGIN}/part/{id}/")),
        "{html}"
    );

    // Cached translations (both excluding and including quotes, plus inline bilingual) keep working.
    for include_quotes in [false, true] {
        core.body_test_translation(id, "zh-Hans", include_quotes)
            .unwrap();
        let translated = protocol
            .prepare_with_images(
                &core,
                id.clone(),
                false,
                false,
                Some(("zh-Hans".into(), include_quotes)),
            )
            .await
            .unwrap();
        for suffix in ["", "&bilingual=quote"] {
            let tr_url = format!(
                "{BODY_ORIGIN}/document/{id}?token={}{suffix}",
                translated.document_token
            );
            let (tr_resp, _) = protocol
                .serve(&core, request(Method::GET, &tr_url), APP_ORIGIN)
                .await;
            assert_eq!(tr_resp.status(), StatusCode::OK);
            let tr_html = String::from_utf8(tr_resp.into_body()).unwrap();
            assert!(
                !tr_html.contains("<details class=\"mailx-quote\""),
                "{tr_html}"
            );
            assert!(!tr_html.contains("data-mailx-"), "{tr_html}");
            assert!(tr_html.contains("[zh-Hans] Reply text"), "{tr_html}");
            if suffix.contains("bilingual") {
                assert!(tr_html.contains("Reply text"), "{tr_html}");
            }
            if include_quotes {
                assert!(tr_html.contains("[zh-Hans] Quoted line"), "{tr_html}");
            } else {
                assert!(tr_html.contains("Quoted line"), "{tr_html}");
                assert!(!tr_html.contains("[zh-Hans] Quoted line"), "{tr_html}");
            }
        }
    }

    // L1 action detection still skips non-blockquote quoted history when quote folding is disabled,
    // and the detect_action_items=false fast path serves expanded quotes without L1 annotations.
    let outlook_action_raw = concat!(
        "From: alice@example.com\r\n",
        "To: bob@example.com\r\n",
        "Date: Tue, 29 Dec 2026 09:00:00 +0800\r\n",
        "Subject: Contract\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<div>Please sign the contract tomorrow at 10:00.</div>",
        "<div id=\"divRplyFwdMsg\">",
        "<hr><div><b>From:</b> Bob<br><b>Sent:</b> Monday, Dec 28, 2026<br><b>Subject:</b> Contract</div>",
        "<p>Please review the draft next Friday at 15:00.</p></div>"
    )
    .as_bytes();
    let dir_l1 = TempDir::new().unwrap();
    let (core_l1, ids_l1) = MailxCore::body_test_fixture(
        dir_l1.path(),
        tokio::runtime::Handle::current(),
        &[outlook_action_raw],
    )
    .unwrap();
    let id_l1 = &ids_l1[0];
    let prep_l1 = protocol.prepare(&core_l1, id_l1.clone()).await.unwrap();
    let url_l1 = format!(
        "{BODY_ORIGIN}/document/{id_l1}?token={}",
        prep_l1.document_token
    );
    let (resp_l1, _) = protocol
        .serve(&core_l1, request(Method::GET, &url_l1), APP_ORIGIN)
        .await;
    assert_eq!(resp_l1.status(), StatusCode::OK);
    let html_l1 = String::from_utf8(resp_l1.into_body()).unwrap();
    assert!(
        !html_l1.contains("<details class=\"mailx-quote\""),
        "{html_l1}"
    );
    assert!(!html_l1.contains("data-mailx-folded-quote"), "{html_l1}");
    assert!(html_l1.contains("next Friday at 15:00"), "{html_l1}");
    let actions = protocol
        .list_document_actions(id_l1.clone(), prep_l1.document_token.clone())
        .unwrap();
    assert!(!actions.items.is_empty(), "expected reply L1 action item");
    assert!(
        actions.items.iter().all(|item| {
            !item
                .matched_text
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("friday")
        }),
        "quoted Outlook history should not produce L1 items: {:?}",
        actions.items
    );

    // Fast path: fold_quoted_replies=false + detect_action_items=false skips both folding and L1.
    protocol.set_detect_action_items(false);
    let prep_fast = protocol.prepare(&core_l1, id_l1.clone()).await.unwrap();
    let url_fast = format!(
        "{BODY_ORIGIN}/document/{id_l1}?token={}",
        prep_fast.document_token
    );
    let (resp_fast, _) = protocol
        .serve(&core_l1, request(Method::GET, &url_fast), APP_ORIGIN)
        .await;
    assert_eq!(resp_fast.status(), StatusCode::OK);
    let html_fast = String::from_utf8(resp_fast.into_body()).unwrap();
    assert!(
        !html_fast.contains("<details class=\"mailx-quote\""),
        "{html_fast}"
    );
    assert!(!html_fast.contains("/action/"), "{html_fast}");
    assert!(html_fast.contains("next Friday at 15:00"), "{html_fast}");
    assert!(
        protocol
            .list_document_actions(id_l1.clone(), prep_fast.document_token)
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn conversation_only_quote_folding_folds_only_when_conversation_hint_is_set() {
    let directory = TempDir::new().unwrap();
    let raw = quoted_mime();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[&raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    protocol.set_locale(mailx_core::SupportedLocale::En);
    protocol.set_appearance(mailx_core::AppearanceSettings {
        fold_quoted_replies: mailx_core::QuoteFoldMode::ConversationOnly,
        ..mailx_core::AppearanceSettings::default()
    });
    let id = &ids[0];
    let prepared = protocol.prepare(&core, id.clone()).await.unwrap();

    // Without `&conversation=1` (single-message view): quotes stay expanded.
    let single_url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}",
        prepared.document_token
    );
    let (single_resp, _) = protocol
        .serve(&core, request(Method::GET, &single_url), APP_ORIGIN)
        .await;
    assert_eq!(single_resp.status(), StatusCode::OK);
    let single_html = String::from_utf8(single_resp.into_body()).unwrap();
    assert!(
        !single_html.contains("<details class=\"mailx-quote\""),
        "{single_html}"
    );
    assert!(single_html.contains("Quoted line"), "{single_html}");

    // With `&conversation=1` (conversation view): trailing quotes fold.
    let conv_url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}&conversation=1",
        prepared.document_token
    );
    let (conv_resp, _) = protocol
        .serve(&core, request(Method::GET, &conv_url), APP_ORIGIN)
        .await;
    assert_eq!(conv_resp.status(), StatusCode::OK);
    let conv_html = String::from_utf8(conv_resp.into_body()).unwrap();
    assert!(
        conv_html.contains("<details class=\"mailx-quote\">"),
        "{conv_html}"
    );

    // Invalid conversation query value is rejected as 404.
    let bogus_url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}&conversation=yes",
        prepared.document_token
    );
    let (bogus_resp, _) = protocol
        .serve(&core, request(Method::GET, &bogus_url), APP_ORIGIN)
        .await;
    assert_eq!(bogus_resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn plain_reader_documents_without_a_quote_are_not_folded() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let prepared = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let url = format!(
        "{BODY_ORIGIN}/document/{}?token={}",
        ids[0], prepared.document_token
    );
    let (response, _) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    let html = String::from_utf8(response.into_body()).unwrap();
    assert!(!html.contains("<details"));
}

#[tokio::test]
async fn autosize_documents_emit_static_hash_csp_head_script_and_sanitized_css() {
    let directory = TempDir::new().unwrap();
    let raw = concat!(
        "From: alice@example.com\r\n",
        "To: bob@example.com\r\n",
        "Subject: Autosize\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<style>",
        "@media (max-height: 500px) { .a { height: 200px; } }",
        "@media (orientation: landscape) { .b { color: red; } }",
        "@media (max-width: 600px) { .c { color: green; } }",
        ".d { min-height: 100vh; height: calc(50dvh + 10px); position: fixed !important; padding: 8px; }",
        "</style>",
        "<div class=\"d\" style=\"height: 80vmin; position: sticky; color: blue\">Hello</div>"
    )
    .as_bytes()
    .to_vec();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[&raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    let id = &ids[0];
    let prepared = protocol.prepare(&core, id.clone()).await.unwrap();

    // Default document allows only the static sha256 link-menu script in <head>.
    let plain_url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}",
        prepared.document_token
    );
    let (plain_resp, _) = protocol
        .serve(&core, request(Method::GET, &plain_url), APP_ORIGIN)
        .await;
    assert_eq!(plain_resp.status(), StatusCode::OK);
    let plain_csp = plain_resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    let expected_link_hash = link_menu_script_hash();
    assert!(
        plain_csp.contains(&format!(
            "sandbox allow-scripts; script-src {expected_link_hash};"
        )),
        "{plain_csp}"
    );
    assert!(
        !plain_csp.contains("script-src 'unsafe-inline'"),
        "{plain_csp}"
    );
    let plain_html = String::from_utf8(plain_resp.into_body()).unwrap();
    let link_script_tag = format!("<script>{LINK_MENU_SCRIPT}</script>");
    let plain_script_pos = plain_html
        .find(&link_script_tag)
        .expect("link menu script present");
    let plain_head_end = plain_html.find("</head>").expect("head end");
    let plain_body_start = plain_html.find("<body>").expect("body start");
    assert!(plain_script_pos < plain_head_end && plain_head_end < plain_body_start);
    assert!(!plain_html.contains(AUTOSIZE_SCRIPT));
    assert!(!plain_html.contains(BODY_THEME_SCRIPT));
    assert!(!plain_html[plain_body_start..].contains("<script"));

    let dark_url = format!("{plain_url}&scheme=dark");
    let (dark_resp, _) = protocol
        .serve(&core, request(Method::GET, &dark_url), APP_ORIGIN)
        .await;
    assert_eq!(dark_resp.status(), StatusCode::OK);
    let dark_csp = dark_resp.headers()["Content-Security-Policy"]
        .to_str()
        .unwrap();
    assert!(dark_csp.contains(&format!(
        "sandbox allow-scripts; script-src {} {expected_link_hash};",
        body_theme_script_hash()
    )));
    let dark_html = String::from_utf8(dark_resp.into_body()).unwrap();
    let (dark_head, _) = dark_html.split_once("</head>").unwrap();
    assert!(dark_head.contains(&format!("<script>{BODY_THEME_SCRIPT}</script>")));
    assert!(dark_head.contains(DARK_CSS));

    // Legacy numbered-links mode keeps non-autosize documents strictly zero-script.
    let numbered = BodyProtocol::new(true);
    let numbered_prepared = numbered.prepare(&core, id.clone()).await.unwrap();
    let numbered_url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}",
        numbered_prepared.document_token
    );
    let (numbered_resp, _) = numbered
        .serve(&core, request(Method::GET, &numbered_url), APP_ORIGIN)
        .await;
    assert_eq!(numbered_resp.status(), StatusCode::OK);
    let numbered_csp = numbered_resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(!numbered_csp.contains("script-src"), "{numbered_csp}");
    assert!(numbered_csp.contains("sandbox;"), "{numbered_csp}");
    assert!(!numbered_csp.contains("allow-scripts"), "{numbered_csp}");
    let numbered_html = String::from_utf8(numbered_resp.into_body()).unwrap();
    assert!(!numbered_html.contains("<script"), "{numbered_html}");

    // Autosize document adds both static sha256 script hashes in CSP and places
    // both scripts in <head> before <body>, while stripping viewport feedback CSS.
    let auto_url = format!(
        "{BODY_ORIGIN}/document/{id}?token={}&autosize=1",
        prepared.document_token
    );
    let (auto_resp, _) = protocol
        .serve(&core, request(Method::GET, &auto_url), APP_ORIGIN)
        .await;
    assert_eq!(auto_resp.status(), StatusCode::OK);
    let auto_csp = auto_resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    let expected_hash = autosize_script_hash();
    assert!(
        auto_csp.contains(&format!(
            "sandbox allow-scripts; script-src {expected_link_hash} {expected_hash};"
        )),
        "{auto_csp}"
    );
    assert!(
        !auto_csp.contains("script-src 'unsafe-inline'"),
        "{auto_csp}"
    );
    let auto_html = String::from_utf8(auto_resp.into_body()).unwrap();
    let script_tag = format!("<script>{AUTOSIZE_SCRIPT}</script>");
    let link_pos = auto_html
        .find(&link_script_tag)
        .expect("link menu script present");
    let script_pos = auto_html.find(&script_tag).expect("host script present");
    let head_end = auto_html.find("</head>").expect("head end");
    let body_start = auto_html.find("<body>").expect("body start");
    assert!(link_pos < head_end && script_pos < head_end && head_end < body_start);
    assert!(auto_html.contains("mailx-autosize-active"));
    assert!(auto_html.contains("mailx-autosize-clamped"));
    assert!(auto_html.contains("flushPaint"));
    assert!(!auto_html.contains("max-height"));
    assert!(!auto_html.contains("orientation"));
    assert!(auto_html.contains("max-width"));
    let body_html = &auto_html[body_start..];
    assert!(!body_html.contains("100vh"));
    assert!(!auto_html.contains("50dvh"));
    assert!(!auto_html.contains("80vmin"));
    assert!(!auto_html.contains("fixed"));
    assert!(!auto_html.contains("sticky"));
    assert!(auto_html.contains("padding:8px"));
    assert!(auto_html.contains("color:blue"));
}

#[test]
fn autosize_reported_height_adds_document_box_chrome_once() {
    // Message CSS often pads the real `body`. The root's own box misses that
    // padding and `html.scrollHeight` only reveals it while the frame is too
    // short, so the report used to depend on the frame's current height and
    // flip-flop with the reading pane scrollbar. The box chrome is added once
    // for scaled and unscaled roots alike; the scroll fallback stays a maximum
    // on top of it because `scrollHeight` already includes that chrome.
    assert!(AUTOSIZE_SCRIPT.contains(
        "h+=boxChrome(b,viewW)+boxChrome(de,viewW);if(scaledNatW===0&&de.scrollHeight>de.clientHeight)h=Math.max(h,de.scrollHeight);"
    ));
    assert_eq!(AUTOSIZE_SCRIPT.matches("boxChrome(b,viewW)").count(), 1);
    assert_eq!(AUTOSIZE_SCRIPT.matches("boxChrome(de,viewW)").count(), 1);
    // Vertical box only, from computed styles; percentages resolve against
    // the viewport width and anything but a positive length contributes zero.
    assert!(AUTOSIZE_SCRIPT.contains(
        "return v('marginTop')+v('borderTopWidth')+v('paddingTop')+v('paddingBottom')+v('borderBottomWidth')+v('marginBottom');"
    ));
    assert!(AUTOSIZE_SCRIPT.contains("getCompStyle.call(window,el)"));
    assert!(AUTOSIZE_SCRIPT.contains("return s.indexOf('%')>0?n*baseW/100:n;"));
    assert!(AUTOSIZE_SCRIPT.contains("if(!(n>0))return 0;"));
    // Floated root layout tables (e.g. `<table width="100%" align="left">`) must
    // stay inside `.mailx-page` instead of collapsing its box and flip-flopping
    // through `html.scrollHeight`, and sender `html,body{height:100%!important}`
    // must not defeat autosize height (higher specificity beats later sender CSS).
    assert!(
        AUTOSIZE_CSS
            .contains("html:root,html:root>body{height:auto!important;min-height:0!important}")
    );
    assert!(AUTOSIZE_CSS.contains(".mailx-page{display:flow-root!important;"));
    assert!(AUTOSIZE_CSS.contains(".mailx-body{display:flow-root;"));
    // Horizontal chrome (`@media (max-width:600px){body{padding:0 15px!important}}`)
    // is subtracted before scaling, stale scales clear when `availW` collapses to 0,
    // and repeated scale growth falls back to `.mailx-wide` instead of entering a
    // sawtooth clearScale loop.
    assert!(AUTOSIZE_SCRIPT.contains("function boxChromeX(el,baseW)"));
    assert!(
        AUTOSIZE_SCRIPT
            .contains("var availW=Math.max(0,viewW-boxChromeX(b,viewW)-boxChromeX(de,viewW));")
    );
    assert!(
        AUTOSIZE_SCRIPT.contains(
            "else if(availW===0&&scaledNatW>0){lastViewW=viewW;lastAvailW=0;scaleSteps=0;scaleBlocked=false;clearScale(root);}"
        )
    );
    assert!(AUTOSIZE_SCRIPT.contains("scaleSteps<3&&availW>0&&sw<=availW*MAX_SCALE_RATIO"));
    assert!(AUTOSIZE_SCRIPT.contains("scaleBlocked=true;clearScale(root);"));
    // Every rescale step settles before the single height report. Reporting the
    // interim heights toggled the reading pane scrollbar, and its width change
    // restarted the steps: a cycle longer than the parent guard recognizes.
    let steps = AUTOSIZE_SCRIPT
        .find("while(!scaleBlocked){var sw=root.scrollWidth||0;")
        .expect("rescale steps loop inside measure()");
    let report = AUTOSIZE_SCRIPT
        .find("post({type:'mailx:body-height'")
        .expect("height report");
    assert!(steps < report);
    assert_eq!(
        AUTOSIZE_SCRIPT
            .matches("post({type:'mailx:body-height'")
            .count(),
        1
    );
}

#[tokio::test]
async fn autosize_document_contains_floated_newsletter_tables_and_body_padding_media() {
    let raw = concat!(
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=\"UTF-8\"\r\n\r\n",
        "<!DOCTYPE html><html><head><style>",
        "@media (max-width:600px){body{padding:0 15px!important}}",
        "</style></head><body>",
        "<div><table width=\"100%\" align=\"left\" border=\"0\" style=\"margin:0\" bgcolor=\"#FFFFFF\">",
        "<tbody><tr><td><div style=\"max-width:600px;width:100%\">",
        "<table><tbody><tr><td style=\"width:600px\">Newsletter lead</td></tr></tbody></table>",
        "</div></td></tr></tbody></table></div>",
        "<img width=\"1\" height=\"1\" src=\"https://tracker.example/pixel.gif\" alt=\"\">",
        "</body></html>"
    )
    .as_bytes();
    let directory = TempDir::new().unwrap();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[raw])
            .unwrap();
    let protocol = BodyProtocol::default();
    let prepared = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let url = format!(
        "{BODY_ORIGIN}/document/{}?token={}&autosize=1",
        ids[0], prepared.document_token
    );
    let (resp, _) = protocol
        .serve(&core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let csp = resp.headers()["Content-Security-Policy"].to_str().unwrap();
    assert!(
        csp.contains(&format!(
            "sandbox allow-scripts; script-src {} {};",
            link_menu_script_hash(),
            autosize_script_hash()
        )),
        "{csp}"
    );
    let html = String::from_utf8(resp.into_body()).unwrap();
    assert!(html.contains(".mailx-page{display:flow-root!important;"));
    assert!(html.contains(".mailx-body{display:flow-root;"));
    assert!(html.contains("boxChromeX(b,viewW)"));
    assert!(html.contains("max-width:600px"));
    assert!(html.contains("align=\"left\""));
    assert!(html.contains("mailx-blocked-pixel"));
    assert!(!html.contains("https://tracker.example/pixel.gif"));
}

#[tokio::test]
async fn resolve_link_returns_real_url_only_for_active_bound_documents() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let token = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;

    let resolved = protocol
        .resolve_link(&core, &ids[0], 0, &token)
        .await
        .unwrap();
    assert_eq!(resolved, "https://example.invalid/full/path?x=1&y=2");

    // Cross-email, out-of-range index, and unknown tokens are rejected.
    for (id, index, bad_token) in [
        (ids[1].as_str(), 0, token.as_str()),
        (ids[0].as_str(), 1, token.as_str()),
        (ids[0].as_str(), 0, "00000000-0000-4000-8000-000000000000"),
    ] {
        assert_eq!(
            protocol
                .resolve_link(&core, id, index, bad_token)
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
    }

    // Releasing the token invalidates link resolution immediately.
    protocol.release(&ids[0], &token).unwrap();
    assert_eq!(
        protocol
            .resolve_link(&core, &ids[0], 0, &token)
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn preview_image_resolves_bound_parts_and_enforces_token_and_remote_policy() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let token = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;

    let image = protocol
        .preview_image(
            &core,
            &ids[0],
            &token,
            BodyImageSource::Part {
                cid: "pixel".into(),
            },
            mailx_core::RemoteImagePolicy::Ask,
        )
        .await
        .expect("bound inline cid image previews");
    assert_eq!(image.mime_type, "image/png");
    assert!(image.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    // Cross-email, control chars, and ungranted remote image requests fail closed.
    for (id, source, policy) in [
        (
            ids[1].as_str(),
            BodyImageSource::Part {
                cid: "pixel".into(),
            },
            mailx_core::RemoteImagePolicy::Automatic,
        ),
        (
            ids[0].as_str(),
            BodyImageSource::Part {
                cid: "bad\ncid".into(),
            },
            mailx_core::RemoteImagePolicy::Automatic,
        ),
        (
            ids[0].as_str(),
            BodyImageSource::Remote { index: 0 },
            mailx_core::RemoteImagePolicy::Ask,
        ),
        (
            ids[0].as_str(),
            BodyImageSource::Remote { index: 0 },
            mailx_core::RemoteImagePolicy::Never,
        ),
    ] {
        let err = protocol
            .preview_image(&core, id, &token, source, policy)
            .await
            .err()
            .expect("unauthorized preview rejected");
        assert_eq!(err.code, ErrorCode::NotFound);
    }

    // Releasing the token immediately revokes image preview access.
    protocol.release(&ids[0], &token).unwrap();
    let err = protocol
        .preview_image(
            &core,
            &ids[0],
            &token,
            BodyImageSource::Part {
                cid: "pixel".into(),
            },
            mailx_core::RemoteImagePolicy::Automatic,
        )
        .await
        .err()
        .expect("released token rejected");
    assert_eq!(err.code, ErrorCode::NotFound);
}

/// The body of the served page, without the host's own styles and scripts.
async fn served_body(
    protocol: &BodyProtocol,
    core: &MailxCore,
    id: &str,
    query: &str,
) -> (String, String) {
    let token = protocol
        .prepare(core, id.to_owned())
        .await
        .unwrap()
        .document_token;
    let url = format!("{BODY_ORIGIN}/document/{id}?token={token}{query}");
    let (response, _) = protocol
        .serve(core, request(Method::GET, &url), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = String::from_utf8(response.into_body()).unwrap();
    let (_, body) = page.split_once("<div class=\"mailx-page\">").unwrap();
    (body.to_owned(), token)
}

#[tokio::test]
async fn a_picture_over_the_pixel_limit_is_explained_and_saved_but_never_served() {
    let fine = MailxCore::body_test_png(6000, 6000);
    let large = MailxCore::body_test_png(6000, 6100);
    let directory = TempDir::new().unwrap();
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[
            &MailxCore::body_test_picture(&fine),
            &MailxCore::body_test_picture(&large),
        ],
    )
    .unwrap();
    let protocol = BodyProtocol::default();
    protocol.set_locale(mailx_core::SupportedLocale::ZhCn);
    let policy = mailx_core::RemoteImagePolicy::Never;
    let source = BodyImageSource::Part {
        cid: "picture@example.invalid".into(),
    };

    // At the limit nothing changes: the picture is bound, shown and saved.
    let (body, token) = served_body(&protocol, &core, &ids[0], "").await;
    assert!(
        attribute(&body, "src").starts_with(&format!("{BODY_ORIGIN}/part/{}/", ids[0])),
        "{body}"
    );
    assert!(!body.contains("mailx-blocked-image"), "{body}");
    let (bytes, mime) = protocol
        .image_to_save(&core, &ids[0], &token, &source, policy)
        .await
        .unwrap();
    assert_eq!((bytes, mime.as_str()), (fine, "image/png"));

    // One row of pixels too many: the text and a notice, in both layouts.
    for query in ["", "&autosize=1"] {
        let (body, _) = served_body(&protocol, &core, &ids[1], query).await;
        assert!(body.contains("Picture below"), "{body}");
        assert!(body.contains("图片分辨率过高，无法直接预览"), "{body}");
        assert!(body.contains("保存原图"), "{body}");
        assert_eq!(
            attribute(&body, "data-oversized-cid"),
            "picture@example.invalid"
        );
        assert_eq!(attribute(&body, "role"), "button");
        assert!(!body.contains("<img"), "{body}");
        assert!(!body.contains("/part/"), "{body}");
    }

    let (_, token) = served_body(&protocol, &core, &ids[1], "").await;
    let (bytes, mime) = protocol
        .image_to_save(&core, &ids[1], &token, &source, policy)
        .await
        .unwrap();
    assert_eq!((bytes, mime.as_str()), (large, "image/png"));
    assert_eq!(
        protocol
            .suggested_image_filename(&core, &ids[1], &token, &source, &mime)
            .await,
        ("photo.png".to_owned(), "png")
    );
    assert_eq!(image_extension_for_mime("image/tiff"), "tif");

    // The WebView, the lightbox and the clipboard still never receive it.
    assert_eq!(
        protocol
            .preview_image(&core, &ids[1], &token, source.clone(), policy)
            .await
            .err()
            .unwrap()
            .code,
        ErrorCode::NotFound
    );
    let part = resource_url(
        BODY_ORIGIN,
        "part",
        &ids[1],
        "picture@example.invalid",
        &token,
    );
    let (response, _) = protocol
        .serve(&core, request(Method::GET, &part), APP_ORIGIN)
        .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // Saving needs the token of this message and never turns into another image.
    for (id, source) in [
        (&ids[0], source.clone()),
        (
            &ids[1],
            BodyImageSource::Part {
                cid: "unknown@example.invalid".into(),
            },
        ),
        (&ids[1], BodyImageSource::PartIndex { index: 1 }),
        (&ids[1], BodyImageSource::Remote { index: 0 }),
        (&ids[1], BodyImageSource::Data { index: 0 }),
    ] {
        assert!(
            protocol
                .image_to_save(&core, id, &token, &source, policy)
                .await
                .is_err(),
            "{source:?}"
        );
    }
    protocol.release(&ids[1], &token).unwrap();
    assert!(
        protocol
            .image_to_save(&core, &ids[1], &token, &source, policy)
            .await
            .is_err()
    );

    // Documents with numbered links carry no script to handle a click.
    let (body, _) = served_body(&BodyProtocol::new(true), &core, &ids[1], "").await;
    assert_eq!(attribute(&body, "role"), "img");
    assert!(!body.contains("data-oversized"), "{body}");
}

#[tokio::test]
async fn resolve_remote_image_url_and_data_image_preview_respect_document_tokens() {
    let raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <p>Images</p>\
         <img src=\"https://cdn.example.test/path/photo.jpg?sig=1\" width=\"320\" height=\"200\">\
         <img src=\"data:image/png;base64,{PNG}\" alt=\"Stamp\">"
    )
    .into_bytes();
    let directory = TempDir::new().unwrap();
    let (core, ids) = MailxCore::body_test_fixture(
        directory.path(),
        tokio::runtime::Handle::current(),
        &[&raw, &raw],
    )
    .unwrap();
    let protocol = BodyProtocol::default();
    // Do NOT call allow_remote_images — remote URL copy must still work strictly from local cache.
    let token = protocol
        .prepare(&core, ids[0].clone())
        .await
        .unwrap()
        .document_token;

    let url = protocol
        .resolve_remote_image_url(&core, &ids[0], 0, &token)
        .await
        .expect("cached remote image URL resolves while remote images are blocked");
    assert_eq!(url, "https://cdn.example.test/path/photo.jpg?sig=1");

    let data_image = protocol
        .preview_image(
            &core,
            &ids[0],
            &token,
            BodyImageSource::Data { index: 0 },
            mailx_core::RemoteImagePolicy::Never,
        )
        .await
        .expect("inline data image decodes under active document token");
    assert_eq!(data_image.mime_type, "image/png");
    assert!(data_image.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    assert_eq!(
        protocol
            .suggested_image_filename(
                &core,
                &ids[0],
                &token,
                &BodyImageSource::Remote { index: 0 },
                "image/jpeg",
            )
            .await,
        ("photo.jpg".to_owned(), "jpg")
    );
    assert_eq!(
        protocol
            .suggested_image_filename(
                &core,
                &ids[0],
                &token,
                &BodyImageSource::Data { index: 0 },
                "image/png",
            )
            .await,
        ("image.png".to_owned(), "png")
    );
    assert_eq!(sanitize_image_stem("CON.png"), None);
    assert_eq!(sanitize_image_stem("nul.jpg"), None);
    assert_eq!(sanitize_image_stem("COM1.webp"), None);
    assert_eq!(sanitize_image_stem("photo.png"), Some("photo".to_owned()));

    // Cross-email, out-of-bounds, and unknown token fail closed.
    for (id, index, tok) in [
        (ids[1].as_str(), 0, token.as_str()),
        (ids[0].as_str(), 1, token.as_str()),
        (ids[0].as_str(), 0, "00000000-0000-4000-8000-000000000000"),
    ] {
        assert_eq!(
            protocol
                .resolve_remote_image_url(&core, id, index, tok)
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
    }

    // Releasing the token immediately invalidates remote URL resolution and data image preview.
    protocol.release(&ids[0], &token).unwrap();
    assert_eq!(
        protocol
            .resolve_remote_image_url(&core, &ids[0], 0, &token)
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    assert_eq!(
        protocol
            .preview_image(
                &core,
                &ids[0],
                &token,
                BodyImageSource::Data { index: 0 },
                mailx_core::RemoteImagePolicy::Automatic,
            )
            .await
            .err()
            .expect("released token rejected")
            .code,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn legacy_webview_runtime_flags_prepared_body_and_tracks_subresource_hits() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let normal = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    assert!(!normal.hydrate_images);
    assert_eq!(normal.legacy_webview_version, None);

    // Before serving the document HTML, bound_image_slots and subresource_hits are 0.
    let before_serve = protocol
        .subresource_status(&ids[0], &normal.document_token)
        .unwrap();
    assert_eq!(before_serve.bound_image_slots, 0);
    assert_eq!(before_serve.subresource_hits, 0);
    assert!(!before_serve.hydrate_images);

    // Serving the document binds the inline CID slot; no subresource has hit yet.
    let doc_url = format!(
        "{BODY_ORIGIN}/document/{}?token={}",
        ids[0], normal.document_token
    );
    let (doc_reply, _) = protocol
        .serve(&core, request(Method::GET, &doc_url), APP_ORIGIN)
        .await;
    assert_eq!(doc_reply.status(), StatusCode::OK);
    let after_doc = protocol
        .subresource_status(&ids[0], &normal.document_token)
        .unwrap();
    assert_eq!(after_doc.bound_image_slots, 1);
    assert_eq!(after_doc.subresource_hits, 0);

    // Fetching the CID subresource records a subresource hit.
    let part_url = format!(
        "{BODY_ORIGIN}/part/{}/pixel?token={}",
        ids[0], normal.document_token
    );
    let (part_reply, _) = protocol
        .serve(&core, request(Method::GET, &part_url), APP_ORIGIN)
        .await;
    assert_eq!(part_reply.status(), StatusCode::OK);
    let after_part = protocol
        .subresource_status(&ids[0], &normal.document_token)
        .unwrap();
    assert_eq!(after_part.bound_image_slots, 1);
    assert_eq!(after_part.subresource_hits, 1);

    // Marking the runtime as modern WebView2 disables reactive fallback.
    protocol.set_webview_runtime(crate::webview_runtime::WebViewRuntimeStatus {
        subframe_protocol_supported: Some(true),
        version: Some("124.0.2478.80".into()),
    });
    let modern = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    assert!(!modern.hydrate_images);
    assert_eq!(modern.legacy_webview_version, None);
    let modern_status = protocol
        .subresource_status(&ids[0], &modern.document_token)
        .unwrap();
    assert!(!modern_status.hydrate_images);
    assert!(!modern_status.reactive_fallback_allowed);

    // Recording a rejected remote subresource hit increments subresource_hits
    // so a policy-blocked request is never mistaken for a dropped legacy request.
    protocol.record_subresource_hit(&ids[0], &modern.document_token);
    assert_eq!(
        protocol
            .subresource_status(&ids[0], &modern.document_token)
            .unwrap()
            .subresource_hits,
        1
    );

    // Marking the runtime as legacy WebView2 surfaces hydrate_images + version.
    protocol.set_webview_runtime(crate::webview_runtime::WebViewRuntimeStatus {
        subframe_protocol_supported: Some(false),
        version: Some("120.0.2210.144".into()),
    });
    let legacy = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    assert!(legacy.hydrate_images);
    assert_eq!(
        legacy.legacy_webview_version.as_deref(),
        Some("120.0.2210.144")
    );
    let legacy_status = protocol
        .subresource_status(&ids[0], &legacy.document_token)
        .unwrap();
    assert!(legacy_status.hydrate_images);
    assert!(legacy_status.reactive_fallback_allowed);

    // Passive raster MIME allowlist strictly excludes SVG.
    assert!(is_allowed_hydrated_raster_mime("image/png"));
    assert!(is_allowed_hydrated_raster_mime("image/webp"));
    assert!(!is_allowed_hydrated_raster_mime("image/svg+xml"));

    // Cross-email / invalid token subresource status fails closed.
    assert_eq!(
        protocol
            .subresource_status(&ids[1], &legacy.document_token)
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn hydrate_image_returns_data_uri_and_enforces_source_token_and_remote_policy() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let prepared = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let token = &prepared.document_token;

    let hydrated = protocol
        .hydrate_image(
            &core,
            &ids[0],
            token,
            BodyImageSource::Part {
                cid: "pixel".into(),
            },
            mailx_core::RemoteImagePolicy::Never,
        )
        .await
        .expect("inline CID image hydrates to data URI");
    assert_eq!(hydrated.mime_type, "image/png");
    assert!(hydrated.data_url.starts_with("data:image/png;base64,"));

    // Data sources are already inline and must be rejected by hydrate_image;
    // ungranted remote images, Never policy, and wrong email IDs must fail closed.
    for (email_id, source, policy) in [
        (
            ids[0].as_str(),
            BodyImageSource::Data { index: 0 },
            mailx_core::RemoteImagePolicy::Automatic,
        ),
        (
            ids[0].as_str(),
            BodyImageSource::Remote { index: 0 },
            mailx_core::RemoteImagePolicy::Ask,
        ),
        (
            ids[0].as_str(),
            BodyImageSource::Remote { index: 0 },
            mailx_core::RemoteImagePolicy::Never,
        ),
        (
            ids[1].as_str(),
            BodyImageSource::Part {
                cid: "pixel".into(),
            },
            mailx_core::RemoteImagePolicy::Automatic,
        ),
    ] {
        let err = protocol
            .hydrate_image(&core, email_id, token, source, policy)
            .await
            .expect_err("disallowed hydration source rejected");
        assert_eq!(err.code, ErrorCode::NotFound);
    }

    // Releasing the token immediately revokes hydration.
    protocol.release(&ids[0], token).unwrap();
    let err = protocol
        .hydrate_image(
            &core,
            &ids[0],
            token,
            BodyImageSource::Part {
                cid: "pixel".into(),
            },
            mailx_core::RemoteImagePolicy::Automatic,
        )
        .await
        .expect_err("released token rejected");
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn print_job_serves_isolated_light_document_with_modal_csp_and_revokes_cleanly() {
    let raw = concat!(
        "From: Alice <alice@example.com>\r\n",
        "To: Bob <bob@example.com>\r\n",
        "Subject: Invoice #42\r\n",
        "Date: Wed, 01 Apr 2026 10:30:00 +0000\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<p>Total: $100</p><a href=\"https://example.com/pay\">Pay</a>"
    )
    .as_bytes();
    let directory = TempDir::new().unwrap();
    let (core, ids) =
        MailxCore::body_test_fixture(directory.path(), tokio::runtime::Handle::current(), &[raw])
            .unwrap();
    let expected_subject = core.get_email(&ids[0]).unwrap().summary.subject;
    let protocol = BodyProtocol::default();
    let (job_token, window_title) = protocol
        .prepare_print(
            &core,
            &[mailx_core::mail::print::PrintEmailItemRequest {
                email_id: ids[0].clone(),
                load_remote_images: false,
                translation: None,
                comparison_layout: None,
                comparison_style: None,
                openpgp_decrypted: false,
            }],
            mailx_core::RemoteImagePolicy::Ask,
            false,
        )
        .await
        .unwrap();
    assert!(window_title.contains(&expected_subject));

    let request = Request::builder()
        .method(Method::GET)
        .uri(format!("{BODY_ORIGIN}/print/{job_token}?token={job_token}"))
        .body(Vec::new())
        .unwrap();
    let (resp, event) = protocol.serve(&core, request, FRAME_ANCESTORS).await;
    assert!(event.is_none());
    assert_eq!(resp.status(), StatusCode::OK);
    let csp = resp
        .headers()
        .get("Content-Security-Policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("sandbox allow-scripts allow-modals;"));
    assert!(csp.contains("frame-ancestors 'none'"));
    assert!(csp.contains(mailx_core::mail::print::print_host_script_hash()));
    let html = String::from_utf8(resp.into_body()).unwrap();
    assert!(html.contains(&expected_subject));
    assert!(html.contains("Total: $100"));
    assert!(html.contains("href=\"https://example.com/pay\""));
    assert!(!html.contains(DARK_CSS));
    assert!(!html.contains("filter:invert(1)"));

    // Releasing the print job invalidates both the print document and its members.
    protocol.release_print_job(&job_token);
    let after_release = Request::builder()
        .method(Method::GET)
        .uri(format!("{BODY_ORIGIN}/print/{job_token}?token={job_token}"))
        .body(Vec::new())
        .unwrap();
    let (resp_after, _) = protocol.serve(&core, after_release, FRAME_ANCESTORS).await;
    assert_eq!(resp_after.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn print_window_route_authorization_and_token_pools_are_strictly_isolated() {
    let (_directory, core, ids, _db) = fixture();
    let protocol = BodyProtocol::default();
    let reader = protocol.prepare(&core, ids[0].clone()).await.unwrap();
    let (job_a, _) = protocol
        .prepare_print(
            &core,
            &[mailx_core::mail::print::PrintEmailItemRequest {
                email_id: ids[0].clone(),
                load_remote_images: false,
                translation: None,
                comparison_layout: None,
                comparison_style: None,
                openpgp_decrypted: false,
            }],
            mailx_core::RemoteImagePolicy::Ask,
            false,
        )
        .await
        .unwrap();
    let (job_b, _) = protocol
        .prepare_print(
            &core,
            &[mailx_core::mail::print::PrintEmailItemRequest {
                email_id: ids[1].clone(),
                load_remote_images: false,
                translation: None,
                comparison_layout: None,
                comparison_style: None,
                openpgp_decrypted: false,
            }],
            mailx_core::RemoteImagePolicy::Ask,
            false,
        )
        .await
        .unwrap();

    let (member_a_id, member_a_token) = protocol
        .print_jobs
        .lock()
        .unwrap()
        .get(&job_a)
        .unwrap()
        .members[0]
        .clone();
    let (member_b_id, member_b_token) = protocol
        .print_jobs
        .lock()
        .unwrap()
        .get(&job_b)
        .unwrap()
        .members[0]
        .clone();

    let label_a = format!("{}{job_a}", crate::print::PRINT_WINDOW_PREFIX);
    let print_a_route = Route::Print {
        token: job_a.clone(),
    };
    let print_b_route = Route::Print {
        token: job_b.clone(),
    };
    let part_a_route = Route::Part {
        id: member_a_id.clone(),
        cid: "pixel".to_owned(),
        token: member_a_token.clone(),
    };
    let part_b_route = Route::Part {
        id: member_b_id.clone(),
        cid: "pixel".to_owned(),
        token: member_b_token.clone(),
    };
    let reader_part_route = Route::Part {
        id: ids[0].clone(),
        cid: "pixel".to_owned(),
        token: reader.document_token.clone(),
    };
    let reader_doc_route = Route::Document {
        id: ids[0].clone(),
        token: reader.document_token.clone(),
        dark: false,
        autosize: false,
        bilingual: None,
        conversation: false,
    };

    assert!(protocol.authorize_window_route(&label_a, &print_a_route));
    assert!(protocol.authorize_window_route(&label_a, &part_a_route));
    assert!(!protocol.authorize_window_route("main", &print_a_route));
    assert!(!protocol.authorize_window_route("main", &part_a_route));
    assert!(protocol.authorize_window_route("main", &reader_part_route));
    assert!(!protocol.authorize_window_route(&label_a, &print_b_route));
    assert!(!protocol.authorize_window_route(&label_a, &part_b_route));
    assert!(!protocol.authorize_window_route(&label_a, &reader_part_route));
    assert!(!protocol.authorize_window_route(&label_a, &reader_doc_route));

    // Print member tokens live in print_documents and cannot be served as reader documents or links.
    let doc_req = request(
        Method::GET,
        &format!("{BODY_ORIGIN}/document/{member_a_id}?token={member_a_token}"),
    );
    let (doc_resp, _) = protocol.serve(&core, doc_req, APP_ORIGIN).await;
    assert_eq!(doc_resp.status(), StatusCode::NOT_FOUND);
    let link_req = request(
        Method::GET,
        &format!("{BODY_ORIGIN}/link/{member_a_id}/0?token={member_a_token}"),
    );
    let (link_resp, _) = protocol.serve(&core, link_req, APP_ORIGIN).await;
    assert_eq!(link_resp.status(), StatusCode::NOT_FOUND);
    // Print member subresource serves cleanly.
    let part_req = request(
        Method::GET,
        &format!("{BODY_ORIGIN}/part/{member_a_id}/pixel?token={member_a_token}"),
    );
    let (part_resp, _) = protocol.serve(&core, part_req, APP_ORIGIN).await;
    assert_eq!(part_resp.status(), StatusCode::OK);
}
