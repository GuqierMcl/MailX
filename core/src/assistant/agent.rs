//! The two run bodies: the chat loop (model turn, tool calls, results, again)
//! and the Now summary (one tool-less model turn). Limits are
//! `docs/ai-runtime/README.md` section 8. Provider text, prompts and mail
//! content are never logged and never leave in events: events carry model
//! output, structured tool summaries and fixed error codes only.
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

use serde_json::Value;

use super::{
    Gate, Inner, Ready, compact, confirm,
    conversations::{ActiveConversation, RunExtras, ToolRecord},
    history::{self, End, SaveGuard},
    policy::{self, Decision, DraftSource},
    prompt,
    summary::{self, SUMMARY_OUTPUT_CAP},
    types::{
        ActionItemStatusRestore, AssistantPurpose, ChatContext, ConfirmAction, ConfirmOutcome,
        ConfirmationRequest, FinishedReason, FlagRestore, TagRestore, ToolActivity,
        ToolActivitySummary, ToolStatus, ToolUndo,
    },
    view,
};
use crate::{
    ErrorCode,
    ai::{
        client::{
            Endpoint,
            stream::{
                CHAT_STREAM_LIMITS, ChatMessage, ChatRequest, FinishReason, StreamEvent,
                ToolCallRequest, ToolDefinition, Usage, stream_chat,
            },
        },
        reasoning::{AssistantReasoning, ReasoningEcho, ReasoningOrigin, ReasoningSpan, echo_for},
    },
    tools::{Audience, Principal, RequestContext, ToolError, Tools, TrustedOutput},
};

/// Model requests for one user message.
pub(crate) const MAX_TURNS: usize = 20;
/// Tool calls run per model turn; more get an error result.
pub(crate) const MAX_TOOL_CALLS_PER_TURN: usize = 8;
/// Assumed context window when the selected model has no known limit.
pub(crate) const DEFAULT_CONTEXT_TOKENS: u32 = 64_000;
/// A conversation stops growing at this share of the window.
const CONTEXT_SHARE_PERCENT: u64 = 80;
/// Share of the budget at which prior-turn tool results are folded.
const FOLD_TRIGGER_PERCENT: u64 = 65;
/// Longest tool result handed to the model, in characters.
pub(super) const MAX_RESULT_CHARS: usize = 32_000;
/// Maximum output tokens requested for an internal compaction summary.
const COMPACTION_OUTPUT_CAP: u32 = 2_048;
/// At most this many automatic compactions per user message.
const MAX_COMPACTIONS_PER_RUN: usize = 2;
const MAX_SUMMARY_ITEMS: usize = 50;

enum Outcome {
    Finished(FinishedReason),
    Failed(ErrorCode),
    NeedsConsent,
}

/// Ends a run that is still active when its task ends any way other than
/// reporting (a panic): a run must never stay `running` forever. After a
/// normal finish or a cancel the run is over and this does nothing.
struct EndGuard {
    inner: Arc<Inner>,
    run_id: String,
}

impl Drop for EndGuard {
    fn drop(&mut self) {
        self.inner.runs.fail(&self.run_id, ErrorCode::Internal);
    }
}

fn report(inner: &Inner, run_id: &str, outcome: Outcome) {
    match outcome {
        Outcome::Finished(reason) => inner.runs.complete(run_id, reason),
        Outcome::Failed(code) => inner.runs.fail(run_id, code),
        Outcome::NeedsConsent => inner.runs.await_consent(run_id),
    }
}

// ---------------------------------------------------------------- estimates

/// Tokens of a text: about four characters each, one per character beyond
/// ASCII (CJK is far denser than that).
fn estimate(text: &str) -> u64 {
    let (ascii, other) = text.chars().fold((0u64, 0u64), |(a, o), c| {
        if c.is_ascii() { (a + 1, o) } else { (a, o + 1) }
    });
    ascii.div_ceil(4) + other
}

/// What `messages` cost on a request to `origin`: stored reasoning counts
/// only where it will be sent back.
fn estimate_messages(messages: &[ChatMessage], origin: &ReasoningOrigin) -> u64 {
    messages
        .iter()
        .map(|message| match message {
            ChatMessage::User(text) => estimate(text),
            ChatMessage::Assistant {
                text,
                tool_calls,
                reasoning,
            } => {
                estimate(text)
                    + tool_calls
                        .iter()
                        .map(|call| estimate(&call.name) + estimate(&call.arguments.to_string()))
                        .sum::<u64>()
                    + echo_for(reasoning.as_ref(), origin)
                        .map_or(0, |echo| estimate(&echo.sent_text()))
            }
            ChatMessage::ToolResult { content, .. } => estimate(content),
        })
        .sum()
}

fn budget(target: &crate::ai::AiModelTarget) -> u64 {
    u64::from(target.context_length.unwrap_or(DEFAULT_CONTEXT_TOKENS)) * CONTEXT_SHARE_PERCENT / 100
}

fn scaled_tokens(raw: u64, scale: f64) -> u64 {
    ((raw as f64) * scale).ceil() as u64
}

// ------------------------------------------------------------------- stream

/// The server and model a request goes to, for keeping reasoning apart.
fn origin(target: &crate::ai::AiModelTarget) -> ReasoningOrigin {
    ReasoningOrigin {
        protocol: target.protocol,
        connection_id: target.binding.connection_id.clone(),
        base_url: target.binding.base_url.clone(),
        model: target.model_id.clone(),
    }
}

#[derive(Default)]
struct Turn {
    text: String,
    calls: Vec<ToolCallRequest>,
    reason: Option<FinishReason>,
    usage: Option<Usage>,
    echo: Option<ReasoningEcho>,
    spans: Vec<ReasoningSpan>,
    /// The thinking stretch going on now.
    thinking: Option<(Instant, ReasoningSpan)>,
}

impl Turn {
    fn think(&mut self, inner: &Inner, run_id: &str, delta: String) {
        let (text_at, tools_before) = (self.text.len(), self.calls.len());
        let (_, span) = self.thinking.get_or_insert_with(|| {
            (
                Instant::now(),
                ReasoningSpan {
                    bytes: 0,
                    duration_ms: 0,
                    text_at,
                    tools_before,
                },
            )
        });
        span.bytes += delta.len();
        inner.runs.reasoning(run_id, delta);
    }

    /// Ends the thinking stretch, if one is going.
    fn stop_thinking(&mut self, inner: &Inner, run_id: &str) {
        if let Some((since, mut span)) = self.thinking.take() {
            span.duration_ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
            inner.runs.reasoning_end(run_id, span.duration_ms);
            self.spans.push(span);
        }
    }

    /// The reasoning to keep with the assistant message.
    fn reasoning(&mut self, origin: ReasoningOrigin) -> Option<AssistantReasoning> {
        let (echo, spans) = (self.echo.take(), std::mem::take(&mut self.spans));
        (echo.is_some() || !spans.is_empty()).then_some(AssistantReasoning {
            origin,
            echo,
            spans,
        })
    }
}

struct TurnFailure {
    code: ErrorCode,
    /// True once any reasoning, text, or tool call has been emitted to the run;
    /// callers must not transparently retry after visible output started.
    emitted: bool,
}

