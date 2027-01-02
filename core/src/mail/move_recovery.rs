//! Recovery snapshots expose no provider coordinates, body bytes or paths.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveBatchCursor {
    pub updated_at: String,
    pub batch_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveBatchQuery {
    pub account_id: String,
    pub before: Option<MoveBatchCursor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveBatch {
    pub batch_id: String,
    pub updated_at: String,
    pub version: String,
    pub total: u32,
    pub executing: u32,
    pub pending: u32,
    pub unresolved: u32,
    pub confirmed: u32,
    pub returned: u32,
    pub cancelled: u32,
    pub unconfirmed: u32,
    pub needs_notice: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveBatchPage {
    pub batches: Vec<MoveBatch>,
    pub next: Option<MoveBatchCursor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveBatchKey {
    pub account_id: String,
    pub batch_id: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveDetailQuery {
    pub batch: MoveBatchKey,
    pub after: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveOriginal {
    pub batch: MoveBatchKey,
    pub email_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveFlagIntent {
    pub flag: String,
    pub wanted: bool,
    pub operation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum MoveItemState {
    Executing,
    Pending,
    Unresolved,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveItem {
    pub email_id: String,
    pub subject: String,
    pub state: MoveItemState,
    pub reason: Option<String>,
    pub has_body: bool,
    pub complete: bool,
    pub pinned: bool,
    pub has_draft: bool,
    pub action_ids: Vec<String>,
    pub flags: Vec<MoveFlagIntent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveDetailPage {
    pub items: Vec<MoveItem>,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveMoveOriginal {
    pub original: MoveOriginal,
    pub target_folder_id: String,
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiscardMoveFlag {
    pub original: MoveOriginal,
    pub flag: String,
    pub operation: String,
}
