use super::{fold_quotes, fold_quotes_for_unwrap, unwrap_folded_quotes};

const OPEN: &str = r#"<details class="mailx-quote"><summary>QUOTE</summary>"#;

fn fold(html: &str) -> String {
    fold_quotes(html, "QUOTE")
}

/// The folded text must be exactly `hidden`, and the text before it stays out.
fn assert_folded(html: &str, visible: &str, hidden: &str) {
    let out = fold(html);
    let (before, rest) = out
        .split_once(OPEN)
        .unwrap_or_else(|| panic!("not folded: {out}"));
    assert!(before.contains(visible), "{before}");
    let inside = rest.split_once("</details>").unwrap().0;
    assert!(inside.contains(hidden), "{inside}");
    assert!(!before.contains(hidden), "{before}");
    assert_eq!(out.matches("<details").count(), 1, "{out}");
}

fn assert_unchanged(html: &str) {
    assert_eq!(fold(html), html);
}

#[test]
fn gmail_quote_folds_and_reply_text_stays() {
    let html = r#"<div dir="ltr">Thanks, see you.</div><br><div class="gmail_quote"><div dir="ltr" class="gmail_attr">On 2026-11-03 19:12, "顾七儿" &lt;<a href="mailto:2535810484@qq.com">2535810484@qq.com</a>&gt; wrote:<br></div><blockquote class="gmail_quote" style="margin:0px 0px 0px 0.8ex">Hi Leo, original</blockquote></div>"#;
    assert_folded(html, "Thanks, see you.", "Hi Leo, original");
    let out = fold(html);
    assert!(out.starts_with(r#"<div dir="ltr">Thanks, see you.</div>"#));
    assert!(out.contains("wrote:"));
}

#[test]
fn mailx_nested_reply_folds_the_outermost_once() {
    let html = r#"<p style="margin:0">Agreed.</p><p style="margin:0">2026-11-11 17:36，18187128344@163.com 写道：</p><blockquote style="margin:0"><p style="margin:0">2026-11-10 09:00，a@b.c 写道：</p><blockquote style="margin:0"><p>oldest</p></blockquote><p>older</p></blockquote>"#;
    assert_folded(html, "Agreed.", "oldest");
    let out = fold(html);
    assert_eq!(out.matches("<details").count(), 1);
    let before = out.split_once(OPEN).unwrap().0;
    assert!(!before.contains("写道"), "{before}");
}

#[test]
fn outlook_web_reply_folds_from_the_rule() {
    let html = r#"<div>My answer</div><div id="appendonsend"></div><hr style="display:inline-block;width:98%" tabindex="-1"><div id="divRplyFwdMsg" dir="ltr"><font face="Calibri"><b>From:</b> Bob<br><b>Sent:</b> Monday<br><b>Subject:</b> Hi</font></div><div>quoted body text</div>"#;
    assert_folded(html, "My answer", "quoted body text");
    let out = fold(html);
    assert!(!out.split_once(OPEN).unwrap().0.contains("<hr"));
    assert!(out.split_once(OPEN).unwrap().1.contains("<hr"));
}

#[test]
fn outlook_desktop_header_block_folds_with_its_wrapper() {
    let html = r#"<div>Reply here</div><div style="border:none;border-top:solid #E1E1E1 1.0pt;padding:3.0pt 0in 0in 0in"><p class="MsoNormal"><b>From:</b> Bob<br><b>Sent:</b> Monday<br><b>To:</b> me<br><b>Subject:</b> Plan</p></div><div><p>the earlier message</p></div>"#;
    assert_folded(html, "Reply here", "the earlier message");
    let zh = r#"<div>好的</div><div style="border:none;border-top:solid #E1E1E1 1.0pt"><p><b>发件人:</b> 张三<br><b>发送时间:</b> 周一<br><b>主题:</b> 计划</p></div><div>早前内容</div>"#;
    assert_folded(zh, "好的", "早前内容");
}

#[test]
fn qq_original_mail_separator_folds() {
    let html = r#"<div>收到</div><div><br></div><div style="font-size:12px"><div>------------------&nbsp;原始邮件&nbsp;------------------</div><div style="background:#efefef;padding:8px"><div><b>发件人:</b>&nbsp;"a" &lt;a@qq.com&gt;;</div><div><b>发送时间:</b>&nbsp;2026年11月11日(星期三) 下午5:36</div><div><b>收件人:</b>&nbsp;"b";</div><div><b>主题:</b>&nbsp;Re: 计划</div></div><div>早先正文</div></div>"#;
    assert_folded(html, "收到", "早先正文");
}

#[test]
fn separator_line_in_plain_text_node_is_split() {
    let html = "<div style=\"white-space:pre-wrap\">Sounds good\n\n-----Original Message-----\nFrom: Bob\nSubject: Hi\n\nold text</div>";
    let out = fold(html);
    assert!(out.contains("Sounds good"));
    let (before, rest) = out.split_once(OPEN).expect(&out);
    assert!(!before.contains("Original Message"));
    assert!(rest.contains("old text"));
}

#[test]
fn apple_mail_cite_blockquote_folds_with_attribution() {
    let html = r#"<div>Yes.</div><div><br><blockquote type="cite"><div>On Nov 3, 2026, at 7:12 PM, Bob &lt;b@x.com&gt; wrote:</div><br><div>question</div></blockquote></div>"#;
    assert_folded(html, "Yes.", "question");
    let separate = r#"<div>Yes.</div><div>On Nov 3, 2026, at 7:12 PM, Bob &lt;b@x.com&gt; wrote:</div><blockquote type="cite"><div>question</div></blockquote>"#;
    let out = fold(separate);
    assert!(!out.split_once(OPEN).unwrap().0.contains("wrote:"), "{out}");
}

#[test]
fn plain_text_derived_blockquote_folds_with_attribution_line() {
    let html = "<div style=\"white-space:pre-wrap\">Got it.\n\n在 2026年11月3日 19:12，张三 写道：\n<blockquote style=\"margin:0\">原文第一行\n原文第二行</blockquote></div>";
    let out = fold(html);
    let (before, rest) = out.split_once(OPEN).expect(&out);
    assert!(before.contains("Got it."));
    assert!(!before.contains("写道"));
    assert!(
        rest.starts_with("在 2026年11月3日 19:12，张三 写道："),
        "{rest}"
    );
}

#[test]
fn bare_trailing_blockquote_folds() {
    assert_folded(
        "<div>Noted</div><blockquote>quoted text</blockquote>",
        "Noted",
        "quoted text",
    );
}

#[test]
fn other_languages_attribution() {
    for line in [
        "Am 03.11.2026 um 10:00 schrieb Bob &lt;b@x.com&gt;:",
        "Le 3 nov. 2026 à 10:00, Bob a écrit :",
        "El 3 nov 2026, Bob escribió:",
        "Bob &lt;b@x.com&gt; wrote:",
    ] {
        let html = format!("<div>ok</div><div>{line}</div><blockquote>q</blockquote>");
        let out = fold(&html);
        assert!(!out.split_once(OPEN).expect(&out).0.contains(line), "{out}");
    }
}

#[test]
fn text_before_attribution_on_the_same_line_is_never_hidden() {
    let html = "<div>Thanks! On Mon, Bob wrote:</div><blockquote>q</blockquote>";
    let out = fold(html);
    let before = out.split_once(OPEN).expect(&out).0;
    assert!(before.contains("Thanks!"));
}

#[test]
fn interleaved_and_trailing_content_is_never_folded() {
    assert_unchanged(
        "<div>On Mon, Bob wrote:</div><blockquote>q</blockquote><div>my answer below</div>",
    );
    assert_unchanged(
        "<div>On Mon, Bob wrote:</div><blockquote>q1</blockquote><div>a1</div><div>On Mon, Bob wrote:</div><blockquote>q2</blockquote>",
    );
    assert_unchanged(
        r#"<div class="gmail_quote"><blockquote class="gmail_quote">q</blockquote></div><div>after</div>"#,
    );
    assert_unchanged("<div>a</div><div>From: x</div><div>just one labelled line</div>");
}

#[test]
fn a_message_that_is_only_a_quote_is_unchanged() {
    assert_unchanged("<blockquote>all quoted</blockquote>");
    assert_unchanged(
        r#"<div class="gmail_quote"><div class="gmail_attr">On Mon, Bob wrote:</div><blockquote>q</blockquote></div>"#,
    );
    assert_unchanged("<div><div>From: Bob</div><div>Subject: Hi</div><div>x</div></div>");
}

#[test]
fn forwarded_messages_are_unchanged() {
    assert_unchanged(
        r#"<div>FYI</div><div class="gmail_quote"><div class="gmail_attr">---------- Forwarded message ---------<br>From: Bob<br>Subject: Hi</div>text</div>"#,
    );
    assert_unchanged(
        "<div>FYI</div><div>-------- 转发邮件信息 --------</div><div>发件人: a</div><div>主题: b</div><div>x</div>",
    );
    assert_unchanged(r#"<div>FYI</div><div id="isForwardContent"><div>x</div></div>"#);
    assert_unchanged(
        "<div>FYI</div><div>Begin forwarded message:</div><blockquote type=\"cite\"><div>From: a</div></blockquote>",
    );
    assert_unchanged(
        "<div>FYI</div><div><b>From:</b> Bob<br><b>Subject:</b> FW: Plan</div><div>text</div>",
    );
}

#[test]
fn nothing_recognized_returns_the_original_string() {
    for html in [
        "<p>Hello</p><p>World</p>",
        "<table><tr><td>cell</td></tr></table>",
        "",
        "   ",
        "<p>The original plan wrote: nothing</p>",
    ] {
        assert_eq!(fold(html), html);
    }
}

#[test]
fn quote_directly_inside_table_cells_or_lists_is_not_folded() {
    assert_unchanged("<ul><li>a</li><blockquote>q</blockquote></ul>");
    assert_unchanged("<table><tbody><tr><td>x</td></tr></tbody></table>");
}

#[test]
fn oversized_input_is_returned_unchanged() {
    let html = format!(
        "<div>a</div><blockquote>q</blockquote>{}",
        "<div>x</div>".repeat(200_000)
    );
    assert!(html.len() > super::MAX_INPUT_BYTES);
    assert_eq!(fold(&html), html);
}

#[test]
fn deep_nesting_does_not_overflow() {
    let html = format!(
        "<div>a</div>{}q{}",
        "<blockquote>".repeat(5000),
        "</blockquote>".repeat(5000)
    );
    let _ = fold(&html);
}

#[test]
fn label_is_escaped_and_resources_inside_the_fold_survive() {
    let html = r#"<div>Hi</div><blockquote><img data-mailx-cid="pixel"></blockquote>"#;
    let out = fold_quotes(html, "<b>&");
    assert!(out.contains("<summary>&lt;b&gt;&amp;</summary>"), "{out}");
    assert!(out.contains(r#"data-mailx-cid="pixel""#));
}

#[test]
fn fold_for_unwrap_and_unwrap_restore_expanded_content_and_preserve_sender_details() {
    let html = r#"<div>Reply text</div><details><summary>Sender note</summary><p>Keep me</p></details><div class="gmail_quote"><div>On Mon Alice wrote:</div><blockquote><p>Quoted history</p><img data-mailx-cid="pixel"></blockquote></div>"#;
    let (marked, did_fold) = fold_quotes_for_unwrap(html, "Show quoted text");
    assert!(did_fold);
    assert!(marked.contains("data-mailx-folded-quote"), "{marked}");
    assert!(
        marked.contains("<summary>Show quoted text</summary>"),
        "{marked}"
    );

    let unwrapped = unwrap_folded_quotes(&marked);
    assert!(!unwrapped.contains("mailx-quote"), "{unwrapped}");
    assert!(
        !unwrapped.contains("data-mailx-folded-quote"),
        "{unwrapped}"
    );
    assert!(!unwrapped.contains("Show quoted text"), "{unwrapped}");
    assert!(unwrapped.contains("Reply text"), "{unwrapped}");
    assert!(unwrapped.contains("Quoted history"), "{unwrapped}");
    assert!(
        unwrapped.contains(r#"data-mailx-cid="pixel""#),
        "{unwrapped}"
    );
    assert!(
        unwrapped.contains("<details><summary>Sender note</summary><p>Keep me</p></details>"),
        "{unwrapped}"
    );
}

#[test]
fn unwrap_leaves_unmarked_details_even_with_mailx_quote_class_untouched() {
    let crafted = r#"<div>Hi</div><details class="mailx-quote"><summary>Custom</summary><p>Body</p></details>"#;
    assert_eq!(unwrap_folded_quotes(crafted), crafted);
}

#[test]
fn unwrap_works_after_translation_and_l1_annotation_without_leaking_markers() {
    let html = r#"<div>Please sign the contract tomorrow at 10:00.</div><div class="gmail_quote"><div>On Mon Bob wrote:</div><blockquote><p>Please review the draft next Friday at 15:00.</p></blockquote></div>"#;
    let (marked, did_fold) = fold_quotes_for_unwrap(html, "Show quoted text");
    assert!(did_fold);

    // Translation segments extracted from `fold_quotes` align with `fold_quotes_for_unwrap`.
    let folded_canonical = fold_quotes(html, "Show quoted text");
    let segments = crate::translate::extract(&folded_canonical, false).unwrap();
    let translated_segments: Vec<Option<String>> = segments
        .iter()
        .map(|_| Some("请明天上午 10:00 签署合同。".to_owned()))
        .collect();
    let translated = crate::translate::apply(&marked, false, &translated_segments)
        .expect("marked fold aligns with canonical translation segments");

    // L1 skips the marked quoted region so old dates inside the quote do not create actions.
    let (annotated, items) = crate::mail::action_detect::annotate_html(
        &translated,
        "Contract",
        Some("2026-12-29T09:00:00+08:00"),
        crate::mail::action_detect::MAX_DETECTED_ITEMS,
    );
    assert!(
        items.iter().all(|item| !item
            .matched_text
            .as_deref()
            .unwrap_or("")
            .contains("Friday")),
        "quoted history should not generate L1 action items: {items:?}"
    );

    let final_html = unwrap_folded_quotes(&annotated);
    assert!(!final_html.contains("mailx-quote"), "{final_html}");
    assert!(
        !final_html.contains("data-mailx-folded-quote"),
        "{final_html}"
    );
    assert!(
        final_html.contains("data-mailx-action=\"0\"")
            && final_html.contains("明天上午 10:00")
            && final_html.contains("签署合同。"),
        "{final_html}"
    );
    assert!(
        final_html.contains("Please review the draft next Friday at 15:00."),
        "{final_html}"
    );
}

#[test]
fn sanitizer_strips_forged_folded_quote_marker_so_sender_details_survive_unwrap() {
    let crafted = r#"<div>Reply</div><details class="mailx-quote" data-mailx-folded-quote="1"><summary>Forged</summary><p>Keep</p></details>"#;
    let sanitized = crate::mail::render::sanitize_document(crafted).html;
    assert!(
        !sanitized.contains("data-mailx-folded-quote"),
        "sanitizer must strip forged marker: {sanitized}"
    );
    let (marked, did_fold) = fold_quotes_for_unwrap(&sanitized, "Show quoted text");
    assert!(!did_fold, "sender <details> should not be re-folded");
    let unwrapped = unwrap_folded_quotes(&marked);
    assert!(
        unwrapped.contains("<details")
            && unwrapped.contains("<summary>Forged</summary>")
            && unwrapped.contains("<p>Keep</p>"),
        "sender <details> must remain intact after unwrap: {unwrapped}"
    );
}

#[test]
fn plain_text_split_quote_round_trips_through_translation_bilingual_and_unwrap() {
    let raw_plain =
        "Sounds good, let's ship tomorrow.\n\nOn Mon, Bob wrote:\n> Original draft note";
    let html =
        crate::mail::render::sanitize_document(&crate::mail::render::plain_to_html(raw_plain)).html;
    let (marked, did_fold) = fold_quotes_for_unwrap(&html, "Show quoted text");
    assert!(did_fold, "expected plain-text quote split to fold: {html}");

    let canonical = fold_quotes(&html, "Show quoted text");
    for include_quotes in [false, true] {
        let segments = crate::translate::extract(&canonical, include_quotes).unwrap();
        let translated_segments: Vec<Option<String>> = segments
            .iter()
            .enumerate()
            .map(|(i, _)| Some(format!("译文片段{i}")))
            .collect();

        let applied = crate::translate::apply(&marked, include_quotes, &translated_segments)
            .expect("split-node fold_quotes_for_unwrap aligns with apply");
        let unwrapped = unwrap_folded_quotes(&applied);
        assert!(!unwrapped.contains("mailx-quote"), "{unwrapped}");
        assert!(
            !unwrapped.contains("data-mailx-folded-quote"),
            "{unwrapped}"
        );
        assert!(unwrapped.contains("译文片段0"), "{unwrapped}");
        if include_quotes {
            assert!(unwrapped.contains("译文片段1"), "{unwrapped}");
        } else {
            assert!(unwrapped.contains("Original draft note"), "{unwrapped}");
        }

        let bilingual = crate::translate::apply_bilingual(
            &marked,
            include_quotes,
            &translated_segments,
            crate::settings::TranslationComparisonStyle::Quote,
            Some("zh-Hans"),
        )
        .expect("split-node fold_quotes_for_unwrap aligns with apply_bilingual");
        let unwrapped_bilingual = unwrap_folded_quotes(&bilingual);
        assert!(
            !unwrapped_bilingual.contains("mailx-quote"),
            "{unwrapped_bilingual}"
        );
        assert!(
            !unwrapped_bilingual.contains("data-mailx-folded-quote"),
            "{unwrapped_bilingual}"
        );
        assert!(
            unwrapped_bilingual.contains("Sounds good"),
            "{unwrapped_bilingual}"
        );
        assert!(
            unwrapped_bilingual.contains("译文片段0"),
            "{unwrapped_bilingual}"
        );
        assert!(
            unwrapped_bilingual.contains("Original draft note"),
            "{unwrapped_bilingual}"
        );
    }
}

#[test]
fn unwrap_handles_empty_nested_multiple_literal_text_and_sender_summary_edge_cases() {
    // Empty marked wrapper is cleanly removed.
    let empty = r#"<div>Hi</div><details class="mailx-quote" data-mailx-folded-quote="1"><summary>Show</summary></details>"#;
    let empty_out = unwrap_folded_quotes(empty);
    assert_eq!(empty_out, "<div>Hi</div>");

    // Multiple and nested marked wrappers all unwrap in order, while literal attribute text stays intact.
    let nested = concat!(
        r#"<p>Literal data-mailx-folded-quote text 🚀 中文</p>"#,
        r#"<details class="mailx-quote" data-mailx-folded-quote="1"><summary>Outer</summary>"#,
        r#"<p>First</p>"#,
        r#"<details class="mailx-quote" data-mailx-folded-quote="1"><summary>Inner</summary><p>Second</p></details>"#,
        r#"</details>"#,
        r#"<details class="mailx-quote" data-mailx-folded-quote="1"><summary>Third</summary><summary>Sender summary</summary><p>Fourth</p></details>"#,
    );
    let nested_out = unwrap_folded_quotes(nested);
    assert!(!nested_out.contains("<details"), "{nested_out}");
    assert!(
        nested_out.contains("Literal data-mailx-folded-quote text 🚀 中文"),
        "{nested_out}"
    );
    assert!(
        nested_out.contains("<p>First</p><p>Second</p>"),
        "{nested_out}"
    );
    assert!(
        nested_out.contains("<summary>Sender summary</summary><p>Fourth</p>"),
        "{nested_out}"
    );
    assert!(
        !nested_out.contains("<summary>Outer</summary>"),
        "{nested_out}"
    );
    assert!(
        !nested_out.contains("<summary>Inner</summary>"),
        "{nested_out}"
    );
    assert!(
        !nested_out.contains("<summary>Third</summary>"),
        "{nested_out}"
    );

    // Malformed / unclosed markup inside a marked wrapper never panics and still unwraps cleanly.
    let malformed = r#"<div>Reply<details class="mailx-quote" data-mailx-folded-quote="1"><summary>Show</summary><p>Unclosed 中文"#;
    let malformed_out = unwrap_folded_quotes(malformed);
    assert!(!malformed_out.contains("<details"), "{malformed_out}");
    assert!(malformed_out.contains("Unclosed 中文"), "{malformed_out}");
}

#[test]
fn alimail_spaced_chinese_headers_and_rule_divider_fold() {
    let html = concat!(
        "<div>收到，感谢同步。</div>",
        "<div>------------------------------------------------------------------</div>",
        "<div>",
        "<div>发件人：张三 &lt;zhangsan@example.com&gt;</div>",
        "<div>时\u{3000}间：2026年12月29日 18:00</div>",
        "<div>收件人：李四 &lt;lisi@example.com&gt;</div>",
        "<div>主\u{3000}题：Re: 季度复盘</div>",
        "</div>",
        "<div>上一封邮件正文</div>",
    );
    assert_folded(html, "收到，感谢同步。", "上一封邮件正文");
    let out = fold(html);
    let (before, rest) = out.split_once(OPEN).unwrap();
    assert!(!before.contains("--------"), "{before}");
    assert!(rest.contains("--------"), "{rest}");
    assert!(rest.contains("发件人：张三"), "{rest}");
}

#[test]
fn traditional_chinese_headers_and_attribution_fold() {
    let header_html = concat!(
        "<div>好的，收到。</div>",
        "<div><b>發件人：</b>王五<br><b>發送時間：</b>2026/12/29 10:00<br><b>主題：</b>Re: 專案進度</div>",
        "<div>先前內容</div>",
    );
    assert_folded(header_html, "好的，收到。", "先前內容");

    let attr_html = r#"<div>沒問題。</div><div>在 2026年12月29日 10:00，王五 &lt;w@example.com&gt; 寫道：</div><blockquote><div>原本的訊息</div></blockquote>"#;
    assert_folded(attr_html, "沒問題。", "原本的訊息");
    assert!(!fold(attr_html).split_once(OPEN).unwrap().0.contains("寫道"));
}

#[test]
fn netease_is_reply_content_folds_preceding_attribution_inside_details() {
    let html = r#"<div>好的，马上处理。</div><div style="line-height:1.7">在 2026-12-29 14:30:00，"张三" &lt;a@163.com&gt; 写道：</div><blockquote id="isReplyContent" style="padding-left:1ex;margin:0 0 0 0.8ex;border-left:#ccc 1px solid"><div>历史邮件内容</div></blockquote>"#;
    assert_folded(html, "好的，马上处理。", "历史邮件内容");
    let out = fold(html);
    let (before, rest) = out.split_once(OPEN).unwrap();
    assert!(!before.contains("写道"), "{before}");
    assert!(rest.contains("写道"), "{rest}");
}

#[test]
fn border_left_quote_div_folds_only_with_attribution_and_never_swallows_inline_replies() {
    let with_attr = concat!(
        "<div>同意这个方案。</div>",
        "<div>在 2026-12-29 18:00，李四 &lt;lisi@company.com&gt; 写道：</div>",
        r#"<div style="border-left: 2px solid #ccc; padding-left: 12px;"><div>上一封正文内容</div></div>"#,
    );
    assert_folded(with_attr, "同意这个方案。", "上一封正文内容");
    assert!(!fold(with_attr).split_once(OPEN).unwrap().0.contains("写道"));

    let attr_inside = concat!(
        "<div>Sounds good.</div>",
        r#"<div style="border-left:1px solid #d0d7de;padding-left:8px"><div>On Dec 29, 2026, Bob &lt;bob@example.com&gt; wrote:</div><div>Earlier body</div></div>"#,
    );
    assert_folded(attr_inside, "Sounds good.", "Earlier body");

    // Plain callout box with border-left and no attribution must never be folded.
    let callout = concat!(
        "<div>Here is the summary:</div>",
        r#"<div style="border-left: 4px solid #3b82f6; padding-left: 12px;">Tip: remember to save before closing.</div>"#,
    );
    assert_unchanged(callout);

    // Inline reply below a border-left quote div must never be folded.
    let inline_below = concat!(
        "<div>在 2026-12-29 18:00，李四 &lt;lisi@company.com&gt; 写道：</div>",
        r#"<div style="border-left: 2px solid #ccc; padding-left: 12px;"><div>问题一</div></div>"#,
        "<div>我的回复在下面</div>",
    );
    assert_unchanged(inline_below);

    // Interleaved attributed border-left quote divs must never fold only the trailing one.
    let interleaved_divs = concat!(
        "<div>Hi</div>",
        "<div>On Mon, Bob wrote:</div>",
        r#"<div style="border-left: 1px solid #ccc">q1</div>"#,
        "<div>a1</div>",
        "<div>On Mon, Bob wrote:</div>",
        r#"<div style="border-left: 1px solid #ccc">q2</div>"#,
    );
    assert_unchanged(interleaved_divs);

    // Thunderbird `.moz-cite-prefix` folds with its trailing cite blockquote,
    // but never swallows an inline reply below the quote.
    let moz_trailing = concat!(
        "<div>Got it.</div>",
        r#"<div class="moz-cite-prefix">On Mon, Bob wrote:</div>"#,
        r#"<blockquote type="cite"><div>original</div></blockquote>"#,
    );
    assert_folded(moz_trailing, "Got it.", "original");
    assert!(
        !fold(moz_trailing)
            .split_once(OPEN)
            .unwrap()
            .0
            .contains("wrote:")
    );

    let moz_inline = concat!(
        "<div>Hi</div>",
        r#"<div class="moz-cite-prefix">On Mon, Bob wrote:</div>"#,
        r#"<blockquote type="cite"><div>q</div></blockquote>"#,
        "<div>my answer below</div>",
    );
    assert_unchanged(moz_inline);
}

#[test]
fn reply_mentioning_forwarded_in_prose_still_folds_while_real_forwards_stay_unfolded() {
    let prose_reply_1 = r#"<div>好的，这封我已转发给财务跟进。</div><div class="gmail_quote"><div class="gmail_attr">On Mon, Bob wrote:</div><blockquote>Earlier quote</blockquote></div>"#;
    assert_folded(prose_reply_1, "已转发给财务", "Earlier quote");

    let prose_reply_2 = r#"<div>请勿转发邮件给外部人员，谢谢。</div><div>------------------ 原始邮件 ------------------</div><div>发件人: 张三</div><div>主题: Re: 保密协议</div><div>历史正文</div>"#;
    assert_folded(prose_reply_2, "请勿转发邮件", "历史正文");

    // Real forward banners remain unfolded.
    assert_unchanged(
        r#"<div>FYI</div><div>---------- 已转发的邮件 ----------</div><div>发件人: 张三</div><div>主题: 计划</div><div>正文</div>"#,
    );
    assert_unchanged(
        r#"<div>FYI</div><div>--- 转发邮件 ---</div><div>发件人: 张三</div><div>主题: 计划</div><div>正文</div>"#,
    );
}

#[test]
fn user_blockquote_in_reply_does_not_prevent_folding_explicit_trailing_history() {
    let gmail = concat!(
        "<p>关于你提到的第二点：</p>",
        "<blockquote>预算控制在 10 万以内</blockquote>",
        "<p>我这边同意，按这个推进。</p>",
        r#"<div class="gmail_quote"><div class="gmail_attr">On Mon, Alice wrote:</div><blockquote class="gmail_quote">Earlier thread history</blockquote></div>"#,
    );
    assert_folded(gmail, "预算控制在 10 万以内", "Earlier thread history");
    let before = fold(gmail).split_once(OPEN).unwrap().0.to_owned();
    assert!(before.contains("<blockquote>预算控制在 10 万以内</blockquote>"));

    let mailx = concat!(
        "<p>针对这条建议：</p>",
        "<blockquote>先发灰度版本</blockquote>",
        "<p>赞同。</p>",
        "<p>2026-12-29 17:36，alice@example.com 写道：</p>",
        "<blockquote><p>原邮件全文</p></blockquote>",
    );
    assert_folded(mailx, "先发灰度版本", "原邮件全文");

    // Genuine interleaved replies remain unfolded.
    assert_unchanged(
        "<blockquote>q1</blockquote><div>a1</div><div class=\"gmail_quote\"><blockquote>q2</blockquote></div>",
    );
    assert_unchanged(
        "<div>intro</div><blockquote>q1</blockquote><div>a1</div><blockquote>q2</blockquote>",
    );
    assert_unchanged(
        "<div>intro</div><div>On Mon, Bob wrote:</div><blockquote>q1</blockquote><div>a1</div><div class=\"gmail_quote\"><blockquote>q2</blockquote></div>",
    );
}

#[test]
fn trailing_tracking_pixel_does_not_block_folding_while_real_trailing_image_does() {
    let attr_pixel = concat!(
        "<div>Got it, thanks!</div>",
        r#"<div class="gmail_quote"><div class="gmail_attr">On Mon, Bob wrote:</div><blockquote>Original body</blockquote></div>"#,
        r#"<img data-mailx-remote="https://track.example/open.gif" width="1" height="1" alt="">"#,
    );
    assert_folded(attr_pixel, "Got it, thanks!", "Original body");

    let style_pixel = concat!(
        "<div>收到。</div>",
        r#"<blockquote type="cite"><div>Earlier text</div></blockquote>"#,
        r#"<img data-mailx-remote="https://track.example/pixel.png" style="width:1px;height:1px;display:none">"#,
    );
    assert_folded(style_pixel, "收到。", "Earlier text");

    // Real visible image after the quote is trailing content and must not be folded.
    let real_image = concat!(
        "<div>Look below the quote:</div>",
        r#"<div class="gmail_quote"><blockquote>Original body</blockquote></div>"#,
        r#"<img data-mailx-remote="https://cdn.example/chart.png" width="400" height="240">"#,
    );
    assert_unchanged(real_image);

    // Message with only a 1x1 tracking pixel before a quote has no visible reply content.
    let pixel_only_before = concat!(
        r#"<img data-mailx-remote="https://track.example/open.gif" width="1" height="1">"#,
        r#"<div class="gmail_quote"><blockquote>Original body</blockquote></div>"#,
    );
    assert_unchanged(pixel_only_before);
}

#[test]
fn review_regressions_preserve_user_text_and_outer_nested_quotes() {
    // Long rule line followed by user reply text inside the same container must never be absorbed.
    let long_dashes = "-".repeat(160);
    let long_rule_with_text = format!(
        "<div>Hi</div><div>{long_dashes}<p>My reply text</p></div><div>发件人：张三</div><div>发送时间：2026-12-29</div><div>原文</div>"
    );
    let out = fold(&long_rule_with_text);
    let (before, rest) = out.split_once(OPEN).expect(&out);
    assert!(before.contains("My reply text"), "{before}");
    assert!(!rest.contains("My reply text"), "{rest}");
    assert!(rest.contains("发件人：张三"), "{rest}");

    // Header run must never start on `Label::Meta` (such as user prose starting with "回复：").
    let meta_prose = concat!(
        "<div>张三你好：</div>",
        "<div>回复：同意方案，明天推进。</div>",
        "<div>发件人：张三</div>",
        "<div>发送时间：2026-12-29</div>",
        "<div>原文内容</div>",
    );
    let meta_out = fold(meta_prose);
    let (meta_before, meta_rest) = meta_out.split_once(OPEN).expect(&meta_out);
    assert!(
        meta_before.contains("回复：同意方案，明天推进。"),
        "{meta_before}"
    );
    assert!(!meta_rest.contains("回复：同意方案"), "{meta_rest}");
    assert!(meta_rest.contains("发件人：张三"), "{meta_rest}");

    // Pure-quote border-left div containing an inner `.gmail_quote` must stay unfolded, not half-folded.
    let pure_border_left_nested = concat!(
        r#"<div style="border-left:2px solid #ccc">"#,
        "<div>On Mon, Bob wrote:</div>",
        "<div>Earlier</div>",
        r#"<div class="gmail_quote"><blockquote>Oldest</blockquote></div>"#,
        "</div>",
    );
    assert_unchanged(pure_border_left_nested);

    // Reply above an outer border-left quote containing `.gmail_quote` must fold the OUTER quote whole.
    let reply_border_left_nested = concat!(
        "<div>Thanks!</div>",
        "<div>在 2026-12-29 10:00，Bob 写道：</div>",
        r#"<div style="border-left:2px solid #ccc">"#,
        "<div>Outer quote</div>",
        r#"<div class="gmail_quote"><blockquote>Oldest</blockquote></div>"#,
        "</div>",
    );
    assert_folded(reply_border_left_nested, "Thanks!", "Outer quote");
    let (bl_before, bl_rest) = fold(reply_border_left_nested)
        .split_once(OPEN)
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    assert!(!bl_before.contains("Outer quote"), "{bl_before}");
    assert!(
        bl_rest.contains("Outer quote") && bl_rest.contains("Oldest"),
        "{bl_rest}"
    );

    // Reply above an outer bare blockquote enclosing `.gmail_quote` must fold the OUTER blockquote whole.
    let reply_outer_bq_nested = concat!(
        "<div>Hi</div>",
        "<blockquote><p>Outer</p>",
        r#"<div class="gmail_quote"><blockquote>Inner</blockquote></div>"#,
        "</blockquote>",
    );
    assert_folded(reply_outer_bq_nested, "Hi", "Outer");
    let (bq_before, bq_rest) = fold(reply_outer_bq_nested)
        .split_once(OPEN)
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .unwrap();
    assert!(!bq_before.contains("Outer"), "{bq_before}");
    assert!(
        bq_rest.contains("Outer") && bq_rest.contains("Inner"),
        "{bq_rest}"
    );
}
