//! Local `.eml` / mbox import and export on top of the storage layer.
//!
//! Import reads files the host's native picker chose; nothing here accepts a
//! path from mail content. Export returns bytes to the host, never to the
//! webview, so a page cannot read files it was not given.

use std::io::BufReader;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use uuid::Uuid;

use super::MailxCore;
use crate::accounts::AccountService;
use crate::error::{AppError, ErrorCode};
use crate::mail::LocalImportReport;
use crate::mail::filename::{ensure_extension, safe_file_name};
use crate::mail::mbox::{MboxrdReader, write_mboxrd};
use crate::mail::render::{MAX_MESSAGE_BYTES, render};
use crate::storage::import_export::{LocalExportRow, LocalImportOutcome};
use crate::sync::headers::parse_file_header;

/// The most files one import request may name.
pub const MAX_IMPORT_FILES: usize = 100;

/// One message's result inside an import.
enum Step {
    Imported,
    Duplicate,
    Failed,
}

fn is_mbox(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "mbox" | "mboxrd" | "mbx"
            )
        })
}

fn store_one(
    service: &mut AccountService,
    batch_id: &str,
    folder_id: &str,
    raw: &[u8],
    imported_at: DateTime<Utc>,
) -> Result<Step, AppError> {
    if raw.is_empty() || raw.len() > MAX_MESSAGE_BYTES {
        return Ok(Step::Failed);
    }
    let message_id = Uuid::new_v4().to_string();
    let rendered = match render(raw, &message_id) {
        Ok(rendered) => rendered,
        Err(_) => return Ok(Step::Failed),
    };
    let record = parse_file_header(raw, imported_at);
    let blob = service.put_import_blob(raw)?;
    Ok(
        match service.import_local_message(
            batch_id,
            folder_id,
            &blob,
            &message_id,
            &record,
            &rendered,
        )? {
            LocalImportOutcome::Imported => Step::Imported,
            LocalImportOutcome::Duplicate => Step::Duplicate,
        },
    )
}

/// `Thu Jan  1 00:00:00 2026`, the date an mbox envelope carries.
fn mbox_date(received_at: &str) -> String {
    DateTime::parse_from_rfc3339(received_at)
        .map(|date| {
            date.with_timezone(&Utc)
                .format("%a %b %e %H:%M:%S %Y")
                .to_string()
        })
        .unwrap_or_else(|_| "Thu Jan  1 00:00:00 1970".to_owned())
}

/// Prepared local folder export metadata and ordered message rows.
///
/// Validation (including existence and `local` origin checks) runs upfront in
/// `MailxCore::prepare_local_folder_export`, while callers can stream each
/// formatted mboxrd entry without buffering the entire archive in memory.
#[derive(Debug)]
pub struct LocalFolderExportPlan {
    folder_id: String,
    filename: String,
    rows: Vec<LocalExportRow>,
}

impl LocalFolderExportPlan {
    /// Safe `.mbox` filename derived from the local folder's display name.
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Whether the folder currently holds no exportable messages.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

pub(super) fn safe_mbox_filename(folder_name: &str) -> String {
    ensure_extension(
        safe_file_name(Some(folder_name), "application/octet-stream"),
        "mbox",
    )
}

fn safe_envelope_sender(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        "MAILER-DAEMON"
    } else {
        trimmed
    }
}

pub(super) fn append_mboxrd_entry(
    out: &mut Vec<u8>,
    from_address: &str,
    received_at: &str,
    raw: &[u8],
) {
    let sender = safe_envelope_sender(from_address);
    let envelope = format!("{sender} {}", mbox_date(received_at));
    write_mboxrd(out, &envelope, raw);
}

fn append_mboxrd_row(out: &mut Vec<u8>, row: &LocalExportRow, raw: &[u8]) {
    append_mboxrd_entry(out, &row.from_address, &row.received_at, raw);
}

