//! The built-in mail assistant: runs (a Now summary, or one chat message)
//! that talk to the user's model and, for chats, use the same tool layer as
//! local MCP. Design: `docs/ai-runtime/README.md`; permissions:
//! `docs/architecture/ai-permissions.md`.
//!
//! Hosts construct an [`Assistant`] next to the core and forward its
//! [`CoreEvent::Assistant`](crate::CoreEvent) events. Runs and cached summaries
//! are in memory and vanish with the process. Chat conversations are also
//! saved to local storage unless the user turned that off (`history`); a saved
//! one can be listed, shown, continued, and deleted.
//!
//! **Consent** is enforced here. A run only starts when
//! `assistant.consented` equals the binding (connection id and normalized base
//! URL) of the model the assistant would use now. Otherwise [`Assistant::start`]
//! returns a run in `awaitingConsent` that already ended and sent nothing; the
//! interface asks the user, calls [`Assistant::grant_consent`] and starts
//! again. Changing the connection or its address makes the comparison fail
//! with no extra bookkeeping, and the loop re-checks before every model
//! request, so a revocation also stops runs that are already going.
mod action_items;
mod agent;
mod briefing;
mod compact;
mod compose;
mod confirm;
mod contact_signature;
mod conversations;
mod email_summary;
mod history;
mod policy;
mod prompt;
mod rule_draft;
mod runs;
mod summary;
#[cfg(test)]
mod tests;
mod types;
mod view;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use crate::{
    AppError, CoreEvent, ErrorCode, MailOverviewQuery, MailxCore, SupportedLocale,
    accounts::AccountService,
    ai::AiModelTarget,
    app::AiService,
    events::Events,
    settings::{AiConsent, AssistantSettings, SettingsStore},
    tools::Tools,
};
use conversations::Conversations;
pub use rule_draft::{
    AiMailRuleCurrentForm, AiMailRuleDraftRequest, AiMailRuleDraftResult, AiMailRuleGeneratedDraft,
    MAX_RULE_AI_INSTRUCTION_CHARS,
};
use runs::Runs;
use summary::SummaryCache;
pub use types::{
    ActionItemStatusRestore, AssistantEvent, AssistantEventKind, AssistantPurpose,
    CachedEmailActionItems, CachedEmailSummary, ChatContext, ChatTurn, ChatTurnConfirmation,
    ChatTurnReasoning, ChatTurnTool, ComposeAssistState, ComposeTask, ConfirmAction,
    ConfirmAttachment, ConfirmCategoryChange, ConfirmCategoryWarning, ConfirmDraftChange,
    ConfirmOutcome, ConfirmRuleActions, ConfirmRuleChange, ConfirmRuleWarning,
    ConfirmTemplateChange, ConfirmWarning, ConfirmationDetails, ConfirmationRequest,
    ConversationChange, ConversationDetail, ConversationList, ConversationSummary,
    ConversationsChanged, DEFAULT_CONVERSATION_PAGE, FinishedReason, FlagRestore,
    MAX_COMPOSE_INSTRUCTION_CHARS, MAX_COMPOSE_TEXT_CHARS, MAX_CONTEXT_EMAILS,
    MAX_CONVERSATION_PAGE, MAX_MESSAGE_CHARS, Occasion, OrganizeChange, PendingConfirmation,
    RewriteStyle, RunKind, RunKindTag, RunReasoning, RunSnapshot, RunState, StartRun, TagRestore,
    ToolActivity, ToolActivitySummary, ToolStatus, ToolUndo, TurnState,
};

/// The built-in assistant. Cheap to clone; clones share their runs.
#[derive(Clone)]
pub struct Assistant {
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    core: MailxCore,
    ai: Arc<AiService>,
    settings: Arc<SettingsStore>,
    tools: Arc<Tools>,
    runs: Runs,
    conversations: Arc<Conversations>,
    summaries: SummaryCache,
    confirmation_timeout_ms: AtomicU64,
    pub(crate) allow_local_files: AtomicBool,
    events: Events,
    /// Saving a conversation and deleting one never overlap, so a save in
    /// flight cannot bring a deleted conversation back.
    save_gate: tokio::sync::Mutex<()>,
}

/// What a run needs, resolved from the settings at one moment.
pub(crate) struct Ready {
    pub settings: AssistantSettings,
    pub target: AiModelTarget,
    pub locale: SupportedLocale,
}

pub(crate) enum Gate {
    Ready(Box<Ready>),
    NeedsConsent,
}