/// One streaming request. Text and thinking go to the run as they arrive;
/// what the model said before a failure stays in the run's snapshot.
/// `max_output` `None` sends no cap on OpenAI-compatible servers.
async fn model_turn(
    inner: &Inner,
    run_id: &str,
    ready: &Ready,
    system: &str,
    messages: &[ChatMessage],
    tools: &[ToolDefinition],
    max_output: Option<u32>,
) -> Result<Turn, TurnFailure> {
    let target = &ready.target;
    let origin = origin(target);
    let extra_headers = target.exposed_headers();
    let endpoint = Endpoint {
        thinking: target.thinking.as_ref(),
        protocol: target.protocol,
        base_url: &target.binding.base_url,
        key: Some(target.key.expose_secret()),
        extra_headers: &extra_headers,
        temperature: target.temperature,
        top_p: target.top_p,
        route: &target.route,
    };
    let request = ChatRequest {
        model: &target.model_id,
        system: Some(system),
        messages,
        tools,
        max_output,
        origin: &origin,
    };
    let mut turn = Turn::default();
    let mut emitted = false;
    let result = stream_chat(
        &endpoint,
        &request,
        CHAT_STREAM_LIMITS,
        |event| match event {
            StreamEvent::Reasoning(delta) => {
                emitted = true;
                turn.think(inner, run_id, delta);
            }
            StreamEvent::ReasoningEcho(echo) => turn.echo = Some(echo),
            StreamEvent::Text(delta) => {
                emitted = true;
                turn.stop_thinking(inner, run_id);
                turn.text.push_str(&delta);
                inner.runs.text(run_id, delta);
            }
            StreamEvent::ToolCall(call) => {
                emitted = true;
                turn.stop_thinking(inner, run_id);
                turn.calls.push(call);
            }
            StreamEvent::Finished { reason, usage } => {
                turn.stop_thinking(inner, run_id);
                turn.reason = Some(reason);
                turn.usage = usage;
            }
        },
    )
    .await;
    turn.stop_thinking(inner, run_id);
    result.map_err(|code| TurnFailure { code, emitted })?;
    Ok(turn)
}

/// Silent tool-less model call used to condense earlier turns into a compact
/// factual summary. Falls back to a deterministic digest if the model call
/// fails (e.g. tiny context window) or returns nothing.
async fn summarize_prefix(
    ready: &Ready,
    previous_summary: Option<&str>,
    slice: &[ChatMessage],
    budget_tokens: u64,
) -> String {
    let max_transcript_chars = ((budget_tokens / 2).clamp(2_000, 24_000) * 3) as usize;
    let transcript =
        compact::format_transcript_for_summary(previous_summary, slice, max_transcript_chars);
    let system = prompt::compaction_system(ready.locale);
    let messages = [ChatMessage::User(transcript)];
    let target = &ready.target;
    let origin = origin(target);
    let extra_headers = target.exposed_headers();
    let endpoint = Endpoint {
        thinking: None,
        protocol: target.protocol,
        base_url: &target.binding.base_url,
        key: Some(target.key.expose_secret()),
        extra_headers: &extra_headers,
        temperature: None,
        top_p: None,
        route: &target.route,
    };
    let max_output = target
        .output_length
        .map_or(COMPACTION_OUTPUT_CAP, |n| n.min(COMPACTION_OUTPUT_CAP));
    let request = ChatRequest {
        model: &target.model_id,
        system: Some(&system),
        messages: &messages,
        tools: &[],
        max_output: Some(max_output),
        origin: &origin,
    };
    let mut text = String::new();
    let result = stream_chat(&endpoint, &request, CHAT_STREAM_LIMITS, |event| {
        if let StreamEvent::Text(delta) = event {
            text.push_str(&delta);
        }
    })
    .await;
    let trimmed = text.trim();
    if result.is_ok() && !trimmed.is_empty() {
        trimmed.to_owned()
    } else {
        compact::deterministic_fallback_summary(previous_summary, slice)
    }
}

// --------------------------------------------------------------------- chat

pub(crate) async fn chat(
    inner: Arc<Inner>,
    run_id: String,
    conversation: ActiveConversation,
    mut messages: Vec<ChatMessage>,
    context: Option<ChatContext>,
    continuing: bool,
    time_zone: Option<String>,
) {
    let _end = EndGuard {
        inner: inner.clone(),
        run_id: run_id.clone(),
    };
    // Saves the reply when it ends, however it ends: normally below, or as
    // stopped when the task is dropped (cancel) or panics.
    let mut save = SaveGuard::new(inner.clone(), conversation);
    let id = save.id();
    let mut extras = RunExtras::default();
    let mut checkpoint = inner.conversations.checkpoint(&id);
    let outcome = chat_loop(
        &inner,
        &run_id,
        &id,
        &mut messages,
        &mut extras,
        &mut checkpoint,
        context,
        continuing,
        time_zone,
    )
    .await;
    let end = match &outcome {
        Outcome::Finished(reason) => End::finished(*reason),
        Outcome::Failed(code) => End::failed(*code),
        Outcome::NeedsConsent => End::canceled(),
    };
    save.finish(end).await;
    report(&inner, &run_id, outcome);
}