impl MailxCore {
    /// Imports `.eml` files and mboxrd archives into a local folder. Each file
    /// may hold one message or many; messages that cannot be parsed, or exceed
    /// the size limit, count as failed without stopping the batch. The whole
    /// batch can be undone with [`MailxCore::undo_local_import`].
    pub fn import_local_messages(
        &self,
        folder_id: &str,
        paths: &[PathBuf],
    ) -> Result<LocalImportReport, AppError> {
        if paths.is_empty() || paths.len() > MAX_IMPORT_FILES {
            return Err(AppError::new(ErrorCode::Validation));
        }
        let imported_at = Utc::now();
        let mut service = self.accounts()?;
        let (batch_id, _account_id, _source_id) = service.start_local_import(folder_id)?;
        let mut total = 0u32;
        let mut imported = 0u32;
        let mut duplicates = 0u32;
        let mut failed = 0u32;
        for path in paths {
            if is_mbox(path) {
                let Ok(file) = std::fs::File::open(path) else {
                    failed += 1;
                    continue;
                };
                let mut reader = MboxrdReader::new(BufReader::new(file));
                loop {
                    let raw = match reader.next_message() {
                        Ok(Some(raw)) => raw,
                        Ok(None) => break,
                        // A file that cannot be read further counts once and ends here.
                        Err(_) => {
                            failed += 1;
                            break;
                        }
                    };
                    total += 1;
                    match store_one(&mut service, &batch_id, folder_id, &raw, imported_at)? {
                        Step::Imported => imported += 1,
                        Step::Duplicate => duplicates += 1,
                        Step::Failed => failed += 1,
                    }
                }
            } else {
                let too_large = std::fs::metadata(path)
                    .map(|metadata| metadata.len() > MAX_MESSAGE_BYTES as u64)
                    .unwrap_or(true);
                if too_large {
                    failed += 1;
                    continue;
                }
                let Ok(raw) = std::fs::read(path) else {
                    failed += 1;
                    continue;
                };
                total += 1;
                match store_one(&mut service, &batch_id, folder_id, &raw, imported_at)? {
                    Step::Imported => imported += 1,
                    Step::Duplicate => duplicates += 1,
                    Step::Failed => failed += 1,
                }
            }
        }
        service.finish_local_import(&batch_id, total, imported, duplicates, failed)?;
        Ok(LocalImportReport {
            batch_id,
            folder_id: folder_id.to_owned(),
            imported,
            duplicates,
            failed,
        })
    }

    /// Deletes every message an import created and retires blobs nothing else
    /// uses. Returns how many messages were removed.
    pub fn undo_local_import(&self, batch_id: &str) -> Result<u32, AppError> {
        self.accounts()?.undo_import_batch(batch_id)
    }

