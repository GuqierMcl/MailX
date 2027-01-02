use std::sync::{Arc, Mutex};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

use super::*;
use crate::accounts::sync_plan::tests::config;
use crate::{
    Caller, CreateDraftFromRequest, CreateDraftRequest, Draft, DraftOrigin, ErrorCode, MailAddress,
    MailxCore, QueueSendRequest,
};

const CJK: &str = "你好😀世界👨‍👩‍👧漢字🎉";

fn plain(raw: &str) -> Vec<u8> {
    format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{raw}").into_bytes()
}

#[derive(Default)]
struct Sink(Mutex<Vec<ToolCallRecord>>);

impl ToolAudit for Sink {
    fn record(&self, record: &ToolCallRecord) {
        self.0.lock().unwrap().push(record.clone());
    }
}

struct Fx {
    _dir: TempDir,
    core: MailxCore,
    db: Connection,
    emails: Vec<String>,
    account: String,
    tools: Tools,
    audit: Arc<Sink>,
    default_account: Arc<Mutex<String>>,
}

/// One account with cached messages: 0 is ASCII, 1 is CJK/emoji, 2 is long.
fn fx() -> Fx {
    let dir = TempDir::new().unwrap();
    let long = "abcdefghij".repeat(1_200);
    let raws = [plain("hello world"), plain(CJK), plain(&long)];
    let refs: Vec<&[u8]> = raws.iter().map(Vec::as_slice).collect();
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        dir.path(),
        tokio::runtime::Handle::current(),
        &refs,
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    fx_from(dir, core, emails)
}

/// A real account (routable, plannable) whose messages are all uncached,
/// for downloads through a fake IMAP server. Stored UIDVALIDITY is 7 and the
/// uid of message `i` is `i + 1`.
fn fx_real(count: usize) -> Fx {
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(crate::secrets::test_support::MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let emails = core.with_accounts_for_test(|service| {
        let account = crate::sync::bodies::tests::create_account(service, "first");
        crate::sync::bodies::tests::seed(service, &account, &vec![Some(256); count]).1
    });
    fx_from(dir, core, emails)
}

fn fx_from(dir: TempDir, core: MailxCore, emails: Vec<String>) -> Fx {
    let db = Connection::open(dir.path().join("mailx.sqlite3")).unwrap();
    db.pragma_update(None, "foreign_keys", true).unwrap();
    let account: String = db
        .query_row("SELECT id FROM accounts", [], |r| r.get(0))
        .unwrap();
    let audit = Arc::new(Sink::default());
    let default_account = Arc::new(Mutex::new(String::new()));
    let default = default_account.clone();
    let tools =
        Tools::new(core.clone(), move || default.lock().unwrap().clone()).with_audit(audit.clone());
    Fx {
        _dir: dir,
        core,
        db,
        emails,
        account,
        tools,
        audit,
        default_account,
    }
}

impl Fx {
    fn add_account(&self) -> String {
        let id = Uuid::new_v4().to_string();
        self.db
            .execute(
                "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
                 VALUES (?1, 1, 'Other', 'other@example.com', ?2, '2030-01-01T00:00:00.000Z', '2030-01-01T00:00:00.000Z')",
                params![id, Uuid::new_v4().to_string()],
            )
            .unwrap();
        id
    }

    fn call(&self, ctx: &RequestContext, tool: &str, input: Value) -> Result<Value, ToolError> {
        self.tools.call(ctx, tool, input)
    }

    fn read(&self, ctx: &RequestContext, index: usize, extra: Value) -> Result<Value, ToolError> {
        let mut input = json!({ "emailId": self.emails[index] });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.call(ctx, "mail_read", input)
    }
}

fn mcp() -> RequestContext {
    RequestContext::new(
        Principal::LocalMcp {
            connection_id: "conn-1".into(),
            client_name: Some("Test Client".into()),
        },
        Grant::mcp_default(),
        "req-mcp",
    )
}

fn agent() -> RequestContext {
    RequestContext::new(
        Principal::BuiltinAgent {
            run_id: "run-1".into(),
        },
        Grant::mcp_default(),
        "req-agent",
    )
}

fn both() -> [RequestContext; 2] {
    [mcp(), agent()]
}

fn with_grant(mut ctx: RequestContext, grant: Grant) -> RequestContext {
    ctx.grant = grant;
    ctx
}

fn code(result: Result<Value, ToolError>) -> ToolErrorCode {
    result.unwrap_err().code
}

#[tokio::test]
async fn both_audiences_list_their_tools_with_schemas_and_limits() {
    let f = fx();
    for audience in [Audience::Mcp, Audience::BuiltinAgent] {
        let list = f.tools.list(audience);
        let ids: Vec<_> = list.iter().map(|t| t.id).collect();
        let mut expected = vec![
            "accounts_list",
            "mail_search",
            "mail_read",
            "mail_read_batch",
            "mail_folders",
            "draft_create",
            "draft_reply",
            "draft_list",
            "draft_read",
            "draft_update",
            "draft_delete",
            "signatures_list",
            "templates_list",
            "templates_save",
            "mail_flags",
            "mail_archive",
            "mail_set_aside",
            "mail_move",
            "mail_folder_create",
            "mail_save_to_local",
            "categories_list",
            "mail_set_category",
            "categories_upsert",
            "tags_list",
            "mail_tags",
            "accounts_refresh_sync",
            "reminders_list",
            "mail_snooze",
            "mail_watch_reply",
            "reminders_dismiss",
            "calendar_items_list",
            "action_item_set_status",
            "rules_list",
            "rules_preview",
            "rules_upsert",
            "rules_delete",
            "rules_run",
            "outbox_send",
            "outbox_read",
            "outbox_cancel",
            "draft_attachments",
            "mail_read_attachment",
        ];
        if audience == Audience::Mcp {
            expected.insert(18, "mail_trash");
            expected.insert(19, "mail_undo");
            expected.push("show_in_app");
        }
        expected.extend(["mail_conversation", "mail_contacts", "contacts_search"]);
        if audience == Audience::Mcp {
            expected.push("mail_save_attachment");
        }
        expected.push("mail_help");
        assert_eq!(ids, expected, "{audience:?}: {ids:?}");
        assert_eq!(ids.len(), expected.len());
        let delete = list.iter().find(|t| t.id == "draft_delete").unwrap();
        assert!(delete.annotations.destructive && !delete.annotations.read_only);
        let update = list.iter().find(|t| t.id == "draft_update").unwrap();
        assert!(!update.annotations.destructive && !update.annotations.read_only);
        for tool in &list {
            assert_eq!(tool.input_schema["type"], "object", "{}", tool.id);
            assert_eq!(
                tool.input_schema["additionalProperties"], false,
                "{}",
                tool.id
            );
            assert_eq!(tool.output_schema["type"], "object", "{}", tool.id);
            assert_eq!(tool.limits.max_text_chars, 32_000);
            assert!(!tool.required_actions.is_empty());
        }
        let search = &list[1];
        assert!(search.description.contains("untrusted"));
        assert!(search.annotations.read_only);
        let draft = &list[5];
        assert!(draft.description.contains("without sending"));
        assert!(draft.description.contains("untrusted"));
        assert!(draft.annotations.writes_local_data && !draft.annotations.read_only);
        assert!(list[2].description.contains("untrusted"));
        assert!(list[2].input_schema["properties"]["maxChars"].is_object());
        assert_eq!(
            list[2].input_schema["properties"]["download"]["type"],
            "boolean"
        );
        assert!(
            list[2].description.contains("never marks") || list[2].description.contains("never")
        );
        assert!(search.input_schema["properties"]["folderId"].is_object());
        let folders = &list[4];
        assert!(folders.annotations.read_only);
        assert_eq!(folders.required_actions, [Action::MailRead]);
        let reply = &list[6];
        assert!(reply.description.contains("without sending"));
        assert!(reply.description.contains("download: true"));
        assert!(reply.annotations.writes_local_data && !reply.annotations.read_only);
        assert_eq!(
            reply.required_actions,
            [Action::DraftCreate, Action::MailRead]
        );
    }
    let descriptor = serde_json::to_value(&f.tools.list(Audience::Mcp)[0]).unwrap();
    assert!(descriptor["inputSchema"].is_object());
    assert!(descriptor["requiredActions"][0] == "accounts:read");
}

#[tokio::test]
async fn list_for_hides_tools_the_grant_cannot_use() {
    let f = fx();
    let ctx = with_grant(
        mcp(),
        Grant::new(AccountScope::All, [Action::AccountsRead, Action::MailRead]),
    );
    let ids: Vec<_> = f.tools.list_for(&ctx).iter().map(|t| t.id).collect();
    assert_eq!(
        ids,
        [
            "accounts_list",
            "mail_search",
            "mail_read",
            "mail_read_batch",
            "mail_folders",
            "draft_list",
            "draft_read",
            "signatures_list",
            "templates_list",
            "categories_list",
            "tags_list",
            "reminders_list",
            "calendar_items_list",
            "rules_list",
            "rules_preview",
            "mail_read_attachment",
            "show_in_app",
            "mail_conversation",
            "mail_contacts",
            "contacts_search",
            "mail_help"
        ]
    );
}

#[tokio::test]
async fn mail_help_returns_input_schema_for_a_named_tool() {
    let f = fx();
    let ctx = mcp();
    let help = f
        .call(&ctx, "mail_help", json!({ "tool": "mail_move" }))
        .unwrap();
    let descriptor = f
        .tools
        .list_for(&ctx)
        .into_iter()
        .find(|tool| tool.id == "mail_move")
        .unwrap();
    assert_eq!(help["inputSchema"], descriptor.input_schema);
    assert_eq!(
        f.call(&ctx, "mail_help", json!({ "tool": "mailx_mail_move" }))
            .unwrap(),
        help
    );
    for key in ["emailIds", "accountId", "sourceFolderId", "targetFolderId"] {
        assert!(help["inputSchema"]["properties"][key].is_object(), "{key}");
    }
    assert!(
        f.call(&ctx, "mail_help", json!({}))
            .unwrap()
            .get("inputSchema")
            .is_none()
    );
}

#[tokio::test]
async fn a_tool_visible_to_one_audience_is_hidden_and_uncallable_from_the_other() {
    let mut f = fx();
    #[derive(serde::Deserialize, schemars::JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    f.tools.register(
        ToolSpec::new::<Empty, Value>("agent_only", "Agent only", "test", Annotations::READ_ONLY)
            .requires(&[Action::MailRead])
            .visible_to(Audience::BuiltinAgent, AudiencePolicy::DEFAULT),
        |_call: &ToolCall<'_>, _input: Empty| Ok(json!({ "ok": true })),
    );
    f.tools.register(
        ToolSpec::new::<Empty, Value>("nobody", "Nobody", "test", Annotations::READ_ONLY)
            .requires(&[Action::MailRead]),
        |_call: &ToolCall<'_>, _input: Empty| Ok(json!({ "ok": true })),
    );
    assert!(
        f.tools
            .list(Audience::BuiltinAgent)
            .iter()
            .any(|t| t.id == "agent_only")
    );
    assert!(
        !f.tools
            .list(Audience::Mcp)
            .iter()
            .any(|t| t.id == "agent_only")
    );
    assert!(
        !f.tools
            .list(Audience::BuiltinAgent)
            .iter()
            .any(|t| t.id == "nobody")
    );
    assert_eq!(
        f.call(&agent(), "agent_only", json!({})).unwrap(),
        json!({ "ok": true })
    );
    // Hidden reads as unknown even with a full grant, not as "forbidden".
    assert_eq!(
        code(f.call(&mcp(), "agent_only", json!({}))),
        ToolErrorCode::UnknownTool
    );
    assert_eq!(
        code(f.call(&agent(), "nobody", json!({}))),
        ToolErrorCode::UnknownTool
    );
    assert_eq!(
        code(f.call(&mcp(), "does_not_exist", json!({}))),
        ToolErrorCode::UnknownTool
    );
}

#[tokio::test]
async fn a_missing_action_is_not_permitted_and_is_checked_on_every_call() {
    let f = fx();
    for ctx in both() {
        let accounts_only = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::All, [Action::AccountsRead]),
        );
        for tool in ["mail_search", "mail_read", "draft_create"] {
            assert_eq!(
                code(f.call(&accounts_only, tool, json!({}))),
                ToolErrorCode::NotPermitted,
                "{tool}"
            );
        }
        // Not cached: the same tool works again under a wider grant.
        assert!(f.call(&ctx, "mail_search", json!({})).is_ok());
        assert!(f.call(&accounts_only, "mail_search", json!({})).is_err());
    }
}

#[tokio::test]
async fn list_accounts_reports_only_scoped_accounts_without_secrets() {
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(crate::secrets::test_support::MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let mut ids = Vec::new();
    for name in ["Work", "Home"] {
        let mut config = config(json!({ "kind": "direct" }));
        config["displayName"] = json!(name);
        let request: crate::CreateAccountRequest = serde_json::from_value(
            json!({ "requestId": Uuid::new_v4().to_string(), "config": config }),
        )
        .unwrap();
        ids.push(core.create_account(request).unwrap().id);
    }
    let tools = Tools::new(core, String::new);
    for ctx in both() {
        let out = tools.call(&ctx, "accounts_list", Value::Null).unwrap();
        let accounts = out["accounts"].as_array().unwrap();
        assert_eq!(accounts.len(), 2);
        let first = accounts[0].as_object().unwrap();
        let mut keys: Vec<_> = first.keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "canCreateFolders",
                "canSend",
                "defaultSenderAddress",
                "displayName",
                "emailAddress",
                "id",
                "isDefault",
                "isLocal",
                "senderAddresses",
                "syncStatus"
            ]
        );
        // The fixture's workers may or may not have started; the value is
        // always one of the coarse categories, never a server message.
        assert!(
            ["unknown", "syncing", "connectionError"]
                .contains(&first["syncStatus"].as_str().unwrap()),
            "{first:?}"
        );
        assert!(!out.to_string().contains("mail-secret"));
        assert!(!out.to_string().contains("imap.example.com"));

        let scoped = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![ids[1].clone()]),
                [Action::AccountsRead],
            ),
        );
        let out = tools.call(&scoped, "accounts_list", json!({})).unwrap();
        assert_eq!(out["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(out["accounts"][0]["id"], ids[1]);
        assert_eq!(out["accounts"][0]["isDefault"], true);
    }
}

#[tokio::test]
async fn default_sender_without_a_setting_is_the_last_send_within_the_grant() {
    let f = fx();
    let other = f.add_account();
    let third = f.add_account();
    for (account, at) in [
        (&f.account, "2026-01-01T00:00:00.000Z"),
        (&other, "2026-01-02T00:00:00.000Z"),
    ] {
        f.db.execute(
            "INSERT INTO outbox(id, account_id, client_mutation_id, queue_canonical, message_id,
             envelope, subject, recipients_preview, recipient_count, state, not_before,
             first_queued_at, created_at, updated_at, accepted_at)
             VALUES (?1, ?2, ?3, '{}', '<x@example.com>', '{}', 's', '[\"ann@example.com\"]', 1,
                     'accepted', ?4, ?4, ?4, ?4, ?4)",
            params![
                Uuid::new_v4().to_string(),
                account,
                Uuid::new_v4().to_string(),
                at
            ],
        )
        .unwrap();
    }
    for ctx in both() {
        for (scope, expected) in [
            (AccountScope::All, &other),
            (
                AccountScope::Only(vec![f.account.clone(), other.clone()]),
                &other,
            ),
            // The latest sender is outside the grant: the latest one inside it.
            (
                AccountScope::Only(vec![third.clone(), f.account.clone()]),
                &f.account,
            ),
            // Nobody inside the grant has sent: the first account in it.
            (AccountScope::Only(vec![third.clone()]), &third),
        ] {
            let mut scoped = ctx.clone();
            scoped.grant.accounts = scope;
            let listed = f.call(&scoped, "accounts_list", json!({})).unwrap();
            let default = listed["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|account| account["isDefault"] == true)
                .unwrap()["id"]
                .clone();
            assert_eq!(default, json!(expected));
            let draft = f
                .call(&scoped, "draft_create", draft_input(json!({})))
                .unwrap();
            assert_eq!(draft["accountId"], json!(expected));
        }
    }
}

#[tokio::test]
async fn reported_default_matches_draft_sender_for_settings_and_scopes() {
    let f = fx();
    let other = f.add_account();
    let missing = Uuid::new_v4().to_string();
    for ctx in both() {
        for (configured, scope) in [
            (String::new(), AccountScope::All),
            (other.clone(), AccountScope::All),
            (missing.clone(), AccountScope::All),
            (f.account.clone(), AccountScope::Only(vec![other.clone()])),
            (
                missing.clone(),
                AccountScope::Only(vec![missing.clone(), other.clone(), f.account.clone()]),
            ),
        ] {
            *f.default_account.lock().unwrap() = configured;
            let mut scoped = ctx.clone();
            scoped.grant.accounts = scope;
            let listed = f.call(&scoped, "accounts_list", json!({})).unwrap();
            let defaults: Vec<_> = listed["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|account| account["isDefault"] == true)
                .collect();
            assert_eq!(defaults.len(), 1);
            let draft = f
                .call(&scoped, "draft_create", draft_input(json!({})))
                .unwrap();
            assert_eq!(draft["accountId"], defaults[0]["id"]);
            assert_eq!(draft["senderEmailAddress"], defaults[0]["emailAddress"]);
            assert!(draft["senderEmailAddress"].as_str().unwrap().contains('@'));
            let read = f
                .call(&scoped, "draft_read", json!({"draftId": draft["draftId"]}))
                .unwrap();
            assert_eq!(read["senderEmailAddress"], draft["senderEmailAddress"]);
            let drafts = f.call(&scoped, "draft_list", json!({})).unwrap();
            let item = drafts["drafts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == draft["draftId"])
                .unwrap();
            assert_eq!(item["senderEmailAddress"], draft["senderEmailAddress"]);
        }
        let mut empty = ctx.clone();
        empty.grant.accounts = AccountScope::Only(vec![missing.clone()]);
        assert_eq!(
            f.call(&empty, "accounts_list", json!({})).unwrap()["accounts"],
            json!([])
        );
        assert_eq!(
            code(f.call(&empty, "draft_create", draft_input(json!({})))),
            ToolErrorCode::NotFound
        );
    }
}

#[tokio::test]
async fn search_lists_mail_with_cursor_and_filters() {
    let f = fx();
    for ctx in both() {
        let out = f.call(&ctx, "mail_search", json!({})).unwrap();
        let emails = out["emails"].as_array().unwrap();
        assert_eq!(emails.len(), 3);
        let hit = emails[0].as_object().unwrap();
        let mut keys: Vec<_> = hit.keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "accountId",
                "archived",
                "bodyCached",
                "folderId",
                "from",
                "hasAttachment",
                "id",
                "isPriority",
                "isRead",
                "isStarred",
                "localOnly",
                "pendingChanges",
                "preview",
                "receivedAt",
                "subject",
                "to"
            ]
        );
        assert_eq!(hit["bodyCached"], true);
        assert_eq!(hit["accountId"], f.account);

        let page = f.call(&ctx, "mail_search", json!({ "limit": 2 })).unwrap();
        assert_eq!(page["emails"].as_array().unwrap().len(), 2);
        let cursor = page["nextCursor"].as_str().unwrap();
        let rest = f
            .call(&ctx, "mail_search", json!({ "limit": 2, "cursor": cursor }))
            .unwrap();
        assert_eq!(rest["emails"].as_array().unwrap().len(), 1);
        assert!(rest.get("nextCursor").is_none());

        let none = f
            .call(
                &ctx,
                "mail_search",
                json!({ "receivedAfter": "2999-01-01T00:00:00Z" }),
            )
            .unwrap();
        assert!(none["emails"].as_array().unwrap().is_empty());
        let attachments = f
            .call(&ctx, "mail_search", json!({ "hasAttachment": true }))
            .unwrap();
        assert!(attachments["emails"].as_array().unwrap().is_empty());

        // Structured programmatic search fields (`from`, `to`, `subject`, `body`, `attachment`).
        let first_subject = emails[0]["subject"].as_str().unwrap().to_owned();
        let first_from = emails[0]["from"]["address"].as_str().unwrap().to_owned();
        let by_subject = f
            .call(&ctx, "mail_search", json!({ "subject": first_subject }))
            .unwrap();
        assert!(
            by_subject["emails"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["id"] == emails[0]["id"])
        );
        let by_from = f
            .call(&ctx, "mail_search", json!({ "from": first_from }))
            .unwrap();
        assert!(!by_from["emails"].as_array().unwrap().is_empty());
        if let Some(first_to) = emails[0]["to"]["addresses"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|addr| addr["address"].as_str())
        {
            let by_to = f
                .call(&ctx, "mail_search", json!({ "to": first_to }))
                .unwrap();
            assert!(!by_to["emails"].as_array().unwrap().is_empty());
        }
        let by_body = f
            .call(&ctx, "mail_search", json!({ "body": "hello world" }))
            .unwrap();
        assert_eq!(by_body["emails"].as_array().unwrap().len(), 1);
        assert_eq!(by_body["emails"][0]["id"], f.emails[0]);
        let by_attachment_miss = f
            .call(&ctx, "mail_search", json!({ "attachment": "invoice.pdf" }))
            .unwrap();
        assert!(by_attachment_miss["emails"].as_array().unwrap().is_empty());

        // Validation maps core field names back to tool input names (`from`, `subject`).
        let too_many_terms = (0..17)
            .map(|n| format!("t{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        let err_from = f
            .call(&ctx, "mail_search", json!({ "from": too_many_terms }))
            .unwrap_err();
        assert_eq!(err_from.field.as_deref(), Some("from"));
        let err_subject = f
            .call(&ctx, "mail_search", json!({ "subject": "x".repeat(257) }))
            .unwrap_err();
        assert_eq!(err_subject.field.as_deref(), Some("subject"));
    }
}

#[tokio::test]
async fn search_ignores_out_of_scope_accounts_exactly_like_unknown_ones() {
    let f = fx();
    let other = f.add_account();
    for ctx in both() {
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::Only(vec![other.clone()]), [Action::MailRead]),
        );
        let ask_in_scope_less = f.call(&scoped, "mail_search", json!({})).unwrap();
        let ask_forbidden = f
            .call(&scoped, "mail_search", json!({ "accountIds": [f.account] }))
            .unwrap();
        let ask_unknown = f
            .call(
                &scoped,
                "mail_search",
                json!({ "accountIds": [Uuid::new_v4().to_string()] }),
            )
            .unwrap();
        assert_eq!(ask_forbidden, ask_unknown);
        assert_eq!(ask_forbidden["emails"], json!([]));
        assert_eq!(ask_in_scope_less["emails"], json!([]));
        // A full grant still sees the account's mail.
        let all = f
            .call(&ctx, "mail_search", json!({ "accountIds": [f.account] }))
            .unwrap();
        assert_eq!(all["emails"].as_array().unwrap().len(), 3);
    }
}

#[tokio::test]
async fn read_email_out_of_scope_and_nonexistent_ids_are_indistinguishable() {
    let f = fx();
    let other = f.add_account();
    for ctx in both() {
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::Only(vec![other.clone()]), [Action::MailRead]),
        );
        let forbidden = f.read(&scoped, 0, json!({})).unwrap_err();
        let missing = f
            .call(
                &scoped,
                "mail_read",
                json!({ "emailId": Uuid::new_v4().to_string() }),
            )
            .unwrap_err();
        assert_eq!(forbidden, missing);
        assert_eq!(forbidden.code, ToolErrorCode::NotFound);
        assert!(f.read(&ctx, 0, json!({})).is_ok());
    }
}

#[tokio::test]
async fn unknown_fields_and_wrong_types_are_rejected() {
    let f = fx();
    let cases = [
        ("accounts_list", json!({ "extra": 1 })),
        ("mail_search", json!({ "queryy": "x" })),
        ("mail_search", json!({ "limit": "ten" })),
        (
            "mail_read",
            json!({ "emailId": f.emails[0], "role": "admin" }),
        ),
        ("mail_read", json!({})),
        (
            "draft_create",
            json!({ "to": [], "subject": "s", "bodyHtml": "b", "send": true }),
        ),
        (
            "draft_create",
            json!({ "to": [{ "address": "a@b.c", "x": 1 }], "subject": "s", "bodyHtml": "b" }),
        ),
    ];
    for ctx in both() {
        for (tool, input) in &cases {
            let error = f.call(&ctx, tool, input.clone()).unwrap_err();
            assert_eq!(error.code, ToolErrorCode::InvalidInput, "{tool} {input}");
        }
    }
}

#[tokio::test]
async fn length_and_count_limits_are_enforced() {
    let f = fx();
    let addr = |i: usize| json!({ "address": format!("u{i}@example.com") });
    for ctx in both() {
        let invalid = |tool: &str, input: Value| {
            let error = f.call(&ctx, tool, input).unwrap_err();
            assert_eq!(error.code, ToolErrorCode::InvalidInput, "{tool}");
            error.field.unwrap()
        };
        assert_eq!(
            invalid("mail_search", json!({ "query": "x".repeat(257) })),
            "query"
        );
        assert!(
            f.call(&ctx, "mail_search", json!({ "query": "字".repeat(256) }))
                .is_ok()
        );
        assert_eq!(invalid("mail_search", json!({ "limit": 0 })), "limit");
        assert_eq!(invalid("mail_search", json!({ "limit": 101 })), "limit");
        assert!(f.call(&ctx, "mail_search", json!({ "limit": 100 })).is_ok());
        assert_eq!(
            invalid("mail_search", json!({ "receivedAfter": "yesterday" })),
            "receivedAfter"
        );
        assert_eq!(
            invalid("mail_search", json!({ "accountIds": vec!["a"; 21] })),
            "accountIds"
        );
        assert_eq!(
            invalid(
                "mail_read",
                json!({ "emailId": f.emails[0], "maxChars": 0 })
            ),
            "maxChars"
        );
        assert_eq!(
            invalid(
                "mail_read",
                json!({ "emailId": f.emails[0], "maxChars": 32_001 })
            ),
            "maxChars"
        );
        assert_eq!(
            invalid("mail_read", json!({ "emailId": f.emails[0], "offset": 99 })),
            "offset"
        );
        assert_eq!(
            invalid("mail_read", json!({ "emailId": "not-an-id" })),
            "emailId"
        );
        let draft = |patch: Value| {
            let mut input = json!({ "to": [addr(0)], "subject": "s", "bodyHtml": "<p>b</p>" });
            input
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            input
        };
        assert_eq!(
            invalid("draft_create", draft(json!({ "subject": "s".repeat(999) }))),
            "subject"
        );
        assert_eq!(
            invalid(
                "draft_create",
                draft(json!({ "bodyHtml": "x".repeat(200_001) }))
            ),
            "bodyHtml"
        );
        let many: Vec<_> = (0..51).map(addr).collect();
        assert_eq!(invalid("draft_create", draft(json!({ "to": many }))), "to");
        assert_eq!(
            invalid(
                "draft_create",
                draft(json!({ "cc": (0..51).map(addr).collect::<Vec<_>>() }))
            ),
            "cc"
        );
        assert_eq!(
            invalid("draft_create", draft(json!({ "bcc": [{ "address": "" }] }))),
            "bcc"
        );
    }
    assert!(f.core.draft_list(None).unwrap().is_empty());
}

