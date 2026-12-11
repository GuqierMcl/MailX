//! Shared host-agnostic E2EE configuration sync RPC commands.

use mailx_core::{
    AppError, E2eeChangePassphraseRequest, E2eeConnectionTestInput, E2eeRecoveryKeyRequest,
    E2eeResetPassphraseRequest, E2eeSetupOrUnlockRequest, E2eeSyncConfigInput,
};
use serde_json::Value;

use crate::{EmptyArgs, HostRpcContext, WriteArgs, parse_args, to_json};

pub(crate) async fn dispatch<C: HostRpcContext>(
    ctx: &C,
    command: &str,
    payload: Value,
) -> Option<Result<Value, AppError>> {
    match command {
        "e2ee_sync_status" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.e2ee_sync().status()).await?)
            }
            .await,
        ),
        "e2ee_sync_save_config" => Some(
            async {
                let args: WriteArgs<E2eeSyncConfigInput> = parse_args(payload)?;
                to_json(
                    ctx.run_core(move |core| core.e2ee_sync().save_config(args.request))
                        .await?,
                )
            }
            .await,
        ),
        "e2ee_sync_test_connection" => Some(
            async {
                let args: WriteArgs<E2eeConnectionTestInput> = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.test_connection(args.request).await?)
            }
            .await,
        ),
        "e2ee_sync_setup_or_unlock" => Some(
            async {
                let args: WriteArgs<E2eeSetupOrUnlockRequest> = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.setup_or_unlock(args.request).await?)
            }
            .await,
        ),
        "e2ee_sync_change_passphrase" => Some(
            async {
                let args: WriteArgs<E2eeChangePassphraseRequest> = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.change_passphrase(args.request).await?)
            }
            .await,
        ),
        "e2ee_sync_recovery_key" => Some(
            async {
                let args: WriteArgs<E2eeRecoveryKeyRequest> = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.recovery_key(args.request).await?)
            }
            .await,
        ),
        "e2ee_sync_reset_passphrase" => Some(
            async {
                let args: WriteArgs<E2eeResetPassphraseRequest> = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.reset_passphrase(args.request).await?)
            }
            .await,
        ),
        "e2ee_sync_lock" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.e2ee_sync().lock()).await?)
            }
            .await,
        ),
        "e2ee_sync_disconnect" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                to_json(ctx.run_core(|core| core.e2ee_sync().disconnect()).await?)
            }
            .await,
        ),
        "e2ee_sync_run_now" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.run_now().await?)
            }
            .await,
        ),
        "e2ee_sync_restore_from_remote" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.restore_from_remote().await?)
            }
            .await,
        ),
        "e2ee_sync_clear_remote_secrets" => Some(
            async {
                let _: EmptyArgs = parse_args(payload)?;
                let mgr = ctx.core()?.e2ee_sync();
                to_json(mgr.clear_remote_secrets().await?)
            }
            .await,
        ),
        _ => None,
    }
}
