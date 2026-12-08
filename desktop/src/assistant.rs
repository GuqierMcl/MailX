//! Built-in assistant commands. Main window only: the composer windows and
//! mail content never reach them (`window_access`, capabilities). The run
//! itself lives in `mailx_core::Assistant`; this module delegates through
//! `mailx_host_rpc`.

use crate::rpc_bridge::desktop_rpc_commands;

/// Pushed to the main window for every assistant event.
pub(crate) const EVENT: &str = "mailx://assistant";
/// Pushed to the main window when saved conversations changed.
pub(crate) const CONVERSATIONS_EVENT: &str = "mailx://assistant-conversations";

desktop_rpc_commands!(
    assistant_start,
    assistant_cancel,
    assistant_snapshot,
    assistant_respond,
    assistant_grant_consent,
    assistant_revoke_consent,
    assistant_list_conversations,
    assistant_get_conversation,
    assistant_delete_conversation,
    assistant_clear_conversations,
    assistant_email_summary,
    assistant_clear_email_summaries,
);
