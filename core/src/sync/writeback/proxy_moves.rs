//! Exchange moves return an item id, not a folder UID. Keep the durable
//! receipt independent of surrogate allocation so recovery never repeats a POST.
use super::move_worker::{MoveReport, MoveStore};
use crate::{
    AppError,
    accounts::{AccountService, lock_service},
    ews::{EwsClient, EwsError},
    graph::{GraphClient, GraphError},
    mail::PROXY_GENERATION,
    storage::{
        messages::SyncTarget,
        moves::{
            PendingMove,
            journal::{Command, Receipt, Step},
            settlement::Decision,
        },
    },
};
use std::sync::{Arc, Mutex};

pub(crate) enum Provider<'a> {
    Graph(&'a GraphClient),
    Ews(&'a mut EwsClient),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Blocked,
    OAuthRejected,
    Policy,
    Disconnected,
}

enum Response {
    Mapped(Receipt),
    MissingId,
    NotFound,
    Refused,
    InvalidFolder,
    Blocked(Stop),
    Unknown,
}

impl Provider<'_> {
    async fn send(&mut self, item: &str, destination: &str) -> Response {
        match self {
            Self::Graph(client) => match client.move_with_receipt(item, destination).await {
                Ok(Some(item)) => Response::Mapped(Receipt::Remote {
                    id: item.id,
                    change_key: item.change_key,
                }),
                Ok(None) => Response::MissingId,
                Err(GraphError::NotFound) => Response::NotFound,
                Err(GraphError::SignInRequired) => Response::Blocked(Stop::Blocked),
                Err(GraphError::Authentication) => Response::Blocked(Stop::OAuthRejected),
                Err(GraphError::Forbidden) => Response::Blocked(Stop::Policy),
                Err(GraphError::BadRequest | GraphError::FolderRejected) => Response::Refused,
                Err(_) => Response::Unknown,
            },
            Self::Ews(client) => match client.move_item(item, destination).await {
                Ok(Some((id, change_key))) => Response::Mapped(Receipt::Remote { id, change_key }),
                Ok(None) => Response::MissingId,
                Err(EwsError::NotFound) => Response::NotFound,
                Err(EwsError::Authentication | EwsError::AuthUnsupported) => {
                    Response::Blocked(Stop::Blocked)
                }
                Err(EwsError::Server { code })
                    if matches!(
                        code.as_str(),
                        "ErrorFolderNotFound" | "ErrorInvalidFolderId"
                    ) =>
                {
                    Response::InvalidFolder
                }
                Err(EwsError::Server { code })
                    if matches!(
                        code.as_str(),
                        "ErrorInvalidFolderTypeForOperation" | "ErrorQuotaExceeded"
                    ) =>
                {
                    Response::Refused
                }
                Err(_) => Response::Unknown,
            },
        }
    }

    /// Collect this round's receipts before landing any of them. Duplicate
    /// destinations must be visible to both claimants, even after a crash.
    pub(crate) async fn push(
        &mut self,
        service: &Arc<Mutex<AccountService>>,
        account: &str,
        source: &str,
        rows: Vec<PendingMove>,
        report: &mut MoveReport,
    ) -> Result<(), Stop> {
        let command = match self {
            Self::Graph(_) => Command::Graph,
            Self::Ews(_) => Command::Ews,
        };
        let mut ready = Vec::new();
        let mut result = Ok(());
        let mut rows = rows.into_iter();
        while let Some(mut row) = rows.next() {
            if row.progress.account_id != account
                || row.progress.source_id != source
                || row.uid_validity != PROXY_GENERATION.get()
            {
                report.waiting += 1;
                continue;
            }
            match row.progress.step {
                Step::Moved if row.progress.remote_id.is_some() => {
                    ready.push(row);
                    continue;
                }
                Step::Unsent => (),
                _ => {
                    report.record(service.as_ref(), &row, verify("unknown_response"));
                    continue;
                }
            }
            let item = match prepare_item(service, command, &mut row) {
                Ok(Some(item)) => item,
                Ok(None) => {
                    report.record(service.as_ref(), &row, verify("missing_source_mapping"));
                    continue;
                }
                Err(_) => {
                    report.waiting += 1;
                    continue;
                }
            };
            let decision = match self.send(&item, &row.target_remote_name).await {
                Response::Mapped(receipt) => {
                    if service
                        .save(std::slice::from_mut(&mut row), &[receipt])
                        .is_ok_and(|v| v == [true])
                    {
                        ready.push(row);
                    } else {
                        report.waiting += 1;
                    }
                    continue;
                }
                Response::MissingId => verify("missing_remote_id"),
                Response::NotFound => verify("item_not_found"),
                Response::Refused => Decision::Refused,
                Response::InvalidFolder => Decision::Return,
                Response::Blocked(reason) => {
                    result = Err(reason);
                    Decision::Blocked
                }
                Response::Unknown => {
                    result = Err(Stop::Disconnected);
                    verify("unknown_response")
                }
            };
            report.record(service.as_ref(), &row, decision);
            if result.is_err() {
                report.waiting += rows.len();
                break;
            }
        }
        for row in ready {
            let service = service.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                let mut guard = lock_service(&service);
                let storage = guard.storage_mut();
                let Some(uid) = storage.map_move_receipt(&row, command)? else {
                    return storage.settle_move(&row, verify("mapping_changed"));
                };
                storage.settle_move(&row, Decision::Land(uid))
            })
            .await;
            match outcome {
                Ok(outcome) => report.record_outcome(outcome),
                Err(_) => report.waiting += 1,
            }
        }
        result
    }
}

fn verify(reason: &'static str) -> Decision {
    Decision::Verify {
        reason,
        pending: true,
        source_gone: false,
    }
}

// Read the mapping and claim its exact source before releasing the account
// service. No other local mapping update may intervene between these steps.
fn prepare_item(
    service: &Arc<Mutex<AccountService>>,
    command: Command,
    row: &mut PendingMove,
) -> Result<Option<String>, AppError> {
    let target = SyncTarget {
        account_id: row.progress.account_id.clone(),
        mailbox_source_id: row.progress.source_id.clone(),
        folder_id: row.folder_id.clone(),
        uid_validity: row.uid_validity,
    };
    let mut guard = lock_service(service);
    let item = match command {
        Command::Graph => guard.graph_item(&target, row.uid)?.map(|item| item.item_id),
        Command::Ews => guard.ews_item(&target, row.uid)?.map(|item| item.item_id),
        _ => unreachable!(),
    };
    if item.is_some() {
        row.target_uid_validity = Some(PROXY_GENERATION.get());
        if !guard
            .storage_mut()
            .prepare_move_command(std::slice::from_mut(row), command)?
        {
            return Err(AppError::new(crate::ErrorCode::Conflict));
        }
    }
    Ok(item)
}
