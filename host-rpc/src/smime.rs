//! Shared S/MIME commands. Private key material is write-only through these
//! APIs; reads return certificate metadata, public PEM or in-memory plaintext.
use mailx_core::{AppError, ImportSmimeCertificateRequest, SmimeComposeStatus};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmailIdArgs, EmptyArgs, HostRpcContext, IdArgs, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteArgs {
    id: String,
    #[serde(default)]
    confirm_private_key: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComposeStatusArgs {
    pub account_id: String,
    pub sender_address: Option<String>,
    pub recipients: Vec<String>,
}

pub async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "smime_state" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.smime_state()).await?)
            }
            .await,
        ),
        "smime_import_certificate" => Some(
            async {
                let args: WriteArgs<ImportSmimeCertificateRequest> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.smime_import_certificate(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "smime_delete_certificate" => Some(
            async {
                let args: DeleteArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| {
                        core.smime_delete_certificate(&args.id, args.confirm_private_key)
                    })
                    .await?,
                )
            }
            .await,
        ),
        "smime_export_certificate" => Some(
            async {
                let args: IdArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.smime_export_certificate(&args.id))
                        .await?,
                )
            }
            .await,
        ),
        "smime_compose_status" => Some(
            async {
                let args: WriteArgs<ComposeStatusArgs> = parse_args(payload)?;
                let request = args.request;
                to_json(
                    ctx.run_core(move |core| {
                        core.smime_compose_status(
                            &request.account_id,
                            request.sender_address.as_deref(),
                            &request.recipients,
                        )
                    })
                    .await?,
                )
            }
            .await,
        ),
        "smime_process_message" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                to_json(ctx.core()?.smime_process_message(args.email_id).await?)
            }
            .await,
        ),
        _ => None,
    }
}

#[allow(dead_code)]
fn _status_type(_: SmimeComposeStatus) {}
