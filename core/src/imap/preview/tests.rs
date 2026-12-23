use super::*;

use tokio::io::AsyncBufReadExt;

async fn scripted_fetch(
    uids: &[u32],
    response: Vec<u8>,
) -> Result<Vec<(u32, PartialFetch)>, ImapError> {
    scripted_sized(uids, &vec![None; uids.len()], response).await
}

async fn scripted_sized(
    uids: &[u32],
    sizes: &[Option<u64>],
    response: Vec<u8>,
) -> Result<Vec<(u32, PartialFetch)>, ImapError> {
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let set = uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let expected = command(TAG, &set);
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        let mut line = String::new();
        server.read_line(&mut line).await.unwrap();
        assert_eq!(line, expected);
        let _ = server.get_mut().write_all(&response).await;
    });
    let result = fetch(&mut client, uids, limits(sizes), false).await;
    drop(client);
    server.await.unwrap();
    result
}

fn message_with_text_section(uid: u32, header: &[u8], section: &str, text: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "* {uid} FETCH (UID {uid} BODY[HEADER] {{{}}}\r\n",
        header.len()
    )
    .into_bytes();
    response.extend_from_slice(header);
    response.extend_from_slice(format!(" {section} {{{}}}\r\n", text.len()).as_bytes());
    response.extend_from_slice(text);
    response.extend_from_slice(b")\r\n");
    response
}

fn message(uid: u32, header: &[u8], text: &[u8]) -> Vec<u8> {
    message_with_text_section(uid, header, "BODY[TEXT]<0>", text)
}

fn message_full_text(uid: u32, header: &[u8], text: &[u8]) -> Vec<u8> {
    message_with_text_section(uid, header, "BODY[TEXT]", text)
}

fn done(reply: &str) -> Vec<u8> {
    format!("{TAG} {reply}\r\n").into_bytes()
}

#[test]
fn command_is_a_single_peek_partial_fetch() {
    assert_eq!(
        command(TAG, "3,7,12"),
        "MAILXPREV UID FETCH 3,7,12 (UID BODY.PEEK[HEADER] BODY.PEEK[TEXT]<0.16384>)\r\n"
    );
}

#[tokio::test]
async fn full_rfc5322_header_with_base64_body_extracts_decoded_preview() {
    let header = concat!(
        "From: notice@example.invalid\r\n",
        "Subject: Notice\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html;charset=UTF-8\r\n",
        "Content-Transfer-Encoding: base64\r\n",
        "\r\n"
    )
    .as_bytes();
    // "42284随机短信验证码，请勿泄露" in UTF-8 Base64.
    let body = b"NDIyODTpmo/mnLrnn63kv6Hpqozor4HnoIHvvIzor7fli7/ms4TpnLI=";
    let mut response = message(11, header, body);
    response.extend(done("OK"));
    let fetched = scripted_fetch(&[11], response).await.unwrap();
    let [(11, PartialFetch::Data { header, text })] = fetched.as_slice() else {
        panic!("unexpected fetch result: {fetched:?}");
    };
    assert_eq!(
        crate::mail::preview::extract(header, text),
        crate::mail::preview::PreviewText::Text("42284随机短信验证码，请勿泄露".into())
    );
}

#[tokio::test]
async fn batch_is_collected_per_uid_and_missing_uids_are_absent() {
    let mut response = message(3, b"Content-Type: text/plain\r\n\r\n", b"first body");
    response.extend(message(
        7,
        b"\r\n",
        b"\0\xffbinary)\r\nMAILXPREV OK fake\r\n",
    ));
    response.extend(b"* 3 EXISTS\r\n");
    response.extend(done("OK done"));
    let fetched = scripted_fetch(&[3, 7, 12], response).await.unwrap();
    assert_eq!(
        fetched,
        [
            (
                3,
                PartialFetch::Data {
                    header: b"Content-Type: text/plain\r\n\r\n".to_vec(),
                    text: b"first body".to_vec()
                }
            ),
            (
                7,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: b"\0\xffbinary)\r\nMAILXPREV OK fake\r\n".to_vec()
                }
            ),
        ]
    );
}

#[tokio::test]
async fn nil_and_quoted_sections_are_decoded() {
    // Also confirms classify tolerates servers echoing HEADER.FIELDS as well as HEADER.
    let response = [
        b"* 1 FETCH (UID 4 BODY[HEADER.FIELDS (CONTENT-TYPE)] \"a\\\"b\" BODY[TEXT]<0> NIL)\r\n"
            .to_vec(),
        done("OK"),
    ]
    .concat();
    assert_eq!(
        scripted_fetch(&[4], response).await.unwrap(),
        [(
            4,
            PartialFetch::Data {
                header: b"a\"b".to_vec(),
                text: Vec::new()
            }
        )]
    );
}

