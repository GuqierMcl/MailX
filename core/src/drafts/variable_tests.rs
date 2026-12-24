//! Template variables and template attachments (sending.md section 17.11).
use super::*;
use crate::{
    DraftTemplateSelection, SaveTemplateFromDraftRequest, SaveTemplateRequest, TemplatesState,
};

fn var(key: &str, fallback: Option<&str>) -> String {
    match fallback {
        Some(fallback) => {
            format!("<span data-mailx-var=\"{key}\" data-fallback=\"{fallback}\">{key}</span>")
        }
        None => format!("<span data-mailx-var=\"{key}\">{key}</span>"),
    }
}

fn save_with(f: &Fixture, request: SaveTemplateRequest) -> TemplatesState {
    f.core.save_template(request).unwrap()
}

fn request(name: &str, subject: &str, body_html: String) -> SaveTemplateRequest {
    SaveTemplateRequest {
        id: None,
        name: name.into(),
        subject: subject.into(),
        body_html,
        staged_images: vec![],
        kept_attachments: None,
        staged_attachments: vec![],
        ..Default::default()
    }
}

fn start(f: &Fixture, template_id: &str, to: Vec<MailAddress>) -> Draft {
    let mut draft = f.blank(None);
    draft.to = to;
    draft.template = Some(DraftTemplateSelection::Specific {
        template_id: template_id.to_owned(),
    });
    f.core.draft_create(draft, NONE).unwrap()
}

fn with_to(f: &Fixture, draft: &Draft, to: Vec<MailAddress>) -> Draft {
    f.core
        .draft_update(UpdateDraftRequest {
            id: draft.id.clone(),
            sender_address: None,
            expected_revision: draft.revision,
            account_id: None,
            to,
            cc: vec![],
            bcc: vec![],
            subject: draft.subject.clone(),
            body_html: draft.body_html.clone(),
            detach_thread: None,
        })
        .unwrap()
}

#[tokio::test]
async fn known_values_fill_in_and_recipients_wait_for_a_recipient() {
    let f = fixture(&[plain("x")]);
    let body = format!(
        "<p>{}，您好。我是 {}，今天 {}。{}</p>",
        var("recipientName", Some("各位")),
        var("myName", None),
        var("today", None),
        var("originalSubject", Some("上次那封")),
    );
    let state = save_with(
        &f,
        request("Weekly", "{{today}} 周报 {{recipientName}}", body),
    );
    let template = &state.templates[0];
    let keys: Vec<&str> = template.variables.iter().map(|v| v.key()).collect();
    assert_eq!(
        keys,
        ["today", "recipientName", "myName", "originalSubject"]
    );

    let draft = start(&f, &template.id, vec![]);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert_eq!(
        draft.subject,
        format!("{today} 周报 {{{{recipientName}}}}"),
        "only subject variables"
    );
    assert!(draft.body_html.contains(&today), "{}", draft.body_html);
    assert!(
        draft.body_html.contains("上次那封"),
        "no original: fallback"
    );
    assert!(
        draft.body_html.contains("data-mailx-var=\"recipientName\""),
        "still pending"
    );
    assert!(draft.body_html.contains("data-mailx-value=\"上次那封\""));
    assert!(draft.is_untouched());
    assert!(draft.is_blank());

    // Adding a recipient fills it in; the draft still counts as untouched.
    let draft = with_to(&f, &draft, vec![who(Some("张三"), "zhang@example.org")]);
    assert_eq!(
        draft.body_html.matches("data-mailx-var=").count(),
        draft.body_html.matches("data-mailx-value=").count(),
        "nothing waits any more: {}",
        draft.body_html
    );
    assert!(
        draft.body_text.contains("张三，您好"),
        "{}",
        draft.body_text
    );
    assert!(draft.is_untouched(), "the app filled it, not the user");

    // Starting with recipients fills it at once.
    let ready = start(&f, &template.id, vec![who(None, "li@example.org")]);
    assert!(ready.body_text.contains("li，您好"), "{}", ready.body_text);
}