fn definitions(tools: &Tools) -> Vec<ToolDefinition> {
    tools
        .list(Audience::BuiltinAgent)
        .into_iter()
        .map(|tool| ToolDefinition {
            name: tool.id.to_owned(),
            description: tool.description.to_owned(),
            input_schema: tool.input_schema,
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn chat_loop(
    inner: &Arc<Inner>,
    run_id: &str,
    conversation_id: &str,
    messages: &mut Vec<ChatMessage>,
    extras: &mut RunExtras,
    checkpoint: &mut Option<(usize, String)>,
    context: Option<ChatContext>,
    continuing: bool,
    time_zone: Option<String>,
) -> Outcome {
    let definitions = definitions(&inner.tools);
    let definitions_cost = estimate(
        &serde_json::to_string(
            &definitions
                .iter()
                .map(|d| (&d.name, &d.description, &d.input_schema))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_default(),
    );
    // What this run has shown the model, and what the user turned down.
    let mut memory = Memory::default();
    // What the user is looking at, read once on the first turn.
    let mut view_note: Option<String> = None;
    let mut force_no_tools = false;
    let mut usage_scale: f64 = 1.0;
    let mut compactions_done: usize = 0;

    for turn_number in 1..=MAX_TURNS {
        // Settings are read again every turn: a switched-off assistant, a
        // revoked consent or another model applies at once.
        let ready = match inner.gate(AssistantPurpose::Chat).await {
            Ok(Gate::Ready(ready)) => ready,
            Ok(Gate::NeedsConsent) => return Outcome::NeedsConsent,
            Err(error) => return Outcome::Failed(error.code),
        };
        let target_origin = origin(&ready.target);
        let target_budget = budget(&ready.target);

        let mut turn = loop {
            // `None` (unknown) tries with tools; only a known "no" (or a
            // runtime tool-rejection fallback) leaves them out.
            let with_tools = !force_no_tools && ready.target.tool_call != Some(false);
            let tools: &[ToolDefinition] = if with_tools { &definitions } else { &[] };
            if view_note.is_none() {
                let described = match &context {
                    Some(context) => {
                        view::describe(inner, run_id, context.clone(), with_tools).await
                    }
                    None => None,
                };
                view_note = Some(match described {
                    Some(described) => {
                        extras.accounts.extend(described.accounts);
                        memory.seen.extend(described.addresses);
                        described.note
                    }
                    None => String::new(),
                });
            }
            let time_line = prompt::format_chat_time(chrono::Utc::now(), time_zone.as_deref());
            let mut system = prompt::chat_system(
                ready.locale,
                &time_line,
                &ready.settings.instructions,
                with_tools,
            );
            system.push_str(view_note.as_deref().unwrap_or_default());
            // Going on with a cut-off reply: said once, in the turn that resumes it.
            if continuing && turn_number == 1 {
                system.push_str(
                    "\n\nThe user asked you to go on with your previous reply, which was cut off \
                     (stopped, or too long for the output limit). Continue it exactly where it stopped: \
                     no greeting, no repetition of what you already wrote, and finish the thought.",
                );
            }
            let tools_cost = if with_tools { definitions_cost } else { 0 };
            let fixed_cost = estimate(&system) + tools_cost;

            let mut active = compact::build_active_messages(messages, checkpoint.as_ref());
            let fold_threshold = target_budget * FOLD_TRIGGER_PERCENT / 100;
            if scaled_tokens(
                fixed_cost + estimate_messages(&active, &target_origin),
                usage_scale,
            ) >= fold_threshold
            {
                compact::fold_prior_turns(&mut active);
            }
            if scaled_tokens(
                fixed_cost + estimate_messages(&active, &target_origin),
                usage_scale,
            ) > target_budget
            {
                compact::fold_earlier_rounds_in_current_turn(&mut active);
            }
            while scaled_tokens(
                fixed_cost + estimate_messages(&active, &target_origin),
                usage_scale,
            ) > target_budget
            {
                if compactions_done >= MAX_COMPACTIONS_PER_RUN {
                    break;
                }
                let prev_at = checkpoint.as_ref().map_or(0, |(at, _)| *at);
                let Some(split_at) = compact::choose_split_point(messages, prev_at) else {
                    break;
                };
                let summary = summarize_prefix(
                    &ready,
                    checkpoint.as_ref().map(|(_, s)| s.as_str()),
                    &messages[prev_at..split_at],
                    target_budget,
                )
                .await;
                *checkpoint = Some((split_at, summary));
                inner
                    .conversations
                    .record_compaction(conversation_id, checkpoint.clone());
                compactions_done += 1;
                inner.runs.compacted(run_id);
                active = compact::build_active_messages(messages, checkpoint.as_ref());
                if scaled_tokens(
                    fixed_cost + estimate_messages(&active, &target_origin),
                    usage_scale,
                ) >= fold_threshold
                {
                    compact::fold_prior_turns(&mut active);
                }
                if scaled_tokens(
                    fixed_cost + estimate_messages(&active, &target_origin),
                    usage_scale,
                ) > target_budget
                {
                    compact::fold_earlier_rounds_in_current_turn(&mut active);
                }
            }

            let raw_estimate = fixed_cost + estimate_messages(&active, &target_origin);
            if scaled_tokens(raw_estimate, usage_scale) > target_budget {
                return Outcome::Failed(ErrorCode::AssistantContextFull);
            }

            match model_turn(
                inner,
                run_id,
                &ready,
                &system,
                &active,
                tools,
                ready.target.output_length,
            )
            .await
            {
                Ok(turn) => {
                    if let Some(actual) = turn.usage.as_ref().and_then(|u| u.input_tokens)
                        && actual > 0
                        && raw_estimate > 0
                    {
                        usage_scale = (f64::from(actual) / (raw_estimate as f64)).clamp(0.5, 2.0);
                    }
                    break turn;
                }
                Err(TurnFailure {
                    code: ErrorCode::AiToolsUnsupported,
                    emitted: false,
                }) if turn_number == 1
                    && with_tools
                    && !force_no_tools
                    && ready.target.tool_call.is_none() =>
                {
                    force_no_tools = true;
                    inner.runs.set_no_tools(run_id);
                    view_note = None;
                    continue;
                }
                Err(TurnFailure {
                    code: ErrorCode::AiContextTooLong,
                    emitted,
                }) => {
                    if !emitted && compactions_done < MAX_COMPACTIONS_PER_RUN {
                        let prev_at = checkpoint.as_ref().map_or(0, |(at, _)| *at);
                        if let Some(split_at) = compact::choose_split_point(messages, prev_at) {
                            let summary = summarize_prefix(
                                &ready,
                                checkpoint.as_ref().map(|(_, s)| s.as_str()),
                                &messages[prev_at..split_at],
                                target_budget,
                            )
                            .await;
                            *checkpoint = Some((split_at, summary));
                            inner
                                .conversations
                                .record_compaction(conversation_id, checkpoint.clone());
                            compactions_done += 1;
                            usage_scale = usage_scale.max(1.25);
                            inner.runs.compacted(run_id);
                            continue;
                        }
                    }
                    return Outcome::Failed(ErrorCode::AssistantContextFull);
                }
                Err(TurnFailure { code, .. }) => return Outcome::Failed(code),
            }
        };
        messages.push(ChatMessage::Assistant {
            reasoning: turn.reasoning(target_origin),
            text: std::mem::take(&mut turn.text),
            tool_calls: turn.calls.clone(),
        });
        if turn.calls.is_empty() {
            inner
                .conversations
                .commit(conversation_id, messages, extras);
            return Outcome::Finished(if turn.reason == Some(FinishReason::Length) {
                FinishedReason::Length
            } else {
                FinishedReason::Stop
            });
        }
        let last_turn = turn_number == MAX_TURNS;
        for (index, call) in turn.calls.iter().enumerate() {
            let result = if last_turn || index >= MAX_TOOL_CALLS_PER_TURN {
                Executed::failed("limit", "Too many tool calls. Nothing was run.")
            } else {
                inner.runs.tool(
                    run_id,
                    &call.id,
                    &call.name,
                    ToolStatus::Running,
                    ToolActivitySummary::Pending,
                );
                run_call(inner, run_id, call, &mut memory).await
            };
            inner.runs.tool(
                run_id,
                &call.id,
                &call.name,
                result.status,
                result.summary.clone(),
            );
            extras.records.insert(
                messages.len(),
                ToolRecord {
                    activity: ToolActivity {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        status: result.status,
                        summary: result.summary,
                    },
                    confirmation: result.confirmation,
                },
            );
            extras.accounts.extend(result.accounts);
            messages.push(ChatMessage::ToolResult {
                call_id: call.id.clone(),
                content: result.content,
                is_error: result.is_error,
            });
        }
        // The turn is whole again: assistant message and all its results.
        inner
            .conversations
            .commit(conversation_id, messages, extras);
        history::persist(inner, conversation_id, None).await;
    }
    Outcome::Finished(FinishedReason::Limit)
}

// -------------------------------------------------------------------- tools

/// What one run remembers across its tool calls.
#[derive(Default)]
struct Memory {
    /// Lowercased addresses on the mail the model read or searched.
    seen: HashSet<String>,
    /// Calls (tool and arguments) the user turned down. The same call is not
    /// asked again in this run, which ends with the next user message.
    declined: HashSet<String>,
}

struct Executed {
    status: ToolStatus,
    summary: ToolActivitySummary,
    content: String,
    is_error: bool,
    /// Addresses found in a read or search result.
    addresses: Vec<String>,
    /// Accounts the call named or its result belonged to.
    accounts: Vec<String>,
    /// What the user answered, when they were asked.
    confirmation: Option<(ConfirmAction, ConfirmOutcome)>,
}

impl Executed {
    fn failed(code: &str, message: &str) -> Self {
        Self {
            status: ToolStatus::Failed,
            summary: ToolActivitySummary::Error {
                code: code.to_owned(),
            },
            content: format!("Error {code}: {message}"),
            is_error: true,
            addresses: Vec::new(),
            accounts: Vec::new(),
            confirmation: None,
        }
    }

    /// Not run, and the model is told why.
    fn denied(reason: &str) -> Self {
        Self {
            status: ToolStatus::Denied,
            summary: ToolActivitySummary::Denied,
            content: format!(
                "{reason} It was not run. Do not try again unless the user asks you to."
            ),
            is_error: true,
            addresses: Vec::new(),
            accounts: Vec::new(),
            confirmation: None,
        }
    }

    fn declined() -> Self {
        Self::denied("The user declined this action.")
    }
}

/// Where a call stands before it can run.
enum Step {
    Done(Executed),
    /// The settings ask the user first; this is what to show them, plus any
    /// execution snapshot pinned at confirmation time.
    Ask(
        Box<ConfirmationRequest>,
        Option<crate::tools::context::PinnedApproval>,
    ),
}

/// How long a confirmation waits for the user before it counts as declined.
pub(crate) const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// One tool call: runs it, or pauses the run until the user answers.
async fn run_call(
    inner: &Arc<Inner>,
    run_id: &str,
    call: &ToolCallRequest,
    memory: &mut Memory,
) -> Executed {
    let key = format!("{}\u{0}{}", call.name, call.arguments);
    if memory.declined.contains(&key) {
        return Executed::denied("The user already declined this exact action in this run.");
    }
    let mut confirmation = None;
    let mut executed = match run_tool(inner, run_id, call, false, false, None, &memory.seen).await {
        Step::Done(done) => done,
        Step::Ask(request, pinned) => {
            let action = request.action;
            let Some((request_id, answer)) = inner.runs.ask(run_id, &call.id, *request) else {
                return Executed::failed("canceled", "The run was stopped.");
            };
            match tokio::time::timeout(inner.confirmation_timeout(), answer).await {
                Ok(Ok(reply)) if reply.approved => {
                    confirmation = Some((action, ConfirmOutcome::Approved));
                    match run_tool(
                        inner,
                        run_id,
                        call,
                        true,
                        reply.run_rule_now,
                        pinned,
                        &memory.seen,
                    )
                    .await
                    {
                        Step::Done(done) => done,
                        Step::Ask(_, _) => Executed::declined(),
                    }
                }
                Ok(_) => {
                    confirmation = Some((action, ConfirmOutcome::Denied));
                    memory.declined.insert(key);
                    Executed::declined()
                }
                Err(_) => {
                    confirmation = Some((action, ConfirmOutcome::Expired));
                    inner.runs.expire(run_id, &request_id);
                    memory.declined.insert(key);
                    Executed::denied("The user did not answer in time.")
                }
            }
        }
    };
    memory.seen.extend(executed.addresses.iter().cloned());
    executed.confirmation = confirmation;
    executed
}

/// Tool code is synchronous and blocks on storage, so it runs on a blocking
/// thread. Dropping this future (a cancel) abandons the wait; a call already
/// running finishes and its result is dropped.
async fn run_tool(
    inner: &Arc<Inner>,
    run_id: &str,
    call: &ToolCallRequest,
    approved: bool,
    run_rule_now: bool,
    pinned: Option<crate::tools::context::PinnedApproval>,
    seen: &HashSet<String>,
) -> Step {
    let inner = inner.clone();
    let run_id = run_id.to_owned();
    let call = call.clone();
    let seen = seen.clone();
    tokio::task::spawn_blocking(move || {
        execute(
            &inner,
            &run_id,
            &call,
            approved,
            run_rule_now,
            pinned,
            &seen,
        )
    })
    .await
    .unwrap_or_else(|_| Step::Done(Executed::failed("internal", "An internal error occurred.")))
}

fn draft_source(inner: &Inner, arguments: &Value, grant: &crate::tools::Grant) -> DraftSource {
    let Some(id) = arguments.get("draftId").and_then(Value::as_str) else {
        // The tool rejects the input itself.
        return DraftSource::Missing;
    };
    match inner.core.get_draft(id) {
        Ok(draft) if grant.accounts.permits(&draft.account_id) => DraftSource::of(draft.origin),
        Ok(_) => DraftSource::Missing,
        Err(error) if matches!(error.code, ErrorCode::Validation | ErrorCode::NotFound) => {
            DraftSource::Missing
        }
        Err(_) => DraftSource::Unknown,
    }
}

fn code_text(code: impl serde::Serialize) -> String {
    serde_json::to_value(code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "internal".into())
}

/// With `approved` the user has agreed to exactly this call, so the policy is
/// not consulted again; the settings switch and the grant still are.
fn execute(
    inner: &Inner,
    run_id: &str,
    call: &ToolCallRequest,
    approved: bool,
    run_rule_now: bool,
    pinned: Option<crate::tools::context::PinnedApproval>,
    seen: &HashSet<String>,
) -> Step {
    let Ok(snapshot) = inner.settings.get() else {
        return Step::Done(Executed::failed(
            "unavailable",
            "Settings could not be read.",
        ));
    };
    let settings = snapshot.settings.assistant;
    if !settings.enabled {
        return Step::Done(Executed::failed(
            "notPermitted",
            "The assistant is turned off.",
        ));
    }
    let Some(grant) = grant_for(inner, &settings) else {
        return Step::Done(Executed::failed(
            "unavailable",
            "MailX is temporarily unavailable.",
        ));
    };
    if !approved {
        if !policy::is_known(&call.name) {
            // Nothing meaningful to show the user; never run.
            return Step::Done(Executed::declined());
        }
        let source = if policy::needs_draft(&call.name) {
            draft_source(inner, &call.arguments, &grant)
        } else {
            DraftSource::Missing
        };
        if policy::classify_with_args(&call.name, &call.arguments, &settings, source)
            == Decision::Ask
        {
            return match confirm::build_with_pinned(
                &inner.core,
                &grant,
                &call.name,
                &call.arguments,
                seen,
            ) {
                Ok((request, pinned)) => Step::Ask(Box::new(request), pinned),
                // The record is missing, out of scope, invalid, or forbidden:
                // report the exact category to the model without a question.
                Err(error) if error.code == ErrorCode::NotFound => Step::Done(Executed::failed(
                    &code_text(error.code),
                    "The record was not found.",
                )),
                Err(error) if error.code == ErrorCode::Validation => Step::Done(Executed::failed(
                    &code_text(error.code),
                    "The input is invalid.",
                )),
                Err(error) if error.code == ErrorCode::Forbidden => Step::Done(Executed::failed(
                    "notPermitted",
                    "This action is not permitted.",
                )),
                Err(_) => Step::Done(Executed::failed(
                    "unavailable",
                    "MailX is temporarily unavailable.",
                )),
            };
        }
    }
    let context = RequestContext::new(
        Principal::BuiltinAgent {
            run_id: run_id.to_owned(),
        },
        grant,
        call.id.chars().take(64).collect::<String>(),
    )
    .with_pinned_approval(pinned);
    let (result, trusted) = inner
        .tools
        .call_traced(&context, &call.name, call.arguments.clone());
    Step::Done(match result {
        Ok(mut output) => {
            if approved
                && run_rule_now
                && call.name == "rules_upsert"
                && let Some(rule_id) = output
                    .get("rule")
                    .and_then(|r| r.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            {
                let (run_res, _) = inner.tools.call_traced(
                    &context,
                    "rules_run",
                    serde_json::json!({ "ruleId": rule_id }),
                );
                match run_res {
                    Ok(run_out) => {
                        if let Some(obj) = output.as_object_mut() {
                            obj.insert(
                                "appliedNow".to_owned(),
                                serde_json::json!({
                                    "matchedCount": run_out.get("matchedCount").cloned().unwrap_or(Value::from(0)),
                                    "appliedCount": run_out.get("appliedCount").cloned().unwrap_or(Value::from(0)),
                                    "capped": run_out.get("capped").cloned().unwrap_or(Value::Bool(false)),
                                }),
                            );
                        }
                    }
                    Err(error) => {
                        if let Some(obj) = output.as_object_mut() {
                            obj.insert("appliedNowError".to_owned(), serde_json::json!(error.code));
                        }
                    }
                }
            }
            let text = serde_json::to_string(&output).unwrap_or_default();
            let text: String = text.chars().take(MAX_RESULT_CHARS).collect();
            let mut addresses = Vec::new();
            if matches!(
                call.name.as_str(),
                "mail_read"
                    | "mail_read_batch"
                    | "mail_search"
                    | "mail_conversation"
                    | "mail_contacts"
            ) {
                collect_addresses(&output, &mut addresses);
            }
            let mut accounts = std::collections::BTreeSet::new();
            history::touched_accounts(&call.arguments, &output, &mut accounts);
            Executed {
                status: ToolStatus::Done,
                summary: summarize(&call.name, &call.arguments, &output, &trusted),
                content: prompt::wrap_result(&call.name, &text),
                is_error: false,
                addresses,
                accounts: accounts.into_iter().collect(),
                confirmation: None,
            }
        }
        Err(ToolError { code, message, .. }) => {
            // Both are fixed strings of the tool layer, never mail or server text.
            let mut failed = Executed::failed(&code_text(code), &message);
            // The call named these accounts even though it did not succeed.
            let mut named = std::collections::BTreeSet::new();
            history::touched_accounts(&call.arguments, &Value::Null, &mut named);
            failed.accounts = named.into_iter().collect();
            failed
        }
    })
}

/// The grant a call gets under `settings`; `None` when the accounts cannot be
/// read. The ids only matter when some account is left out.
pub(super) fn grant_for(
    inner: &Inner,
    settings: &crate::settings::AssistantSettings,
) -> Option<crate::tools::Grant> {
    let ids: Vec<String> = if settings.excluded_accounts.is_empty() {
        Vec::new()
    } else {
        inner
            .core
            .account_identities()
            .ok()?
            .into_iter()
            .map(|a| a.id)
            .collect()
    };
    let mut grant = policy::grant(settings, &ids);
    if !inner
        .allow_local_files
        .load(std::sync::atomic::Ordering::Acquire)
    {
        grant.actions.remove(&crate::tools::Action::FilesRead);
    }
    Some(grant)
}

/// Every `address` string in a tool result, lowercased.
pub(super) fn collect_addresses(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                match inner {
                    Value::String(address) if key == "address" => {
                        out.push(address.trim().to_lowercase());
                    }
                    _ => collect_addresses(inner, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_addresses(item, out)),
        _ => {}
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .take(MAX_SUMMARY_ITEMS)
                .map(|id| id.chars().take(64).collect())
                .collect()
        })
        .unwrap_or_default()
}

fn count(value: Option<&Value>) -> u32 {
    value
        .and_then(Value::as_array)
        .map_or(0, |items| u32::try_from(items.len()).unwrap_or(u32::MAX))
}

fn text(output: &Value, field: &str, max: usize) -> String {
    output
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(max)
        .collect()
}

/// The flags to put back: for every message whose requested field was changed
/// (`queued` or `localOnly`), the value it had before the call.
fn flag_restore(input: &Value, output: &Value, trusted: &TrustedOutput) -> Vec<FlagRestore> {
    let changed = |result: &Value, field: &str| {
        input.get(field).is_some_and(|wanted| !wanted.is_null())
            && result
                .get(field)
                .and_then(|r| r.get("status"))
                .and_then(Value::as_str)
                .is_some_and(|s| s == "queued" || s == "localOnly")
    };
    output
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|result| {
            let id = result.get("emailId").and_then(Value::as_str)?;
            let before = trusted.previous_flags.iter().find(|f| f.email_id == id)?;
            let restore = FlagRestore {
                email_id: id.chars().take(64).collect(),
                is_read: changed(result, "isRead").then_some(before.is_read),
                is_starred: changed(result, "isStarred").then_some(before.is_starred),
            };
            (restore.is_read.is_some() || restore.is_starred.is_some()).then_some(restore)
        })
        .take(MAX_SUMMARY_ITEMS)
        .collect()
}

/// A short structured account of a finished call, from the tool's input and
/// output. Never raw output.
fn summarize(
    name: &str,
    input: &Value,
    output: &Value,
    trusted: &TrustedOutput,
) -> ToolActivitySummary {
    match name {
        "mail_search" | "mail_conversation" => ToolActivitySummary::Found {
            count: count(output.get("emails")),
        },
        "mail_contacts" => ToolActivitySummary::Found {
            count: count(output.get("contacts")),
        },
        "accounts_list" => ToolActivitySummary::Found {
            count: count(output.get("accounts")),
        },
        "mail_folders" => ToolActivitySummary::Found {
            count: count(output.get("folders")),
        },
        "categories_list" => ToolActivitySummary::Found {
            count: count(output.get("categories")),
        },
        "tags_list" => ToolActivitySummary::Found {
            count: count(output.get("tags")),
        },
        "rules_list" => ToolActivitySummary::Found {
            count: count(output.get("rules")),
        },
        "rules_preview" => ToolActivitySummary::Found {
            count: output
                .get("totalMatched")
                .and_then(Value::as_u64)
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        },
        "rules_run" => ToolActivitySummary::Found {
            count: output
                .get("appliedCount")
                .and_then(Value::as_u64)
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        },
        "draft_list" => ToolActivitySummary::Found {
            count: count(output.get("drafts")),
        },
        "reminders_list" | "calendar_items_list" => ToolActivitySummary::Found {
            count: count(output.get("items")),
        },
        // A single task reads like its own result; a page counts items.
        "outbox_read" if output.get("item").is_some() => ToolActivitySummary::Outbox {
            outbox_id: text(output.get("item").unwrap_or(&Value::Null), "id", 64),
        },
        "outbox_read" => ToolActivitySummary::Found {
            count: count(output.get("items")),
        },
        "mail_read" | "mail_read_attachment" => ToolActivitySummary::Read {
            email_ids: input
                .get("emailId")
                .and_then(Value::as_str)
                .map(|id| vec![id.chars().take(64).collect()])
                .unwrap_or_default(),
        },
        "mail_read_batch" => ToolActivitySummary::Read {
            email_ids: output
                .get("items")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter(|item| item.get("errorCode").is_none())
                        .filter_map(|item| item.get("emailId").and_then(Value::as_str))
                        .take(MAX_SUMMARY_ITEMS)
                        .map(|id| id.chars().take(64).collect())
                        .collect()
                })
                .unwrap_or_default(),
        },
        "mail_flags" => {
            let changed: Vec<String> = output
                .get("results")
                .and_then(Value::as_array)
                .map(|results| {
                    results
                        .iter()
                        .filter(|result| {
                            ["isRead", "isStarred"].iter().any(|field| {
                                result
                                    .get(*field)
                                    .and_then(|r| r.get("status"))
                                    .and_then(Value::as_str)
                                    .is_some_and(|s| s == "queued" || s == "localOnly")
                            })
                        })
                        .filter_map(|result| result.get("emailId").and_then(Value::as_str))
                        .take(MAX_SUMMARY_ITEMS)
                        .map(|id| id.chars().take(64).collect())
                        .collect()
                })
                .unwrap_or_default();
            let restore = flag_restore(input, output, trusted);
            ToolActivitySummary::Changed {
                count: u32::try_from(changed.len()).unwrap_or(u32::MAX),
                email_ids: changed,
                undo: (!restore.is_empty()).then_some(ToolUndo::Flags { restore }),
            }
        }
        "mail_archive" => {
            let mut email_ids = strings(input.get("emailIds"));
            if email_ids.is_empty() {
                email_ids = trusted
                    .archive_email_ids
                    .iter()
                    .take(MAX_SUMMARY_ITEMS)
                    .map(|id| id.chars().take(64).collect())
                    .collect();
            }
            ToolActivitySummary::Changed {
                count: output
                    .get("changedCount")
                    .and_then(Value::as_u64)
                    .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                email_ids,
                undo: trusted
                    .archive_undo_token
                    .clone()
                    .map(|token| ToolUndo::Archive { token }),
            }
        }
        "mail_set_category" => {
            let restore = trusted.category_restores.clone();
            ToolActivitySummary::Changed {
                count: output
                    .get("changedCount")
                    .and_then(Value::as_u64)
                    .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                email_ids: strings(input.get("emailIds")),
                undo: (!restore.is_empty()).then_some(ToolUndo::Category { restore }),
            }
        }
        "mail_set_aside" => ToolActivitySummary::Changed {
            count: output
                .get("changedCount")
                .and_then(Value::as_u64)
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
            email_ids: strings(input.get("emailIds")),
            undo: trusted
                .set_aside_undo_token
                .clone()
                .map(|token| ToolUndo::SetAside { token }),
        },
        "mail_tags" => {
            let restore: Vec<TagRestore> = trusted
                .tag_restores
                .iter()
                .map(|entry| TagRestore {
                    undo_version: Some(entry.undo_version.clone()),
                    email_id: entry.email_id.clone(),
                    add_tag_ids: entry.add_tag_ids.clone(),
                    remove_tag_ids: entry.remove_tag_ids.clone(),
                })
                .collect();
            ToolActivitySummary::Changed {
                count: output
                    .get("changedCount")
                    .and_then(Value::as_u64)
                    .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                email_ids: strings(input.get("emailIds")),
                undo: (!restore.is_empty()).then_some(ToolUndo::Tags { restore }),
            }
        }
        "mail_snooze" => ToolActivitySummary::Changed {
            count: output
                .get("changedCount")
                .and_then(Value::as_u64)
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
            email_ids: strings(input.get("emailIds")),
            undo: trusted
                .snooze_undo_token
                .clone()
                .map(|token| ToolUndo::Snooze { token }),
        },
        "mail_watch_reply" => ToolActivitySummary::Changed {
            count: output
                .get("changedCount")
                .and_then(Value::as_u64)
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
            email_ids: strings(input.get("emailIds")),
            undo: trusted
                .watch_reply_undo_token
                .clone()
                .map(|token| ToolUndo::WatchReply { token }),
        },
        "reminders_dismiss" => {
            let email_ids = trusted
                .reminders_dismiss_undo
                .as_ref()
                .map(|u| {
                    u.affected_email_ids
                        .iter()
                        .take(MAX_SUMMARY_ITEMS)
                        .map(|id| id.chars().take(64).collect())
                        .collect()
                })
                .unwrap_or_default();
            let undo =
                trusted
                    .reminders_dismiss_undo
                    .as_ref()
                    .map(|u| ToolUndo::RemindersDismiss {
                        snooze_token: u.snooze_token.clone(),
                        watch_reply_token: u.watch_reply_token.clone(),
                        awaiting_reply_email_ids: u.awaiting_reply_email_ids.clone(),
                    });
            ToolActivitySummary::Changed {
                count: output
                    .get("changedCount")
                    .and_then(Value::as_u64)
                    .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                email_ids,
                undo,
            }
        }
        "action_item_set_status" => {
            let mut seen_ids = HashSet::new();
            let email_ids: Vec<String> = input
                .get("items")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("emailId").and_then(Value::as_str))
                        .filter(|id| seen_ids.insert((*id).to_owned()))
                        .take(MAX_SUMMARY_ITEMS)
                        .map(|id| id.chars().take(64).collect())
                        .collect()
                })
                .unwrap_or_default();
            let restore: Vec<ActionItemStatusRestore> = trusted
                .action_item_restores
                .iter()
                .map(|entry| ActionItemStatusRestore {
                    email_id: entry.email_id.clone(),
                    item_id: entry.item_id.clone(),
                    status: entry.status,
                })
                .collect();
            ToolActivitySummary::Changed {
                count: output
                    .get("changedCount")
                    .and_then(Value::as_u64)
                    .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                email_ids,
                undo: (!restore.is_empty()).then_some(ToolUndo::ActionItems { restore }),
            }
        }
        "mail_move" => {
            let email_ids = strings(input.get("emailIds"));
            let undo = trusted.move_undo.as_ref().map(|u| ToolUndo::Move {
                batch_id: u.batch_id.clone(),
                undo_until: u.undo_until.clone(),
                email_ids: u.email_ids.clone(),
                source_folder_id: u.source_folder_id.clone(),
            });
            ToolActivitySummary::Changed {
                count: u32::try_from(email_ids.len()).unwrap_or(u32::MAX),
                email_ids,
                undo,
            }
        }
        "mail_save_to_local" => ToolActivitySummary::Changed {
            count: output
                .get("copiedCount")
                .and_then(Value::as_u64)
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX)),
            email_ids: strings(output.get("copiedEmailIds")),
            undo: None,
        },
        "draft_create" | "draft_reply" => ToolActivitySummary::Draft {
            draft_id: text(output, "draftId", 64),
            subject: text(output, "subject", 200),
        },
        "draft_update" => ToolActivitySummary::Draft {
            draft_id: text(output, "draftId", 64),
            subject: text(output, "subject", 200),
        },
        "outbox_send" | "outbox_cancel" => ToolActivitySummary::Outbox {
            outbox_id: text(output, "id", 64),
        },
        _ => ToolActivitySummary::Done,
    }
}

