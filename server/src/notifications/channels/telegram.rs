use serde::Deserialize;
use serde_json::json;
use url::Url;
use zeroize::Zeroizing;

use super::{AuthError, Notice, Outcome, PreparedRequest, Secret, is_identifier};

pub(super) fn chat(secret: &Secret) -> Result<Chat, AuthError> {
    let value = secret.as_str();
    let id = value
        .parse::<i64>()
        .map_err(|_| AuthError::InvalidSetting("chatId"))?;
    if id == 0 || id.unsigned_abs() >= (1 << 52) || id.to_string() != value {
        return Err(AuthError::InvalidSetting("chatId"));
    }
    Ok(Chat { id })
}

pub(super) fn endpoint(token: &Secret, chat_id: &Secret) -> Result<Url, AuthError> {
    chat(chat_id)?;
    let (bot_id, key) = token
        .as_str()
        .split_once(':')
        .ok_or(AuthError::InvalidSetting("token"))?;
    if bot_id.starts_with('0')
        || !bot_id.bytes().all(|b| b.is_ascii_digit())
        || bot_id.is_empty()
        || !is_identifier(key)
    {
        return Err(AuthError::InvalidSetting("token"));
    }
    let address = Zeroizing::new(format!(
        "https://api.telegram.org/bot{}/sendMessage",
        token.as_str()
    ));
    Url::parse(&address).map_err(|_| AuthError::InvalidSetting("token"))
}

pub(super) fn request(
    url: Url,
    notice: &Notice,
    chat: &Chat,
) -> Result<PreparedRequest, AuthError> {
    let text = format!("{}\n{}", notice.title, notice.text);
    if text.chars().count() > 4096 {
        return Err(AuthError::InvalidSetting("template"));
    }
    PreparedRequest::json(
        url,
        &json!({
            "chat_id": chat.id,
            "text": text,
            "link_preview_options": {"is_disabled": true}
        }),
        None,
    )
}

#[derive(Deserialize)]
struct Receipt {
    ok: bool,
    result: Option<Message>,
    error_code: Option<i64>,
    parameters: Option<Parameters>,
}

#[derive(Deserialize)]
struct Message {
    message_id: i64,
    chat: Chat,
}

#[derive(Deserialize)]
pub(crate) struct Chat {
    id: i64,
}

#[derive(Default, Deserialize)]
struct Parameters {
    retry_after: Option<u64>,
    migrate_to_chat_id: Option<i64>,
}

pub(super) fn result(body: &[u8], expected_chat: Chat) -> Option<Outcome> {
    let receipt: Receipt = serde_json::from_slice(body).ok()?;
    if receipt.ok {
        // Telegram can accept a scheduled message before assigning a usable ID.
        let valid_message = receipt
            .result
            .is_some_and(|message| message.message_id >= 0 && message.chat.id == expected_chat.id);
        return Some(
            if valid_message && receipt.error_code.is_none() && receipt.parameters.is_none() {
                Outcome::Accepted
            } else {
                Outcome::Unknown
            },
        );
    }
    if receipt.result.is_some() {
        return Some(Outcome::Unknown);
    }
    let parameters = receipt.parameters.unwrap_or_default();
    if parameters.migrate_to_chat_id.is_some() {
        return Some(Outcome::Suspend("telegramMigration"));
    }
    Some(match receipt.error_code? {
        401 => Outcome::Suspend("credentials"),
        403 => Outcome::Rejected("forbidden"),
        429 => Outcome::RateLimited(parameters.retry_after),
        500..=599 => Outcome::Unknown,
        _ => Outcome::Rejected("rejected"),
    })
}
