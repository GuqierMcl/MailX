use super::*;

#[test]
fn bodystructure_plans_sections_and_synthesizes_a_readable_partial_mime_tree() {
    let structure = concat!(
        "((((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 12 1 NIL NIL NIL)",
        "(\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 40 1 NIL NIL NIL)",
        "\"ALTERNATIVE\" (\"BOUNDARY\" \"alt\") NIL NIL)",
        "(\"IMAGE\" \"PNG\" (\"NAME\" \"inline.png\") \"<inline@example.test>\" NIL \"BASE64\" 20 NIL (\"INLINE\" (\"FILENAME\" \"inline.png\")) NIL)",
        "\"RELATED\" (\"BOUNDARY\" \"related\") NIL NIL)",
        "(\"APPLICATION\" \"PDF\" (\"NAME\" \"report.pdf\") NIL NIL \"BASE64\" 120000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"report.pdf\")) NIL)",
        "\"MIXED\" (\"BOUNDARY\" \"mixed\") NIL NIL)"
    );
    let plan = partial_plan(structure.as_bytes()).unwrap().unwrap();
    assert_eq!(plan.sections, ["HEADER", "1.1.1", "1.1.2", "1.2"]);

    let mut parts = HashMap::new();
    parts.insert(
        "HEADER".to_owned(),
        b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <body@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mixed\"\r\n\r\n".to_vec(),
    );
    parts.insert("1.1.1".to_owned(), b"plain body".to_vec());
    parts.insert(
        "1.1.2".to_owned(),
        b"<p>body<img src=\"cid:inline@example.test\"></p>".to_vec(),
    );
    parts.insert("1.2".to_owned(), b"aW5saW5l\r\n".to_vec());
    let raw = synthesize_partial(&plan, &parts).unwrap();
    assert!(
        raw.windows(18)
            .any(|window| window == b"X-MailX-Section: 2"),
        "deferred stubs name their section for an on-demand fetch"
    );
    let partial = crate::mail::render::render_stored(&raw, "synthetic-message", true).unwrap();
    assert_eq!(partial.plain_text.as_deref(), Some("plain body"));
    let image = partial
        .parts
        .iter()
        .find(|part| part.content_id.as_deref() == Some("inline@example.test"))
        .unwrap();
    assert!(image.is_inline);
    let attachment = partial
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("report.pdf"))
        .unwrap();
    assert_eq!(attachment.size, 90_000);
    let external = crate::mail::render::render(&raw, "synthetic-message").unwrap();
    assert_eq!(
        external
            .parts
            .iter()
            .find(|part| part.filename.as_deref() == Some("report.pdf"))
            .unwrap()
            .size,
        0
    );
}

#[test]
fn bodystructure_skips_partial_synthesis_for_encrypted_and_signed_messages() {
    let pgp_encrypted = concat!(
        r#"(("APPLICATION" "PGP-ENCRYPTED" NIL NIL NIL "7BIT" 12 NIL NIL NIL)"#,
        r#"("APPLICATION" "OCTET-STREAM" ("NAME" "encrypted.asc") NIL NIL "7BIT" 180000 NIL ("INLINE" ("FILENAME" "encrypted.asc")) NIL)"#,
        r#""ENCRYPTED" ("BOUNDARY" "pgp-enc" "PROTOCOL" "application/pgp-encrypted") NIL NIL)"#,
    );
    assert!(partial_plan(pgp_encrypted.as_bytes()).unwrap().is_none());

    let pgp_signed_with_large_attachment = concat!(
        r#"((("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "8BIT" 64 2 NIL NIL NIL)"#,
        r#"("APPLICATION" "PDF" ("NAME" "contract.pdf") NIL NIL "BASE64" 160000 NIL ("ATTACHMENT" ("FILENAME" "contract.pdf")) NIL)"#,
        r#""MIXED" ("BOUNDARY" "signed-body") NIL NIL)"#,
        r#"("APPLICATION" "PGP-SIGNATURE" ("NAME" "signature.asc") NIL NIL "7BIT" 833 NIL ("ATTACHMENT" ("FILENAME" "signature.asc")) NIL)"#,
        r#""SIGNED" ("BOUNDARY" "pgp-sig" "PROTOCOL" "application/pgp-signature" "MICALG" "pgp-sha256") NIL NIL)"#,
    );
    assert!(
        partial_plan(pgp_signed_with_large_attachment.as_bytes())
            .unwrap()
            .is_none()
    );

    let smime_envelope_in_mixed = concat!(
        r#"(("APPLICATION" "PKCS7-MIME" ("SMIME-TYPE" "enveloped-data" "NAME" "smime.p7m") NIL NIL "BASE64" 180000 NIL ("ATTACHMENT" ("FILENAME" "smime.p7m")) NIL)"#,
        r#"("APPLICATION" "PDF" ("NAME" "extra.pdf") NIL NIL "BASE64" 120000 NIL ("ATTACHMENT" ("FILENAME" "extra.pdf")) NIL)"#,
        r#""MIXED" ("BOUNDARY" "smime-mixed") NIL NIL)"#,
    );
    assert!(
        partial_plan(smime_envelope_in_mixed.as_bytes())
            .unwrap()
            .is_none()
    );
}

