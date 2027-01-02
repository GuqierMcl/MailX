//! Tool metadata, the registry, and the single call path every transport uses.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use schemars::generate::SchemaSettings;
use schemars::transform::{Transform, transform_subschemas};
use schemars::{JsonSchema, Schema};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::audit::{NoAudit, ToolAudit, ToolCallRecord};
use super::context::{Action, Audience, RequestContext};
use super::error::{ToolError, ToolErrorCode};
use super::trusted::{PreviousFlags, TrustedOutput};
use crate::MailxCore;

/// Per-audience limits. Kept as separate values per audience so one
/// surface can be tightened without touching the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AudiencePolicy {
    pub default_page_size: u32,
    pub max_page_size: u32,
    /// Unicode characters of body text per `mail_read` call.
    pub default_text_chars: usize,
    pub max_text_chars: usize,
}

impl AudiencePolicy {
    pub const DEFAULT: Self = Self {
        default_page_size: 20,
        max_page_size: 100,
        default_text_chars: 8_000,
        max_text_chars: 32_000,
    };

    /// Tighter defaults for the built-in assistant loop so multi-step mail
    /// queries do not immediately exhaust smaller model context windows.
    /// Maximums stay aligned with the shared tool schemas and fixed tasks.
    pub const BUILTIN_AGENT: Self = Self {
        default_page_size: 15,
        max_page_size: 100,
        default_text_chars: 4_000,
        max_text_chars: 32_000,
    };
}

/// Behaviour hints for clients; never a security control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotations {
    pub read_only: bool,
    /// Writes MailX's local data, including caches and pending flag changes.
    pub writes_local_data: bool,
    /// May write to a mail server, including SMTP submission.
    pub writes_server_data: bool,
    /// Has irreversible effects, such as deleting data or sending mail.
    pub destructive: bool,
    pub idempotent: bool,
    /// May contact mail servers rather than only the local store.
    pub open_world: bool,
}

impl Annotations {
    pub const READ_ONLY: Self = Self {
        read_only: true,
        writes_local_data: false,
        writes_server_data: false,
        destructive: false,
        idempotent: true,
        open_world: false,
    };
    pub const WRITES_LOCAL: Self = Self {
        read_only: false,
        writes_local_data: true,
        writes_server_data: false,
        destructive: false,
        idempotent: false,
        open_world: false,
    };
    pub const DESTROYS_LOCAL: Self = Self {
        read_only: false,
        writes_local_data: true,
        writes_server_data: false,
        destructive: true,
        idempotent: false,
        open_world: false,
    };
    pub const ORGANIZES_MAIL: Self = Self {
        writes_server_data: true,
        idempotent: true,
        open_world: true,
        ..Self::WRITES_LOCAL
    };
    pub const LOCAL_ARCHIVE: Self = Self {
        idempotent: true,
        ..Self::WRITES_LOCAL
    };
    pub const REFRESHES_MAIL: Self = Self {
        open_world: true,
        ..Self::WRITES_LOCAL
    };
}

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub required_actions: Vec<Action>,
    /// Audiences that can see and call the tool; none by default.
    pub visibility: Vec<(Audience, AudiencePolicy)>,
    pub annotations: Annotations,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl ToolSpec {
    /// Schemas come from the input and output types.
    pub fn new<I: JsonSchema, O: JsonSchema>(
        id: &'static str,
        title: &'static str,
        description: &'static str,
        annotations: Annotations,
    ) -> Self {
        Self {
            id,
            title,
            description,
            required_actions: Vec::new(),
            visibility: Vec::new(),
            annotations,
            input_schema: schema_of::<I>(),
            output_schema: schema_of::<O>(),
        }
    }

    pub fn requires(mut self, actions: &[Action]) -> Self {
        self.required_actions = actions.to_vec();
        self
    }

    pub fn visible_to(mut self, audience: Audience, policy: AudiencePolicy) -> Self {
        self.visibility.retain(|(a, _)| *a != audience);
        self.visibility.push((audience, policy));
        self
    }

    pub(crate) fn is_visible_to(&self, audience: Audience) -> bool {
        self.policy_for(audience).is_some()
    }

    /// One line for `mail_help`'s catalog.
    pub(crate) fn summary(&self) -> String {
        let flat = self
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        match flat.find(". ") {
            Some(end) => flat[..=end].to_owned(),
            None => flat,
        }
    }

    fn policy_for(&self, audience: Audience) -> Option<AudiencePolicy> {
        self.visibility
            .iter()
            .find(|(a, _)| *a == audience)
            .map(|(_, p)| *p)
    }
}