#[tokio::test]
async fn read_email_pages_by_unicode_chars_across_multibyte_boundaries() {
    let f = fx();
    let total = CJK.chars().count();
    assert!(CJK.len() > total, "fixture must be multi-byte");
    for ctx in both() {
        let mut offset = 0;
        let mut collected = String::new();
        let mut guard = 0;
        loop {
            let out = f
                .read(&ctx, 1, json!({ "offset": offset, "maxChars": 3 }))
                .unwrap();
            assert_eq!(out["totalChars"], total);
            let piece = out["text"].as_str().unwrap();
            assert!(piece.chars().count() <= 3);
            collected.push_str(piece);
            match out["nextOffset"].as_u64() {
                Some(next) => {
                    assert_eq!(next as usize, offset + piece.chars().count());
                    offset = next as usize;
                }
                None => break,
            }
            guard += 1;
            assert!(guard < 50);
        }
        assert_eq!(collected, CJK);
        // Exactly at the end: empty text, no next offset.
        let end = f.read(&ctx, 1, json!({ "offset": total })).unwrap();
        assert_eq!(end["text"], "");
        assert!(end.get("nextOffset").is_none());
        // Whole text in one call ends without a next offset.
        let whole = f.read(&ctx, 1, json!({})).unwrap();
        assert_eq!(whole["text"].as_str().unwrap().trim_end(), CJK);
        assert!(whole.get("nextOffset").is_none());
    }
}

#[tokio::test]
async fn read_email_default_and_max_chars_follow_the_policy() {
    let f = fx();
    for ctx in both() {
        let default_chars = match ctx.principal.audience() {
            Audience::Mcp => AudiencePolicy::DEFAULT.default_text_chars,
            Audience::BuiltinAgent => AudiencePolicy::BUILTIN_AGENT.default_text_chars,
        };
        let first = f.read(&ctx, 2, json!({})).unwrap();
        assert_eq!(
            first["text"].as_str().unwrap().chars().count(),
            default_chars
        );
        assert_eq!(first["nextOffset"], default_chars);
        assert_eq!(first["totalChars"], 12_000);
        let rest = f
            .read(
                &ctx,
                2,
                json!({ "offset": default_chars, "maxChars": 32_000 }),
            )
            .unwrap();
        assert_eq!(
            rest["text"].as_str().unwrap().chars().count(),
            12_000 - default_chars
        );
        assert!(rest.get("nextOffset").is_none());
        assert_eq!(
            code(f.read(&ctx, 2, json!({ "maxChars": 32_001 }))),
            ToolErrorCode::InvalidInput
        );
    }
}

#[tokio::test]
async fn read_email_returns_headers_and_attachment_shape() {
    let f = fx();
    let out = f.read(&mcp(), 0, json!({})).unwrap();
    let mut keys: Vec<_> = out.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "accountId",
            "archived",
            "attachments",
            "bodyTruncated",
            "cc",
            "folderId",
            "from",
            "id",
            "isPriority",
            "isRead",
            "isStarred",
            "localOnly",
            "pendingChanges",
            "receivedAt",
            "remoteImagesBlocked",
            "subject",
            "text",
            "textSource",
            "to",
            "totalChars"
        ]
    );
    assert_eq!(out["id"], f.emails[0]);
    assert!(out["text"].as_str().unwrap().contains("hello world"));
    assert_eq!(out["attachments"], json!([]));
}

#[tokio::test]
async fn an_uncached_body_is_body_not_cached_and_nothing_is_downloaded() {
    let f = fx();
    f.db.execute(
        "DELETE FROM message_bodies WHERE message_id = ?1",
        params![f.emails[0]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET body_state = 'missing' WHERE id = ?1",
        params![f.emails[0]],
    )
    .unwrap();
    for ctx in both() {
        assert_eq!(
            code(f.read(&ctx, 0, json!({}))),
            ToolErrorCode::BodyNotCached
        );
        let hits = f.call(&ctx, "mail_search", json!({})).unwrap();
        let missing = hits["emails"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == f.emails[0])
            .unwrap();
        assert_eq!(missing["bodyCached"], false);
    }
}

#[tokio::test]
async fn reading_does_not_mark_the_message_read() {
    let f = fx();
    f.db.execute("UPDATE messages SET is_read = 0", []).unwrap();
    for ctx in both() {
        f.read(&ctx, 0, json!({})).unwrap();
        f.call(&ctx, "mail_search", json!({})).unwrap();
    }
    let unread: i64 =
        f.db.query_row("SELECT COUNT(*) FROM messages WHERE is_read = 0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(unread, 3);
    let hits = f
        .call(&mcp(), "mail_search", json!({ "unread": true }))
        .unwrap();
    assert_eq!(hits["emails"].as_array().unwrap().len(), 3);
    assert_eq!(hits["emails"][0]["isRead"], false);
}

fn draft_input(patch: Value) -> Value {
    let mut input = json!({
        "to": [{ "name": "Ann", "address": "ann@example.com" }],
        "subject": "Hello",
        "bodyHtml": "<p>Hi</p><script>alert(1)</script>",
    });
    input
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    input
}

#[tokio::test]
async fn create_draft_records_the_origin_of_each_principal_and_never_sends() {
    let f = fx();
    let out = f
        .call(&mcp(), "draft_create", draft_input(json!({})))
        .unwrap();
    let draft = f.core.get_draft(out["draftId"].as_str().unwrap()).unwrap();
    assert_eq!(draft.origin, DraftOrigin::Mcp);
    assert_eq!(out["accountId"], f.account);
    assert_eq!(out["subject"], "Hello");
    assert!(!draft.body_html.contains("script"));

    // Issue #611: MCP draft_create / draft_read / draft_update preserve HTML tables.
    let table_out = f
        .call(
            &mcp(),
            "draft_create",
            draft_input(json!({
                "subject": "周报",
                "bodyHtml": "<table><thead><tr><th>姓名</th><th>工作内容</th></tr></thead><tbody><tr><td>张三</td><td>完成巡检</td></tr></tbody></table>",
            })),
        )
        .unwrap();
    let table_id = table_out["draftId"].as_str().unwrap();
    let read = f
        .call(&mcp(), "draft_read", json!({ "draftId": table_id }))
        .unwrap();
    assert_eq!(
        read["bodyHtml"].as_str().unwrap(),
        "<table><tbody><tr><th><p>姓名</p></th><th><p>工作内容</p></th></tr><tr><td><p>张三</p></td><td><p>完成巡检</p></td></tr></tbody></table>"
    );
    assert_eq!(
        read["bodyText"].as_str().unwrap(),
        "姓名 工作内容\n张三 完成巡检"
    );
    let updated = f
        .call(
            &mcp(),
            "draft_update",
            json!({
                "draftId": table_id,
                "expectedRevision": read["revision"],
                "bodyHtml": "<table><tr><th>姓名</th><th colspan=\"2\">进度</th></tr><tr><td>李四</td><td>已上线</td><td>正常</td></tr></table>",
            }),
        )
        .unwrap();
    assert!(updated["revision"].as_u64().unwrap() > read["revision"].as_u64().unwrap());
    let read_after = f
        .call(&mcp(), "draft_read", json!({ "draftId": table_id }))
        .unwrap();
    assert!(
        read_after["bodyHtml"]
            .as_str()
            .unwrap()
            .contains("colspan=\"2\"")
    );
    assert_eq!(
        read_after["bodyText"].as_str().unwrap(),
        "姓名 进度\n李四 已上线 正常"
    );

    let out = f
        .call(&agent(), "draft_create", draft_input(json!({})))
        .unwrap();
    let draft = f.core.get_draft(out["draftId"].as_str().unwrap()).unwrap();
    assert_eq!(draft.origin, DraftOrigin::Ai);

    assert!(f.core.list_outbox(None, true).unwrap().is_empty());
    // Same clientMutationId returns the same draft.
    let id = Uuid::new_v4().to_string();
    let a = f
        .call(
            &mcp(),
            "draft_create",
            draft_input(json!({ "clientMutationId": id })),
        )
        .unwrap();
    let b = f
        .call(
            &mcp(),
            "draft_create",
            draft_input(json!({ "clientMutationId": id })),
        )
        .unwrap();
    assert_eq!(a["draftId"], b["draftId"]);
    assert_eq!(
        code(f.call(
            &mcp(),
            "draft_create",
            draft_input(json!({ "clientMutationId": "x" }))
        )),
        ToolErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn create_draft_resolves_the_account_within_the_grant() {
    let f = fx();
    let other = f.add_account();
    for ctx in both() {
        // Host default is used when no account is given.
        *f.default_account.lock().unwrap() = other.clone();
        let out = f
            .call(&ctx, "draft_create", draft_input(json!({})))
            .unwrap();
        assert_eq!(out["accountId"], other);
        // A stale default (a removed account) falls back like the composer
        // does instead of failing with notFound.
        *f.default_account.lock().unwrap() = Uuid::new_v4().to_string();
        let out = f
            .call(&ctx, "draft_create", draft_input(json!({})))
            .unwrap();
        assert!(out["accountId"] == f.account || out["accountId"] == other);
        // An explicit account wins.
        let out = f
            .call(
                &ctx,
                "draft_create",
                draft_input(json!({ "accountId": f.account })),
            )
            .unwrap();
        assert_eq!(out["accountId"], f.account);

        let scoped = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![other.clone()]),
                [Action::DraftCreate],
            ),
        );
        let forbidden = f
            .call(
                &scoped,
                "draft_create",
                draft_input(json!({ "accountId": f.account })),
            )
            .unwrap_err();
        let missing = f
            .call(
                &scoped,
                "draft_create",
                draft_input(json!({ "accountId": Uuid::new_v4().to_string() })),
            )
            .unwrap_err();
        assert_eq!(forbidden, missing);
        assert_eq!(forbidden.code, ToolErrorCode::NotFound);

        // A default outside the grant is ignored in favour of an account in scope.
        *f.default_account.lock().unwrap() = f.account.clone();
        let out = f
            .call(&scoped, "draft_create", draft_input(json!({})))
            .unwrap();
        assert_eq!(out["accountId"], other);
    }
    assert!(f.core.list_outbox(None, true).unwrap().is_empty());
}

#[tokio::test]
async fn principals_keep_their_identity_and_need_a_send_grant() {
    assert_eq!(mcp().principal.caller(), Caller::Mcp);
    assert_eq!(agent().principal.caller(), Caller::Model);
    assert_eq!(mcp().principal.audience(), Audience::Mcp);
    assert_eq!(agent().principal.audience(), Audience::BuiltinAgent);

    let f = fx();
    let out = f
        .call(&agent(), "draft_create", draft_input(json!({})))
        .unwrap();
    let draft = f.core.get_draft(out["draftId"].as_str().unwrap()).unwrap();
    for ctx in both() {
        let scoped = with_grant(ctx, Grant::new(AccountScope::All, [Action::DraftCreate]));
        assert_eq!(
            code(f.call(
                &scoped,
                "outbox_send",
                json!({
                    "action": "send", "draftId": draft.id,
                    "expectedRevision": draft.revision,
                    "clientMutationId": Uuid::new_v4().to_string(),
                }),
            )),
            ToolErrorCode::NotPermitted
        );
    }
    assert!(f.core.list_outbox(None, true).unwrap().is_empty());
}

#[tokio::test]
async fn every_call_is_audited_without_content() {
    let f = fx();
    f.call(&mcp(), "mail_read", json!({ "emailId": f.emails[1] }))
        .unwrap();
    f.call(
        &agent(),
        "draft_create",
        draft_input(json!({ "subject": "SECRET-SUBJECT" })),
    )
    .unwrap();
    let _ = f.call(&mcp(), "nope", json!({}));
    let _ = f.call(
        &with_grant(mcp(), Grant::new(AccountScope::All, [])),
        "mail_search",
        json!({}),
    );
    let records = f.audit.0.lock().unwrap().clone();
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].principal_kind, "localMcp");
    assert_eq!(records[0].principal_id, "conn-1");
    assert_eq!(records[0].client_name.as_deref(), Some("Test Client"));
    assert_eq!(records[0].request_id, "req-mcp");
    assert_eq!(records[0].tool_id, "mail_read");
    assert_eq!(records[0].resource_ids, [f.emails[1].clone()]);
    assert_eq!(records[0].error, None);
    assert_eq!(records[1].principal_kind, "builtinAgent");
    assert!(records[1].resource_ids.contains(&f.account));
    assert_eq!(records[2].error, Some(ToolErrorCode::UnknownTool));
    assert_eq!(records[3].error, Some(ToolErrorCode::NotPermitted));
    let dump = format!("{records:?}");
    assert!(!dump.contains("SECRET-SUBJECT") && !dump.contains("hello world"));
}

#[tokio::test]
async fn app_errors_map_to_stable_safe_codes() {
    use crate::AppError;
    let map = |code| ToolError::from(AppError::new(code)).code;
    assert_eq!(map(ErrorCode::NotFound), ToolErrorCode::NotFound);
    assert_eq!(map(ErrorCode::Validation), ToolErrorCode::InvalidInput);
    assert_eq!(map(ErrorCode::BodyNotCached), ToolErrorCode::BodyNotCached);
    assert_eq!(
        map(ErrorCode::BodyFetchFailed),
        ToolErrorCode::DownloadFailed
    );
    assert_eq!(map(ErrorCode::Forbidden), ToolErrorCode::NotPermitted);
    assert_eq!(
        map(ErrorCode::StorageUnavailable),
        ToolErrorCode::Unavailable
    );
    assert_eq!(map(ErrorCode::SecretMissing), ToolErrorCode::Internal);
    let mut error = AppError::new(ErrorCode::Validation);
    error.message = "/Users/x/secret.db".into();
    error.field = Some("subject".into());
    let tool = ToolError::from(error);
    assert_eq!(tool.field.as_deref(), Some("subject"));
    assert!(!tool.message.contains("/Users"));
    let json = serde_json::to_value(ToolError::new(ToolErrorCode::BodyNotCached)).unwrap();
    assert_eq!(json["code"], "bodyNotCached");
}

/// Moves message 1 into a trash folder and message 2 into a junk folder;
/// message 0 stays in the inbox.
fn file_into_trash_and_junk(f: &Fx) {
    for (role, index) in [("trash", 1), ("junk", 2)] {
        let folder = Uuid::new_v4().to_string();
        f.db.execute(
            "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
             SELECT ?1, account_id, mailbox_source_id, ?2, NULL, ?2, delimiter, ?2, 1, attributes, 0, 0, uid_next, uid_validity, synced_at
             FROM folders WHERE role = 'inbox'",
            params![folder, role],
        )
        .unwrap();
        f.db.execute(
            "INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at)
             SELECT ?1, uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at
             FROM folder_sync_cursors WHERE folder_id = (SELECT id FROM folders WHERE role = 'inbox')",
            params![folder],
        )
        .unwrap();
        f.db.execute(
            "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
            params![folder, f.emails[index]],
        )
        .unwrap();
    }
}