#[test]
fn bodystructure_supports_trailing_uid_and_imap_literals_with_utf8_and_parens() {
    let chinese_name = "季度(报告)\"v2\".pdf";
    let lit = format!("{{{}}}\r\n{chinese_name}", chinese_name.len());
    let structure = format!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 12 1 NIL NIL NIL)\
(\"APPLICATION\" \"PDF\" (\"NAME\" {lit}) NIL NIL \"BASE64\" 120000 NIL (\"ATTACHMENT\" (\"FILENAME\" {lit})) NIL) \
\"MIXED\" (\"BOUNDARY\" \"lit-bound\") NIL NIL)"
    );
    // Trailing `UID 42)` right before the closing parenthesis (Exchange, Cyrus, Coremail).
    let trailing_uid = format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 42)\r\n");
    let UntaggedBodyStructure::Structure(extracted) =
        bodystructure_response(trailing_uid.as_bytes(), 42).unwrap()
    else {
        panic!("trailing UID 42) must match");
    };
    assert_eq!(extracted, structure.as_bytes());

    // Prefix `UID 420` must NOT match UID 42.
    let wrong_uid = format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 420)\r\n");
    assert!(bodystructure_response(wrong_uid.as_bytes(), 42).is_err());

    let plan = partial_plan(&extracted).unwrap().unwrap();
    assert_eq!(plan.sections, ["HEADER", "1"]);
    let mut parts = HashMap::new();
    parts.insert(
        "HEADER".to_owned(),
        b"From: sender@example.test\r\nSubject: lit\r\nMessage-ID: <lit@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"lit-bound\"\r\n\r\n".to_vec(),
    );
    parts.insert("1".to_owned(), b"hello".to_vec());
    let raw = synthesize_partial(&plan, &parts).unwrap();
    let rendered = crate::mail::render::render_stored(&raw, "lit-msg", true).unwrap();
    let pdf = rendered
        .parts
        .iter()
        .find(|part| part.mime_type == "application/pdf")
        .unwrap();
    assert_eq!(pdf.filename.as_deref(), Some(chinese_name));
    assert_eq!(pdf.size, 90_000);
}

#[test]
fn bodystructure_keeps_related_inline_images_content_location_rfc2231_and_calendar_invites() {
    let ics = concat!(
        "BEGIN:VCALENDAR\r\n",
        "VERSION:2.0\r\n",
        "METHOD:REQUEST\r\n",
        "BEGIN:VEVENT\r\n",
        "UID:invite-407@example.test\r\n",
        "DTSTART:20261220T090000Z\r\n",
        "DTEND:20261220T100000Z\r\n",
        "SUMMARY:MailX Architecture Sync\r\n",
        "END:VEVENT\r\n",
        "END:VCALENDAR\r\n",
    );
    // 1.1: multipart/related with HTML + large relative-filename PNG (no CID) + Content-Location PNG.
    // 2: 32 KiB text/calendar attachment (<= 256 KiB, must NOT be deferred so L0 calendar cards render).
    // 3: 300 KiB oversized calendar attachment (> 256 KiB, deferred).
    // 4: 160 KiB PDF attachment with RFC 2231 `FILENAME*` (must stay unquoted so mail_parser decodes UTF-8).
    let structure = concat!(
        "((",
        "(\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 96 3 NIL NIL NIL NIL)",
        "(\"IMAGE\" \"PNG\" (\"NAME\" \"banner.png\") NIL NIL \"BASE64\" 24000 NIL NIL NIL NIL)",
        "\"RELATED\" (\"BOUNDARY\" \"rel-b\") NIL NIL)",
        "(\"IMAGE\" \"PNG\" NIL NIL NIL \"BASE64\" 24000 NIL NIL NIL \"assets/chart.png\")",
        "(\"TEXT\" \"CALENDAR\" (\"CHARSET\" \"utf-8\" \"METHOD\" \"REQUEST\") NIL NIL \"8BIT\" 32768 40 NIL (\"ATTACHMENT\" (\"FILENAME\" \"invite.ics\")) NIL NIL)",
        "(\"APPLICATION\" \"ICS\" (\"NAME\" \"huge.ics\") NIL NIL \"BASE64\" 300000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"huge.ics\")) NIL)",
        "(\"APPLICATION\" \"PDF\" NIL NIL NIL \"BASE64\" 160000 NIL (\"ATTACHMENT\" (\"FILENAME*\" \"UTF-8''%E6%8A%A5%E5%91%8A.pdf\")) NIL)",
        "\"MIXED\" (\"BOUNDARY\" \"mix-b\") NIL NIL)",
    );
    let plan = partial_plan(structure.as_bytes()).unwrap().unwrap();
    // Sections 1.1, 1.2 (inside multipart/related), 2 (Content-Location), and 3 (<=256 KiB .ics) stay non-deferred;
    // sections 4 (>256 KiB .ics) and 5 (160 KiB PDF) are deferred.
    assert_eq!(plan.sections, ["HEADER", "1.1", "1.2", "2", "3"]);

    let png_1x1_b64 = b"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    let mut parts = HashMap::new();
    parts.insert(
        "HEADER".to_owned(),
        b"From: sender@example.test\r\nSubject: invite\r\nMessage-ID: <rel@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix-b\"\r\n\r\n".to_vec(),
    );
    parts.insert(
        "1.1".to_owned(),
        b"<p>Hello <img src=\"banner.png\"> <img src=\"assets/chart.png\"></p>".to_vec(),
    );
    parts.insert("1.2".to_owned(), png_1x1_b64.to_vec());
    parts.insert("2".to_owned(), png_1x1_b64.to_vec());
    parts.insert("3".to_owned(), ics.as_bytes().to_vec());

    let raw = synthesize_partial(&plan, &parts).unwrap();
    let rendered = crate::mail::render::render_stored(&raw, "rel-msg", true).unwrap();

    // Both relative-filename (`banner.png` in multipart/related) and `Content-Location`
    // (`assets/chart.png` without NAME/FILENAME) resolve to `data-mailx-part` slots,
    // and the Content-Location part is marked inline rather than stubbed as an attachment.
    let html = rendered.sanitized_html.as_deref().unwrap();
    assert!(
        html.contains("data-mailx-part=\"3\"") && html.contains("data-mailx-part=\"4\""),
        "both multipart/related filename and Content-Location must resolve to part slots: {html}"
    );
    let chart_part = rendered
        .parts
        .iter()
        .find(|part| part.part_index == 4)
        .unwrap();
    assert!(chart_part.is_inline);

    // RFC 2231 `filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf` decodes to `报告.pdf`.
    let pdf_part = rendered
        .parts
        .iter()
        .find(|part| part.mime_type == "application/pdf")
        .unwrap();
    assert_eq!(pdf_part.filename.as_deref(), Some("报告.pdf"));
    assert_eq!(pdf_part.size, 120_000);

    // L0 `.ics` extraction works immediately on the partial cached MIME.
    let events = crate::mail::calendar::extract_ics_from_eml(&raw);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].title, "MailX Architecture Sync");
}

