//! Templates: defaults per kind, creation, switching, blank detection and
//! saving a draft as a template (sending.md section 17.10).
use super::*;
use crate::{
    AccountTemplateMode, ApplyDraftTemplateRequest, DraftTemplateSelection,
    SaveTemplateFromDraftRequest, SaveTemplateRequest, SetAccountTemplateRequest,
    SetDefaultTemplateRequest, TemplatesState,
};

fn save(f: &Fixture, name: &str, subject: &str, body_html: &str) -> (String, TemplatesState) {
    let state = f
        .core
        .save_template(SaveTemplateRequest {
            id: None,
            name: name.into(),
            subject: subject.into(),
            body_html: body_html.into(),
            staged_images: vec![],
            kept_attachments: None,
            staged_attachments: vec![],
        })
        .unwrap();
    let id = state
        .templates
        .iter()
        .find(|t| t.name == name)
        .unwrap()
        .id
        .clone();
    (id, state)
}

fn set_default(f: &Fixture, kind: DraftKind, template_id: Option<&str>) -> TemplatesState {
    f.core
        .set_default_template(SetDefaultTemplateRequest {
            kind,
            template_id: template_id.map(str::to_owned),
        })
        .unwrap()
}

fn apply(f: &Fixture, draft: &Draft, template_id: Option<&str>) -> Draft {
    f.core
        .draft_apply_template(ApplyDraftTemplateRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            template_id: template_id.map(str::to_owned),
        })
        .unwrap()
}

fn derive_with(f: &Fixture, kind: DraftKind, template: Option<DraftTemplateSelection>) -> Draft {
    f.core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: None,
            email_id: f.emails[0].clone(),
            kind,
            client_mutation_id: id(),
            signature: None,
            template,
            quoted_text: None,
        })
        .unwrap()
}

#[tokio::test]
async fn template_names_subjects_and_bodies_are_validated() {
    let f = fixture(&[plain("x")]);
    let request = |name: &str, subject: &str| SaveTemplateRequest {
        id: None,
        name: name.into(),
        subject: subject.into(),
        body_html: "<p>Hi</p><script>alert(1)</script>".into(),
        staged_images: vec![],
        kept_attachments: None,
        staged_attachments: vec![],
    };
    assert_eq!(
        code(f.core.save_template(request("  ", ""))),
        (ErrorCode::Validation, Some("template.name".into()))
    );
    assert_eq!(
        code(f.core.save_template(request("Weekly", "a\u{7}b"))),
        (ErrorCode::Validation, Some("template.subject".into()))
    );
    let state = f
        .core
        .save_template(request(" Weekly ", " Report "))
        .unwrap();
    let [template] = &state.templates[..] else {
        panic!("one template expected");
    };
    assert_eq!(template.name, "Weekly");
    assert_eq!(template.subject, "Report");
    assert!(!template.body_html.contains("script"));
    // A template never carries a signature block of its own.
    let state = f
        .core
        .save_template(SaveTemplateRequest {
            id: Some(template.id.clone()),
            name: "Weekly".into(),
            subject: String::new(),
            body_html: r#"<div data-mailx-signature="">Sig</div><p>Body</p>"#.into(),
            staged_images: vec![],
            kept_attachments: None,
            staged_attachments: vec![],
        })
        .unwrap();
    assert!(
        !state.templates[0]
            .body_html
            .contains("data-mailx-signature")
    );
    assert_eq!(
        code(f.core.set_default_template(SetDefaultTemplateRequest {
            kind: DraftKind::ReplyAll,
            template_id: Some(template.id.clone()),
        })),
        (ErrorCode::Validation, Some("kind".into()))
    );
}

