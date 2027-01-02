//! Pure-Rust in-memory Git Smart HTTP v1 transport (used for CNB private repos).
//!
//! Reads and commits a single encrypted `SyncDocument` file inside an existing
//! private Git repository over MailX's `SyncHttpRequest` (`NetRoute`) without
//! invoking any external `git` binary or creating temporary directories on disk.
//! Preserves all sibling files in the repository and relies on Git's atomic
//! `old_oid -> new_oid` ref update for CAS conflict detection.

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use flate2::Compression;
use flate2::bufread::ZlibDecoder;
use flate2::write::ZlibEncoder;
use hyper::Method;
use hyper::header::{self, HeaderName, HeaderValue};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use sha1::{Digest, Sha1};
use url::Url;

use crate::e2ee_sync::model::{DEFAULT_CNB_SERVER_URL, DEFAULT_REPO_SYNC_FILE_PATH};
use crate::net::{CertificatePin, NetRoute};
use crate::secrets::SecretValue;

use super::http::{
    self, DEFAULT_TIMEOUT, MAX_GIT_PACK_RESPONSE_BYTES, MAX_SYNC_RESPONSE_BYTES, SyncHttpPool,
    SyncHttpRequest,
};
use super::{
    BoxFuture, PutCondition, PutOutcome, RemoteDocument, RemoteProbe, SyncTransport,
    SyncTransportError,
};

const ZERO_OID_HEX: &str = "0000000000000000000000000000000000000000";
const MAX_BRANCH_MOVE_RETRIES: usize = 3;

const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GitObjKind {
    Commit,
    Tree,
    Blob,
    Tag,
}

impl GitObjKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Tree => "tree",
            Self::Blob => "blob",
            Self::Tag => "tag",
        }
    }

    fn pack_type_id(self) -> u8 {
        match self {
            Self::Commit => 1,
            Self::Tree => 2,
            Self::Blob => 3,
            Self::Tag => 4,
        }
    }

    fn from_pack_type_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::Commit),
            2 => Some(Self::Tree),
            3 => Some(Self::Blob),
            4 => Some(Self::Tag),
            _ => None,
        }
    }
}

type GitObjectEntry = (GitObjKind, Vec<u8>);
type GitObjectMap = HashMap<[u8; 20], GitObjectEntry>;
type LocatedBlob = ([u8; 20], Vec<u8>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct TreeEntry {
    mode: String,
    name: String,
    oid: [u8; 20],
}

impl TreeEntry {
    fn is_dir(&self) -> bool {
        self.mode == "40000" || self.mode == "040000"
    }
}

fn git_tree_cmp(a: &TreeEntry, b: &TreeEntry) -> std::cmp::Ordering {
    let a_bytes = a
        .name
        .as_bytes()
        .iter()
        .copied()
        .chain(a.is_dir().then_some(b'/'));
    let b_bytes = b
        .name
        .as_bytes()
        .iter()
        .copied()
        .chain(b.is_dir().then_some(b'/'));
    a_bytes.cmp(b_bytes)
}

fn git_object_oid(kind: GitObjKind, data: &[u8]) -> [u8; 20] {
    let mut hasher = Sha1::new();
    let header = format!("{} {}\0", kind.as_str(), data.len());
    hasher.update(header.as_bytes());
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = [0u8; 20];
    out.copy_from_slice(&digest);
    out
}

fn parse_oid_hex(hex_str: &str) -> Option<[u8; 20]> {
    let bytes = hex::decode(hex_str.trim()).ok()?;
    if bytes.len() != 20 {
        return None;
    }
    let mut oid = [0u8; 20];
    oid.copy_from_slice(&bytes);
    Some(oid)
}

fn encode_pkt_line(payload: &[u8]) -> Vec<u8> {
    let len = payload.len() + 4;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(format!("{len:04x}").as_bytes());
    out.extend_from_slice(payload);
    out
}

#[derive(Debug)]
enum PktItem<'a> {
    Flush,
    Data(&'a [u8]),
}

fn parse_pkt_lines(input: &[u8]) -> Result<(Vec<PktItem<'_>>, usize), SyncTransportError> {
    let mut items = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= input.len() {
        // Stop cleanly if raw PACK magic begins immediately after NAK/flush.
        if &input[pos..pos + 4] == b"PACK" {
            break;
        }
        let len_str = std::str::from_utf8(&input[pos..pos + 4])
            .map_err(|_| SyncTransportError::Unavailable)?;
        let len =
            usize::from_str_radix(len_str, 16).map_err(|_| SyncTransportError::Unavailable)?;
        if len == 0 {
            items.push(PktItem::Flush);
            pos += 4;
            continue;
        }
        // Git protocol v2/stateless-RPC special control packets:
        // `0001` (delimiter) and `0002` (response-end).
        if len == 1 || len == 2 {
            pos += 4;
            continue;
        }
        if len < 4 || pos + len > input.len() {
            return Err(SyncTransportError::Unavailable);
        }
        items.push(PktItem::Data(&input[pos + 4..pos + len]));
        pos += len;
    }
    Ok((items, pos))
}

fn parse_tree(data: &[u8]) -> Result<Vec<TreeEntry>, SyncTransportError> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let space = data[pos..]
            .iter()
            .position(|&b| b == b' ')
            .ok_or(SyncTransportError::Unavailable)?;
        let raw_mode = std::str::from_utf8(&data[pos..pos + space])
            .map_err(|_| SyncTransportError::Unavailable)?;
        let mode = if raw_mode == "040000" {
            "40000".to_owned()
        } else {
            raw_mode.to_owned()
        };
        pos += space + 1;
        let nul = data[pos..]
            .iter()
            .position(|&b| b == 0)
            .ok_or(SyncTransportError::Unavailable)?;
        let name = std::str::from_utf8(&data[pos..pos + nul])
            .map_err(|_| SyncTransportError::Unavailable)?
            .to_owned();
        pos += nul + 1;
        if pos + 20 > data.len() {
            return Err(SyncTransportError::Unavailable);
        }
        let mut oid = [0u8; 20];
        oid.copy_from_slice(&data[pos..pos + 20]);
        pos += 20;
        entries.push(TreeEntry { mode, name, oid });
    }
    Ok(entries)
}

fn serialize_tree(mut entries: Vec<TreeEntry>) -> Vec<u8> {
    entries.sort_by(git_tree_cmp);
    let mut out = Vec::new();
    for entry in entries {
        let mode = if entry.mode == "040000" {
            "40000"
        } else {
            entry.mode.as_str()
        };
        out.extend_from_slice(mode.as_bytes());
        out.push(b' ');
        out.extend_from_slice(entry.name.as_bytes());
        out.push(0);
        out.extend_from_slice(&entry.oid);
    }
    out
}

fn parse_commit_tree_oid(commit_bytes: &[u8]) -> Result<[u8; 20], SyncTransportError> {
    let text = std::str::from_utf8(commit_bytes).map_err(|_| SyncTransportError::Unavailable)?;
    for line in text.lines() {
        if line.is_empty() {
            break;
        }
        if let Some(hex_oid) = line.strip_prefix("tree ") {
            return parse_oid_hex(hex_oid).ok_or(SyncTransportError::Unavailable);
        }
    }
    Err(SyncTransportError::Unavailable)
}

fn read_delta_varint(delta: &[u8], pos: &mut usize) -> Result<usize, SyncTransportError> {
    let mut shift = 0u32;
    let mut value = 0usize;
    loop {
        if *pos >= delta.len() || shift > 60 {
            return Err(SyncTransportError::Unavailable);
        }
        let b = delta[*pos];
        *pos += 1;
        value |= ((b & 0x7f) as usize) << shift;
        if (b & 0x80) == 0 {
            return Ok(value);
        }
        shift += 7;
    }
}