impl Inner {
    /// Runs `f` on a blocking thread with the account service (and so the
    /// local database).
    pub(crate) async fn with_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut AccountService) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let core = self.core.clone();
        tokio::task::spawn_blocking(move || f(&mut *core.accounts()?))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    /// Runs a read-only closure on a blocking thread using the WAL reader pool,
    /// avoiding contention with the primary writer lock.
    pub(crate) async fn with_read_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&AccountService) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let core = self.core.clone();
        tokio::task::spawn_blocking(move || f(&*core.read_accounts()?))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))?
    }

    pub(crate) fn confirmation_timeout(&self) -> Duration {
        Duration::from_millis(self.confirmation_timeout_ms.load(Ordering::Relaxed))
    }

    /// Checks the switch, finds the model and compares the consent for `purpose`.
    /// Reads only settings until the consent matches.
    pub(crate) async fn gate(&self, purpose: AssistantPurpose) -> Result<Gate, AppError> {
        let snapshot = self.settings.get()?;
        let settings = snapshot.settings.assistant;
        if !settings.enabled {
            return Err(AppError::new(ErrorCode::AssistantDisabled));
        }
        let binding = match purpose {
            AssistantPurpose::Chat => self.ai.assistant_binding().await?,
            AssistantPurpose::Summary => self.ai.summary_binding().await?,
        }
        .ok_or_else(|| AppError::new(ErrorCode::AiNotConfigured))?;
        let consented = match purpose {
            AssistantPurpose::Chat => settings.consented.as_ref() == Some(&binding),
            AssistantPurpose::Summary => {
                settings.consented.as_ref() == Some(&binding)
                    || settings.summary_consented.as_ref() == Some(&binding)
            }
        };
        if !consented {
            return Ok(Gate::NeedsConsent);
        }
        let target = match purpose {
            AssistantPurpose::Chat => self.ai.assistant_target().await?,
            AssistantPurpose::Summary => self.ai.summary_target().await?,
        };
        Ok(Gate::Ready(Box::new(Ready {
            settings,
            target,
            locale: snapshot.effective_locale,
        })))
    }
}

