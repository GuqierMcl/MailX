use serde::{Deserialize, Serialize};
use url::Url;

use super::{
    AuthError, Notice, Outcome, PreparedRequest, Secret, is_identifier, service_root,
    validate_bearer,
};

// ntfy defaults to twice the 4096-byte message limit for JSON publishing.
const MAX_PUBLISH_BYTES: usize = 8192;

pub(super) fn endpoint(
    address: &Secret,
    topic: &Secret,
    token: Option<&Secret>,
) -> Result<Url, AuthError> {
    let topic = topic.as_str();
    if topic.len() > 64
        || !is_identifier(topic)
        || matches!(
            topic,
            "docs"
                | "static"
                | "file"
                | "app"
                | "metrics"
                | "account"
                | "settings"
                | "signup"
                | "login"
                | "v1"
        )
    {
        return Err(AuthError::InvalidSetting("topic"));
    }
    validate_bearer(token)?;
    service_root(address, "ntfy.sh")
}

pub(super) fn request(
    url: Url,
    notice: &Notice,
    topic: &Secret,
    token: Option<&Secret>,
) -> Result<PreparedRequest, AuthError> {
    #[derive(Serialize)]
    struct Publish<'a> {
        topic: &'a str,
        title: &'a str,
        message: &'a str,
    }
    let message = Publish {
        topic: topic.as_str(),
        title: &notice.title,
        message: &notice.text,
    };
    let request = PreparedRequest::json(url, &message, token)?;
    if request.body.len() > MAX_PUBLISH_BYTES {
        return Err(AuthError::InvalidSetting("ntfyPayload"));
    }
    Ok(request)
}

pub(super) fn result(body: &[u8], expected_topic: &Secret) -> Option<Outcome> {
    #[derive(Deserialize)]
    struct Receipt {
        id: String,
        event: String,
        topic: Secret,
    }
    let receipt: Receipt = serde_json::from_slice(body).ok()?;
    Some(
        if !receipt.id.trim().is_empty()
            && receipt.event == "message"
            && receipt.topic == *expected_topic
        {
            Outcome::Accepted
        } else {
            Outcome::Unknown
        },
    )
}