// ------------------------------------------------------------------ summary

pub(crate) async fn summary(inner: Arc<Inner>, run_id: String, input: String, key: String) {
    let _end = EndGuard {
        inner: inner.clone(),
        run_id: run_id.clone(),
    };
    let outcome = summary_turn(&inner, &run_id, input, key).await;
    report(&inner, &run_id, outcome);
}

async fn summary_turn(inner: &Arc<Inner>, run_id: &str, input: String, key: String) -> Outcome {
    let ready = match inner.gate(AssistantPurpose::Summary).await {
        Ok(Gate::Ready(ready)) => ready,
        Ok(Gate::NeedsConsent) => return Outcome::NeedsConsent,
        Err(error) => return Outcome::Failed(error.code),
    };
    let system = prompt::summary_system(ready.locale);
    let recent = inner.summaries.recent(ready.locale);
    let messages = [ChatMessage::User(summary::with_recent_lines(
        &input, &recent,
    ))];
    let max_output = ready
        .target
        .output_length
        .map_or(SUMMARY_OUTPUT_CAP, |n| n.min(SUMMARY_OUTPUT_CAP));
    let turn = match model_turn(
        inner,
        run_id,
        &ready,
        &system,
        &messages,
        &[],
        Some(max_output),
    )
    .await
    {
        Ok(turn) => turn,
        Err(TurnFailure { code, .. }) => return Outcome::Failed(code),
    };
    let answer = turn.text.trim().to_owned();
    if answer.is_empty() {
        return Outcome::Failed(ErrorCode::AiInvalidResponse);
    }
    // A line that hit the output cap ends mid-sentence: that is a failure, not
    // a finished line, and it is never cached.
    if turn.reason == Some(FinishReason::Length) {
        return Outcome::Failed(ErrorCode::AiInvalidResponse);
    }
    inner.summaries.remember(ready.locale, &answer);
    inner.summaries.put(key, answer, super::runs::now_rfc3339());
    Outcome::Finished(FinishedReason::Stop)
}