use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

async fn scripted_fetch(response: Vec<u8>, limits: Limits) -> Result<Option<Vec<u8>>, ImapError> {
    let (mut client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        let mut command = String::new();
        server.read_line(&mut command).await.unwrap();
        assert_eq!(command, "B1 UID FETCH 42 (UID BODY.PEEK[])\r\n");
        // Early rejection deliberately closes the receiving side.
        let _ = server.get_mut().write_all(&response).await;
    });
    let result = fetch(&mut client, "B1", 42, limits).await;
    drop(client);
    server.await.unwrap();
    result
}

fn response(body: &[u8], completion: &[u8]) -> Vec<u8> {
    let mut response = format!("* 7 FETCH (UID 42 BODY[] {{{}}}\r\n", body.len()).into_bytes();
    response.extend_from_slice(body);
    response.extend_from_slice(b")\r\n");
    response.extend_from_slice(completion);
    response
}

#[tokio::test]
async fn complete_message_is_binary_safe_and_uses_peek() {
    // CRLF, delimiters and fake tags inside a literal are not protocol syntax.
    let raw = b"Subject: test\r\n\r\n\0\xff)\r\nB1 OK fake\r\n{999999999999}\r\n";
    let fetched = scripted_fetch(response(raw, b"B1 OK done\r\n"), Limits::default())
        .await
        .unwrap();
    assert_eq!(fetched.as_deref(), Some(raw.as_slice()));
}

#[tokio::test]
async fn flag_updates_do_not_interrupt_body_fetch() {
    let mut reply = b"* 7 FETCH (UID 42 FLAGS (\\Seen))\r\n".to_vec();
    reply.extend(response(
        b"fixture",
        b"* 8 FETCH (FLAGS ())\r\n* 9 FETCH (UID 99 FLAGS (\\Flagged) MODSEQ (123))\r\nB1 OK\r\n",
    ));
    let fetched = scripted_fetch(reply, Limits::default()).await.unwrap();
    assert_eq!(fetched.as_deref(), Some(b"fixture".as_slice()));
}

#[tokio::test]
async fn notification_payload_limit_rejects_declaration_even_when_standard_body_limit_allows_it() {
    let limit = crate::mail::verification_code::MAX_EML_BYTES;
    let reply = format!("* 7 FETCH (UID 42 BODY[] {{{}}}\r\n", limit + 1);
    assert!(matches!(
        scripted_fetch(
            reply.into_bytes(),
            Limits {
                payload: limit,
                ..Limits::default()
            }
        )
        .await,
        Err(ImapError::TooLarge)
    ));
}

#[tokio::test]
async fn body_before_uid_is_supported_and_zero_length_is_not_missing() {
    let fetched = scripted_fetch(
        b"* 7 FETCH (BODY[] {0}\r\n UID 42)\r\nB1 OK\r\n".to_vec(),
        Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(fetched, Some(Vec::new()));
}

#[tokio::test]
async fn quoted_bodies_decode_imap_escapes() {
    let fetched = scripted_fetch(
        b"* 7 FETCH (UID 42 BODY[] \"a\\\"b\\\\c\")\r\nB1 OK\r\n".to_vec(),
        Limits::default(),
    )
    .await
    .unwrap();
    assert_eq!(fetched.as_deref(), Some(b"a\"b\\c".as_slice()));
    assert_eq!(
        scripted_fetch(
            b"* 7 FETCH (UID 42 BODY[] \"\")\r\nB1 OK\r\n".to_vec(),
            Limits::default(),
        )
        .await
        .unwrap(),
        Some(Vec::new())
    );
}

#[tokio::test]
async fn only_a_complete_tagged_ok_can_report_missing() {
    assert_eq!(
        scripted_fetch(b"* 0 EXISTS\r\nB1 OK\r\n".to_vec(), Limits::default())
            .await
            .unwrap(),
        None
    );
    for reply in [
        "",
        "B1 NO private-marker\r\n",
        "B1 BAD private-marker\r\n",
        "B2 OK\r\n",
        "* BYE private-marker\r\nB1 OK\r\n",
        "+ private-marker\r\n",
    ] {
        let error = scripted_fetch(reply.as_bytes().to_vec(), Limits::default())
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("private-marker"));
    }
}