#[tokio::test]
async fn new_drafts_start_with_the_default_template_and_stay_blank_until_edited() {
    let f = fixture(&[plain("x")]);
    let (weekly, _) = save(&f, "Weekly", "Weekly report", "<p>Done this week:</p>");
    set_default(&f, DraftKind::New, Some(&weekly));

    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    assert!(
        draft.body_html.contains("Done this week:"),
        "{}",
        draft.body_html
    );
    assert_eq!(draft.subject, "Weekly report");
    assert_eq!(draft.template_id.as_deref(), Some(weekly.as_str()));
    assert!(draft.is_untouched());
    assert!(draft.is_blank(), "an untouched template draft is blank");
    assert!(f.core.draft_list(None).unwrap().is_empty());

    // Whitespace from an editor round trip does not count as writing.
    let reformatted = set_body(
        &f,
        &draft,
        format!("{}\n<p> </p>", draft.body_html.replace("<p>", "<p>  ")),
    );
    assert!(reformatted.is_blank(), "{}", reformatted.body_html);

    // Typing does.
    let typed = set_body(
        &f,
        &reformatted,
        format!("{}<p>Shipped</p>", draft.body_html),
    );
    assert!(!typed.is_blank());
    assert_eq!(f.core.draft_list(None).unwrap().len(), 1);

    // Text supplied by the caller wins over the default; an explicit template
    // goes above it.
    let mut supplied = f.blank(None);
    supplied.body_html = "<p>From an agent</p>".into();
    let supplied = f.core.draft_create(supplied, NONE).unwrap();
    assert!(!supplied.body_html.contains("Done this week:"));
    assert_eq!(supplied.template_id, None);
    assert_eq!(supplied.untouched_fingerprint, None);
    let mut both = f.blank(None);
    both.body_html = "<p>From an agent</p>".into();
    both.template = Some(DraftTemplateSelection::Specific {
        template_id: weekly.clone(),
    });
    let both = f.core.draft_create(both, NONE).unwrap();
    let template_at = both.body_html.find("Done this week:").unwrap();
    assert!(template_at < both.body_html.find("From an agent").unwrap());
    assert!(!both.is_blank());

    let mut none = f.blank(None);
    none.template = Some(DraftTemplateSelection::None);
    let none = f.core.draft_create(none, NONE).unwrap();
    assert!(!none.body_html.contains("Done this week:"));
    assert_eq!(none.subject, "");
}

