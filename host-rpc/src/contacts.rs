//! Contact book, group, suggestion, suppression, vCard, sender aggregation,
//! and priority/block rule commands.

use mailx_core::{
    AppError, MailCategory, SenderRuleState, SettingsPatch, UpsertContactGroupInput,
    UpsertContactInput,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SuggestContactsArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub include_groups: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListCollectedContactsArgs {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSuggestionSuppressionArgs {
    pub address: String,
    pub suppressed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportContactsVcardArgs {
    pub vcard_text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportContactsVcardArgs {
    #[serde(default)]
    pub contact_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetAutoSavePreferenceArgs {
    #[serde(default)]
    pub auto_save_contacts: Option<bool>,
    #[serde(default)]
    pub auto_save_contacts_prompt_dismissed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetContactAggregationArgs {
    pub address: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    pub aggregated: bool,
    #[serde(default)]
    pub custom_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenameContactAggregationArgs {
    pub address: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub custom_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InspectContactAggregationArgs {
    pub address: String,
    #[serde(default)]
    pub sender_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetSenderRuleArgs {
    pub address: String,
    pub is_priority: bool,
    pub is_blocked: bool,
    #[serde(default)]
    pub category_override: Option<MailCategory>,
    #[serde(default)]
    pub show_in_main_list: bool,
}

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "contacts_list" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.list_contacts()).await?)
            }
            .await,
        ),
        "contacts_upsert" => Some(
            async {
                let args: WriteArgs<UpsertContactInput> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.upsert_contact(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "contacts_delete" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.delete_contact(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "contacts_list_groups" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.list_contact_groups()).await?)
            }
            .await,
        ),
        "contacts_upsert_group" => Some(
            async {
                let args: WriteArgs<UpsertContactGroupInput> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.upsert_contact_group(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "contacts_delete_group" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.delete_contact_group(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "contacts_list_collected" => Some(
            async {
                let args: ListCollectedContactsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.list_collected_contacts(args.query.as_deref(), args.limit)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "contacts_list_suppressions" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(|core| core.list_suppressed_suggestions())
                        .await?,
                )
            }
            .await,
        ),
        "contacts_set_suppression" => Some(
            async {
                let args: SetSuggestionSuppressionArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.set_suggestion_suppression(&args.address, args.suppressed)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "contacts_import_vcard" => Some(
            async {
                let args: ImportContactsVcardArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.import_contacts_vcard(&args.vcard_text))
                        .await?,
                )
            }
            .await,
        ),
        "contacts_export_vcard" => Some(
            async {
                let args: ExportContactsVcardArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.export_contacts_vcard(args.contact_ids.as_deref())
                    })
                    .await?,
                )
            }
            .await,
        ),
        "contacts_set_auto_save_preference" => Some(
            async {
                let args: SetAutoSavePreferenceArgs = parse_args(payload)?;
                let mut compose = ctx
                    .run_settings(|store| store.get())
                    .await?
                    .settings
                    .compose;
                if let Some(enabled) = args.auto_save_contacts {
                    compose.auto_save_contacts = enabled;
                }
                if let Some(dismissed) = args.auto_save_contacts_prompt_dismissed {
                    compose.auto_save_contacts_prompt_dismissed = dismissed;
                }
                let snapshot = crate::settings::apply_settings_patch(
                    ctx,
                    SettingsPatch {
                        compose: Some(compose),
                        ..Default::default()
                    },
                )
                .await?;
                to_json(snapshot)
            }
            .await,
        ),
        "contacts_list_aggregations" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(|core| core.list_contact_aggregations())
                        .await?,
                )
            }
            .await,
        ),
        "contacts_set_aggregation" => Some(
            async {
                let args: SetContactAggregationArgs = parse_args(payload)?;
                let previous = ctx
                    .run_core(move |core| {
                        core.set_contact_aggregation(
                            &args.address,
                            args.sender_name.as_deref(),
                            args.aggregated,
                            args.custom_name.as_deref(),
                        )
                    })
                    .await?;
                to_json(previous)
            }
            .await,
        ),
        "contacts_rename_aggregation" => Some(
            async {
                let args: RenameContactAggregationArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.rename_contact_aggregation(
                            &args.address,
                            args.sender_name.as_deref(),
                            args.custom_name.as_deref(),
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "contacts_inspect_aggregation" => Some(
            async {
                let args: InspectContactAggregationArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.inspect_contact_aggregation(&args.address, args.sender_name.as_deref())
                    })
                    .await?,
                )
            }
            .await,
        ),
        "contacts_list_sender_rules" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.list_sender_rules()).await?)
            }
            .await,
        ),
        "contacts_set_sender_rule" => Some(
            async {
                let args: SetSenderRuleArgs = parse_args(payload)?;
                let blocked_target = args.is_blocked.then(|| args.address.clone());
                let next_state = SenderRuleState {
                    is_priority: args.is_priority,
                    is_blocked: args.is_blocked,
                    category_override: args.category_override,
                    show_in_main_list: args.show_in_main_list,
                };
                let result = ctx
                    .run_core(move |core| core.set_sender_rule(&args.address, next_state))
                    .await?;
                if let Some(address) = blocked_target {
                    ctx.on_sender_blocked(&address);
                }
                to_json(result)
            }
            .await,
        ),
        "contacts_suggest" => Some(
            async {
                let args: SuggestContactsArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.mail_contacts_with_options(
                            &args.query,
                            args.limit,
                            args.include_groups,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