#[tokio::test]
async fn partial_body_never_succeeds_without_matching_completion() {
    for completion in [
        b"".as_slice(),
        b"B1 NO private-marker\r\n",
        b"B1 BAD private-marker\r\n",
        b"B2 OK\r\n",
    ] {
        assert!(
            scripted_fetch(response(b"complete body", completion), Limits::default())
                .await
                .is_err()
        );
    }
    for reply in [
        "* 7 FETCH (UID 42 BODY[] {100}\r\ntruncated",
        "* 7 FETCH (UID 42 BODY[] {3}\r\nabc)",
        "* 7 FETCH (UID 42 BODY[] {3}\r\nabc)\nB1 OK\r\n",
    ] {
        assert!(
            scripted_fetch(reply.as_bytes().to_vec(), Limits::default())
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn rejects_wrong_missing_duplicate_uids_and_incomplete_sections() {
    for attributes in [
        "UID 41 BODY[] {3}\r\nabc",
        "BODY[] {3}\r\nabc",
        "UID 42 UID 42 BODY[] {3}\r\nabc",
        "UID 42 UID 43 BODY[] {3}\r\nabc",
        "UID 42 BODY[TEXT] {3}\r\nabc",
        "UID 42 BODY[]<0> {3}\r\nabc",
        "UID 42 BODY[] NIL",
        "UID 42 FLAGS (\\Seen)",
        "UID 42 BODY[] {3}\r\nabc BODY[] {3}\r\ndef",
        "UID 42 RFC822 {3}\r\nabc",
    ] {
        let reply = format!("* 7 FETCH ({attributes})\r\nB1 OK\r\n");
        assert!(
            scripted_fetch(reply.into_bytes(), Limits::default())
                .await
                .is_err(),
            "accepted invalid response attributes"
        );
    }
}

#[tokio::test]
async fn rejects_repeated_bodies_and_extra_fetches_other_than_flag_updates() {
    for second in [
        "* 7 FETCH (UID 42 BODY[] {3}\r\nabc)\r\n",
        "* 7 FETCH (UID 42 BODY[] {3}\r\ndef)\r\n",
        "* 8 FETCH (UID 43 BODY[] {3}\r\nabc)\r\n",
        "* 7 FETCH (UID 42 FLAGS (\\Seen) RFC822.SIZE 12)\r\n",
        "* 8 FETCH (UID 43 FLAGS (\\Seen) BODY[] {3}\r\nabc)\r\n",
    ] {
        let mut reply = response(b"abc", b"");
        reply.extend_from_slice(second.as_bytes());
        reply.extend_from_slice(b"B1 OK\r\n");
        assert!(scripted_fetch(reply, Limits::default()).await.is_err());
    }
}

#[tokio::test]
async fn rejects_huge_literal_declarations_without_reading_the_payload() {
    for declaration in [
        (MAX_MESSAGE_BYTES + 1).to_string(),
        "536870912".into(),
        "99999999999999999999999999999999999".into(),
    ] {
        let (mut client, server) = tokio::io::duplex(1024);
        let server = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut command = String::new();
            server.read_line(&mut command).await.unwrap();
            server
                .get_mut()
                .write_all(format!("* 7 FETCH (UID 42 BODY[] {{{declaration}}}\r\n").as_bytes())
                .await
                .unwrap();
            // No payload follows and the peer remains open. Waiting to allocate
            // or read the declared body would cause the test timeout to fail.
            std::future::pending::<()>().await;
        });
        assert_eq!(
            timeout(
                Duration::from_secs(1),
                fetch(&mut client, "B1", 42, Limits::default())
            )
            .await,
            Ok(Err(ImapError::TooLarge))
        );
        server.abort();
    }
}

#[tokio::test]
async fn actual_payload_is_bounded_independently_of_advertised_size() {
    let limits = Limits {
        payload: 7,
        ..Limits::default()
    };
    assert_eq!(
        scripted_fetch(response(b"12345678", b"B1 OK\r\n"), limits).await,
        Err(ImapError::TooLarge)
    );
    let fetched = scripted_fetch(response(b"1234567", b"B1 OK\r\n"), limits)
        .await
        .unwrap();
    assert_eq!(fetched.unwrap(), b"1234567");
}

#[tokio::test]
async fn cumulative_literals_share_a_single_payload_budget() {
    let limits = Limits {
        payload: 7,
        ..Limits::default()
    };
    let reply = b"* 7 FETCH (UID 42 BODY[] {4}\r\nabcd X-EXTRA {4}\r\nefgh)\r\nB1 OK\r\n";
    assert_eq!(
        scripted_fetch(reply.to_vec(), limits).await,
        Err(ImapError::TooLarge)
    );
}

#[tokio::test]
async fn protocol_lines_total_metadata_and_nesting_are_bounded() {
    assert!(
        scripted_fetch(
            b"* OK a very long response line\r\nB1 OK\r\n".to_vec(),
            Limits {
                line: 20,
                ..Limits::default()
            }
        )
        .await
        .is_err()
    );
    assert!(
        scripted_fetch(
            b"* 1 EXISTS\r\n* 1 EXISTS\r\n* 1 EXISTS\r\nB1 OK\r\n".to_vec(),
            Limits {
                control: 24,
                ..Limits::default()
            }
        )
        .await
        .is_err()
    );
    let reply = format!("* 7 FETCH (UID 42 BODYSTRUCTURE {}\r\n", "(".repeat(33));
    assert!(
        scripted_fetch(reply.into_bytes(), Limits::default())
            .await
            .is_err()
    );
}

#[test]
fn literals_inside_quotes_are_not_interpreted_as_lengths() {
    let mut nesting = 0;
    assert_eq!(
        literal_length(
            b"* 1 FETCH (UID 42 BODY[] \"text{9999}\")\r\n",
            &mut nesting
        )
        .unwrap(),
        None
    );
    assert_eq!(nesting, 0);
    assert_eq!(
        literal_length(b"B1 OK note {9999}\r\n", &mut nesting).unwrap(),
        None
    );
}

#[test]
fn timeout_budget_grows_from_thirty_seconds_to_ten_minutes() {
    assert_eq!(COMMAND_TIMEOUT, Duration::from_secs(30));
    assert_eq!(body_timeout(Some(0)), COMMAND_TIMEOUT);
    assert_eq!(body_timeout(Some(30 * 64 * 1024)), COMMAND_TIMEOUT);
    assert_eq!(
        body_timeout(Some(30 * 64 * 1024 + 1)),
        Duration::from_secs(31)
    );
    assert_eq!(
        body_timeout(Some(120 * 64 * 1024)),
        Duration::from_secs(120)
    );
    assert_eq!(body_timeout(Some(100 * 1024 * 1024)), MAX_BODY_TIMEOUT);
    assert_eq!(body_timeout(Some(u64::MAX)), MAX_BODY_TIMEOUT);
    assert_eq!(body_timeout(None), MAX_BODY_TIMEOUT);
}

fn login() -> ImapLogin {
    ImapLogin {
        host: "imap.example.test".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: "fixture@example.test".into(),
        credential: crate::imap::ProtocolCredential::Password(crate::secrets::SecretValue::new(
            "synthetic-password".into(),
        )),
        trusted_certificate: None,
    }
}

async fn command(reader: &mut BufReader<tokio::io::DuplexStream>, expected: &str) -> String {
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    let (tag, actual) = line.trim_end().split_once(' ').unwrap();
    assert!(actual.starts_with(expected));
    tag.to_owned()
}

async fn authenticated_peer(reader: &mut BufReader<tokio::io::DuplexStream>) {
    reader.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
    let tag = command(reader, "LOGIN").await;
    reader
        .get_mut()
        .write_all(format!("{tag} OK\r\n").as_bytes())
        .await
        .unwrap();
    let tag = command(reader, "CAPABILITY").await;
    reader
        .get_mut()
        .write_all(format!("* CAPABILITY IMAP4rev1\r\n{tag} OK\r\n").as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn handoff_preserves_unsolicited_bytes_queued_after_examine() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE \"INBOX\"").await;
        server
            .get_mut()
            .write_all(
                format!("* OK [UIDVALIDITY 123]\r\n{tag} OK [READ-ONLY]\r\n* 3 EXISTS\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[])").await;
        server
            .get_mut()
            .write_all(&response(b"fixture", format!("{tag} OK\r\n").as_bytes()))
            .await
            .unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    assert_eq!(session.examine("INBOX").await.unwrap().uid_validity, 123);
    assert_eq!(
        session.fetch_message(42, Some(7)).await.unwrap(),
        Some(b"fixture".to_vec())
    );
    server.await.unwrap();
}

#[tokio::test]
async fn malicious_literal_after_examine_is_not_lost_in_library_read_ahead() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(
                format!("* OK [UIDVALIDITY 123]\r\n{tag} OK [READ-ONLY]\r\n* 7 FETCH (UID 42 BODY[] {{536870912}}\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        command(&mut server, "UID FETCH").await;
        std::future::pending::<()>().await;
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(1), session.fetch_message(42, None)).await,
        Ok(Err(ImapError::TooLarge))
    );
    server.abort();
}

#[tokio::test]
async fn malicious_literal_during_authentication_is_rejected_before_allocation() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
        command(&mut server, "LOGIN").await;
        server
            .get_mut()
            .write_all(b"* 7 FETCH (UID 42 BODY[] {536870912}\r\n")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let result = timeout(
        Duration::from_secs(1),
        test_body_session(Box::new(client), &login()),
    )
    .await;
    assert!(matches!(result, Ok(Err(ImapError::TooLarge))));
    server.abort();
}

