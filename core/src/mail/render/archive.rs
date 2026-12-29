use super::{entities, entity_bytes, entity_mime_type, listed_attachment, parse};
use crate::{AppError, ErrorCode, mail::filename::safe_file_name};
use mail_parser::MimeHeaders;
use std::{
    collections::HashSet,
    io::{Cursor, Write},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

pub(crate) fn attachment_archive(
    message: &[u8],
    mut selected: HashSet<usize>,
) -> Result<Vec<u8>, AppError> {
    let missing = |_| AppError::new(ErrorCode::NotFound);
    let parsed = parse(message).map_err(missing)?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut used = HashSet::new();
    let mut remaining = crate::AttachmentPolicy::default().max_total_bytes;
    for entity in entities(&parsed)
        .map_err(missing)?
        .into_iter()
        .filter(listed_attachment)
    {
        if !selected.remove(&entity.index) {
            continue;
        }
        let bytes = entity_bytes(&entity);
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| AppError::new(ErrorCode::AttachmentTooLarge))?;
        let name = safe_file_name(
            entity.part.attachment_name(),
            &entity_mime_type(&entity, &bytes),
        );
        let (stem, ext) = name
            .rfind('.')
            .map_or((name.as_str(), ""), |i| name.split_at(i));
        let mut entry = name.clone();
        let mut serial = 2;
        while !used.insert(entry.to_lowercase()) {
            entry = format!("{stem} ({serial}){ext}");
            serial += 1;
        }
        zip.start_file(entry, stored)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        zip.write_all(&bytes)
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
    }
    if !selected.is_empty() {
        return Err(AppError::new(ErrorCode::NotFound));
    }
    Ok(zip
        .finish()
        .map_err(|_| AppError::new(ErrorCode::Internal))?
        .into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_limits_total_decoded_bytes_of_selected_parts() {
        let limit = crate::AttachmentPolicy::default().max_total_bytes as usize;
        let header = b"--b\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=file.bin\r\n\r\n";
        let mut message =
            b"MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n".to_vec();
        message.extend(header);
        message.resize(message.len() + limit, b'a');
        message.extend(b"\r\n");
        message.extend(header);
        message.extend(b"x\r\n--b--\r\n");
        assert!(attachment_archive(&message, HashSet::from([1])).is_ok());
        assert_eq!(
            attachment_archive(&message, HashSet::from([1, 2]))
                .unwrap_err()
                .code,
            ErrorCode::AttachmentTooLarge
        );
    }
}