pub(crate) async fn briefing(inner: Arc<Inner>, run_id: String, input: String, key: String) {
    let _end = EndGuard {
        inner: inner.clone(),
        run_id: run_id.clone(),
    };
    let outcome = briefing_turn(&inner, &run_id, input, key).await;
    report(&inner, &run_id, outcome);
}

async fn briefing_turn(inner: &Arc<Inner>, run_id: &str, input: String, key: String) -> Outcome {
    let ready = match inner.gate(AssistantPurpose::Summary).await {
        Ok(Gate::Ready(ready)) => ready,
        Ok(Gate::NeedsConsent) => return Outcome::NeedsConsent,
        Err(error) => return Outcome::Failed(error.code),
    };
    let system = prompt::briefing_system(ready.locale);
    let messages = [ChatMessage::User(input)];
    let cap = super::briefing::BRIEFING_OUTPUT_CAP;
    let max_output = ready.target.output_length.map_or(cap, |n| n.min(cap));
    let turn = match model_turn(
        inner,
        run_id,
        &ready,
        &system,
        &messages,
        &[],
        Some(max_output),
    )
    .await
    {
        Ok(turn) => turn,
        Err(TurnFailure { code, .. }) => return Outcome::Failed(code),
    };
    let answer = turn.text.trim().to_owned();
    if answer.is_empty() || turn.reason == Some(FinishReason::Length) {
        return Outcome::Failed(ErrorCode::AiInvalidResponse);
    }
    inner.summaries.put(key, answer, super::runs::now_rfc3339());
    Outcome::Finished(FinishedReason::Stop)
}