/// The JSON Schema advertised for a tool input or output.
///
/// Optional values are omittable, never nullable: schemars renders
/// `Option<T>` as `"type": ["string", "null"]`, which not every MCP client
/// accepts. Optional fields are not `required` and carry a single type; an
/// output field whose absence means "none" must skip serialization when empty.
/// Parameterless objects also keep an explicit `"properties": {}`: strict
/// OpenAI-compatible servers (such as LM Studio) reject `"type": "object"`
/// tool schemas whose `properties` key is omitted.
fn schema_of<T: JsonSchema>() -> Value {
    let generator = SchemaSettings::draft2020_12()
        .with_transform(DropNull)
        .into_generator();
    serde_json::to_value(generator.into_root_schema_for::<T>()).unwrap_or(Value::Null)
}

/// Removes the `null` alternative that schemars adds for `Option<T>`, whether
/// it is a `type` array, an `anyOf`/`oneOf` branch, or an `enum` value, and
/// ensures empty `"type": "object"` schemas carry `"properties": {}`.
#[derive(Clone)]
struct DropNull;

impl Transform for DropNull {
    fn transform(&mut self, schema: &mut Schema) {
        transform_subschemas(self, schema);
        let Some(object) = schema.as_object_mut() else {
            return;
        };
        if let Some(Value::Array(types)) = object.get_mut("type") {
            types.retain(|t| t != "null");
            if types.len() == 1 {
                let only = types.remove(0);
                object.insert("type".into(), only);
            }
        }
        if let Some(Value::Array(values)) = object.get_mut("enum") {
            values.retain(|v| !v.is_null());
        }
        for key in ["anyOf", "oneOf"] {
            let Some(Value::Array(branches)) = object.get_mut(key) else {
                continue;
            };
            branches.retain(|b| b.get("type") != Some(&Value::from("null")));
            if branches.len() == 1 {
                let Value::Object(inner) = branches.remove(0) else {
                    continue;
                };
                object.remove(key);
                for (k, v) in inner {
                    object.entry(k).or_insert(v);
                }
            }
        }
        if object.get("type").and_then(Value::as_str) == Some("object")
            && !object.contains_key("properties")
            && !object
                .get("additionalProperties")
                .is_some_and(Value::is_object)
            && !object.contains_key("patternProperties")
        {
            object.insert("properties".into(), Value::Object(Default::default()));
        }
    }
}

/// What a transport advertises for one tool.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptor {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub output_schema: Value,
    pub annotations: Annotations,
    pub required_actions: Vec<Action>,
    /// Limits that apply to the audience this descriptor was listed for.
    pub limits: AudiencePolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum McpUndoKind {
    Move,
    Trash,
}

#[derive(Clone, Debug)]
pub(super) struct McpUndoEntry {
    connection_id: String,
    batch_id: String,
    pub(super) kind: McpUndoKind,
    pub(super) account_ids: Vec<String>,
    recorded_at: Instant,
}

const MAX_MCP_UNDO_ENTRIES: usize = 256;
const MCP_UNDO_REGISTRY_TTL: Duration = Duration::from_secs(300);

/// In-memory registry of queued `mail_move` / `mail_trash` batches created by
/// `Principal::LocalMcp`. Scoped strictly per MCP `connection_id` so user UI
/// batches, `BuiltinAgent` batches, and other MCP sessions/tokens on a shared
/// `Tools` instance are never undoable across session boundaries.
#[derive(Clone, Default)]
struct McpUndoRegistry {
    entries: Arc<Mutex<VecDeque<McpUndoEntry>>>,
}

impl McpUndoRegistry {
    fn prune(entries: &mut VecDeque<McpUndoEntry>, now: Instant) {
        while entries
            .front()
            .is_some_and(|e| now.duration_since(e.recorded_at) > MCP_UNDO_REGISTRY_TTL)
        {
            entries.pop_front();
        }
    }