#[tokio::test]
async fn malicious_literal_during_examine_retains_the_size_failure_code() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(b"* 7 FETCH (UID 42 BODY[] {536870912}\r\n")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(1), session.examine("INBOX")).await,
        Ok(Err(ImapError::TooLarge))
    );
    server.abort();
}

#[tokio::test]
async fn known_oversize_message_sends_no_fetch() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let mut remaining = Vec::new();
        server.read_to_end(&mut remaining).await.unwrap();
        assert!(remaining.is_empty());
    });
    let session = test_body_session(Box::new(client), &login()).await.unwrap();
    assert_eq!(
        session
            .fetch_message(42, Some(MAX_MESSAGE_BYTES as u64 + 1))
            .await,
        Err(ImapError::TooLarge)
    );
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn fetch_timeout_uses_the_extended_size_budget() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "UID FETCH").await;
        tokio::time::sleep(Duration::from_secs(31)).await;
        server
            .get_mut()
            .write_all(&response(b"fixture", format!("{tag} OK\r\n").as_bytes()))
            .await
            .unwrap();
    });
    let session = test_body_session(Box::new(client), &login()).await.unwrap();
    assert_eq!(
        session
            .fetch_message(42, Some(60 * 64 * 1024))
            .await
            .unwrap(),
        Some(b"fixture".to_vec())
    );
    server.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn unknown_size_has_a_ten_minute_hard_timeout() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        command(&mut server, "UID FETCH").await;
        std::future::pending::<()>().await;
    });
    let session = test_body_session(Box::new(client), &login()).await.unwrap();
    let started = tokio::time::Instant::now();
    assert_eq!(
        session.fetch_message(42, None).await,
        Err(ImapError::Timeout)
    );
    assert_eq!(started.elapsed(), MAX_BODY_TIMEOUT);
    server.abort();
}