fn apply_git_delta(base: &[u8], delta: &[u8]) -> Result<Vec<u8>, SyncTransportError> {
    let mut pos = 0usize;
    let src_len = read_delta_varint(delta, &mut pos)?;
    if src_len != base.len() {
        return Err(SyncTransportError::Unavailable);
    }
    let dst_len = read_delta_varint(delta, &mut pos)?;
    if dst_len > MAX_GIT_PACK_RESPONSE_BYTES {
        return Err(SyncTransportError::Unavailable);
    }
    let mut out = Vec::with_capacity(dst_len);
    while pos < delta.len() {
        let cmd = delta[pos];
        pos += 1;
        if (cmd & 0x80) != 0 {
            let mut cp_off = 0usize;
            let mut cp_size = 0usize;
            if (cmd & 0x01) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_off |= delta[pos] as usize;
                pos += 1;
            }
            if (cmd & 0x02) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_off |= (delta[pos] as usize) << 8;
                pos += 1;
            }
            if (cmd & 0x04) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_off |= (delta[pos] as usize) << 16;
                pos += 1;
            }
            if (cmd & 0x08) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_off |= (delta[pos] as usize) << 24;
                pos += 1;
            }
            if (cmd & 0x10) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_size |= delta[pos] as usize;
                pos += 1;
            }
            if (cmd & 0x20) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_size |= (delta[pos] as usize) << 8;
                pos += 1;
            }
            if (cmd & 0x40) != 0 {
                if pos >= delta.len() {
                    return Err(SyncTransportError::Unavailable);
                }
                cp_size |= (delta[pos] as usize) << 16;
                pos += 1;
            }
            if cp_size == 0 {
                cp_size = 0x10000;
            }
            let end = cp_off
                .checked_add(cp_size)
                .ok_or(SyncTransportError::Unavailable)?;
            if end > base.len() {
                return Err(SyncTransportError::Unavailable);
            }
            out.extend_from_slice(&base[cp_off..end]);
        } else if cmd != 0 {
            let lit_len = cmd as usize;
            if pos + lit_len > delta.len() {
                return Err(SyncTransportError::Unavailable);
            }
            out.extend_from_slice(&delta[pos..pos + lit_len]);
            pos += lit_len;
        } else {
            return Err(SyncTransportError::Unavailable);
        }
    }
    if out.len() != dst_len {
        return Err(SyncTransportError::Unavailable);
    }
    Ok(out)
}

fn inflate_zlib_at(
    buf: &[u8],
    expected_size: usize,
) -> Result<(Vec<u8>, usize), SyncTransportError> {
    if expected_size > MAX_GIT_PACK_RESPONSE_BYTES {
        return Err(SyncTransportError::Unavailable);
    }
    let cursor = Cursor::new(buf);
    let mut decoder = ZlibDecoder::new(cursor);
    let mut out = Vec::with_capacity(expected_size.min(64 * 1024));
    decoder
        .read_to_end(&mut out)
        .map_err(|_| SyncTransportError::Unavailable)?;
    let consumed = decoder.total_in() as usize;
    if consumed == 0 || out.len() != expected_size {
        return Err(SyncTransportError::Unavailable);
    }
    Ok((out, consumed))
}

fn parse_packfile(pack: &[u8]) -> Result<GitObjectMap, SyncTransportError> {
    if pack.len() < 32 || &pack[0..4] != b"PACK" {
        return Err(SyncTransportError::Unavailable);
    }
    let version = u32::from_be_bytes([pack[4], pack[5], pack[6], pack[7]]);
    if version != 2 && version != 3 {
        return Err(SyncTransportError::Unavailable);
    }
    let count = u32::from_be_bytes([pack[8], pack[9], pack[10], pack[11]]) as usize;
    let payload_end = pack.len() - 20;
    let computed = Sha1::digest(&pack[..payload_end]);
    if computed.as_slice() != &pack[payload_end..] {
        return Err(SyncTransportError::Unavailable);
    }

    let mut pos = 12usize;
    let mut by_offset: HashMap<usize, (GitObjKind, Vec<u8>)> = HashMap::new();
    let mut by_oid: HashMap<[u8; 20], (GitObjKind, Vec<u8>)> = HashMap::new();
    let mut pending_ref_deltas: Vec<(usize, [u8; 20], Vec<u8>)> = Vec::new();

    for _ in 0..count {
        if pos >= payload_end {
            return Err(SyncTransportError::Unavailable);
        }
        let obj_start = pos;
        let first = pack[pos];
        pos += 1;
        let type_id = (first >> 4) & 0x07;
        let mut size = (first & 0x0f) as usize;
        let mut shift = 4u32;
        let mut cur = first;
        while (cur & 0x80) != 0 {
            if pos >= payload_end || shift > 60 {
                return Err(SyncTransportError::Unavailable);
            }
            cur = pack[pos];
            pos += 1;
            size |= ((cur & 0x7f) as usize) << shift;
            shift += 7;
        }

        match type_id {
            1..=4 => {
                let kind = GitObjKind::from_pack_type_id(type_id)
                    .ok_or(SyncTransportError::Unavailable)?;
                let (data, consumed) = inflate_zlib_at(&pack[pos..payload_end], size)?;
                pos += consumed;
                let oid = git_object_oid(kind, &data);
                by_offset.insert(obj_start, (kind, data.clone()));
                by_oid.insert(oid, (kind, data));
            }
            6 => {
                // OFS_DELTA
                if pos >= payload_end {
                    return Err(SyncTransportError::Unavailable);
                }
                let mut b = pack[pos];
                pos += 1;
                let mut dist = (b & 0x7f) as usize;
                while (b & 0x80) != 0 {
                    if pos >= payload_end {
                        return Err(SyncTransportError::Unavailable);
                    }
                    b = pack[pos];
                    pos += 1;
                    dist = ((dist + 1) << 7) | ((b & 0x7f) as usize);
                }
                let base_offset = obj_start
                    .checked_sub(dist)
                    .ok_or(SyncTransportError::Unavailable)?;
                let (delta, consumed) = inflate_zlib_at(&pack[pos..payload_end], size)?;
                pos += consumed;
                let (base_kind, base_data) = by_offset
                    .get(&base_offset)
                    .ok_or(SyncTransportError::Unavailable)?;
                let resolved = apply_git_delta(base_data, &delta)?;
                let kind = *base_kind;
                let oid = git_object_oid(kind, &resolved);
                by_offset.insert(obj_start, (kind, resolved.clone()));
                by_oid.insert(oid, (kind, resolved));
            }
            7 => {
                // REF_DELTA
                if pos + 20 > payload_end {
                    return Err(SyncTransportError::Unavailable);
                }
                let mut base_oid = [0u8; 20];
                base_oid.copy_from_slice(&pack[pos..pos + 20]);
                pos += 20;
                let (delta, consumed) = inflate_zlib_at(&pack[pos..payload_end], size)?;
                pos += consumed;
                if let Some((base_kind, base_data)) = by_oid.get(&base_oid).cloned() {
                    let resolved = apply_git_delta(&base_data, &delta)?;
                    let oid = git_object_oid(base_kind, &resolved);
                    by_offset.insert(obj_start, (base_kind, resolved.clone()));
                    by_oid.insert(oid, (base_kind, resolved));
                } else {
                    pending_ref_deltas.push((obj_start, base_oid, delta));
                }
            }
            _ => return Err(SyncTransportError::Unavailable),
        }
    }

    // Resolve any REF_DELTA entries whose base appeared later in the pack.
    while !pending_ref_deltas.is_empty() {
        let before = pending_ref_deltas.len();
        let mut next = Vec::new();
        for (obj_start, base_oid, delta) in pending_ref_deltas {
            if let Some((base_kind, base_data)) = by_oid.get(&base_oid).cloned() {
                let resolved = apply_git_delta(&base_data, &delta)?;
                let oid = git_object_oid(base_kind, &resolved);
                by_offset.insert(obj_start, (base_kind, resolved.clone()));
                by_oid.insert(oid, (base_kind, resolved));
            } else {
                next.push((obj_start, base_oid, delta));
            }
        }
        if next.len() == before {
            return Err(SyncTransportError::Unavailable);
        }
        pending_ref_deltas = next;
    }

    Ok(by_oid)
}