#[tokio::test]
async fn a_literal_longer_than_requested_is_truncated_locally() {
    // A server that ignored `<0.n>` and sent the whole text.
    let mut long = vec![b'x'; PREVIEW_BYTES as usize];
    long.extend(vec![b'y'; 40 * 1024]);
    let mut response = message(5, b"\r\n", &long);
    response.extend(message(6, b"\r\n", b"fine"));
    response.extend(done("OK"));
    let fetched = scripted_sized(&[5, 6], &[Some(50_000), Some(300)], response)
        .await
        .unwrap();
    let (5, PartialFetch::Data { text, .. }) = &fetched[0] else {
        panic!("{:?}", fetched[0]);
    };
    assert_eq!(text, &vec![b'x'; PREVIEW_BYTES as usize]);
    assert!(matches!(fetched[1], (6, PartialFetch::Data { .. })));
}

#[tokio::test]
async fn a_literal_beyond_the_fallback_cap_is_oversized() {
    let size = PREVIEW_FALLBACK_BYTES + 1;
    let long = vec![b'x'; size as usize];
    let mut response = message(5, b"\r\n", &long);
    response.extend(message(6, b"\r\n", b"fine"));
    response.extend(done("OK"));
    // The stored sizes claim less than was sent, so the budget still admits it.
    let fetched = scripted_sized(&[5, 6], &[None, Some(300)], response)
        .await
        .unwrap();
    assert_eq!(fetched[0], (5, PartialFetch::Oversized));
    assert!(matches!(fetched[1], (6, PartialFetch::Data { .. })));
}

#[tokio::test]
async fn a_single_huge_reply_exceeds_its_own_budget() {
    let long = vec![b'x'; 3 * PREVIEW_FALLBACK_BYTES as usize];
    let response = [message(5, b"\r\n", &long), done("OK")].concat();
    assert!(matches!(
        scripted_sized(&[5], &[Some(3 * PREVIEW_FALLBACK_BYTES)], response).await,
        Err(ImapError::TooLarge)
    ));
}

#[test]
fn the_budget_follows_the_batch_sizes() {
    let slack = |sizes: &[Option<u64>]| limits(sizes).payload;
    let one = slack(&[Some(1000)]);
    assert_eq!(one, 1000 + HEADER_LIMIT + PAYLOAD_SLACK);
    // Capped per message; unknown counts as the cap.
    assert_eq!(
        slack(&[Some(u64::MAX), None, Some(10)]),
        2 * PREVIEW_FALLBACK_BYTES as usize + 10 + 3 * HEADER_LIMIT + PAYLOAD_SLACK
    );
}

#[tokio::test]
async fn flag_updates_do_not_interrupt_preview_fetch() {
    let mut response = b"* 1 FETCH (UID 3 FLAGS (\\Seen))\r\n".to_vec();
    response.extend(message(3, b"Content-Type: text/plain\r\n\r\n", b"first"));
    response.extend(b"* 2 FETCH (FLAGS ())\r\n");
    response.extend(b"* 9 FETCH (UID 99 FLAGS (\\Flagged) MODSEQ (123))\r\n");
    response.extend(
        b"* 7 FETCH (UID 7 FLAGS (\\Seen) BODY[HEADER] {2}\r\n\r\n BODY[TEXT]<0> {6}\r\nsecond)\r\n",
    );
    response.extend(b"* 7 FETCH (UID 7 FLAGS (\\Seen))\r\n");
    response.extend(done("OK"));
    let fetched = scripted_fetch(&[3, 7], response).await.unwrap();
    assert_eq!(
        fetched,
        [
            (
                3,
                PartialFetch::Data {
                    header: b"Content-Type: text/plain\r\n\r\n".to_vec(),
                    text: b"first".to_vec(),
                }
            ),
            (
                7,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: b"second".to_vec(),
                }
            ),
        ]
    );
}

#[tokio::test]
async fn flag_updates_without_preview_data_leave_requested_uids_absent() {
    let response = [
        b"* 1 FETCH (UID 5 FLAGS (\\Seen))\r\n".to_vec(),
        b"* 9 FETCH (UID 99 FLAGS (\\Flagged))\r\n".to_vec(),
        done("OK"),
    ]
    .concat();
    assert_eq!(scripted_fetch(&[5], response).await.unwrap(), Vec::new());
}

#[tokio::test]
async fn full_body_text_without_partial_origin_is_truncated_or_marked_oversized() {
    let mut long = vec![b'x'; PREVIEW_BYTES as usize];
    long.extend(vec![b'y'; 40 * 1024]);
    let oversized = vec![b'z'; PREVIEW_FALLBACK_BYTES as usize + 1];
    let mut response = message_full_text(5, b"\r\n", &long);
    response.extend(message_full_text(6, b"\r\n", b"fine"));
    response.extend(b"* 7 FETCH (UID 7 BODY[HEADER] {2}\r\n\r\n BODY[TEXT] NIL)\r\n");
    response.extend(message_full_text(8, b"\r\n", &oversized));
    response.extend(done("OK"));
    let fetched = scripted_sized(
        &[5, 6, 7, 8],
        &[Some(50_000), Some(300), Some(100), None],
        response,
    )
    .await
    .unwrap();
    assert_eq!(
        fetched,
        [
            (
                5,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: vec![b'x'; PREVIEW_BYTES as usize],
                }
            ),
            (
                6,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: b"fine".to_vec(),
                }
            ),
            (
                7,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: Vec::new(),
                }
            ),
            (8, PartialFetch::Oversized),
        ]
    );
}