#[tokio::test]
async fn sent_mail_carries_fallbacks_and_no_markers() {
    let f = fixture(&[plain("x")]);
    let body = format!(
        "<p>{}，{}好</p>",
        var("recipientName", Some("各位")),
        var("recipientEmail", None)
    );
    let state = save_with(&f, request("Hi", "", body));
    let draft = start(&f, &state.templates[0].id, vec![]);
    assert!(
        draft.body_text.contains("各位，好"),
        "{:?}",
        draft.body_text
    );
    let html = crate::drafts::body::email_document(&draft.body_html);
    assert!(html.contains("各位，好"), "{html}");
    assert!(!html.contains("data-mailx"), "{html}");
    assert!(!html.contains("recipientEmail"), "{html}");
}

#[tokio::test]
async fn replies_fill_the_original_message() {
    let f = fixture(&[plain("Original body")]);
    f.set_headers(
        0,
        "Plans",
        ("Bo Li", "bo@example.org"),
        (r#"[{"name":null,"address":"own@example.org"}]"#, "[]", "[]"),
        None,
    );
    let body = format!(
        "<p>{} 你好，关于「{}」（{}）：</p>",
        var("recipientName", None),
        var("originalSubject", None),
        var("originalDate", None)
    );
    let state = save_with(&f, request("Reply", "", body));
    let reply = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            email_id: f.emails[0].clone(),
            kind: DraftKind::Reply,
            client_mutation_id: id(),
            signature: None,
            sender_address: None,
            template: Some(DraftTemplateSelection::Specific {
                template_id: state.templates[0].id.clone(),
            }),
            quoted_text: None,
        })
        .unwrap();
    assert!(
        reply.body_text.contains("Bo Li 你好"),
        "{}",
        reply.body_text
    );
    assert!(reply.body_text.contains("「Plans」"), "{}", reply.body_text);
    assert!(
        reply.body_html.contains("2026-10-20"),
        "{}",
        reply.body_html
    );
    assert_eq!(
        reply.body_html.matches("data-mailx-var=").count(),
        reply.body_html.matches("data-mailx-value=").count(),
        "{}",
        reply.body_html
    );
}

fn stage(f: &Fixture, name: &str, bytes: &[u8]) -> crate::StagedTemplateAttachment {
    f.core.prepare_template_attachment(name, bytes).unwrap()
}