#[tokio::test]
async fn body_connection_honors_proxy_route_without_direct_fallback() {
    use crate::accounts::types::ProxyKind;
    use crate::net::{NetError, ProxyRoute};
    use tokio::net::TcpListener;

    let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let route = NetRoute {
        image_proxy_dns: false,
        proxy: Some(ProxyRoute {
            kind: ProxyKind::HttpConnect,
            host: "127.0.0.1".into(),
            port: proxy.local_addr().unwrap().port(),
            auth: None,
        }),
        ..NetRoute::default()
    };
    let mut login = login();
    login.host = "127.0.0.1".into();
    login.port = target.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = proxy.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(socket.read_u8().await.unwrap());
            assert!(request.len() < 4096);
        }
        socket
            .write_all(b"HTTP/1.1 403 private-server-marker\r\n\r\n")
            .await
            .unwrap();
    });
    let error = match open_body_session(&route, &login).await {
        Ok(_) => panic!("a rejected body route must not connect"),
        Err(error) => error,
    };
    assert!(matches!(error, ImapError::Net(NetError::Proxy(_))));
    assert!(!error.to_string().contains("private-server-marker"));
    server.await.unwrap();
    assert!(matches!(
        target.into_std().unwrap().accept(),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

#[tokio::test(start_paused = true)]
async fn examine_keeps_its_thirty_second_command_budget() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        command(&mut server, "EXAMINE").await;
        std::future::pending::<()>().await;
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    let started = tokio::time::Instant::now();
    assert_eq!(session.examine("INBOX").await, Err(ImapError::Timeout));
    assert_eq!(started.elapsed(), COMMAND_TIMEOUT);
    server.abort();
}

#[tokio::test]
async fn short_command_tags_interoperate_with_servers_that_limit_tag_echoes() {
    let (client, server) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 123]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[])").await;
        // A real provider returned a 15-byte completion tag for the previous
        // UUID-length tag. Keep exact completion validation; send a short tag.
        let echoed: String = tag.chars().take(15).collect();
        server
            .get_mut()
            .write_all(&response(b"fixture", format!("{echoed} OK\r\n").as_bytes()))
            .await
            .unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    assert_eq!(
        session.fetch_message(42, Some(7)).await.unwrap(),
        Some(b"fixture".to_vec())
    );
    server.await.unwrap();
}

#[tokio::test]
async fn body_guard_preserves_provider_policy_at_every_negative_response_phase() {
    for failed in ["LOGIN", "CAPABILITY", "ID", "EXAMINE", "UID FETCH"] {
        let (client, server) = tokio::io::duplex(16 * 1024);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            server.get_mut().write_all(b"* OK ready\r\n").await.unwrap();
            for (expected, success) in [
                ("LOGIN", "{tag} OK\r\n"),
                ("CAPABILITY", "* CAPABILITY IMAP4rev1 ID\r\n{tag} OK\r\n"),
                ("ID", "* ID NIL\r\n{tag} OK\r\n"),
                (
                    "EXAMINE",
                    "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] x\r\n{tag} OK\r\n",
                ),
                ("UID FETCH", ""),
            ] {
                let tag = command(&mut server, expected).await;
                let reply = if expected == failed {
                    "{tag} NO Unsafe Login. Please contact kefu@188.com for help private-marker\r\n"
                } else {
                    success
                };
                server
                    .get_mut()
                    .write_all(reply.replace("{tag}", &tag).as_bytes())
                    .await
                    .unwrap();
                if expected == failed {
                    return;
                }
            }
        });
        let result = async {
            let mut session = test_body_session(Box::new(client), &login()).await?;
            session.examine("INBOX").await?;
            session.fetch_message(42, None).await
        }
        .await;
        assert_eq!(result, Err(ImapError::ProviderPolicy), "{failed}");
        peer.await.unwrap();
    }
}