/// What an email summary run needs from `start`.
pub(crate) struct EmailSummaryJob {
    pub source: super::email_summary::Source,
    pub style: crate::settings::SummaryStyle,
    /// The stored language key.
    pub language: String,
    /// The language the model writes in; `None` for the email's own.
    pub language_name: Option<&'static str>,
}

/// Output cap of an email summary; covers a thinking model's reasoning too.
const EMAIL_SUMMARY_OUTPUT_CAP: u32 = 8192;

pub(crate) async fn email_summary(inner: Arc<Inner>, run_id: String, job: EmailSummaryJob) {
    let _end = EndGuard {
        inner: inner.clone(),
        run_id: run_id.clone(),
    };
    let outcome = email_summary_turn(&inner, &run_id, job).await;
    report(&inner, &run_id, outcome);
}

async fn email_summary_turn(inner: &Arc<Inner>, run_id: &str, job: EmailSummaryJob) -> Outcome {
    let ready = match inner.gate(AssistantPurpose::Summary).await {
        Ok(Gate::Ready(ready)) => ready,
        Ok(Gate::NeedsConsent) => return Outcome::NeedsConsent,
        Err(error) => return Outcome::Failed(error.code),
    };
    let system = prompt::email_summary_system(job.style, job.language_name);
    let messages = [ChatMessage::User(job.source.input.clone())];
    let max_output = ready
        .target
        .output_length
        .map_or(EMAIL_SUMMARY_OUTPUT_CAP, |n| {
            n.min(EMAIL_SUMMARY_OUTPUT_CAP)
        });
    let turn = match model_turn(
        inner,
        run_id,
        &ready,
        &system,
        &messages,
        &[],
        Some(max_output),
    )
    .await
    {
        Ok(turn) => turn,
        Err(TurnFailure { code, .. }) => return Outcome::Failed(code),
    };
    let answer = turn.text.trim().to_owned();
    if answer.is_empty() {
        return Outcome::Failed(ErrorCode::AiInvalidResponse);
    }
    // A summary cut off by the output cap is shown as it is but never kept.
    if turn.reason == Some(FinishReason::Length) {
        return Outcome::Finished(FinishedReason::Length);
    }
    let EmailSummaryJob {
        source,
        style,
        language,
        ..
    } = job;
    // Keeping it is a convenience: a failed write still shows the summary.
    let _ = inner
        .with_store(move |service| {
            service.summary_put(&crate::storage::summaries::NewSummary {
                message_id: &source.message_id,
                style: style.as_str(),
                language: &language,
                source_sha256: &source.sha256,
                prompt_version: super::prompt::EMAIL_SUMMARY_PROMPT_VERSION,
                text: &answer,
            })
        })
        .await;
    Outcome::Finished(FinishedReason::Stop)
}