#[tokio::test]
async fn template_attachments_come_along_and_switch_with_the_template() {
    let f = fixture(&[plain("x")]);
    let mut first = request("First", "", "<p>First</p>".into());
    first.staged_attachments = vec![stage(&f, "plan.txt", b"plan")];
    let state = save_with(&f, first);
    let first_id = state.templates[0].id.clone();
    assert_eq!(state.templates[0].attachments.len(), 1);
    assert_eq!(state.templates[0].attachments[0].media_type, "text/plain");
    let mut second = request("Second", "", "<p>Second</p>".into());
    second.staged_attachments = vec![stage(&f, "a.txt", b"a"), stage(&f, "b.txt", b"b")];
    let state = save_with(&f, second);
    let second_id = state
        .templates
        .iter()
        .find(|t| t.name == "Second")
        .unwrap()
        .id
        .clone();

    let draft = start(&f, &first_id, vec![]);
    let files: Vec<_> = draft.attachments.iter().filter(|a| !a.inline).collect();
    assert_eq!(files.len(), 1);
    assert!(files[0].from_template);
    assert!(
        draft.is_untouched() && draft.is_blank(),
        "a template's own file is not user content"
    );

    // The user's own file stays through a switch; the template's are replaced.
    let draft = add(&f, &draft, "mine.txt", b"mine").unwrap();
    assert!(!draft.is_blank());
    let switched = apply_template(&f, &draft, Some(&second_id));
    let names: Vec<&str> = switched
        .attachments
        .iter()
        .filter(|a| !a.inline)
        .map(|a| a.file_name.as_str())
        .collect();
    assert_eq!(names, ["mine.txt", "a.txt", "b.txt"]);
    let cleared = apply_template(&f, &switched, None);
    let names: Vec<&str> = cleared
        .attachments
        .iter()
        .map(|a| a.file_name.as_str())
        .collect();
    assert_eq!(names, ["mine.txt"]);

    // Removing a template's file is an edit.
    let fresh = start(&f, &second_id, vec![]);
    let file = fresh
        .attachments
        .iter()
        .find(|a| a.file_name == "a.txt")
        .unwrap()
        .id
        .clone();
    let fewer = f
        .core
        .remove_attachment(crate::RemoveAttachmentRequest {
            draft_id: fresh.id.clone(),
            attachment_id: file,
            expected_revision: fresh.revision,
        })
        .unwrap();
    assert!(!fewer.is_untouched());
    assert!(!fewer.is_blank());

    // Editing a template keeps only the files the request names.
    let kept = state
        .templates
        .iter()
        .find(|t| t.name == "Second")
        .unwrap()
        .attachments[1]
        .id
        .clone();
    let mut edit = request("Second", "", "<p>Second</p>".into());
    edit.id = Some(second_id.clone());
    edit.kept_attachments = Some(vec![kept]);
    let state = save_with(&f, edit);
    let names: Vec<&str> = state
        .templates
        .iter()
        .find(|t| t.id == second_id)
        .unwrap()
        .attachments
        .iter()
        .map(|a| a.file_name.as_str())
        .collect();
    assert_eq!(names, ["b.txt"]);
}

#[tokio::test]
async fn saving_a_draft_can_include_its_files() {
    let f = fixture(&[plain("x")]);
    let draft = f.core.draft_create(f.blank(None), NONE).unwrap();
    let draft = set_body(&f, &draft, "<p>Report attached</p>".into());
    let draft = add(&f, &draft, "report.pdf", b"%PDF-1.7 hi").unwrap();
    let save = |include_attachments: bool, name: &str| {
        f.core
            .save_template_from_draft(SaveTemplateFromDraftRequest {
                draft_id: draft.id.clone(),
                name: name.into(),
                include_attachments,
                include_recipients: false,
            })
            .unwrap()
    };
    let state = save(true, "With");
    let with = state.templates.iter().find(|t| t.name == "With").unwrap();
    assert_eq!(with.attachments.len(), 1);
    assert_eq!(with.attachments[0].file_name, "report.pdf");
    let state = save(false, "Without");
    assert!(
        state
            .templates
            .iter()
            .find(|t| t.name == "Without")
            .unwrap()
            .attachments
            .is_empty()
    );
}

fn apply_template(f: &Fixture, draft: &Draft, template_id: Option<&str>) -> Draft {
    f.core
        .draft_apply_template(crate::ApplyDraftTemplateRequest {
            draft_id: draft.id.clone(),
            expected_revision: draft.revision,
            template_id: template_id.map(str::to_owned),
        })
        .unwrap()
}

#[tokio::test]
async fn a_forwards_originals_stay_out_of_a_template() {
    let f = fixture(&[mixed(&[(PDF, "JVBERi0xLjcgaGk=")])]);
    let forward = f
        .core
        .create_draft_from(CreateDraftFromRequest {
            email_id: f.emails[0].clone(),
            kind: DraftKind::Forward,
            client_mutation_id: id(),
            signature: None,
            template: None,
            sender_address: None,
            quoted_text: None,
        })
        .unwrap();
    let forward = add(&f, &forward, "mine.txt", b"mine").unwrap();
    let state = f
        .core
        .save_template_from_draft(SaveTemplateFromDraftRequest {
            draft_id: forward.id.clone(),
            name: "FYI".into(),
            include_attachments: true,
            include_recipients: false,
        })
        .unwrap();
    let names: Vec<&str> = state.templates[0]
        .attachments
        .iter()
        .map(|a| a.file_name.as_str())
        .collect();
    assert_eq!(names, ["mine.txt"]);
}