#[tokio::test]
async fn replies_follow_their_own_default_and_reply_all_follows_reply() {
    let f = fixture(&[plain("Original body")]);
    f.set_headers(
        0,
        "Plans",
        ("Bo", "bo@example.org"),
        (r#"[{"name":null,"address":"own@example.org"}]"#, "[]", "[]"),
        None,
    );
    let (thanks, _) = save(
        &f,
        "Thanks",
        "Ignored for replies",
        "<p>Thanks, got it.</p>",
    );
    let (fyi, _) = save(&f, "FYI", "", "<p>FYI below.</p>");
    set_default(&f, DraftKind::Reply, Some(&thanks));
    set_default(&f, DraftKind::Forward, Some(&fyi));

    let reply = derive_with(&f, DraftKind::Reply, None);
    assert_eq!(reply.subject, "Re: Plans");
    let template_at = reply.body_html.find("Thanks, got it.").unwrap();
    assert!(template_at < reply.body_html.find("<blockquote>").unwrap());
    assert!(reply.is_untouched());
    assert!(!reply.is_blank(), "a reply has recipients");

    let all = derive_with(&f, DraftKind::ReplyAll, None);
    assert!(all.body_html.contains("Thanks, got it."));

    let forward = derive_with(&f, DraftKind::Forward, None);
    let template_at = forward.body_html.find("FYI below.").unwrap();
    let divider_at = forward.body_html.find("转发的邮件").unwrap();
    assert!(template_at < divider_at, "{}", forward.body_html);

    // Account overrides: reply-all of its own, then none for reply.
    let account = f.account.clone();
    let state = f
        .core
        .set_account_default_template(SetAccountTemplateRequest {
            account_id: account.clone(),
            kind: DraftKind::ReplyAll,
            selection: AccountTemplateMode::Specific {
                template_id: fyi.clone(),
            },
        })
        .unwrap();
    assert_eq!(
        state.effective_template_id(&account, DraftKind::ReplyAll),
        Some(fyi.as_str())
    );
    let state = f
        .core
        .set_account_default_template(SetAccountTemplateRequest {
            account_id: account.clone(),
            kind: DraftKind::Reply,
            selection: AccountTemplateMode::None,
        })
        .unwrap();
    assert_eq!(
        state.effective_template_id(&account, DraftKind::Reply),
        None
    );
    assert!(
        !derive_with(&f, DraftKind::Reply, None)
            .body_html
            .contains("Thanks")
    );
    assert!(
        derive_with(&f, DraftKind::ReplyAll, None)
            .body_html
            .contains("FYI below.")
    );

    // Back to following: reply-all follows reply again, reply the global default.
    for kind in [DraftKind::Reply, DraftKind::ReplyAll] {
        f.core
            .set_account_default_template(SetAccountTemplateRequest {
                account_id: account.clone(),
                kind,
                selection: AccountTemplateMode::FollowDefault,
            })
            .unwrap();
    }
    assert!(
        derive_with(&f, DraftKind::ReplyAll, None)
            .body_html
            .contains("Thanks, got it.")
    );

    // Deleting a template clears the defaults and the drafts' stamps.
    let state = f.core.delete_template(&thanks).unwrap();
    assert!(state.defaults.iter().all(|d| d.template_id != thanks));
    assert_eq!(f.core.get_draft(&reply.id).unwrap().template_id, None);
    assert!(
        !derive_with(&f, DraftKind::Reply, None)
            .body_html
            .contains("Thanks")
    );
}

#[tokio::test]
async fn switching_templates_replaces_only_what_the_user_writes() {
    let f = fixture(&[plain("Original body")]);
    let signature = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Sig".into(),
            body_html: "<p>Alice Example</p>".into(),
            editor_mode: None,
            staged_images: vec![],
        })
        .unwrap()
        .signatures[0]
        .id
        .clone();
    f.core
        .set_default_signature(crate::SetDefaultSignatureRequest {
            signature_id: Some(signature),
        })
        .unwrap();
    let (first, _) = save(&f, "First", "First subject", "<p>First template</p>");
    let (second, _) = save(&f, "Second", "", "<p>Second template</p><p>Two lines</p>");

    // A reply: the template lands above the signature, which stays above the quote.
    let reply = derive_with(&f, DraftKind::Reply, None);
    assert!(
        reply.is_untouched(),
        "a fresh reply has nothing written yet"
    );
    let reply = apply(&f, &reply, Some(&first));
    let html = &reply.body_html;
    let (t, s, q) = (
        html.find("First template").unwrap(),
        html.find("Alice Example").unwrap(),
        html.find("<blockquote>").unwrap(),
    );
    assert!(t < s && s < q, "{html}");
    assert!(
        reply.subject.starts_with("Re: "),
        "replies keep their subject"
    );
    assert_eq!(reply.template_id.as_deref(), Some(first.as_str()));
    assert!(reply.is_untouched());

    let reply = apply(&f, &reply, Some(&second));
    assert!(!reply.body_html.contains("First template"));
    assert!(reply.body_html.contains("Two lines"));
    assert!(reply.body_html.contains("Alice Example"));
    assert!(reply.body_html.contains("Original body"));
    assert_eq!(reply.body_html.matches("Alice Example").count(), 1);

    let cleared = apply(&f, &reply, None);
    assert!(!cleared.body_html.contains("Second template"));
    assert!(cleared.body_html.contains("Alice Example"));
    assert!(cleared.body_html.contains("Original body"));
    assert_eq!(cleared.template_id, None);

    // New mail: the template's subject comes along while untouched, a typed
    // subject stays.
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let draft = apply(&f, &draft, Some(&first));
    assert_eq!(draft.subject, "First subject");
    let draft = apply(&f, &draft, Some(&second));
    assert_eq!(
        draft.subject, "",
        "an untouched template subject follows the switch"
    );
    let mut typed = f.blank(None);
    typed.subject = "Mine".into();
    let typed = f.core.draft_create(typed, NONE).unwrap();
    let typed = apply(&f, &typed, Some(&first));
    assert_eq!(typed.subject, "Mine");

    // A stale revision is refused.
    assert_eq!(
        code(f.core.draft_apply_template(ApplyDraftTemplateRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision - 1,
            template_id: Some(first.clone()),
        }))
        .0,
        ErrorCode::Conflict
    );
}