#[tokio::test]
async fn unrequested_duplicate_or_foreign_data_is_a_protocol_error() {
    for response in [
        [message(9, b"\r\n", b"x"), done("OK")].concat(),
        [
            message(5, b"\r\n", b"x"),
            message(5, b"\r\n", b"y"),
            done("OK"),
        ]
        .concat(),
        [
            b"* 1 FETCH (UID 5 BODY[] {1}\r\nx)\r\n".to_vec(),
            done("OK"),
        ]
        .concat(),
        [b"* 1 FETCH (UID 5)\r\n".to_vec(), done("OK")].concat(),
        [
            b"* 1 FETCH (UID 5 FLAGS (\\Seen) RFC822.SIZE 12)\r\n".to_vec(),
            done("OK"),
        ]
        .concat(),
        [
            b"* 2 FETCH (UID 9 FLAGS (\\Seen) BODY[HEADER] \"\" BODY[TEXT]<0> {1}\r\nx)\r\n"
                .to_vec(),
            done("OK"),
        ]
        .concat(),
        [
            b"* 1 FETCH (UID 5 BODY[HEADER] \"\" BODY[TEXT]<16> {1}\r\nx)\r\n".to_vec(),
            done("OK"),
        ]
        .concat(),
        [
            b"* 1 FETCH (UID 5 BODY[HEADER]<0> \"\" BODY[TEXT]<0> {1}\r\nx)\r\n".to_vec(),
            done("OK"),
        ]
        .concat(),
        [
            b"* 1 FETCH (UID 5 BODY[HEADER] \"\" BODY[TEXT]<0> {1}\r\nx BODY[TEXT] {1}\r\ny)\r\n"
                .to_vec(),
            done("OK"),
        ]
        .concat(),
    ] {
        let error = scripted_fetch(&[5], response).await.unwrap_err();
        assert!(matches!(error, ImapError::Protocol(_)), "{error:?}");
    }
}

#[tokio::test]
async fn rejection_and_missing_completion_are_errors() {
    assert!(matches!(
        scripted_fetch(&[5], done("NO private-marker")).await,
        Err(ImapError::Rejected)
    ));
    assert!(scripted_fetch(&[5], Vec::new()).await.is_err());
    assert!(scripted_fetch(&[5], b"+ go\r\n".to_vec()).await.is_err());
}

#[tokio::test]
async fn a_declaration_beyond_the_batch_budget_is_rejected_before_reading() {
    let response = [
        b"* 1 FETCH (UID 5 BODY[TEXT]<0> {999999999}\r\n".to_vec(),
        done("OK"),
    ]
    .concat();
    assert!(matches!(
        scripted_fetch(&[5], response).await,
        Err(ImapError::TooLarge)
    ));
}

#[tokio::test]
async fn compound_broken_splits_previews_into_comma_free_contiguous_runs() {
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let expected0 = command("MAILXPREV0", "3");
    let expected1 = command("MAILXPREV1", "7:8");
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        let mut line = String::new();
        server.read_line(&mut line).await.unwrap();
        assert_eq!(line, expected0);
        let mut reply0 = message(3, b"Content-Type: text/plain\r\n\r\n", b"three");
        reply0.extend_from_slice(b"MAILXPREV0 OK done\r\n");
        server.get_mut().write_all(&reply0).await.unwrap();

        line.clear();
        server.read_line(&mut line).await.unwrap();
        assert_eq!(line, expected1);
        let mut reply1 = message(7, b"\r\n", b"seven");
        reply1.extend(message(8, b"\r\n", b"eight"));
        reply1.extend_from_slice(b"MAILXPREV1 OK done\r\n");
        server.get_mut().write_all(&reply1).await.unwrap();
    });
    let fetched = fetch(&mut client, &[8, 3, 7], limits(&[None, None, None]), true)
        .await
        .unwrap();
    drop(client);
    server.await.unwrap();
    assert_eq!(
        fetched,
        [
            (
                3,
                PartialFetch::Data {
                    header: b"Content-Type: text/plain\r\n\r\n".to_vec(),
                    text: b"three".to_vec(),
                }
            ),
            (
                7,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: b"seven".to_vec(),
                }
            ),
            (
                8,
                PartialFetch::Data {
                    header: b"\r\n".to_vec(),
                    text: b"eight".to_vec(),
                }
            ),
        ]
    );

    // Even a single contiguous multi-UID run must use range syntax (`3:4`) without commas.
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let expected = command("MAILXPREV0", "3:4");
    let server = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        let mut line = String::new();
        server.read_line(&mut line).await.unwrap();
        assert_eq!(line, expected);
        let mut reply = message(3, b"\r\n", b"a");
        reply.extend(message(4, b"\r\n", b"b"));
        reply.extend_from_slice(b"MAILXPREV0 OK done\r\n");
        server.get_mut().write_all(&reply).await.unwrap();
    });
    let fetched = fetch(&mut client, &[3, 4], limits(&[None, None]), true)
        .await
        .unwrap();
    drop(client);
    server.await.unwrap();
    assert_eq!(fetched.len(), 2);
}