#[tokio::test]
async fn my_name_and_address_follow_the_alias_the_draft_sends_from() {
    let f = fixture(&[plain("x")]);
    save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({"senderName": "Sales Desk"}),
    );
    let body = format!(
        "<p>{} &lt;{}&gt;</p>",
        var("myName", None),
        var("myEmail", None)
    );
    let state = save_with(&f, request("Sig", "", body));
    let template_id = state.templates[0].id.clone();

    let mut from_alias = f.blank(None);
    from_alias.sender_address = Some("sales@example.invalid".into());
    from_alias.template = Some(DraftTemplateSelection::Specific {
        template_id: template_id.clone(),
    });
    let draft = f.core.draft_create(from_alias, NONE).unwrap();
    assert_eq!(
        draft.sender_address.as_deref(),
        Some("sales@example.invalid")
    );
    assert!(
        draft
            .body_text
            .contains("Sales Desk <sales@example.invalid>"),
        "{}",
        draft.body_text
    );

    // The primary address fills in the account's own address.
    let primary = start(&f, &template_id, vec![]);
    assert!(
        primary.body_text.contains("<fixture@example.invalid>"),
        "{}",
        primary.body_text
    );
}

#[tokio::test]
async fn applying_again_refills_values_for_a_new_sender_and_new_recipients() {
    let f = fixture(&[plain("x")]);
    save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({"senderName": "Sales Desk"}),
    );
    let body = format!(
        "<p>{} / {}</p>",
        var("recipientName", None),
        var("myEmail", None)
    );
    let state = save_with(&f, request("Hello", "From {{myEmail}}", body));
    let template_id = state.templates[0].id.clone();
    let draft = start(&f, &template_id, vec![who(Some("Zhang"), "z@x.invalid")]);
    assert_eq!(draft.subject, "From fixture@example.invalid");
    assert!(draft.is_untouched());

    // The composer saves the new sender and recipient first, then applies the
    // same template again while nothing is written (sending.md 17.10).
    let moved = f
        .core
        .draft_update(UpdateDraftRequest {
            id: draft.id.clone(),
            sender_address: Some(Some("sales@example.invalid".into())),
            expected_revision: draft.revision,
            account_id: None,
            to: vec![who(Some("Li"), "li@x.invalid")],
            cc: vec![],
            bcc: vec![],
            subject: draft.subject.clone(),
            body_html: draft.body_html.clone(),
            detach_thread: None,
        })
        .unwrap();
    assert!(moved.is_untouched(), "a sender or recipient is not an edit");
    let again = f
        .core
        .draft_apply_template(crate::ApplyDraftTemplateRequest {
            draft_id: moved.id.clone(),
            expected_revision: moved.revision,
            template_id: Some(template_id),
        })
        .unwrap();
    assert_eq!(
        again.subject, "From sales@example.invalid",
        "an untouched subject is the template's, even filled for another sender"
    );
    assert!(
        again.body_text.contains("Li / sales@example.invalid"),
        "{}",
        again.body_text
    );
    assert!(again.is_untouched());
}

fn edit_body(f: &Fixture, draft: &Draft, body_html: String) -> Draft {
    f.core
        .draft_update(UpdateDraftRequest {
            id: draft.id.clone(),
            sender_address: None,
            expected_revision: draft.revision,
            account_id: None,
            to: draft.to.clone(),
            cc: vec![],
            bcc: vec![],
            subject: draft.subject.clone(),
            body_html,
            detach_thread: None,
        })
        .unwrap()
}