#[tokio::test]
async fn template_images_are_copied_into_each_draft() {
    let f = fixture(&[plain("x")]);
    let png = picture(image::ImageFormat::Png, 3, 2);
    let (staged, _, _) = f.core.prepare_signature_image("logo.png", &png).unwrap();
    let cid = staged.content_id.clone();
    let state = f
        .core
        .save_template(SaveTemplateRequest {
            id: None,
            name: "Logo".into(),
            subject: String::new(),
            body_html: format!("<p>Hello</p><p><img src=\"cid:{cid}\"></p>"),
            staged_images: vec![staged],
            kept_attachments: None,
            staged_attachments: vec![],
        })
        .unwrap();
    let template = &state.templates[0];
    assert_eq!(template.images.len(), 1);
    let (_, preview) = f
        .core
        .template_image_preview(&template.id, &template.images[0].id)
        .unwrap();
    assert!(!preview.is_empty());

    let mut request = f.blank(None);
    request.template = Some(DraftTemplateSelection::Specific {
        template_id: template.id.clone(),
    });
    let draft = f.core.draft_create(request, NONE).unwrap();
    let [image] = inline_of(&draft)[..] else {
        panic!("one inline image expected");
    };
    let draft_cid = image.content_id.clone().unwrap();
    assert_ne!(draft_cid, cid, "each draft gets its own Content-ID");
    assert!(draft.body_html.contains(&format!("cid:{draft_cid}")));
    assert!(
        draft.is_blank(),
        "the template's own image is not user content"
    );

    // Switching away drops the copy.
    let cleared = apply(&f, &draft, None);
    assert!(inline_of(&cleared).is_empty());
}

#[tokio::test]
async fn a_draft_can_be_saved_as_a_template() {
    let f = fixture(&[plain("Original body")]);
    let reply = derive_with(&f, DraftKind::Reply, None);
    let written = reply.body_html.replacen(
        "<p></p>",
        "<p>Sounds good, <strong>see you</strong>.</p>",
        1,
    );
    let reply = set_body(&f, &reply, written);
    let png = picture(image::ImageFormat::Png, 2, 2);
    let reply = add_inline(&f, &reply, "pic.png", &png).unwrap();
    let cid = inline_of(&reply)[0].content_id.clone().unwrap();
    let with_image = reply.body_html.replacen(
        "see you</strong>.</p>",
        &format!("see you</strong>.</p><p><img src=\"cid:{cid}\"></p>"),
        1,
    );
    let reply = set_body(&f, &reply, with_image);

    let state = f
        .core
        .save_template_from_draft(SaveTemplateFromDraftRequest {
            draft_id: reply.id.clone(),
            name: "Agree".into(),
            include_attachments: false,
        })
        .unwrap();
    let template = &state.templates[0];
    assert_eq!(template.name, "Agree");
    assert_eq!(template.subject, "", "a reply's subject is not kept");
    assert!(template.body_html.contains("<strong>see you</strong>"));
    assert!(
        !template.body_html.contains("Original body"),
        "{}",
        template.body_html
    );
    assert!(!template.body_html.contains("blockquote"));
    assert_eq!(template.images.len(), 1);

    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let draft = set_body(&f, &draft, "<p>Weekly</p>".into());
    let updated = f
        .core
        .draft_update(UpdateDraftRequest {
            sender_address: None,
            id: draft.id.clone(),
            expected_revision: draft.revision,
            account_id: None,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: "Status".into(),
            body_html: draft.body_html.clone(),
        })
        .unwrap();
    let state = f
        .core
        .save_template_from_draft(SaveTemplateFromDraftRequest {
            draft_id: updated.id.clone(),
            name: "Status".into(),
            include_attachments: false,
        })
        .unwrap();
    let saved = state.templates.iter().find(|t| t.name == "Status").unwrap();
    assert_eq!(saved.subject, "Status");
}

#[tokio::test]
async fn only_app_made_new_mail_counts_as_untouched_blank() {
    let f = fixture(&[plain("x")]);
    // A subject from the caller (a mailto link) is content.
    let mut titled = f.blank(None);
    titled.subject = "Hello".into();
    let titled = f.core.draft_create(titled, NONE).unwrap();
    assert_eq!(titled.untouched_fingerprint, None);
    assert!(!titled.is_blank());
    // A reply without recipients still keeps its quote.
    f.set_headers(
        0,
        "Mine",
        ("Own", "own@example.org"),
        ("[]", "[]", "[]"),
        None,
    );
    let reply = derive_with(&f, DraftKind::Reply, None);
    assert!(reply.is_untouched());
    assert!(!reply.is_blank());
}