    fn record(
        &self,
        connection_id: String,
        batch_id: String,
        kind: McpUndoKind,
        account_ids: Vec<String>,
    ) {
        if let Ok(mut entries) = self.entries.lock() {
            let now = Instant::now();
            Self::prune(&mut entries, now);
            entries.retain(|e| e.batch_id != batch_id);
            entries.push_back(McpUndoEntry {
                connection_id,
                batch_id,
                kind,
                account_ids,
                recorded_at: now,
            });
            while entries.len() > MAX_MCP_UNDO_ENTRIES {
                entries.pop_front();
            }
        }
    }

    fn take(&self, connection_id: &str, batch_id: &str) -> Option<McpUndoEntry> {
        let mut entries = self.entries.lock().ok()?;
        let now = Instant::now();
        Self::prune(&mut entries, now);
        let pos = entries
            .iter()
            .position(|e| e.batch_id == batch_id && e.connection_id == connection_id)?;
        entries.remove(pos)
    }

    fn restore(&self, entry: McpUndoEntry) {
        if let Ok(mut entries) = self.entries.lock() {
            let now = Instant::now();
            Self::prune(&mut entries, now);
            if now.duration_since(entry.recorded_at) <= MCP_UNDO_REGISTRY_TTL
                && !entries.iter().any(|e| e.batch_id == entry.batch_id)
            {
                entries.push_back(entry);
                while entries.len() > MAX_MCP_UNDO_ENTRIES {
                    entries.pop_front();
                }
            }
        }
    }

    fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }
}

/// Handler-side view of one authorized call.
pub struct ToolCall<'a> {
    pub core: &'a MailxCore,
    pub ctx: &'a RequestContext,
    pub policy: AudiencePolicy,
    default_account: &'a (dyn Fn() -> String + Send + Sync),
    locale: &'a (dyn Fn() -> crate::SupportedLocale + Send + Sync),
    undo_send_seconds: &'a (dyn Fn() -> Result<u32, ToolError> + Send + Sync),
    draft_open: &'a (dyn Fn(&str) -> bool + Send + Sync),
    read_mail_html: &'a (dyn Fn() -> bool + Send + Sync),
    ui_opener: &'a UiOpener,
    draft_opener: &'a UiOpener,
    attachment_export_dir: Option<&'a Path>,
    mcp_undo: &'a McpUndoRegistry,
    resources: RefCell<Vec<String>>,
    trusted: RefCell<TrustedOutput>,
    catalog: Vec<CatalogTool<'a>>,
}

/// One tool as `mail_help` lists it: what this caller may use, in listed order.
#[derive(Clone, Debug)]
pub struct CatalogTool<'a> {
    pub id: &'static str,
    pub title: &'static str,
    pub summary: String,
    pub input_schema: &'a Value,
}