fn switch_sender(f: &Fixture, draft: &Draft, address: &str) -> Draft {
    f.core
        .draft_update(UpdateDraftRequest {
            id: draft.id.clone(),
            sender_address: Some(Some(address.into())),
            expected_revision: draft.revision,
            account_id: None,
            to: draft.to.clone(),
            cc: vec![],
            bcc: vec![],
            subject: draft.subject.clone(),
            body_html: draft.body_html.clone(),
            detach_thread: None,
        })
        .unwrap()
}

#[tokio::test]
async fn a_filled_value_follows_new_recipients_until_the_user_edits_it() {
    let f = fixture(&[plain("x")]);
    let body = format!("<p>{}，您好</p>", var("recipientName", Some("各位")));
    let state = save_with(&f, request("Hi", "", body));
    let template_id = state.templates[0].id.clone();
    let draft = start(
        &f,
        &template_id,
        vec![who(Some("张三"), "z@example.invalid")],
    );
    assert!(
        draft.body_html.contains("data-mailx-value=\"张三\""),
        "{}",
        draft.body_html
    );
    assert!(draft.is_untouched());

    // A new recipient: the value follows, and the draft is still the app's.
    let draft = with_to(&f, &draft, vec![who(Some("李四"), "li@example.invalid")]);
    assert!(
        draft.body_html.contains("data-mailx-value=\"李四\""),
        "{}",
        draft.body_html
    );
    assert!(!draft.body_html.contains("张三"), "{}", draft.body_html);
    assert!(draft.is_untouched(), "the app filled it, not the user");

    // Once the user edits the value, it is theirs.
    let edited = edit_body(&f, &draft, draft.body_html.replace(">李四<", ">李总<"));
    assert!(edited.body_html.contains("李总"), "{}", edited.body_html);
    assert!(
        !edited.body_html.contains("data-mailx-value"),
        "{}",
        edited.body_html
    );
    assert!(!edited.is_untouched());
    let draft = with_to(&f, &edited, vec![who(Some("王五"), "w@example.invalid")]);
    assert!(
        draft.body_html.contains("李总"),
        "the user's value stays: {}",
        draft.body_html
    );
    assert!(!draft.body_html.contains("王五"), "{}", draft.body_html);
}

#[tokio::test]
async fn my_name_and_address_follow_a_new_sender_in_an_edited_draft() {
    let f = fixture(&[plain("x")]);
    save_alias(
        &f,
        "sales@example.invalid",
        serde_json::json!({"senderName": "Sales Desk"}),
    );
    let body = format!(
        "<p>{}</p><p>{}</p>",
        var("myName", None),
        var("myEmail", None)
    );
    let state = save_with(&f, request("Hi", "", body));
    let draft = start(&f, &state.templates[0].id, vec![]);
    assert!(
        draft
            .body_html
            .contains("data-mailx-value=\"fixture@example.invalid\""),
        "{}",
        draft.body_html
    );

    // The user writes something, so the template no longer replaces the draft.
    let draft = edit_body(&f, &draft, format!("<p>我写的</p>{}", draft.body_html));
    assert!(!draft.is_untouched());

    // The filled values still follow the sender.
    let draft = switch_sender(&f, &draft, "sales@example.invalid");
    assert!(
        draft
            .body_html
            .contains("data-mailx-value=\"sales@example.invalid\""),
        "{}",
        draft.body_html
    );
    assert!(
        draft.body_html.contains("Sales Desk"),
        "{}",
        draft.body_html
    );
    assert!(!draft.body_html.contains("fixture@example.invalid"));
    assert!(draft.body_html.contains("我写的"));
    assert!(
        draft.body_text.contains("Sales Desk") && draft.body_text.contains("sales@example.invalid"),
        "{}",
        draft.body_text
    );
}