#[tokio::test]
async fn policy_text_inside_message_literals_is_ordinary_mail_content() {
    let raw = b"Subject: Unsafe Login. Please contact kefu@188.com for help\r\n\r\n* NO Unsafe Login. Please contact kefu@188.com for help\r\n";
    let (client, server) = tokio::io::duplex(16 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* 1 EXISTS\r\n* OK [UIDVALIDITY 7] x\r\n{tag} OK\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH").await;
        let mut reply = format!("* 1 FETCH (UID 42 BODY[] {{{}}}\r\n", raw.len()).into_bytes();
        reply.extend_from_slice(raw);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    assert_eq!(
        session.fetch_message(42, None).await.unwrap(),
        Some(raw.to_vec())
    );
    peer.await.unwrap();
}

#[tokio::test]
async fn unparseable_untagged_bodystructure_drains_completion_before_same_session_fallback() {
    let raw = b"Subject: fallback\r\n\r\ncomplete fallback body\r\n";
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODYSTRUCTURE)").await;
        // Untagged BODYSTRUCTURE carries a wrong UID, which bodystructure_response
        // rejects, followed by another unsolicited line and the tagged OK.
        server
            .get_mut()
            .write_all(
                format!(
                    "* 1 FETCH (UID 999 BODYSTRUCTURE (\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 5 1))\r\n* 2 EXISTS\r\n{tag} OK done\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[])").await;
        server
            .get_mut()
            .write_all(&response(raw, format!("{tag} OK\r\n").as_bytes()))
            .await
            .unwrap();
    });

    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let fetched = session
        .fetch_message_content_reusing(42, Some(300 * 1024), true, false)
        .await
        .unwrap()
        .unwrap();
    assert!(!fetched.is_partial);
    assert_eq!(fetched.raw, raw);
    assert!(session.is_body_reusable());
    peer.await.unwrap();
}

#[tokio::test]
async fn mid_stream_section_protocol_error_poisons_session_and_requests_fresh_fallback() {
    let structure = concat!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 12 1 NIL NIL NIL)",
        "(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" 120000 NIL (\"ATTACHMENT\" (\"FILENAME\" \"big.pdf\")) NIL)",
        "\"MIXED\" (\"BOUNDARY\" \"b\") NIL NIL)"
    );
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODYSTRUCTURE)").await;
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (BODYSTRUCTURE {structure} UID 42)\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let tag = command(
            &mut server,
            "UID FETCH 42 (UID BODY.PEEK[HEADER] BODY.PEEK[1])",
        )
        .await;
        // Mid-stream unrequested section BODY[2] before BODY[1] and before tagged OK!
        // The client MUST NOT send BODY.PEEK[] on this un-drained connection.
        server
            .get_mut()
            .write_all(
                format!(
                    "* 1 FETCH (UID 42 BODY[2] {{4}}\r\njunk)\r\n* 1 FETCH (UID 42 BODY[1] {{5}}\r\nhello)\r\n{tag} OK\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut unexpected = String::new();
        let bytes = server.read_line(&mut unexpected).await.unwrap_or(0);
        assert_eq!(
            bytes, 0,
            "poisoned session must not issue fallback on same stream: {unexpected}"
        );
    });

    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let err = session
        .fetch_message_content_reusing(42, Some(300 * 1024), true, false)
        .await
        .err()
        .expect("mid-stream section protocol error must fail");
    assert_eq!(err, ContentFetchError::FallbackFreshSession);
    assert!(!session.is_body_reusable());
    drop(session);
    peer.await.unwrap();
}

#[tokio::test]
async fn section_fetch_requests_only_the_named_section() {
    let payload = b"UERGIGRhdGE=";
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[1.2])").await;
        let mut reply =
            format!("* 1 FETCH (UID 42 BODY[1.2] {{{}}}\r\n", payload.len()).into_bytes();
        reply.extend_from_slice(payload);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let section = session
        .fetch_section(42, "1.2", Some(payload.len() as u64))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(section, payload);
    assert!(session.is_body_reusable());
    peer.await.unwrap();
}

#[tokio::test]
async fn fetch_section_streaming_validates_trailing_uid_and_accepts_quoted_replies() {
    let payload = b"UERGIGRhdGE=";

    // 1. Valid trailing UID after the literal succeeds.
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[1.2])").await;
        let mut reply = format!("* 1 FETCH (BODY[1.2] {{{}}}\r\n", payload.len()).into_bytes();
        reply.extend_from_slice(payload);
        reply.extend_from_slice(format!(" UID 42)\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let mut out = Vec::new();
    session
        .fetch_section_streaming(42, "1.2", Some(payload.len() as u64), &mut out)
        .await
        .unwrap();
    assert_eq!(out, payload);
    assert!(session.is_body_reusable());
    peer.await.unwrap();

    // 2. Mismatched trailing UID after the literal is rejected with Protocol.
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[1.2])").await;
        let mut reply = format!("* 1 FETCH (BODY[1.2] {{{}}}\r\n", payload.len()).into_bytes();
        reply.extend_from_slice(payload);
        reply.extend_from_slice(format!(" UID 999)\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let mut out = Vec::new();
    let err = session
        .fetch_section_streaming(42, "1.2", Some(payload.len() as u64), &mut out)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        SectionStreamError::Imap(ImapError::Protocol(_))
    ));
    assert!(!session.is_body_reusable());
    peer.await.unwrap();

    // 3. Non-literal quoted BODY[section] response (including empty "") succeeds.
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODY.PEEK[1.2])").await;
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (UID 42 BODY[1.2] \"UERGIGRhdGE=\")\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let mut out = Vec::new();
    session
        .fetch_section_streaming(42, "1.2", Some(payload.len() as u64), &mut out)
        .await
        .unwrap();
    assert_eq!(out, payload);
    assert!(session.is_body_reusable());
    peer.await.unwrap();
}

