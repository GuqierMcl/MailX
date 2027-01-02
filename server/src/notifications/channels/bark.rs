use serde::{Deserialize, Serialize, de::IgnoredAny};
use url::Url;

use super::{AuthError, Notice, Outcome, PreparedRequest, Secret, service_root};

// bark-server v2.4.2 adds these fields before handing an alert to APNs.
// The device key is part of the gateway request only.
const APS_ENVELOPE: &str = r#"{"aps":{"alert":{"body":"","title":""},"category":"myNotificationCategory","mutable-content":1,"sound":"1107"}}"#;
const APNS_LIMIT: usize = 4096;

fn alert_bytes(text: &str) -> usize {
    // Go's encoding/json also escapes HTML metacharacters and line separators.
    // Template rendering disallows control characters other than line feeds.
    text.chars()
        .map(|c| match c {
            '"' | '\\' | '\n' => 2,
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => 6,
            _ => c.len_utf8(),
        })
        .sum()
}

pub(super) fn endpoint(address: &Secret, device_key: &Secret) -> Result<Url, AuthError> {
    let mut url = service_root(address, "api.day.app")?;
    let key = device_key.as_str();
    if key.is_empty() || key.contains(',') || key.chars().any(char::is_whitespace) {
        return Err(AuthError::InvalidSetting("deviceKey"));
    }
    url.set_path("/push");
    Ok(url)
}

pub(super) fn request(
    url: Url,
    notice: &Notice,
    key: &Secret,
) -> Result<PreparedRequest, AuthError> {
    if APS_ENVELOPE.len() + alert_bytes(&notice.title) + alert_bytes(&notice.text) > APNS_LIMIT {
        return Err(AuthError::InvalidSetting("barkPayload"));
    }
    #[derive(Serialize)]
    struct Push<'a> {
        device_key: &'a str,
        title: &'a str,
        body: &'a str,
    }
    let push = Push {
        device_key: key.as_str(),
        title: &notice.title,
        body: &notice.text,
    };
    PreparedRequest::json(url, &push, None)
}

pub(super) fn result(body: &[u8]) -> Option<Outcome> {
    #[derive(Deserialize)]
    struct Receipt {
        code: i64,
        data: Option<IgnoredAny>,
    }
    let receipt: Receipt = serde_json::from_slice(body).ok()?;
    // A batch response can report code 200 even when individual devices failed.
    Some(match receipt.code {
        200 if receipt.data.is_none() => Outcome::Accepted,
        200 | 500..=599 => Outcome::Unknown,
        410 => Outcome::Suspend("barkDevice"),
        429 => Outcome::RateLimited(None),
        _ => Outcome::Rejected("rejected"),
    })
}