#[tokio::test]
async fn clearing_the_recipients_returns_the_value_to_a_chip() {
    let f = fixture(&[plain("x")]);
    let body = format!("<p>{}，您好</p>", var("recipientName", Some("各位")));
    let state = save_with(&f, request("Hi", "", body));
    let draft = start(
        &f,
        &state.templates[0].id,
        vec![who(Some("张三"), "z@example.invalid")],
    );
    assert!(draft.body_html.contains("data-mailx-value=\"张三\""));

    let draft = with_to(&f, &draft, vec![]);
    assert!(
        draft.body_html.contains("data-mailx-var=\"recipientName\"")
            && !draft.body_html.contains("data-mailx-value"),
        "{}",
        draft.body_html
    );
    assert!(
        draft.body_html.contains("data-fallback=\"各位\""),
        "{}",
        draft.body_html
    );
    assert!(
        draft.body_text.contains("各位，您好"),
        "{}",
        draft.body_text
    );
}

#[tokio::test]
async fn today_keeps_what_it_was_given() {
    let f = fixture(&[plain("x")]);
    let body = format!("<p>{}</p>", var("today", None));
    let state = save_with(&f, request("Hi", "", body));
    let draft = start(
        &f,
        &state.templates[0].id,
        vec![who(Some("张三"), "z@example.invalid")],
    );
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    assert!(
        draft
            .body_html
            .contains(&format!("data-mailx-value=\"{today}\"")),
        "{}",
        draft.body_html
    );
    let draft = with_to(&f, &draft, vec![who(Some("李四"), "li@example.invalid")]);
    assert!(
        draft
            .body_html
            .contains(&format!("data-mailx-value=\"{today}\"")),
        "{}",
        draft.body_html
    );
}

#[tokio::test]
async fn sent_mail_carries_only_the_values() {
    let f = fixture(&[plain("x")]);
    let body = format!(
        "<p>{}，您好</p><p>{}</p>",
        var("recipientName", Some("各位")),
        var("today", None)
    );
    let state = save_with(&f, request("Hi", "", body));
    let draft = start(
        &f,
        &state.templates[0].id,
        vec![who(Some("张三"), "z@example.invalid")],
    );
    let html = crate::drafts::body::email_document(&draft.body_html);
    assert!(html.contains("张三，您好"), "{html}");
    assert!(!html.contains("data-mailx"), "{html}");
    assert!(!html.contains("data-fallback"), "{html}");
    assert!(
        draft.body_text.contains("张三，您好"),
        "{}",
        draft.body_text
    );
}

#[tokio::test]
async fn saving_a_draft_as_a_template_keeps_its_variables() {
    let f = fixture(&[plain("x")]);
    let body = format!(
        "<p>{}，您好，我是 {}。</p>",
        var("recipientName", Some("各位")),
        var("myName", None)
    );
    let state = save_with(&f, request("Hi", "", body));
    let draft = start(
        &f,
        &state.templates[0].id,
        vec![who(Some("张三"), "z@example.invalid")],
    );
    let saved = f
        .core
        .save_template_from_draft(SaveTemplateFromDraftRequest {
            draft_id: draft.id.clone(),
            name: "Saved".into(),
            include_attachments: false,
            include_recipients: false,
        })
        .unwrap();
    let template = saved.templates.iter().find(|t| t.name == "Saved").unwrap();
    assert!(
        template
            .body_html
            .contains("data-mailx-var=\"recipientName\""),
        "{}",
        template.body_html
    );
    assert!(
        !template.body_html.contains("data-mailx-value"),
        "{}",
        template.body_html
    );
    assert!(
        !template.body_html.contains("张三"),
        "{}",
        template.body_html
    );
    let keys: Vec<&str> = template.variables.iter().map(|v| v.key()).collect();
    assert_eq!(keys, ["recipientName", "myName"]);

    // The new template asks again when it is applied.
    let next = start(
        &f,
        &template.id,
        vec![who(Some("王五"), "w@example.invalid")],
    );
    assert!(
        next.body_html.contains("data-mailx-value=\"王五\""),
        "{}",
        next.body_html
    );
    assert!(!next.body_html.contains("张三"));
}