    /// The exact stored MIME of one message, for saving as `.eml`.
    pub fn export_local_message(&self, email_id: &str) -> Result<(String, Vec<u8>), AppError> {
        let (identity, should_upgrade) = {
            let service = self.read_accounts()?;
            // Resolve the visible summary first so unknown, soft-deleted, or
            // cross-tenant IDs fail consistently with `NotFound` rather than
            // triggering a remote fetch or returning `BodyNotCached`.
            let _ = service.email_summary(email_id)?;
            let identity = service.body_identity(email_id)?;
            let partial = service.body_is_partial(&identity)?;
            (identity, partial)
        };
        if should_upgrade {
            self.ensure_full_body_blocking(email_id)?;
        }
        let service = self.read_accounts()?;
        // Resolve the visible summary first so unknown or cross-tenant IDs
        // fail consistently with `NotFound` rather than `BodyNotCached`.
        let summary = service.email_summary(email_id)?;
        let blob = service.export_message_blob(email_id)?;
        if !service.body_current(&identity)? {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        drop(service);
        let bytes = self.read_selected_original(&identity, &blob)?;
        Ok((
            ensure_extension(
                safe_file_name(Some(&summary.subject), "message/rfc822"),
                "eml",
            ),
            bytes,
        ))
    }

    /// Read and verify without the service writer, then revalidate before
    /// handing any bytes back to the host.
    pub(super) fn read_selected_original(
        &self,
        identity: &crate::storage::bodies::BodyIdentity,
        blob: &crate::storage::bodies::StoredBlob,
    ) -> Result<Vec<u8>, AppError> {
        let result = self.read_accounts()?.read_export_blob(blob);
        let reader = self.read_accounts()?;
        if !reader.body_current(identity)?
            || reader.export_message_blob(&identity.message_id)? != *blob
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        result
    }

    fn read_export_row(&self, folder: &str, row: &LocalExportRow) -> Result<Vec<u8>, AppError> {
        let id = self.read_accounts()?.body_identity(&row.message_id)?;
        if id.folder_id != folder
            || id.position_version != row.position_version
            || id.content_version != row.content_version
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        self.read_selected_original(&id, &row.blob)
    }

    /// Validates a local folder for `.mbox` export and collects the ordered
    /// message list without reading any message bodies into memory yet.
    pub fn prepare_local_folder_export(
        &self,
        folder_id: &str,
    ) -> Result<LocalFolderExportPlan, AppError> {
        let service = self.read_accounts()?;
        let name = service.export_folder_name(folder_id)?;
        let rows = service.export_local_folder_rows(folder_id)?;
        Ok(LocalFolderExportPlan {
            folder_id: folder_id.to_owned(),
            filename: safe_mbox_filename(&name),
            rows,
        })
    }

    /// Validates any selectable non-virtual folder (local or remote) and
    /// returns the safe `.mbox` filename without scanning its message rows.
    pub fn folder_export_filename(&self, folder_id: &str) -> Result<String, AppError> {
        let name = self.read_accounts()?.export_any_folder_name(folder_id)?;
        Ok(safe_mbox_filename(&name))
    }

    /// Validates any selectable non-virtual folder (local or remote) for `.mbox`
    /// export and collects its currently complete messages in list order.
    pub fn prepare_folder_export(
        &self,
        folder_id: &str,
    ) -> Result<LocalFolderExportPlan, AppError> {
        let service = self.read_accounts()?;
        let (name, rows) = service.export_folder_ready_rows(folder_id)?;
        Ok(LocalFolderExportPlan {
            folder_id: folder_id.to_owned(),
            filename: safe_mbox_filename(&name),
            rows,
        })
    }

    /// Streams each message in `plan` as an mboxrd entry into `emit`, keeping
    /// only a single message buffered in memory at a time. Messages that were
    /// deleted or evicted after planning are skipped cleanly.
    pub fn stream_local_folder_export<E>(
        &self,
        plan: LocalFolderExportPlan,
        mut emit: impl FnMut(Vec<u8>) -> Result<(), E>,
    ) -> Result<Result<(), E>, AppError> {
        for row in &plan.rows {
            let raw = match self.read_export_row(&plan.folder_id, row) {
                Ok(raw) => raw,
                Err(e) if matches!(e.code, ErrorCode::NotFound | ErrorCode::BodyNotCached) => {
                    continue;
                }
                Err(e) => return Err(e),
            };
            let mut chunk = Vec::with_capacity(raw.len() + 96);
            append_mboxrd_row(&mut chunk, row, &raw);
            if let Err(err) = emit(chunk) {
                return Ok(Err(err));
            }
        }
        Ok(Ok(()))
    }

    /// Alias for [`MailxCore::stream_local_folder_export`] matching the
    /// generalized [`MailxCore::prepare_folder_export`] entry point.
    pub fn stream_folder_export<E>(
        &self,
        plan: LocalFolderExportPlan,
        emit: impl FnMut(Vec<u8>) -> Result<(), E>,
    ) -> Result<Result<(), E>, AppError> {
        self.stream_local_folder_export(plan, emit)
    }

    /// Every complete message of a local folder as mboxrd, lossless.
    pub fn export_local_folder(&self, folder_id: &str) -> Result<(String, Vec<u8>), AppError> {
        let service = self.read_accounts()?;
        let name = service.export_folder_name(folder_id)?;
        let rows = service.export_local_folder_rows(folder_id)?;
        drop(service);
        let mut out = Vec::new();
        for row in &rows {
            let raw = self.read_export_row(folder_id, row)?;
            append_mboxrd_row(&mut out, row, &raw);
        }
        Ok((
            ensure_extension(
                safe_file_name(Some(&name), "application/octet-stream"),
                "mbox",
            ),
            out,
        ))
    }
}