impl ToolCall<'_> {
    pub(super) fn attachment_export_dir(&self) -> Result<&Path, ToolError> {
        self.attachment_export_dir
            .ok_or_else(|| ToolError::new(ToolErrorCode::Unavailable))
    }
    /// The host's default account id (may be empty when none is set).
    pub fn default_account_id(&self) -> String {
        (self.default_account)()
    }

    /// The host's current UI locale, read per call so a language change
    /// applies at once.
    pub fn locale(&self) -> crate::SupportedLocale {
        (self.locale)()
    }

    /// Read the host's current undo-send window for a new queue item.
    pub fn undo_send_seconds(&self) -> Result<u32, ToolError> {
        (self.undo_send_seconds)()
    }

    /// The tools this caller may use, for `mail_help`.
    pub fn catalog(&self) -> &[CatalogTool<'_>] {
        &self.catalog
    }

    /// Whether the host has this draft open in an editor window.
    pub fn draft_open(&self, draft_id: &str) -> bool {
        (self.draft_open)(draft_id)
    }

    /// Whether `mail_read` may hand the built-in agent the message's HTML:
    /// granted per call from `assistant.readHtml` (via `Action::MailReadHtml`
    /// or the host callback) so turning it off mid-run takes effect immediately.
    pub fn read_mail_html(&self) -> bool {
        matches!(
            self.ctx.principal,
            crate::tools::Principal::BuiltinAgent { .. }
        ) && (self
            .ctx
            .grant
            .allows(crate::tools::context::Action::MailReadHtml)
            || (self.read_mail_html)())
    }

    /// Whether an MCP caller may request sanitized HTML bodies via `mail_read`
    /// (`includeHtml: true`): granted only when `settings.mcp.read_html` is on.
    pub fn mcp_can_read_mail_html(&self) -> bool {
        matches!(self.ctx.principal, crate::tools::Principal::LocalMcp { .. })
            && self
                .ctx
                .grant
                .allows(crate::tools::context::Action::MailReadHtml)
    }

    /// Asks the host UI to show a message (`account_id`, `email_id`).
    pub fn open_in_app(&self, account_id: &str, email_id: &str) -> Result<(), ToolError> {
        (self.ui_opener)(account_id, email_id)
    }

    pub fn open_draft_in_app(&self, account_id: &str, draft_id: &str) -> Result<(), ToolError> {
        (self.draft_opener)(account_id, draft_id)
    }

    /// Keeps the archive undo token for the host UI. It never enters the
    /// tool's output.
    pub(super) fn keep_archive_undo(&self, token: Option<String>) {
        self.trusted.borrow_mut().archive_undo_token = token;
    }

    /// Keeps sampled email ids for a category-based `mail_archive` step.
    pub(super) fn keep_archive_email_ids(&self, ids: Vec<String>) {
        self.trusted.borrow_mut().archive_email_ids = ids;
    }

    /// Keeps the set-aside undo token for the host UI. It never enters the
    /// tool's output.
    pub(super) fn keep_set_aside_undo(&self, token: Option<String>) {
        self.trusted.borrow_mut().set_aside_undo_token = token;
    }

    /// Keeps the snooze undo token for the host UI.
    pub(super) fn keep_snooze_undo(&self, token: Option<String>) {
        self.trusted.borrow_mut().snooze_undo_token = token;
    }

    /// Keeps the watch-for-reply undo token for the host UI.
    pub(super) fn keep_watch_reply_undo(&self, token: Option<String>) {
        self.trusted.borrow_mut().watch_reply_undo_token = token;
    }

    /// Keeps the combined undo payload for `reminders_dismiss`.
    pub(super) fn keep_reminders_dismiss_undo(&self, undo: super::trusted::RemindersDismissUndo) {
        self.trusted.borrow_mut().reminders_dismiss_undo = Some(undo);
    }

    /// Keeps the move undo payload for `mail_move`.
    pub(super) fn keep_move_undo(&self, undo: super::trusted::MoveUndo) {
        self.trusted.borrow_mut().move_undo = Some(undo);
    }

    /// Keeps a message's flags from before the call, for the host UI's undo.
    pub(super) fn keep_previous_flags(&self, flags: PreviousFlags) {
        self.trusted.borrow_mut().previous_flags.push(flags);
    }

    /// Keeps inverse tag edits for the host UI's undo.
    pub(super) fn keep_tag_restores(&self, restores: Vec<super::trusted::PreviousEmailTags>) {
        self.trusted.borrow_mut().tag_restores = restores;
    }

    /// Keeps prior per-message manual category overrides for the host UI's undo.
    pub(super) fn keep_category_restores(
        &self,
        restores: Vec<crate::PreviousEmailCategoryOverride>,
    ) {
        self.trusted.borrow_mut().category_restores = restores;
    }

    /// Keeps prior action-item statuses for the host UI's undo.
    pub(super) fn keep_action_item_restores(
        &self,
        restores: Vec<super::trusted::PreviousActionItemStatus>,
    ) {
        self.trusted.borrow_mut().action_item_restores = restores;
    }

    /// Records an account or email id for the call log.
    pub fn note_resource(&self, id: &str) {
        let mut resources = self.resources.borrow_mut();
        if resources.len() < 128 && !resources.iter().any(|r| r == id) {
            resources.push(id.chars().take(64).collect());
        }
    }

    /// Fails like a missing resource when the account is out of scope.
    pub fn require_account(&self, account_id: &str) -> Result<(), ToolError> {
        if self.ctx.grant.accounts.permits(account_id) {
            Ok(())
        } else {
            Err(ToolError::new(ToolErrorCode::NotFound))
        }
    }

    /// Records a queued move/trash batch strictly for the calling `Principal::LocalMcp` session.
    pub(super) fn record_mcp_undo_batch(
        &self,
        batch_id: &str,
        kind: McpUndoKind,
        account_ids: Vec<String>,
    ) {
        if let super::Principal::LocalMcp { connection_id, .. } = &self.ctx.principal {
            self.mcp_undo.record(
                connection_id.clone(),
                batch_id.to_owned(),
                kind,
                account_ids,
            );
        }
    }

    /// Atomically claims a recorded undo batch belonging to the calling `Principal::LocalMcp` session.
    pub(super) fn take_mcp_undo_batch(&self, batch_id: &str) -> Option<McpUndoEntry> {
        let super::Principal::LocalMcp { connection_id, .. } = &self.ctx.principal else {
            return None;
        };
        self.mcp_undo.take(connection_id, batch_id)
    }

    /// Re-inserts a claimed undo batch when pre-checks or a transient error aborted the undo.
    pub(super) fn restore_mcp_undo_batch(&self, entry: McpUndoEntry) {
        if matches!(self.ctx.principal, super::Principal::LocalMcp { .. }) {
            self.mcp_undo.restore(entry);
        }
    }
}