#[tokio::test]
async fn mcp_move_checks_scope_and_source_before_queuing_and_reports_pending() {
    let f = fx_real(3);
    file_into_trash_and_junk(&f);
    let folders = f.call(&mcp(), "mail_folders", json!({})).unwrap();
    let folder_id = |role: &str| {
        folders["folders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|folder| folder["role"] == role)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let inbox = folder_id("inbox");
    let trash = folder_id("trash");
    let archive = folder_id("junk");
    f.db.execute(
        "UPDATE folders SET role = 'archive' WHERE id = ?1",
        [&archive],
    )
    .unwrap();
    let intent = |source: &str, target: &str| {
        json!({"emailIds": [&f.emails[0]], "accountId": f.account,
               "sourceFolderId": source, "targetFolderId": target})
    };
    let denied = with_grant(
        mcp(),
        Grant::new(AccountScope::Only(vec![]), [Action::MailMove]),
    );
    assert_eq!(
        code(f.call(&denied, "mail_move", intent(&inbox, &archive))),
        ToolErrorCode::NotFound
    );
    let read_only = with_grant(mcp(), Grant::new(AccountScope::All, [Action::MailRead]));
    assert_eq!(
        code(f.call(&read_only, "mail_move", intent(&inbox, &archive))),
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        code(f.call(&mcp(), "mail_move", intent(&trash, &archive))),
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        code(f.call(&mcp(), "mail_move", intent(&inbox, &trash))),
        ToolErrorCode::InvalidInput
    );
    f.db.execute(
        "UPDATE folders SET attributes = ?2 WHERE id = ?1",
        params![archive, r#"["\\All"]"#],
    )
    .unwrap();
    assert_eq!(
        code(f.call(&mcp(), "mail_move", intent(&inbox, &archive))),
        ToolErrorCode::InvalidInput
    );
    f.db.execute(
        "UPDATE folders SET attributes = '[]' WHERE id = ?1",
        [&archive],
    )
    .unwrap();
    let queued = f
        .call(&mcp(), "mail_move", intent(&inbox, &archive))
        .unwrap();
    assert!(queued["batchId"].is_string());
    assert!(queued["undoUntil"].is_string());
    let moved = f
        .call(&mcp(), "mail_search", json!({"folderId": archive}))
        .unwrap();
    let email = moved["emails"]
        .as_array()
        .unwrap()
        .iter()
        .find(|email| email["id"] == f.emails[0])
        .unwrap();
    assert_eq!(email["pendingChanges"], true);
    // The desktop only treats queued read/star writes as pending, so opening
    // a moved message there still marks it read.
    let detail = f.core.get_email(&f.emails[0]).unwrap().summary;
    assert!(detail.pending_move && !detail.pending_changes);
    let listed = f
        .core
        .list_emails(&crate::mail::EmailListQuery {
            folder_id: Some(archive.clone()),
            ..Default::default()
        })
        .unwrap();
    let listed = listed
        .items
        .iter()
        .find(|item| item.id == f.emails[0])
        .unwrap();
    assert!(listed.pending_move && !listed.pending_changes);
    let wire = serde_json::to_value(&detail).unwrap();
    assert_eq!(wire["pendingChanges"], false);
    assert!(wire.get("pendingMove").is_none());
    f.core
        .undo_move(queued["batchId"].as_str().unwrap())
        .unwrap();
    let restored = f
        .call(&mcp(), "mail_search", json!({"folderId": inbox}))
        .unwrap();
    let restored = &restored["emails"][0];
    assert_eq!(restored["folderId"], inbox);
    assert_eq!(restored["pendingChanges"], false);
}

#[tokio::test]
async fn mcp_trash_requires_opt_in_and_never_permanently_deletes() {
    let f = fx_real(3);
    file_into_trash_and_junk(&f);
    let trash_ctx = with_grant(mcp(), Grant::mcp_for(true));

    // Hidden and refused under default MCP grant.
    assert!(
        !f.tools
            .list_for(&mcp())
            .iter()
            .any(|t| t.id == "mail_trash")
    );
    assert_eq!(
        code(f.call(&mcp(), "mail_trash", json!({"emailIds": [&f.emails[0]]}))),
        ToolErrorCode::NotPermitted
    );
    // Visible and annotated destructive when allow_trash grant is enabled.
    let descriptor = f
        .tools
        .list_for(&trash_ctx)
        .into_iter()
        .find(|t| t.id == "mail_trash")
        .unwrap();
    assert!(descriptor.annotations.destructive && descriptor.annotations.writes_server_data);
    assert_eq!(descriptor.required_actions, [Action::MailTrash]);
    assert!(
        !f.tools
            .list_for(&with_grant(agent(), Grant::mcp_for(true)))
            .iter()
            .any(|t| t.id == "mail_trash")
    );

    // Out-of-scope account is reported as notFound.
    let empty_scope = with_grant(
        mcp(),
        Grant::new(AccountScope::Only(vec![]), [Action::MailTrash]),
    );
    assert_eq!(
        code(f.call(
            &empty_scope,
            "mail_trash",
            json!({"emailIds": [&f.emails[0]]})
        )),
        ToolErrorCode::NotFound
    );

    // Rejects unknown fields like `permanent`.
    assert_eq!(
        code(f.call(
            &trash_ctx,
            "mail_trash",
            json!({"emailIds": [&f.emails[0]], "permanent": true})
        )),
        ToolErrorCode::InvalidInput
    );

    // Messages already in Trash (f.emails[1]) are rejected atomically even if mixed with inbox mail.
    assert_eq!(
        code(f.call(
            &trash_ctx,
            "mail_trash",
            json!({"emailIds": [&f.emails[0], &f.emails[1]]})
        )),
        ToolErrorCode::InvalidInput
    );
    let queued_count_after_reject: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_deletions", [], |r| r.get(0))
            .unwrap();
    assert_eq!(queued_count_after_reject, 0);

    // Valid non-Trash messages (inbox + junk) queue non-permanent deletions into Trash.
    let queued = f
        .call(
            &trash_ctx,
            "mail_trash",
            json!({"emailIds": [&f.emails[0], &f.emails[2]]}),
        )
        .unwrap();
    assert!(queued["batchId"].is_string());
    assert!(queued["undoUntil"].is_string());
    let rows: Vec<(String, i64, Option<String>)> = {
        let mut stmt =
            f.db.prepare("SELECT message_id, permanent, target_folder_id FROM message_deletions")
                .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|(_, perm, target)| *perm == 0 && target.is_some())
    );

    // Undo restores visibility cleanly; account without a Trash folder is rejected without permanent delete.
    f.core
        .undo_delete(queued["batchId"].as_str().unwrap())
        .unwrap();
    f.db.execute(
        "UPDATE folders SET role = 'other' WHERE account_id = ?1 AND role = 'trash'",
        [&f.account],
    )
    .unwrap();
    assert_eq!(
        code(f.call(
            &trash_ctx,
            "mail_trash",
            json!({"emailIds": [&f.emails[0]]})
        )),
        ToolErrorCode::InvalidInput
    );
    let queued_without_trash: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_deletions", [], |r| r.get(0))
            .unwrap();
    assert_eq!(queued_without_trash, 0);
}

#[tokio::test]
async fn queued_move_is_pending_for_mcp_but_not_for_the_desktop() {
    let f = fx();
    f.db.execute(
        "INSERT INTO message_moves (message_id, batch_id, account_id, mailbox_source_id, folder_id,
             uid_validity, uid, target_folder_id, due_at, created_at)
         SELECT m.id, 'batch-1', m.account_id, m.mailbox_source_id, m.folder_id,
             m.uid_validity, m.uid, m.folder_id, '2999-01-01T00:00:00.000Z', '2030-01-01T00:00:00.000Z'
         FROM messages m WHERE m.id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    let read = f.read(&mcp(), 0, json!({})).unwrap();
    assert_eq!(read["pendingChanges"], true);
    let found = f.call(&mcp(), "mail_search", json!({})).unwrap();
    let hit = found["emails"]
        .as_array()
        .unwrap()
        .iter()
        .find(|email| email["id"] == f.emails[0])
        .unwrap();
    assert_eq!(hit["pendingChanges"], true);
    let detail = f.core.get_email(&f.emails[0]).unwrap().summary;
    assert!(detail.pending_move && !detail.pending_changes);
    let listed = f
        .core
        .list_emails(&crate::mail::EmailListQuery::default())
        .unwrap();
    let listed = listed
        .items
        .iter()
        .find(|item| item.id == f.emails[0])
        .unwrap();
    assert!(listed.pending_move && !listed.pending_changes);
    let wire = serde_json::to_value(&detail).unwrap();
    assert_eq!(wire["pendingChanges"], false);
    assert!(wire.get("pendingMove").is_none());
}

fn hit_ids(out: &Value) -> Vec<String> {
    let mut ids: Vec<String> = out["emails"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn search_excludes_trash_and_junk_unless_a_folder_role_is_given() {
    let f = fx();
    file_into_trash_and_junk(&f);
    let sorted = |ids: &[&String]| {
        let mut ids: Vec<String> = ids.iter().map(|id| (*id).clone()).collect();
        ids.sort();
        ids
    };
    for ctx in both() {
        let search = |input: Value| hit_ids(&f.call(&ctx, "mail_search", input).unwrap());
        assert_eq!(search(json!({})), sorted(&[&f.emails[0]]));
        assert_eq!(search(json!({ "query": "hello" })), sorted(&[&f.emails[0]]));
        assert!(search(json!({ "query": "abcdefghij" })).is_empty());
        assert_eq!(
            search(json!({ "folderRole": "trash" })),
            sorted(&[&f.emails[1]])
        );
        assert_eq!(
            search(json!({ "folderRole": "junk" })),
            sorted(&[&f.emails[2]])
        );
        assert_eq!(
            search(json!({ "folderRole": "trash", "query": "abcdefghij" })),
            Vec::<String>::new()
        );
        assert_eq!(
            search(json!({ "folderRole": "junk", "query": "abcdefghij" })),
            sorted(&[&f.emails[2]])
        );
        assert_eq!(
            search(json!({ "folderRole": "inbox" })),
            sorted(&[&f.emails[0]])
        );
        assert!(search(json!({ "folderRole": "sent" })).is_empty());
    }
}

#[tokio::test]
async fn search_rejects_unknown_folder_roles() {
    let f = fx();
    for ctx in both() {
        for role in [json!("Trash"), json!("spam"), json!(""), json!(3)] {
            assert_eq!(
                code(f.call(&ctx, "mail_search", json!({ "folderRole": role }))),
                ToolErrorCode::InvalidInput
            );
        }
    }
}

#[tokio::test]
async fn tool_schemas_are_portable_and_still_resolve() {
    fn walk(value: &Value, path: &str, refs: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if map.get("type").and_then(Value::as_str) == Some("object")
                    && !map
                        .get("additionalProperties")
                        .is_some_and(Value::is_object)
                    && !map.contains_key("patternProperties")
                {
                    assert!(
                        map.get("properties").is_some_and(Value::is_object),
                        "{path} missing properties object"
                    );
                }
                for (key, child) in map {
                    let here = format!("{path}/{key}");
                    match key.as_str() {
                        "type" => assert!(child.is_string(), "{here}: {child}"),
                        "enum" => assert!(!child.to_string().contains("null"), "{here}"),
                        "anyOf" | "oneOf" => {
                            assert!(!child.to_string().contains(r#""type":"null""#), "{here}")
                        }
                        "$ref" => refs.push(child.as_str().unwrap().to_owned()),
                        _ => {}
                    }
                    walk(child, &here, refs);
                }
            }
            Value::Array(items) => items
                .iter()
                .enumerate()
                .for_each(|(i, child)| walk(child, &format!("{path}/{i}"), refs)),
            _ => {}
        }
    }

    let f = fx();
    for audience in [Audience::Mcp, Audience::BuiltinAgent] {
        let list = f.tools.list(audience);
        for tool in &list {
            for (kind, schema) in [
                ("input", &tool.input_schema),
                ("output", &tool.output_schema),
            ] {
                let mut refs = Vec::new();
                walk(schema, &format!("{}.{kind}", tool.id), &mut refs);
                assert!(schema["$schema"].is_string(), "{} {kind}", tool.id);
                for target in refs {
                    let pointer = target.strip_prefix('#').expect("local $ref");
                    assert!(
                        schema.pointer(pointer).is_some(),
                        "{} {kind}: unresolved {target}",
                        tool.id
                    );
                }
            }
        }
        for id in [
            "accounts_list",
            "signatures_list",
            "templates_list",
            "tags_list",
        ] {
            let tool = list
                .iter()
                .find(|t| t.id == id)
                .unwrap_or_else(|| panic!("{audience:?} missing {id}"));
            assert_eq!(
                tool.input_schema["properties"],
                json!({}),
                "{audience:?} {id}"
            );
            assert_eq!(
                tool.input_schema["additionalProperties"],
                json!(false),
                "{audience:?} {id}"
            );
        }
    }
}

#[tokio::test]
async fn optional_fields_are_omittable_not_nullable() {
    let f = fx();
    let list = f.tools.list(Audience::Mcp);
    let search = list.iter().find(|t| t.id == "mail_search").unwrap();
    let props = &search.input_schema["properties"];
    assert_eq!(props["query"]["type"], "string");
    assert!(props["folderRole"].is_object());
    assert!(
        search
            .input_schema
            .get("required")
            .is_none_or(|r| r.as_array().unwrap().is_empty())
    );
    let out = &search.output_schema;
    assert_eq!(out["properties"]["nextCursor"]["type"], "string");
    assert_eq!(out["required"], json!(["emails", "coverage"]));
}

// ---- download, reply drafts, folders ----

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::sync::bodies::tests::session_for;

const RAW: &[u8] = b"From: Sender <sender@example.test>\r\nTo: me@example.test\r\n\
Subject: Remote\r\nMessage-ID: <remote@example.test>\r\n\
Content-Type: text/plain; charset=utf-8\r\n\r\nDownloaded body text\r\n";

/// Drops the stored body of message `index` of the bare `fx` core.
fn uncache_body(f: &Fx, index: usize) {
    f.db.execute(
        "DELETE FROM message_bodies WHERE message_id = ?1",
        params![f.emails[index]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET body_state = 'missing' WHERE id = ?1",
        params![f.emails[index]],
    )
    .unwrap();
}

/// Message `index` of an `fx_real` core: (uid, UIDVALIDITY), unread.
fn uncached(f: &Fx, index: usize) -> (u32, u32) {
    f.db.execute(
        "UPDATE messages SET is_read = 0 WHERE id = ?1",
        params![f.emails[index]],
    )
    .unwrap();
    f.db.query_row(
        "SELECT uid, uid_validity FROM messages WHERE id = ?1",
        params![f.emails[index]],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

/// A fake IMAP server behind the body manager's test connector. Returns the
/// number of connections it was asked for. With `respond` false the server
/// accepts the command but never answers it.
fn serve(f: &Fx, uid: u32, validity: u32, respond: bool) -> Arc<AtomicUsize> {
    let (connector, mut requests) = tokio::sync::mpsc::unbounded_channel();
    f.core.body_manager().set_test_connector(connector);
    let connections = Arc::new(AtomicUsize::new(0));
    let counter = connections.clone();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Some(reply) = requests.recv().await {
            counter.fetch_add(1, Ordering::SeqCst);
            let (session, release, task) = session_for(uid, validity, validity, RAW).await;
            // A held `release` keeps the server silent; dropping it would
            // make the server give up, which is a different failure.
            let release = if respond {
                let _ = release.send(());
                None
            } else {
                Some(release)
            };
            held.push((release, task));
            let _ = reply.send(Ok(session));
        }
    });
    connections
}

impl Fx {
    /// Calls from a thread that may block, as the hosts' `spawn_blocking` does.
    fn call_blocking(
        &self,
        ctx: &RequestContext,
        tool: &str,
        input: Value,
    ) -> Result<Value, ToolError> {
        tokio::task::block_in_place(|| self.call(ctx, tool, input))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_true_on_a_cached_body_changes_nothing_and_contacts_no_server() {
    let f = fx();
    let (uid, validity) = {
        let i = 1;
        f.db.query_row(
            "SELECT uid, uid_validity FROM messages WHERE id = ?1",
            params![f.emails[i]],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    let connections = serve(&f, uid, validity, true);
    for ctx in both() {
        let plain = f.read(&ctx, 0, json!({})).unwrap();
        let with = f.read(&ctx, 0, json!({ "download": true })).unwrap();
        assert_eq!(plain, with);
    }
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_false_or_omitted_on_an_uncached_body_stays_body_not_cached_offline() {
    let f = fx_real(1);
    let (uid, validity) = uncached(&f, 0);
    let connections = serve(&f, uid, validity, true);
    for ctx in both() {
        for patch in [json!({}), json!({ "download": false })] {
            assert_eq!(code(f.read(&ctx, 0, patch)), ToolErrorCode::BodyNotCached);
        }
    }
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_true_fetches_an_uncached_body_without_marking_it_read() {
    for ctx in both() {
        let f = fx_real(1);
        let (uid, validity) = uncached(&f, 0);
        // The fake server only answers the exact `UID FETCH n (UID BODY.PEEK[])`
        // after a read-only `EXAMINE`, so a plain BODY[] fetch would fail it.
        let connections = serve(&f, uid, validity, true);
        let out = f
            .call_blocking(
                &ctx,
                "mail_read",
                json!({ "emailId": f.emails[0], "download": true }),
            )
            .unwrap();
        assert!(
            out["text"]
                .as_str()
                .unwrap()
                .contains("Downloaded body text")
        );
        assert_eq!(connections.load(Ordering::SeqCst), 1);
        let is_read: i64 =
            f.db.query_row(
                "SELECT is_read FROM messages WHERE id = ?1",
                params![f.emails[0]],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(is_read, 0);
        // Now cached: the next plain read needs no server.
        let again = f.read(&ctx, 0, json!({})).unwrap();
        assert_eq!(again["text"], out["text"]);
        assert_eq!(connections.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_for_an_out_of_scope_or_unknown_id_makes_no_network_attempt() {
    let f = fx_real(1);
    let other = f.add_account();
    let (uid, validity) = uncached(&f, 0);
    let connections = serve(&f, uid, validity, true);
    for ctx in both() {
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::Only(vec![other.clone()]), [Action::MailRead]),
        );
        let forbidden = f
            .call_blocking(
                &scoped,
                "mail_read",
                json!({ "emailId": f.emails[0], "download": true }),
            )
            .unwrap_err();
        let missing = f
            .call_blocking(
                &scoped,
                "mail_read",
                json!({ "emailId": Uuid::new_v4().to_string(), "download": true }),
            )
            .unwrap_err();
        assert_eq!(forbidden, missing);
        assert_eq!(forbidden.code, ToolErrorCode::NotFound);
    }
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stalled_download_ends_in_download_timeout() {
    let f = fx_real(1);
    let (uid, validity) = uncached(&f, 0);
    serve(&f, uid, validity, false);
    super::mail::DOWNLOAD_TIMEOUT_OVERRIDE.with(|t| t.set(Some(Duration::from_millis(300))));
    let result = f.call_blocking(
        &mcp(),
        "mail_read",
        json!({ "emailId": f.emails[0], "download": true }),
    );
    super::mail::DOWNLOAD_TIMEOUT_OVERRIDE.with(|t| t.set(None));
    assert_eq!(code(result), ToolErrorCode::DownloadTimeout);
}

#[tokio::test]
async fn a_download_without_a_usable_runtime_is_unavailable_not_a_panic() {
    // A current-thread runtime cannot run the download while the caller
    // blocks it, so the tool refuses instead of deadlocking.
    let f = fx_real(1);
    let (uid, validity) = uncached(&f, 0);
    let connections = serve(&f, uid, validity, true);
    let result = f.read(&mcp(), 0, json!({ "download": true }));
    assert_eq!(code(result), ToolErrorCode::Unavailable);
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_download_maps_to_a_stable_code_without_server_text() {
    let f = fx_real(1);
    let (uid, validity) = uncached(&f, 0);
    let (connector, mut requests) = tokio::sync::mpsc::unbounded_channel();
    f.core.body_manager().set_test_connector(connector);
    tokio::spawn(async move {
        while let Some(reply) = requests.recv().await {
            let _ = reply.send(Err(crate::imap::ImapError::Protocol(
                "secret server text".into(),
            )));
        }
    });
    let _ = (uid, validity);
    let error = f
        .call_blocking(
            &mcp(),
            "mail_read",
            json!({ "emailId": f.emails[0], "download": true }),
        )
        .unwrap_err();
    assert_eq!(error.code, ToolErrorCode::DownloadFailed);
    assert!(!format!("{error:?}").contains("secret"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_gone_from_the_server_becomes_not_found() {
    let f = fx_real(1);
    let (uid, validity) = uncached(&f, 0);
    // The server reports another UIDVALIDITY: the stored message is stale.
    let (connector, mut requests) = tokio::sync::mpsc::unbounded_channel();
    f.core.body_manager().set_test_connector(connector);
    tokio::spawn(async move {
        while let Some(reply) = requests.recv().await {
            let (session, release, _task) = session_for(uid, validity + 1, validity, RAW).await;
            let _ = release.send(());
            let _ = reply.send(Ok(session));
        }
    });
    let error = f
        .call_blocking(
            &mcp(),
            "mail_read",
            json!({ "emailId": f.emails[0], "download": true }),
        )
        .unwrap_err();
    assert_eq!(error.code, ToolErrorCode::NotFound);
}

fn reply_input(f: &Fx, mode: &str, patch: Value) -> Value {
    let mut input = json!({ "emailId": f.emails[0], "mode": mode });
    input
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    input
}

#[tokio::test]
async fn reply_drafts_follow_the_composer_rules_for_each_mode() {
    let f = fx();
    f.db.execute(
        "UPDATE messages SET from_address = 'sender@example.test'",
        [],
    )
    .unwrap();
    for (mode, prefix) in [
        ("reply", "Re: "),
        ("replyAll", "Re: "),
        ("forward", "Fwd: "),
    ] {
        let out = f
            .call(&mcp(), "draft_reply", reply_input(&f, mode, json!({})))
            .unwrap();
        assert_eq!(out["mode"], mode);
        assert_eq!(out["accountId"], f.account);
        assert_eq!(
            out["senderEmailAddress"],
            f.core.account_email_address(&f.account).unwrap()
        );
        assert!(
            out["subject"].as_str().unwrap().starts_with(prefix),
            "{out}"
        );
        let draft = f.core.get_draft(out["draftId"].as_str().unwrap()).unwrap();
        assert_eq!(draft.origin, DraftOrigin::Mcp);
        assert_eq!(draft.subject, out["subject"]);
        if mode == "forward" {
            assert!(draft.to.is_empty());
        } else {
            assert!(!draft.to.is_empty());
        }
        assert!(!draft.body_html.is_empty());
    }
    assert!(f.core.list_outbox(None, true).unwrap().is_empty());
}

#[tokio::test]
async fn reply_draft_edit_as_new_reuses_the_original_as_a_new_mail() {
    let f = fx();
    f.db.execute(
        "UPDATE messages SET from_address = 'sender@example.test',
         to_addresses = '[{\"name\":null,\"address\":\"ann@example.com\"}]'",
        [],
    )
    .unwrap();
    let out = f
        .call(
            &mcp(),
            "draft_reply",
            reply_input(&f, "editAsNew", json!({})),
        )
        .unwrap();
    assert_eq!(out["mode"], "editAsNew");
    assert_eq!(out["accountId"], f.account);
    assert_eq!(out["subject"], "Synthetic fixture");
    let draft = f.core.get_draft(out["draftId"].as_str().unwrap()).unwrap();
    assert_eq!(draft.kind, crate::DraftKind::New);
    assert_eq!(draft.origin, DraftOrigin::Mcp);
    assert_eq!(draft.subject, "Synthetic fixture");
    assert!(draft.in_reply_to.is_none());
    assert!(draft.references.is_none());
    assert!(!draft.body_html.contains("<blockquote>"));
    assert!(draft.body_text.contains("hello world"));
    // The original's recipients are kept: it is a brand-new mail.
    assert_eq!(draft.to[0].address, "ann@example.com");
}

#[tokio::test]
async fn reply_draft_origin_follows_the_principal_and_the_text_goes_above_the_quote() {
    let f = fx();
    let quoted = f
        .call(&mcp(), "draft_reply", reply_input(&f, "reply", json!({})))
        .unwrap();
    let plain = f
        .core
        .get_draft(quoted["draftId"].as_str().unwrap())
        .unwrap();
    for (ctx, origin) in [(mcp(), DraftOrigin::Mcp), (agent(), DraftOrigin::Ai)] {
        let out = f
            .call(
                &ctx,
                "draft_reply",
                reply_input(
                    &f,
                    "reply",
                    json!({ "bodyHtml": "<p>Agent says hi</p><script>alert(1)</script>" }),
                ),
            )
            .unwrap();
        let draft = f.core.get_draft(out["draftId"].as_str().unwrap()).unwrap();
        assert_eq!(draft.origin, origin);
        assert!(!draft.body_html.contains("script"));
        assert!(draft.body_html.starts_with("<p>Agent says hi</p>"));
        assert!(draft.body_html.ends_with(&plain.body_html));
    }
    // The UI path is unchanged.
    let by_user = f
        .core
        .create_draft_from_localized(
            CreateDraftFromRequest {
                sender_address: None,
                email_id: f.emails[0].clone(),
                kind: crate::DraftKind::Reply,
                client_mutation_id: Uuid::new_v4().to_string(),
                signature: None,
                template: None,
                quoted_text: None,
            },
            crate::SupportedLocale::default(),
        )
        .unwrap();
    assert_eq!(by_user.origin, DraftOrigin::User);
}

#[tokio::test]
async fn reply_draft_errors_are_stable_and_nothing_is_created() {
    let f = fx();
    let other = f.add_account();
    let drafts = |f: &Fx| f.core.draft_list(None).map(|d| d.len()).unwrap_or(0);
    let before = drafts(&f);
    // Uncached original: no implicit download.
    uncache_body(&f, 0);
    for ctx in both() {
        assert_eq!(
            code(f.call(&ctx, "draft_reply", reply_input(&f, "reply", json!({})))),
            ToolErrorCode::BodyNotCached
        );
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![other.clone()]),
                [Action::MailRead, Action::DraftCreate],
            ),
        );
        let forbidden = f
            .call(&scoped, "draft_reply", reply_input(&f, "reply", json!({})))
            .unwrap_err();
        let missing = f
            .call(
                &scoped,
                "draft_reply",
                json!({ "emailId": Uuid::new_v4().to_string(), "mode": "reply" }),
            )
            .unwrap_err();
        assert_eq!(forbidden, missing);
        assert_eq!(forbidden.code, ToolErrorCode::NotFound);
        for actions in [vec![Action::DraftCreate], vec![Action::MailRead]] {
            let weak = with_grant(ctx.clone(), Grant::new(AccountScope::All, actions));
            assert_eq!(
                code(f.call(&weak, "draft_reply", reply_input(&f, "reply", json!({})))),
                ToolErrorCode::NotPermitted
            );
        }
        assert_eq!(
            code(f.call(&ctx, "draft_reply", reply_input(&f, "bogus", json!({})))),
            ToolErrorCode::InvalidInput
        );
    }
    assert_eq!(drafts(&f), before);
}

fn inbox_id(f: &Fx) -> String {
    f.db.query_row("SELECT id FROM folders WHERE role = 'inbox'", [], |r| {
        r.get(0)
    })
    .unwrap()
}

#[tokio::test]
async fn list_folders_without_an_account_lists_only_permitted_accounts() {
    let dir = TempDir::new().unwrap();
    let core = MailxCore::open(
        dir.path(),
        Arc::new(crate::secrets::test_support::MemorySecrets::default()),
        tokio::runtime::Handle::current(),
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let mut config = config(json!({ "kind": "direct" }));
    config["displayName"] = json!("Work");
    let request: crate::CreateAccountRequest = serde_json::from_value(
        json!({ "requestId": Uuid::new_v4().to_string(), "config": config }),
    )
    .unwrap();
    let id = core.create_account(request).unwrap().id;
    let tools = Tools::new(core, String::new);
    for ctx in both() {
        // A new account has no synced folders yet.
        let all = tools.call(&ctx, "mail_folders", json!({})).unwrap();
        assert_eq!(all["folders"], json!([]));
        let own = tools
            .call(&ctx, "mail_folders", json!({ "accountId": id }))
            .unwrap();
        assert_eq!(own["folders"], json!([]));
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![Uuid::new_v4().to_string()]),
                [Action::MailRead],
            ),
        );
        assert_eq!(
            tools.call(&scoped, "mail_folders", json!({})).unwrap()["folders"],
            json!([])
        );
        assert_eq!(
            code(tools.call(&scoped, "mail_folders", json!({ "accountId": id }))),
            ToolErrorCode::NotFound
        );
    }
}

#[tokio::test]
async fn list_folders_is_scoped_and_reports_roles() {
    let f = fx_real(3);
    file_into_trash_and_junk(&f);
    let other = Uuid::new_v4().to_string();
    for ctx in both() {
        let all = f
            .call(&ctx, "mail_folders", json!({ "accountId": f.account }))
            .unwrap();
        let folders = all["folders"].as_array().unwrap();
        let roles: Vec<_> = folders.iter().filter_map(|x| x["role"].as_str()).collect();
        for role in ["inbox", "trash", "junk"] {
            assert!(roles.contains(&role), "{roles:?}");
        }
        let one = f
            .call(&ctx, "mail_folders", json!({ "accountId": f.account }))
            .unwrap();
        assert!(
            one["folders"]
                .as_array()
                .unwrap()
                .iter()
                .all(|x| x["accountId"] == f.account)
        );
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::Only(vec![other.clone()]), [Action::MailRead]),
        );
        let forbidden = f
            .call(&scoped, "mail_folders", json!({ "accountId": f.account }))
            .unwrap_err();
        let missing = f
            .call(
                &scoped,
                "mail_folders",
                json!({ "accountId": Uuid::new_v4().to_string() }),
            )
            .unwrap_err();
        assert_eq!(forbidden, missing);
        assert_eq!(forbidden.code, ToolErrorCode::NotFound);
        let weak = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::All, [Action::AccountsRead]),
        );
        assert_eq!(
            code(f.call(&weak, "mail_folders", json!({}))),
            ToolErrorCode::NotPermitted
        );
    }
}

#[tokio::test]
async fn search_by_folder_id_includes_trash_and_validates_the_filter() {
    let f = fx();
    file_into_trash_and_junk(&f);
    let other = f.add_account();
    let folder_of = |role: &str| -> String {
        f.db.query_row(
            "SELECT id FROM folders WHERE role = ?1 AND account_id = ?2",
            params![role, f.account],
            |r| r.get(0),
        )
        .unwrap()
    };
    for ctx in both() {
        let search = |input: Value| f.call(&ctx, "mail_search", input);
        assert_eq!(
            hit_ids(&search(json!({ "folderId": folder_of("trash") })).unwrap()),
            vec![f.emails[1].clone()]
        );
        assert_eq!(
            hit_ids(&search(json!({ "folderId": inbox_id(&f) })).unwrap()),
            vec![f.emails[0].clone()]
        );
        assert_eq!(
            code(search(
                json!({ "folderId": inbox_id(&f), "folderRole": "inbox" })
            )),
            ToolErrorCode::InvalidInput
        );
        // Unknown and out-of-scope folders answer identically: no results.
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::Only(vec![other.clone()]), [Action::MailRead]),
        );
        let forbidden = f
            .call(
                &scoped,
                "mail_search",
                json!({ "folderId": folder_of("trash") }),
            )
            .unwrap();
        let unknown = f
            .call(
                &scoped,
                "mail_search",
                json!({ "folderId": Uuid::new_v4().to_string() }),
            )
            .unwrap();
        assert_eq!(forbidden, unknown);
        assert_eq!(forbidden["emails"], json!([]));
    }
}

#[tokio::test]
async fn reply_draft_text_follows_the_host_locale_read_per_call() {
    let f = fx();
    let locale = Arc::new(Mutex::new(crate::SupportedLocale::ZhCn));
    let shared = locale.clone();
    let tools =
        Tools::new(f.core.clone(), String::new).with_locale(move || *shared.lock().unwrap());
    let forward = |tools: &Tools| {
        let out = tools
            .call(&mcp(), "draft_reply", reply_input(&f, "forward", json!({})))
            .unwrap();
        f.core
            .get_draft(out["draftId"].as_str().unwrap())
            .unwrap()
            .body_html
    };
    assert!(forward(&tools).contains("转发的邮件"));
    *locale.lock().unwrap() = crate::SupportedLocale::En;
    let english = forward(&tools);
    assert!(!english.contains("转发的邮件"));
    assert!(english.contains("Forwarded message"), "{english}");
}

fn user_draft(f: &Fx, account: &str, subject: &str) -> Draft {
    f.core
        .draft_create(
            CreateDraftRequest {
                sender_address: None,
                account_id: Some(account.to_string()),
                to: vec![MailAddress {
                    name: None,
                    address: "ann@example.com".into(),
                }],
                cc: Vec::new(),
                bcc: Vec::new(),
                subject: subject.into(),
                body_html: "<p>mine</p>".into(),
                client_mutation_id: Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            account,
        )
        .unwrap()
}

fn draft_ids(out: &Value) -> Vec<String> {
    out["drafts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn list_and_read_drafts_cover_all_origins_and_respect_scope() {
    let f = fx();
    let other = f.add_account();
    let mine = user_draft(&f, &f.account, "From user");
    let by_mcp = f
        .call(&mcp(), "draft_create", draft_input(json!({})))
        .unwrap();
    let by_ai = f
        .call(&agent(), "draft_create", draft_input(json!({})))
        .unwrap();
    let elsewhere = f
        .call(
            &mcp(),
            "draft_create",
            draft_input(json!({ "accountId": other })),
        )
        .unwrap();
    for ctx in both() {
        let out = f.call(&ctx, "draft_list", json!({})).unwrap();
        let ids = draft_ids(&out);
        assert_eq!(ids.len(), 4);
        assert_eq!(out["truncated"], false);
        let origins: Vec<&str> = out["drafts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["origin"].as_str().unwrap())
            .collect();
        for expected in ["user", "mcp", "ai"] {
            assert!(origins.contains(&expected), "{origins:?}");
        }
        let item = &out["drafts"][0];
        assert!(item.get("bodyHtml").is_none());
        assert_eq!(item["locked"], false);
        assert_eq!(item["open"], false);

        let scoped = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![f.account.clone()]),
                [Action::MailRead],
            ),
        );
        let out = f.call(&scoped, "draft_list", json!({})).unwrap();
        assert_eq!(draft_ids(&out).len(), 3);
        assert!(!draft_ids(&out).contains(&elsewhere["draftId"].as_str().unwrap().to_string()));
        assert_eq!(
            code(f.call(&scoped, "draft_list", json!({ "accountId": other }))),
            ToolErrorCode::NotFound
        );
        let filtered = f
            .call(&ctx, "draft_list", json!({ "accountId": other }))
            .unwrap();
        assert_eq!(draft_ids(&filtered).len(), 1);

        for id in [
            mine.id.as_str(),
            by_mcp["draftId"].as_str().unwrap(),
            by_ai["draftId"].as_str().unwrap(),
        ] {
            let read = f
                .call(&ctx, "draft_read", json!({ "draftId": id }))
                .unwrap();
            assert_eq!(read["id"], id);
            assert!(read["bodyHtml"].as_str().unwrap().contains("<p>"));
            assert!(read["revision"].as_u64().is_some());
            assert_eq!(read["attachments"], json!([]));
        }
        let hidden = code(f.call(
            &scoped,
            "draft_read",
            json!({ "draftId": elsewhere["draftId"] }),
        ));
        let missing = code(f.call(
            &scoped,
            "draft_read",
            json!({ "draftId": Uuid::new_v4().to_string() }),
        ));
        let malformed = code(f.call(&scoped, "draft_read", json!({ "draftId": "x" })));
        assert_eq!(hidden, ToolErrorCode::NotFound);
        assert_eq!(missing, hidden);
        assert_eq!(malformed, hidden);
    }
}

#[tokio::test]
async fn update_draft_changes_only_given_fields_keeps_origin_and_sanitizes() {
    let f = fx();
    let mine = user_draft(&f, &f.account, "Original");
    for ctx in both() {
        let current = f.core.get_draft(&mine.id).unwrap();
        let out = f
            .call(
                &ctx,
                "draft_update",
                json!({
                    "draftId": mine.id,
                    "expectedRevision": current.revision,
                    "subject": "Changed",
                    "bodyHtml": "<p>new</p><script>alert(1)</script>"
                }),
            )
            .unwrap();
        let after = f.core.get_draft(&mine.id).unwrap();
        assert_eq!(out["revision"], after.revision);
        assert!(after.revision > current.revision);
        assert_eq!(out["subject"], "Changed");
        assert_eq!(after.subject, "Changed");
        assert!(after.body_html.contains("new") && !after.body_html.contains("script"));
        assert_eq!(after.to, current.to);
        assert_eq!(after.origin, DraftOrigin::User);

        let only_to = f
            .call(
                &ctx,
                "draft_update",
                json!({
                    "draftId": mine.id,
                    "expectedRevision": after.revision,
                    "to": [{ "address": "bob@example.com" }]
                }),
            )
            .unwrap();
        let last = f.core.get_draft(&mine.id).unwrap();
        assert_eq!(only_to["revision"], last.revision);
        assert_eq!(last.to[0].address, "bob@example.com");
        assert_eq!(last.subject, "Changed");
        assert_eq!(last.body_html, after.body_html);
    }
}

#[tokio::test]
async fn update_draft_rejects_stale_revisions_bad_input_and_missing_grant() {
    let f = fx();
    let other = f.add_account();
    let mine = user_draft(&f, &f.account, "Original");
    let elsewhere = user_draft(&f, &other, "Elsewhere");
    for ctx in both() {
        let current = f.core.get_draft(&mine.id).unwrap();
        let stale = code(f.call(
            &ctx,
            "draft_update",
            json!({ "draftId": mine.id, "expectedRevision": current.revision + 7, "subject": "x" }),
        ));
        assert_eq!(stale, ToolErrorCode::Conflict);
        assert_eq!(f.core.get_draft(&mine.id).unwrap().subject, "Original");
        assert_eq!(
            code(f.call(
                &ctx,
                "draft_update",
                json!({ "draftId": mine.id, "subject": "x" }),
            )),
            ToolErrorCode::InvalidInput
        );
        assert_eq!(
            code(f.call(
                &ctx,
                "draft_update",
                json!({ "draftId": mine.id, "expectedRevision": current.revision, "subject": "s".repeat(999) }),
            )),
            ToolErrorCode::InvalidInput
        );
        let read_only = with_grant(
            ctx.clone(),
            Grant::new(AccountScope::All, [Action::MailRead, Action::DraftCreate]),
        );
        for (tool, input) in [
            (
                "draft_update",
                json!({ "draftId": mine.id, "expectedRevision": current.revision, "subject": "x" }),
            ),
            (
                "draft_delete",
                json!({ "draftId": mine.id, "expectedRevision": current.revision }),
            ),
        ] {
            assert_eq!(
                code(f.call(&read_only, tool, input)),
                ToolErrorCode::NotPermitted
            );
        }
        let scoped = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![f.account.clone()]),
                [Action::MailRead, Action::DraftWrite],
            ),
        );
        for tool in ["draft_update", "draft_delete"] {
            assert_eq!(
                code(f.call(
                    &scoped,
                    tool,
                    json!({ "draftId": elsewhere.id, "expectedRevision": elsewhere.revision }),
                )),
                ToolErrorCode::NotFound
            );
        }
    }
    assert!(f.core.get_draft(&elsewhere.id).is_ok());
}

#[tokio::test]
async fn locked_drafts_refuse_update_and_delete_and_show_locked() {
    let f = fx();
    let draft = user_draft(&f, &f.account, "Queued");
    f.core
        .queue_send(
            Caller::Composer,
            QueueSendRequest {
                draft_id: draft.id.clone(),
                expected_revision: draft.revision,
                client_mutation_id: Uuid::new_v4().to_string(),
                scheduled_at: None,
                watch_reply_until: None,
                openpgp: None,
            },
            30,
        )
        .unwrap();
    for ctx in both() {
        let read = f
            .call(&ctx, "draft_read", json!({ "draftId": draft.id }))
            .unwrap();
        assert_eq!(read["locked"], true);
        let list = f.call(&ctx, "draft_list", json!({})).unwrap();
        assert_eq!(list["drafts"][0]["locked"], true);
        for (tool, input) in [
            (
                "draft_update",
                json!({ "draftId": draft.id, "expectedRevision": read["revision"], "subject": "x" }),
            ),
            (
                "draft_delete",
                json!({ "draftId": draft.id, "expectedRevision": read["revision"] }),
            ),
        ] {
            assert_eq!(code(f.call(&ctx, tool, input)), ToolErrorCode::DraftLocked);
        }
    }
    assert!(f.core.get_draft(&draft.id).is_ok());
}

#[tokio::test]
async fn open_drafts_are_reported_and_refuse_update_and_delete() {
    let f = fx();
    let draft = user_draft(&f, &f.account, "Open");
    let open_id = Arc::new(Mutex::new(Some(draft.id.clone())));
    let shared = open_id.clone();
    let tools = Tools::new(f.core.clone(), String::new)
        .with_draft_open_check(move |id| shared.lock().unwrap().as_deref() == Some(id));
    for ctx in both() {
        let read = tools
            .call(&ctx, "draft_read", json!({ "draftId": draft.id }))
            .unwrap();
        assert_eq!(read["open"], true);
        let list = tools.call(&ctx, "draft_list", json!({})).unwrap();
        assert_eq!(list["drafts"][0]["open"], true);
        for (tool, input) in [
            (
                "draft_update",
                json!({ "draftId": draft.id, "expectedRevision": draft.revision, "subject": "x" }),
            ),
            (
                "draft_delete",
                json!({ "draftId": draft.id, "expectedRevision": draft.revision }),
            ),
        ] {
            let error = tools.call(&ctx, tool, input).unwrap_err();
            assert_eq!(error.code, ToolErrorCode::DraftOpen);
        }
    }
    assert_eq!(f.core.get_draft(&draft.id).unwrap().subject, "Open");
    // The check is read at call time: once the window closes, edits go through.
    *open_id.lock().unwrap() = None;
    tools
        .call(
            &agent(),
            "draft_update",
            json!({ "draftId": draft.id, "expectedRevision": draft.revision, "subject": "Closed" }),
        )
        .unwrap();
}

#[tokio::test]
async fn delete_draft_needs_the_current_revision() {
    let f = fx();
    for ctx in both() {
        let draft = user_draft(&f, &f.account, "Doomed");
        assert_eq!(
            code(f.call(
                &ctx,
                "draft_delete",
                json!({ "draftId": draft.id, "expectedRevision": draft.revision + 1 }),
            )),
            ToolErrorCode::Conflict
        );
        assert!(f.core.get_draft(&draft.id).is_ok());
        let out = f
            .call(
                &ctx,
                "draft_delete",
                json!({ "draftId": draft.id, "expectedRevision": draft.revision }),
            )
            .unwrap();
        assert_eq!(out["deleted"], true);
        assert!(f.core.get_draft(&draft.id).is_err());
        assert_eq!(
            code(f.call(
                &ctx,
                "draft_delete",
                json!({ "draftId": draft.id, "expectedRevision": draft.revision }),
            )),
            ToolErrorCode::NotFound
        );
    }
}

#[tokio::test]
async fn show_email_in_app_is_mcp_only_scoped_and_calls_the_host_hook() {
    let f = fx();
    let calls = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let sink = calls.clone();
    let tools = Tools::new(f.core.clone(), String::new).with_ui_opener(move |account, email| {
        sink.lock().unwrap().push((account.into(), email.into()));
        Ok(())
    });
    let email = f.emails[1].clone();
    let input = json!({ "emailId": email });

    assert_eq!(
        tools
            .call(&agent(), "show_in_app", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::UnknownTool
    );
    assert!(calls.lock().unwrap().is_empty());

    let other = f.add_account();
    let scoped = with_grant(
        mcp(),
        Grant::new(AccountScope::Only(vec![other]), [Action::MailRead]),
    );
    let hidden = tools
        .call(&scoped, "show_in_app", input.clone())
        .unwrap_err()
        .code;
    let missing = tools
        .call(
            &scoped,
            "show_in_app",
            json!({ "emailId": Uuid::new_v4().to_string() }),
        )
        .unwrap_err()
        .code;
    assert_eq!(hidden, ToolErrorCode::NotFound);
    assert_eq!(missing, hidden);
    assert!(calls.lock().unwrap().is_empty());

    let no_read = with_grant(mcp(), Grant::new(AccountScope::All, [Action::AccountsRead]));
    assert_eq!(
        tools
            .call(&no_read, "show_in_app", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::NotPermitted
    );

    let out = tools.call(&mcp(), "show_in_app", input.clone()).unwrap();
    assert_eq!(out, json!({ "opened": true }));
    assert_eq!(
        *calls.lock().unwrap(),
        vec![(f.account.clone(), email.clone())]
    );

    // Without a host the default hook says so.
    assert_eq!(
        f.call(&mcp(), "show_in_app", input).unwrap_err().code,
        ToolErrorCode::Unavailable
    );
}

#[tokio::test]
async fn organization_reports_each_field_without_leaking_or_modifying_out_of_scope_mail() {
    for ctx in both() {
        let f = fx();
        f.db.execute("UPDATE messages SET is_read = 0, is_flagged = 0", [])
            .unwrap();
        f.db.execute("UPDATE folders SET can_flag = 0", []).unwrap();
        let missing = Uuid::new_v4().to_string();
        let input =
            json!({ "emailIds": [f.emails[0], missing], "isRead": true, "isStarred": true });
        let denied = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![f.add_account()]),
                [Action::MailOrganize],
            ),
        );
        let hidden = f.call(&denied, "mail_flags", input.clone()).unwrap();
        for item in hidden["results"].as_array().unwrap() {
            assert_eq!(
                item["isRead"],
                json!({"status":"failed","errorCode":"notFound"})
            );
            assert_eq!(item["isStarred"], item["isRead"]);
        }
        assert!(!f.core.get_email(&f.emails[0]).unwrap().summary.is_read);
        let output = f.call(&ctx, "mail_flags", input.clone()).unwrap();
        assert_eq!(output["results"][0]["isRead"], json!({"status":"queued"}));
        assert_eq!(
            output["results"][0]["isStarred"],
            json!({"status":"localOnly"})
        );
        assert_eq!(
            output["results"][1]["isRead"],
            json!({"status":"failed","errorCode":"notFound"})
        );
        let repeat = f.call(&ctx, "mail_flags", input).unwrap();
        assert_eq!(repeat["results"][0]["isRead"]["status"], "unchanged");
        assert_eq!(repeat["results"][0]["isStarred"]["status"], "unchanged");
        let read = f.read(&ctx, 0, json!({})).unwrap();
        assert_eq!(read["isRead"], true);
        assert_eq!(read["isStarred"], true);
        assert_eq!(read["pendingChanges"], true);
        assert_eq!(read["localOnly"], false);
    }
}

#[tokio::test]
async fn organization_validates_batch_before_any_change_and_audits_all_fifty_targets() {
    let f = fx();
    f.db.execute("UPDATE messages SET is_read = 0", []).unwrap();
    for input in [
        json!({"emailIds": [], "isRead":true}),
        json!({"emailIds": [f.emails[0], f.emails[0]], "isRead":true}),
        json!({"emailIds": [f.emails[0]]}),
        json!({"emailIds": [f.emails[0]], "isRead":null}),
        json!({"emailIds": [f.emails[0]], "isRead":true, "delete":true}),
        json!({"emailIds": (0..51).map(|_| Uuid::new_v4().to_string()).collect::<Vec<_>>(), "isRead":true}),
    ] {
        assert_eq!(
            code(f.call(&mcp(), "mail_flags", input)),
            ToolErrorCode::InvalidInput
        );
    }
    assert!(!f.core.get_email(&f.emails[0]).unwrap().summary.is_read);
    let ids: Vec<_> = (0..50).map(|_| Uuid::new_v4().to_string()).collect();
    let out = f
        .call(&mcp(), "mail_flags", json!({"emailIds":ids,"isRead":true}))
        .unwrap();
    assert_eq!(out["results"].as_array().unwrap().len(), 50);
    assert!(out["results"][0].get("isStarred").is_none());
    let records = f.audit.0.lock().unwrap();
    assert_eq!(records.last().unwrap().resource_ids, ids);
}

#[tokio::test]
async fn organization_actions_are_independently_required() {
    let f = fx();
    for (tool, input) in [
        (
            "mail_flags",
            json!({"emailIds":[f.emails[0]],"isRead":true}),
        ),
        (
            "mail_archive",
            json!({"emailIds":[f.emails[0]],"archive":true}),
        ),
        (
            "mail_archive",
            json!({"emailIds":[f.emails[0]],"archive":false}),
        ),
        ("accounts_refresh_sync", json!({"accountId":f.account})),
    ] {
        let reader = with_grant(mcp(), Grant::new(AccountScope::All, [Action::MailRead]));
        assert_eq!(
            code(f.call(&reader, tool, input)),
            ToolErrorCode::NotPermitted
        );
        assert!(!f.tools.list_for(&reader).iter().any(|item| item.id == tool));
    }
    let descriptors = f.tools.list(Audience::Mcp);
    let flags = descriptors
        .iter()
        .find(|item| item.id == "mail_flags")
        .unwrap();
    assert!(
        flags.annotations.writes_server_data
            && flags.annotations.open_world
            && flags.annotations.idempotent
    );
    let archive = descriptors
        .iter()
        .find(|item| item.id == "mail_archive")
        .unwrap();
    assert!(
        !archive.annotations.writes_server_data
            && !archive.annotations.open_world
            && archive.annotations.idempotent
    );
}

#[tokio::test]
async fn archive_tools_preserve_atomic_scope_checks_and_search_restore_round_trip() {
    for ctx in both() {
        let f = fx();
        let missing = Uuid::new_v4().to_string();
        assert_eq!(
            code(f.call(
                &ctx,
                "mail_archive",
                json!({"emailIds":[f.emails[0],missing],"archive":true})
            )),
            ToolErrorCode::NotFound
        );
        assert!(!f.core.get_email(&f.emails[0]).unwrap().summary.archived);
        let denied = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![f.add_account()]),
                [Action::MailArchive],
            ),
        );
        assert_eq!(
            code(f.call(
                &denied,
                "mail_archive",
                json!({"emailIds":[f.emails[0]],"archive":true})
            )),
            ToolErrorCode::NotFound
        );
        assert!(!f.core.get_email(&f.emails[0]).unwrap().summary.archived);
        let out = f
            .call(
                &ctx,
                "mail_archive",
                json!({"emailIds":[f.emails[0]],"archive":true}),
            )
            .unwrap();
        assert_eq!(out["processedCount"], 1);
        assert_eq!(out["changedCount"], 1);
        assert!(out.get("undoToken").is_none());
        let repeat = f
            .call(
                &ctx,
                "mail_archive",
                json!({"emailIds":[f.emails[0]],"archive":true}),
            )
            .unwrap();
        assert_eq!(repeat["changedCount"], 0);
        let archived = f
            .call(&ctx, "mail_search", json!({"archive":"only"}))
            .unwrap();
        assert_eq!(archived["emails"].as_array().unwrap().len(), 1);
        assert_eq!(archived["emails"][0]["id"], f.emails[0]);
        assert_eq!(archived["emails"][0]["archived"], true);
        assert!(archived["emails"][0]["folderId"].is_string());
        assert!(archived["coverage"]["headersComplete"].is_boolean());
        assert!(archived["coverage"]["indexedBodies"].is_number());
        assert_eq!(f.read(&ctx, 0, json!({})).unwrap()["archived"], true);
        let restored = f
            .call(
                &ctx,
                "mail_archive",
                json!({"emailIds":[f.emails[0]],"archive":false}),
            )
            .unwrap();
        assert_eq!(restored["changedCount"], 1);
        assert!(!f.core.get_email(&f.emails[0]).unwrap().summary.archived);
    }
}

