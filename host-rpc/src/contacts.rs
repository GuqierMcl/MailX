//! Contact suggestion, sender aggregation, and priority/block rule commands.

use mailx_core::{AppError, MailCategory, SenderRuleState};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SuggestContactsArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetContactAggregationArgs {
    pub address: String,
    pub aggregated: bool,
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
                ctx.run_core(move |core| {
                    core.set_contact_aggregation(&args.address, args.aggregated)
                })
                .await?;
                Ok(Value::Null)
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
                    ctx.run_core(move |core| core.mail_contacts(&args.query, args.limit))
                        .await?,
                )
            }
            .await,
        ),
        _ => None,
    }
}
