//! OpenPGP key manager, compose status and decryption commands shared across
//! hosts (docs/architecture/openpgp.md). No command returns secret key
//! material: a secret key backup and the isolated decrypted body need host
//! file dialogs or body tokens and stay in each host.
use mailx_core::AppError;
use mailx_core::openpgp::{
    DeleteOpenPgpKeyRequest, GenerateOpenPgpKeyRequest, ImportOpenPgpKeysRequest,
    LookupOpenPgpKeyRequest, OpenPgpComposeStatusRequest, OpenPgpKeySource,
    RevokeOpenPgpKeyRequest, SetOpenPgpExpiryRequest, SetOpenPgpSenderDefaultsRequest,
    SetOpenPgpSenderKeyRequest,
};
use serde::Deserialize;
use serde_json::Value;

use crate::{EmailIdArgs, EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceArgs {
    source: OpenPgpKeySource,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FingerprintArgs {
    fingerprint: String,
}

pub async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    macro_rules! write {
        ($request:ty, $method:ident) => {
            Some(
                async {
                    let args: WriteArgs<$request> = parse_args(payload)?;
                    to_json(ctx.run_core(move |core| core.$method(args.request)).await?)
                }
                .await,
            )
        };
    }
    match command {
        "openpgp_state" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.openpgp_state()).await?)
            }
            .await,
        ),
        "openpgp_preview_import" => Some(
            async {
                let args: SourceArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.openpgp_preview_import(args.source))
                        .await?,
                )
            }
            .await,
        ),
        "openpgp_import" => write!(ImportOpenPgpKeysRequest, openpgp_import),
        "openpgp_delete_key" => write!(DeleteOpenPgpKeyRequest, openpgp_delete_key),
        "openpgp_export_public_key" => Some(
            async {
                let args: FingerprintArgs = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.openpgp_export_public_key(&args.fingerprint))
                        .await?,
                )
            }
            .await,
        ),
        "openpgp_set_sender_key" => write!(SetOpenPgpSenderKeyRequest, openpgp_set_sender_key),
        "openpgp_set_sender_defaults" => {
            write!(SetOpenPgpSenderDefaultsRequest, openpgp_set_sender_defaults)
        }
        // Generating (RSA especially) and signing take a moment; `run_core`
        // keeps them off the async runtime.
        "openpgp_generate_key" => write!(GenerateOpenPgpKeyRequest, openpgp_generate_key),
        "openpgp_set_expiry" => write!(SetOpenPgpExpiryRequest, openpgp_set_expiry),
        "openpgp_revoke_key" => write!(RevokeOpenPgpKeyRequest, openpgp_revoke_key),
        "openpgp_compose_status" => write!(OpenPgpComposeStatusRequest, openpgp_compose_status),
        // Online only when the user searches, through the account's route.
        "openpgp_lookup_key" => Some(
            async {
                let args: WriteArgs<LookupOpenPgpKeyRequest> = parse_args(payload)?;
                to_json(ctx.core()?.openpgp_lookup_key(args.request).await?)
            }
            .await,
        ),
        // Decrypts in memory for the caller; nothing is stored.
        "openpgp_decrypt_message" => Some(
            async {
                let args: EmailIdArgs = parse_args(payload)?;
                to_json(ctx.core()?.openpgp_decrypt_message(args.email_id).await?)
            }
            .await,
        ),
        _ => None,
    }
}
