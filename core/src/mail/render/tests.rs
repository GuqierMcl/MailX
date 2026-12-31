use base64::{Engine, engine::general_purpose::STANDARD};

use super::*;

// Independently generated PNG: a 1×1 red RGB pixel, zlib stream and CRCs.
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

fn email(content_type: &str, body: &str) -> Vec<u8> {
    format!("MIME-Version: 1.0\r\nContent-Type: {content_type}\r\n\r\n{body}").into_bytes()
}

fn rendered_html(body: &str) -> Rendered {
    render(&email("text/html; charset=utf-8", body), "owner").unwrap()
}

#[test]
fn plain_text_is_escaped_never_parsed_as_markup() {
    let result = render(
        &email(
            "text/plain; charset=utf-8",
            "正文 <b>literal</b> & <script>x()</script>",
        ),
        "owner",
    )
    .unwrap();
    assert_eq!(
        result.plain_text.as_deref(),
        Some("正文 <b>literal</b> & <script>x()</script>")
    );
    let html = result.sanitized_html.unwrap();
    assert!(
        html.contains("&lt;b&gt;literal&lt;/b&gt; &amp; &lt;script&gt;"),
        "{html}"
    );
    assert!(!html.contains("<b>") && !html.contains("<script"), "{html}");
    assert!(result.links.is_empty() && result.parts.is_empty());
}

#[test]
fn plain_part_carrying_html_document_renders_as_html_with_readable_text() {
    let raw = email(
        "text/plain; charset=utf-8",
        "<html>\r\n<body><div><p>您好，验证码：<b>968258</b></p></div></body>\r\n</html>",
    );
    let result = render(&raw, "owner").unwrap();
    let html = result.sanitized_html.unwrap();
    assert!(html.contains("<b>968258</b>"), "{html}");
    assert!(
        !html.contains("&lt;html") && !html.contains("&lt;body"),
        "{html}"
    );
    assert_eq!(result.plain_text.as_deref(), Some("您好，验证码：968258"));
    assert_eq!(
        partial_text(&email(
            "text/plain",
            "<html><body><p>行一</p><p>行二</p></body></html>"
        ))
        .unwrap(),
        "行一 行二"
    );
}

#[test]
fn plain_text_that_only_starts_like_an_html_tag_stays_plain() {
    let result = render(
        &email("text/plain; charset=utf-8", "<html is just a tag>\r\nhello"),
        "owner",
    )
    .unwrap();
    let html = result.sanitized_html.unwrap();
    assert!(html.contains("&lt;html is just a tag&gt;"), "{html}");
    assert_eq!(
        result.plain_text.as_deref(),
        Some("<html is just a tag>\r\nhello")
    );
}