#[test]
fn root_leaf_deferred_attachment_without_disposition_preserves_estimated_size() {
    let structure =
        r#"("APPLICATION" "PDF" ("NAME" "single.pdf") NIL NIL "BASE64" 120000 NIL NIL NIL)"#;
    let plan = partial_plan(structure.as_bytes()).unwrap().unwrap();
    assert_eq!(plan.sections, ["HEADER"]);

    let mut parts = HashMap::new();
    parts.insert(
        "HEADER".to_owned(),
        b"From: sender@example.test\r\nSubject: Single attachment\r\nMIME-Version: 1.0\r\nContent-Type: application/pdf; name=\"single.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n".to_vec(),
    );
    let raw = synthesize_partial(&plan, &parts).unwrap();
    let header_text = String::from_utf8_lossy(&raw);
    assert!(
        header_text.contains("Content-Disposition: attachment"),
        "root leaf deferred attachment must synthesize Content-Disposition: attachment"
    );
    let rendered = crate::mail::render::render_stored(&raw, "single-leaf", true).unwrap();
    let attachment = rendered
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("single.pdf"))
        .expect("single-part deferred attachment must appear in rendered parts");
    assert_eq!(attachment.size, 90_000);
}

#[test]
fn synthesize_partial_rejects_header_and_bodystructure_boundary_mismatch() {
    let structure = concat!(
        r#"(("TEXT" "PLAIN" ("CHARSET" "utf-8") NIL NIL "8BIT" 12 1 NIL NIL NIL)"#,
        r#"("APPLICATION" "PDF" ("NAME" "big.pdf") NIL NIL "BASE64" 120000 NIL ("ATTACHMENT" ("FILENAME" "big.pdf")) NIL)"#,
        r#""MIXED" ("BOUNDARY" "expected-boundary") NIL NIL)"#
    );
    let plan = partial_plan(structure.as_bytes()).unwrap().unwrap();
    let mut parts = HashMap::new();
    parts.insert(
        "HEADER".to_owned(),
        b"From: sender@example.test\r\nSubject: Mismatch\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"different-boundary\"\r\n\r\n".to_vec(),
    );
    parts.insert("1".to_owned(), b"hello".to_vec());
    assert!(matches!(
        synthesize_partial(&plan, &parts),
        Err(ImapError::Protocol(_))
    ));
}

#[tokio::test]
async fn non_synchronizing_literal_plus_is_accepted_on_body_session() {
    let structure = concat!(
        "((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"8BIT\" 17 1 NIL NIL NIL)",
        "(\"APPLICATION\" \"PDF\" (\"NAME\" \"big.pdf\") NIL NIL \"BASE64\" 120000 NIL (\"ATTACHMENT\" (\"FILENAME\" {7+}\r\nbig.pdf)) NIL)",
        "\"MIXED\" (\"BOUNDARY\" \"plus-b\") NIL NIL)"
    );
    let header = b"From: sender@example.test\r\nSubject: Literal plus\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"plus-b\"\r\n\r\n";
    let body_text = b"literal plus body";
    let (client, server) = tokio::io::duplex(32 * 1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        authenticated_peer(&mut server).await;
        let tag = command(&mut server, "EXAMINE").await;
        server
            .get_mut()
            .write_all(format!("* OK [UIDVALIDITY 7]\r\n{tag} OK [READ-ONLY]\r\n").as_bytes())
            .await
            .unwrap();
        let tag = command(&mut server, "UID FETCH 42 (UID BODYSTRUCTURE)").await;
        server
            .get_mut()
            .write_all(
                format!("* 1 FETCH (UID 42 BODYSTRUCTURE {structure})\r\n{tag} OK\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let tag = command(
            &mut server,
            "UID FETCH 42 (UID BODY.PEEK[HEADER] BODY.PEEK[1])",
        )
        .await;
        let mut reply =
            format!("* 1 FETCH (UID 42 BODY[HEADER] {{{}}}\r\n", header.len()).into_bytes();
        reply.extend_from_slice(header);
        reply.extend_from_slice(format!(" BODY[1] {{{}}}\r\n", body_text.len()).as_bytes());
        reply.extend_from_slice(body_text);
        reply.extend_from_slice(format!(")\r\n{tag} OK\r\n").as_bytes());
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let mut session = test_body_session(Box::new(client), &login()).await.unwrap();
    session.examine("INBOX").await.unwrap();
    let fetched = session
        .fetch_message_content_reusing(42, Some(300 * 1024), true, false)
        .await
        .unwrap()
        .unwrap();
    assert!(fetched.is_partial);
    let rendered = crate::mail::render::render_stored(&fetched.raw, "literal-plus", true).unwrap();
    assert_eq!(rendered.plain_text.as_deref(), Some("literal plus body"));
    assert!(
        rendered
            .parts
            .iter()
            .any(|part| part.filename.as_deref() == Some("big.pdf") && part.size == 90_000)
    );
    assert!(session.is_body_reusable());
    peer.await.unwrap();
}