#[tokio::test]
async fn search_accepts_starred_and_archive_filters_and_scope_coverage_is_safe() {
    let f = fx();
    f.db.execute(
        "UPDATE messages SET is_flagged = CASE WHEN id = ?1 THEN 1 ELSE 0 END",
        [&f.emails[1]],
    )
    .unwrap();
    for ctx in both() {
        let hits = f
            .call(
                &ctx,
                "mail_search",
                json!({"starred":true,"archive":"include"}),
            )
            .unwrap();
        assert_eq!(hits["emails"].as_array().unwrap().len(), 1);
        assert_eq!(hits["emails"][0]["id"], f.emails[1]);
        assert_eq!(hits["emails"][0]["isStarred"], true);
        assert_eq!(
            code(f.call(&ctx, "mail_search", json!({"archive":true}))),
            ToolErrorCode::InvalidInput
        );
        assert_eq!(
            code(f.call(&ctx, "mail_search", json!({"archive":"invalid"}))),
            ToolErrorCode::InvalidInput
        );
        let empty = with_grant(
            ctx,
            Grant::new(AccountScope::Only(vec![]), [Action::MailRead]),
        );
        let output = f.call(&empty, "mail_search", json!({})).unwrap();
        assert_eq!(output["emails"], json!([]));
        assert_eq!(output["coverage"]["indexedBodies"], 0);
        assert!(output["coverage"].get("syncedAfter").is_none());
    }
}

#[tokio::test]
async fn show_draft_is_scoped_mcp_only_and_uses_existing_draft_hook() {
    let f = fx();
    let draft = user_draft(&f, &f.account, "Show me");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let sink = calls.clone();
    let tools = Tools::new(f.core.clone(), String::new).with_draft_opener(move |account, id| {
        sink.lock()
            .unwrap()
            .push((account.to_owned(), id.to_owned()));
        Ok(())
    });
    let input = json!({"draftId":draft.id});
    assert_eq!(
        tools
            .call(&agent(), "show_in_app", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::UnknownTool
    );
    let denied = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only(vec![f.add_account()]),
            [Action::MailRead],
        ),
    );
    assert_eq!(
        tools
            .call(&denied, "show_in_app", input.clone())
            .unwrap_err()
            .code,
        ToolErrorCode::NotFound
    );
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(
        tools.call(&mcp(), "show_in_app", input.clone()).unwrap(),
        json!({"opened":true})
    );
    assert_eq!(
        *calls.lock().unwrap(),
        vec![(f.account.clone(), draft.id.clone())]
    );
    assert_eq!(f.core.get_draft(&draft.id).unwrap(), draft);
    assert_eq!(
        code(f.call(&mcp(), "show_in_app", input)),
        ToolErrorCode::Unavailable
    );
}

#[tokio::test]
async fn refresh_sync_is_scoped_and_reports_an_idle_worker_without_claiming_completion() {
    let f = fx_real(1);
    for ctx in both() {
        let denied = with_grant(
            ctx.clone(),
            Grant::new(
                AccountScope::Only(vec![f.add_account()]),
                [Action::MailSync],
            ),
        );
        assert_eq!(
            code(f.call(
                &denied,
                "accounts_refresh_sync",
                json!({"accountId":f.account})
            )),
            ToolErrorCode::NotFound
        );
        assert_eq!(
            code(f.call(
                &ctx,
                "accounts_refresh_sync",
                json!({"accountId":Uuid::new_v4().to_string()})
            )),
            ToolErrorCode::NotFound
        );
        let output = f
            .call(
                &ctx,
                "accounts_refresh_sync",
                json!({"accountId":f.account}),
            )
            .unwrap();
        assert_eq!(output["accountId"], f.account);
        assert_eq!(output["accepted"], false);
        assert_eq!(output["syncStatus"], "unknown");
        assert_eq!(output["userActionRequired"], false);
    }
}

#[path = "enhancement_tests.rs"]
mod enhancements;

#[tokio::test]
async fn alias_smtp_configuration_is_private_to_desktop() {
    let f = fx_real(0);
    let identities = f
        .core
        .identity_save(
            serde_json::from_value(json!({
                "accountId": f.account, "address": "sales@example.invalid"
            }))
            .unwrap(),
        )
        .unwrap();
    let id = identities
        .iter()
        .find_map(|identity| identity.id.as_ref())
        .unwrap();
    let before = f.call(&mcp(), "accounts_list", json!({})).unwrap();
    let request = json!({
        "accountId": f.account, "identityId": id,
        "smtp": {"host":"private.invalid","port":465,"tls":"implicit","username":"private-login"},
        "password":{"action":"replace","value":"private-password"}
    });
    let identities = f
        .core
        .identity_save_smtp(serde_json::from_value(request.clone()).unwrap())
        .unwrap();
    let summary = serde_json::to_value(
        identities
            .iter()
            .find(|x| x.id.as_ref() == Some(id))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        summary["smtp"],
        json!({
            "host":"private.invalid","port":465,"tls":"implicit","username":"private-login",
            "passwordConfigured":true,"trust":"trusted"
        })
    );
    assert_eq!(f.call(&mcp(), "accounts_list", json!({})).unwrap(), before);
    for command in [
        "identities_save_smtp",
        "identities_remove_smtp",
        "identities_verify_smtp",
    ] {
        assert_eq!(
            code(f.call(&mcp(), command, request.clone())),
            ToolErrorCode::UnknownTool
        );
    }
}

#[tokio::test]
async fn agents_can_list_and_choose_aliases_only_within_their_grant() {
    let f = fx();
    f.core
        .identity_save_primary(
            serde_json::from_value(json!({
                "accountId": f.account, "replyTo": "reply@private.test",
                "bcc": ["primary@private.test", "archive@private.test"],
            }))
            .unwrap(),
        )
        .unwrap();
    let other = f.add_account();
    for (account, address) in [
        (&f.account, "sales@example.invalid"),
        (&other, "other-alias@example.com"),
    ] {
        f.core
            .identity_save(
                serde_json::from_value(json!({"accountId": account, "address": address})).unwrap(),
            )
            .unwrap();
    }
    for ctx in both() {
        let mut scoped = ctx.clone();
        scoped.grant.accounts = AccountScope::Only(vec![f.account.clone()]);
        let listed = f.call(&scoped, "accounts_list", json!({})).unwrap();
        let account = &listed["accounts"][0];
        assert_eq!(
            account["senderAddresses"],
            json!(["fixture@example.invalid", "sales@example.invalid"])
        );
        assert_eq!(account["defaultSenderAddress"], "fixture@example.invalid");

        // The address alone picks its account.
        let draft = f
            .call(
                &scoped,
                "draft_create",
                draft_input(json!({"senderAddress": "SALES@example.invalid"})),
            )
            .unwrap();
        assert_eq!(draft["accountId"], json!(f.account));
        assert_eq!(draft["senderEmailAddress"], "sales@example.invalid");
        let read = f
            .call(&scoped, "draft_read", json!({"draftId": draft["draftId"]}))
            .unwrap();
        assert_eq!(read["senderEmailAddress"], "sales@example.invalid");
        assert_eq!(read["autoBcc"], 0);

        // An alias of an account outside the grant looks like no alias at all.
        for patch in [
            json!({"senderAddress": "other-alias@example.com"}),
            json!({"senderAddress": "other-alias@example.com", "accountId": f.account}),
        ] {
            let error = f
                .call(&scoped, "draft_create", draft_input(patch))
                .unwrap_err();
            assert_eq!(error.code, ToolErrorCode::InvalidInput);
            assert!(error.message.contains("senderAddress"), "{}", error.message);
        }

        // Switching back to the primary address through draft_update.
        let updated = f
            .call(
                &scoped,
                "draft_update",
                json!({
                    "draftId": draft["draftId"], "expectedRevision": draft["revision"],
                    "senderAddress": "fixture@example.invalid",
                }),
            )
            .unwrap();
        let read = f
            .call(
                &scoped,
                "draft_read",
                json!({"draftId": updated["draftId"]}),
            )
            .unwrap();
        assert_eq!(read["senderEmailAddress"], "fixture@example.invalid");
        assert_eq!(read["autoBcc"], 2);
        assert_eq!(read["bcc"], json!([]));
        for output in [&listed, &read] {
            assert!(!output.to_string().contains("@private.test"));
        }
    }
}

#[tokio::test]
async fn wildcard_senders_are_resolved_within_the_grant_and_keep_auto_bcc_private() {
    let f = fx();
    let other = f.add_account();
    for (account, address) in [
        (&f.account, "*@dept.test"),
        (&other, "Sales@dept.test"),
        (&other, "*@outside.test"),
    ] {
        f.core
            .identity_save(
                serde_json::from_value(json!({
                    "accountId": account, "address": address, "bcc": ["audit@private.test"]
                }))
                .unwrap(),
            )
            .unwrap();
    }
    for mut scoped in both() {
        scoped.grant.accounts = AccountScope::Only(vec![f.account.clone()]);
        let listed = f.call(&scoped, "accounts_list", json!({})).unwrap();
        assert_eq!(listed["accounts"].as_array().unwrap().len(), 1);
        assert_eq!(
            listed["accounts"][0]["senderAddresses"],
            json!(["fixture@example.invalid", "*@dept.test"])
        );
        assert!(!listed.to_string().contains("audit@private.test"));
        let draft = f
            .call(
                &scoped,
                "draft_create",
                draft_input(json!({"senderAddress": "Sales@dept.test"})),
            )
            .unwrap();
        assert_eq!(draft["accountId"], f.account);
        assert_eq!(draft["senderEmailAddress"], "Sales@dept.test");
        let read = f
            .call(&scoped, "draft_read", json!({"draftId": draft["draftId"]}))
            .unwrap();
        assert_eq!(read["autoBcc"], 1);
        assert_eq!(read["bcc"], json!([]));
        assert!(!read.to_string().contains("audit@private.test"));
        for address in ["other@outside.test", "nobody@unknown.test", "*@dept.test"] {
            let failed = f.call(&scoped, "draft_update", json!({
                "draftId": draft["draftId"], "expectedRevision": draft["revision"], "senderAddress": address
            })).unwrap_err();
            assert_eq!(failed.code, ToolErrorCode::InvalidInput);
            assert!(failed.message.contains("senderAddress"));
        }
        let updated = f.call(&scoped, "draft_update", json!({
            "draftId": draft["draftId"], "expectedRevision": draft["revision"], "senderAddress": "support@dept.test"
        })).unwrap();
        let read = f
            .call(
                &scoped,
                "draft_read",
                json!({"draftId": updated["draftId"]}),
            )
            .unwrap();
        assert_eq!(read["senderEmailAddress"], "support@dept.test");
        assert_eq!(read["autoBcc"], 1);
    }
}