#[test]
fn pre_wrapped_html_document_is_unwrapped_without_touching_plain_text() {
    // A verification-code template that puts the whole document into the plain
    // part and echoes it inside `<pre>` in the HTML part.
    let inner = "<html>\n    <div style=\"width:800px\">\n        <div style=\"padding:16px 0\">邮件验证码</div>\n        <div>验证码：<b>968258</b></div>\n    </div>\n</html>";
    let body = format!("<html><body><pre>{inner}</pre></body></html>");
    let raw = email(
        "multipart/alternative; boundary=a",
        &format!(
            "--a\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{inner}\r\n\
             --a\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{body}\r\n--a--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    let html = result.sanitized_html.unwrap();
    assert!(!html.contains("<pre"), "{html}");
    assert!(!html.contains("style=\"white-space"), "{html}");
    assert!(html.contains("<b>968258</b>"), "{html}");
    assert!(html.contains("width:800px"), "{html}");
    let text = result.plain_text.unwrap();
    assert!(
        text.contains("邮件验证码") && text.contains("968258"),
        "{text:?}"
    );
    assert!(!text.contains('<') && !text.contains("style="), "{text:?}");
    assert_eq!(partial_text(&raw).unwrap(), "邮件验证码 验证码：968258");
}

#[test]
fn ordinary_pre_blocks_are_left_alone() {
    let html = rendered_html("<p>Code:</p><pre>fn main() {\n    run();\n}</pre>")
        .sanitized_html
        .unwrap();
    assert!(html.contains("<pre>fn main() {"), "{html}");
    let escaped = rendered_html("<pre>&lt;html&gt;&lt;body&gt;x&lt;/body&gt;&lt;/html&gt;</pre>")
        .sanitized_html
        .unwrap();
    assert!(escaped.contains("<pre>&lt;html&gt;"), "{escaped}");
    let snippet = rendered_html("<pre><div>not a document</div></pre>")
        .sanitized_html
        .unwrap();
    assert!(
        snippet.contains("<pre><div>not a document</div></pre>"),
        "{snippet}"
    );
    // An ordinary pre block before the wrapper must not hide the wrapped document.
    let after = rendered_html("<pre>sample</pre><pre><html><body><p>real</p></body></html></pre>")
        .sanitized_html
        .unwrap();
    assert_eq!(after.matches("<pre").count(), 1, "{after}");
    assert!(
        after.contains("sample") && after.contains("real"),
        "{after}"
    );
    assert!(!after.contains("&lt;html"), "{after}");
}

#[test]
fn plain_text_links_are_clickable_and_stop_at_punctuation_and_cjk() {
    let result = render(
        &email(
            "text/plain; charset=utf-8",
            "见 https://a.example/x?a=1&b=2，谢谢。(https://b.example/p). http://c.example/ok! \"https://d.example\"; https:// javascript:alert(1)",
        ),
        "owner",
    )
    .unwrap();
    assert_eq!(
        result.links,
        [
            "https://a.example/x?a=1&b=2",
            "https://b.example/p",
            "http://c.example/ok",
            "https://d.example/"
        ]
    );
    let html = result.sanitized_html.unwrap();
    assert!(
        !html.contains("javascript:") || !html.contains("href=\"javascript:"),
        "{html}"
    );
}

#[test]
fn plain_text_quotes_become_nested_blockquotes_with_bounded_depth() {
    let deep = format!("{} deep", ">".repeat(40));
    let result = render(
        &email(
            "text/plain; charset=utf-8",
            &format!("new\n> one\n> > two\nback\n{deep}"),
        ),
        "owner",
    )
    .unwrap();
    let html = result.sanitized_html.unwrap();
    assert_eq!(html.matches("<blockquote").count(), 2 + 8, "{html}");
    assert_eq!(html.matches("</blockquote>").count(), 2 + 8, "{html}");
    assert!(
        html.starts_with("<div style=\"white-space:pre-wrap\">new"),
        "{html}"
    );
}

#[test]
fn blank_plain_text_has_no_document() {
    let result = render(&email("text/plain", "  \n "), "owner").unwrap();
    assert!(result.sanitized_html.is_none());
}

#[test]
fn html_text_and_preview_exclude_script_and_style_text() {
    let result = rendered_html(
        "<style>p { color: red }</style><script>secret()</script><p>你好</p><b>世界 &amp; others</b>",
    );
    assert_eq!(result.plain_text.as_deref(), Some("你好\n\n世界 & others"));
    assert_eq!(preview(Some(&"界".repeat(220))).chars().count(), 200);
    assert_eq!(preview(None), "");
    assert_eq!(preview(result.plain_text.as_deref()), "你好 世界 & others");
    assert_eq!(preview(Some("a\n\n  b\r\nc")), "a b c");
    assert_eq!(preview(Some(&"a b ".repeat(100))).chars().count(), 200);
}

fn text_of(html: &str) -> String {
    html::plain_text(&html::sanitize(html).html)
}

#[test]
fn html_text_paragraphs_and_breaks_become_lines() {
    assert_eq!(
        text_of("<p>First   paragraph\n continues</p><p>Second<br>line<br><br>after</p>"),
        "First paragraph continues\n\nSecond\nline\n\nafter"
    );
    assert_eq!(
        text_of("<div>a</div><div>b</div>text<h1>T</h1>x"),
        "a\nb\ntext\n\nT\n\nx"
    );
    assert_eq!(text_of("<b>bold</b> and <i>it</i>alic"), "bold and italic");
}

#[test]
fn html_text_lists_get_prefixes_and_nesting_indent() {
    assert_eq!(
        text_of(
            "<p>Todo</p><ul><li>one</li><li>two<ul><li>nested</li></ul></li><li><p>three</p></li></ul><p>end</p>"
        ),
        "Todo\n\n- one\n- two\n  - nested\n- three\n\nend"
    );
}

#[test]
fn html_text_tables_use_rows_and_cell_spacing() {
    assert_eq!(
        text_of("<table><tr><th>Name</th><th>Qty</th></tr><tr><td>Tea</td><td>2</td></tr></table>"),
        "Name Qty\nTea 2"
    );
}

#[test]
fn html_text_pre_keeps_line_breaks_and_indent() {
    assert_eq!(
        text_of("<p>Code:</p><pre>fn main() {\n    run();\n}</pre><p>done</p>"),
        "Code:\n\nfn main() {\n    run();\n}\n\ndone"
    );
}

#[test]
fn html_text_collapses_blank_lines_and_trims() {
    assert_eq!(
        text_of("<p> </p><br><br><br><p>  a  </p><div></div><div> </div><hr><p>b</p><br>"),
        "a\n\nb"
    );
    assert_eq!(text_of("<style>x{}</style><title>t</title>  "), "");
}

#[test]
fn html_text_decodes_entities_and_keeps_cjk() {
    assert_eq!(
        text_of("<p>Fish &amp; chips &lt;3&nbsp;&copy;</p><p>你好，世界<br>第二行</p>"),
        "Fish & chips <3 ©\n\n你好，世界\n第二行"
    );
}

#[test]
fn html_only_message_text_is_multiline_but_partial_text_is_single_line() {
    let body = "<p>Hi Ana,</p><p>Lunch?<br>12:30</p><ul><li>a</li><li>b</li></ul>";
    let raw = email("text/html; charset=utf-8", body);
    assert_eq!(
        render(&raw, "owner").unwrap().plain_text.as_deref(),
        Some("Hi Ana,\n\nLunch?\n12:30\n\n- a\n- b")
    );
    assert_eq!(partial_text(&raw).unwrap(), "Hi Ana, Lunch? 12:30 - a - b");
}

#[test]
fn gbk_plain_and_html_decode_by_declared_charset() {
    for (mime, markup) in [("text/plain", false), ("text/html", true)] {
        let mut raw = format!("Content-Type: {mime}; charset=gbk\r\n\r\n").into_bytes();
        if markup {
            raw.extend_from_slice(b"<p>");
        }
        raw.extend_from_slice(&[0xd5, 0xfd, 0xce, 0xc4, 0xb2, 0xe2, 0xca, 0xd4]);
        if markup {
            raw.extend_from_slice(b"</p>");
        }
        let result = render(&raw, "owner").unwrap();
        assert_eq!(result.plain_text.as_deref(), Some("正文测试"));
        assert!(
            result.sanitized_html.unwrap().contains("正文测试"),
            "{mime}"
        );
        let _ = markup;
    }
}

#[test]
fn alternative_preserves_real_plain_and_html_with_attachment_metadata() {
    let raw = email(
        "multipart/mixed; boundary=m",
        &format!(
            "--m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n\
        --a\r\nContent-Type: text/plain\r\n\r\nplain choice\r\n\
        --a\r\nContent-Type: text/html\r\n\r\n<p>html choice<img src=\"cid:logo\"></p>\r\n--a--\r\n\
        --m\r\nContent-Type: image/png\r\nContent-Disposition: inline; filename=logo.png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
        --m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=notes.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nUERG\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    assert_eq!(result.plain_text.as_deref(), Some("plain choice"));
    assert!(
        result
            .sanitized_html
            .as_deref()
            .unwrap()
            .contains("html choice")
    );
    assert_eq!(result.parts.len(), 2);
    let picture = &result.parts[0];
    assert_eq!(picture.part_index, 4);
    assert_eq!(picture.content_id.as_deref(), Some("logo"));
    assert_eq!(picture.filename.as_deref(), Some("logo.png"));
    assert!(picture.is_inline);
    assert_eq!(picture.size, STANDARD.decode(PNG).unwrap().len() as u64);
    let file = &result.parts[1];
    assert_eq!(file.filename.as_deref(), Some("notes.pdf"));
    assert_eq!(file.mime_type, "application/pdf");
    assert_eq!(file.size, 3);
    assert!(!file.is_inline);
    assert_eq!(
        inline_image(&raw, picture.part_index, "logo")
            .unwrap()
            .mime_type,
        "image/png"
    );
    assert_eq!(
        inline_image(&raw, picture.part_index, "someone-else").err(),
        Some(RenderError::InvalidImage)
    );
}

#[test]
fn every_listed_attachment_is_decodable_in_one_pass() {
    let raw = email(
        "multipart/mixed; boundary=m",
        &format!(
            "--m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n\
        --a\r\nContent-Type: text/plain\r\n\r\nplain choice\r\n\
        --a\r\nContent-Type: text/html\r\n\r\n<p>html choice<img src=\"cid:logo\"></p>\r\n--a--\r\n\
        --m\r\nContent-Type: image/png\r\nContent-Disposition: inline; filename=logo.png\r\nContent-ID: <logo>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n\
        --m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=notes.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nUERG\r\n--m--\r\n"
        ),
    );
    let files = attachment_contents(&raw).unwrap();
    let [file] = &files[..] else {
        panic!("only the PDF is an attachment")
    };
    assert_eq!(file.file_name.as_deref(), Some("notes.pdf"));
    assert_eq!(file.mime_type, "application/pdf");
    assert_eq!(file.bytes, b"PDF");
    // The same parts, read one by one, agree.
    let listed = render(&raw, "owner").unwrap();
    let pdf = listed.parts.iter().find(|part| !part.is_inline).unwrap();
    assert_eq!(
        attachment_content(&raw, pdf.part_index).unwrap().bytes,
        files[0].bytes
    );
}

#[test]
fn nested_message_entities_do_not_disappear_or_replace_outer_body() {
    let raw = email(
        "multipart/mixed; boundary=m",
        "--m\r\nContent-Type: text/plain\r\n\r\nouter\r\n--m\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment; filename=attached.eml\r\n\r\nSubject: nested\r\nContent-Type: multipart/mixed; boundary=n\r\n\r\n--n\r\nContent-Type: text/html\r\n\r\n<p>nested body</p>\r\n--n\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=nested.bin\r\n\r\nabc\r\n--n--\r\n--m--\r\n",
    );
    let result = render(&raw, "owner").unwrap();
    assert_eq!(result.plain_text.as_deref(), Some("outer"));
    assert!(result.sanitized_html.unwrap().contains("outer"));
    assert!(
        result
            .parts
            .iter()
            .any(|part| part.filename.as_deref() == Some("attached.eml"))
    );
    assert!(
        result
            .parts
            .iter()
            .any(|part| part.filename.as_deref() == Some("nested.bin"))
    );
    assert!(
        result
            .parts
            .iter()
            .any(|part| part.mime_type == "text/html")
    );
    let ids: std::collections::HashSet<_> =
        result.parts.iter().map(|part| part.part_index).collect();
    assert_eq!(ids.len(), result.parts.len());
}

#[test]
fn mime_depth_is_limited_and_invalid_containers_are_rejected() {
    fn nested(containers: usize) -> String {
        let mut message = "Content-Type: text/plain\r\n\r\nleaf".to_owned();
        for index in 0..containers {
            message = format!(
                "Content-Type: multipart/mixed; boundary=b{index}\r\n\r\n--b{index}\r\n{message}\r\n--b{index}--\r\n"
            );
        }
        message
    }
    assert!(render(nested(29).as_bytes(), "owner").is_ok());
    assert_eq!(
        render(nested(30).as_bytes(), "owner").err(),
        Some(RenderError::Protocol)
    );
    assert_eq!(
        render(
            &email("multipart/mixed; boundary=absent", "not a boundary"),
            "owner"
        )
        .err(),
        Some(RenderError::Protocol)
    );
}

#[test]
fn retained_body_is_utf8_bounded_and_explicitly_truncated() {
    let body = format!("{}界界", "a".repeat(MAX_BODY_BYTES - 1));
    let result = render(&email("text/plain; charset=utf-8", &body), "owner").unwrap();
    assert!(result.truncated);
    assert_eq!(result.plain_text.unwrap().len(), MAX_BODY_BYTES - 1);
    let result = rendered_html(&format!("<p>{}", "x".repeat(MAX_BODY_BYTES)));
    assert!(result.truncated);
    assert!(result.sanitized_html.is_some());
}

#[test]
fn raw_message_size_limit_is_enforced_before_parsing() {
    assert_eq!(
        render(&vec![b'x'; MAX_MESSAGE_BYTES + 1], "owner").err(),
        Some(RenderError::TooLarge)
    );
}

#[test]
fn malicious_html_samples_do_not_survive_as_active_content() {
    for input in [
        "<script>alert(1)</script><p>safe</p>",
        "<img src=x onerror=alert(1)><b onclick=alert(1)>safe</b>",
        "<a href=javascript:alert(1)>safe</a>",
        "<a href=JaVaScRiPt:alert(1)>safe</a>",
        "<a href=javascript&colon;alert(1)>safe</a>",
        "<svg><script>alert(1)</script><foreignObject><img onerror=x src=x></foreignObject></svg>",
        "<math><mtext><table><mglyph><style><!--</style><img title=\"--><img src=x onerror=alert(1)>\">",
        "<meta http-equiv=refresh content='0;url=https://evil.invalid'>",
        "<base href=https://evil.invalid/><a href=/relative>safe</a>",
        "<form action=https://evil.invalid><input autofocus onfocus=x><button>send</button></form>",
        "<iframe src=https://evil.invalid srcdoc='<script>x</script>'></iframe><object data=x></object><embed src=x>",
    ] {
        let result = rendered_html(input);
        let html = result.sanitized_html.unwrap().to_ascii_lowercase();
        for forbidden in [
            "<script",
            "onerror",
            "onclick",
            "javascript:",
            "<svg",
            "<math",
            "http-equiv",
            "<base",
            "<form",
            "<input",
            "<iframe",
            "<object",
            "<embed",
            "srcdoc=",
        ] {
            assert!(
                !html.contains(forbidden),
                "forbidden construct {forbidden} survived"
            );
        }
        assert!(result.links.is_empty());
    }
}

#[test]
fn css_is_structurally_rebuilt_and_remote_image_references_count_once() {
    let result = rendered_html(
        r#"
      <style>@import url(https://evil.invalid/import);
      @font-face { font-family: bait; src: url(https://evil.invalid/font); }
      p { color:red; background-image: url(https://evil.invalid/css); }
      @media screen { p { background: url(https://evil.invalid/media); } }
      </style>
      <p style="font-size: 14px; color: blue; background: u\72l('https://evil.invalid/escaped'); width: e\78pression(alert(1)); behavior: url(https://evil.invalid/behavior); -moz-binding:url(https://evil.invalid/binding)">safe</p>
      <img src="https://evil.invalid/src" srcset="https://evil.invalid/one 1x, //evil.invalid/two 2x">
      <table background="//evil.invalid/background"></table><video poster="https://evil.invalid/poster"></video>
      <p style="background-image: image-set('https://evil.invalid/set' 1x, url(//evil.invalid/set2) 2x)">safe</p>
    "#,
    );
    let html = result.sanitized_html.unwrap();
    assert_eq!(result.remote_images_blocked, 10);
    assert_eq!(
        remote_images(&html),
        [
            "https://evil.invalid/src",
            "https://evil.invalid/background"
        ]
    );
    let html = bind_resources(&html, |_| None);
    assert!(
        html.contains("color:red")
            && html.contains("font-size:14px")
            && html.contains("color:blue")
    );
    for forbidden in [
        "url(",
        "@import",
        "font-face",
        "expression",
        "-moz-binding",
        "behavior",
        "evil.invalid",
        "srcset",
        "poster",
        "background=",
    ] {
        assert!(
            !html.contains(forbidden),
            "forbidden CSS/resource {forbidden} survived"
        );
    }
}

#[test]
fn css_parse_failures_and_escaped_active_values_fail_closed() {
    for style in [
        "color: red; background: url('https://evil.invalid');",
        r"background: u\000072l(https://evil.invalid); width: expre\73sion(alert(1))",
        "color: var(--bad); background: image('https://evil.invalid')",
        "color: red; font-family: '\"; background: url(https://evil.invalid)",
        r"-m\6fz-binding: url(https://evil.invalid); be\68avior: url(https://evil.invalid)",
    ] {
        let (clean, _) = css::declarations(style);
        assert!(
            !clean.contains("url(")
                && !clean.contains("evil.invalid")
                && !clean.contains("expression")
        );
    }
    let result =
        rendered_html(r#"<style>p {font-family: '</style><script>bad()</script>'}</style>"#);
    assert!(!result.sanitized_html.unwrap().contains("<script"));
}

#[test]
fn links_keep_order_and_only_allowed_schemes_and_cid_slots_survive() {
    let result = rendered_html(
        r#"<a href="https://example.invalid/a?x=1&amp;y=2">first</a><a href="MAILTO:user@example.invalid">mail</a><a href="http://example.invalid/">third</a><a href="file:///tmp/a">file</a><a href="mailx-body://localhost/link/victim/0">forged</a><a href="//example.invalid">relative</a><img src="CID:logo%40owner"><img src="file:///tmp/a">"#,
    );
    assert_eq!(
        result.links,
        [
            "https://example.invalid/a?x=1&y=2",
            "mailto:user@example.invalid",
            "http://example.invalid/"
        ]
    );
    let html = result.sanitized_html.unwrap();
    assert!(html.contains("data-mailx-link=\"0\"") && html.contains("data-mailx-link=\"2\""));
    assert!(html.contains("data-mailx-cid=\"logo@owner\""));
    assert!(html.contains("rel=\"noopener noreferrer\""));
    assert!(!html.contains("href=") && !html.contains("src=") && !html.contains("file:"));
    assert!(is_allowed_link("https://example.invalid/"));
    assert!(
        !is_allowed_link("java\nscript:bad()") && !is_allowed_link("https://example.invalid/\r\n")
    );
}

#[test]
fn binding_handles_both_platforms_without_rewriting_attacker_text_or_slots() {
    let result = rendered_html(
        r#"<p>mailx-body://localhost/part/owner/logo data-mailx-link="0"</p><a data-mailx-link="999" href="https://example.invalid">real</a><a data-mailx-link="0">forged</a><img data-mailx-cid="victim"><img src="cid:logo">"#,
    );
    let html = result.sanitized_html.unwrap();
    assert_eq!(html.matches("data-mailx-link=\"0\"").count(), 2); // one literal text, one trusted attribute
    assert!(!html.contains("999") && !html.contains("victim"));
    for origin in ["mailx-body://localhost", "http://mailx-body.localhost"] {
        let mut calls = Vec::new();
        let bound = bind_resources(&html, |binding| match binding {
            ResourceBinding::Remote { .. } => None,
            ResourceBinding::Link { index } => {
                calls.push("link");
                Some(format!("{origin}/link/owner/{index}?binding=opaque"))
            }
            ResourceBinding::Part { content_id } => {
                calls.push("part");
                Some(format!("{origin}/part/owner/{content_id}?binding=opaque"))
            }
            ResourceBinding::PartIndex { index } => {
                calls.push("partindex");
                Some(format!("{origin}/partindex/owner/{index}?binding=opaque"))
            }
            ResourceBinding::Action { index } => {
                calls.push("action");
                Some(format!("{origin}/action/owner/{index}?binding=opaque"))
            }
        });
        assert_eq!(calls, ["link", "part"]);
        assert!(bound.contains(&format!("href=\"{origin}/link/owner/0?binding=opaque\"")));
        assert!(bound.contains(&format!("src=\"{origin}/part/owner/logo?binding=opaque\"")));
        assert!(
            bound.contains("<p>mailx-body://localhost/part/owner/logo data-mailx-link=\"0\"</p>")
        );
        assert!(bound.contains("<a rel=\"noopener noreferrer\">forged</a>"));
    }
    let bound = bind_resources(&html, |_| Some("https://evil.invalid/pixel".to_owned()));
    assert!(!bound.contains("href=") && !bound.contains("src="));
}

#[test]
fn numbered_binding_keeps_order_and_cids_without_creating_navigable_anchors() {
    let rendered = rendered_html(
        r#"<p>literal [1] data-mailx-link="1"</p><a data-mailx-link="999" href="https://first.invalid">first</a><a data-mailx-link="0">forged [99]</a><a href="mailto:second@example.invalid"><b>second</b></a><img src="cid:logo">"#,
    );
    assert_eq!(
        rendered.links,
        ["https://first.invalid/", "mailto:second@example.invalid"]
    );
    let bound =
        bind_numbered_resources(&rendered.sanitized_html.unwrap(), |binding| match binding {
            ResourceBinding::Remote { .. } => None,
            ResourceBinding::Part { content_id } => Some(format!(
                "mailx-body://localhost/part/owner/{content_id}?token=opaque"
            )),
            ResourceBinding::PartIndex { .. } => None,
            ResourceBinding::Link { .. } | ResourceBinding::Action { .. } => {
                panic!("numbered links must never resolve navigable URLs")
            }
        });
    assert!(!bound.contains("href=") && !bound.contains("999"));
    assert!(bound.contains("<p>literal [1] data-mailx-link=\"1\"</p>"));
    assert!(bound.contains("first [1]</a>"));
    assert!(bound.contains(">forged [99]</a>"));
    assert!(bound.contains("<b>second</b> [2]</a>"));
    assert!(bound.contains("src=\"mailx-body://localhost/part/owner/logo?token=opaque\""));
}

#[test]
fn only_valid_passive_data_images_are_restored() {
    let data = format!("data:image/png;base64,{PNG}");
    let result = rendered_html(&format!(
        r#"<img src="{data}"><img src="data:image/svg+xml;base64,PHN2Zy8+"><img src="data:text/html;base64,PGgxPmJhZDwvaDE+"><img src="data:image/png;base64,PGh0bWw+YmFkPC9odG1sPg=="><img data-mailx-data="0"><a href="{data}">no</a>"#
    ));
    let html = result.sanitized_html.unwrap();
    assert_eq!(html.matches("src=\"data:image/png").count(), 1);
    assert!(
        !html.contains("image/svg")
            && !html.contains("text/html")
            && !html.contains("data-mailx-data")
    );
    assert!(result.links.is_empty());
    assert_eq!(result.remote_images_blocked, 0);
    assert!(
        images::data_url(&format!(
            "data:image/png;base64,{}",
            "A".repeat(MAX_DATA_IMAGE_URL_BYTES)
        ))
        .is_none()
    );
    let percent = STANDARD
        .decode(PNG)
        .unwrap()
        .iter()
        .map(|byte| format!("%{byte:02x}"))
        .collect::<String>();
    // A percent-encoded data URL resolves to the same canonical static PNG form.
    assert_eq!(
        images::data_url(&format!("data:image/png,{percent}")),
        Some(data)
    );
}

#[test]
fn images_are_sniffed_from_bytes_and_real_decoding_limits_still_apply() {
    let bytes = STANDARD.decode(PNG).unwrap();
    assert!(images::validate(&bytes, "image/png").is_ok());
    // A looser label must not change what the bytes are: the canonical type wins.
    let aliased = images::validate(&bytes, "image/jpeg").unwrap();
    assert_eq!(aliased.mime_type, "image/png");
    // Composition keeps the stricter declared-type rule.
    assert!(images::validate_upload(&bytes, "image/png").is_ok());
    assert!(images::validate_upload(&bytes, "image/jpeg").is_err());
    assert!(images::validate(b"<svg><script>bad()</script></svg>", "image/png").is_err());
    assert!(images::validate(&bytes[..bytes.len() - 4], "image/png").is_err());
    let mut appended = bytes.clone();
    appended.extend_from_slice(b"<script>bad()</script>");
    let trimmed = images::validate(&appended, "image/png").unwrap();
    assert_eq!(trimmed.mime_type, "image/png");
    assert_eq!(trimmed.bytes, bytes);
    assert!(images::validate(&vec![0; MAX_INLINE_IMAGE_BYTES + 1], "image/png").is_err());
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8_193, 1)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    assert!(images::validate(cursor.get_ref(), "image/png").is_ok());
    let mut oversized = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(32_769, 1)
        .write_to(&mut oversized, image::ImageFormat::Png)
        .unwrap();
    assert!(images::validate(oversized.get_ref(), "image/png").is_err());
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1, 1)
        .write_to(&mut cursor, image::ImageFormat::Jpeg)
        .unwrap();
    assert!(images::validate(cursor.get_ref(), "image/jpeg").is_ok());
}

#[test]
fn generic_and_aliased_image_declarations_are_sniffed_from_bytes() {
    let bytes = STANDARD.decode(PNG).unwrap();
    for declared in [
        "application/octet-stream",
        "binary/octet-stream",
        "image/jpg",
        "image/x-png",
        "text/html",
        "",
    ] {
        let image = images::validate(&bytes, declared)
            .unwrap_or_else(|_| panic!("declared {declared:?} must be accepted"));
        assert_eq!(image.mime_type, "image/png");
    }
    // Non-image bytes never pass regardless of the sender's declared MIME type.
    assert!(
        images::validate(
            b"<svg><script>bad()</script></svg>",
            "application/octet-stream"
        )
        .is_err()
    );
    assert!(images::validate(b"<html><body>not an image</body></html>", "image/png").is_err());
}

#[test]
fn inline_cid_jpeg_with_trailing_md5_trailer_resolves_cleanly() {
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(8, 6)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let clean_jpeg = jpeg.into_inner();
    let mut with_trailer = clean_jpeg.clone();
    // Matches the 24-byte trailer WeChat appends after JPEG EOI (0xFF 0xD9).
    with_trailer.extend_from_slice(&[
        0x7e, 0xdd, 0x53, 0x09, 0x00, 0x00, 0x00, 0x00, 0x46, 0x34, 0xc2, 0x90, 0xa3, 0x6f, 0x4d,
        0xf2, 0x13, 0x9b, 0x28, 0x74, 0xe6, 0xac, 0xfb, 0x04,
    ]);
    let b64 = STANDARD.encode(&with_trailer);
    let raw = email(
        "multipart/related; boundary=rel",
        &format!(
            "--rel\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:wechat.jpg@example\">\r\n\
             --rel\r\nContent-Type: image/jpeg\r\nContent-ID: <wechat.jpg@example>\r\n\
             Content-Disposition: inline; filename=\"photo.jpg\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{b64}\r\n--rel--\r\n"
        ),
    );
    let rendered = render(&raw, "owner").unwrap();
    let part = rendered
        .parts
        .iter()
        .find(|part| part.content_id.as_deref() == Some("wechat.jpg@example"))
        .expect("cid part");
    let served = inline_image(&raw, part.part_index, "wechat.jpg@example").unwrap();
    assert_eq!(served.mime_type, "image/jpeg");
    assert_eq!(served.bytes, clean_jpeg);
}

#[test]
fn attachment_labelled_parts_and_cid_case_differences_still_resolve() {
    let raw = email(
        "multipart/related; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:IMAGE%40Owner\">\r\n--m\r\nContent-Type: application/octet-stream\r\nContent-ID: <image@owner>\r\nContent-Disposition: attachment; filename=\"photo.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    let part = result
        .parts
        .iter()
        .find(|part| part.content_id.as_deref() == Some("image@owner"))
        .expect("the image part is listed");
    assert!(!part.is_inline, "the sender labelled it as an attachment");
    let image = inline_image(&raw, part.part_index, "IMAGE@owner").unwrap();
    assert_eq!(image.mime_type, "image/png");
}

#[test]
fn an_inline_labelled_image_without_a_resource_id_is_an_attachment() {
    let raw = email(
        "multipart/mixed; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/plain\r\n\r\nbody\r\n\
             --m\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=data.csv\r\n\r\nA,B\r\n\
             --m\r\nContent-Type: image/png\r\nContent-Disposition: inline; filename=photo.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    // No Content-ID or Content-Location: the body cannot point at this part, so
    // the inline label must not hide an attachment the sender meant to send.
    let result = render(&raw, "owner").unwrap();
    assert!(result.parts.iter().all(|part| !part.is_inline));
    let names: Vec<_> = attachment_contents(&raw)
        .unwrap()
        .into_iter()
        .filter_map(|file| file.file_name)
        .collect();
    assert_eq!(names, ["data.csv", "photo.png"]);
    let photo = result
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("photo.png"))
        .unwrap();
    assert_eq!(
        attachment_content(&raw, photo.part_index).unwrap().bytes,
        STANDARD.decode(PNG).unwrap()
    );
}

#[test]
fn relative_and_content_location_references_resolve_to_parts() {
    let raw = email(
        "multipart/related; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/html\r\n\r\n<img src=\"image001.png\"><img src=\"missing.png\">\r\n--m\r\nContent-Type: application/octet-stream\r\nContent-ID: <photo@owner>\r\nContent-Location: image001.png\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    let html = result.sanitized_html.unwrap();
    assert!(html.contains("data-mailx-cid=\"photo@owner\""), "{html}");
    assert!(!html.contains("data-mailx-rel"), "{html}");
    let bound = bind_resources(&html, |binding| match binding {
        ResourceBinding::Part { content_id } => {
            Some(format!("mailx-body://localhost/part/owner/{content_id}?t"))
        }
        _ => None,
    });
    assert!(bound.contains("src=\"mailx-body://localhost/part/owner/photo@owner?t\""));
    assert!(!bound.contains("missing.png"), "{bound}");
}

#[test]
fn relative_references_without_a_content_id_bind_by_part_index() {
    let raw = email(
        "multipart/related; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/html\r\n\r\n<img src=\"rel.png\">\r\n--m\r\nContent-Type: application/octet-stream\r\nContent-Location: rel.png\r\nContent-Disposition: inline; filename=\"rel.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    let html = result.sanitized_html.unwrap();
    assert!(html.contains("data-mailx-part=\""), "{html}");
    let bound = bind_resources(&html, |binding| match binding {
        ResourceBinding::PartIndex { index } => {
            Some(format!("mailx-body://localhost/partindex/owner/{index}?t"))
        }
        _ => None,
    });
    assert!(
        bound.contains("src=\"mailx-body://localhost/partindex/owner/"),
        "{bound}"
    );
}

#[test]
fn background_cid_images_bind_through_the_same_part_route() {
    let raw = email(
        "multipart/related; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/html\r\n\r\n<table background=\"cid:bg\"><tr><td>x</td></tr></table>\r\n--m\r\nContent-Type: image/png\r\nContent-ID: <bg>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    let html = result.sanitized_html.unwrap();
    assert!(html.contains("data-mailx-bg-cid=\"bg\""), "{html}");
    let bound = bind_resources(&html, |binding| match binding {
        ResourceBinding::Part { content_id } => {
            Some(format!("mailx-body://localhost/part/owner/{content_id}?t"))
        }
        _ => None,
    });
    assert!(bound.contains("background=\"mailx-body://localhost/part/owner/bg?t\""));
}

#[test]
fn duplicate_cid_is_deterministic_and_never_bypasses_part_identity() {
    let raw = email(
        "multipart/related; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/html\r\n\r\n<img src=cid:same>\r\n--m\r\nContent-Type: image/png\r\nContent-ID: <same>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m\r\nContent-Type: image/png\r\nContent-ID: <same>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    assert_eq!(result.parts.len(), 2);
    assert!(inline_image(&raw, result.parts[0].part_index, "same").is_ok());
    assert_eq!(
        inline_image(&raw, result.parts[1].part_index, "same").err(),
        Some(RenderError::InvalidImage)
    );
}

#[test]
fn duplicate_cids_differing_only_by_case_stay_deterministic() {
    let raw = email(
        "multipart/related; boundary=m",
        &format!(
            "--m\r\nContent-Type: text/html\r\n\r\n<img src=cid:same>\r\n--m\r\nContent-Type: image/png\r\nContent-ID: <Same>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m\r\nContent-Type: image/png\r\nContent-ID: <same>\r\nContent-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--m--\r\n"
        ),
    );
    let result = render(&raw, "owner").unwrap();
    assert_eq!(result.parts.len(), 2);
    // The first part in pre-order wins for either spelling; the other index is refused.
    assert!(inline_image(&raw, result.parts[0].part_index, "same").is_ok());
    assert!(inline_image(&raw, result.parts[0].part_index, "SAME").is_ok());
    assert_eq!(
        inline_image(&raw, result.parts[1].part_index, "same").err(),
        Some(RenderError::InvalidImage)
    );
}

#[test]
fn deeply_nested_attached_messages_are_rejected_without_recursive_drop() {
    let mut raw = "Content-Type: message/rfc822\r\n\r\n"
        .repeat(2_000)
        .into_bytes();
    raw.extend_from_slice(b"Content-Type: text/plain\r\n\r\nleaf");
    assert_eq!(render(&raw, "owner").err(), Some(RenderError::Protocol));
}

#[test]
fn animated_png_is_preserved_and_declared_decoding_bombs_are_rejected() {
    let png = STANDARD.decode(PNG).unwrap();
    let mut animated = png[..33].to_vec();
    animated.extend_from_slice(b"\0\0\0\x08acTL\0\0\0\x01\0\0\0\0\0\0\0\0");
    animated.extend_from_slice(&png[33..]);
    let image = images::validate(&animated, "image/png").unwrap();
    assert_eq!(image.mime_type, "image/png");
    assert!(image.bytes.windows(4).any(|part| part == b"acTL"));

    // A syntactically valid IHDR for an image within the dimension limit whose
    // pixel count (8192×8192 = 67.1 MP) exceeds the 36 MP budget.
    let mut bomb = png.clone();
    bomb[16..20].copy_from_slice(&8_192u32.to_be_bytes());
    bomb[20..24].copy_from_slice(&8_192u32.to_be_bytes());
    let mut crc = !0u32;
    for byte in &bomb[12..29] {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    bomb[29..33].copy_from_slice(&(!crc).to_be_bytes());
    assert!(images::validate(&bomb, "image/png").is_err());
}

#[test]
fn cached_image_layout_matches_protocol_slots_and_classifies_visible_content() {
    use RemoteImageRole::*;
    let html = html::sanitize(r#"
        <p>This promotion includes several distinct offers in its readable body.</p>
        <img src="https://example.com/repeated" width="1" height="1">
        <img src="https://example.com/repeated" width="610" height="348" alt="Game artwork">
        <img src="https://example.com/logo" width="615" height="88">
        <img src="https://example.com/thumb" width="288" height="160">
        <img src="https://example.com/qr" alt="Scan QR code" width="44" height="44">
        <img src="https://example.com/unknown" width="100%" height="auto">
        <img src="https://example.com/spacer" style="width:8px;height:8px">
        <div style="display:none"><img src="https://example.com/hidden" width="610" height="348"></div>
        <div style="visibility:hidden"><img src="https://example.com/visible" width="610" height="348" style="visibility:visible"></div>
        <img src="https://example.com/zero" width="610" height="348" style="opacity:0!important;opacity:1">
        <img src="cid:inline">
        <img data-mailx-remote="https://example.com/forged">
    "#).html;
    let slots = remote_image_slots(&html);
    assert_eq!(
        remote_images(&html),
        slots.iter().map(|s| s.url.as_str()).collect::<Vec<_>>()
    );
    assert_eq!(slots[0].url, slots[1].url);
    assert!(slots[0].hidden_tracking);
    assert!(!slots[7].hidden_tracking);
    assert!(!slots[8].hidden_tracking);
    assert!(!slots[9].hidden_tracking);
    assert_eq!(
        slots.iter().map(|s| s.role).collect::<Vec<_>>(),
        [
            Decorative, Important, Content, Content, Important, Content, Decorative, Decorative,
            Important, Decorative
        ]
    );
}

#[test]
fn tiny_declared_remote_images_are_tracking_pixels_regardless_of_visibility() {
    for markup in [
        r#"<img src="https://example.com/pixel" width="1" height="1">"#,
        r#"<img src="https://example.com/pixel" width="1" height="1" style="display:none">"#,
        r#"<img src="https://example.com/pixel" width="0" height="0">"#,
        r#"<img src="https://example.com/pixel" width="0" height="240">"#,
        r#"<img src="https://example.com/pixel" width="1" height="1" style="width:1PX;height:1PX">"#,
        r#"<img src="https://example.com/pixel" width="1">"#,
        r#"<img src="https://example.com/pixel" height="1">"#,
        r#"<img src="https://example.com/pixel" width="1" height="1" style="width:auto;height:auto">"#,
        r#"<div style="display:none"><img src="https://example.com/pixel" width="1" height="240"></div>"#,
    ] {
        let slots = remote_image_slots(&html::sanitize(markup).html);
        assert_eq!(slots.len(), 1, "{markup}");
        assert!(slots[0].hidden_tracking, "{markup}");
    }
}

#[test]
fn thin_and_responsive_images_are_never_treated_as_tracking_pixels() {
    for markup in [
        r#"<img src="https://example.com/rule" width="600" height="1">"#,
        r#"<img src="https://example.com/rule" width="600" height="2">"#,
        r#"<img src="https://example.com/rule" width="100%" height="2">"#,
        r#"<img src="https://example.com/bar" width="1" height="120">"#,
        r#"<img src="https://example.com/bar" width="1" height="200">"#,
        r#"<img src="https://example.com/banner" width="1" height="240" style="width:100%;height:240px">"#,
        r#"<img src="https://example.com/banner" width="1" height="1" style="width:100%">"#,
        r#"<img src="https://example.com/banner" width="1" height="240" style="width:20rem">"#,
    ] {
        let slots = remote_image_slots(&html::sanitize(markup).html);
        assert_eq!(slots.len(), 1, "{markup}");
        assert!(!slots[0].hidden_tracking, "{markup}");
    }
}

#[test]
fn hidden_images_without_any_declared_size_are_tracking_pixels() {
    for markup in [
        r#"<img src="https://example.com/beacon" style="display:none">"#,
        r#"<img src="https://example.com/beacon" style="opacity:0">"#,
        r#"<img src="https://example.com/beacon" style="visibility:hidden">"#,
        r#"<div style="display:none"><img src="https://example.com/beacon"></div>"#,
        r#"<img src="https://example.com/beacon" style="display:none;width:auto">"#,
        // A side at or below 2px still makes it a tracking pixel, hidden or not.
        r#"<img src="https://example.com/beacon" style="display:none" width="300" height="1">"#,
        r#"<div style="display:none"><img src="https://example.com/beacon" width="1" height="240"></div>"#,
        // Zero, non-positive or empty declarations leave no visible size behind.
        r#"<img src="https://example.com/beacon" style="display:none;width:0%">"#,
        r#"<img src="https://example.com/beacon" style="display:none;width:">"#,
        r#"<img src="https://example.com/beacon" style="display:none;max-width:2px">"#,
        r#"<img src="https://example.com/beacon" style="display:none;max-width:none">"#,
        r#"<img src="https://example.com/beacon" style="display:none;max-height:none">"#,
        r#"<img src="https://example.com/beacon" style="display:none;max-width:revert">"#,
        r#"<img src="https://example.com/beacon" style="display:none;min-height:revert-layer">"#,
        // A middle `visibility:visible` clears an outer `visibility:hidden` hook.
        r#"<style>.outer{visibility:visible}</style><div class="outer" style="visibility:hidden"><div style="visibility:visible"><img src="https://example.com/beacon" style="display:none"></div></div>"#,
        r#"<img src="https://example.com/beacon" style="OPACITY: 0%">"#,
        // A class/id hook alone does nothing without a stylesheet that could re-show it.
        r#"<img src="https://example.com/beacon" class="logo" style="display:none">"#,
    ] {
        let slots = remote_image_slots(&html::sanitize(markup).html);
        assert_eq!(slots.len(), 1, "{markup}");
        assert!(slots[0].hidden_tracking, "{markup}");
    }
    for raw_markup in [
        r#"<img data-mailx-remote="https://example.com/beacon" style="DISPLAY:none">"#,
        r#"<img data-mailx-remote="https://example.com/beacon" style="OPACITY: 0 %">"#,
    ] {
        let slots = remote_image_slots(raw_markup);
        assert_eq!(slots.len(), 1, "{raw_markup}");
        assert!(slots[0].hidden_tracking, "{raw_markup}");
    }
}

#[test]
fn hidden_responsive_images_are_never_treated_as_tracking_pixels() {
    for markup in [
        // A declared size or numeric bound on either axis keeps the normal path.
        r#"<img src="https://example.com/hidden" width="300" height="200" style="display:none">"#,
        r#"<img src="https://example.com/hidden" style="display:none;width:100%">"#,
        r#"<img src="https://example.com/hidden" width="24" height="24" style="display:none">"#,
        r#"<div style="display:none"><img src="https://example.com/hidden" width="610" height="348"></div>"#,
        r#"<img src="https://example.com/hidden" style="display:none;width:auto" width="100%">"#,
        r#"<img src="https://example.com/hidden" style="display:none;max-width:100%;height:auto" alt="Mobile Hero">"#,
        r#"<img src="https://example.com/hidden" class="mobile-logo" style="display:none;max-width:160px;height:auto">"#,
        r#"<img src="https://example.com/hidden" style="display:none;min-width:120px">"#,
        r#"<img src="https://example.com/hidden" style="display:none;max-height:80px">"#,
        // Alt text describes a real picture.
        r#"<img src="https://example.com/hidden" style="display:none" alt="Logo">"#,
        // A class/id hook with a kept stylesheet that can change display, visibility
        // or opacity: a responsive template rather than a beacon.
        r#"<style>.modern-only{display:block!important}</style><div class="modern-only" style="display:none"><img src="https://example.com/hidden"></div>"#,
        r#"<style>.mobile-logo{display:block!important}</style><img class="mobile-logo" style="display:none" src="https://example.com/hidden">"#,
        r#"<style>@media (max-width:600px){.mobile-only{display:block!important}}</style><div class="mobile-only" style="display:none"><img src="https://example.com/hidden"></div>"#,
        r#"<style>#hero{visibility:visible}</style><div id="wrap" style="visibility:hidden"><img id="hero" src="https://example.com/hidden"></div>"#,
        r#"<style>.outer{display:block!important}</style><div class="outer" style="display:none"><div style="visibility:visible"><img src="https://example.com/hidden"></div></div>"#,
    ] {
        let slots = remote_image_slots(&html::sanitize(markup).html);
        assert_eq!(slots.len(), 1, "{markup}");
        assert!(!slots[0].hidden_tracking, "{markup}");
    }
}

#[test]
fn blocked_placeholders_in_responsive_hidden_containers_preserve_image_slot() {
    for markup in [
        r#"<style>.modern-only{display:block!important}</style><div class="modern-only" style="display:none"><img src="https://cdn.example/hero.png" width="600" height="240" alt="Hero"></div>"#,
        r#"<style>.mobile-only{display:block!important}</style><div class="mobile-only" style="display:none;max-width:100%"><img src="https://cdn.example/mobile.png" style="max-width:100%;height:auto" alt="Hero"></div>"#,
    ] {
        let blocked = bind_resources(&html::sanitize(markup).html, |_| None);
        assert!(blocked.contains("mailx-blocked-image"), "{blocked}");
        assert!(!blocked.contains("mailx-blocked-pixel"), "{blocked}");
    }
    let beacon = bind_resources(
        &html::sanitize(r#"<img src="https://cdn.example/beacon.gif" style="display:none">"#).html,
        |_| None,
    );
    assert!(beacon.contains("mailx-blocked-pixel"), "{beacon}");
    assert!(!beacon.contains("mailx-blocked-image"), "{beacon}");
}

#[test]
fn legacy_background_slots_are_limited_to_table_elements() {
    let rendered = rendered_html(concat!(
        r#"<span background="https://cdn.example/inline.png">span</span>"#,
        r#"<div background="https://cdn.example/div.png">block</div>"#,
        r#"<img background="https://cdn.example/ignored.png" src="https://cdn.example/photo.png" width="300" height="200">"#,
        r#"<table><tr><td background="https://cdn.example/cell.png">cell</td></tr></table>"#,
        r#"<table><tr background="https://cdn.example/row.png"><td>row</td></tr></table>"#,
        r#"<table background="https://cdn.example/hero.png"><tr><td>hero</td></tr></table>"#,
    ));
    let html = rendered.sanitized_html.unwrap();
    // Every remote reference is counted, but only table elements and `<img src>`
    // become slots: inline `background` would shift indices when a translation
    // clones or drops the element.
    assert_eq!(rendered.remote_images_blocked, 7);
    assert_eq!(
        remote_images(&html),
        [
            "https://cdn.example/photo.png",
            "https://cdn.example/cell.png",
            "https://cdn.example/row.png",
            "https://cdn.example/hero.png",
        ],
        "{html}"
    );
    assert!(
        !html.contains(r#"data-mailx-bg-remote="https://cdn.example/inline.png""#),
        "{html}"
    );
    assert!(
        !html.contains(r#"data-mailx-bg-remote="https://cdn.example/ignored.png""#),
        "{html}"
    );

    let bound = bind_resources(&html, |binding| match binding {
        ResourceBinding::Remote { index } => Some(format!(
            "mailx-body://localhost/remote/owner/{index}?token=opaque"
        )),
        _ => None,
    });
    assert!(
        bound.contains(r#"src="mailx-body://localhost/remote/owner/0?token=opaque""#),
        "{bound}"
    );
    assert!(
        bound.contains(r#"<td background="mailx-body://localhost/remote/owner/1?token=opaque""#),
        "{bound}"
    );
    assert!(
        bound.contains(r#"<tr background="mailx-body://localhost/remote/owner/2?token=opaque""#),
        "{bound}"
    );
    assert!(
        bound.contains(r#"<table background="mailx-body://localhost/remote/owner/3?token=opaque""#),
        "{bound}"
    );
}

#[test]
fn forged_or_non_http_legacy_background_slots_never_become_remote_images() {
    let rendered = rendered_html(concat!(
        r#"<table data-mailx-bg-remote="https://evil.invalid/forged"></table>"#,
        r#"<table><tr><td data-mailx-bg-remote="https://evil.invalid/forged-cell">x</td></tr></table>"#,
        r#"<span data-mailx-bg-remote="https://evil.invalid/forged-inline">x</span>"#,
        r#"<table background="javascript:alert(1)"></table>"#,
        r#"<table background="data:image/png;base64,AAAA"></table>"#,
        r#"<table background=" https://cdn.example/ok.png "></table>"#,
    ));
    let html = rendered.sanitized_html.unwrap();
    assert_eq!(
        remote_images(&html),
        ["https://cdn.example/ok.png"],
        "{html}"
    );
    assert!(!html.contains("evil.invalid"), "{html}");
    assert!(!html.contains("javascript:"), "{html}");
    assert!(!html.contains("data:image"), "{html}");
    let blocked = bind_resources(&html, |_| None);
    assert!(!blocked.contains("background="), "{blocked}");
    assert!(!blocked.contains("data-mailx-"), "{blocked}");
}

#[test]
fn remote_background_slots_stop_at_the_remote_image_limit() {
    let mut body = String::from("<p>Promotional message with readable text.</p>");
    for index in 0..40 {
        body.push_str(&format!(
            r#"<table background="https://cdn.example/bg-{index}.png"><tr><td><img src="https://cdn.example/img-{index}.png" width="600" height="200"></td></tr></table>"#
        ));
    }
    let rendered = rendered_html(&body);
    let html = rendered.sanitized_html.unwrap();
    assert_eq!(rendered.remote_images_blocked, 80);
    let urls = remote_images(&html);
    assert_eq!(urls.len(), html::MAX_REMOTE_IMAGES);
    let slots = remote_image_slots(&html);
    assert_eq!(
        slots
            .iter()
            .map(|slot| slot.url.as_str())
            .collect::<Vec<_>>(),
        urls
    );
    let bound = bind_resources(&html, |binding| match binding {
        ResourceBinding::Remote { index } => Some(format!(
            "mailx-body://localhost/remote/owner/{index}?token=opaque"
        )),
        _ => None,
    });
    let last = html::MAX_REMOTE_IMAGES - 1;
    assert_eq!(
        bound.matches("/remote/owner/").count(),
        html::MAX_REMOTE_IMAGES,
        "{bound}"
    );
    assert!(
        bound.contains(&format!(
            r#"src="mailx-body://localhost/remote/owner/{last}?token=opaque""#
        )),
        "{bound}"
    );
    assert!(
        bound.contains(r#"background="mailx-body://localhost/remote/owner/30?token=opaque""#),
        "{bound}"
    );
    assert!(
        !bound.contains(&format!("/remote/owner/{}?", last + 1)),
        "{bound}"
    );
}

#[test]
fn hidden_legacy_backgrounds_are_decorative_but_still_bind() {
    for markup in [
        r#"<p>Promotional message with readable text.</p><table style="display:none" background="https://cdn.example/hidden.png"><tr><td>x</td></tr></table>"#,
        r#"<p>Promotional message with readable text.</p><div style="display:none"><table background="https://cdn.example/hidden.png"><tr><td>x</td></tr></table></div>"#,
        r#"<p>Promotional message with readable text.</p><div style="visibility:hidden"><table background="https://cdn.example/hidden.png"><tr><td>x</td></tr></table></div>"#,
    ] {
        let html = html::sanitize(markup).html;
        let slots = remote_image_slots(&html);
        assert_eq!(slots.len(), 1, "{markup}");
        assert_eq!(slots[0].role, RemoteImageRole::Decorative, "{markup}");
        assert!(!slots[0].hidden_tracking, "{markup}");
        assert_eq!(
            remote_images(&html),
            ["https://cdn.example/hidden.png"],
            "{markup}"
        );
    }
}

#[test]
fn sole_poster_uses_visible_text_distinct_sources_and_pixel_dimensions() {
    use RemoteImageRole::*;
    let poster = r#"<img src="https://example.com/poster" width="200" height="300">"#;
    let roles = |body: &str| {
        remote_image_slots(&html::sanitize(body).html)
            .into_iter()
            .map(|slot| slot.role)
            .collect::<Vec<_>>()
    };
    let hidden = r#"<div style="opacity:0">Some promotional text long enough to make the message look readable on its own</div>"#;
    assert_eq!(
        roles(&format!("{hidden}{poster}{poster}")),
        [Important, Important]
    );
    assert_eq!(
        roles(&format!("<img src='cid:another'>{poster}")),
        [Content]
    );
    assert_eq!(roles(&format!("{}{poster}", "字".repeat(40))), [Content]);
    assert_eq!(roles(&format!("{}{poster}", "字".repeat(39))), [Important]);
    assert_eq!(
        roles(r#"<img src="https://example.com/unknown" height="-2" width="auto">"#),
        [Content]
    );
    assert_eq!(
        roles(r#"<img src="https://example.com/unknown" alt="Event invitation">"#),
        [Important]
    );
    assert_eq!(
        roles(r#"<img src="https://example.com/qr" alt="请扫描二维码" width="44">"#),
        [Important]
    );
}

#[test]
fn remote_images_are_inert_until_host_binding_and_forged_slots_are_removed() {
    let rendered = rendered_html(
        r#"<img src="https://example.com/pixel"><img data-mailx-remote="https://evil.invalid/forged"><a title="misleading" href="https://example.com/real">link</a>"#,
    );
    let html = rendered.sanitized_html.unwrap();
    assert_eq!(remote_images(&html), ["https://example.com/pixel"]);
    let blocked = bind_resources(&html, |_| None);
    assert!(!blocked.contains("src="));
    assert!(!blocked.contains("data-mailx-"));
    assert!(blocked.contains("title=\"https://example.com/real\""));
    let allowed = bind_resources(&html, |slot| match slot {
        ResourceBinding::Remote { index } => Some(format!(
            "mailx-body://localhost/remote/owner/{index}?token=opaque"
        )),
        _ => None,
    });
    assert!(allowed.contains("src=\"mailx-body://localhost/remote/owner/0?token=opaque\""));
    assert!(!allowed.contains("evil.invalid"));
}

#[test]
fn remote_background_attributes_are_inert_until_host_binding() {
    let rendered = rendered_html(
        r#"<table background="https://cdn.example/hero.png"><tr><td><img src="https://cdn.example/photo.png" width="300" height="200"></td></tr></table>"#,
    );
    let html = rendered.sanitized_html.unwrap();
    assert_eq!(rendered.remote_images_blocked, 2);
    assert!(
        html.contains(r#"data-mailx-bg-remote="https://cdn.example/hero.png""#),
        "{html}"
    );
    assert!(!html.contains("background="), "{html}");

    let blocked = bind_resources(&html, |_| None);
    assert!(!blocked.contains("background="), "{blocked}");
    assert!(!blocked.contains("data-mailx-"), "{blocked}");
    assert!(!blocked.contains("cdn.example"), "{blocked}");

    let allowed = bind_resources(&html, |slot| match slot {
        ResourceBinding::Remote { index } => Some(format!(
            "mailx-body://localhost/remote/owner/{index}?token=opaque"
        )),
        _ => None,
    });
    assert!(
        allowed.contains(r#"background="mailx-body://localhost/remote/owner/0?token=opaque""#),
        "{allowed}"
    );
    assert!(
        allowed.contains(r#"src="mailx-body://localhost/remote/owner/1?token=opaque""#),
        "{allowed}"
    );
    assert!(!allowed.contains("data-mailx-"), "{allowed}");
    assert!(!allowed.contains("cdn.example"), "{allowed}");
}

#[test]
fn remote_background_slots_share_the_document_order_and_route_as_images() {
    let sanitized = rendered_html(concat!(
        r#"<table background="https://cdn.example/hero.png"><tr><td>"#,
        r#"<img src="https://cdn.example/inline.png" width="600" height="200">"#,
        r#"</td></tr></table>"#,
        r#"<table background="cid:still-local"></table>"#,
        r#"<table background="relative-bg.png"></table>"#,
    ))
    .sanitized_html
    .unwrap();
    assert_eq!(
        remote_images(&sanitized),
        [
            "https://cdn.example/hero.png",
            "https://cdn.example/inline.png"
        ]
    );
    let slots = remote_image_slots(&sanitized);
    assert_eq!(
        slots
            .iter()
            .map(|slot| slot.url.as_str())
            .collect::<Vec<_>>(),
        remote_images(&sanitized)
    );
    assert_eq!(slots[0].role, RemoteImageRole::Content);
    assert!(!slots[0].hidden_tracking);
    assert_eq!(slots[1].role, RemoteImageRole::Important);

    let bound = bind_resources(&sanitized, |binding| match binding {
        ResourceBinding::Remote { index } => Some(format!(
            "mailx-body://localhost/remote/owner/{index}?token=opaque"
        )),
        ResourceBinding::Part { content_id } => Some(format!(
            "mailx-body://localhost/part/owner/{content_id}?token=opaque"
        )),
        _ => None,
    });
    assert!(
        bound.contains(r#"background="mailx-body://localhost/remote/owner/0?token=opaque""#),
        "{bound}"
    );
    assert!(
        bound.contains(r#"src="mailx-body://localhost/remote/owner/1?token=opaque""#),
        "{bound}"
    );
    assert!(
        bound
            .contains(r#"background="mailx-body://localhost/part/owner/still-local?token=opaque""#),
        "{bound}"
    );
}

#[test]
fn web_body_binding_keeps_resources_under_the_document_prefix() {
    let html = concat!(
        r#"<img data-mailx-remote="https://sender.example/pixel">"#,
        r#"<img data-mailx-cid="photo"><table data-mailx-bg-part="2"></table>"#,
        r#"<a data-mailx-link="0">Link</a><a data-mailx-action="1">Action</a>"#,
    );
    for origin in ["http://127.0.0.1:8081", "https://body.mail.example"] {
        let prefix = format!("{origin}/body/message/document-token");
        let bound = bind_resources_with_prefix(html, &format!("{prefix}/"), |binding| {
            let path = match binding {
                ResourceBinding::Remote { index } => format!("remote/{index}"),
                ResourceBinding::Part { content_id } => format!("part/{content_id}"),
                ResourceBinding::PartIndex { index } => format!("partindex/{index}"),
                ResourceBinding::Link { index } => format!("link/{index}"),
                ResourceBinding::Action { index } => format!("action/{index}"),
            };
            Some(format!("{prefix}/{path}"))
        });
        for (attribute, path) in [
            ("src", "remote/0"),
            ("src", "part/photo"),
            ("background", "partindex/2"),
            ("href", "link/0"),
            ("href", "action/1"),
        ] {
            assert!(
                bound.contains(&format!(r#"{attribute}="{prefix}/{path}""#)),
                "{bound}"
            );
        }
        assert!(!bound.contains("data-mailx-"), "{bound}");
    }
}

#[test]
fn web_body_binding_rejects_invalid_origins_prefixes_and_routes() {
    let html = r#"<img data-mailx-part="2">"#;
    let prefix = "https://body.mail.example/body/message/token";
    let valid_url = format!("{prefix}/partindex/2");
    for url in [
        "https://outside.example/body/message/token/partindex/2",
        "http://body.mail.example/body/message/token/partindex/2",
        "https://body.mail.example:8443/body/message/token/partindex/2",
        "https://body.mail.example/body/message/another-token/partindex/2",
        "https://body.mail.example/body/message/token-extra/partindex/2",
        "https://body.mail.example/body/message/token/part/2",
        "https://body.mail.example/body/message/token/partindex/",
        "https://body.mail.example/body/message/token/partindex/2?extra",
        "https://body.mail.example/body/message/token/partindex/2#fragment",
        "https://user@body.mail.example/body/message/token/partindex/2",
    ] {
        let bound = bind_resources_with_prefix(html, prefix, |_| Some(url.to_owned()));
        assert_eq!(bound, "<img>", "{url}");
    }
    for prefix in [
        "mailx-body://body.mail.example/body/message/token",
        "https://user@body.mail.example/body/message/token",
        "https://body.mail.example/body/message/token?extra",
        "https://body.mail.example/body/message/token#fragment",
        "/body/message/token",
    ] {
        let bound = bind_resources_with_prefix(html, prefix, |_| Some(valid_url.clone()));
        assert_eq!(bound, "<img>", "{prefix}");
    }
}

#[test]
fn web_body_binding_supports_root_relative_single_port_prefix_and_blocks_escapes() {
    let html = concat!(
        r#"<img data-mailx-part="0">"#,
        r#"<a data-mailx-link="1">Open</a>"#,
    );
    let prefix = "/body/message/token";
    let bound = bind_resources_with_prefix(html, prefix, |binding| match binding {
        ResourceBinding::PartIndex { index } => Some(format!("{prefix}/partindex/{index}")),
        ResourceBinding::Link { index } => Some(format!("{prefix}/link/{index}")),
        _ => None,
    });
    assert!(
        bound.contains(r#"src="/body/message/token/partindex/0""#),
        "{bound}"
    );
    assert!(
        bound.contains(r#"href="/body/message/token/link/1""#),
        "{bound}"
    );

    let img_html = r#"<img data-mailx-part="0">"#;
    for bad in [
        "//evil.example/body/message/token/partindex/0",
        "https://evil.example/body/message/token/partindex/0",
        "http://mailx-relative.invalid/body/message/token/partindex/0",
        "/body/other/token/partindex/0",
        "/body/message/token/../token/partindex/0",
        "/body/message/token/partindex/0?extra=1",
        "/body/message/token/partindex/0#frag",
        r"/body/message/token\partindex/0",
    ] {
        let out = bind_resources_with_prefix(img_html, prefix, |_| Some(bad.to_owned()));
        assert_eq!(out, "<img>", "{bad}");
    }
}

#[test]
fn gif_and_webp_preserve_their_native_formats() {
    use image::{DynamicImage, ImageFormat};
    for (format, mime) in [
        (ImageFormat::Gif, "image/gif"),
        (ImageFormat::WebP, "image/webp"),
    ] {
        let mut data = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(2, 3)
            .write_to(&mut data, format)
            .unwrap();
        let rendered = validate_image(data.get_ref(), mime).unwrap();
        assert_eq!(rendered.mime_type, mime);
        assert_eq!(image::guess_format(&rendered.bytes).unwrap(), format);
        assert_eq!(rendered.bytes, data.into_inner());
        assert!(validate_image(b"not an image", mime).is_err());
    }
}

#[test]
fn document_title_text_does_not_leak_into_the_body() {
    let result = rendered_html(
        "<html><head><title>Subject line</title></head><body><p>Hello</p></body></html>",
    );
    let html = result.sanitized_html.unwrap();
    assert!(!html.contains("Subject line"), "{html}");
    assert!(html.contains("Hello"));
    assert_eq!(result.plain_text.as_deref(), Some("Hello"));
}

#[test]
fn body_and_legacy_layout_attributes_survive_for_centering() {
    let html = rendered_html(
        r##"<html><body bgcolor="#eee" style="text-align:center" onload="x()"><table align="center" width="600" cellpadding="0" border="0"><tr><td align="center" valign="top">x</td></tr></table><div align="center">y</div></body></html>"##,
    )
    .sanitized_html
    .unwrap();
    assert!(
        !html.contains("<body") && !html.contains("onload"),
        "{html}"
    );
    assert!(
        html.contains(r#"class="mailx-body""#) && html.contains(r##"bgcolor="#eee""##),
        "{html}"
    );
    for expected in [
        r#"width="600""#,
        r#"cellpadding="0""#,
        r#"valign="top""#,
        r#"<div align="center">y"#,
    ] {
        assert!(html.contains(expected), "{expected} in {html}");
    }
}

#[test]
fn harmless_presentational_markup_and_css_are_kept() {
    let html = rendered_html(
        r##"<style>
        #hdr{color:red} a[href^="https"]{color:blue} td:not(.x){padding:1px}
        @media (max-width:600px){.w{width:100%}} @media (prefers-color-scheme:dark){p{color:white}}
        .b{background:linear-gradient(#fff,#eee);box-shadow:0 0 1px #000;word-wrap:break-word;border-top-color:#ccc}
        </style><section id="hdr"><font color="red" size="2">a</font><big>b</big>
        <table><tfoot><tr><td nowrap>c</td></tr></tfoot></table></section>"##,
    )
    .sanitized_html
    .unwrap();
    for expected in [
        "#hdr{color:red}",
        r#"a[href^="https"]{color:blue}"#,
        "td:not(.x){padding:1px}",
        "@media (max-width:600px){.w{width:100%}}",
        "linear-gradient(",
        "box-shadow:",
        "word-wrap:break-word",
        "border-top-color:#ccc",
        "<font",
        "<tfoot",
        "<section",
        r#"id="hdr""#,
    ] {
        assert!(html.contains(expected), "{expected} in {html}");
    }
    assert!(!html.contains("prefers-color-scheme"), "{html}");
}

#[test]
fn relaxed_css_and_markup_still_block_active_or_remote_content() {
    let result = rendered_html(
        r##"<style>a[x="\3c /style>"]{color:red}
        .a{background:linear-gradient(url(https://t.example/x.png),#fff)}
        .b{background-image:url("https://t.example/y.png")}
        @media screen{.c{background:url(https://t.example/z.png)}}
        @import url(https://t.example/i.css); @font-face{src:url(https://t.example/f.woff)}
        </style><form action="https://t.example"><input name=x></form><button>go</button>
        <svg><script>1</script></svg><video src="https://t.example/v.mp4"></video>
        <div id="x" onclick="alert(1)" aria-label="ok">kept</div>"##,
    );
    let html = result.sanitized_html.unwrap();
    for forbidden in [
        "<script",
        "alert(1)",
        "t.example",
        "<form",
        "<input",
        "<button",
        "<svg",
        "<video",
        "onclick",
    ] {
        assert!(!html.contains(forbidden), "{forbidden} in {html}");
    }
    assert!(
        html.contains("kept") && html.contains(r#"aria-label="ok""#),
        "{html}"
    );
}

#[test]
fn body_marker_merges_with_existing_class_and_cannot_be_forged_into_other_attributes() {
    let html = rendered_html(r#"<body class="x"><p data-mailx-body="1" class="y">t</p></body>"#)
        .sanitized_html
        .unwrap();
    assert!(html.contains(r#"class="mailx-body x""#), "{html}");
    assert!(!html.contains("data-mailx-body"), "{html}");
}

#[test]
fn favicons_are_validated_under_limits_and_preserve_ico_format() {
    use image::{DynamicImage, ImageFormat};
    let mut ico = std::io::Cursor::new(Vec::new());
    DynamicImage::new_rgba8(32, 32)
        .write_to(&mut ico, ImageFormat::Ico)
        .unwrap();
    for mime in ["image/x-icon", "image/vnd.microsoft.icon", "IMAGE/ICO"] {
        let rendered = validate_image(ico.get_ref(), mime).unwrap();
        assert_eq!(rendered.mime_type, "image/x-icon", "{mime}");
        assert_eq!(
            image::guess_format(&rendered.bytes).unwrap(),
            ImageFormat::Ico
        );
        assert_eq!(rendered.bytes, *ico.get_ref());
    }
    // The bytes decide the served type, so another label still resolves to ICO.
    let rendered = validate_image(ico.get_ref(), "image/png").unwrap();
    assert_eq!(rendered.mime_type, "image/x-icon");
    assert!(validate_image(b"\0\0\x01\0\x01\0 not really an icon", "image/x-icon").is_err());
    assert!(validate_image(b"", "image/x-icon").is_err());
}

#[test]
fn blockquote_type_cite_survives_so_quotes_can_be_recognized() {
    let html = rendered_html(
        r#"<div>ok</div><blockquote type="cite" onclick="x()"><div>old</div></blockquote>"#,
    )
    .sanitized_html
    .unwrap();
    assert!(html.contains(r#"<blockquote type="cite">"#), "{html}");
    assert!(!html.contains("onclick"));
    // Bumped together with the sanitizer change so cached bodies are rebuilt.
    assert_eq!(SANITIZER_VERSION, 11);
}

#[test]
fn self_closed_div_does_not_swallow_following_blocks() {
    // The verification-code template marks its gradient divider with XML-style
    // `<div .../>`; HTML keeps that div open, so every following block would be
    // laid out inside a 3px box and clipped by the reader's scrolling root.
    let html = rendered_html(concat!(
        r#"<div style="width:800px">"#,
        r#"<div style="height:3px; background-image:linear-gradient(to right,#c021d6,#0ef2dd)"/>"#,
        r#"<div style="padding:16px 0;background:#F4F4F4">邮件验证码</div>"#,
        r#"<div style="padding:0 37px">您好！验证码：<b>968258</b></div>"#,
        r#"</div>"#,
    ))
    .sanitized_html
    .unwrap();
    let document = scraper::Html::parse_fragment(&html);
    let divider = document
        .tree
        .root()
        .descendants()
        .find(|node| {
            node.value().as_element().is_some_and(|element| {
                element.name() == "div"
                    && element
                        .attr("style")
                        .is_some_and(|style| style.contains("height:3px"))
            })
        })
        .expect("divider kept");
    assert!(
        !divider.descendants().any(|node| {
            node.value()
                .as_text()
                .is_some_and(|text| text.text.contains("968258"))
        }),
        "{html}"
    );
    let sibling = divider.next_sibling().expect("title follows divider");
    assert!(
        sibling.descendants().any(|node| {
            node.value()
                .as_text()
                .is_some_and(|text| text.text.contains("邮件验证码"))
        }),
        "{html}"
    );
}

#[test]
fn self_closing_normalization_leaves_void_raw_text_and_attributes_alone() {
    assert_eq!(
        html::expand_self_closing_tags(concat!(
            r#"<p title="<span/>">x<br/><img src="cid:a"/></p>"#,
            r#"<style>.a:before { content: "<div/>"; }</style>"#,
            r#"<script>if (a <b) { x = "<div/>"; }</script>"#,
            r#"a<!-- <div/> -->b<textarea><div/></textarea>"#,
            r#"<p>1 < 2</p>"#,
        )),
        concat!(
            r#"<p title="<span/>">x<br/><img src="cid:a"/></p>"#,
            r#"<style>.a:before { content: "<div/>"; }</style>"#,
            r#"<script>if (a <b) { x = "<div/>"; }</script>"#,
            r#"a<!-- <div/> -->b<textarea><div/></textarea>"#,
            r#"<p>1 < 2</p>"#,
        )
    );
    assert_eq!(
        html::expand_self_closing_tags(r#"<div style="height:3px"/><p>x</p><DIV />"#),
        r#"<div style="height:3px"></div><p>x</p><DIV ></div>"#
    );
    // A slash inside an unquoted attribute value belongs to the value, not to a
    // self-closing marker, and must survive unchanged.
    assert_eq!(
        html::expand_self_closing_tags(r#"<a href=https://example.com/>正文</a>"#),
        r#"<a href=https://example.com/>正文</a>"#
    );
    assert_eq!(
        html::expand_self_closing_tags(
            r#"<a href="https://example.com/"/><img src=https://example.com/a.png/>"#
        ),
        r#"<a href="https://example.com/"></a><img src=https://example.com/a.png/>"#
    );
    // A document whose self-closed divider stays empty keeps its content after it.
    let html =
        html::sanitize(r#"<div style="height:3px"/><div>正文</div><br/><img src="cid:a"/>"#).html;
    assert!(html.contains("></div>"), "{html}");
    assert!(html.contains("正文"), "{html}");
    assert!(html.contains("<br>") && !html.contains("</br>"), "{html}");
    assert!(!html.contains("</img>"), "{html}");
}

#[test]
fn sanitizer_strips_dom_clobbering_name_attribute_and_form_tags() {
    let html = rendered_html(
        r#"<form name="addEventListener"><img name="body" src="cid:a"><object name="parent"></object><embed name="document"></form><p>safe</p>"#,
    )
    .sanitized_html
    .unwrap();
    assert!(!html.contains("name="), "{html}");
    assert!(!html.contains("<form"), "{html}");
    assert!(!html.contains("<object"), "{html}");
    assert!(!html.contains("<embed"), "{html}");
    assert!(html.contains("safe"), "{html}");
}

#[test]
fn prepare_autosize_html_strips_viewport_feedback_css_and_keeps_width_rules() {
    let raw = concat!(
        "<style>",
        "@media (min-height: 300px) { .h { color: red; } }",
        "@media (orientation: portrait) { .o { color: orange; } }",
        "@media (aspect-ratio: 16/9) { .ar { color: yellow; } }",
        "@media (min-block-size: 200px) { .bs { color: purple; } }",
        "@media (max-width: 600px) { .w { color: green; } }",
        ".box { height: 100vh; min-height: 50svh; max-height: 80lvh; padding-top: 10dvh; ",
        "margin-top: 5vmin; margin-bottom: 5vmax; block-size: 20vb; width: calc(100% - 10dvb); ",
        "position: fixed !important; font-size: 14px; }",
        "</style>",
        "<div style=\"height: 40svb; position: sticky; width: 50vw; color: blue\">ok</div>"
    );
    let sanitized = rendered_html(raw).sanitized_html.unwrap();
    let autosized = prepare_autosize_html(&sanitized);
    for forbidden in [
        "min-height: 300px",
        "min-height:300px",
        "orientation",
        "aspect-ratio",
        "min-block-size",
        "100vh",
        "50svh",
        "80lvh",
        "10dvh",
        "5vmin",
        "5vmax",
        "20vb",
        "10dvb",
        "40svb",
        "fixed",
        "sticky",
    ] {
        assert!(
            !autosized.contains(forbidden),
            "leaked `{forbidden}` in {autosized}"
        );
    }
    assert!(autosized.contains("max-width"), "{autosized}");
    assert!(autosized.contains("font-size:14px"), "{autosized}");
    assert!(autosized.contains("width:50vw"), "{autosized}");
    assert!(autosized.contains("color:blue"), "{autosized}");

    // Re-serializing `<style>` for autosize must keep CSS-escaped `</style>`
    // escaped so it can never break out of the style block into HTML markup.
    let breakout = rendered_html(
        r#"<style>a[title="\3c /style\3e \3c img src=x\3e "] { color: red; }</style><p>hi</p>"#,
    )
    .sanitized_html
    .unwrap();
    let autosized_breakout = prepare_autosize_html(&breakout);
    assert!(!autosized_breakout.contains("<img"), "{autosized_breakout}");
    assert_eq!(
        autosized_breakout.matches("</style>").count(),
        1,
        "{autosized_breakout}"
    );
    assert!(autosized_breakout.contains("hi"), "{autosized_breakout}");
}

#[test]
fn header_folded_pdf_attachment_extensions_are_repaired() {
    let raw = email(
        "multipart/mixed; boundary=m",
        concat!(
            "--m\r\nContent-Type: text/plain\r\n\r\nhi\r\n",
            "--m\r\nContent-Type: application/pdf\r\n",
            "Content-Disposition: attachment; filename=\"report.pd\r\n f\"\r\n\r\nPDF1\r\n",
            "--m\r\nContent-Type: application/octet-stream\r\n",
            "Content-Disposition: attachment; filename=\"=?UTF-8?B?5bm05bqm5oql5ZGKLnBk?=\r\n f\"\r\n\r\nPDF2\r\n",
            "--m--\r\n",
        ),
    );
    let rendered = render(&raw, "owner").unwrap();
    let names: Vec<_> = rendered
        .parts
        .iter()
        .filter_map(|part| part.filename.as_deref())
        .collect();
    assert_eq!(names, vec!["report.pdf", "年度报告.pdf"]);

    let forwarded = attachment_contents(&raw).unwrap();
    let forwarded_names: Vec<_> = forwarded
        .iter()
        .filter_map(|file| file.file_name.as_deref())
        .collect();
    assert_eq!(forwarded_names, vec!["report.pdf", "年度报告.pdf"]);
}

#[test]
fn attachment_names_mixing_plain_text_and_encoded_words_keep_their_extension() {
    let raw = email(
        "multipart/mixed; boundary=m",
        concat!(
            "--m\r\nContent-Type: text/plain\r\n\r\nhi\r\n",
            // No space before the encoded word (#987).
            "--m\r\nContent-Type: application/octet-stream; name=\"发票2026=?GBK?Q?5170=2Ezip?=\"\r\n",
            "Content-Disposition: attachment; filename=\"发票2026=?GBK?Q?5170=2Ezip?=\"\r\n\r\nZIP1\r\n",
            // Folded between the plain text and the word, name parameter only.
            "--m\r\nContent-Type: application/octet-stream; name=\"发票2026\r\n =?GBK?Q?5171=2Ezip?=\"\r\n",
            "Content-Disposition: attachment\r\n\r\nZIP2\r\n",
            // No declared type: the decoded extension marks it as a binary file.
            "--m\r\nContent-Disposition: attachment; filename=\"账单=?UTF-8?B?LnBkZg==?=\"\r\n\r\nPDF\r\n",
            "--m--\r\n",
        ),
    );
    let expected = ["发票20265170.zip", "发票2026 5171.zip", "账单.pdf"];
    let rendered = render(&raw, "owner").unwrap();
    let parts: Vec<_> = rendered
        .parts
        .iter()
        .map(|part| (part.filename.as_deref().unwrap(), part.mime_type.as_str()))
        .collect();
    assert_eq!(
        parts,
        expected.map(|name| (name, "application/octet-stream"))
    );

    let forwarded = attachment_contents(&raw).unwrap();
    let forwarded_names: Vec<_> = forwarded
        .iter()
        .filter_map(|file| file.file_name.as_deref())
        .collect();
    assert_eq!(forwarded_names, expected);

    let selected = rendered.parts.iter().map(|part| part.part_index).collect();
    let bytes = attachment_archive(&raw, selected).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(zip.len(), expected.len());
    for name in expected {
        assert!(zip.by_name(name).is_ok(), "{name}");
    }
}

#[test]
fn blocked_remote_images_render_layout_preserving_placeholders_and_hide_pixels() {
    let input = concat!(
        r#"<p>Intro</p>"#,
        r#"<img src="https://cdn.example/open.gif" width="1" height="1">"#,
        r#"<img src="https://cdn.example/zero.gif" width="0" height="20">"#,
        r#"<img src="https://cdn.example/hidden.png" width="300" height="120" style="display:none">"#,
        r#"<img src="https://cdn.example/inv.png" width="300" height="120" style="visibility:hidden">"#,
        r#"<img src="https://cdn.example/op0.png" width="300" height="120" style="opacity:0">"#,
        r#"<img src="https://cdn.example/spacer.gif" width="1" height="24">"#,
        r#"<img src="https://cdn.example/icon.png" width="24" height="24" alt="GitHub">"#,
        r#"<img src="https://cdn.example/avatar.png" width="48" height="48" alt="Alice" style="border-radius:50%">"#,
        r#"<img src="https://cdn.example/banner.jpg" width="600" height="240" alt="Summer Sale" style="display:block;margin:0 auto;border:0;font-size:0;color:transparent">"#,
        r#"<img src="https://cdn.example/logo.png" width="120" height="32" alt="Stripe">"#,
        r#"<img src="https://cdn.example/unsized.png" alt="Diagram">"#,
        r#"<img src="cid:inline-ok" width="100" height="40" alt="Inline">"#,
    );
    let sanitized = rendered_html(input).sanitized_html.unwrap();
    assert_eq!(remote_images(&sanitized).len(), 11);

    let blocked = bind_resources(&sanitized, |binding| match binding {
        ResourceBinding::Part { content_id } => Some(format!(
            "mailx-body://localhost/part/owner/{content_id}?token=t"
        )),
        _ => None,
    });

    // No unresolved remote `<img>` remains; only the CID image stays an `<img>`.
    assert_eq!(blocked.matches("<img").count(), 1, "{blocked}");
    assert!(
        blocked.contains(r#"src="mailx-body://localhost/part/owner/inline-ok?token=t""#),
        "{blocked}"
    );
    assert!(!blocked.contains("data-mailx-"), "{blocked}");
    assert!(!blocked.contains("<svg"), "{blocked}");
    assert!(!blocked.contains("url("), "{blocked}");

    // 5 hidden / tracking pixels collapse to `.mailx-blocked-pixel`.
    assert_eq!(
        blocked.matches("mailx-blocked-pixel").count(),
        5,
        "{blocked}"
    );

    // Thin spacer GIF preserves layout dimensions transparently.
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-spacer" aria-hidden="true" style="width:1px;height:24px"></span>"#
        ),
        "{blocked}"
    );

    // Compact social icon and circular avatar use compact placeholder with accessible label and no overflowing caption text.
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-image mailx-blocked-image--compact" data-blocked-remote="6" role="img" aria-label="GitHub" title="GitHub" style="width:24px;height:24px"><span class="mailx-blocked-image__icon" aria-hidden="true"></span></span>"#
        ),
        "{blocked}"
    );
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-image mailx-blocked-image--compact" data-blocked-remote="7" role="img" aria-label="Alice" title="Alice" style="width:48px;height:48px;border-radius:50%"><span class="mailx-blocked-image__icon" aria-hidden="true"></span></span>"#
        ),
        "{blocked}"
    );

    // Hero banner maps `display:block` to `--block`, stacks via `--tall`, preserves responsive `aspect-ratio` & `margin`, and drops `border:0`/`font-size:0`/`color:transparent`.
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-image mailx-blocked-image--block mailx-blocked-image--tall" data-blocked-remote="8" role="img" aria-label="Summer Sale" title="Summer Sale" style="width:600px;aspect-ratio:600/240;margin:0 auto"><span class="mailx-blocked-image__icon" aria-hidden="true"></span><span class="mailx-blocked-image__alt">Summer Sale</span></span>"#
        ),
        "{blocked}"
    );
    assert!(!blocked.contains("border:0"), "{blocked}");
    assert!(!blocked.contains("font-size:0"), "{blocked}");
    assert!(!blocked.contains("color:transparent"), "{blocked}");

    // Medium horizontal logo stays horizontal (no `--tall`) with caption.
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-image" data-blocked-remote="9" role="img" aria-label="Stripe" title="Stripe" style="width:120px;aspect-ratio:120/32"><span class="mailx-blocked-image__icon" aria-hidden="true"></span><span class="mailx-blocked-image__alt">Stripe</span></span>"#
        ),
        "{blocked}"
    );

    // Unsized image with alt renders standard unsized placeholder with caption.
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-image mailx-blocked-image--unsized" data-blocked-remote="10" role="img" aria-label="Diagram" title="Diagram"><span class="mailx-blocked-image__icon" aria-hidden="true"></span><span class="mailx-blocked-image__alt">Diagram</span></span>"#
        ),
        "{blocked}"
    );

    // When remote images are later allowed, the exact same sanitized HTML binds back to real `<img>` tags.
    let allowed = bind_resources(&sanitized, |binding| match binding {
        ResourceBinding::Remote { index } => Some(format!(
            "mailx-body://localhost/remote/owner/{index}?token=t"
        )),
        ResourceBinding::Part { content_id } => Some(format!(
            "mailx-body://localhost/part/owner/{content_id}?token=t"
        )),
        _ => None,
    });
    assert!(!allowed.contains("mailx-blocked-"), "{allowed}");
    assert_eq!(allowed.matches("<img").count(), 12, "{allowed}");
    assert!(
        allowed.contains(r#"src="mailx-body://localhost/remote/owner/10?token=t""#),
        "{allowed}"
    );
}

#[test]
fn blocked_remote_image_placeholders_escape_hostile_alt_and_title_attributes() {
    let input = r#"<p>Readable body</p><img src="https://cdn.example/a.png" width="320" height="140" alt="<script>alert(1)</script><img src=x onerror=1>" title="&quot; onclick=&quot;evil()">"#;
    let sanitized = rendered_html(input).sanitized_html.unwrap();
    let blocked = bind_resources(&sanitized, |_| None);

    assert!(blocked.contains("Readable body"), "{blocked}");
    assert!(blocked.contains("mailx-blocked-image"), "{blocked}");
    assert!(!blocked.contains("<script>"), "{blocked}");
    assert!(!blocked.contains("<img"), "{blocked}");
    assert!(!blocked.contains("onclick=\"evil"), "{blocked}");
    assert!(
        blocked.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{blocked}"
    );
}

#[test]
fn bind_stamps_blocked_remote_and_inline_data_image_indices_and_strips_forged_attrs() {
    let input = format!(
        concat!(
            r#"<img src="https://example.com/pixel.gif" width="1" height="1">"#,
            r#"<img src="https://example.com/banner.png" width="320" height="180" alt="Banner">"#,
            r#"<img src="https://example.com/spacer.gif" width="8" height="8">"#,
            r#"<img src="data:image/png;base64,{png}" alt="Inline">"#,
            r#"<div data-blocked-remote="0" data-inline-image="0">x</div>"#,
            r#"<img src="data:image/png;base64,{png}" data-inline-image="99" data-blocked-remote="99" alt="Second">"#,
        ),
        png = PNG,
    );
    let sanitized = rendered_html(&input).sanitized_html.unwrap();
    let blocked = bind_resources(&sanitized, |_| None);

    // Visible blocked image gets its remote slot index (1); pixel and spacer do not.
    assert!(
        blocked.contains(
            r#"<span class="mailx-blocked-image mailx-blocked-image--tall" data-blocked-remote="1""#
        ),
        "{blocked}"
    );
    assert!(
        blocked.contains(r#"<span class="mailx-blocked-pixel" aria-hidden="true"></span>"#),
        "{blocked}"
    );
    assert!(
        blocked.contains(r#"<span class="mailx-blocked-spacer" aria-hidden="true" style="width:8px;height:8px"></span>"#),
        "{blocked}"
    );
    assert!(!blocked.contains(r#"data-blocked-remote="0""#), "{blocked}");
    assert!(!blocked.contains(r#"data-blocked-remote="2""#), "{blocked}");
    assert!(
        !blocked.contains(r#"data-blocked-remote="99""#),
        "{blocked}"
    );
    assert!(!blocked.contains(r#"data-inline-image="99""#), "{blocked}");
    assert!(
        blocked.contains(r#"<div>x</div>"#),
        "forged data-* attributes on non-image elements are stripped: {blocked}"
    );
    assert!(blocked.contains(r#"data-inline-image="0""#), "{blocked}");
    assert!(blocked.contains(r#"data-inline-image="1""#), "{blocked}");

    // `data_image_at` decodes valid inline data images and rejects out-of-range indices.
    let decoded_inline = html::data_image_at(&sanitized, 0).expect("first inline data image");
    assert_eq!(decoded_inline.mime_type, "image/png");
    assert_eq!(
        html::data_image_at(&sanitized, 2).err(),
        Some(RenderError::MissingPart)
    );

    let rgba = decode_rgba(&decoded_inline).expect("decode RGBA");
    assert_eq!((rgba.width, rgba.height), (1, 1));
    assert_eq!(rgba.rgba.len(), 4);
}

#[test]
fn deferred_attachment_exposes_the_section_and_the_headers_its_fetch_needs() {
    const PARTIAL: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <stub@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n--outer\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8BIT\r\n\r\nsynthetic body\r\n--outer\r\nContent-Type: application/pdf; name=\"big.pdf\"\r\nContent-Disposition: attachment; filename=\"big.pdf\"\r\nContent-Transfer-Encoding: BASE64\r\nX-MailX-Deferred-Attachment: 12\r\nX-MailX-Section: 2\r\n\r\n\r\n--outer--\r\n";
    let rendered = render_stored(PARTIAL, "stub-message", true).unwrap();
    let pdf = rendered
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("big.pdf"))
        .expect("deferred attachment is listed");
    let deferred = deferred_attachment(PARTIAL, pdf.part_index).expect("deferred stub");
    assert_eq!(deferred.section, "2");
    assert_eq!(deferred.size, Some(12));
    let decoded = decode_deferred_attachment(&deferred, b"UERGIGRhdGE=").unwrap();
    assert_eq!(decoded, b"PDF data");

    // The text body and a complete (non-deferred) attachment carry no section.
    assert!(deferred_attachment(PARTIAL, 0).is_none());
    assert!(deferred_attachment(PARTIAL, 1).is_none());
    let complete_raw = String::from_utf8(PARTIAL.to_vec()).unwrap().replace(
        "X-MailX-Deferred-Attachment: 12\r\nX-MailX-Section: 2\r\n\r\n\r\n",
        "\r\nUERGIGRhdGE=\r\n",
    );
    let complete = render_stored(complete_raw.as_bytes(), "complete", true).unwrap();
    let pdf = complete
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("big.pdf"))
        .unwrap();
    assert!(deferred_attachment(complete_raw.as_bytes(), pdf.part_index).is_none());
}

#[test]
fn deferred_section_decoder_streams_base64_across_chunk_boundaries() {
    const PARTIAL: &[u8] = b"From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <stub@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n--outer\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8BIT\r\n\r\nsynthetic body\r\n--outer\r\nContent-Type: application/pdf; name=\"big.pdf\"\r\nContent-Disposition: attachment; filename=\"big.pdf\"\r\nContent-Transfer-Encoding: BASE64\r\nX-MailX-Deferred-Attachment: 12\r\nX-MailX-Section: 2\r\n\r\n\r\n--outer--\r\n";
    let rendered = render_stored(PARTIAL, "stub-message", true).unwrap();
    let pdf = rendered
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("big.pdf"))
        .unwrap();
    let deferred = deferred_attachment(PARTIAL, pdf.part_index).unwrap();
    assert_eq!(deferred.encoding.as_deref(), Some("base64"));
    assert!(!deferred.is_text);
    let mut decoder = DeferredSectionDecoder::for_deferred(&deferred).expect("base64 streams");
    let mut out = Vec::new();
    for chunk in b"UERGIGRhdGE=".chunks(3) {
        decoder
            .push(chunk, &mut |bytes| {
                out.extend_from_slice(bytes);
                Ok(())
            })
            .unwrap();
    }
    decoder
        .finish(&mut |bytes| {
            out.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(out, b"PDF data");

    // A text part keeps the buffered path for its charset conversion.
    let text = DeferredAttachment {
        section: "1".into(),
        size: None,
        headers: Vec::new(),
        encoding: Some("base64".into()),
        is_text: true,
    };
    assert!(DeferredSectionDecoder::for_deferred(&text).is_none());
}

#[test]
fn unclosed_multipart_alternative_recovers_html_while_preserving_boundaries() {
    let missing_end = concat!(
        "From: sender@example.test\r\n",
        "To: user@example.test\r\n",
        "Subject: Unclosed\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/alternative; boundary=\"mx-test\"\r\n",
        "\r\n",
        "--mx-test\r\n",
        "Content-Type: text/plain; charset=\"utf-8\"\r\n",
        "\r\n",
        "\r\n",
        "--mx-test\r\n",
        "Content-Type: text/html; charset=\"utf-8\"\r\n",
        "Content-Transfer-Encoding: base64\r\n",
        "\r\n",
        "PHA+SGVsbG88L3A+\r\n",
    );
    let with_end = format!("{missing_end}--mx-test--\r\n");
    assert_eq!(
        with_end.as_bytes().strip_prefix(missing_end.as_bytes()),
        Some(b"--mx-test--\r\n".as_slice())
    );

    let recovered = render(missing_end.as_bytes(), "owner").unwrap();
    let baseline = render(with_end.as_bytes(), "owner").unwrap();
    assert_eq!(recovered.sanitized_html, baseline.sanitized_html);
    assert!(
        recovered
            .sanitized_html
            .as_deref()
            .is_some_and(|html| html.contains("Hello")),
        "{:?}",
        recovered.sanitized_html
    );
    assert_eq!(recovered.plain_text.as_deref(), Some("Hello"));

    // GB2312 HTML without trailing newline or closing boundary also recovers cleanly.
    let mut gb_msg = Vec::new();
    gb_msg.extend_from_slice(
        concat!(
            "From: admin@qq.example\r\n",
            "Subject: Birthday\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/alternative; boundary=\"qq-2014\"\r\n",
            "\r\n",
            "--qq-2014\r\n",
            "Content-Type: text/plain; charset=\"gb2312\"\r\n",
            "\r\n",
            "\r\n",
            "--qq-2014\r\n",
            "Content-Type: text/html; charset=\"gb2312\"\r\n",
            "\r\n",
            "<p>",
        )
        .as_bytes(),
    );
    // "生日快乐" in GB2312: C9 FA C8 D5 BF EC C0 D6
    gb_msg.extend_from_slice(&[0xC9, 0xFA, 0xC8, 0xD5, 0xBF, 0xEC, 0xC0, 0xD6]);
    gb_msg.extend_from_slice(b"</p>");
    let gb_rendered = render(&gb_msg, "owner").unwrap();
    assert!(
        gb_rendered
            .sanitized_html
            .as_deref()
            .is_some_and(|html| html.contains("生日快乐")),
        "{:?}",
        gb_rendered.sanitized_html
    );

    // Nested unclosed multipart/mixed -> multipart/alternative recovers both HTML and inline/text.
    let nested_unclosed = concat!(
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=\"outer-b\"\r\n",
        "\r\n",
        "--outer-b\r\n",
        "Content-Type: multipart/alternative; boundary=\"inner-b\"\r\n",
        "\r\n",
        "--inner-b\r\n",
        "Content-Type: text/plain; charset=\"utf-8\"\r\n",
        "\r\n",
        "\r\n",
        "--inner-b\r\n",
        "Content-Type: text/html; charset=\"utf-8\"\r\n",
        "\r\n",
        "<p>Nested Hello</p>",
    );
    let nested_rendered = render(nested_unclosed.as_bytes(), "owner").unwrap();
    assert!(
        nested_rendered
            .sanitized_html
            .as_deref()
            .is_some_and(|html| html.contains("Nested Hello"))
    );

    // Partial-download stub rendering (`allow_deferred_stubs = true`) does NOT repair unclosed multiparts.
    assert_eq!(
        render_stored(missing_end.as_bytes(), "owner", true).err(),
        Some(RenderError::Protocol)
    );

    // A multipart whose opening boundary never appears is still rejected as Protocol.
    assert_eq!(
        render(
            &email("multipart/mixed; boundary=absent", "not a boundary"),
            "owner"
        )
        .err(),
        Some(RenderError::Protocol)
    );
}

fn synthetic_binary_pdf() -> Vec<u8> {
    let mut pdf = Vec::new();
    pdf.extend_from_slice(
        b"%PDF-1.7\n\
          %\xE2\xE3\xCF\xD3\n\
          1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
          2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
          3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R >>\nendobj\n\
          4 0 obj\n<< /Length 512 /Filter /FlateDecode >>\nstream\n",
    );
    // High-entropy binary bytes including 0x00, C0 controls, and invalid UTF-8 sequences.
    for i in 0..512u32 {
        let byte = ((i.wrapping_mul(197).wrapping_add(37)) & 0xFF) as u8;
        pdf.push(byte);
    }
    pdf.extend_from_slice(
        b"\nendstream\nendobj\nxref\n0 5\ntrailer\n<< /Root 1 0 R /Size 5 >>\n%%EOF\n",
    );
    pdf
}

#[test]
fn binary_pdf_attachments_with_missing_or_misdeclared_text_content_type_are_preserved_verbatim() {
    use std::io::Read;

    let pdf_bytes = synthetic_binary_pdf();
    let encoded = STANDARD.encode(&pdf_bytes);
    // Sanity check: lossy UTF-8 decoding would significantly inflate and corrupt this PDF.
    let lossy = String::from_utf8_lossy(&pdf_bytes);
    assert!(lossy.len() > pdf_bytes.len());

    let cases: &[(&str, &str, &str)] = &[
        (
            "missing Content-Type",
            "Content-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64",
            "application/octet-stream",
        ),
        (
            "empty malformed Content-Type",
            "Content-Type: ; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64",
            "application/octet-stream",
        ),
        (
            "misdeclared text/plain without charset",
            "Content-Type: text/plain; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64",
            "text/plain",
        ),
        (
            "misdeclared text/plain with utf-8 charset",
            "Content-Type: text/plain; charset=\"utf-8\"; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64",
            "text/plain",
        ),
        (
            "misdeclared text/plain with iso-8859-1 charset and pdf filename",
            "Content-Type: text/plain; charset=\"iso-8859-1\"; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64",
            "text/plain",
        ),
        (
            "misdeclared text/plain with gbk charset and pdf filename",
            "Content-Type: text/plain; charset=\"gbk\"; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64",
            "text/plain",
        ),
        (
            "misdeclared text/plain with iso-8859-1 charset and generic filename",
            "Content-Type: text/plain; charset=\"iso-8859-1\"\r\nContent-Disposition: attachment; filename=\"attachment\"\r\nContent-Transfer-Encoding: base64",
            "text/plain",
        ),
    ];

    for (label, headers, expected_mime) in cases {
        let raw = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n\
             --m\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello\r\n\
             --m\r\n{headers}\r\n\r\n{encoded}\r\n\
             --m--\r\n"
        );
        let rendered = render(raw.as_bytes(), "owner").expect(label);
        let part = rendered
            .parts
            .iter()
            .find(|part| !part.is_inline)
            .expect(label);
        assert_eq!(part.size, pdf_bytes.len() as u64, "{label}: size mismatch");
        assert_eq!(part.mime_type, *expected_mime, "{label}: mime mismatch");

        let single = attachment_content(raw.as_bytes(), part.part_index).expect(label);
        assert_eq!(single.bytes, pdf_bytes, "{label}: attachment_content");

        let all = attachment_contents(raw.as_bytes()).expect(label);
        assert_eq!(all.len(), 1, "{label}: attachment_contents count");
        assert_eq!(all[0].bytes, pdf_bytes, "{label}: attachment_contents");

        let zip_bytes = attachment_archive(
            raw.as_bytes(),
            std::collections::HashSet::from([part.part_index]),
        )
        .expect(label);
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).expect(label);
        let mut entry_bytes = Vec::new();
        zip.by_index(0)
            .expect(label)
            .read_to_end(&mut entry_bytes)
            .expect(label);
        assert_eq!(entry_bytes, pdf_bytes, "{label}: attachment_archive");
    }
}

#[test]
fn raw_transfer_decoding_handles_quoted_printable_raw_8bit_and_nested_rfc822() {
    // 1. Quoted-printable binary payload (with =3D, literal =AZ, soft break, trailing spaces).
    let qp_payload = concat!("%PDF-1.7=0A", "=80=FF=00=3D=AZ=\r\n", "tail=20   ");
    let expected_qp = b"%PDF-1.7\n\x80\xFF\x00==AZtail ";
    let raw_qp = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=qp\r\n\r\n\
         --qp\r\nContent-Type: text/plain\r\n\r\nbody\r\n\
         --qp\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=\"scan.pdf\"\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\r\n{qp_payload}\r\n\
         --qp--\r\n"
    );
    let rendered_qp = render(raw_qp.as_bytes(), "owner").unwrap();
    let qp_part = rendered_qp.parts.iter().find(|p| !p.is_inline).unwrap();
    assert_eq!(qp_part.size, expected_qp.len() as u64);
    assert_eq!(
        attachment_content(raw_qp.as_bytes(), qp_part.part_index)
            .unwrap()
            .bytes,
        expected_qp
    );

    // Compare against the exact same QP body declared as application/octet-stream (mail-parser's native binary path).
    let raw_qp_bin = raw_qp.replace(
        "Content-Type: text/plain\r\nContent-Disposition: attachment",
        "Content-Type: application/octet-stream\r\nContent-Disposition: attachment",
    );
    let rendered_qp_bin = render(raw_qp_bin.as_bytes(), "owner").unwrap();
    let qp_bin_part = rendered_qp_bin.parts.iter().find(|p| !p.is_inline).unwrap();
    assert_eq!(
        attachment_content(raw_qp.as_bytes(), qp_part.part_index)
            .unwrap()
            .bytes,
        attachment_content(raw_qp_bin.as_bytes(), qp_bin_part.part_index)
            .unwrap()
            .bytes
    );

    // 2. Unencoded raw 8bit binary attachment without Content-Type.
    let pdf_bytes = synthetic_binary_pdf();
    let mut raw_8bit = Vec::new();
    raw_8bit.extend_from_slice(
        b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=rawb\r\n\r\n\
          --rawb\r\nContent-Type: text/plain\r\n\r\nbody\r\n\
          --rawb\r\nContent-Disposition: attachment; filename=\"raw.pdf\"\r\n\
          Content-Transfer-Encoding: 8bit\r\n\r\n",
    );
    raw_8bit.extend_from_slice(&pdf_bytes);
    raw_8bit.extend_from_slice(b"\r\n--rawb--\r\n");
    let rendered_8bit = render(&raw_8bit, "owner").unwrap();
    let part_8bit = rendered_8bit.parts.iter().find(|p| !p.is_inline).unwrap();
    assert_eq!(part_8bit.size, pdf_bytes.len() as u64);
    assert_eq!(
        attachment_content(&raw_8bit, part_8bit.part_index)
            .unwrap()
            .bytes,
        pdf_bytes
    );

    // 3. Nested message/rfc822 (both unencoded and base64-encoded) carrying an untyped binary PDF.
    let inner_eml = format!(
        "Subject: inner\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=in\r\n\r\n\
         --in\r\nContent-Type: text/plain\r\n\r\ninner text\r\n\
         --in\r\nContent-Disposition: attachment; filename=\"nested.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n\
         --in--\r\n",
        STANDARD.encode(&pdf_bytes)
    );
    let outer_unencoded = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=out\r\n\r\n\
         --out\r\nContent-Type: text/plain\r\n\r\nouter\r\n\
         --out\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment; filename=\"fwd.eml\"\r\n\r\n\
         {inner_eml}\r\n--out--\r\n"
    );
    let rendered_outer = render(outer_unencoded.as_bytes(), "owner").unwrap();
    let attached_eml = rendered_outer
        .parts
        .iter()
        .find(|p| p.filename.as_deref() == Some("fwd.eml"))
        .expect("unencoded message/rfc822 part");
    assert_eq!(attached_eml.size, inner_eml.len() as u64);
    assert_eq!(
        attachment_content(outer_unencoded.as_bytes(), attached_eml.part_index)
            .unwrap()
            .bytes,
        inner_eml.as_bytes()
    );
    let nested_pdf = rendered_outer
        .parts
        .iter()
        .find(|p| p.filename.as_deref() == Some("nested.pdf"))
        .expect("nested pdf in unencoded message/rfc822");
    assert_eq!(nested_pdf.size, pdf_bytes.len() as u64);
    assert_eq!(
        attachment_content(outer_unencoded.as_bytes(), nested_pdf.part_index)
            .unwrap()
            .bytes,
        pdf_bytes
    );

    let outer_b64 = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=out\r\n\r\n\
         --out\r\nContent-Type: text/plain\r\n\r\nouter\r\n\
         --out\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment; filename=\"fwd.eml\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--out--\r\n",
        STANDARD.encode(inner_eml.as_bytes())
    );
    let rendered_outer_b64 = render(outer_b64.as_bytes(), "owner").unwrap();
    let nested_pdf_b64 = rendered_outer_b64
        .parts
        .iter()
        .find(|p| p.filename.as_deref() == Some("nested.pdf"))
        .expect("nested pdf in base64 message/rfc822");
    assert_eq!(nested_pdf_b64.size, pdf_bytes.len() as u64);
    assert_eq!(
        attachment_content(outer_b64.as_bytes(), nested_pdf_b64.part_index)
            .unwrap()
            .bytes,
        pdf_bytes
    );
}

#[test]
fn unlabelled_non_utf8_text_keeps_raw_bytes_while_explicit_charset_text_converts_to_utf8() {
    // GBK bytes for "正文": [0xD5, 0xFD, 0xCE, 0xC4]
    let gbk_bytes = [0xD5u8, 0xFD, 0xCE, 0xC4];
    let encoded = STANDARD.encode(gbk_bytes);
    let raw = format!(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=m\r\n\r\n\
         --m\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nbody\r\n\
         --m\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"raw.csv\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n\
         --m\r\nContent-Type: text/plain; charset=gbk\r\nContent-Disposition: attachment; filename=\"note.txt\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{encoded}\r\n\
         --m--\r\n"
    );
    let rendered = render(raw.as_bytes(), "owner").unwrap();
    let csv = rendered
        .parts
        .iter()
        .find(|p| p.filename.as_deref() == Some("raw.csv"))
        .unwrap();
    assert_eq!(csv.size, gbk_bytes.len() as u64);
    assert_eq!(
        attachment_content(raw.as_bytes(), csv.part_index)
            .unwrap()
            .bytes,
        gbk_bytes
    );

    let note = rendered
        .parts
        .iter()
        .find(|p| p.filename.as_deref() == Some("note.txt"))
        .unwrap();
    assert_eq!(note.size, "正文".len() as u64);
    assert_eq!(
        attachment_content(raw.as_bytes(), note.part_index)
            .unwrap()
            .bytes,
        "正文".as_bytes()
    );
}

#[test]
fn deferred_pdf_stub_misdeclared_as_text_plain_streams_and_decodes_binary_verbatim() {
    let pdf_bytes = synthetic_binary_pdf();
    let encoded = STANDARD.encode(&pdf_bytes);
    let partial = format!(
        "From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <stub-txt-pdf@example.test>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
         --outer\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8BIT\r\n\r\n\
         synthetic body\r\n\
         --outer\r\nContent-Type: text/plain; name=\"big.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"big.pdf\"\r\n\
         Content-Transfer-Encoding: BASE64\r\n\
         X-MailX-Deferred-Attachment: {}\r\n\
         X-MailX-Section: 2\r\n\r\n\r\n\
         --outer--\r\n",
        pdf_bytes.len()
    );
    let rendered = render_stored(partial.as_bytes(), "stub-txt-pdf", true).unwrap();
    let pdf = rendered
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("big.pdf"))
        .expect("deferred pdf listed");
    let deferred = deferred_attachment(partial.as_bytes(), pdf.part_index).expect("deferred stub");
    assert!(!deferred.is_text);
    assert!(DeferredSectionDecoder::for_deferred(&deferred).is_some());
    let decoded = decode_deferred_attachment(&deferred, encoded.as_bytes()).unwrap();
    assert_eq!(decoded, pdf_bytes);

    // A deferred binary file declared as text/plain; charset="gbk" with filename only in
    // Content-Disposition must keep raw bytes on both streaming and buffered decode paths.
    let bin_bytes = [0xD5u8, 0xFD, 0xCE, 0xC4]; // valid GBK bytes with no magic/control bytes
    let bin_encoded = STANDARD.encode(bin_bytes);
    let partial_gbk_bin = format!(
        "From: sender@example.test\r\nSubject: synthetic\r\nMessage-ID: <stub-gbk-bin@example.test>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
         --outer\r\nContent-Type: text/plain; charset=\"utf-8\"\r\nContent-Transfer-Encoding: 8BIT\r\n\r\n\
         synthetic body\r\n\
         --outer\r\nContent-Type: text/plain; charset=\"gbk\"\r\n\
         Content-Disposition: attachment; filename=\"data.bin\"\r\n\
         Content-Transfer-Encoding: BASE64\r\n\
         X-MailX-Deferred-Attachment: {}\r\n\
         X-MailX-Section: 2\r\n\r\n\r\n\
         --outer--\r\n",
        bin_bytes.len()
    );
    let rendered_bin = render_stored(partial_gbk_bin.as_bytes(), "stub-gbk-bin", true).unwrap();
    let bin_part = rendered_bin
        .parts
        .iter()
        .find(|part| part.filename.as_deref() == Some("data.bin"))
        .expect("deferred bin listed");
    let deferred_bin =
        deferred_attachment(partial_gbk_bin.as_bytes(), bin_part.part_index).expect("deferred bin");
    assert!(!deferred_bin.is_text);
    assert!(DeferredSectionDecoder::for_deferred(&deferred_bin).is_some());
    assert_eq!(
        decode_deferred_attachment(&deferred_bin, bin_encoded.as_bytes()).unwrap(),
        bin_bytes
    );
}