pub(crate) struct ActionItemsJob {
    pub source: super::action_items::Source,
    pub fresh: bool,
}

const ACTION_ITEMS_OUTPUT_CAP: u32 = 4096;

pub(crate) async fn extract_action_items(inner: Arc<Inner>, run_id: String, job: ActionItemsJob) {
    let _end = EndGuard {
        inner: inner.clone(),
        run_id: run_id.clone(),
    };
    let outcome = extract_action_items_turn(&inner, &run_id, job).await;
    report(&inner, &run_id, outcome);
}

async fn extract_action_items_turn(
    inner: &Arc<Inner>,
    run_id: &str,
    job: ActionItemsJob,
) -> Outcome {
    let ready = match inner.gate(AssistantPurpose::Summary).await {
        Ok(Gate::Ready(ready)) => ready,
        Ok(Gate::NeedsConsent) => return Outcome::NeedsConsent,
        Err(error) => return Outcome::Failed(error.code),
    };
    let system = prompt::action_items_system(ready.locale, &job.source.time_zone);
    let messages = [ChatMessage::User(job.source.input.clone())];
    let max_output = ready
        .target
        .output_length
        .map_or(ACTION_ITEMS_OUTPUT_CAP, |n| n.min(ACTION_ITEMS_OUTPUT_CAP));
    let turn = match model_turn(
        inner,
        run_id,
        &ready,
        &system,
        &messages,
        &[],
        Some(max_output),
    )
    .await
    {
        Ok(turn) => turn,
        Err(TurnFailure { code, .. }) => return Outcome::Failed(code),
    };
    if turn.reason == Some(FinishReason::Length) {
        return Outcome::Finished(FinishedReason::Length);
    }
    let items = match super::action_items::parse_model_output(&turn.text, &job.source.allowed_links)
    {
        Ok(items) => items,
        Err(error) => return Outcome::Failed(error.code),
    };
    let ActionItemsJob { source, fresh } = job;
    let _ = inner
        .with_store(move |service| {
            if fresh {
                let _ = service.action_state_clear_ai_dismissed(&source.message_id);
            }
            service.action_extraction_put(&source.key(), &items)?;
            Ok(())
        })
        .await;
    Outcome::Finished(FinishedReason::Stop)
}