#[tokio::test]
async fn search_filters_by_priority_and_hides_blocked_senders() {
    let f = fx();
    f.db.execute(
        "UPDATE messages SET from_address = 'vip@example.test' WHERE id = ?1",
        params![f.emails[0]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET from_address = 'blocked@example.test' WHERE id = ?1",
        params![f.emails[1]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET from_address = 'other@example.test' WHERE id = ?1",
        params![f.emails[2]],
    )
    .unwrap();
    f.core
        .set_sender_rule(
            "vip@example.test",
            crate::SenderRuleState {
                is_priority: true,
                ..Default::default()
            },
        )
        .unwrap();
    f.core
        .set_sender_rule(
            "blocked@example.test",
            crate::SenderRuleState {
                is_blocked: true,
                ..Default::default()
            },
        )
        .unwrap();

    for ctx in both() {
        let all = f.call(&ctx, "mail_search", json!({})).unwrap();
        let all_ids: Vec<&str> = all["emails"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert!(!all_ids.contains(&f.emails[1].as_str()));
        assert_eq!(all_ids.len(), 2);

        let prio = f
            .call(&ctx, "mail_search", json!({ "priority": true }))
            .unwrap();
        let prio_rows = prio["emails"].as_array().unwrap();
        assert_eq!(prio_rows.len(), 1);
        assert_eq!(prio_rows[0]["id"], f.emails[0]);
        assert_eq!(prio_rows[0]["isPriority"], true);

        let read_vip = f.read(&ctx, 0, json!({})).unwrap();
        assert_eq!(read_vip["isPriority"], true);
    }
}

#[tokio::test]
async fn tags_list_mail_tags_search_read_and_account_scope() {
    let f = fx();
    let other_account = f.add_account();
    let scoped = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only([f.account.clone()].into()),
            Grant::mcp_default().actions.clone(),
        ),
    );
    let out_of_scope = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only([other_account].into()),
            Grant::mcp_default().actions.clone(),
        ),
    );

    // Initially empty tags list.
    let initial = f.call(&scoped, "tags_list", json!({})).unwrap();
    assert_eq!(initial["tags"].as_array().unwrap().len(), 0);

    // Without createMissing, unknown tag name fails with NotFound.
    let missing_err = f
        .call(
            &scoped,
            "mail_tags",
            json!({ "emailIds": [f.emails[0]], "addTags": ["财务"] }),
        )
        .unwrap_err();
    assert_eq!(missing_err.code, ToolErrorCode::NotFound);

    // Out-of-scope email is rejected with NotFound.
    let scope_err = f
        .call(
            &out_of_scope,
            "mail_tags",
            json!({ "emailIds": [f.emails[0]], "addTags": ["财务"], "createMissing": true }),
        )
        .unwrap_err();
    assert_eq!(scope_err.code, ToolErrorCode::NotFound);

    // createMissing creates the tag, applies it, and returns restore entries for undo.
    let (res, trusted) = f.tools.call_traced(
        &scoped,
        "mail_tags",
        json!({ "emailIds": [f.emails[0]], "addTags": ["财务"], "createMissing": true }),
    );
    let value = res.unwrap();
    assert_eq!(value["changedCount"], 1);
    assert_eq!(value["createdTags"].as_array().unwrap().len(), 1);
    assert_eq!(trusted.tag_restores.len(), 1);
    assert_eq!(trusted.tag_restores[0].email_id, f.emails[0]);
    assert_eq!(trusted.tag_restores[0].remove_tag_ids.len(), 1);
    let created_id = value["createdTags"][0]["id"].as_str().unwrap().to_owned();

    // mail_search filters by tag name or UUID and includes tags on hits and mail_read.
    for tag_filter in ["财务", created_id.as_str()] {
        let found = f
            .call(&scoped, "mail_search", json!({ "tag": tag_filter }))
            .unwrap();
        let hits = found["emails"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], f.emails[0]);
        assert_eq!(hits[0]["tags"][0]["name"], "财务");
    }

    let read = f.read(&scoped, 0, json!({})).unwrap();
    assert_eq!(read["tags"][0]["id"], created_id);
    assert_eq!(read["tags"][0]["name"], "财务");

    // Rejected call with createMissing must NOT leave orphan tags behind.
    let conflict_err = f
        .call(
            &scoped,
            "mail_tags",
            json!({
                "emailIds": [f.emails[0]],
                "addTags": ["OrphanCandidate"],
                "removeTags": ["OrphanCandidate"],
                "createMissing": true
            }),
        )
        .unwrap_err();
    assert_eq!(conflict_err.code, ToolErrorCode::InvalidInput);
    assert!(
        f.core
            .list_mail_tags()
            .unwrap()
            .iter()
            .all(|t| t.name != "OrphanCandidate")
    );

    // Out-of-scope tags_list must NOT expose message counts from unpermitted accounts.
    let scoped_list = f.call(&scoped, "tags_list", json!({})).unwrap();
    assert_eq!(scoped_list["tags"][0]["totalCount"], 1);
    let out_list = f.call(&out_of_scope, "tags_list", json!({})).unwrap();
    assert_eq!(out_list["tags"][0]["totalCount"], 0);
    assert_eq!(out_list["tags"][0]["unreadCount"], 0);

    // Removing tag works by name.
    let removed = f
        .call(
            &scoped,
            "mail_tags",
            json!({ "emailIds": [f.emails[0]], "removeTags": ["财务"] }),
        )
        .unwrap();
    assert_eq!(removed["changedCount"], 1);
    let after = f
        .call(&scoped, "mail_search", json!({ "tag": "财务" }))
        .unwrap();
    assert_eq!(after["emails"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn categories_list_and_mail_search_category_filter() {
    let f = fx();
    let other_account = f.add_account();
    let scoped = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only([f.account.clone()].into()),
            Grant::mcp_default().actions.clone(),
        ),
    );
    let out_of_scope = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only([other_account].into()),
            Grant::mcp_default().actions.clone(),
        ),
    );

    let custom = f
        .core
        .create_mail_category(
            &crate::mail::CreateMailCategoryRequest {
                name: "学术".into(),
                icon: crate::mail::CategoryIcon::Academic,
                color: "#7c3aed".into(),
                fold_in_focused: Some(true),
                mute_notifications: Some(false),
                auto_rule: None,
                apply_to_existing: Some(false),
            },
            crate::events::MailChangeSource::User,
        )
        .unwrap();
    f.core
        .set_emails_category(
            &crate::mail::SetEmailsCategoryRequest {
                email_ids: vec![f.emails[0].clone()],
                category: Some(custom.id.clone()),
            },
            crate::events::MailChangeSource::User,
        )
        .unwrap();

    // categories_list returns built-in + custom categories with account-scoped counts.
    let listed = f.call(&scoped, "categories_list", json!({})).unwrap();
    let cats = listed["categories"].as_array().unwrap();
    assert_eq!(cats.len(), 4);
    let custom_entry = cats
        .iter()
        .find(|entry| entry["id"] == custom.id.0)
        .unwrap();
    assert_eq!(custom_entry["name"], "学术");
    assert_eq!(custom_entry["inboxTotalCount"], 1);

    // Out-of-scope account sees 0 count for the custom category.
    let out_listed = f.call(&out_of_scope, "categories_list", json!({})).unwrap();
    let out_custom = out_listed["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == custom.id.0)
        .unwrap();
    assert_eq!(out_custom["inboxTotalCount"], 0);

    // mail_search filters by custom category id or display name.
    for filter in [custom.id.0.as_str(), "学术"] {
        let found = f
            .call(&scoped, "mail_search", json!({ "category": filter }))
            .unwrap();
        let hits = found["emails"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["id"], f.emails[0]);
    }
}

#[tokio::test]
async fn mail_folder_create_enforces_grants_and_creates_nested_local_folders() {
    let f = fx();
    let local_seed = f.core.create_local_folder("Seed", None).unwrap();
    let local_account_id = local_seed.account_id.clone();

    // Built-in agent without MailMove is denied; with MailMove it can create folders.
    let agent_read_only = with_grant(
        agent(),
        Grant {
            accounts: AccountScope::All,
            actions: [Action::MailRead].into_iter().collect(),
        },
    );
    assert_eq!(
        code(f.call(
            &agent_read_only,
            "mail_folder_create",
            json!({ "accountId": local_account_id, "name": "Nope" })
        )),
        ToolErrorCode::NotPermitted
    );
    let agent_created = f
        .call(
            &agent(),
            "mail_folder_create",
            json!({ "accountId": local_account_id, "name": "AgentFolder" }),
        )
        .unwrap();
    assert_eq!(agent_created["name"], "AgentFolder");

    // MCP without MailMove is denied.
    let read_only = with_grant(
        mcp(),
        Grant {
            accounts: AccountScope::All,
            actions: [Action::MailRead].into_iter().collect(),
        },
    );
    assert_eq!(
        code(f.call(
            &read_only,
            "mail_folder_create",
            json!({ "accountId": local_account_id, "name": "Nope" })
        )),
        ToolErrorCode::NotPermitted
    );

    // Out-of-scope account looks like notFound.
    let other_scope = with_grant(
        mcp(),
        Grant {
            accounts: AccountScope::Only(vec![f.account.clone()]),
            actions: [Action::MailRead, Action::MailMove].into_iter().collect(),
        },
    );
    assert_eq!(
        code(f.call(
            &other_scope,
            "mail_folder_create",
            json!({ "accountId": local_account_id, "name": "Hidden" })
        )),
        ToolErrorCode::NotFound
    );

    // Permitted MCP call creates nested local subfolder and mail_folders returns parentId + selectable.
    let permitted = with_grant(
        mcp(),
        Grant {
            accounts: AccountScope::Only(vec![local_account_id.clone()]),
            actions: [Action::MailRead, Action::MailMove].into_iter().collect(),
        },
    );
    let created = f
        .call(
            &permitted,
            "mail_folder_create",
            json!({
                "accountId": local_account_id,
                "name": "Invoices",
                "parentId": local_seed.id,
            }),
        )
        .unwrap();
    assert_eq!(created["name"], "Invoices");
    assert_eq!(created["parentId"], local_seed.id);
    assert_eq!(created["selectable"], true);

    let listed = f
        .call(
            &permitted,
            "mail_folders",
            json!({ "accountId": local_account_id }),
        )
        .unwrap();
    let found = listed["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == created["id"])
        .unwrap();
    assert_eq!(found["parentId"], local_seed.id);
    assert_eq!(found["selectable"], true);

    // Duplicate sibling name is rejected cleanly.
    assert_eq!(
        code(f.call(
            &permitted,
            "mail_folder_create",
            json!({
                "accountId": local_account_id,
                "name": "invoices",
                "parentId": local_seed.id,
            })
        )),
        ToolErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn draft_reply_on_local_message_respects_account_scope_without_out_of_scope_writes() {
    let f = fx();
    // Convert the original email's account into a non-sendable Local Folders container.
    f.db.execute(
        "UPDATE accounts SET protocol_kind = 'local', email_address = '' WHERE id = ?1",
        [&f.account],
    )
    .unwrap();
    // Add an out-of-scope default sendable account (`other@example.com`) and an
    // in-scope sendable account (`allowed@example.com`).
    let out_of_scope = f.add_account();
    let allowed = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO accounts(id, revision, display_name, email_address, mailbox_source_id, created_at, updated_at)
         VALUES (?1, 1, 'Allowed', 'allowed@example.com', ?2, '2031-01-01T00:00:00.000Z', '2031-01-01T00:00:00.000Z')",
        params![allowed, Uuid::new_v4().to_string()],
    )
    .unwrap();
    *f.default_account.lock().unwrap() = out_of_scope.clone();

    let actions = [Action::MailRead, Action::DraftCreate];
    // 1. Scoped to [local, allowed]: must pick `allowed` even though the host
    //    default is `out_of_scope`, and never write any draft into `out_of_scope`.
    let scoped_with_allowed = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only(vec![f.account.clone(), allowed.clone()]),
            actions,
        ),
    );
    let reply = f
        .call(
            &scoped_with_allowed,
            "draft_reply",
            reply_input(&f, "reply", json!({})),
        )
        .unwrap();
    assert_eq!(reply["accountId"], allowed);
    assert_eq!(f.core.draft_list(Some(&out_of_scope)).unwrap().len(), 0);

    // 2. Passing out-of-scope senderAddress returns InvalidInput (indistinguishable
    //    from an unknown senderAddress) without writing any draft out of scope.
    let err = f
        .call(
            &scoped_with_allowed,
            "draft_reply",
            reply_input(&f, "reply", json!({ "senderAddress": "other@example.com" })),
        )
        .unwrap_err();
    assert_eq!(err.code, ToolErrorCode::InvalidInput);
    assert_eq!(f.core.draft_list(Some(&out_of_scope)).unwrap().len(), 0);

    // 3. Scoped to [local] only (no sendable account in scope): returns NotFound
    //    without writing a draft into `out_of_scope` or `allowed`.
    let scoped_local_only = with_grant(
        mcp(),
        Grant::new(AccountScope::Only(vec![f.account.clone()]), actions),
    );
    let err = f
        .call(
            &scoped_local_only,
            "draft_reply",
            reply_input(&f, "reply", json!({})),
        )
        .unwrap_err();
    assert_eq!(err.code, ToolErrorCode::NotFound);
    assert_eq!(f.core.draft_list(Some(&out_of_scope)).unwrap().len(), 0);
}

fn add_folder_for_account(f: &Fx, account_id: &str, name: &str, role: &str) -> String {
    let folder = Uuid::new_v4().to_string();
    let source_id: String =
        f.db.query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [account_id],
            |r| r.get(0),
        )
        .unwrap();
    f.db.execute(
        "INSERT INTO folders(id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
         SELECT ?1, ?2, ?3, ?4, NULL, ?4, delimiter, ?5, 1, attributes, 0, 0, uid_next, uid_validity, synced_at
         FROM folders WHERE role = 'inbox' LIMIT 1",
        params![folder, account_id, source_id, name, role],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO folder_sync_cursors(folder_id, uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at)
         SELECT ?1, uid_validity, window_start, window_capped, backfill_done, highest_uid, updated_at
         FROM folder_sync_cursors WHERE folder_id = (SELECT id FROM folders WHERE role = 'inbox' LIMIT 1)",
        params![folder],
    )
    .unwrap();
    folder
}

#[tokio::test]
async fn rules_tools_crud_preview_run_and_two_pass_tag_creation() {
    let f = fx();
    f.db.execute(
        "UPDATE messages SET subject = 'Monthly Invoice #100', from_address = 'billing@vendor.test' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();

    // Two-pass validation: an invalid folder must NOT leave behind orphan created tags.
    let err = f
        .call(
            &mcp(),
            "rules_upsert",
            json!({
                "name": "Bad Folder Rule",
                "accountId": f.account,
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["Invoice"] }],
                "actions": {
                    "tags": ["OrphanTag"],
                    "createMissingTags": true,
                    "moveToFolderId": Uuid::new_v4().to_string()
                }
            }),
        )
        .unwrap_err();
    assert_eq!(err.code, ToolErrorCode::InvalidInput);
    assert!(
        f.core.list_mail_tags().unwrap().is_empty(),
        "failed rules_upsert must not create orphan tags"
    );

    // Dry-run preview on an unsaved draft works without mutating messages.
    let preview = f
        .call(
            &mcp(),
            "rules_preview",
            json!({
                "draft": {
                    "name": "Invoice Auto-Triage",
                    "accountId": f.account,
                    "matchMode": "all",
                    "conditions": [
                        { "field": "subject", "op": "contains", "values": ["Invoice"] }
                    ],
                    "actions": { "markRead": true }
                }
            }),
        )
        .unwrap();
    assert_eq!(preview["totalMatched"], 1);
    assert_eq!(preview["actionableCount"], 1);
    assert_eq!(preview["samples"][0]["emailId"], f.emails[0]);

    // Upsert with createMissingTags: true creates the missing tag and saves the rule.
    let created = f
        .call(
            &mcp(),
            "rules_upsert",
            json!({
                "name": "Invoice Auto-Triage",
                "accountId": f.account,
                "matchMode": "all",
                "conditions": [
                    { "field": "subject", "op": "contains", "values": ["Invoice"] }
                ],
                "actions": {
                    "tags": ["Finance"],
                    "createMissingTags": true,
                    "skipInbox": true
                }
            }),
        )
        .unwrap();
    let rule_id = created["rule"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["createdTags"].as_array().unwrap().len(), 1);
    assert_eq!(created["createdTags"][0]["name"], "Finance");
    let tag_id = created["createdTags"][0]["id"].as_str().unwrap().to_owned();

    // Updating the same rule with case-insensitive tag name reuses the existing tag.
    let updated = f
        .call(
            &mcp(),
            "rules_upsert",
            json!({
                "ruleId": rule_id,
                "name": "Invoice Auto-Triage Updated",
                "accountId": f.account,
                "matchMode": "all",
                "conditions": [
                    { "field": "subject", "op": "contains", "values": ["Invoice"] }
                ],
                "actions": {
                    "tags": ["finance"],
                    "createMissingTags": false,
                    "skipInbox": true
                }
            }),
        )
        .unwrap();
    assert_eq!(updated["rule"]["name"], "Invoice Auto-Triage Updated");
    assert_eq!(updated["rule"]["actions"]["tagIds"], json!([tag_id]));
    assert!(updated.get("createdTags").is_none());

    // rules_list returns the saved rule.
    let listed = f.call(&mcp(), "rules_list", json!({})).unwrap();
    assert_eq!(listed["rules"].as_array().unwrap().len(), 1);
    assert_eq!(listed["rules"][0]["id"], rule_id);

    // rules_run applies the rule to the matching Inbox email.
    let run_outcome = f
        .call(&mcp(), "rules_run", json!({ "ruleId": rule_id }))
        .unwrap();
    assert_eq!(run_outcome["matchedCount"], 1);
    assert_eq!(run_outcome["appliedCount"], 1);
    let after = f.core.get_email(&f.emails[0]).unwrap();
    assert!(after.summary.archived);
    assert_eq!(after.summary.tag_ids, vec![tag_id]);

    // rules_delete removes the rule.
    let deleted = f
        .call(&mcp(), "rules_delete", json!({ "ruleId": rule_id }))
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    assert!(
        f.call(&mcp(), "rules_list", json!({})).unwrap()["rules"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rules_tools_enforce_account_scope_on_list_preview_upsert_delete_and_run() {
    let f = fx();
    let other_account = f.add_account();
    let other_inbox = add_folder_for_account(&f, &other_account, "INBOX", "inbox");
    let other_source: String =
        f.db.query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&other_account],
            |r| r.get(0),
        )
        .unwrap();
    f.db.execute(
        "UPDATE messages SET subject = 'Scoped Invoice A' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET account_id = ?1, mailbox_source_id = ?2, folder_id = ?3, subject = 'Scoped Invoice B' WHERE id = ?4",
        params![other_account, other_source, other_inbox, f.emails[1]],
    )
    .unwrap();

    // Seed a rule bound to the excluded account and a global rule via unrestricted MCP.
    let excluded_rule_id = f
        .call(
            &mcp(),
            "rules_upsert",
            json!({
                "name": "Other Only Rule",
                "accountId": other_account,
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["Scoped Invoice"] }],
                "actions": { "skipInbox": true }
            }),
        )
        .unwrap()["rule"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let global_rule_id = f
        .call(
            &mcp(),
            "rules_upsert",
            json!({
                "name": "Global Invoice Rule",
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["Scoped Invoice"] }],
                "actions": { "skipInbox": true }
            }),
        )
        .unwrap()["rule"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let scoped = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec![f.account.clone()]),
            [Action::MailRead, Action::MailOrganize, Action::MailMove],
        ),
    );

    // rules_list hides excluded-account rule and keeps global rule.
    let listed = f.call(&scoped, "rules_list", json!({})).unwrap();
    let ids: Vec<&str> = listed["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![global_rule_id.as_str()]);

    // Excluded-account rule returns NotFound on preview, upsert, run, delete.
    assert_eq!(
        code(f.call(
            &scoped,
            "rules_preview",
            json!({ "ruleId": excluded_rule_id })
        )),
        ToolErrorCode::NotFound
    );
    assert_eq!(
        code(f.call(
            &scoped,
            "rules_upsert",
            json!({
                "ruleId": excluded_rule_id,
                "name": "Hijack",
                "accountId": other_account,
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["x"] }],
                "actions": { "markRead": true }
            })
        )),
        ToolErrorCode::NotFound
    );
    assert_eq!(
        code(f.call(&scoped, "rules_run", json!({ "ruleId": excluded_rule_id }))),
        ToolErrorCode::NotFound
    );
    assert_eq!(
        code(f.call(
            &scoped,
            "rules_delete",
            json!({ "ruleId": excluded_rule_id })
        )),
        ToolErrorCode::NotFound
    );

    // Global rule preview & run strictly scan/mutate only the allowed account.
    let preview = f
        .call(
            &scoped,
            "rules_preview",
            json!({ "ruleId": global_rule_id }),
        )
        .unwrap();
    assert_eq!(preview["totalMatched"], 1);
    assert_eq!(preview["samples"][0]["emailId"], f.emails[0]);

    let run = f
        .call(&scoped, "rules_run", json!({ "ruleId": global_rule_id }))
        .unwrap();
    assert_eq!(run["matchedCount"], 1);
    assert_eq!(run["appliedCount"], 1);
    assert!(f.core.get_email(&f.emails[0]).unwrap().summary.archived);
    assert!(
        !f.core.get_email(&f.emails[1]).unwrap().summary.archived,
        "excluded account message must not be touched by scoped global rule run"
    );

    // Non-BuiltinAgent (MCP) with AccountScope::Only cannot create, update, or delete global rules.
    let scoped_mcp = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only(vec![f.account.clone()]),
            [Action::MailRead, Action::MailOrganize, Action::MailMove],
        ),
    );
    assert_eq!(
        code(f.call(
            &scoped_mcp,
            "rules_upsert",
            json!({
                "name": "MCP Global Attempt",
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["x"] }],
                "actions": { "markRead": true }
            })
        )),
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        code(f.call(
            &scoped_mcp,
            "rules_upsert",
            json!({
                "ruleId": global_rule_id,
                "name": "MCP Global Rebind",
                "accountId": f.account,
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["x"] }],
                "actions": { "markRead": true }
            })
        )),
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        code(f.call(
            &scoped_mcp,
            "rules_delete",
            json!({ "ruleId": global_rule_id })
        )),
        ToolErrorCode::NotPermitted
    );

    // Empty AccountScope::Only([]) hides global rules across list, preview, run, and delete.
    let empty_scope = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec![]),
            [Action::MailRead, Action::MailOrganize],
        ),
    );
    assert!(
        f.call(&empty_scope, "rules_list", json!({})).unwrap()["rules"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        code(f.call(
            &empty_scope,
            "rules_preview",
            json!({ "ruleId": global_rule_id })
        )),
        ToolErrorCode::NotFound
    );
    assert_eq!(
        code(f.call(
            &empty_scope,
            "rules_run",
            json!({ "ruleId": global_rule_id })
        )),
        ToolErrorCode::NotFound
    );
    assert_eq!(
        code(f.call(
            &empty_scope,
            "rules_delete",
            json!({ "ruleId": global_rule_id })
        )),
        ToolErrorCode::NotFound
    );
}

#[tokio::test]
async fn rules_tools_enforce_move_and_trash_permissions() {
    let f = fx();
    let custom_folder = add_folder_for_account(&f, &f.account, "Receipts", "other");
    let _trash_folder = add_folder_for_account(&f, &f.account, "Trash", "trash");

    // 1. moveToFolderId requires Action::MailMove.
    let no_move = with_grant(
        mcp(),
        Grant::new(AccountScope::All, [Action::MailRead, Action::MailOrganize]),
    );
    assert_eq!(
        code(f.call(
            &no_move,
            "rules_upsert",
            json!({
                "name": "Move Rule",
                "accountId": f.account,
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["x"] }],
                "actions": { "moveToFolderId": custom_folder }
            })
        )),
        ToolErrorCode::NotPermitted
    );

    // 1b. Read-only rules_preview(draft) succeeds even without Action::MailMove.
    let read_only = with_grant(mcp(), Grant::new(AccountScope::All, [Action::MailRead]));
    let draft_preview = f
        .call(
            &read_only,
            "rules_preview",
            json!({
                "draft": {
                    "name": "Move Preview",
                    "accountId": f.account,
                    "matchMode": "all",
                    "conditions": [{ "field": "subject", "op": "contains", "values": ["no-match-zzz-999"] }],
                    "actions": { "moveToFolderId": custom_folder }
                }
            }),
        )
        .unwrap();
    assert_eq!(draft_preview["totalMatched"], 0);

    // 2. MCP moveToTrash requires Action::MailTrash (not in Grant::mcp_default()).
    assert_eq!(
        code(f.call(
            &mcp(),
            "rules_upsert",
            json!({
                "name": "Trash Spam",
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["Spam"] }],
                "actions": { "moveToTrash": true }
            })
        )),
        ToolErrorCode::NotPermitted
    );

    // Built-in agent IS allowed to propose moveToTrash (assistant enforces mandatory ConfirmCard).
    let created = f
        .call(
            &agent(),
            "rules_upsert",
            json!({
                "name": "Trash Spam",
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["Spam"] }],
                "actions": { "moveToTrash": true }
            }),
        )
        .unwrap();
    let trash_rule_id = created["rule"]["id"].as_str().unwrap().to_owned();

    // MCP without Action::MailTrash cannot update (even disabling moveToTrash), run, or delete a moveToTrash rule.
    assert_eq!(
        code(f.call(
            &mcp(),
            "rules_upsert",
            json!({
                "ruleId": trash_rule_id,
                "name": "Disable Trash",
                "matchMode": "all",
                "conditions": [{ "field": "subject", "op": "contains", "values": ["Spam"] }],
                "actions": { "moveToTrash": false, "markRead": true }
            })
        )),
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        code(f.call(&mcp(), "rules_run", json!({ "ruleId": trash_rule_id }))),
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        code(f.call(&mcp(), "rules_delete", json!({ "ruleId": trash_rule_id }))),
        ToolErrorCode::NotPermitted
    );

    // MCP WITH Action::MailTrash can run, update, and delete a moveToTrash rule.
    let mut trash_grant = Grant::mcp_default();
    trash_grant.actions.insert(Action::MailTrash);
    let mcp_trash = with_grant(mcp(), trash_grant);
    let run = f
        .call(&mcp_trash, "rules_run", json!({ "ruleId": trash_rule_id }))
        .unwrap();
    assert_eq!(run["matchedCount"], 0);
    let del = f
        .call(
            &mcp_trash,
            "rules_delete",
            json!({ "ruleId": trash_rule_id }),
        )
        .unwrap();
    assert_eq!(del["deleted"], true);
}