impl Assistant {
    /// `tools` is the same registry local MCP uses; the assistant sees the
    /// tools visible to `Audience::BuiltinAgent`.
    pub fn new(
        core: MailxCore,
        ai: Arc<AiService>,
        settings: Arc<SettingsStore>,
        tools: Tools,
        events: Events,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                core,
                ai,
                settings,
                tools: Arc::new(tools),
                runs: Runs::new(events.clone()),
                conversations: Arc::new(Conversations::default()),
                summaries: SummaryCache::default(),
                confirmation_timeout_ms: AtomicU64::new(
                    u64::try_from(agent::CONFIRMATION_TIMEOUT.as_millis()).unwrap_or(u64::MAX),
                ),
                allow_local_files: AtomicBool::new(true),
                events,
                save_gate: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// Disables `files:read` tool grants for hosted multi-tenant `mailx-server` runtimes.
    pub fn without_local_files(self) -> Self {
        self.inner.allow_local_files.store(false, Ordering::Release);
        self
    }

    /// Starts a run and returns its snapshot at that moment; later changes
    /// arrive as events (and as newer snapshots).
    ///
    /// Errors: `AssistantDisabled`, `AiNotConfigured`, `AssistantBusy` (two
    /// runs are active, or the conversation already has one), `NotFound` (an
    /// unknown conversation) and `Validation` (the request itself). A missing
    /// consent is not an error: the snapshot is `awaitingConsent`. A Now
    /// summary found in the cache is returned as `completed` at once, unless
    /// the request is `fresh`.
    pub async fn start(&self, request: StartRun) -> Result<RunSnapshot, AppError> {
        let inner = &self.inner;
        let message = match &request.kind {
            RunKind::Chat {
                message,
                context,
                regenerate,
                continuation,
                edit,
                conversation_id,
                ..
            } => {
                let message = message.trim();
                let redoing = [
                    continuation.unwrap_or(false),
                    regenerate.unwrap_or(false),
                    edit.is_some(),
                ];
                if redoing.iter().filter(|on| **on).count() > 1 {
                    return Err(AppError::validation("edit"));
                }
                if edit.is_some() && conversation_id.is_none() {
                    return Err(AppError::validation("conversationId"));
                }
                // Going on with or redoing a reply says nothing itself: it needs the
                // conversation, and no words of its own.
                let again = continuation.unwrap_or(false) || regenerate.unwrap_or(false);
                if again {
                    if !message.is_empty() {
                        return Err(AppError::validation("message"));
                    }
                    if conversation_id.is_none() {
                        return Err(AppError::validation("conversationId"));
                    }
                } else if message.is_empty() || message.chars().count() > MAX_MESSAGE_CHARS {
                    return Err(AppError::validation("message"));
                }
                if context
                    .as_ref()
                    .is_some_and(|context| !view::valid(context))
                {
                    return Err(AppError::validation("context"));
                }
                Some(message.to_owned())
            }
            RunKind::EmailSummary { email_id, .. } => {
                if !email_summary::valid_id(email_id) {
                    return Err(AppError::validation("emailId"));
                }
                None
            }
            RunKind::ComposeAssist { draft_id, task } => {
                compose::valid(draft_id, task)?;
                None
            }
            RunKind::ExtractActionItems { email_id, .. } => {
                if !action_items::valid_id(email_id) {
                    return Err(AppError::validation("emailId"));
                }
                None
            }
            RunKind::NowSummary { .. } | RunKind::NowBriefing { .. } => None,
        };
        let tag = match request.kind {
            RunKind::NowSummary { .. } => RunKindTag::NowSummary,
            RunKind::NowBriefing { .. } => RunKindTag::NowBriefing,
            RunKind::Chat { .. } => RunKindTag::Chat,
            RunKind::EmailSummary { .. } => RunKindTag::EmailSummary,
            RunKind::ComposeAssist { .. } => RunKindTag::ComposeAssist,
            RunKind::ExtractActionItems { .. } => RunKindTag::ExtractActionItems,
        };
        let draft_scope = match &request.kind {
            RunKind::ComposeAssist { draft_id, .. } => Some(draft_id.clone()),
            _ => None,
        };
        let purpose = match tag {
            RunKindTag::Chat => AssistantPurpose::Chat,
            RunKindTag::NowSummary
            | RunKindTag::NowBriefing
            | RunKindTag::EmailSummary
            | RunKindTag::ComposeAssist
            | RunKindTag::ExtractActionItems => AssistantPurpose::Summary,
        };
        let ready = match inner.gate(purpose).await? {
            Gate::Ready(ready) => ready,
            Gate::NeedsConsent => {
                let conversation_id = match &request.kind {
                    RunKind::Chat {
                        conversation_id, ..
                    } => conversation_id.clone(),
                    RunKind::NowSummary { .. }
                    | RunKind::NowBriefing { .. }
                    | RunKind::EmailSummary { .. }
                    | RunKind::ComposeAssist { .. }
                    | RunKind::ExtractActionItems { .. } => None,
                };
                let id = inner.runs.create_for_draft(
                    tag,
                    conversation_id,
                    RunState::AwaitingConsent,
                    draft_scope,
                )?;
                return inner.runs.snapshot(&id);
            }
        };
        match request.kind {
            RunKind::NowSummary {
                since,
                day_starts,
                account_ids,
                fresh,
                occasion,
            } => {
                self.start_summary(*ready, since, day_starts, account_ids, fresh, occasion)
                    .await
            }
            RunKind::NowBriefing {
                since,
                day_starts,
                account_ids,
                fresh,
                occasion,
            } => {
                self.start_briefing(*ready, since, day_starts, account_ids, fresh, occasion)
                    .await
            }
            RunKind::EmailSummary {
                email_id,
                style,
                language,
                fresh,
            } => {
                self.start_email_summary(*ready, &email_id, style, language, fresh.unwrap_or(false))
                    .await
            }
            RunKind::ComposeAssist { draft_id, task } => {
                self.start_compose(*ready, &draft_id, &task).await
            }
            RunKind::ExtractActionItems {
                email_id,
                time_zone,
                fresh,
            } => {
                self.start_extract_action_items(
                    *ready,
                    &email_id,
                    time_zone.as_deref(),
                    fresh.unwrap_or(false),
                )
                .await
            }
            RunKind::Chat {
                conversation_id,
                context,
                regenerate,
                continuation,
                edit,
                time_zone,
                ..
            } => {
                let message = message.unwrap_or_default();
                let continuing = continuation.unwrap_or(false);
                if let Some(id) = conversation_id.as_deref() {
                    self.ensure_loaded(id).await?;
                }
                let (conversation, history) = match (
                    regenerate.unwrap_or(false),
                    continuing,
                    edit,
                    conversation_id.as_deref(),
                ) {
                    (true, _, _, Some(id)) => inner.conversations.begin_regenerate(id)?,
                    (_, true, _, Some(id)) => inner.conversations.begin_continue(id)?,
                    (_, _, Some(index), Some(id)) => inner.conversations.begin_edit(
                        id,
                        usize::try_from(index).map_err(|_| AppError::validation("edit"))?,
                        message,
                    )?,
                    _ => inner
                        .conversations
                        .begin(conversation_id.as_deref(), message)?,
                };
                let run_id = match inner.runs.create(
                    RunKindTag::Chat,
                    Some(conversation.id.clone()),
                    RunState::Running,
                ) {
                    Ok(id) => id,
                    Err(error) => {
                        conversation.rollback();
                        return Err(error);
                    }
                };
                if ready.target.tool_call == Some(false) {
                    inner.runs.set_no_tools(&run_id);
                }
                let task = tokio::spawn(agent::chat(
                    inner.clone(),
                    run_id.clone(),
                    conversation,
                    history,
                    context,
                    continuing,
                    time_zone,
                ));
                inner.runs.set_abort(&run_id, task.abort_handle());
                inner.runs.snapshot(&run_id)
            }
        }
    }

    /// Makes sure a conversation the user continues is in memory: a saved one
    /// is read from storage; one that was removed there since (its account
    /// was deleted) is `NotFound`.
    async fn ensure_loaded(&self, id: &str) -> Result<(), AppError> {
        let inner = &self.inner;
        match inner.conversations.saved_state(id) {
            Some(false) => return Ok(()),
            Some(true) => {
                let owned = id.to_owned();
                if inner
                    .with_store(move |service| service.assistant_chat_exists(&owned))
                    .await?
                {
                    return Ok(());
                }
                inner.conversations.remove_idle(id);
                return Err(AppError::new(ErrorCode::NotFound));
            }
            None => {}
        }
        let owned = id.to_owned();
        let stored = inner
            .with_store(move |service| service.assistant_chat_get(&owned))
            .await?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        inner
            .conversations
            .insert_loaded(id, history::load(&stored.rows)?)
    }

    /// Saved conversations, newest first. `limit` is 1 to
    /// [`MAX_CONVERSATION_PAGE`] (default [`DEFAULT_CONVERSATION_PAGE`]);
    /// `cursor` is the previous page's `nextCursor`.
    ///
    /// Errors: `Validation` (`limit`, `cursor`).
    pub async fn list_conversations(
        &self,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<ConversationList, AppError> {
        let limit = limit.unwrap_or(DEFAULT_CONVERSATION_PAGE);
        if limit == 0 || limit > MAX_CONVERSATION_PAGE {
            return Err(AppError::validation("limit"));
        }
        let after = cursor
            .as_deref()
            .map(|cursor| {
                cursor
                    .split_once('|')
                    .map(|(at, id)| (at.to_owned(), id.to_owned()))
                    .ok_or_else(|| AppError::validation("cursor"))
            })
            .transpose()?;
        let wanted = limit as usize;
        let mut found = self
            .inner
            .with_store(move |service| {
                service.assistant_chat_list(
                    wanted + 1,
                    after.as_ref().map(|(at, id)| (at.as_str(), id.as_str())),
                )
            })
            .await?;
        let more = found.len() > wanted;
        found.truncate(wanted);
        let next_cursor = more
            .then(|| {
                found
                    .last()
                    .map(|last| format!("{}|{}", last.updated_at, last.id))
            })
            .flatten();
        Ok(ConversationList {
            items: found
                .into_iter()
                .map(|stored| ConversationSummary {
                    id: stored.id,
                    title: stored.title,
                    updated_at: stored.updated_at,
                    message_count: stored.message_count,
                })
                .collect(),
            next_cursor,
        })
    }

    /// A saved conversation as turns the interface can show. `NotFound` for
    /// an unknown id.
    pub async fn mail_conversation(&self, id: &str) -> Result<ConversationDetail, AppError> {
        let owned = id.to_owned();
        let stored = self
            .inner
            .with_store(move |service| service.assistant_chat_get(&owned))
            .await?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        Ok(ConversationDetail {
            turns: history::turns(&stored.rows),
            id: stored.id,
            title: stored.title,
            created_at: stored.created_at,
            updated_at: stored.updated_at,
        })
    }

    /// Deletes a conversation, saved and in memory. A run that is using it is
    /// canceled. `NotFound` for an unknown id.
    pub async fn delete_conversation(&self, id: &str) -> Result<(), AppError> {
        let inner = &self.inner;
        let _gate = inner.save_gate.lock().await;
        inner.runs.cancel_conversation(id);
        let in_memory = inner.conversations.remove(id);
        let owned = id.to_owned();
        let stored = inner
            .with_store(move |service| service.assistant_chat_delete(&owned))
            .await?;
        if !in_memory && !stored {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        inner.events.emit(&CoreEvent::AssistantConversationsChanged(
            ConversationsChanged {
                conversation_id: Some(id.to_owned()),
                change: ConversationChange::Deleted,
            },
        ));
        Ok(())
    }

    /// Deletes every conversation, saved and in memory, and cancels the chat
    /// runs that are going.
    pub async fn clear_conversations(&self) -> Result<(), AppError> {
        let inner = &self.inner;
        let _gate = inner.save_gate.lock().await;
        inner.runs.cancel_chats();
        inner.conversations.clear();
        inner
            .with_store(|service| service.assistant_chat_clear())
            .await?;
        inner.events.emit(&CoreEvent::AssistantConversationsChanged(
            ConversationsChanged {
                conversation_id: None,
                change: ConversationChange::Cleared,
            },
        ));
        Ok(())
    }

    async fn start_summary(
        &self,
        ready: Ready,
        since: Option<String>,
        day_starts: Option<Vec<String>>,
        account_ids: Option<Vec<String>>,
        fresh: bool,
        occasion: Option<Occasion>,
    ) -> Result<RunSnapshot, AppError> {
        let inner = &self.inner;
        let scoped_ids = match account_ids {
            Some(ids) => {
                for id in &ids {
                    crate::accounts::validate_uuid(id, "accountIds")?;
                }
                let mut filtered: Vec<String> = ids
                    .into_iter()
                    .filter(|id| !ready.settings.excluded_accounts.contains(id))
                    .collect();
                filtered.sort();
                filtered.dedup();
                if filtered.is_empty() {
                    return Err(AppError::new(ErrorCode::AssistantDisabled));
                }
                Some(filtered)
            }
            None => None,
        };
        let query = MailOverviewQuery {
            since: since.clone(),
            day_starts,
            account_ids: scoped_ids.clone(),
        };
        let core = inner.core.clone();
        let overview = tokio::task::spawn_blocking(move || core.mail_overview(&query))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let hidden: &[String] = if scoped_ids.is_some() {
            &[]
        } else {
            &ready.settings.excluded_accounts
        };
        let input = summary::build_input(&overview, hidden, since.as_deref(), occasion);
        // The key is made from the facts alone (plus explicit profile scope when
        // scoped): the lines shown lately are added when the model is asked, and
        // must not change what is cached.
        let key = SummaryCache::key_scoped(
            &input,
            scoped_ids.as_deref(),
            &ready.target.model_id,
            ready.locale,
        );
        // A refresh asks the model again; its answer replaces the cached one.
        if !fresh && let Some((text, completed_at)) = inner.summaries.get(&key) {
            return Ok(inner
                .runs
                .create_completed(RunKindTag::NowSummary, text, completed_at));
        }
        let run_id = inner
            .runs
            .create(RunKindTag::NowSummary, None, RunState::Running)?;
        let task = tokio::spawn(agent::summary(inner.clone(), run_id.clone(), input, key));
        inner.runs.set_abort(&run_id, task.abort_handle());
        inner.runs.snapshot(&run_id)
    }

    async fn start_briefing(
        &self,
        ready: Ready,
        since: Option<String>,
        day_starts: Option<Vec<String>>,
        account_ids: Option<Vec<String>>,
        fresh: bool,
        occasion: Option<Occasion>,
    ) -> Result<RunSnapshot, AppError> {
        let inner = &self.inner;
        let scoped_ids = match account_ids {
            Some(ids) => {
                for id in &ids {
                    crate::accounts::validate_uuid(id, "accountIds")?;
                }
                let mut filtered: Vec<String> = ids
                    .into_iter()
                    .filter(|id| !ready.settings.excluded_accounts.contains(id))
                    .collect();
                filtered.sort();
                filtered.dedup();
                if filtered.is_empty() {
                    return Err(AppError::new(ErrorCode::AssistantDisabled));
                }
                Some(filtered)
            }
            None => None,
        };
        let query = MailOverviewQuery {
            since: since.clone(),
            day_starts,
            account_ids: scoped_ids.clone(),
        };
        let core = inner.core.clone();
        let overview = tokio::task::spawn_blocking(move || core.mail_overview(&query))
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??;
        let hidden: &[String] = if scoped_ids.is_some() {
            &[]
        } else {
            &ready.settings.excluded_accounts
        };
        let input = briefing::build_input(&overview, hidden, since.as_deref(), occasion);
        let key = SummaryCache::key_namespaced(
            "briefing",
            prompt::BRIEFING_PROMPT_VERSION,
            &input,
            scoped_ids.as_deref(),
            &ready.target.model_id,
            ready.locale,
        );
        if !fresh && let Some((text, completed_at)) = inner.summaries.get(&key) {
            return Ok(inner
                .runs
                .create_completed(RunKindTag::NowBriefing, text, completed_at));
        }
        let run_id = inner
            .runs
            .create(RunKindTag::NowBriefing, None, RunState::Running)?;
        let task = tokio::spawn(agent::briefing(inner.clone(), run_id.clone(), input, key));
        inner.runs.set_abort(&run_id, task.abort_handle());
        inner.runs.snapshot(&run_id)
    }

    async fn start_email_summary(
        &self,
        ready: Ready,
        email_id: &str,
        style: Option<crate::settings::SummaryStyle>,
        language: Option<crate::settings::SummaryLanguage>,
        fresh: bool,
    ) -> Result<RunSnapshot, AppError> {
        let inner = &self.inner;
        let style = style.unwrap_or(ready.settings.summary.style);
        let language = language.unwrap_or_else(|| ready.settings.summary.language.clone());
        let (language, language_name) = email_summary::resolve_language(&language, ready.locale);
        let source = email_summary::read(inner, &ready.settings, email_id).await?;
        if !fresh {
            let (key_id, sha) = (source.message_id.clone(), source.sha256.clone());
            let wanted = language.clone();
            let cached = inner
                .with_store(move |service| {
                    service.summary_get(
                        &crate::storage::summaries::SummaryKey {
                            message_id: &key_id,
                            source_sha256: &sha,
                            prompt_version: prompt::EMAIL_SUMMARY_PROMPT_VERSION,
                        },
                        Some((style.as_str(), &wanted)),
                    )
                })
                .await?;
            if let Some(found) = cached {
                return Ok(inner.runs.create_completed(
                    RunKindTag::EmailSummary,
                    found.text,
                    found.created_at,
                ));
            }
        }
        let run_id = inner
            .runs
            .create(RunKindTag::EmailSummary, None, RunState::Running)?;
        let task = tokio::spawn(agent::email_summary(
            inner.clone(),
            run_id.clone(),
            agent::EmailSummaryJob {
                source,
                style,
                language,
                language_name,
            },
        ));
        inner.runs.set_abort(&run_id, task.abort_handle());
        inner.runs.snapshot(&run_id)
    }

    async fn start_extract_action_items(
        &self,
        ready: Ready,
        email_id: &str,
        time_zone: Option<&str>,
        fresh: bool,
    ) -> Result<RunSnapshot, AppError> {
        let inner = &self.inner;
        let tz = action_items::normalize_time_zone(time_zone);
        let source = action_items::read(inner, &ready.settings, email_id, &tz).await?;
        if !fresh {
            let (key_id, sha) = (source.message_id.clone(), source.sha256.clone());
            let cached = inner
                .with_store(move |service| {
                    service.action_extraction_get(
                        &crate::storage::action_items::ActionExtractionKey {
                            message_id: &key_id,
                            source_sha256: &sha,
                            prompt_version: prompt::ACTION_ITEMS_PROMPT_VERSION,
                        },
                    )
                })
                .await?;
            if let Some(found) = cached {
                return Ok(inner.runs.create_completed(
                    RunKindTag::ExtractActionItems,
                    String::new(),
                    found.updated_at,
                ));
            }
        }
        let run_id = inner
            .runs
            .create(RunKindTag::ExtractActionItems, None, RunState::Running)?;
        let task = tokio::spawn(agent::extract_action_items(
            inner.clone(),
            run_id.clone(),
            agent::ActionItemsJob { source, fresh },
        ));
        inner.runs.set_abort(&run_id, task.abort_handle());
        inner.runs.snapshot(&run_id)
    }

    async fn start_compose(
        &self,
        ready: Ready,
        draft_id: &str,
        task: &ComposeTask,
    ) -> Result<RunSnapshot, AppError> {
        let inner = &self.inner;
        let input = compose::input(inner, &ready.settings, draft_id, task).await?;
        let code = match task {
            ComposeTask::Draft { language, .. } => language.as_deref(),
            ComposeTask::Rewrite {
                style: RewriteStyle::Translate { code },
                ..
            } => Some(code.as_str()),
            _ => None,
        };
        let language = code.and_then(crate::translate::provider::ai::language_name);
        let system = prompt::compose_system(task, language);
        let run_id = inner.runs.create_for_draft(
            RunKindTag::ComposeAssist,
            None,
            RunState::Running,
            Some(draft_id.to_owned()),
        )?;
        let task = tokio::spawn(agent::compose(inner.clone(), run_id.clone(), system, input));
        inner.runs.set_abort(&run_id, task.abort_handle());
        inner.runs.snapshot(&run_id)
    }

    /// Whether the composer can offer writing help: the assistant is on, a
    /// model is usable, and whether consent was given for it. Reads settings
    /// only.
    pub async fn compose_state(&self) -> Result<ComposeAssistState, AppError> {
        let inner = &self.inner;
        let settings = inner.settings.get()?.settings.assistant;
        let none = ComposeAssistState {
            usable: false,
            consented: false,
            service: String::new(),
        };
        if !settings.enabled {
            return Ok(none);
        }
        let Some((binding, service)) = inner.ai.summary_service().await? else {
            return Ok(none);
        };
        Ok(ComposeAssistState {
            usable: true,
            consented: settings.consented.as_ref() == Some(&binding)
                || settings.summary_consented.as_ref() == Some(&binding),
            service,
        })
    }

    /// The draft a compose run works on; `None` for any other run or an
    /// unknown id. The host checks it before a composer window may follow or
    /// stop the run.
    pub fn compose_run_draft(&self, run_id: &str) -> Option<String> {
        self.inner.runs.draft_of(run_id)
    }

    /// The newest summary kept for an email whose body has not changed since,
    /// of any style and language; `None` when there is none. Reads only local
    /// data, so no consent is needed, but the assistant must be on and the
    /// email in its accounts.
    ///
    /// Errors: `AssistantDisabled`, `Validation` (`emailId`), `NotFound` (gone
    /// or outside the assistant's accounts), `BodyNotCached`.
    pub async fn email_summary(
        &self,
        email_id: &str,
    ) -> Result<Option<CachedEmailSummary>, AppError> {
        if !email_summary::valid_id(email_id) {
            return Err(AppError::validation("emailId"));
        }
        let inner = &self.inner;
        let settings = inner.settings.get()?.settings.assistant;
        if !settings.enabled {
            return Err(AppError::new(ErrorCode::AssistantDisabled));
        }
        let source = email_summary::read(inner, &settings, email_id).await?;
        let found = inner
            .with_store(move |service| service.summary_get(&source.key(), None))
            .await?;
        Ok(found.and_then(|found| {
            let style = [
                crate::settings::SummaryStyle::Brief,
                crate::settings::SummaryStyle::Detailed,
                crate::settings::SummaryStyle::Points,
            ]
            .into_iter()
            .find(|style| style.as_str() == found.style)?;
            Some(CachedEmailSummary {
                style,
                language: found.language,
                text: found.text,
                created_at: found.created_at,
            })
        }))
    }

    /// Deletes every kept email summary and returns how many there were.
    pub async fn clear_email_summaries(&self) -> Result<u64, AppError> {
        self.inner
            .with_store(|service| service.summary_delete_all())
            .await
    }

    /// Reads cached L2 AI-extracted action items for `email_id` merged with
    /// local `added` / `dismissed` user states.
    pub async fn email_action_items(
        &self,
        email_id: &str,
        time_zone: Option<&str>,
    ) -> Result<Option<CachedEmailActionItems>, AppError> {
        if !action_items::valid_id(email_id) {
            return Err(AppError::validation("emailId"));
        }
        let inner = &self.inner;
        let settings = inner.settings.get()?.settings.assistant;
        if !settings.enabled {
            return Err(AppError::new(ErrorCode::AssistantDisabled));
        }
        let tz = action_items::normalize_time_zone(time_zone);
        let source = action_items::read(inner, &settings, email_id, &tz).await?;
        let found = inner
            .with_store(move |service| {
                let Some(mut extracted) = service.action_extraction_get(&source.key())? else {
                    return Ok(None);
                };
                let states = service.action_states_for_message(&source.message_id)?;
                for item in &mut extracted.items {
                    if let Some(status) = states.get(&item.id) {
                        item.status = *status;
                    }
                }
                Ok(Some(CachedEmailActionItems {
                    items: extracted.items,
                    updated_at: extracted.updated_at,
                }))
            })
            .await?;
        Ok(found)
    }

    /// Manually extracts contact signature fields (displayName, company, title, phone)
    /// from the newest permitted inbound email using the configured AI model.
    /// Enforces consent and `assistant.excluded_accounts` scope.
    pub async fn extract_contact_signature(
        &self,
        addresses: Vec<String>,
    ) -> Result<crate::AiContactSignatureResult, AppError> {
        if addresses.is_empty() || addresses.len() > crate::MAX_CONTACT_EMAILS {
            return Err(AppError::validation("addresses"));
        }
        let mut normalized = Vec::with_capacity(addresses.len());
        for raw in &addresses {
            let addr = crate::accounts::contacts::normalize_exact_sender_address(raw, "addresses")?;
            if !normalized.contains(&addr) {
                normalized.push(addr);
            }
        }
        contact_signature::extract(&self.inner, normalized).await
    }

    /// Generates a structured incoming mail rule form draft from a natural-language
    /// instruction (optionally refining current form fields). Enforces consent and
    /// `assistant.excluded_accounts` scope without reading inbox message bodies.
    pub async fn generate_mail_rule_draft(
        &self,
        request: AiMailRuleDraftRequest,
    ) -> Result<AiMailRuleDraftResult, AppError> {
        rule_draft::generate(&self.inner, request).await
    }

    /// Answers the confirmation a run is waiting on: `approved` runs the
    /// tool call with its original arguments, otherwise the model is told the
    /// user declined. Only the run's current request can be answered, once.
    ///
    /// Errors: `NotFound` (unknown run), `Conflict` (the run is not waiting,
    /// waits on a different request, or the request was already answered,
    /// canceled or timed out).
    pub fn respond(&self, run_id: &str, request_id: &str, approved: bool) -> Result<(), AppError> {
        self.respond_with_options(run_id, request_id, approved, false)
    }

    /// Answers the confirmation a run is waiting on with optional action flags
    /// (such as `run_rule_now` when approving `rules_upsert`).
    pub fn respond_with_options(
        &self,
        run_id: &str,
        request_id: &str,
        approved: bool,
        run_rule_now: bool,
    ) -> Result<(), AppError> {
        self.inner.runs.respond(
            run_id,
            request_id,
            runs::ConfirmAnswer {
                approved,
                run_rule_now,
            },
        )
    }

    /// Stops a run: its connection closes and it ends `canceled`. A run that
    /// already ended is left as it is. `NotFound` for an unknown id.
    pub fn cancel(&self, run_id: &str) -> Result<(), AppError> {
        self.inner.runs.cancel(run_id)
    }

    /// The run as it is now; finished runs stay for ten minutes (at most
    /// twenty). `NotFound` after that.
    pub fn snapshot(&self, run_id: &str) -> Result<RunSnapshot, AppError> {
        self.inner.runs.snapshot(run_id)
    }

    /// Records that the user agreed to send mail content to the connection of
    /// the model the assistant chat would use now, and returns that binding.
    pub async fn grant_consent(&self) -> Result<AiConsent, AppError> {
        self.grant_consent_for(AssistantPurpose::Chat).await
    }

    /// Records that the user agreed to send mail content to the connection of
    /// the model used for `purpose`, and returns that binding.
    pub async fn grant_consent_for(
        &self,
        purpose: AssistantPurpose,
    ) -> Result<AiConsent, AppError> {
        let binding = match purpose {
            AssistantPurpose::Chat => self.inner.ai.assistant_binding().await?,
            AssistantPurpose::Summary => self.inner.ai.summary_binding().await?,
        }
        .ok_or_else(|| AppError::new(ErrorCode::AiNotConfigured))?;
        let chat_binding = self.inner.ai.assistant_binding().await?;
        let settings = self.inner.settings.clone();
        let saved = binding.clone();
        tokio::task::spawn_blocking(move || {
            settings.update_assistant(|assistant| {
                match purpose {
                    AssistantPurpose::Chat => {
                        assistant.consented = Some(saved.clone());
                        if assistant.summary_consented.as_ref() == Some(&saved) {
                            assistant.summary_consented = None;
                        }
                    }
                    AssistantPurpose::Summary => {
                        if chat_binding.as_ref() == Some(&saved) || assistant.consented.is_none() {
                            assistant.consented = Some(saved);
                            assistant.summary_consented = None;
                        } else {
                            assistant.summary_consented = Some(saved);
                        }
                    }
                }
                Ok(())
            })
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal))??;
        Ok(binding)
    }

    /// Shortens the confirmation timeout for a test.
    #[cfg(test)]
    pub(crate) fn set_confirmation_timeout(&self, timeout: Duration) {
        self.inner.confirmation_timeout_ms.store(
            u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }

    /// Takes the consent back and stops every run that is going.
    pub fn revoke_consent(&self) -> Result<(), AppError> {
        self.inner.settings.update_assistant(|assistant| {
            assistant.consented = None;
            assistant.summary_consented = None;
            Ok(())
        })?;
        self.inner.runs.cancel_all();
        Ok(())
    }
}
