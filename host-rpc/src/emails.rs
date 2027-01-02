//! Email listing, reading, flags, deletion, moving, archiving, snoozing, avatars, and cache commands.

use mailx_core::{
    AppError, ArchiveInboxCategoryRequest, CleanupSubscriptionsRequest, EmailListQuery, FlagChange,
    ListSubscriptionsRequest, MailChangeSource, MailOverviewQuery, MarkReadScope, MessageFlag,
    OneClickUnsubscribeRequest, RestoreEmailsCategoryRequest, SetEmailTagsRequest,
    SetEmailsCategoryRequest, SetSubscriptionStateRequest, SubscriptionCleanupAction,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{BatchIdArgs, EmailIdArgs, EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailListArgs {
    pub query: EmailListQuery,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailOverviewArgs {
    pub query: MailOverviewQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveToLocalArgs {
    pub email_ids: Vec<String>,
    pub target_folder_id: String,
    #[serde(default)]
    pub delete_original: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchBodyArgs {
    pub email_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestPreviewsArgs {
    pub email_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerificationCodeStatusArgs {
    pub email_id: String,
    pub allow_fetch: bool,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FlagName {
    Read,
    Starred,
}

impl FlagName {
    fn into_core(self) -> MessageFlag {
        match self {
            Self::Read => MessageFlag::Read,
            Self::Starred => MessageFlag::Starred,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FlagOutcome {
    Unchanged,
    /// Saved; the server is updated in the background.
    Queued,
    /// Saved on this device only: the server cannot keep a starred flag here.
    LocalOnly,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetFlagArgs {
    pub email_id: String,
    pub flag: FlagName,
    pub wanted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetFlagsArgs {
    pub email_ids: Vec<String>,
    pub flag: FlagName,
    pub wanted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetEmailTagsArgs {
    #[serde(default)]
    pub undo_version: Option<String>,
    pub email_ids: Vec<String>,
    #[serde(default)]
    pub add_tag_ids: Vec<String>,
    #[serde(default)]
    pub remove_tag_ids: Vec<String>,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeleteEmailsArgs {
    pub email_ids: Vec<String>,
    pub confirmed_permanent: bool,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveEmailsArgs {
    pub email_ids: Vec<String>,
    pub target_folder_id: String,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveEmailsArgs {
    pub email_ids: Vec<String>,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrateLocalArchivesArgs {
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub account_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UndoTokenArgs {
    pub undo_token: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnoozeEmailsArgs {
    pub email_ids: Vec<String>,
    pub snoozed_until: String,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnsnoozeEmailsArgs {
    pub email_ids: Vec<String>,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AcknowledgeSnoozeArgs {
    pub email_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WatchReplyEmailsArgs {
    pub email_ids: Vec<String>,
    pub due_at: String,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnwatchReplyEmailsArgs {
    pub email_ids: Vec<String>,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListRemindersArgs {
    #[serde(default)]
    pub account_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DismissRemindersArgs {
    #[serde(default)]
    pub reminder_ids: Vec<String>,
    #[serde(default)]
    pub email_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SnoozeReminderArgs {
    pub reminder_id: String,
    pub due_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetReplyDismissedArgs {
    pub email_ids: Vec<String>,
    pub dismissed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarkScopeReadArgs {
    pub scope: MarkReadScope,
    pub account_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectEmailsArgs {
    pub query: EmailListQuery,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AvatarArgs {
    pub account_id: String,
    pub address: String,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "emails_list" => Some(
            async {
                let args: EmailListArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.list_emails(&args.query))
                        .await?,
                )
            }
            .await,
        ),
        "emails_save_to_local" => Some(
            async {
                let args: SaveToLocalArgs = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(
                    core.save_emails_to_local(
                        &args.email_ids,
                        &args.target_folder_id,
                        args.delete_original,
                    )
                    .await?,
                )
            }
            .await,
        ),
        "emails_overview" => Some(
            async {
                let args: EmailOverviewArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.mail_overview(&args.query))
                        .await?,
                )
            }
            .await,
        ),
        "emails_get" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(core.get_email_async(args.email_id).await?)
            }
            .await,
        ),
        "emails_get_conversation" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.mail_conversation(&args.email_id))
                        .await?,
                )
            }
            .await,
        ),
        "emails_header_insights" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.email_header_insights(&args.email_id))
                        .await?,
                )
            }
            .await,
        ),
        "emails_fetch_body" => Some(
            async {
                let args: FetchBodyArgs = parse_args(payload)?;
                let core = ctx.core()?;
                let detail = if args.force {
                    core.refetch_body(args.email_id).await?
                } else {
                    core.fetch_body(args.email_id).await?
                };
                to_json(detail)
            }
            .await,
        ),
        "emails_verification_code_status" => Some(
            async {
                let args: VerificationCodeStatusArgs = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(
                    Box::pin(core.verification_code_status(args.email_id, args.allow_fetch))
                        .await?,
                )
            }
            .await,
        ),
        "emails_request_previews" => Some(
            async {
                let args: RequestPreviewsArgs = parse_args(payload)?;
                ctx.core()?.request_previews(args.email_ids);
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_warm_body_session" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                ctx.core()?.warm_body_session(args.email_id);
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_set_flag" => Some(
            async {
                let args: SetFlagArgs = parse_args(payload)?;
                let outcome = ctx
                    .run_core(move |core| {
                        Ok(
                            match core.set_message_flag(
                                &args.email_id,
                                args.flag.into_core(),
                                args.wanted,
                            )? {
                                FlagChange::Unchanged => FlagOutcome::Unchanged,
                                FlagChange::Queued => FlagOutcome::Queued,
                                FlagChange::LocalOnly => FlagOutcome::LocalOnly,
                            },
                        )
                    })
                    .await?;
                to_json(outcome)
            }
            .await,
        ),
        "emails_delete" => Some(
            async {
                let args: DeleteEmailsArgs = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| {
                        core.delete_emails_partial(
                            &args.email_ids,
                            args.confirmed_permanent,
                            args.partial,
                        )
                    })
                    .await?;
                ctx.on_badge_changed();
                to_json(result)
            }
            .await,
        ),
        "emails_undo_delete" => Some(
            async {
                let args: BatchIdArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.undo_delete(&args.batch_id))
                    .await?;
                ctx.on_badge_changed();
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_move" => Some(
            async {
                let args: MoveEmailsArgs = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| {
                        core.move_emails(&args.email_ids, &args.target_folder_id, args.partial)
                    })
                    .await?;
                ctx.on_badge_changed();
                to_json(result)
            }
            .await,
        ),
        "emails_undo_move" => Some(
            async {
                let args: BatchIdArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.undo_move(&args.batch_id))
                    .await?;
                ctx.on_badge_changed();
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_move_batches" => Some(
            async {
                let args: WriteArgs<mailx_core::MoveBatchQuery> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.move_batches(args.request))
                    .await?;

                to_json(result)
            }
            .await,
        ),
        "emails_move_details" => Some(
            async {
                let args: WriteArgs<mailx_core::MoveDetailQuery> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.move_details(args.request))
                    .await?;

                to_json(result)
            }
            .await,
        ),
        "emails_claim_move_notice" => Some(
            async {
                let args: WriteArgs<mailx_core::MoveBatchKey> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.claim_move_notice(args.request))
                    .await?;

                to_json(result)
            }
            .await,
        ),
        "emails_recheck_move" => Some(
            async {
                let args: WriteArgs<mailx_core::MoveOriginal> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.recheck_move(args.request))
                    .await?;

                to_json(result)
            }
            .await,
        ),
        "emails_save_move_original" => Some(
            async {
                let args: WriteArgs<mailx_core::SaveMoveOriginal> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.save_move_original(args.request))
                    .await?;
                ctx.on_badge_changed();
                to_json(result)
            }
            .await,
        ),
        "emails_discard_move_flag" => Some(
            async {
                let args: WriteArgs<mailx_core::DiscardMoveFlag> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.discard_move_flag(args.request))
                    .await?;

                to_json(result)
            }
            .await,
        ),
        "emails_clear_move_pin" => Some(
            async {
                let args: WriteArgs<mailx_core::MoveOriginal> = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| core.clear_move_pin(args.request))
                    .await?;

                to_json(result)
            }
            .await,
        ),
        "emails_archive" => Some(
            async {
                let args: ArchiveEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.change_email_archive_partial(
                            &args.email_ids,
                            true,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_unarchive" => Some(
            async {
                let args: ArchiveEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.change_email_archive_partial(
                            &args.email_ids,
                            false,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_archive_category" => Some(
            async {
                let args: ArchiveInboxCategoryRequest = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.archive_inbox_category(args, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_migrate_local_archives" => Some(
            async {
                let args: MigrateLocalArchivesArgs = parse_args(payload)?;
                if args.account_id.is_some() && args.account_ids.is_some() {
                    return Err(AppError::validation("accountIds"));
                }
                let scoped = match (args.account_ids, args.account_id) {
                    (Some(ids), _) => Some(ids),
                    (None, Some(id)) => Some(vec![id]),
                    (None, None) => None,
                };
                to_json(
                    ctx.run_core(move |core| {
                        core.migrate_local_archives_for_accounts(scoped.as_deref())
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_set_tags" => Some(
            async {
                let args: SetEmailTagsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.set_email_tags(
                            &SetEmailTagsRequest {
                                undo_version: args.undo_version,
                                email_ids: args.email_ids,
                                add_tag_ids: args.add_tag_ids,
                                remove_tag_ids: args.remove_tag_ids,
                            },
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_set_category" => Some(
            async {
                let args: WriteArgs<SetEmailsCategoryRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.set_emails_category(&args.request, MailChangeSource::User)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_restore_category" => Some(
            async {
                let args: WriteArgs<RestoreEmailsCategoryRequest> = parse_args(payload)?;
                ctx.run_core(move |core| {
                    core.restore_emails_category(&args.request, MailChangeSource::User)
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_undo_archive" => Some(
            async {
                let args: UndoTokenArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.undo_archive(&args.undo_token))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_set_aside" => Some(
            async {
                let args: ArchiveEmailsArgs = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| {
                        core.change_email_set_aside_partial(
                            &args.email_ids,
                            true,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?;
                ctx.on_badge_changed();
                to_json(result)
            }
            .await,
        ),
        "emails_unset_aside" => Some(
            async {
                let args: ArchiveEmailsArgs = parse_args(payload)?;
                let result = ctx
                    .run_core(move |core| {
                        core.change_email_set_aside_partial(
                            &args.email_ids,
                            false,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?;
                ctx.on_badge_changed();
                to_json(result)
            }
            .await,
        ),
        "emails_undo_set_aside" => Some(
            async {
                let args: UndoTokenArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.undo_email_set_aside(&args.undo_token))
                    .await?;
                ctx.on_badge_changed();
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_snooze" => Some(
            async {
                let args: SnoozeEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.change_email_snooze_partial(
                            &args.email_ids,
                            Some(&args.snoozed_until),
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_unsnooze" => Some(
            async {
                let args: UnsnoozeEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.change_email_snooze_partial(
                            &args.email_ids,
                            None,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_undo_snooze" => Some(
            async {
                let args: UndoTokenArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.undo_email_snooze(&args.undo_token))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_acknowledge_snooze" => Some(
            async {
                let args: AcknowledgeSnoozeArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.acknowledge_email_snooze(&args.email_ids))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_watch_reply" => Some(
            async {
                let args: WatchReplyEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.change_email_watch_reply_partial(
                            &args.email_ids,
                            Some(&args.due_at),
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_unwatch_reply" => Some(
            async {
                let args: UnwatchReplyEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.change_email_watch_reply_partial(
                            &args.email_ids,
                            None,
                            args.partial,
                            MailChangeSource::User,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_undo_watch_reply" => Some(
            async {
                let args: UndoTokenArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.undo_email_watch_reply(&args.undo_token))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "reminders_list" => Some(
            async {
                let args: ListRemindersArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.list_reminders(args.account_ids.as_deref()))
                        .await?,
                )
            }
            .await,
        ),
        "reminders_dismiss" => Some(
            async {
                let args: DismissRemindersArgs = parse_args(payload)?;
                ctx.run_core(move |core| {
                    core.dismiss_reminders(&args.reminder_ids, &args.email_ids)
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "reminders_snooze" => Some(
            async {
                let args: SnoozeReminderArgs = parse_args(payload)?;
                ctx.run_core(move |core| core.snooze_reminder(&args.reminder_id, &args.due_at))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_set_reply_dismissed" => Some(
            async {
                let args: SetReplyDismissedArgs = parse_args(payload)?;
                ctx.run_core(move |core| {
                    core.set_email_reply_dismissed(&args.email_ids, args.dismissed)
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "emails_set_flags" => Some(
            async {
                let args: SetFlagsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.set_emails_flag(&args.email_ids, args.flag.into_core(), args.wanted)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_mark_scope_read" => Some(
            async {
                let args: MarkScopeReadArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.mark_scope_read_for_accounts(args.scope, args.account_ids.as_deref())
                    })
                    .await?,
                )
            }
            .await,
        ),
        "emails_select" => Some(
            async {
                let args: SelectEmailsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.select_emails(&args.query))
                        .await?,
                )
            }
            .await,
        ),
        "avatars_get" => Some(
            async {
                let args: AvatarArgs = parse_args(payload)?;
                let enabled = ctx
                    .run_settings(|store| store.get())
                    .await?
                    .settings
                    .security
                    .sender_avatars;
                if !enabled {
                    return Ok(Value::Null);
                }
                let core = ctx.core()?;
                to_json(core.sender_avatar(args.account_id, args.address).await?)
            }
            .await,
        ),
        "image_cache_clear" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                ctx.run_core(|core| {
                    core.clear_image_cache();
                    Ok(())
                })
                .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        _ => None,
    }
}

pub(crate) async fn dispatch_subscriptions<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "subscriptions_list" => Some(
            async {
                let args: WriteArgs<ListSubscriptionsRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.list_subscriptions(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "subscriptions_unsubscribe_one_click" => Some(
            async {
                let args: WriteArgs<OneClickUnsubscribeRequest> = parse_args(payload)?;
                let core = ctx.core()?;
                to_json(core.unsubscribe_one_click(args.request).await?)
            }
            .await,
        ),
        "subscriptions_set_state" => Some(
            async {
                let args: WriteArgs<SetSubscriptionStateRequest> = parse_args(payload)?;
                ctx.run_core(move |core| core.set_subscription_state(args.request))
                    .await?;
                Ok(Value::Null)
            }
            .await,
        ),
        "subscriptions_cleanup" => Some(
            async {
                let args: WriteArgs<CleanupSubscriptionsRequest> = parse_args(payload)?;
                let is_trash = args.request.action == SubscriptionCleanupAction::Trash;
                let result = ctx
                    .run_core(move |core| core.cleanup_subscriptions(args.request))
                    .await?;
                if is_trash && (result.changed_count > 0 || result.deletion.is_some()) {
                    ctx.on_badge_changed();
                }
                to_json(result)
            }
            .await,
        ),
        _ => None,
    }
}