/// Output cap of writing help; covers a thinking model's reasoning too.
const COMPOSE_OUTPUT_CAP: u32 = 8192;

/// One compose task: `input` is the prepared context, `system` its prompt.
/// The answer stays in the run; nothing is written anywhere.
pub(crate) async fn compose(inner: Arc<Inner>, run_id: String, system: String, input: String) {
    let _end = EndGuard {
        inner: inner.clone(),
        run_id: run_id.clone(),
    };
    let outcome = compose_turn(&inner, &run_id, &system, input).await;
    report(&inner, &run_id, outcome);
}

async fn compose_turn(inner: &Arc<Inner>, run_id: &str, system: &str, input: String) -> Outcome {
    let ready = match inner.gate(AssistantPurpose::Summary).await {
        Ok(Gate::Ready(ready)) => ready,
        Ok(Gate::NeedsConsent) => return Outcome::NeedsConsent,
        Err(error) => return Outcome::Failed(error.code),
    };
    let messages = [ChatMessage::User(input)];
    let max_output = ready
        .target
        .output_length
        .map_or(COMPOSE_OUTPUT_CAP, |n| n.min(COMPOSE_OUTPUT_CAP));
    let turn = match model_turn(
        inner,
        run_id,
        &ready,
        system,
        &messages,
        &[],
        Some(max_output),
    )
    .await
    {
        Ok(turn) => turn,
        Err(TurnFailure { code, .. }) => return Outcome::Failed(code),
    };
    if turn.text.trim().is_empty() {
        return Outcome::Failed(ErrorCode::AiInvalidResponse);
    }
    // Cut off by the cap: shown with a warning, the user decides.
    if turn.reason == Some(FinishReason::Length) {
        return Outcome::Finished(FinishedReason::Length);
    }
    Outcome::Finished(FinishedReason::Stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::PreviousFlags;
    use serde_json::json;

    #[test]
    fn estimates_count_cjk_densely() {
        assert_eq!(estimate("abcdefgh"), 2);
        assert_eq!(estimate("你好"), 2);
        assert_eq!(estimate(""), 0);
    }

    #[test]
    fn the_estimate_counts_reasoning_that_will_be_sent() {
        use crate::ai::{reasoning::ReasoningField, settings::AiProtocol};
        let here = ReasoningOrigin {
            protocol: AiProtocol::OpenaiCompatible,
            connection_id: "c".into(),
            base_url: "https://x/v1".into(),
            model: "m".into(),
        };
        let messages = [ChatMessage::Assistant {
            text: "abcd".into(),
            tool_calls: Vec::new(),
            reasoning: Some(AssistantReasoning {
                origin: here.clone(),
                echo: Some(ReasoningEcho::Field {
                    field: ReasoningField::ReasoningContent,
                    text: "想想看".into(),
                }),
                spans: Vec::new(),
            }),
        }];
        assert_eq!(estimate_messages(&messages, &here), 1 + 3);
        let mut elsewhere = here;
        elsewhere.model = "n".into();
        assert_eq!(estimate_messages(&messages, &elsewhere), 1);
    }

    #[test]
    fn summaries_are_structured_and_bounded() {
        let found = summarize(
            "mail_search",
            &json!({}),
            &json!({"emails": [{"id": "a"}, {"id": "b"}]}),
            &TrustedOutput::default(),
        );
        assert_eq!(found, ToolActivitySummary::Found { count: 2 });
        let changed = summarize(
            "mail_archive",
            &json!({"emailIds": ["a", "b"]}),
            &json!({"processedCount": 2, "changedCount": 1}),
            &TrustedOutput::default(),
        );
        assert_eq!(
            changed,
            ToolActivitySummary::Changed {
                count: 1,
                email_ids: vec!["a".into(), "b".into()],
                undo: None,
            }
        );
        let flags = summarize(
            "mail_flags",
            &json!({"emailIds": ["a", "b", "c"], "isRead": true, "isStarred": true}),
            &json!({"results": [
                {"emailId": "a", "isRead": {"status": "queued"}},
                {"emailId": "b", "isRead": {"status": "unchanged"}},
                {"emailId": "c", "isStarred": {"status": "failed", "errorCode": "notFound"}},
            ]}),
            &TrustedOutput {
                previous_flags: vec![
                    PreviousFlags {
                        email_id: "a".into(),
                        is_read: false,
                        is_starred: true,
                    },
                    PreviousFlags {
                        email_id: "b".into(),
                        is_read: true,
                        is_starred: false,
                    },
                ],
                ..TrustedOutput::default()
            },
        );
        assert_eq!(
            flags,
            ToolActivitySummary::Changed {
                count: 1,
                email_ids: vec!["a".into()],
                undo: Some(ToolUndo::Flags {
                    restore: vec![FlagRestore {
                        email_id: "a".into(),
                        is_read: Some(false),
                        is_starred: None,
                    }]
                }),
            }
        );
        let draft = summarize(
            "draft_create",
            &json!({}),
            &json!({"draftId": "d1", "subject": "Hi", "accountId": "x"}),
            &TrustedOutput::default(),
        );
        assert_eq!(
            draft,
            ToolActivitySummary::Draft {
                draft_id: "d1".into(),
                subject: "Hi".into()
            }
        );
        assert_eq!(
            summarize(
                "accounts_refresh_sync",
                &json!({}),
                &json!({"accepted": true}),
                &TrustedOutput::default()
            ),
            ToolActivitySummary::Done
        );
    }
}
