//! Decode the UID SEARCH replies on the bounded sent-copy connection. A compact
//! ALL range is subject to the same 32-candidate limit as the identity fetch.
use async_imap::imap_proto::{Capability, MailboxDatum, RequestId, Response};

use super::ImapError;

pub(super) const MAX_COPY_CANDIDATES: usize = 32;

fn invalid() -> ImapError {
    ImapError::Protocol("inconclusive UID SEARCH response".into())
}

pub(super) fn parse_response<'a>(
    raw: &'a [u8],
    tag: &RequestId,
) -> Result<Response<'a>, ImapError> {
    if let Ok(([], response)) = Response::parse(raw) {
        return Ok(response);
    }
    if raw
        .get(..13)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"* CAPABILITY "))
    {
        // imap-proto requires IMAP4rev1 in every advertisement. A rev2-only
        // server may legitimately omit it. Only accept well-formed atoms.
        let list = raw[13..].strip_suffix(b"\r\n").ok_or_else(invalid)?;
        let caps = std::str::from_utf8(list).map_err(|_| invalid())?;
        let mut values = Vec::new();
        let mut rev2 = false;
        for cap in caps.split(' ') {
            if cap.is_empty()
                || !cap
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !b"(){%*\x22\x5c]".contains(&b))
            {
                return Err(invalid());
            }
            rev2 |= cap.eq_ignore_ascii_case("IMAP4rev2");
            values.push(Capability::Atom(cap.into()));
        }
        if rev2 {
            return Ok(Response::Capabilities(values));
        }
        return Err(invalid());
    }
    if !raw
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"* ESEARCH"))
    {
        return Err(invalid());
    }
    let line = std::str::from_utf8(raw.strip_suffix(b"\r\n").ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let mut fields = line.split_ascii_whitespace();
    if fields.next() != Some("*")
        || !fields
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("ESEARCH"))
    {
        return Err(invalid());
    }
    let mut key = fields.next();
    if key.is_some_and(|word| word.eq_ignore_ascii_case("(TAG")) {
        let correlated = fields
            .next()
            .and_then(|s| s.strip_prefix('"'))
            .and_then(|s| s.strip_suffix("\")"))
            .ok_or_else(invalid)?;
        if correlated.as_bytes() != tag.as_bytes() {
            return Err(invalid());
        }
        key = fields.next();
    }
    if !key.is_some_and(|word| word.eq_ignore_ascii_case("UID")) {
        return Err(invalid());
    }
    let mut uids = None;
    let mut count = None;
    let mut has_results = false;
    while let Some(key) = fields.next() {
        let value = fields.next().ok_or_else(invalid)?;
        if key.eq_ignore_ascii_case("ALL") && uids.is_none() {
            uids = Some(uid_set(value)?);
        } else if key.eq_ignore_ascii_case("COUNT") && count.is_none() {
            count = Some(value.parse::<usize>().map_err(|_| invalid())?);
        } else if key.eq_ignore_ascii_case("MIN") || key.eq_ignore_ascii_case("MAX") {
            uid(value)?;
            has_results = true;
        } else {
            return Err(invalid());
        }
    }
    // With default ALL, an empty match omits the ALL result entirely.
    let uids = uids.unwrap_or_default();
    if count.is_some_and(|n| n != uids.len()) || (has_results && uids.is_empty()) {
        return Err(invalid());
    }
    Ok(Response::MailboxData(MailboxDatum::Search(uids)))
}

fn uid(s: &str) -> Result<u32, ImapError> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    s.parse::<u32>()
        .ok()
        .filter(|&n| n != 0)
        .ok_or_else(invalid)
}

fn uid_set(set: &str) -> Result<Vec<u32>, ImapError> {
    let mut uids = Vec::new();
    for part in set.split(',') {
        let (lo, hi) = part.split_once(':').unwrap_or((part, part));
        let (lo, hi) = (uid(lo)?, uid(hi)?);
        let len = lo.abs_diff(hi) as usize;
        if len >= MAX_COPY_CANDIDATES - uids.len() {
            return Err(invalid());
        }
        uids.extend(lo.min(hi)..=lo.max(hi));
    }
    uids.sort_unstable();
    uids.dedup();
    Ok(uids)
}