#[test]
fn user_region_and_fingerprint_rules() {
    use super::super::body::{replace_user_region, untouched_fingerprint, user_region_html};
    let reply = r#"<p>Mine</p><p></p><div data-mailx-signature="">Sig</div><p></p><p>On Monday, Bo wrote:</p><blockquote><p>Quoted</p></blockquote>"#;
    assert_eq!(user_region_html(reply, DraftKind::Reply), "<p>Mine</p>");
    let replaced = replace_user_region(reply, Some("<p>T</p>"), DraftKind::Reply);
    assert!(
        replaced.starts_with("<p>T</p><p></p><div data-mailx-signature"),
        "{replaced}"
    );
    assert!(replaced.ends_with("<blockquote><p>Quoted</p></blockquote>"));
    let cleared = replace_user_region(reply, None, DraftKind::Reply);
    assert!(
        cleared.starts_with("<p></p><p></p><div data-mailx-signature"),
        "{cleared}"
    );

    // Without a signature the quote intro bounds the region.
    let bare = "<p>Mine</p><p>On Monday, Bo wrote:</p><blockquote><p>Q</p></blockquote>";
    assert_eq!(user_region_html(bare, DraftKind::Reply), "<p>Mine</p>");
    let forward = "<p>Mine</p><p>---------- Forwarded message ----------</p><p>From: Bo</p>";
    assert_eq!(user_region_html(forward, DraftKind::Forward), "<p>Mine</p>");
    assert_eq!(
        replace_user_region(forward, Some("<p>T</p>"), DraftKind::Forward),
        "<p>T</p><p></p><p>---------- Forwarded message ----------</p><p>From: Bo</p>"
    );

    // The fingerprint ignores whitespace and the signature, not text or images.
    let base = untouched_fingerprint("Subject", "<p>Hello world</p>", 0);
    assert_eq!(
        base,
        untouched_fingerprint(" Subject ", "<p>Hello\u{a0}world</p>\n<p></p>", 0)
    );
    assert_eq!(
        base,
        untouched_fingerprint(
            "Subject",
            r#"<p>Hello world</p><div data-mailx-signature="x"><p>Sig</p></div>"#,
            0
        )
    );
    assert_ne!(
        base,
        untouched_fingerprint("Subject", "<p>Hello world!</p>", 0)
    );
    assert_ne!(
        base,
        untouched_fingerprint("Other", "<p>Hello world</p>", 0)
    );
    assert_ne!(
        base,
        untouched_fingerprint("Subject", r#"<p>Hello world<img src="cid:a@b"></p>"#, 0)
    );
    assert_eq!(base.len(), 16);

    // A value the app filled stays out while its text is unchanged; an edited
    // one counts (sending.md 17.11).
    let filled = untouched_fingerprint(
        "",
        r#"<p><span data-mailx-var="recipientName" data-mailx-value="张三">张三</span>，您好</p>"#,
        0,
    );
    assert_eq!(
        filled,
        untouched_fingerprint(
            "",
            r#"<p><span data-mailx-var="recipientName" data-mailx-value="李四">李四</span>，您好</p>"#,
            0
        )
    );
    assert_ne!(
        filled,
        untouched_fingerprint(
            "",
            r#"<p><span data-mailx-var="recipientName" data-mailx-value="张三">张总</span>，您好</p>"#,
            0
        )
    );

    // Shared vector with frontend/src/features/composer/draft-html.test.ts.
    assert_eq!(
        untouched_fingerprint(
            "周报 Weekly",
            r#"<p>Hello <strong>世界</strong></p><p><img src="cid:a@b"></p><div data-mailx-signature=""><p>Sig</p></div>"#,
            0
        ),
        "5952ed82c2d206d6"
    );
    // A chip's label is the UI language's; it does not count.
    assert_eq!(
        untouched_fingerprint(
            "",
            r#"<p><span data-mailx-var="today">今天日期</span>好</p>"#,
            0
        ),
        untouched_fingerprint(
            "",
            r#"<p><span data-mailx-var="today">Today's date</span>好</p>"#,
            0
        )
    );
    // Template files count too; with none the value is unchanged from before.
    assert_eq!(
        untouched_fingerprint("周报", "<p>Hi</p>", 2),
        "1e2ab31f944a99bc"
    );
}

#[tokio::test]
async fn an_address_uses_its_own_template_for_new_mail() {
    let f = fixture(&[plain("x")]);
    let (account_default, _) = save(&f, "Account", "", "<p>Account template</p>");
    set_default(&f, DraftKind::New, Some(&account_default));
    let (own, _) = save(&f, "Own", "", "<p>Alias template</p>");
    let identities = save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({
            "template": [{"kind": "new", "selection": {"mode": "specific", "templateId": own}}]
        }),
    );
    let alias = identities
        .iter()
        .find(|identity| identity.address == "sales@example.invalid")
        .unwrap();
    assert_eq!(alias.template.len(), 1);
    assert_eq!(alias.template[0].kind, DraftKind::New);

    let primary = f.core.draft_create(f.blank(None), NONE).unwrap();
    assert!(
        primary.body_html.contains("Account template"),
        "{}",
        primary.body_html
    );

    let mut from_alias = f.blank(None);
    from_alias.sender_address = Some("sales@example.invalid".into());
    let alias_draft = f.core.draft_create(from_alias, NONE).unwrap();
    assert!(
        alias_draft.body_html.contains("Alias template"),
        "{}",
        alias_draft.body_html
    );
    assert!(!alias_draft.body_html.contains("Account template"));
}