fn build_packfile(objects: &[(GitObjKind, Vec<u8>)]) -> Result<Vec<u8>, SyncTransportError> {
    let mut pack = Vec::new();
    pack.extend_from_slice(b"PACK");
    pack.extend_from_slice(&2u32.to_be_bytes());
    pack.extend_from_slice(&(objects.len() as u32).to_be_bytes());

    for (kind, data) in objects {
        let mut size = data.len();
        let mut first = (kind.pack_type_id() << 4) | ((size & 0x0f) as u8);
        size >>= 4;
        if size > 0 {
            first |= 0x80;
        }
        pack.push(first);
        while size > 0 {
            let mut b = (size & 0x7f) as u8;
            size >>= 7;
            if size > 0 {
                b |= 0x80;
            }
            pack.push(b);
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(data)
            .map_err(|_| SyncTransportError::Unavailable)?;
        let compressed = encoder
            .finish()
            .map_err(|_| SyncTransportError::Unavailable)?;
        pack.extend_from_slice(&compressed);
    }

    let checksum = Sha1::digest(&pack);
    pack.extend_from_slice(&checksum);
    Ok(pack)
}

#[derive(Debug)]
struct DiscoveredRefs {
    target_ref: String,
    head_oid: Option<[u8; 20]>,
    refs_map: BTreeMap<String, [u8; 20]>,
    capabilities: Vec<String>,
}

impl DiscoveredRefs {
    fn has_cap(&self, name: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == name || c.starts_with(&format!("{name}=")))
    }
}

fn is_auth_rejection_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("denied")
        || lower.contains("permission")
        || lower.contains("unauthorized")
        || lower.contains("authentication")
        || lower.contains("forbidden")
        || lower.contains("protected")
        || lower.contains("read-only")
        || lower.contains("not allowed")
}

fn parse_ref_discovery(body: &[u8]) -> Result<DiscoveredRefs, SyncTransportError> {
    let (items, _) = parse_pkt_lines(body)?;
    let mut refs: Vec<(String, [u8; 20])> = Vec::new();
    let mut refs_map: BTreeMap<String, [u8; 20]> = BTreeMap::new();
    let mut capabilities: Vec<String> = Vec::new();
    let mut saw_first_ref_line = false;

    for item in items {
        let PktItem::Data(line) = item else {
            continue;
        };
        if let Some(err_bytes) = line.strip_prefix(b"ERR ") {
            let msg = String::from_utf8_lossy(err_bytes);
            if is_auth_rejection_message(&msg) {
                return Err(SyncTransportError::AuthFailed);
            }
            return Err(SyncTransportError::Unavailable);
        }
        if line.starts_with(b"# service=") {
            continue;
        }
        let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
        let (main_part, cap_part) = match trimmed.iter().position(|&b| b == 0) {
            Some(idx) => (&trimmed[..idx], Some(&trimmed[idx + 1..])),
            None => (trimmed, None),
        };
        if !saw_first_ref_line {
            saw_first_ref_line = true;
            if let Some(caps) = cap_part
                && let Ok(caps_str) = std::str::from_utf8(caps)
            {
                capabilities = caps_str.split_whitespace().map(str::to_owned).collect();
            }
        }
        let Ok(main_str) = std::str::from_utf8(main_part) else {
            continue;
        };
        let Some((oid_hex, ref_name)) = main_str.split_once(' ') else {
            continue;
        };
        if ref_name == "capabilities^{}" {
            continue;
        }
        if let Some(oid) = parse_oid_hex(oid_hex) {
            refs.push((ref_name.to_owned(), oid));
            refs_map.insert(ref_name.to_owned(), oid);
        }
    }

    let symref_target = capabilities.iter().find_map(|c| {
        c.strip_prefix("symref=HEAD:")
            .filter(|r| r.starts_with("refs/heads/"))
            .map(str::to_owned)
    });

    if let Some(ref target) = symref_target {
        let oid = refs_map.get(target).copied();
        return Ok(DiscoveredRefs {
            target_ref: target.clone(),
            head_oid: oid,
            refs_map,
            capabilities,
        });
    }

    let head_oid_direct = refs_map.get("HEAD").copied();
    if let Some(h_oid) = head_oid_direct {
        for preferred in ["refs/heads/main", "refs/heads/master"] {
            if refs_map.get(preferred) == Some(&h_oid) {
                return Ok(DiscoveredRefs {
                    target_ref: preferred.to_owned(),
                    head_oid: Some(h_oid),
                    refs_map,
                    capabilities,
                });
            }
        }
        if let Some((name, _)) = refs
            .iter()
            .find(|(n, o)| n.starts_with("refs/heads/") && *o == h_oid)
        {
            return Ok(DiscoveredRefs {
                target_ref: name.clone(),
                head_oid: Some(h_oid),
                refs_map,
                capabilities,
            });
        }
    }

    for preferred in ["refs/heads/main", "refs/heads/master"] {
        if let Some(&oid) = refs_map.get(preferred) {
            return Ok(DiscoveredRefs {
                target_ref: preferred.to_owned(),
                head_oid: Some(oid),
                refs_map,
                capabilities,
            });
        }
    }

    if let Some((name, oid)) = refs.iter().find(|(n, _)| n.starts_with("refs/heads/")) {
        return Ok(DiscoveredRefs {
            target_ref: name.clone(),
            head_oid: Some(*oid),
            refs_map,
            capabilities,
        });
    }

    // Brand-new empty 0-commit repository.
    Ok(DiscoveredRefs {
        target_ref: "refs/heads/main".to_owned(),
        head_oid: None,
        refs_map,
        capabilities,
    })
}

fn extract_pack_from_upload_response(body: &[u8]) -> Result<Vec<u8>, SyncTransportError> {
    let (items, consumed) = parse_pkt_lines(body)?;
    if consumed < body.len() && body[consumed..].starts_with(b"PACK") {
        return Ok(body[consumed..].to_vec());
    }
    let mut pack = Vec::new();
    for item in items {
        let PktItem::Data(chunk) = item else {
            continue;
        };
        if chunk.is_empty() {
            continue;
        }
        match chunk[0] {
            1 => pack.extend_from_slice(&chunk[1..]),
            2 => {} // progress message
            3 => return Err(SyncTransportError::Unavailable),
            _ => {}
        }
    }
    if pack.starts_with(b"PACK") {
        return Ok(pack);
    }
    Err(SyncTransportError::Unavailable)
}

enum ReceivePackResult {
    Ok,
    Rejected(String),
}

fn parse_receive_pack_status(
    body: &[u8],
    target_ref: &str,
) -> Result<ReceivePackResult, SyncTransportError> {
    let (items, _) = parse_pkt_lines(body)?;
    let mut inner_bytes = Vec::new();
    let mut plain_lines = Vec::new();
    for item in items {
        let PktItem::Data(chunk) = item else {
            continue;
        };
        if chunk.is_empty() {
            continue;
        }
        if matches!(chunk[0], 1..=3) {
            match chunk[0] {
                1 => inner_bytes.extend_from_slice(&chunk[1..]),
                2 => {}
                3 => {
                    let msg = String::from_utf8_lossy(&chunk[1..]).trim().to_owned();
                    return Ok(ReceivePackResult::Rejected(msg));
                }
                _ => {}
            }
        } else if let Ok(s) = std::str::from_utf8(chunk) {
            plain_lines.push(s.trim().to_owned());
        }
    }
    if !inner_bytes.is_empty() {
        let (inner_items, _) = parse_pkt_lines(&inner_bytes)?;
        for item in inner_items {
            if let PktItem::Data(chunk) = item
                && let Ok(s) = std::str::from_utf8(chunk)
            {
                plain_lines.push(s.trim().to_owned());
            }
        }
    }

    let mut unpack_ok = false;
    let mut ref_ok = false;
    let ok_prefix = format!("ok {target_ref}");
    let ng_prefix = format!("ng {target_ref}");
    for line in &plain_lines {
        if line == "unpack ok" {
            unpack_ok = true;
        } else if line == &ok_prefix {
            ref_ok = true;
        } else if line.starts_with(&ng_prefix) {
            return Ok(ReceivePackResult::Rejected(line.clone()));
        } else if let Some(err_msg) = line.strip_prefix("ERR ") {
            return Ok(ReceivePackResult::Rejected(err_msg.to_owned()));
        }
    }
    if unpack_ok && ref_ok {
        Ok(ReceivePackResult::Ok)
    } else {
        Err(SyncTransportError::Unavailable)
    }
}