#[tokio::test]
async fn mail_snooze_validates_time_bounds_supports_undo_and_enforces_scope() {
    let f = fx();
    let email_id = f.emails[0].clone();
    let future_offset = (chrono::Utc::now() + chrono::Duration::days(3))
        .with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false);

    // Rejects missing timezone offset, past, < 60s, and > 366 days.
    for bad in [
        "2027-06-01T09:00:00".to_owned(),
        (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
        (chrono::Utc::now() + chrono::Duration::seconds(20)).to_rfc3339(),
        (chrono::Utc::now() + chrono::Duration::days(400)).to_rfc3339(),
    ] {
        assert_eq!(
            code(f.call(
                &agent(),
                "mail_snooze",
                json!({ "emailIds": [email_id], "snoozedUntil": bad }),
            )),
            ToolErrorCode::InvalidInput,
            "expected invalid input for {bad}"
        );
    }

    // AccountScope::Only rejects out-of-scope account.
    let other_scope = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec!["other-acct".into()]),
            Grant::mcp_default().actions,
        ),
    );
    assert_eq!(
        code(f.call(
            &other_scope,
            "mail_snooze",
            json!({ "emailIds": [email_id], "snoozedUntil": future_offset }),
        )),
        ToolErrorCode::NotFound
    );

    // Valid snooze normalizes to UTC and emits an undo token.
    let (out, trusted) = f.tools.call_traced(
        &agent(),
        "mail_snooze",
        json!({ "emailIds": [email_id], "snoozedUntil": future_offset }),
    );
    let out = out.unwrap();
    assert_eq!(out["processedCount"], 1);
    assert_eq!(out["changedCount"], 1);
    assert!(out["snoozedUntil"].as_str().unwrap().ends_with('Z'));
    let undo_token = trusted.snooze_undo_token.expect("snooze undo token");

    let listed = f
        .call(
            &agent(),
            "reminders_list",
            json!({ "kind": "snooze", "state": "upcoming" }),
        )
        .unwrap();
    assert_eq!(listed["upcomingCount"], 1);
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["emailId"], email_id);

    // Undo restores the message to Inbox with no snooze.
    f.core.undo_email_snooze(&undo_token).unwrap();
    let after_undo = f
        .call(&agent(), "reminders_list", json!({ "kind": "snooze" }))
        .unwrap();
    assert_eq!(after_undo["upcomingCount"], 0);
    assert!(after_undo["items"].as_array().unwrap().is_empty());

    // Snooze again, then unsnooze by omitting snoozedUntil (output also omits snoozedUntil).
    f.call(
        &agent(),
        "mail_snooze",
        json!({ "emailIds": [email_id], "snoozedUntil": future_offset }),
    )
    .unwrap();
    let unsnoozed = f
        .call(&agent(), "mail_snooze", json!({ "emailIds": [email_id] }))
        .unwrap();
    assert_eq!(unsnoozed["changedCount"], 1);
    assert!(unsnoozed.get("snoozedUntil").is_none());

    // Passing null still works at runtime and omits snoozedUntil in output.
    f.call(
        &agent(),
        "mail_snooze",
        json!({ "emailIds": [email_id], "snoozedUntil": future_offset }),
    )
    .unwrap();
    let unsnoozed_null = f
        .call(
            &agent(),
            "mail_snooze",
            json!({ "emailIds": [email_id], "snoozedUntil": null }),
        )
        .unwrap();
    assert_eq!(unsnoozed_null["changedCount"], 1);
    assert!(unsnoozed_null.get("snoozedUntil").is_none());
}

#[tokio::test]
async fn mail_watch_reply_supports_sent_and_local_sent_rejects_incoming_and_undoes() {
    let f = fx();
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_at = (chrono::Utc::now() + chrono::Duration::days(2))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    // Incoming external message cannot be watched for reply.
    f.db.execute(
        "UPDATE messages SET from_address = 'external@other.test' WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_watch_reply",
            json!({ "emailIds": [f.emails[0]], "dueAt": due_at }),
        )),
        ToolErrorCode::NotFound
    );

    // Seed a Sent folder + synced own-sent message + accepted local-sent outbox copy.
    let source_id: String =
        f.db.query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    let sent_folder = Uuid::new_v4().to_string();
    let sent_email = Uuid::new_v4().to_string();
    let outbox_id = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
         SELECT ?1, ?2, ?3, 'Sent', NULL, 'Sent', delimiter, 'sent', 1, attributes, 0, 0, uid_next, 7, synced_at
         FROM folders WHERE role = 'inbox' LIMIT 1",
        params![sent_folder, f.account, source_id],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                               message_id_header, subject, from_address, to_addresses,
                               cc_addresses, reply_to_addresses, received_at, sent_at,
                               is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
         VALUES (?1, ?2, ?3, ?4, 7, 101, 'sent-msg-1@example.test', 'Proposal',
                 'me@example.test', '[{\"name\":\"Bob\",\"address\":\"bob@example.test\"}]',
                 '[]', '[]', ?5, ?5, 1, 0, '[]', 0, 'present', ?5)",
        params![sent_email, f.account, source_id, sent_folder, now],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO outbox (id, account_id, client_mutation_id, queue_canonical, message_id,
                             envelope, subject, recipients_preview, recipient_count, state,
                             not_before, first_queued_at, created_at, updated_at, accepted_at,
                             snapshot_hash, snapshot_size)
         VALUES (?1, ?2, ?3, '{}', '<local-quote-1@example.test>', '{}', 'Local Quote',
                 '[{\"name\":\"Carol\",\"address\":\"carol@example.test\"}]', 1, 'accepted',
                 ?4, ?4, ?4, ?4, ?4, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 128)",
        params![outbox_id, f.account, Uuid::new_v4().to_string(), now],
    )
    .unwrap();
    let local_sent_id = format!("local-sent:{outbox_id}");

    // Out-of-scope account cannot watch either synced Sent or local-sent.
    let other_scope = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec!["other-acct".into()]),
            Grant::mcp_default().actions,
        ),
    );
    assert_eq!(
        code(f.call(
            &other_scope,
            "mail_watch_reply",
            json!({ "emailIds": [sent_email, local_sent_id], "dueAt": due_at }),
        )),
        ToolErrorCode::NotFound
    );

    // Watch both and undo cleanly via trusted token.
    let (out, trusted) = f.tools.call_traced(
        &agent(),
        "mail_watch_reply",
        json!({ "emailIds": [sent_email, local_sent_id], "dueAt": due_at }),
    );
    let out = out.unwrap();
    assert_eq!(out["processedCount"], 2);
    assert_eq!(out["changedCount"], 2);
    let undo_token = trusted
        .watch_reply_undo_token
        .expect("watch reply undo token");

    let listed = f
        .call(&agent(), "reminders_list", json!({ "kind": "watchReply" }))
        .unwrap();
    assert_eq!(listed["upcomingCount"], 2);
    assert_eq!(listed["items"].as_array().unwrap().len(), 2);

    f.core.undo_email_watch_reply(&undo_token).unwrap();
    let after_undo = f
        .call(&agent(), "reminders_list", json!({ "kind": "watchReply" }))
        .unwrap();
    assert_eq!(after_undo["upcomingCount"], 0);

    // Watch again, then cancel by omitting dueAt (output omits dueAt).
    f.call(
        &agent(),
        "mail_watch_reply",
        json!({ "emailIds": [sent_email], "dueAt": due_at }),
    )
    .unwrap();
    let canceled = f
        .call(
            &agent(),
            "mail_watch_reply",
            json!({ "emailIds": [sent_email] }),
        )
        .unwrap();
    assert_eq!(canceled["changedCount"], 1);
    assert!(canceled.get("dueAt").is_none());
}

#[tokio::test]
async fn reminders_list_and_dismiss_cover_due_upcoming_awaiting_reply_and_empty_scope() {
    let f = fx();
    let now_dt = chrono::Utc::now();
    let now = now_dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let recent =
        (now_dt - chrono::Duration::hours(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let past_due = (now_dt - chrono::Duration::seconds(30))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let future_due =
        (now_dt + chrono::Duration::days(2)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    let (source_id, own_email): (String, String) =
        f.db.query_row(
            "SELECT mailbox_source_id, email_address FROM accounts WHERE id = ?1",
            [&f.account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();

    // Email 0: just-expired snooze (still has snoozed_until <= now before background tick).
    let key0 = format!("i:{}", f.emails[0]);
    f.db.execute(
        "UPDATE messages SET message_id_header = NULL WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO message_snoozes (account_id, mailbox_source_id, archive_key, snoozed_at, snoozed_until, awakened_at, notified_at, reminder_dismissed)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, 0)",
        params![f.account, source_id, key0, recent, past_due],
    )
    .unwrap();

    // Email 1: passive 14-day awaiting-your-reply Inbox message (read, unreplied, direct to own email).
    let to_json = serde_json::to_string(&vec![MailAddress {
        name: None,
        address: own_email.clone(),
    }])
    .unwrap();
    f.db.execute(
        "UPDATE messages SET is_read = 1, is_replied = 0, received_at = ?1, from_address = 'client@external.test', to_addresses = ?2 WHERE id = ?3",
        params![recent, to_json, f.emails[1]],
    )
    .unwrap();

    // Seed Sent message with active watch.
    let sent_folder = Uuid::new_v4().to_string();
    let sent_email = Uuid::new_v4().to_string();
    f.db.execute(
        "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
         SELECT ?1, ?2, ?3, 'Sent', NULL, 'Sent', delimiter, 'sent', 1, attributes, 0, 0, uid_next, 7, synced_at
         FROM folders WHERE role = 'inbox' LIMIT 1",
        params![sent_folder, f.account, source_id],
    )
    .unwrap();
    f.db.execute(
        "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                               message_id_header, subject, from_address, to_addresses,
                               cc_addresses, reply_to_addresses, received_at, sent_at,
                               is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
         VALUES (?1, ?2, ?3, ?4, 7, 201, 'watched-sent@example.test', 'Waiting on contract',
                 ?5, '[{\"name\":\"Alice\",\"address\":\"alice@example.test\"}]',
                 '[]', '[]', ?6, ?6, 1, 0, '[]', 0, 'present', ?6)",
        params![
            sent_email,
            f.account,
            source_id,
            sent_folder,
            own_email,
            now
        ],
    )
    .unwrap();
    f.call(
        &agent(),
        "mail_watch_reply",
        json!({ "emailIds": [sent_email], "dueAt": future_due }),
    )
    .unwrap();

    // Empty AccountScope::Only must return empty without leaking all accounts.
    let empty_scope = with_grant(
        agent(),
        Grant::new(AccountScope::Only(vec![]), Grant::mcp_default().actions),
    );
    let empty_out = f.call(&empty_scope, "reminders_list", json!({})).unwrap();
    assert_eq!(empty_out["dueCount"], 0);
    assert_eq!(empty_out["upcomingCount"], 0);
    assert_eq!(empty_out["awaitingReplyCount"], 0);
    assert!(empty_out["items"].as_array().unwrap().is_empty());

    // Full list shows 1 due snooze, 1 upcoming watchReply, and 1 awaitingReply.
    let all = f.call(&agent(), "reminders_list", json!({})).unwrap();
    assert_eq!(all["dueCount"], 1);
    assert_eq!(all["upcomingCount"], 1);
    assert_eq!(all["awaitingReplyCount"], 1);
    let items = all["items"].as_array().unwrap();
    let snooze_rid = items.iter().find(|it| it["kind"] == "snooze").unwrap()["reminderId"]
        .as_str()
        .unwrap()
        .to_owned();
    let watch_rid = items.iter().find(|it| it["kind"] == "watchReply").unwrap()["reminderId"]
        .as_str()
        .unwrap()
        .to_owned();
    let awaiting_rid = items
        .iter()
        .find(|it| it["kind"] == "awaitingReply")
        .unwrap()["reminderId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Dismiss all three in one call and verify full undo restoration.
    let (dismissed, trusted) = f.tools.call_traced(
        &agent(),
        "reminders_dismiss",
        json!({ "reminderIds": [snooze_rid, watch_rid, awaiting_rid] }),
    );
    let dismissed = dismissed.unwrap();
    assert_eq!(dismissed["changedCount"], 3);
    let undo = trusted
        .reminders_dismiss_undo
        .expect("reminders dismiss undo");
    assert!(undo.snooze_token.is_some());
    assert!(undo.watch_reply_token.is_some());
    assert_eq!(undo.awaiting_reply_email_ids, vec![f.emails[1].clone()]);

    let after_dismiss = f.call(&agent(), "reminders_list", json!({})).unwrap();
    assert_eq!(after_dismiss["dueCount"], 0);
    assert_eq!(after_dismiss["upcomingCount"], 0);
    assert_eq!(after_dismiss["awaitingReplyCount"], 0);

    // Undo all three using existing MailxCore methods.
    f.core
        .undo_email_snooze(undo.snooze_token.as_deref().unwrap())
        .unwrap();
    f.core
        .undo_email_watch_reply(undo.watch_reply_token.as_deref().unwrap())
        .unwrap();
    f.core
        .set_email_reply_dismissed(&undo.awaiting_reply_email_ids, false)
        .unwrap();

    let after_undo = f.call(&agent(), "reminders_list", json!({})).unwrap();
    assert_eq!(after_undo["dueCount"], 1);
    assert_eq!(after_undo["upcomingCount"], 1);
    assert_eq!(after_undo["awaitingReplyCount"], 1);

    // Regression (H1): dismissing by emailIds must be idempotent on an awakened snooze
    // and must NEVER write bogus message_reply_dismissals rows for upcoming snoozes or
    // ordinary non-awaiting-reply Inbox emails.
    let dismiss_e0_first = f
        .call(
            &agent(),
            "reminders_dismiss",
            json!({ "emailIds": [f.emails[0]] }),
        )
        .unwrap();
    assert_eq!(dismiss_e0_first["changedCount"], 1);
    let dismiss_e0_second = f
        .call(
            &agent(),
            "reminders_dismiss",
            json!({ "emailIds": [f.emails[0]] }),
        )
        .unwrap();
    assert_eq!(dismiss_e0_second["changedCount"], 0);

    // Email 2: upcoming snooze (snoozed_until > now) must NOT be dismissed or corrupted.
    let upcoming_id = f.emails[2].clone();
    f.call(
        &agent(),
        "mail_snooze",
        json!({ "emailIds": [upcoming_id], "snoozedUntil": future_due }),
    )
    .unwrap();
    let dismiss_upcoming = f
        .call(
            &agent(),
            "reminders_dismiss",
            json!({ "emailIds": [upcoming_id] }),
        )
        .unwrap();
    assert_eq!(dismiss_upcoming["changedCount"], 0);

    // Unsnooze email 2, delete its snooze row, mark it unread -> ordinary non-awaiting Inbox
    // message must NOT get a bogus reply dismissal row.
    f.call(
        &agent(),
        "mail_snooze",
        json!({ "emailIds": [upcoming_id] }),
    )
    .unwrap();
    f.db.execute(
        "DELETE FROM message_snoozes WHERE archive_key = ?1",
        [format!("i:{upcoming_id}")],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET is_read = 0 WHERE id = ?1",
        [&upcoming_id],
    )
    .unwrap();
    let dismiss_unread = f
        .call(
            &agent(),
            "reminders_dismiss",
            json!({ "emailIds": [upcoming_id] }),
        )
        .unwrap();
    assert_eq!(dismiss_unread["changedCount"], 0);

    let dismissal_count: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_reply_dismissals", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        dismissal_count, 0,
        "none of awakened snooze, upcoming snooze, or unread email should write message_reply_dismissals"
    );
}

#[tokio::test]
async fn calendar_items_list_and_action_item_set_status_merge_l0_l1_l2_and_undo() {
    let dir = TempDir::new().unwrap();
    let future_ics = concat!(
        "Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n",
        "--b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee invite.\r\n",
        "--b1\r\nContent-Type: text/calendar; method=REQUEST; name=\"invite.ics\"\r\n\r\n",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n",
        "BEGIN:VEVENT\r\nUID:future-evt-1@example.test\r\nSUMMARY:Roadmap Sync\r\n",
        "DTSTART:20270615T100000Z\r\nDTEND:20270615T110000Z\r\nLOCATION:Room 4A\r\n",
        "END:VEVENT\r\nEND:VCALENDAR\r\n--b1--\r\n"
    )
    .as_bytes()
    .to_vec();
    let l1_html_eml = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        "<p>Design sync at 2027-06-20 14:00.</p>",
        "<blockquote><p>Old thread meeting on 2027-06-21 15:00.</p></blockquote>"
    )
    .as_bytes()
    .to_vec();
    let past_ics = concat!(
        "Content-Type: text/calendar; method=REQUEST; name=\"past.ics\"\r\n\r\n",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n",
        "BEGIN:VEVENT\r\nUID:past-evt-1@example.test\r\nSUMMARY:Old Retro\r\n",
        "DTSTART:20200110T100000Z\r\nDTEND:20200110T110000Z\r\n",
        "END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    .as_bytes()
    .to_vec();
    let cancelled_ics = concat!(
        "Content-Type: text/calendar; method=CANCEL; name=\"cancel.ics\"\r\n\r\n",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:CANCEL\r\n",
        "BEGIN:VEVENT\r\nUID:cancel-evt-1@example.test\r\nSUMMARY:Cancelled Standup\r\n",
        "STATUS:CANCELLED\r\n",
        "DTSTART:20270618T100000Z\r\nDTEND:20270618T110000Z\r\n",
        "END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    .as_bytes()
    .to_vec();
    let cross_tz_ics = concat!(
        "Content-Type: text/calendar; method=REQUEST; name=\"tz.ics\"\r\n\r\n",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n",
        "BEGIN:VEVENT\r\nUID:tz-evt-1@example.test\r\nSUMMARY:Late UTC Sync\r\n",
        "DTSTART:20270615T223000Z\r\nDTEND:20270615T233000Z\r\n",
        "END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    .as_bytes()
    .to_vec();
    let refs: Vec<&[u8]> = vec![
        &future_ics,
        &l1_html_eml,
        &past_ics,
        &cancelled_ics,
        &cross_tz_ics,
    ];
    let recorded_events = Arc::new(Mutex::new(Vec::<crate::MailStateChanged>::new()));
    let sink_events = Arc::clone(&recorded_events);
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        dir.path(),
        tokio::runtime::Handle::current(),
        &refs,
        Arc::new(move |event: &crate::CoreEvent| {
            if let crate::CoreEvent::MailStateChanged(changed) = event {
                sink_events.lock().unwrap().push(changed.clone());
            }
        }),
    )
    .unwrap();
    let f = fx_from(dir, core, emails);
    let recent = (chrono::Utc::now() - chrono::Duration::hours(1))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    for id in &f.emails {
        f.db.execute(
            "UPDATE messages SET received_at = ?1 WHERE id = ?2",
            params![recent, id],
        )
        .unwrap();
    }

    // Archive email 0 locally to verify includeArchived: true (default) still finds its .ics invite.
    f.core
        .change_email_archive(&[f.emails[0].clone()], true, crate::MailChangeSource::User)
        .unwrap();

    // Add a duplicate L2 event on email 0 at the same time (must be deduplicated against L0)
    // plus a distinct L2 task (must be kept).
    let l2_json = serde_json::to_string(&vec![
        crate::mail::action_items::DetectedActionItem {
            id: "ai:dup-l0".into(),
            kind: crate::mail::action_items::ActionItemKind::Event,
            source: crate::mail::action_items::ActionItemSource::Ai,
            status: crate::mail::action_items::ActionItemStatus::Pending,
            title: "Duplicate Roadmap Sync".into(),
            start_at: Some("2027-06-15T10:00:00Z".into()),
            end_at: None,
            all_day: false,
            rrule: None,
            cancelled: false,
            location: None,
            url: None,
            notes: None,
            matched_text: None,
        },
        crate::mail::action_items::DetectedActionItem {
            id: "ai:task-1".into(),
            kind: crate::mail::action_items::ActionItemKind::Task,
            source: crate::mail::action_items::ActionItemSource::Ai,
            status: crate::mail::action_items::ActionItemStatus::Pending,
            title: "Send Q3 budget".into(),
            start_at: None,
            end_at: None,
            all_day: false,
            rrule: None,
            cancelled: false,
            location: None,
            url: None,
            notes: None,
            matched_text: None,
        },
    ])
    .unwrap();
    f.db.execute(
        "INSERT INTO message_action_extractions (message_id, source_sha256, prompt_version, items_json, updated_at)
         VALUES (?1, 'hash0', 1, ?2, ?3)",
        params![f.emails[0], l2_json, recent],
    )
    .unwrap();

    // Regression (M2 & M4): seed L2 duplicate on email 4 with local +08:00 date across UTC midnight,
    // plus an all-day item on 2027-04-30 to verify startAfter with explicit +08:00 offset.
    let cross_tz_l2 = serde_json::to_string(&vec![
        crate::mail::action_items::DetectedActionItem {
            id: "ai:dup-tz".into(),
            kind: crate::mail::action_items::ActionItemKind::Event,
            source: crate::mail::action_items::ActionItemSource::Ai,
            status: crate::mail::action_items::ActionItemStatus::Pending,
            title: "Duplicate Late UTC Sync".into(),
            start_at: Some("2027-06-16T06:30:00+08:00".into()),
            end_at: None,
            all_day: false,
            rrule: None,
            cancelled: false,
            location: None,
            url: None,
            notes: None,
            matched_text: None,
        },
        crate::mail::action_items::DetectedActionItem {
            id: "ai:allday-apr30".into(),
            kind: crate::mail::action_items::ActionItemKind::Event,
            source: crate::mail::action_items::ActionItemSource::Ai,
            status: crate::mail::action_items::ActionItemStatus::Pending,
            title: "April 30 Holiday".into(),
            start_at: Some("2027-04-30".into()),
            end_at: None,
            all_day: true,
            rrule: None,
            cancelled: false,
            location: None,
            url: None,
            notes: None,
            matched_text: None,
        },
    ])
    .unwrap();
    f.db.execute(
        "INSERT INTO message_action_extractions (message_id, source_sha256, prompt_version, items_json, updated_at)
         VALUES (?1, 'hash4', 1, ?2, ?3)",
        params![f.emails[4], cross_tz_l2, recent],
    )
    .unwrap();

    // Default query: includes archived email 0 (L0 event + L2 task, dup L2 suppressed),
    // includes L1 event on email 1 (quoted 2027-06-21 ignored), excludes past email 2.
    let listed = f.call(&agent(), "calendar_items_list", json!({})).unwrap();
    let items = listed["items"].as_array().unwrap();
    let titles: Vec<&str> = items
        .iter()
        .map(|it| it["title"].as_str().unwrap())
        .collect();
    assert!(titles.contains(&"Roadmap Sync"), "{items:?}");
    assert!(titles.contains(&"Send Q3 budget"), "{items:?}");
    assert!(titles.contains(&"Late UTC Sync"), "{items:?}");
    assert!(!titles.contains(&"Duplicate Roadmap Sync"), "{items:?}");
    assert!(
        !titles.contains(&"Duplicate Late UTC Sync"),
        "UTC vs +08:00 across midnight must deduplicate: {items:?}"
    );
    assert!(!titles.contains(&"Old Retro"), "{items:?}");
    assert!(
        !titles.contains(&"Cancelled Standup"),
        "cancelled .ics must be excluded when status is pending: {items:?}"
    );
    assert!(
        items
            .iter()
            .find(|it| it["title"] == "Roadmap Sync")
            .unwrap()
            .get("cancelled")
            .is_none(),
        "non-cancelled items should omit cancelled field"
    );

    // Regression (M1): status: "all" exposes cancelled: true on cancelled .ics invites.
    let all_status = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "emailId": f.emails[3], "status": "all" }),
        )
        .unwrap();
    let cancelled_entry = all_status["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["title"] == "Cancelled Standup")
        .expect("cancelled standup returned under status=all");
    assert_eq!(cancelled_entry["cancelled"], true);

    // Regression (H2): startBefore with default includePast=false must still exclude past events.
    let before_without_past = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "startBefore": "2028-01-01" }),
        )
        .unwrap();
    assert!(
        !before_without_past["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["title"] == "Old Retro"),
        "startBefore without includePast:true must not bypass !include_past"
    );
    let before_with_past = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "startBefore": "2028-01-01", "includePast": true }),
        )
        .unwrap();
    assert!(
        before_with_past["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["title"] == "Old Retro")
    );

    // Regression (M4): startAfter with +08:00 offset preserves caller's offset date for all-day items.
    let may_only = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "startAfter": "2027-05-01T00:00:00+08:00" }),
        )
        .unwrap();
    assert!(
        !may_only["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["title"] == "April 30 Holiday"),
        "2027-04-30 all-day event must not match startAfter 2027-05-01T00:00:00+08:00"
    );
    assert!(
        items.iter().any(|it| it["emailId"] == f.emails[1]
            && it["source"] == "rule"
            && it["startAt"]
                .as_str()
                .is_some_and(|s| s.starts_with("2027-06-20"))),
        "expected L1 event on 2027-06-20: {items:?}"
    );
    assert!(
        !items.iter().any(|it| it["emailId"] == f.emails[1]
            && it["startAt"]
                .as_str()
                .is_some_and(|s| s.starts_with("2027-06-21"))),
        "quoted date inside blockquote must be ignored by L1: {items:?}"
    );

    // includeArchived: false omits archived email 0.
    let unarchived_only = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "includeArchived": false }),
        )
        .unwrap();
    assert!(
        !unarchived_only["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["emailId"] == f.emails[0])
    );

    // includePast: true surfaces email 2's past .ics event.
    let with_past = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "includePast": true }),
        )
        .unwrap();
    assert!(
        with_past["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|it| it["title"] == "Old Retro")
    );

    // AccountScope::Only isolates single-email and cross-email reads.
    let other_scope = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec!["other-acct".into()]),
            Grant::mcp_default().actions,
        ),
    );
    assert_eq!(
        code(f.call(
            &other_scope,
            "calendar_items_list",
            json!({ "emailId": f.emails[0] }),
        )),
        ToolErrorCode::NotFound
    );
    assert!(
        f.call(&other_scope, "calendar_items_list", json!({}))
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Update status of L0 + L1 items and verify trusted restores.
    let l0_item_id = items
        .iter()
        .find(|it| it["title"] == "Roadmap Sync")
        .unwrap()["itemId"]
        .as_str()
        .unwrap()
        .to_owned();
    let l1_item_id = items
        .iter()
        .find(|it| it["emailId"] == f.emails[1])
        .unwrap()["itemId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Regression (M3): non-ASCII itemId exceeding 128 UTF-8 bytes must be rejected
    // so UI undo (which checks byte length <= 128) can never fail with Validation.
    let long_cjk_item_id = "日".repeat(50); // 50 chars, 150 UTF-8 bytes
    assert_eq!(
        code(f.call(
            &agent(),
            "action_item_set_status",
            json!({
                "items": [{ "emailId": f.emails[0], "itemId": long_cjk_item_id }],
                "status": "added"
            }),
        )),
        ToolErrorCode::InvalidInput
    );

    recorded_events.lock().unwrap().clear();
    let (status_out, trusted) = f.tools.call_traced(
        &agent(),
        "action_item_set_status",
        json!({
            "items": [
                { "emailId": f.emails[0], "itemId": l0_item_id },
                { "emailId": f.emails[1], "itemId": l1_item_id }
            ],
            "status": "added"
        }),
    );
    let status_out = status_out.unwrap();
    assert_eq!(status_out["processedCount"], 2);
    assert_eq!(status_out["changedCount"], 2);
    assert_eq!(status_out["status"], "added");
    assert_eq!(trusted.action_item_restores.len(), 2);
    assert!(
        trusted
            .action_item_restores
            .iter()
            .all(|r| r.status == crate::mail::action_items::ActionItemStatus::Pending)
    );
    // Regression (Frontend M1): MailStateChanged::ActionItems is emitted so Now overview invalidates.
    assert!(
        recorded_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| ev.kind == crate::MailStateChangeKind::ActionItems && ev.changed_count == 2),
        "expected MailStateChanged::ActionItems event"
    );

    // Pending list no longer contains those two; status: "added" returns them.
    let added_list = f
        .call(
            &agent(),
            "calendar_items_list",
            json!({ "status": "added" }),
        )
        .unwrap();
    assert_eq!(added_list["items"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn builtin_agent_mail_move_uses_60s_window_and_supports_undo_and_local_moves() {
    let f = fx_real(3);
    let inbox_id: String =
        f.db.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox' LIMIT 1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    let archive_id = add_folder_for_account(&f, &f.account, "Archive", "archive");
    let before = chrono::Utc::now();

    let (out, trusted) = f.tools.call_traced(
        &agent(),
        "mail_move",
        json!({
            "accountId": f.account,
            "sourceFolderId": inbox_id,
            "targetFolderId": archive_id,
            "emailIds": [f.emails[0]],
        }),
    );
    let out = out.unwrap();
    let batch_id = out["batchId"].as_str().unwrap().to_owned();
    let undo_until = chrono::DateTime::parse_from_rfc3339(out["undoUntil"].as_str().unwrap())
        .unwrap()
        .with_timezone(&chrono::Utc);
    assert!(
        undo_until >= before + chrono::Duration::seconds(50),
        "BuiltinAgent move must use 60s queue undo window, got {undo_until}"
    );
    let move_undo = trusted.move_undo.expect("move_undo receipt");
    assert_eq!(move_undo.batch_id.as_deref(), Some(batch_id.as_str()));
    assert_eq!(
        move_undo.source_folder_id.as_deref(),
        Some(inbox_id.as_str())
    );
    assert_eq!(move_undo.email_ids, vec![f.emails[0].clone()]);

    // Undo cancels the queued server move cleanly.
    f.core.undo_move(&batch_id).unwrap();
    let restored = f.core.get_email(&f.emails[0]).unwrap();
    assert_eq!(restored.summary.folder_id, inbox_id);
    assert!(!restored.summary.pending_changes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_save_to_local_rechecks_all_positions_after_downloading() {
    let f = fx_real(2);
    let target = f.core.create_local_folder("Receipts", None).unwrap();
    let first = &f.emails[0];
    {
        let mut service = f.core.accounts().unwrap();
        let identity = service.body_identity(first).unwrap();
        let blob = service.body_blobs().put(RAW).unwrap();
        let rendered = crate::mail::render::render_stored(RAW, first, false).unwrap();
        assert!(service.body_begin(&identity).unwrap());
        assert!(service.body_commit(&identity, &blob, &rendered).unwrap());
    }
    // A concurrent move of the cached selection while the other body arrives.
    f.db.execute_batch(&format!(
        "CREATE TRIGGER change_position AFTER INSERT ON message_bodies
         WHEN NEW.message_id='{}' BEGIN
             INSERT INTO message_versions(message_id,position_version) VALUES('{}',1)
             ON CONFLICT(message_id) DO UPDATE SET position_version=position_version+1;
         END;",
        f.emails[1], first
    ))
    .unwrap();
    let (uid, validity) = uncached(&f, 1);
    let connections = serve(&f, uid, validity, true);
    let result = f.call_blocking(
        &agent(),
        "mail_save_to_local",
        json!({ "emailIds": f.emails, "targetFolderId": target.id }),
    );
    assert_eq!(connections.load(Ordering::SeqCst), 1);
    assert_eq!(code(result), ToolErrorCode::NotFound);
    let copies: i64 =
        f.db.query_row(
            "SELECT count(*) FROM messages WHERE folder_id=?1",
            [&target.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(copies, 0);
}

#[tokio::test]
async fn mail_save_to_local_and_folder_create_enforce_scope_and_preserve_originals() {
    let dir = TempDir::new().unwrap();
    let raw_eml = b"Content-Type: text/plain; charset=utf-8\r\n\r\nBackup me locally.\r\n";
    let refs: Vec<&[u8]> = vec![raw_eml];
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        dir.path(),
        tokio::runtime::Handle::current(),
        &refs,
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let f = fx_from(dir, core, emails);
    let local_folder = f.core.create_local_folder("Receipts", None).unwrap();
    let local_account_id = local_folder.account_id.clone();

    // BuiltinAgent can create a subfolder inside Local Folders when permitted.
    let sub = f
        .call(
            &agent(),
            "mail_folder_create",
            json!({
                "accountId": local_account_id,
                "name": "2027",
                "parentId": local_folder.id,
            }),
        )
        .unwrap();
    let sub_id = sub["id"].as_str().unwrap().to_owned();
    assert_eq!(sub["parentId"], local_folder.id);

    // Cross-account parentId returns NotFound without revealing foreign folder existence.
    let remote_inbox_id: String =
        f.db.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox' LIMIT 1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        code(f.call(
            &mcp(),
            "mail_folder_create",
            json!({
                "accountId": local_account_id,
                "name": "Cross",
                "parentId": remote_inbox_id,
            }),
        )),
        ToolErrorCode::NotFound
    );

    // Out-of-scope target Local Folder returns NotFound (no existence/role oracle).
    let no_local_scope = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec![f.account.clone()]),
            Grant::mcp_default().actions,
        ),
    );
    assert_eq!(
        code(f.call(
            &no_local_scope,
            "mail_save_to_local",
            json!({ "emailIds": [f.emails[0]], "targetFolderId": sub_id }),
        )),
        ToolErrorCode::NotFound
    );

    // Out-of-scope source email returns NotFound even when Local Folders is permitted.
    let local_only_scope = with_grant(
        agent(),
        Grant::new(
            AccountScope::Only(vec![local_account_id.clone()]),
            Grant::mcp_default().actions,
        ),
    );
    assert_eq!(
        code(f.call(
            &local_only_scope,
            "mail_save_to_local",
            json!({ "emailIds": [f.emails[0]], "targetFolderId": sub_id }),
        )),
        ToolErrorCode::NotFound
    );

    // Non-local target folder is rejected with InvalidInput.
    let inbox_id: String =
        f.db.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox' LIMIT 1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_save_to_local",
            json!({ "emailIds": [f.emails[0]], "targetFolderId": inbox_id }),
        )),
        ToolErrorCode::InvalidInput
    );

    // local-sent: ids are rejected.
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_save_to_local",
            json!({ "emailIds": ["local-sent:abc"], "targetFolderId": sub_id }),
        )),
        ToolErrorCode::InvalidInput
    );

    // Permitted copy succeeds, preserves the original, and returns copiedEmailIds.
    let saved = f
        .call(
            &agent(),
            "mail_save_to_local",
            json!({ "emailIds": [f.emails[0]], "targetFolderId": sub_id }),
        )
        .unwrap();
    assert_eq!(saved["copiedCount"], 1);
    assert_eq!(saved["targetFolderId"], sub_id);
    let copied_id = saved["copiedEmailIds"][0].as_str().unwrap().to_owned();
    assert_ne!(copied_id, f.emails[0]);
    let original = f.core.get_email(&f.emails[0]).unwrap();
    assert_eq!(original.summary.account_id, f.account);
    let copied = f.core.get_email(&copied_id).unwrap();
    assert_eq!(copied.summary.account_id, local_account_id);
    assert_eq!(copied.summary.folder_id, sub_id);

    // Attempting to save a message already in Local Folders fails with InvalidInput.
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_save_to_local",
            json!({ "emailIds": [copied_id], "targetFolderId": local_folder.id }),
        )),
        ToolErrorCode::InvalidInput
    );

    // Moving between two Local Folders emits reverse-move undo (batch_id = None).
    let (moved, trusted) = f.tools.call_traced(
        &agent(),
        "mail_move",
        json!({
            "accountId": local_account_id,
            "sourceFolderId": sub_id,
            "targetFolderId": local_folder.id,
            "emailIds": [copied_id],
        }),
    );
    moved.unwrap();
    let local_undo = trusted.move_undo.expect("local move undo receipt");
    assert!(local_undo.batch_id.is_none());
    assert!(local_undo.undo_until.is_none());
    assert_eq!(local_undo.source_folder_id, Some(sub_id));
    assert_eq!(local_undo.email_ids, vec![copied_id]);
}