#[tokio::test]
async fn an_address_can_use_no_template_or_follow_the_account() {
    let f = fixture(&[plain("x")]);
    let (account_default, _) = save(&f, "Account", "", "<p>Account template</p>");
    set_default(&f, DraftKind::New, Some(&account_default));
    save_alias(
        &f,
        "quiet@example.invalid",
        serde_json::json!({
            "template": [{"kind": "new", "selection": {"mode": "none"}}]
        }),
    );
    save_alias(&f, "plain@example.invalid", serde_json::json!({}));

    let mut quiet = f.blank(None);
    quiet.sender_address = Some("quiet@example.invalid".into());
    let quiet = f.core.draft_create(quiet, NONE).unwrap();
    assert!(
        !quiet.body_html.contains("Account template"),
        "{}",
        quiet.body_html
    );

    let mut following = f.blank(None);
    following.sender_address = Some("plain@example.invalid".into());
    let following = f.core.draft_create(following, NONE).unwrap();
    assert!(
        following.body_html.contains("Account template"),
        "{}",
        following.body_html
    );
}

#[tokio::test]
async fn reply_all_uses_the_addresses_reply_template() {
    let f = fixture(&[plain("x")]);
    let (reply_template, _) = save(&f, "Reply", "", "<p>Reply template</p>");
    save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({
            "template": [{"kind": "reply", "selection": {"mode": "specific", "templateId": reply_template}}]
        }),
    );
    let draft = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            sender_address: Some("sales@example.invalid".into()),
            email_id: f.emails[0].clone(),
            kind: DraftKind::ReplyAll,
            client_mutation_id: id(),
            signature: None,
            template: None,
            quoted_text: None,
        })
        .unwrap();
    assert!(
        draft.body_html.contains("Reply template"),
        "{}",
        draft.body_html
    );
}

#[tokio::test]
async fn deleting_a_template_falls_back_to_the_account() {
    let f = fixture(&[plain("x")]);
    let (account_default, _) = save(&f, "Account", "", "<p>Account template</p>");
    set_default(&f, DraftKind::New, Some(&account_default));
    let (own, _) = save(&f, "Own", "", "<p>Alias template</p>");
    save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({
            "template": [{"kind": "new", "selection": {"mode": "specific", "templateId": own}}]
        }),
    );
    f.core.delete_template(&own).unwrap();

    let mut from_alias = f.blank(None);
    from_alias.sender_address = Some("sales@example.invalid".into());
    let draft = f.core.draft_create(from_alias, NONE).unwrap();
    assert!(
        draft.body_html.contains("Account template"),
        "{}",
        draft.body_html
    );
}
