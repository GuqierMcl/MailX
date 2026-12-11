//! Desktop-only OpenPGP command (docs/architecture/openpgp.md). The key
//! manager, compose status and decryption commands are shared domain RPC
//! (`mailx-host-rpc`); a secret key backup is written by `attachments_save`.
use mailx_core::ApiResult;
use mailx_host_rpc::EmailIdArgs;
use tauri::{State, WebviewWindow};

use crate::commands::{authorize, parse, respond};
use crate::state::DesktopState;

/// Decrypts a PGP/MIME message for the isolated body view; the HTML stays in
/// the body protocol's memory for the token's life.
#[tauri::command]
pub(crate) async fn openpgp_prepare_body(
    window: WebviewWindow,
    state: State<'_, DesktopState>,
    protocol: State<'_, std::sync::Arc<crate::body_protocol::BodyProtocol>>,
    request: tauri::ipc::Request<'_>,
) -> Result<ApiResult<crate::body_protocol::PreparedBody>, ()> {
    let parsed = authorize(&window, "openpgp_prepare_body")
        .and_then(|_| parse::<EmailIdArgs>(request.body()));
    let result = async {
        let args = parsed?;
        protocol
            .prepare_openpgp(&state.core()?, args.email_id)
            .await
    }
    .await;
    Ok(respond(result))
}