#[tokio::test]
async fn mail_read_extracts_verified_links_ignores_spoofed_href_title_and_gates_html() {
    let dir = TempDir::new().unwrap();
    let html_mime = concat!(
        "Content-Type: text/html; charset=utf-8\r\n",
        "Reply-To: Support Team <support@example.org>\r\n\r\n",
        "<html><body>",
        "<p>See <a href=\"https://docs.example.com/guide?x=1\">User Guide</a> ",
        "and <a href=\"https://docs.example.com/guide?x=1\"></a> ",
        "and <a href=\"mailto:help@example.org\">Email Help</a> ",
        "and <a href=\"javascript:alert(1)\" title=\"https://evil.example\">Evil Click</a></p>",
        "<img src=\"https://tracker.invalid/pixel.gif\" alt=\"Track\">",
        "</body></html>"
    )
    .as_bytes()
    .to_vec();
    let refs = [html_mime.as_slice()];
    let (core, emails) = MailxCore::body_test_fixture_with_events(
        dir.path(),
        tokio::runtime::Handle::current(),
        &refs,
        Arc::new(|_: &crate::CoreEvent| {}),
    )
    .unwrap();
    let f = fx_from(dir, core, emails);
    f.db.execute(
        "UPDATE messages SET reply_to_addresses = ?1 WHERE id = ?2",
        params![
            r#"[{"name":"Support Team","address":"support@example.org"}]"#,
            f.emails[0]
        ],
    )
    .unwrap();

    // Default MCP grant: links extracted from trusted table, spoofed javascript/title ignored,
    // replyTo populated, html omitted by default, includeHtml: true denied.
    let read = f.read(&mcp(), 0, json!({})).unwrap();
    let links = read["links"].as_array().expect("links array");
    assert_eq!(links.len(), 2, "{links:?}");
    assert_eq!(links[0]["url"], "https://docs.example.com/guide?x=1");
    assert_eq!(links[0]["text"], "User Guide");
    assert_eq!(links[1]["url"], "mailto:help@example.org");
    assert!(
        !links
            .iter()
            .any(|l| l["url"].as_str().unwrap_or("").contains("evil.example")
                || l["url"].as_str().unwrap_or("").contains("javascript:")),
        "spoofed href/title must never appear in links: {links:?}"
    );
    assert!(read.get("html").is_none());
    assert_eq!(read["replyTo"][0]["address"], "support@example.org");

    assert_eq!(
        code(f.read(&mcp(), 0, json!({ "includeHtml": true }))),
        ToolErrorCode::NotPermitted
    );

    // With Action::MailReadHtml granted: includeHtml: true returns tracking-stripped HTML with
    // bound safe links and supports Unicode-char pagination.
    let mcp_html = with_grant(mcp(), Grant::mcp_with(false, true));
    let html_read = f
        .read(
            &mcp_html,
            0,
            json!({ "includeHtml": true, "maxHtmlChars": 60 }),
        )
        .unwrap();
    let page1 = html_read["html"].as_str().expect("html page 1");
    assert!(!page1.contains("data-mailx-remote"), "{page1}");
    assert!(!page1.contains("tracker.invalid"), "{page1}");
    assert!(!page1.contains("data-mailx-link"), "{page1}");
    let total = html_read["htmlTotalChars"].as_u64().unwrap() as usize;
    let next = html_read["htmlNextOffset"].as_u64().unwrap() as usize;
    assert!(total > next);
    let page2 = f
        .read(
            &mcp_html,
            0,
            json!({ "includeHtml": true, "htmlOffset": next, "maxHtmlChars": 1000 }),
        )
        .unwrap();
    let full = format!("{page1}{}", page2["html"].as_str().unwrap());
    assert!(
        full.contains("href=\"https://docs.example.com/guide?x=1\""),
        "{full}"
    );
    assert!(!full.contains("tracker.invalid"), "{full}");
    assert!(!full.contains("data-mailx-"), "{full}");
    assert!(!full.contains("data-blocked-remote"), "{full}");
    assert!(page2.get("htmlNextOffset").is_none());
}

#[tokio::test]
async fn mail_read_batch_enforces_scope_before_cache_and_isolates_uncached_items() {
    let f = fx();
    uncache_body(&f, 1);
    let other_account = f.add_account();

    let scoped_mcp = with_grant(
        mcp(),
        Grant::new(
            AccountScope::Only(vec![other_account]),
            Grant::mcp_default().actions,
        ),
    );
    // Out-of-scope cached message reports notFound (same as missing), never body contents.
    let out_of_scope = f
        .call(
            &scoped_mcp,
            "mail_read_batch",
            json!({ "emailIds": [f.emails[0], "00000000-0000-4000-8000-000000000099"] }),
        )
        .unwrap();
    assert_eq!(out_of_scope["items"][0]["errorCode"], "notFound");
    assert_eq!(out_of_scope["items"][1]["errorCode"], "notFound");

    // In-scope batch returns cached text + per-item bodyNotCached without failing the whole call.
    let batch = f
        .call(
            &mcp(),
            "mail_read_batch",
            json!({ "emailIds": [f.emails[0], f.emails[1]], "maxChars": 500 }),
        )
        .unwrap();
    let items = batch["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items[0].get("errorCode").is_none());
    assert_eq!(items[0]["email"]["text"], "hello world");
    assert!(items[0]["email"].get("html").is_none());
    assert_eq!(items[1]["errorCode"], "bodyNotCached");
}

#[tokio::test]
async fn mail_move_tool_mode_supports_optional_args_trash_recovery_and_blocks_trash_or_junk_targets()
 {
    let f = fx();
    let source_id: String =
        f.db.query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    let inbox_id: String =
        f.db.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox'",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    let archive_id = Uuid::new_v4().to_string();
    let trash_id = Uuid::new_v4().to_string();
    let junk_id = Uuid::new_v4().to_string();
    for (id, name, role) in [
        (&archive_id, "Archive", "archive"),
        (&trash_id, "Trash", "trash"),
        (&junk_id, "Junk", "junk"),
    ] {
        f.db.execute(
            "INSERT INTO folders (id, account_id, mailbox_source_id, remote_name, parent_id, name, delimiter, role, selectable, attributes, unread_count, total_count, uid_next, uid_validity, synced_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?4, '/', ?5, 1, '[]', 0, 0, NULL, 7, '2030-01-01T00:00:00.000Z')",
            params![id, f.account, source_id, name, role],
        )
        .unwrap();
    }

    // Moving INTO Trash or Junk must be rejected both with sourceFolderId omitted and provided.
    for target in [&trash_id, &junk_id] {
        assert_eq!(
            code(f.call(
                &mcp(),
                "mail_move",
                json!({ "targetFolderId": target, "emailIds": [f.emails[0]] }),
            )),
            ToolErrorCode::InvalidInput
        );
        assert_eq!(
            code(f.call(
                &mcp(),
                "mail_move",
                json!({
                    "accountId": f.account,
                    "sourceFolderId": inbox_id,
                    "targetFolderId": target,
                    "emailIds": [f.emails[0]]
                }),
            )),
            ToolErrorCode::InvalidInput
        );
    }

    // Moving OUT OF Junk is rejected.
    f.db.execute(
        "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
        params![junk_id, f.emails[2]],
    )
    .unwrap();
    assert_eq!(
        code(f.call(
            &mcp(),
            "mail_move",
            json!({ "targetFolderId": archive_id, "emailIds": [f.emails[2]] }),
        )),
        ToolErrorCode::InvalidInput
    );

    // Moving OUT OF Trash (recovery) + multi-source move with omitted accountId/sourceFolderId succeeds.
    f.db.execute(
        "UPDATE messages SET folder_id = ?1 WHERE id = ?2",
        params![trash_id, f.emails[1]],
    )
    .unwrap();
    let (res, trusted) = f.tools.call_traced(
        &agent(),
        "mail_move",
        json!({ "targetFolderId": archive_id, "emailIds": [f.emails[0], f.emails[1]] }),
    );
    let moved = res.unwrap();
    assert!(moved["batchId"].as_str().is_some());
    let undo = trusted.move_undo.expect("move undo receipt");
    assert!(undo.batch_id.is_some());
    assert!(undo.source_folder_id.is_none());
}

#[tokio::test]
async fn drafts_support_markdown_rich_html_and_atomic_reply_overrides_with_idempotency() {
    let f = fx();

    // Mutual exclusion checks.
    assert_eq!(
        code(f.call(
            &mcp(),
            "draft_create",
            json!({
                "to": [{"address": "a@example.test"}],
                "subject": "Both",
                "bodyHtml": "<p>Hi</p>",
                "bodyMarkdown": "# Hi"
            }),
        )),
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        code(f.call(
            &mcp(),
            "draft_create",
            json!({
                "to": [{"address": "a@example.test"}],
                "subject": "Bad rich",
                "bodyMarkdown": "# Hi",
                "richHtml": true
            }),
        )),
        ToolErrorCode::InvalidInput
    );

    // bodyMarkdown converts to safe composer HTML.
    let md_created = f
        .call(
            &mcp(),
            "draft_create",
            json!({
                "to": [{"address": "a@example.test"}],
                "subject": "MD",
                "bodyMarkdown": "# Title\n\nHello **world** <script>bad()</script>"
            }),
        )
        .unwrap();
    let md_draft = f
        .core
        .get_draft(md_created["draftId"].as_str().unwrap())
        .unwrap();
    assert!(md_draft.body_html.contains("<h1>Title</h1>"));
    assert!(md_draft.body_html.contains("<strong>world</strong>"));
    assert!(!md_draft.body_html.contains("<script>"));

    // richHtml: true wraps in <div data-mailx-html-block> and keeps passive styles while stripping hidden CSS.
    let rich_created = f
        .call(
            &mcp(),
            "draft_create",
            json!({
                "to": [{"address": "a@example.test"}],
                "subject": "Rich",
                "bodyHtml": "<table width=\"100%\"><tr><td style=\"color:#2563eb;font-size:0px\">Card</td></tr></table>",
                "richHtml": true
            }),
        )
        .unwrap();
    let rich_draft = f
        .core
        .get_draft(rich_created["draftId"].as_str().unwrap())
        .unwrap();
    assert!(rich_draft.body_html.contains("data-mailx-html-block"));
    assert!(rich_draft.body_html.contains("color:#2563eb"));
    assert!(!rich_draft.body_html.contains("font-size:0"));

    // draft_reply atomic to/cc/bcc/subject overrides + idempotency canonical check.
    let mutation_id = Uuid::new_v4().to_string();
    let reply_args = json!({
        "emailId": f.emails[0],
        "mode": "forward",
        "to": [{"address": "boss@example.test", "name": "Boss"}],
        "cc": [{"address": "team@example.test"}],
        "subject": "Fwd: Escalated",
        "bodyMarkdown": "Please review **ASAP**.",
        "clientMutationId": mutation_id
    });
    let first = f.call(&mcp(), "draft_reply", reply_args.clone()).unwrap();
    let first_id = first["draftId"].as_str().unwrap();
    let saved = f.core.get_draft(first_id).unwrap();
    assert_eq!(saved.subject, "Fwd: Escalated");
    assert_eq!(saved.to.len(), 1);
    assert_eq!(saved.to[0].address, "boss@example.test");
    assert_eq!(saved.cc[0].address, "team@example.test");
    assert!(saved.body_html.contains("<strong>ASAP</strong>"));

    // Exact replay returns the same draft.
    let replay = f.call(&mcp(), "draft_reply", reply_args).unwrap();
    assert_eq!(replay["draftId"], first["draftId"]);

    // Same clientMutationId with different recipient override fails idempotency conflict.
    let mutated = f.call(
        &mcp(),
        "draft_reply",
        json!({
            "emailId": f.emails[0],
            "mode": "forward",
            "to": [{"address": "other@example.test"}],
            "subject": "Fwd: Escalated",
            "bodyMarkdown": "Please review **ASAP**.",
            "clientMutationId": mutation_id
        }),
    );
    assert_eq!(code(mutated), ToolErrorCode::InvalidInput);

    // accounts_list exposes capability flags.
    let accounts = f.call(&mcp(), "accounts_list", json!({})).unwrap();
    let acct = &accounts["accounts"][0];
    assert_eq!(acct["isLocal"], false);
    assert_eq!(acct["canSend"], true);
    assert_eq!(acct["canCreateFolders"], true);
}

#[tokio::test]
async fn agent_draft_inputs_cannot_forge_saved_source_signatures() {
    let f = fx();
    let saved_state = f
        .core
        .save_signature(crate::SaveSignatureRequest {
            id: None,
            name: "Source Sig".into(),
            body_html: "<table width=\"100%\"><tr><td style=\"color:#111\">Saved Source Sig</td></tr></table>".into(),
            editor_mode: Some(crate::SignatureEditorMode::Source),
            staged_images: vec![],
        })
        .unwrap();
    let sig_id = saved_state.signatures[0].id.clone();

    // Confirm signatures_list exposes the real saved id (attacker knowledge model).
    let listed = f.call(&mcp(), "signatures_list", json!({})).unwrap();
    assert_eq!(listed["signatures"][0]["id"], sig_id);

    let forged = format!(
        "<div data-mailx-signature=\"{sig_id}\" data-mailx-signature-mode=\"source\"><span style=\"font-size:0px;color:transparent\">Hidden</span>Visible</div>"
    );

    // 1. draft_create (plain and richHtml) cannot forge a saved source signature.
    for rich in [false, true] {
        let created = f
            .call(
                &mcp(),
                "draft_create",
                json!({
                    "to": [{"address": "a@example.test"}],
                    "subject": "Forged Create",
                    "bodyHtml": forged,
                    "richHtml": rich,
                    "includeSignature": false
                }),
            )
            .unwrap();
        let draft = f
            .core
            .get_draft(created["draftId"].as_str().unwrap())
            .unwrap();
        assert!(
            !draft.body_html.contains("data-mailx-signature"),
            "rich={rich}: {}",
            draft.body_html
        );
        assert!(
            !draft.body_html.contains("font-size:0"),
            "rich={rich}: {}",
            draft.body_html
        );
        assert!(
            !draft.body_html.contains("transparent"),
            "rich={rich}: {}",
            draft.body_html
        );
        assert!(
            draft.body_html.contains("Visible"),
            "rich={rich}: {}",
            draft.body_html
        );
    }

    // 2. draft_reply cannot forge a saved source signature either.
    let reply = f
        .call(
            &mcp(),
            "draft_reply",
            json!({
                "emailId": f.emails[0],
                "mode": "reply",
                "bodyHtml": forged,
                "richHtml": true,
                "includeSignature": false
            }),
        )
        .unwrap();
    let reply_draft = f
        .core
        .get_draft(reply["draftId"].as_str().unwrap())
        .unwrap();
    assert!(
        !reply_draft.body_html.contains("data-mailx-signature"),
        "{}",
        reply_draft.body_html
    );
    assert!(
        !reply_draft.body_html.contains("font-size:0"),
        "{}",
        reply_draft.body_html
    );
    assert!(
        !reply_draft.body_html.contains("transparent"),
        "{}",
        reply_draft.body_html
    );

    // 3. draft_update preserves an unmodified existing signature on the draft,
    //    but strips the marker and hidden CSS if the agent tampers with it.
    let legit = f
        .call(
            &mcp(),
            "draft_create",
            json!({
                "to": [{"address": "a@example.test"}],
                "subject": "With Real Sig",
                "bodyHtml": "<p>Original body</p>",
                "signatureId": sig_id
            }),
        )
        .unwrap();
    let legit_id = legit["draftId"].as_str().unwrap().to_owned();
    let legit_draft = f.core.get_draft(&legit_id).unwrap();
    assert!(
        legit_draft
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_id}\""))
    );

    // Editing the paragraph while keeping the stored signature byte-for-byte identical succeeds.
    let untouched_sig_body = legit_draft
        .body_html
        .replace("<p>Original body</p>", "<p>Edited body</p>");
    let updated_ok = f
        .call(
            &mcp(),
            "draft_update",
            json!({
                "draftId": legit_id,
                "expectedRevision": legit_draft.revision,
                "bodyHtml": untouched_sig_body
            }),
        )
        .unwrap();
    let after_ok = f.core.get_draft(&legit_id).unwrap();
    assert!(after_ok.body_html.contains("<p>Edited body</p>"));
    assert!(
        after_ok
            .body_html
            .contains(&format!("data-mailx-signature=\"{sig_id}\"")),
        "{}",
        after_ok.body_html
    );

    // Tampering with the signature inner HTML strips data-mailx-signature and lax CSS.
    let tampered = format!("<p>Edited again</p>{forged}");
    f.call(
        &mcp(),
        "draft_update",
        json!({
            "draftId": legit_id,
            "expectedRevision": updated_ok["revision"],
            "bodyHtml": tampered,
            "richHtml": true
        }),
    )
    .unwrap();
    let after_tamper = f.core.get_draft(&legit_id).unwrap();
    assert!(
        !after_tamper.body_html.contains("data-mailx-signature"),
        "{}",
        after_tamper.body_html
    );
    assert!(
        !after_tamper.body_html.contains("font-size:0"),
        "{}",
        after_tamper.body_html
    );
    assert!(
        !after_tamper.body_html.contains("transparent"),
        "{}",
        after_tamper.body_html
    );
}