fn parse_segments(raw: &str, min_segments: usize) -> Result<Vec<String>, SyncTransportError> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.contains('\\') {
        return Err(SyncTransportError::InvalidConfig);
    }
    let segs: Vec<String> = trimmed.split('/').map(|s| s.trim().to_owned()).collect();
    if segs.len() < min_segments
        || segs
            .iter()
            .any(|s| s.is_empty() || s == "." || s == ".." || s.chars().any(char::is_whitespace))
    {
        return Err(SyncTransportError::InvalidConfig);
    }
    Ok(segs)
}

pub struct GitSmartHttpTransport {
    repo_git_url: Url,
    file_segments: Vec<String>,
    basic_username: String,
    token: SecretValue,
    route: NetRoute,
    allow_insecure_http: bool,
    certificate_pin: Option<CertificatePin>,
    pool: SyncHttpPool,
    last_snapshot: Mutex<Option<RepoSnapshot>>,
}

struct RepoSnapshot {
    target_ref: String,
    head_oid: Option<[u8; 20]>,
    objects: HashMap<[u8; 20], (GitObjKind, Vec<u8>)>,
    root_tree_oid: Option<[u8; 20]>,
    file_blob_oid: Option<[u8; 20]>,
    file_bytes: Option<Vec<u8>>,
}

impl GitSmartHttpTransport {
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_basic_user(
        server_url: &str,
        default_server_url: &str,
        repo: &str,
        file_path: &str,
        basic_username: &str,
        token: SecretValue,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        let base_raw = server_url.trim().trim_end_matches('/');
        let base_raw = if base_raw.is_empty() {
            default_server_url
        } else {
            base_raw
        };
        let parsed = Url::parse(base_raw).map_err(|_| SyncTransportError::InvalidConfig)?;
        match parsed.scheme() {
            "https" => {}
            "http" if allow_insecure_http => {}
            "http" => return Err(SyncTransportError::Tls),
            _ => return Err(SyncTransportError::InvalidConfig),
        }

        let repo_clean = repo.trim().trim_end_matches(".git");
        let repo_segs = parse_segments(repo_clean, 2)?;
        let encoded_repo = repo_segs
            .iter()
            .map(|s| utf8_percent_encode(s, PATH_SEGMENT).to_string())
            .collect::<Vec<_>>()
            .join("/");
        let repo_git_url = Url::parse(&format!("{base_raw}/{encoded_repo}.git"))
            .map_err(|_| SyncTransportError::InvalidConfig)?;

        let file_raw = if file_path.trim().is_empty() {
            DEFAULT_REPO_SYNC_FILE_PATH
        } else {
            file_path.trim()
        };
        let file_segments = parse_segments(file_raw, 1)?;

        Ok(Self {
            repo_git_url,
            file_segments,
            basic_username: basic_username.to_owned(),
            token,
            route,
            allow_insecure_http,
            certificate_pin,
            pool: SyncHttpPool::new(),
            last_snapshot: Mutex::new(None),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_cnb(
        server_url: &str,
        repo: &str,
        file_path: &str,
        token: SecretValue,
        route: NetRoute,
        allow_insecure_http: bool,
        certificate_pin: Option<CertificatePin>,
    ) -> Result<Self, SyncTransportError> {
        let normalized_server = normalize_cnb_server_url(server_url);
        Self::new_with_basic_user(
            &normalized_server,
            DEFAULT_CNB_SERVER_URL,
            repo,
            file_path,
            "cnb",
            token,
            route,
            allow_insecure_http,
            certificate_pin,
        )
    }

    fn auth_headers(&self) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = Vec::new();
        let creds = format!("{}:{}", self.basic_username, self.token.expose_secret());
        let auth = format!("Basic {}", B64.encode(creds.as_bytes()));
        if let Some(val) = http::sensitive_header(&auth) {
            headers.push((header::AUTHORIZATION, val));
        }
        headers
    }

    fn endpoint_url(&self, suffix: &str) -> Result<Url, SyncTransportError> {
        let base = self.repo_git_url.as_str().trim_end_matches('/');
        Url::parse(&format!("{base}/{suffix}")).map_err(|_| SyncTransportError::InvalidConfig)
    }

    async fn discover_refs(&self, service: &str) -> Result<DiscoveredRefs, SyncTransportError> {
        let url = self.endpoint_url(&format!("info/refs?service={service}"))?;
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::GET,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers: self.auth_headers(),
                body: None,
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
            })
            .await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 => parse_ref_discovery(&reply.body),
            401 | 403 => Err(SyncTransportError::AuthFailed),
            404 => Err(SyncTransportError::NotFound),
            _ => Err(SyncTransportError::Unavailable),
        }
    }

    async fn fetch_snapshot(&self) -> Result<RepoSnapshot, SyncTransportError> {
        let discovered = self.discover_refs("git-upload-pack").await?;
        let Some(head_oid) = discovered.head_oid else {
            return Ok(RepoSnapshot {
                target_ref: discovered.target_ref,
                head_oid: None,
                objects: HashMap::new(),
                root_tree_oid: None,
                file_blob_oid: None,
                file_bytes: None,
            });
        };

        let head_hex = hex::encode(head_oid);
        let mut caps = Vec::new();
        if discovered.has_cap("ofs-delta") {
            caps.push("ofs-delta");
        }
        if discovered.has_cap("side-band-64k") {
            caps.push("side-band-64k");
        }
        let want_line = if caps.is_empty() {
            format!("want {head_hex}\n")
        } else {
            format!("want {head_hex} {}\n", caps.join(" "))
        };
        let mut req_body = encode_pkt_line(want_line.as_bytes());
        if discovered.has_cap("shallow") {
            req_body.extend_from_slice(&encode_pkt_line(b"deepen 1\n"));
        }
        req_body.extend_from_slice(b"0000");
        req_body.extend_from_slice(&encode_pkt_line(b"done\n"));

        let url = self.endpoint_url("git-upload-pack")?;
        let mut headers = self.auth_headers();
        headers.push((
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-git-upload-pack-request"),
        ));
        headers.push((
            header::ACCEPT,
            HeaderValue::from_static("application/x-git-upload-pack-result"),
        ));
        let reply = self
            .pool
            .send(SyncHttpRequest {
                method: Method::POST,
                url: &url,
                route: &self.route,
                allow_insecure_http: self.allow_insecure_http,
                certificate_pin: self.certificate_pin.clone(),
                headers,
                body: Some(req_body),
                timeout: DEFAULT_TIMEOUT,
                max_response_bytes: MAX_GIT_PACK_RESPONSE_BYTES,
            })
            .await?;
        if let Some(err) = http::rate_limit_error(&reply) {
            return Err(err);
        }
        match reply.status {
            200..=299 => {}
            401 | 403 => return Err(SyncTransportError::AuthFailed),
            404 => return Err(SyncTransportError::NotFound),
            _ => return Err(SyncTransportError::Unavailable),
        }

        let pack_bytes = extract_pack_from_upload_response(&reply.body)?;
        let objects = parse_packfile(&pack_bytes)?;
        let (commit_kind, commit_data) = objects
            .get(&head_oid)
            .ok_or(SyncTransportError::Unavailable)?;
        if *commit_kind != GitObjKind::Commit {
            return Err(SyncTransportError::Unavailable);
        }
        let root_tree_oid = parse_commit_tree_oid(commit_data)?;
        let found = Self::locate_file_in_tree(&objects, root_tree_oid, &self.file_segments)?;
        let (file_blob_oid, file_bytes) = match found {
            Some((oid, bytes)) => (Some(oid), Some(bytes)),
            None => (None, None),
        };

        Ok(RepoSnapshot {
            target_ref: discovered.target_ref,
            head_oid: Some(head_oid),
            objects,
            root_tree_oid: Some(root_tree_oid),
            file_blob_oid,
            file_bytes,
        })
    }

    fn locate_file_in_tree(
        objects: &HashMap<[u8; 20], (GitObjKind, Vec<u8>)>,
        root_tree_oid: [u8; 20],
        segments: &[String],
    ) -> Result<Option<LocatedBlob>, SyncTransportError> {
        let mut current_tree = root_tree_oid;
        for (idx, seg) in segments.iter().enumerate() {
            let Some((GitObjKind::Tree, tree_data)) = objects.get(&current_tree) else {
                return Ok(None);
            };
            let entries = parse_tree(tree_data)?;
            let Some(found) = entries.into_iter().find(|e| e.name == *seg) else {
                return Ok(None);
            };
            if idx + 1 == segments.len() {
                if found.is_dir() {
                    return Err(SyncTransportError::InvalidConfig);
                }
                let Some((GitObjKind::Blob, blob_data)) = objects.get(&found.oid) else {
                    return Err(SyncTransportError::Unavailable);
                };
                return Ok(Some((found.oid, blob_data.clone())));
            } else {
                if !found.is_dir() {
                    return Err(SyncTransportError::InvalidConfig);
                }
                current_tree = found.oid;
            }
        }
        Ok(None)
    }

    fn build_updated_trees(
        objects: &GitObjectMap,
        root_tree_oid: Option<[u8; 20]>,
        segments: &[String],
        blob_oid: [u8; 20],
    ) -> Result<([u8; 20], Vec<GitObjectEntry>), SyncTransportError> {
        // Walk down existing trees along `segments` to collect sibling entries at each level.
        let mut level_entries: Vec<Vec<TreeEntry>> = Vec::with_capacity(segments.len());
        let mut cur_tree = root_tree_oid;
        for (idx, seg) in segments.iter().enumerate() {
            let entries = if let Some(tree_oid) = cur_tree
                && let Some((GitObjKind::Tree, data)) = objects.get(&tree_oid)
            {
                parse_tree(data)?
            } else {
                Vec::new()
            };
            if idx + 1 < segments.len() {
                cur_tree = entries
                    .iter()
                    .find(|e| e.name == *seg && e.is_dir())
                    .map(|e| e.oid);
            }
            level_entries.push(entries);
        }

        // Rebuild trees bottom-up, preserving every sibling file/subdirectory untouched.
        let mut created_trees: Vec<(GitObjKind, Vec<u8>)> = Vec::new();
        let mut child_oid = blob_oid;
        let mut child_is_dir = false;
        for idx in (0..segments.len()).rev() {
            let seg = &segments[idx];
            let mut entries = std::mem::take(&mut level_entries[idx]);
            let leaf_mode = if !child_is_dir {
                if let Some(existing) = entries.iter().find(|e| e.name == *seg) {
                    if existing.is_dir() {
                        return Err(SyncTransportError::InvalidConfig);
                    }
                    if existing.mode == "100755" {
                        "100755"
                    } else {
                        "100644"
                    }
                } else {
                    "100644"
                }
            } else {
                "40000"
            };
            entries.retain(|e| e.name != *seg);
            entries.push(TreeEntry {
                mode: leaf_mode.to_owned(),
                name: seg.clone(),
                oid: child_oid,
            });
            let raw_tree = serialize_tree(entries);
            let tree_oid = git_object_oid(GitObjKind::Tree, &raw_tree);
            created_trees.push((GitObjKind::Tree, raw_tree));
            child_oid = tree_oid;
            child_is_dir = true;
        }

        Ok((child_oid, created_trees))
    }
}