type UiOpener = dyn Fn(&str, &str) -> Result<(), ToolError> + Send + Sync;

type Erased = Box<dyn Fn(&ToolCall<'_>, Value) -> Result<Value, ToolError> + Send + Sync>;

struct Entry {
    spec: ToolSpec,
    run: Erased,
}

/// The tool registry shared by every host. Calls are synchronous and block
/// on storage like [`MailxCore`]; async hosts must use `spawn_blocking`.
pub struct Tools {
    core: MailxCore,
    default_account: Arc<dyn Fn() -> String + Send + Sync>,
    locale: Arc<dyn Fn() -> crate::SupportedLocale + Send + Sync>,
    undo_send_seconds: Arc<dyn Fn() -> Result<u32, ToolError> + Send + Sync>,
    draft_open: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    read_mail_html: Arc<dyn Fn() -> bool + Send + Sync>,
    ui_opener: Arc<UiOpener>,
    draft_opener: Arc<UiOpener>,
    attachment_export_dir: Option<PathBuf>,
    audit: Arc<dyn ToolAudit>,
    mcp_undo: McpUndoRegistry,
    entries: Vec<Entry>,
}

impl Tools {
    /// Returns the underlying [`MailxCore`] so MCP adapters can resolve
    /// read-pool account scope against configured exclusions.
    pub fn core(&self) -> &MailxCore {
        &self.core
    }

    /// Drops all in-memory MCP undo handles (called when MCP is turned off so
    /// restarting MCP starts with a clean undo registry).
    pub fn clear_mcp_undo_batches(&self) {
        self.mcp_undo.clear();
    }

    /// `default_account` reads the host's `compose.defaultAccountId` at call
    /// time. Registers the built-in tools.
    pub fn new(
        core: MailxCore,
        default_account: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        let mut tools = Self {
            core,
            default_account: Arc::new(default_account),
            locale: Arc::new(crate::SupportedLocale::default),
            undo_send_seconds: Arc::new(|| Ok(0)),
            draft_open: Arc::new(|_| false),
            read_mail_html: Arc::new(|| false),
            ui_opener: Arc::new(|_, _| Err(ToolError::new(ToolErrorCode::Unavailable))),
            draft_opener: Arc::new(|_, _| Err(ToolError::new(ToolErrorCode::Unavailable))),
            attachment_export_dir: None,
            audit: Arc::new(NoAudit),
            mcp_undo: McpUndoRegistry::default(),
            entries: Vec::new(),
        };
        super::accounts::register(&mut tools);
        super::mail::register(&mut tools);
        super::drafts::register(&mut tools);
        super::organize::register(&mut tools);
        super::reminders::register(&mut tools);
        super::rules::register(&mut tools);
        super::sending::register(&mut tools);
        super::attachments::register(&mut tools);
        super::ui::register(&mut tools);
        super::discovery::register(&mut tools);
        super::attachments::register_exports(&mut tools);
        super::help::register(&mut tools);
        tools
    }

    /// The host-controlled directory for explicitly exported attachments.
    pub fn with_attachment_export_dir(mut self, directory: PathBuf) -> Self {
        self.attachment_export_dir = Some(directory);
        self
    }

    /// Removes host-filesystem export tools and clears any export directory for
    /// multi-tenant hosted `mailx-server` runtimes.
    pub fn without_local_filesystem(mut self) -> Self {
        self.attachment_export_dir = None;
        self.entries
            .retain(|entry| entry.spec.id != "mail_save_attachment");
        self
    }

    /// Host setting read on each send. A settings failure must not bypass
    /// the user's configured undo window.
    pub fn with_undo_send_seconds(
        mut self,
        read: impl Fn() -> Result<u32, ToolError> + Send + Sync + 'static,
    ) -> Self {
        self.undo_send_seconds = Arc::new(read);
        self
    }

    /// Host-supplied UI locale for generated draft text (quote headers,
    /// subject prefixes), read at call time. Defaults to English.
    pub fn with_locale(
        mut self,
        locale: impl Fn() -> crate::SupportedLocale + Send + Sync + 'static,
    ) -> Self {
        self.locale = Arc::new(locale);
        self
    }

    /// Whether `mail_read` may return the message's HTML structure to the
    /// built-in agent (the user's setting), read at call time. Defaults to
    /// false. MCP clients never get it: their consent is not this setting.
    pub fn with_read_mail_html(mut self, read: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.read_mail_html = Arc::new(read);
        self
    }

    /// Host check for drafts currently open in an editor window, read at
    /// call time. Defaults to "never open". Editing and sending refuse open
    /// drafts.
    pub fn with_draft_open_check(
        mut self,
        check: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.draft_open = Arc::new(check);
        self
    }

    /// Host hook that brings the UI to the front and opens one message
    /// (`account_id`, `email_id`). Defaults to `unavailable`.
    pub fn with_ui_opener(
        mut self,
        opener: impl Fn(&str, &str) -> Result<(), ToolError> + Send + Sync + 'static,
    ) -> Self {
        self.ui_opener = Arc::new(opener);
        self
    }

    /// Host hook to open or focus an existing draft, without sending it.
    pub fn with_draft_opener(
        mut self,
        opener: impl Fn(&str, &str) -> Result<(), ToolError> + Send + Sync + 'static,
    ) -> Self {
        self.draft_opener = Arc::new(opener);
        self
    }

    /// Sends one record per call to `audit`.
    pub fn with_audit(mut self, audit: Arc<dyn ToolAudit>) -> Self {
        self.audit = audit;
        self
    }

    /// Adds or replaces a tool. Handlers get typed, already validated JSON
    /// input; they must enforce account scope through [`ToolCall`].
    pub fn register<I, O>(
        &mut self,
        spec: ToolSpec,
        handler: impl Fn(&ToolCall<'_>, I) -> Result<O, ToolError> + Send + Sync + 'static,
    ) where
        I: DeserializeOwned,
        O: Serialize,
    {
        let run: Erased = Box::new(move |call, input| {
            let input: I = serde_json::from_value(input).map_err(|_| {
                ToolError::invalid("input", "does not match the tool's input schema")
            })?;
            let output = handler(call, input)?;
            serde_json::to_value(output).map_err(|_| ToolError::new(ToolErrorCode::Internal))
        });
        self.entries.retain(|e| e.spec.id != spec.id);
        self.entries.push(Entry { spec, run });
    }

    /// Tools the audience can see, in registration order.
    pub fn list(&self, audience: Audience) -> Vec<ToolDescriptor> {
        self.entries
            .iter()
            .filter_map(|e| describe(&e.spec, audience))
            .collect()
    }

    /// Like [`Tools::list`], also hiding tools the grant cannot use.
    pub fn list_for(&self, ctx: &RequestContext) -> Vec<ToolDescriptor> {
        self.entries
            .iter()
            .filter(|e| e.spec.required_actions.iter().all(|a| ctx.grant.allows(*a)))
            .filter_map(|e| describe(&e.spec, ctx.principal.audience()))
            .collect()
    }

    /// Runs one tool. Visibility, actions and input are checked on every
    /// call; nothing about authorization is cached.
    pub fn call(
        &self,
        ctx: &RequestContext,
        tool_id: &str,
        input: Value,
    ) -> Result<Value, ToolError> {
        self.call_traced(ctx, tool_id, input).0
    }

    /// Like [`Tools::call`], also returning what only the trusted host UI may
    /// see (undo data). The model must never be shown it.
    pub fn call_traced(
        &self,
        ctx: &RequestContext,
        tool_id: &str,
        input: Value,
    ) -> (Result<Value, ToolError>, TrustedOutput) {
        let (result, resources, trusted) = self.dispatch(ctx, tool_id, input);
        self.audit.record(&ToolCallRecord {
            request_id: ctx.request_id.clone(),
            principal_kind: ctx.principal.kind(),
            principal_id: ctx.principal.id().to_owned(),
            client_name: match &ctx.principal {
                super::Principal::LocalMcp { client_name, .. } => {
                    client_name.as_ref().map(|n| n.chars().take(64).collect())
                }
                _ => None,
            },
            tool_id: tool_id.chars().take(64).collect(),
            resource_ids: resources,
            error: result.as_ref().err().map(|e| e.code),
        });
        (result, trusted)
    }

    fn dispatch(
        &self,
        ctx: &RequestContext,
        tool_id: &str,
        input: Value,
    ) -> (Result<Value, ToolError>, Vec<String>, TrustedOutput) {
        let audience = ctx.principal.audience();
        let Some((entry, policy)) = self
            .entries
            .iter()
            .find(|e| e.spec.id == tool_id)
            .and_then(|e| e.spec.policy_for(audience).map(|p| (e, p)))
        else {
            return (
                Err(ToolError::new(ToolErrorCode::UnknownTool)),
                Vec::new(),
                TrustedOutput::default(),
            );
        };
        if !entry
            .spec
            .required_actions
            .iter()
            .all(|a| ctx.grant.allows(*a))
        {
            return (
                Err(ToolError::new(ToolErrorCode::NotPermitted)),
                Vec::new(),
                TrustedOutput::default(),
            );
        }
        // What `mail_help` may list: this caller's tools, in listed order.
        let catalog = self
            .entries
            .iter()
            .filter(|e| e.spec.is_visible_to(audience))
            .filter(|e| {
                e.spec
                    .required_actions
                    .iter()
                    .all(|action| ctx.grant.allows(*action))
            })
            .map(|e| CatalogTool {
                id: e.spec.id,
                title: e.spec.title,
                summary: e.spec.summary(),
                input_schema: &e.spec.input_schema,
            })
            .collect();
        // Hosts may send null for a tool without arguments.
        let input = if input.is_null() {
            Value::Object(Default::default())
        } else {
            input
        };
        let call = ToolCall {
            core: &self.core,
            ctx,
            policy,
            default_account: &*self.default_account,
            locale: &*self.locale,
            undo_send_seconds: &*self.undo_send_seconds,
            draft_open: &*self.draft_open,
            read_mail_html: &*self.read_mail_html,
            ui_opener: &*self.ui_opener,
            draft_opener: &*self.draft_opener,
            attachment_export_dir: self.attachment_export_dir.as_deref(),
            mcp_undo: &self.mcp_undo,
            resources: RefCell::new(Vec::new()),
            trusted: RefCell::default(),
            catalog,
        };
        let result = (entry.run)(&call, input);
        (
            result,
            call.resources.into_inner(),
            call.trusted.into_inner(),
        )
    }
}

fn describe(spec: &ToolSpec, audience: Audience) -> Option<ToolDescriptor> {
    let limits = spec.policy_for(audience)?;
    Some(ToolDescriptor {
        id: spec.id,
        title: spec.title,
        description: spec.description,
        input_schema: spec.input_schema.clone(),
        output_schema: spec.output_schema.clone(),
        annotations: spec.annotations,
        required_actions: spec.required_actions.clone(),
        limits,
    })
}