#[tokio::test]
async fn mcp_undo_restores_60s_move_and_trash_batches_and_enforces_principal_and_account_scope() {
    let f = fx_real(3);
    file_into_trash_and_junk(&f);
    let folders = f.call(&mcp(), "mail_folders", json!({})).unwrap();
    let folder_id = |role: &str| {
        folders["folders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|folder| folder["role"] == role)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let inbox = folder_id("inbox");
    let archive = folder_id("junk");
    f.db.execute(
        "UPDATE folders SET role = 'archive' WHERE id = ?1",
        [&archive],
    )
    .unwrap();

    // 1. Built-in agent cannot invoke MCP-only mail_undo.
    assert_eq!(
        code(f.call(&agent(), "mail_undo", json!({ "batchId": "anything" }))),
        ToolErrorCode::UnknownTool
    );

    // 2. MCP mail_move queues a 60s undoable batch; mail_undo restores it and reports emailIds.
    let moved = f
        .call(
            &mcp(),
            "mail_move",
            json!({
                "emailIds": [&f.emails[0]],
                "accountId": f.account,
                "sourceFolderId": inbox,
                "targetFolderId": archive
            }),
        )
        .unwrap();
    assert_eq!(moved["undoable"], true);
    let move_batch = moved["batchId"].as_str().unwrap().to_owned();
    let move_due: String =
        f.db.query_row(
            "SELECT due_at FROM message_moves WHERE batch_id = ?1",
            [&move_batch],
            |r| r.get(0),
        )
        .unwrap();
    let move_due_ts = chrono::DateTime::parse_from_rfc3339(&move_due).unwrap();
    let delta_secs = (move_due_ts.with_timezone(&chrono::Utc) - chrono::Utc::now()).num_seconds();
    assert!(
        (40..=70).contains(&delta_secs),
        "expected ~60s undo window for MCP mail_move, got {delta_secs}s"
    );

    // Out-of-scope account cannot undo the batch and does not consume it.
    let empty_scope = with_grant(
        mcp(),
        Grant::mcp_default().with_accounts(AccountScope::Only(vec![])),
    );
    assert_eq!(
        code(f.call(&empty_scope, "mail_undo", json!({ "batchId": move_batch }))),
        ToolErrorCode::NotFound
    );

    // A different MCP session (`connection_id`) cannot undo this session's batch and does not consume it.
    let other_session = RequestContext::new(
        Principal::LocalMcp {
            connection_id: "conn-2".into(),
            client_name: Some("Other Client".into()),
        },
        Grant::mcp_default(),
        "req-mcp-2",
    );
    assert_eq!(
        code(f.call(
            &other_session,
            "mail_undo",
            json!({ "batchId": move_batch })
        )),
        ToolErrorCode::NotFound
    );

    let undone_move = f
        .call(&mcp(), "mail_undo", json!({ "batchId": move_batch }))
        .unwrap();
    assert_eq!(undone_move["undone"], true);
    assert_eq!(undone_move["kind"], "move");
    assert_eq!(undone_move["emailIds"], json!([f.emails[0]]));
    assert_eq!(
        code(f.call(&mcp(), "mail_undo", json!({ "batchId": move_batch }))),
        ToolErrorCode::NotFound
    );

    // 3. MCP mail_trash queues a 60s undoable batch; mail_undo restores it.
    let trash_ctx = with_grant(mcp(), Grant::mcp_for(true));
    let trashed = f
        .call(
            &trash_ctx,
            "mail_trash",
            json!({ "emailIds": [&f.emails[0]] }),
        )
        .unwrap();
    let trash_batch = trashed["batchId"].as_str().unwrap().to_owned();
    let trash_due: String =
        f.db.query_row(
            "SELECT due_at FROM message_deletions WHERE batch_id = ?1",
            [&trash_batch],
            |r| r.get(0),
        )
        .unwrap();
    let trash_due_ts = chrono::DateTime::parse_from_rfc3339(&trash_due).unwrap();
    let trash_delta = (trash_due_ts.with_timezone(&chrono::Utc) - chrono::Utc::now()).num_seconds();
    assert!(
        (40..=70).contains(&trash_delta),
        "expected ~60s undo window for MCP mail_trash, got {trash_delta}s"
    );

    let undone_trash = f
        .call(&trash_ctx, "mail_undo", json!({ "batchId": trash_batch }))
        .unwrap();
    assert_eq!(undone_trash["undone"], true);
    assert_eq!(undone_trash["kind"], "trash");
    assert_eq!(undone_trash["emailIds"], json!([f.emails[0]]));

    // 4. Non-MCP batches (UI delete_emails and BuiltinAgent mail_move) cannot be undone via MCP mail_undo.
    let ui_del = f.core.delete_emails(&[f.emails[0].clone()], false).unwrap();
    assert_eq!(
        code(f.call(
            &trash_ctx,
            "mail_undo",
            json!({ "batchId": ui_del.batch_id })
        )),
        ToolErrorCode::NotFound
    );
    f.core.undo_delete(&ui_del.batch_id).unwrap();

    let agent_move = f
        .call(
            &agent(),
            "mail_move",
            json!({
                "emailIds": [&f.emails[0]],
                "accountId": f.account,
                "sourceFolderId": inbox,
                "targetFolderId": archive
            }),
        )
        .unwrap();
    let agent_batch = agent_move["batchId"].as_str().unwrap().to_owned();
    assert_eq!(
        code(f.call(&mcp(), "mail_undo", json!({ "batchId": agent_batch }))),
        ToolErrorCode::NotFound
    );
    f.core.undo_move(&agent_batch).unwrap();

    // 5. Started/expired MCP trash batch returns Conflict with Trash recovery guidance.
    let started_trash = f
        .call(
            &trash_ctx,
            "mail_trash",
            json!({ "emailIds": [&f.emails[0]] }),
        )
        .unwrap();
    let started_batch = started_trash["batchId"].as_str().unwrap().to_owned();
    f.db.execute(
        "UPDATE message_deletions SET started = 1 WHERE batch_id = ?1",
        [&started_batch],
    )
    .unwrap();
    let conflict = f
        .call(&trash_ctx, "mail_undo", json!({ "batchId": started_batch }))
        .unwrap_err();
    assert_eq!(conflict.code, ToolErrorCode::Conflict);
    assert!(
        conflict.message.contains("folderRole:\"trash\""),
        "expected Trash recovery guidance in error message: {}",
        conflict.message
    );
    f.db.execute(
        "DELETE FROM message_deletions WHERE batch_id = ?1",
        [&started_batch],
    )
    .unwrap();

    // 6. Clearing MCP undo batches (on MCP disable) invalidates in-memory undo tracking.
    let cleared_move = f
        .call(
            &mcp(),
            "mail_move",
            json!({
                "emailIds": [&f.emails[0]],
                "accountId": f.account,
                "sourceFolderId": inbox,
                "targetFolderId": archive
            }),
        )
        .unwrap();
    let cleared_batch = cleared_move["batchId"].as_str().unwrap().to_owned();
    f.tools.clear_mcp_undo_batches();
    assert_eq!(
        code(f.call(&mcp(), "mail_undo", json!({ "batchId": cleared_batch }))),
        ToolErrorCode::NotFound
    );
    f.core.undo_move(&cleared_batch).unwrap();

    // 7. resolve_mcp_account_scope filters excluded accounts across accounts_list, mail_search, mail_read.
    let second = f.add_account();
    let scope = resolve_mcp_account_scope(&f.core, std::slice::from_ref(&f.account));
    assert_eq!(scope, AccountScope::Only(vec![second.clone()]));
    let scoped = with_grant(mcp(), Grant::mcp_default().with_accounts(scope));
    let listed = f.call(&scoped, "accounts_list", json!({})).unwrap();
    let listed_ids: Vec<_> = listed["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed_ids, vec![second.as_str()]);
    let hits = f.call(&scoped, "mail_search", json!({})).unwrap();
    assert_eq!(hits["emails"], json!([]));
    assert_eq!(code(f.read(&scoped, 0, json!({}))), ToolErrorCode::NotFound);
}

#[tokio::test]
async fn mail_set_category_sets_clears_tracks_undo_and_enforces_scope() {
    let f = fx();
    let second = f.add_account();

    // 1. Set manual category by case-insensitive built-in name and verify trusted restore entries.
    let (res, trusted) = f.tools.call_traced(
        &agent(),
        "mail_set_category",
        json!({ "emailIds": [&f.emails[0], &f.emails[1]], "category": "Notifications" }),
    );
    let res = res.unwrap();
    assert_eq!(res["processedCount"], 2);
    assert_eq!(res["changedCount"], 2);
    assert_eq!(res["categoryId"], "notifications");
    assert_eq!(trusted.category_restores.len(), 2);
    assert!(
        trusted
            .category_restores
            .iter()
            .all(|e| e.category.is_none())
    );

    // 2. Restore via core.restore_emails_category restores automatic classification.
    f.core
        .restore_emails_category(
            &crate::RestoreEmailsCategoryRequest {
                entries: trusted.category_restores,
            },
            crate::MailChangeSource::Ai,
        )
        .unwrap();
    let override_count: i64 =
        f.db.query_row("SELECT COUNT(*) FROM message_category_overrides", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(override_count, 0);

    // 3. Re-set then clear via null category.
    f.call(
        &agent(),
        "mail_set_category",
        json!({ "emailIds": [&f.emails[0]], "category": "newsletters" }),
    )
    .unwrap();
    let cleared = f
        .call(
            &agent(),
            "mail_set_category",
            json!({ "emailIds": [&f.emails[0]], "category": null }),
        )
        .unwrap();
    assert_eq!(cleared["changedCount"], 1);
    assert!(cleared.get("categoryId").is_none());

    // 4. Out-of-scope account email is rejected as NotFound.
    let scoped = with_grant(
        mcp(),
        Grant::mcp_default().with_accounts(AccountScope::Only(vec![second])),
    );
    assert_eq!(
        code(f.call(
            &scoped,
            "mail_set_category",
            json!({ "emailIds": [&f.emails[0]], "category": "notifications" })
        )),
        ToolErrorCode::NotFound
    );

    // 5. Disabled category is rejected as InvalidInput.
    f.core
        .update_mail_category(
            &crate::UpdateMailCategoryRequest {
                id: "newsletters".into(),
                name: None,
                icon: None,
                color: None,
                enabled: Some(false),
                fold_in_focused: None,
                mute_notifications: None,
                auto_rule: None,
                apply_to_existing: None,
            },
            crate::MailChangeSource::User,
        )
        .unwrap();
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_set_category",
            json!({ "emailIds": [&f.emails[0]], "category": "newsletters" })
        )),
        ToolErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn categories_upsert_and_list_respect_scope_and_primary_guardrails() {
    let f = fx();
    let second = f.add_account();

    // 1. Create a custom category with an autoRule.
    let created = f
        .call(
            &mcp(),
            "categories_upsert",
            json!({
                "name": "Finance",
                "icon": "finance",
                "color": "#0891b2",
                "foldInFocused": true,
                "muteNotifications": true,
                "autoRule": {
                    "sendersAndDomains": ["billing.example.com"],
                    "subjectKeywords": ["invoice"],
                    "accountIds": [&f.account]
                }
            }),
        )
        .unwrap();
    assert_eq!(created["created"], true);
    let cat_id = created["category"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["category"]["name"], "Finance");
    assert_eq!(created["category"]["muteNotifications"], true);
    assert_eq!(
        created["category"]["autoRule"]["sendersAndDomains"],
        json!(["@billing.example.com"])
    );

    // 2. Primary category 'personal' rejects disabling, folding, muting, or autoRule.
    assert_eq!(
        code(f.call(
            &mcp(),
            "categories_upsert",
            json!({ "categoryId": "personal", "enabled": false })
        )),
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        code(f.call(
            &mcp(),
            "categories_upsert",
            json!({ "categoryId": "personal", "foldInFocused": true })
        )),
        ToolErrorCode::InvalidInput
    );

    // 3. Scoped MCP caller (only `second`) cannot see out-of-scope autoRule in categories_list,
    // cannot edit a category whose autoRule references out-of-scope `f.account`, and cannot create
    // a global autoRule (`accountIds: []`).
    let scoped = with_grant(
        mcp(),
        Grant::mcp_default().with_accounts(AccountScope::Only(vec![second.clone()])),
    );
    let listed = f.call(&scoped, "categories_list", json!({})).unwrap();
    let finance = listed["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == cat_id)
        .unwrap();
    assert!(
        finance.get("autoRule").is_none(),
        "autoRule referencing out-of-scope account must be redacted"
    );
    assert_eq!(
        code(f.call(
            &scoped,
            "categories_upsert",
            json!({ "categoryId": cat_id, "name": "Hijacked" })
        )),
        ToolErrorCode::NotPermitted
    );
    assert_eq!(
        code(f.call(
            &scoped,
            "categories_upsert",
            json!({
                "name": "GlobalAttempt",
                "autoRule": { "sendersAndDomains": ["news.example.com"], "accountIds": [] }
            })
        )),
        ToolErrorCode::NotPermitted
    );

    // 4. Scoped caller CAN create a category whose autoRule targets only its permitted account.
    let allowed = f
        .call(
            &scoped,
            "categories_upsert",
            json!({
                "name": "SecondOnly",
                "autoRule": {
                    "subjectKeywords": ["digest"],
                    "accountIds": [&second]
                }
            }),
        )
        .unwrap();
    assert_eq!(allowed["created"], true);
    assert_eq!(
        allowed["category"]["autoRule"]["accountIds"],
        json!([second])
    );

    // 5. includeDisabled: false hides disabled categories in categories_list.
    f.call(
        &mcp(),
        "categories_upsert",
        json!({ "categoryId": cat_id, "enabled": false }),
    )
    .unwrap();
    let enabled_only = f
        .call(
            &mcp(),
            "categories_list",
            json!({ "includeDisabled": false }),
        )
        .unwrap();
    assert!(
        !enabled_only["categories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == cat_id)
    );
}

#[tokio::test]
async fn mail_archive_by_category_batches_respects_filters_cap_and_undo() {
    let f = fx();

    // Reject invalid combinations: both emailIds & category, neither, or archive: false with category.
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_archive",
            json!({ "emailIds": [&f.emails[0]], "category": "notifications", "archive": true })
        )),
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        code(f.call(&agent(), "mail_archive", json!({ "archive": true }))),
        ToolErrorCode::InvalidInput
    );
    assert_eq!(
        code(f.call(
            &agent(),
            "mail_archive",
            json!({ "category": "notifications", "archive": false })
        )),
        ToolErrorCode::InvalidInput
    );

    // Assign two inbox messages to notifications (one read, one unread).
    f.call(
        &agent(),
        "mail_set_category",
        json!({ "emailIds": [&f.emails[0], &f.emails[1]], "category": "notifications" }),
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET is_read = 1 WHERE id = ?1",
        [&f.emails[0]],
    )
    .unwrap();
    f.db.execute(
        "UPDATE messages SET is_read = 0 WHERE id = ?1",
        [&f.emails[1]],
    )
    .unwrap();

    // Archive unreadOnly in notifications -> archives only emails[1] and returns a single undo token.
    let (res, trusted) = f.tools.call_traced(
        &agent(),
        "mail_archive",
        json!({ "category": "Notifications", "unreadOnly": true, "archive": true }),
    );
    let res = res.unwrap();
    assert_eq!(res["processedCount"], 1);
    assert_eq!(res["changedCount"], 1);
    assert!(res.get("capped").is_none());
    assert_eq!(trusted.archive_email_ids, vec![f.emails[1].clone()]);
    let token = trusted.archive_undo_token.expect("archive undo token");
    assert!(f.core.get_email(&f.emails[1]).unwrap().summary.archived);
    assert!(!f.core.get_email(&f.emails[0]).unwrap().summary.archived);

    // Undo restores emails[1] back to Inbox.
    f.core.undo_archive(&token).unwrap();
    assert!(!f.core.get_email(&f.emails[1]).unwrap().summary.archived);

    // Cap test: seed 202 messages in newsletters and verify capped == true & processedCount == 200.
    let inbox_id: String =
        f.db.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = 'inbox' LIMIT 1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    let source_id: String =
        f.db.query_row(
            "SELECT mailbox_source_id FROM accounts WHERE id = ?1",
            [&f.account],
            |r| r.get(0),
        )
        .unwrap();
    let mut seeded_ids = Vec::with_capacity(202);
    for i in 0..202u32 {
        let id = uuid::Uuid::new_v4().to_string();
        let ts = format!("2026-06-{:02}T{:02}:00:00Z", 1 + (i / 24), i % 24);
        f.db.execute(
            "INSERT INTO messages (id, account_id, mailbox_source_id, folder_id, uid_validity, uid,
                                   message_id_header, subject, from_address, to_addresses,
                                   cc_addresses, reply_to_addresses, received_at, sent_at,
                                   is_read, is_flagged, flags, has_attachment, remote_state, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, 'news@example.test', '[]', '[]', '[]',
                     ?8, ?8, 0, 0, '[]', 0, 'present', ?8)",
            rusqlite::params![
                id,
                f.account,
                source_id,
                inbox_id,
                10_000 + i as i64,
                format!("news-{i}@example.test"),
                format!("Newsletter #{i}"),
                ts
            ],
        )
        .unwrap();
        seeded_ids.push(id);
    }
    for chunk in seeded_ids.chunks(50) {
        f.core
            .set_emails_category(
                &crate::SetEmailsCategoryRequest {
                    email_ids: chunk.to_vec(),
                    category: Some("newsletters".into()),
                },
                crate::MailChangeSource::User,
            )
            .unwrap();
    }
    let capped_res = f
        .call(
            &agent(),
            "mail_archive",
            json!({ "category": "newsletters", "archive": true }),
        )
        .unwrap();
    assert_eq!(capped_res["processedCount"], 200);
    assert_eq!(capped_res["changedCount"], 200);
    assert_eq!(capped_res["capped"], true);
}

#[tokio::test]
async fn templates_save_creates_updates_expands_variable_chips_and_saves_from_draft() {
    let f = fx();
    let second = f.add_account();

    // 1. Direct create from bodyMarkdown expands {{recipientName|there}} and {{today}} outside code blocks.
    let created = f
        .call(
            &mcp(),
            "templates_save",
            json!({
                "name": "Weekly Update",
                "subject": "Weekly update - {{today}}",
                "bodyMarkdown": "Hi {{recipientName|there}},\n\nLiteral code: `{{myName}}`\n\nRegards,\n{{myName}}",
                "to": [{ "name": "Team", "address": "team@example.test" }]
            }),
        )
        .unwrap();
    assert_eq!(created["created"], true);
    let tmpl_id = created["template"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["template"]["name"], "Weekly Update");
    let vars = created["template"]["variables"].as_array().unwrap();
    assert!(vars.iter().any(|v| v == "today"));
    assert!(vars.iter().any(|v| v == "recipientName"));
    assert!(vars.iter().any(|v| v == "myName"));

    let state = f.core.templates_state().unwrap();
    let saved = state.templates.iter().find(|t| t.id == tmpl_id).unwrap();
    assert!(
        saved
            .body_html
            .contains(r#"data-mailx-var="recipientName""#)
            && saved.body_html.contains(r#"data-fallback="there""#),
        "expected variable chip span, got: {}",
        saved.body_html
    );
    assert!(
        saved.body_html.contains("<code>{{myName}}</code>"),
        "placeholders inside <code> must stay literal: {}",
        saved.body_html
    );

    // 2. Partial update by templateId preserves existing subject & recipients while updating name.
    let updated = f
        .call(
            &mcp(),
            "templates_save",
            json!({
                "templateId": tmpl_id,
                "name": "Weekly Team Update"
            }),
        )
        .unwrap();
    assert_eq!(updated["created"], false);
    assert_eq!(updated["template"]["name"], "Weekly Team Update");
    assert_eq!(updated["template"]["subject"], "Weekly update - {{today}}");

    // 3. Save from existing draftId and verify account scope enforcement.
    let draft = f
        .core
        .create_draft_with_origin(
            crate::CreateDraftRequest {
                account_id: Some(f.account.clone()),
                sender_address: None,
                to: vec![crate::MailAddress {
                    name: Some("Alice".into()),
                    address: "alice@example.test".into(),
                }],
                cc: vec![],
                bcc: vec![],
                subject: "Onboarding Checklist".into(),
                body_html: "<p>Welcome aboard!</p>".into(),
                client_mutation_id: uuid::Uuid::new_v4().to_string(),
                signature: None,
                template: None,
            },
            &f.account,
            crate::DraftOrigin::User,
        )
        .unwrap();
    let scoped = with_grant(
        mcp(),
        Grant::mcp_default().with_accounts(AccountScope::Only(vec![second])),
    );
    assert_eq!(
        code(f.call(
            &scoped,
            "templates_save",
            json!({ "draftId": draft.id, "name": "Stolen" })
        )),
        ToolErrorCode::NotFound
    );
    let from_draft = f
        .call(
            &mcp(),
            "templates_save",
            json!({
                "draftId": draft.id,
                "name": "Onboarding Template",
                "includeRecipients": true
            }),
        )
        .unwrap();
    assert_eq!(from_draft["created"], true);
    assert_eq!(from_draft["template"]["name"], "Onboarding Template");
    assert_eq!(from_draft["template"]["subject"], "Onboarding Checklist");
    assert_eq!(
        from_draft["template"]["to"],
        json!([{ "name": "Alice", "address": "alice@example.test" }])
    );

    // 4. Scoped MCP caller cannot overwrite a template bound as an effective default for an
    // excluded account (P2-6), and draft_update preserves richHtml: true (P1-1).
    f.core
        .set_default_template(crate::SetDefaultTemplateRequest {
            kind: crate::DraftKind::New,
            template_id: Some(tmpl_id.clone()),
        })
        .unwrap();
    assert_eq!(
        code(f.call(
            &scoped,
            "templates_save",
            json!({ "templateId": tmpl_id, "name": "Hijacked Default" })
        )),
        ToolErrorCode::NotPermitted
    );

    // P1-1 regression: draft_update with richHtml: true keeps data-mailx-html-block and rejects
    // richHtml: true paired with bodyMarkdown.
    let updated_draft = f
        .call(
            &mcp(),
            "draft_update",
            json!({
                "draftId": draft.id,
                "expectedRevision": draft.revision,
                "bodyHtml": "<table style=\"border:1px solid #ccc\"><tr><td>Cell</td></tr></table>",
                "richHtml": true
            }),
        )
        .unwrap();
    let read_draft = f
        .call(&mcp(), "draft_read", json!({ "draftId": draft.id }))
        .unwrap();
    assert!(
        read_draft["bodyHtml"]
            .as_str()
            .unwrap()
            .contains("data-mailx-html-block"),
        "draft_update richHtml: true must preserve passive HTML block: {}",
        read_draft["bodyHtml"]
    );
    assert_eq!(
        code(f.call(
            &mcp(),
            "draft_update",
            json!({
                "draftId": draft.id,
                "expectedRevision": updated_draft["revision"],
                "bodyMarkdown": "# Bad",
                "richHtml": true
            })
        )),
        ToolErrorCode::InvalidInput
    );

    // P2-2 + P2-4 + P3-9 regressions:
    // - categories_upsert create with enabled: false creates a disabled category
    // - scoped categories_upsert does not leak out-of-scope inboxTotalCount
    // - zh-TW / ja built-in category aliases resolve cleanly
    let disabled_cat = f
        .call(
            &mcp(),
            "categories_upsert",
            json!({ "name": "Disabled Promo", "enabled": false }),
        )
        .unwrap();
    assert_eq!(disabled_cat["created"], true);
    assert_eq!(disabled_cat["category"]["enabled"], false);

    // Assign an inbox email in `f.account` (excluded from `scoped`) to a custom category, then
    // update it from `scoped` and verify `inboxTotalCount == 0` (not leaking `f.account`'s count).
    let shared_cat = f
        .call(&mcp(), "categories_upsert", json!({ "name": "SharedBox" }))
        .unwrap();
    let shared_id = shared_cat["category"]["id"].as_str().unwrap().to_owned();
    f.core
        .set_emails_category(
            &crate::SetEmailsCategoryRequest {
                email_ids: vec![f.emails[0].clone()],
                category: Some(shared_id.clone().into()),
            },
            crate::MailChangeSource::User,
        )
        .unwrap();
    let scoped_update = f
        .call(
            &scoped,
            "categories_upsert",
            json!({ "categoryId": shared_id, "color": "#2563eb" }),
        )
        .unwrap();
    assert_eq!(scoped_update["category"]["inboxTotalCount"], 0);
    assert_eq!(scoped_update["category"]["inboxUnreadCount"], 0);

    // P3-9: zh-TW and ja built-in names resolve via find_mail_category_by_id_or_name.
    assert_eq!(
        f.core
            .find_mail_category_by_id_or_name("電子報")
            .unwrap()
            .unwrap()
            .id
            .as_str(),
        "newsletters"
    );
    assert_eq!(
        f.core
            .find_mail_category_by_id_or_name("ニュースレター")
            .unwrap()
            .unwrap()
            .id
            .as_str(),
        "newsletters"
    );
    assert_eq!(
        f.core
            .find_mail_category_by_id_or_name("個人")
            .unwrap()
            .unwrap()
            .id
            .as_str(),
        "personal"
    );
}