fn normalize_cnb_server_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return DEFAULT_CNB_SERVER_URL.to_owned();
    }
    if let Ok(parsed) = Url::parse(trimmed)
        && let Some(host) = parsed.host_str()
        && matches!(
            host.to_ascii_lowercase().as_str(),
            "api.cnb.cool" | "api.cnb.build"
        )
    {
        return DEFAULT_CNB_SERVER_URL.to_owned();
    }
    trimmed.to_owned()
}

fn build_receive_pack_command_line(
    old_hex: &str,
    new_commit_hex: &str,
    target_ref: &str,
    side_band_64k: bool,
) -> String {
    let mut caps = vec!["report-status", "agent=MailX"];
    if side_band_64k {
        caps.push("side-band-64k");
    }
    // Official Git Smart HTTP receive-pack wire format: space after NUL, NO trailing LF.
    format!(
        "{old_hex} {new_commit_hex} {target_ref}\0 {}",
        caps.join(" ")
    )
}

impl SyncTransport for GitSmartHttpTransport {
    fn supports_external_blobs(&self) -> bool {
        false
    }

    fn probe_updated_at_is_strong_version(&self) -> bool {
        true
    }

    fn test_access(&self) -> BoxFuture<'_, Result<(), SyncTransportError>> {
        Box::pin(async move {
            // Query `git-receive-pack` so read-only tokens (e.g. `repo-code:r`) fail immediately.
            let _ = self.discover_refs("git-receive-pack").await?;
            Ok(())
        })
    }

    fn probe(&self) -> BoxFuture<'_, Result<RemoteProbe, SyncTransportError>> {
        Box::pin(async move {
            let discovered = self.discover_refs("git-upload-pack").await?;
            let commit_hex = discovered.head_oid.map(hex::encode);
            Ok(RemoteProbe {
                exists: discovered.head_oid.is_some(),
                etag: None,
                updated_at: commit_hex,
            })
        })
    }

    fn fetch_document(&self) -> BoxFuture<'_, Result<Option<RemoteDocument>, SyncTransportError>> {
        Box::pin(async move {
            let mut snap = self.fetch_snapshot().await?;
            let file_bytes = snap.file_bytes.take();
            let etag = snap.file_blob_oid.map(hex::encode);
            let updated_at = snap.head_oid.map(hex::encode);
            if let Ok(mut guard) = self.last_snapshot.lock() {
                *guard = Some(snap);
            }
            let Some(bytes) = file_bytes else {
                return Ok(None);
            };
            Ok(Some(RemoteDocument {
                bytes,
                etag,
                updated_at,
            }))
        })
    }

    fn put_document<'a>(
        &'a self,
        bytes: Vec<u8>,
        condition: PutCondition<'a>,
    ) -> BoxFuture<'a, Result<PutOutcome, SyncTransportError>> {
        Box::pin(async move {
            let blob_oid = git_object_oid(GitObjKind::Blob, &bytes);
            let new_blob_hex = hex::encode(blob_oid);
            let mut cached_snap = self.last_snapshot.lock().ok().and_then(|mut g| g.take());

            for attempt in 0..MAX_BRANCH_MOVE_RETRIES {
                // `git-receive-pack` does NOT advertise `HEAD` or `symref=HEAD:...`;
                // always look up `snap.target_ref` directly in the advertised refs map.
                let (snap, recv_refs) = if let Some(cached) = cached_snap.take() {
                    let recv_refs = self.discover_refs("git-receive-pack").await?;
                    let recv_tip_oid = recv_refs.refs_map.get(&cached.target_ref).copied();
                    if recv_tip_oid == cached.head_oid {
                        (cached, recv_refs)
                    } else {
                        let fresh = self.fetch_snapshot().await?;
                        let fresh_recv = self.discover_refs("git-receive-pack").await?;
                        if fresh_recv.refs_map.get(&fresh.target_ref).copied() != fresh.head_oid {
                            if attempt + 1 < MAX_BRANCH_MOVE_RETRIES {
                                continue;
                            }
                            return Err(SyncTransportError::Conflict);
                        }
                        (fresh, fresh_recv)
                    }
                } else {
                    let fresh = self.fetch_snapshot().await?;
                    let recv_refs = self.discover_refs("git-receive-pack").await?;
                    if recv_refs.refs_map.get(&fresh.target_ref).copied() != fresh.head_oid {
                        if attempt + 1 < MAX_BRANCH_MOVE_RETRIES {
                            continue;
                        }
                        return Err(SyncTransportError::Conflict);
                    }
                    (fresh, recv_refs)
                };

                let current_blob_hex = snap.file_blob_oid.map(hex::encode);

                match condition {
                    PutCondition::CreateNew => {
                        if current_blob_hex.is_some() {
                            return Err(SyncTransportError::Conflict);
                        }
                    }
                    PutCondition::IfMatch(expected) => {
                        if current_blob_hex.as_deref() != Some(expected) {
                            return Err(SyncTransportError::Conflict);
                        }
                    }
                    PutCondition::Unconditional => {}
                }

                // Skip pushing a no-op empty commit when the remote file already holds
                // the exact same blob bytes (after `PutCondition` has been enforced).
                if current_blob_hex.as_deref() == Some(new_blob_hex.as_str()) {
                    return Ok(PutOutcome {
                        etag: Some(new_blob_hex),
                        updated_at: snap.head_oid.map(hex::encode),
                        created_gist_id: None,
                    });
                }

                let (new_root_tree_oid, mut new_objects) = Self::build_updated_trees(
                    &snap.objects,
                    snap.root_tree_oid,
                    &self.file_segments,
                    blob_oid,
                )?;

                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let mut commit_text = format!("tree {}\n", hex::encode(new_root_tree_oid));
                if let Some(parent_oid) = snap.head_oid {
                    commit_text.push_str(&format!("parent {}\n", hex::encode(parent_oid)));
                }
                commit_text.push_str(&format!(
                    "author MailX Sync <sync@mailx.local> {now_secs} +0000\n\
                     committer MailX Sync <sync@mailx.local> {now_secs} +0000\n\n\
                     MailX E2EE sync\n"
                ));
                let commit_bytes = commit_text.into_bytes();
                let new_commit_oid = git_object_oid(GitObjKind::Commit, &commit_bytes);
                let new_commit_hex = hex::encode(new_commit_oid);

                let mut pack_objs = Vec::with_capacity(new_objects.len() + 2);
                pack_objs.push((GitObjKind::Blob, bytes.clone()));
                pack_objs.append(&mut new_objects);
                pack_objs.push((GitObjKind::Commit, commit_bytes));
                let pack = build_packfile(&pack_objs)?;

                let current_head_hex = snap.head_oid.map(hex::encode);
                let old_hex = current_head_hex.as_deref().unwrap_or(ZERO_OID_HEX);
                let cmd_line = build_receive_pack_command_line(
                    old_hex,
                    &new_commit_hex,
                    &snap.target_ref,
                    recv_refs.has_cap("side-band-64k"),
                );
                let mut req_body = encode_pkt_line(cmd_line.as_bytes());
                req_body.extend_from_slice(b"0000");
                req_body.extend_from_slice(&pack);

                let url = self.endpoint_url("git-receive-pack")?;
                let mut headers = self.auth_headers();
                headers.push((
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/x-git-receive-pack-request"),
                ));
                headers.push((
                    header::ACCEPT,
                    HeaderValue::from_static("application/x-git-receive-pack-result"),
                ));
                let reply = self
                    .pool
                    .send(SyncHttpRequest {
                        method: Method::POST,
                        url: &url,
                        route: &self.route,
                        allow_insecure_http: self.allow_insecure_http,
                        certificate_pin: self.certificate_pin.clone(),
                        headers,
                        body: Some(req_body),
                        timeout: DEFAULT_TIMEOUT,
                        max_response_bytes: MAX_SYNC_RESPONSE_BYTES,
                    })
                    .await?;
                if let Some(err) = http::rate_limit_error(&reply) {
                    return Err(err);
                }
                match reply.status {
                    200..=299 => match parse_receive_pack_status(&reply.body, &snap.target_ref)? {
                        ReceivePackResult::Ok => {
                            return Ok(PutOutcome {
                                etag: Some(new_blob_hex),
                                updated_at: Some(new_commit_hex),
                                created_gist_id: None,
                            });
                        }
                        ReceivePackResult::Rejected(msg) => {
                            // Disambiguate a concurrent branch update from a static permission /
                            // protected-branch rejection so static refusals don't loop as Conflict.
                            if let Ok(after_refs) = self.discover_refs("git-receive-pack").await
                                && after_refs.refs_map.get(&snap.target_ref).copied()
                                    != snap.head_oid
                            {
                                if attempt + 1 < MAX_BRANCH_MOVE_RETRIES {
                                    continue;
                                }
                                return Err(SyncTransportError::Conflict);
                            }
                            if is_auth_rejection_message(&msg) {
                                return Err(SyncTransportError::AuthFailed);
                            }
                            return Err(SyncTransportError::Unavailable);
                        }
                    },
                    401 | 403 => return Err(SyncTransportError::AuthFailed),
                    404 => return Err(SyncTransportError::NotFound),
                    409 => return Err(SyncTransportError::Conflict),
                    _ => return Err(SyncTransportError::Unavailable),
                }
            }
            Err(SyncTransportError::Conflict)
        })
    }

    fn get_blob<'a>(
        &'a self,
        _blob_id: &'a str,
    ) -> BoxFuture<'a, Result<Option<Vec<u8>>, SyncTransportError>> {
        Box::pin(async move { Ok(None) })
    }

    fn put_blob<'a>(
        &'a self,
        _blob_id: &'a str,
        _bytes: Vec<u8>,
    ) -> BoxFuture<'a, Result<(), SyncTransportError>> {
        Box::pin(async move { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn canonical_git_tree_sort_places_dirs_after_hyphenated_files() {
        // In Git tree sorting, directory `foo` sorts as `foo/` (`0x2f`), after `foo-bar` (`0x2d`).
        let mut entries = [
            TreeEntry {
                mode: "40000".into(),
                name: "foo".into(),
                oid: [1u8; 20],
            },
            TreeEntry {
                mode: "100644".into(),
                name: "foo-bar".into(),
                oid: [2u8; 20],
            },
            TreeEntry {
                mode: "100644".into(),
                name: "foo0".into(),
                oid: [3u8; 20],
            },
        ];
        entries.sort_by(git_tree_cmp);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["foo-bar", "foo", "foo0"]);
    }

    #[test]
    fn delta_decoder_reconstructs_copy_and_insert_instructions() {
        let base = b"hello world from mailx sync";
        // Delta: src=27, dst=24, copy(0..6)="hello ", insert("cnb "), copy(12..27)="from mailx sync"
        let mut delta = vec![base.len() as u8, 25u8];
        delta.extend_from_slice(&[0x80 | 0x10, 6]); // copy off=0, len=6 ("hello ")
        delta.push(4); // insert 4 bytes
        delta.extend_from_slice(b"cnb ");
        delta.extend_from_slice(&[0x80 | 0x01 | 0x10, 12, 15]); // copy off=12, len=15
        let out = apply_git_delta(base, &delta).unwrap();
        assert_eq!(out, b"hello cnb from mailx sync");
    }

    #[tokio::test]
    async fn cnb_git_smart_http_commits_preserves_siblings_and_detects_non_fast_forward() {
        struct MockGitRepo {
            head: Option<[u8; 20]>,
            objects: HashMap<[u8; 20], (GitObjKind, Vec<u8>)>,
        }
        // Seed repository with an existing sibling file `motty/backup.mottybak` to verify
        // MailX never clobbers other backups stored in the same repository!
        let sibling_blob = b"motty-encrypted-data".to_vec();
        let sibling_blob_oid = git_object_oid(GitObjKind::Blob, &sibling_blob);
        let motty_tree = serialize_tree(vec![TreeEntry {
            mode: "100644".into(),
            name: "backup.mottybak".into(),
            oid: sibling_blob_oid,
        }]);
        let motty_tree_oid = git_object_oid(GitObjKind::Tree, &motty_tree);
        let root_tree = serialize_tree(vec![TreeEntry {
            mode: "40000".into(),
            name: "motty".into(),
            oid: motty_tree_oid,
        }]);
        let root_tree_oid = git_object_oid(GitObjKind::Tree, &root_tree);
        let init_commit = format!(
            "tree {}\nauthor Alice <a@example.test> 1700000000 +0000\ncommitter Alice <a@example.test> 1700000000 +0000\n\ninit\n",
            hex::encode(root_tree_oid)
        )
        .into_bytes();
        let init_commit_oid = git_object_oid(GitObjKind::Commit, &init_commit);

        let mut objects = HashMap::new();
        objects.insert(sibling_blob_oid, (GitObjKind::Blob, sibling_blob));
        objects.insert(motty_tree_oid, (GitObjKind::Tree, motty_tree));
        objects.insert(root_tree_oid, (GitObjKind::Tree, root_tree));
        objects.insert(init_commit_oid, (GitObjKind::Commit, init_commit));

        let repo = Arc::new(Mutex::new(MockGitRepo {
            head: Some(init_commit_oid),
            objects,
        }));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let repo_bg = repo.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let repo = repo_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let h = String::from_utf8_lossy(&buf[..pos]);
                            for line in h.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else { return };
                    let h = String::from_utf8_lossy(&buf[..end]);
                    let first = h.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let body = &buf[end..buf.len().min(end + content_len)];

                    let (status, resp_body) = match (method, path) {
                        ("GET", "/alice/mailx-backup.git/info/refs?service=git-upload-pack") => {
                            let guard = repo.lock().unwrap();
                            let mut out = encode_pkt_line(b"# service=git-upload-pack\n");
                            out.extend_from_slice(b"0000");
                            if let Some(h) = guard.head {
                                let line = format!(
                                    "{} HEAD\0symref=HEAD:refs/heads/main shallow ofs-delta side-band-64k\n",
                                    hex::encode(h)
                                );
                                out.extend_from_slice(&encode_pkt_line(line.as_bytes()));
                                let ref_line = format!("{} refs/heads/main\n", hex::encode(h));
                                out.extend_from_slice(&encode_pkt_line(ref_line.as_bytes()));
                            }
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        ("GET", "/alice/mailx-backup.git/info/refs?service=git-receive-pack") => {
                            let guard = repo.lock().unwrap();
                            let mut out = encode_pkt_line(b"# service=git-receive-pack\n");
                            out.extend_from_slice(b"0000");
                            if let Some(h) = guard.head {
                                let line = format!(
                                    "{} refs/heads/main\0report-status side-band-64k\n",
                                    hex::encode(h)
                                );
                                out.extend_from_slice(&encode_pkt_line(line.as_bytes()));
                            }
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        ("POST", "/alice/mailx-backup.git/git-upload-pack") => {
                            let guard = repo.lock().unwrap();
                            let all_objs: Vec<(GitObjKind, Vec<u8>)> =
                                guard.objects.values().cloned().collect();
                            let pack = build_packfile(&all_objs).unwrap();
                            let mut out = encode_pkt_line(b"NAK\n");
                            let mut sb = vec![1u8];
                            sb.extend_from_slice(&pack);
                            out.extend_from_slice(&encode_pkt_line(&sb));
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        ("POST", "/alice/mailx-backup.git/git-receive-pack") => {
                            let (items, consumed) = parse_pkt_lines(body).unwrap();
                            let cmd_bytes = match items.first() {
                                Some(PktItem::Data(d)) => *d,
                                _ => b"",
                            };
                            let cmd_main = cmd_bytes.split(|&b| b == 0).next().unwrap_or(b"");
                            let cmd_str = std::str::from_utf8(cmd_main).unwrap().trim();
                            let mut toks = cmd_str.split_whitespace();
                            let old_hex = toks.next().unwrap();
                            let new_hex = toks.next().unwrap();
                            let ref_name = toks.next().unwrap();
                            let pack_slice = &body[consumed..];
                            let new_objs = parse_packfile(pack_slice).unwrap();

                            let mut guard = repo.lock().unwrap();
                            let cur_hex = guard
                                .head
                                .map(hex::encode)
                                .unwrap_or_else(|| ZERO_OID_HEX.to_owned());
                            let mut status_inner = encode_pkt_line(b"unpack ok\n");
                            if old_hex != cur_hex {
                                let ng = format!("ng {ref_name} non-fast-forward\n");
                                status_inner.extend_from_slice(&encode_pkt_line(ng.as_bytes()));
                            } else {
                                for (oid, obj) in new_objs {
                                    guard.objects.insert(oid, obj);
                                }
                                guard.head = parse_oid_hex(new_hex);
                                let ok = format!("ok {ref_name}\n");
                                status_inner.extend_from_slice(&encode_pkt_line(ok.as_bytes()));
                            }
                            status_inner.extend_from_slice(b"0000");
                            let mut sb = vec![1u8];
                            sb.extend_from_slice(&status_inner);
                            let mut out = encode_pkt_line(&sb);
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        _ => ("404 Not Found", Vec::new()),
                    };

                    let head = format!(
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&resp_body).await;
                });
            }
        });

        let transport = GitSmartHttpTransport::new_cnb(
            &format!("http://{addr}"),
            "alice/mailx-backup",
            "mailx/mailx-sync.v1.json",
            SecretValue::new("cnb_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        // Initially file is absent even though repo has an initial commit with `motty/backup.mottybak`.
        transport.test_access().await.unwrap();
        assert!(transport.fetch_document().await.unwrap().is_none());

        // First commit writes `mailx/mailx-sync.v1.json` while preserving `motty/backup.mottybak`.
        let out1 = transport
            .put_document(br#"{"vault":"cnb-v1"}"#.to_vec(), PutCondition::CreateNew)
            .await
            .unwrap();
        let blob1 = out1.etag.clone().unwrap();
        let commit1 = out1.updated_at.clone().unwrap();
        let doc1 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc1.bytes, br#"{"vault":"cnb-v1"}"#);
        assert_eq!(doc1.etag.as_deref(), Some(blob1.as_str()));
        assert_eq!(doc1.updated_at.as_deref(), Some(commit1.as_str()));

        // Verify sibling `motty/backup.mottybak` still exists in the new commit tree!
        {
            let guard = repo.lock().unwrap();
            let (_, commit_data) = guard.objects.get(&guard.head.unwrap()).unwrap();
            let root_oid = parse_commit_tree_oid(commit_data).unwrap();
            let (_, sibling) = GitSmartHttpTransport::locate_file_in_tree(
                &guard.objects,
                root_oid,
                &["motty".to_owned(), "backup.mottybak".to_owned()],
            )
            .unwrap()
            .unwrap();
            assert_eq!(sibling.as_slice(), b"motty-encrypted-data");
        }

        // Stale expected_etag -> Conflict
        assert_eq!(
            transport
                .put_document(
                    br#"{"vault":"stale"}"#.to_vec(),
                    PutCondition::IfMatch(&hex::encode(init_commit_oid))
                )
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // Fresh blob OID etag -> second commit succeeds
        let out2 = transport
            .put_document(
                br#"{"vault":"cnb-v2"}"#.to_vec(),
                PutCondition::IfMatch(&blob1),
            )
            .await
            .unwrap();
        assert_ne!(out2.etag.as_deref(), Some(blob1.as_str()));
        let doc2 = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(doc2.bytes, br#"{"vault":"cnb-v2"}"#);
    }

    #[test]
    fn pkt_lines_handle_0001_0002_err_and_receive_pack_wire_format() {
        // 0001 delimiter and 0002 response-end must not fail parsing.
        let mut wire = encode_pkt_line(b"hello\n");
        wire.extend_from_slice(b"0001");
        wire.extend_from_slice(&encode_pkt_line(b"world\n"));
        wire.extend_from_slice(b"0002");
        wire.extend_from_slice(b"0000");
        let (items, consumed) = parse_pkt_lines(&wire).unwrap();
        assert_eq!(consumed, wire.len());
        assert_eq!(items.len(), 3); // hello, world, flush

        // ERR pkt-line with permission error maps to AuthFailed.
        let err_wire = encode_pkt_line(b"ERR permission denied\n");
        assert_eq!(
            parse_ref_discovery(&err_wire).unwrap_err(),
            SyncTransportError::AuthFailed
        );

        // receive-pack command line has space after NUL and NO trailing LF.
        let cmd =
            build_receive_pack_command_line(ZERO_OID_HEX, ZERO_OID_HEX, "refs/heads/main", true);
        assert!(cmd.contains("\0 report-status agent=MailX side-band-64k"));
        assert!(!cmd.ends_with('\n'));
    }

    #[tokio::test]
    async fn git_http_reuses_snapshot_enforces_create_new_and_preserves_exec_mode() {
        struct MockRepo {
            head: [u8; 20],
            objects: HashMap<[u8; 20], (GitObjKind, Vec<u8>)>,
            upload_pack_posts: usize,
        }
        let initial_bytes = br#"{"vault":"exec-mode"}"#.to_vec();
        let initial_blob_oid = git_object_oid(GitObjKind::Blob, &initial_bytes);
        let mailx_tree = serialize_tree(vec![TreeEntry {
            mode: "100755".into(),
            name: "mailx-sync.v1.json".into(),
            oid: initial_blob_oid,
        }]);
        let mailx_tree_oid = git_object_oid(GitObjKind::Tree, &mailx_tree);
        let root_tree = serialize_tree(vec![TreeEntry {
            mode: "40000".into(),
            name: "mailx".into(),
            oid: mailx_tree_oid,
        }]);
        let root_tree_oid = git_object_oid(GitObjKind::Tree, &root_tree);
        let init_commit = format!(
            "tree {}\nauthor Alice <a@example.test> 1700000000 +0000\ncommitter Alice <a@example.test> 1700000000 +0000\n\ninit\n",
            hex::encode(root_tree_oid)
        )
        .into_bytes();
        let init_commit_oid = git_object_oid(GitObjKind::Commit, &init_commit);

        let mut objects = HashMap::new();
        objects.insert(initial_blob_oid, (GitObjKind::Blob, initial_bytes.clone()));
        objects.insert(mailx_tree_oid, (GitObjKind::Tree, mailx_tree));
        objects.insert(root_tree_oid, (GitObjKind::Tree, root_tree));
        objects.insert(init_commit_oid, (GitObjKind::Commit, init_commit));

        let repo = Arc::new(Mutex::new(MockRepo {
            head: init_commit_oid,
            objects,
            upload_pack_posts: 0,
        }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let repo_bg = repo.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let repo = repo_bg.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let h = String::from_utf8_lossy(&buf[..pos]);
                            for line in h.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else { return };
                    let h = String::from_utf8_lossy(&buf[..end]);
                    let first = h.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");
                    let body = &buf[end..buf.len().min(end + content_len)];

                    let (status, resp_body) = match (method, path) {
                        ("GET", "/alice/cache.git/info/refs?service=git-upload-pack") => {
                            let g = repo.lock().unwrap();
                            let mut out = encode_pkt_line(b"# service=git-upload-pack\n");
                            out.extend_from_slice(b"0000");
                            let line = format!(
                                "{} HEAD\0symref=HEAD:refs/heads/main shallow ofs-delta side-band-64k\n",
                                hex::encode(g.head)
                            );
                            out.extend_from_slice(&encode_pkt_line(line.as_bytes()));
                            out.extend_from_slice(&encode_pkt_line(
                                format!("{} refs/heads/main\n", hex::encode(g.head)).as_bytes(),
                            ));
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        ("GET", "/alice/cache.git/info/refs?service=git-receive-pack") => {
                            let g = repo.lock().unwrap();
                            let mut out = encode_pkt_line(b"# service=git-receive-pack\n");
                            out.extend_from_slice(b"0000");
                            let line = format!(
                                "{} refs/heads/main\0report-status side-band-64k\n",
                                hex::encode(g.head)
                            );
                            out.extend_from_slice(&encode_pkt_line(line.as_bytes()));
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        ("POST", "/alice/cache.git/git-upload-pack") => {
                            let mut g = repo.lock().unwrap();
                            g.upload_pack_posts += 1;
                            let objs: Vec<(GitObjKind, Vec<u8>)> =
                                g.objects.values().cloned().collect();
                            let pack = build_packfile(&objs).unwrap();
                            let mut out = encode_pkt_line(b"NAK\n");
                            let mut frame = vec![1u8];
                            frame.extend_from_slice(&pack);
                            out.extend_from_slice(&encode_pkt_line(&frame));
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        ("POST", "/alice/cache.git/git-receive-pack") => {
                            let (items, consumed) = parse_pkt_lines(body).unwrap();
                            let cmd_text = match &items[0] {
                                PktItem::Data(d) => String::from_utf8_lossy(d).into_owned(),
                                _ => panic!("expected command line"),
                            };
                            let mut toks = cmd_text.split_whitespace();
                            let _old = toks.next().unwrap();
                            let new_hex = toks.next().unwrap();
                            let new_oid: [u8; 20] =
                                hex::decode(new_hex).unwrap().try_into().unwrap();
                            let new_objs = parse_packfile(&body[consumed..]).unwrap();
                            let mut g = repo.lock().unwrap();
                            for (oid, obj) in new_objs {
                                g.objects.insert(oid, obj);
                            }
                            g.head = new_oid;
                            let mut inner = encode_pkt_line(b"unpack ok\n");
                            inner.extend_from_slice(&encode_pkt_line(b"ok refs/heads/main\n"));
                            inner.extend_from_slice(b"0000");
                            let mut frame = vec![1u8];
                            frame.extend_from_slice(&inner);
                            let mut out = encode_pkt_line(&frame);
                            out.extend_from_slice(b"0000");
                            ("200 OK", out)
                        }
                        _ => ("404 Not Found", Vec::new()),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&resp_body).await;
                });
            }
        });

        let transport = GitSmartHttpTransport::new_cnb(
            &format!("http://{addr}"),
            "alice/cache",
            "mailx/mailx-sync.v1.json",
            SecretValue::new("cnb_tok".into()),
            NetRoute::default(),
            true,
            None,
        )
        .unwrap();

        // 1. Fetch populates cached RepoSnapshot (1st git-upload-pack).
        let fetched = transport.fetch_document().await.unwrap().unwrap();
        assert_eq!(fetched.bytes, initial_bytes);
        let blob1 = fetched.etag.clone().unwrap();
        assert_eq!(repo.lock().unwrap().upload_pack_posts, 1);

        // 2. CreateNew with IDENTICAL bytes must still return Conflict (checked before no-op short-circuit).
        assert_eq!(
            transport
                .put_document(initial_bytes.clone(), PutCondition::CreateNew)
                .await
                .unwrap_err(),
            SyncTransportError::Conflict
        );

        // 3. Re-fetch to refresh snapshot, then put_document with IfMatch reuses cached snapshot (zero extra upload-pack)
        //    and preserves the existing 100755 executable leaf mode.
        let _ = transport.fetch_document().await.unwrap().unwrap();
        let posts_before_put = repo.lock().unwrap().upload_pack_posts;
        let out = transport
            .put_document(
                br#"{"vault":"exec-mode-v2"}"#.to_vec(),
                PutCondition::IfMatch(&blob1),
            )
            .await
            .unwrap();
        assert!(out.etag.is_some());
        assert_eq!(
            repo.lock().unwrap().upload_pack_posts,
            posts_before_put,
            "put_document must reuse cached RepoSnapshot when remote tip is unchanged"
        );

        // Verify new tree preserved mode `100755` on `mailx-sync.v1.json`.
        let g = repo.lock().unwrap();
        let (_, commit_bytes) = g.objects.get(&g.head).unwrap();
        let root_oid = parse_commit_tree_oid(commit_bytes).unwrap();
        let (_, root_bytes) = g.objects.get(&root_oid).unwrap();
        let root_entries = parse_tree(root_bytes).unwrap();
        let mailx_entry = root_entries.iter().find(|e| e.name == "mailx").unwrap();
        let (_, mailx_bytes) = g.objects.get(&mailx_entry.oid).unwrap();
        let mailx_entries = parse_tree(mailx_bytes).unwrap();
        let file_entry = mailx_entries
            .iter()
            .find(|e| e.name == "mailx-sync.v1.json")
            .unwrap();
        assert_eq!(file_entry.mode, "100755");
    }
}
