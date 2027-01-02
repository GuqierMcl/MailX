//! Group webhooks with a fixed provider URL and a plain-text payload.

use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use url::Url;
use zeroize::Zeroizing;

use super::{AuthError, Notice, Outcome, PreparedRequest, Secret, is_identifier, parse_endpoint};

fn official_endpoint(address: &Secret, host: &str) -> Result<Url, AuthError> {
    let url = parse_endpoint(address)?;
    if url.scheme() != "https" || url.host_str() != Some(host) || url.port().is_some() {
        return Err(AuthError::InvalidSetting("url"));
    }
    Ok(url)
}

pub(super) fn feishu_url(address: &Secret) -> Result<Url, AuthError> {
    let url = official_endpoint(address, "open.feishu.cn")?;
    if url.query().is_some()
        || !url
            .path()
            .strip_prefix("/open-apis/bot/v2/hook/")
            .is_some_and(is_identifier)
    {
        return Err(AuthError::InvalidSetting("url"));
    }
    Ok(url)
}

pub(super) fn wecom_url(address: &Secret) -> Result<Url, AuthError> {
    let url = official_endpoint(address, "qyapi.weixin.qq.com")?;
    let key = url.query().and_then(|query| query.strip_prefix("key="));
    if url.path() != "/cgi-bin/webhook/send" || !key.is_some_and(is_identifier) {
        return Err(AuthError::InvalidSetting("url"));
    }
    Ok(url)
}

fn group_text(notice: &Notice) -> Result<String, AuthError> {
    let text = format!("{}\n{}", notice.title, notice.text);
    let lowercase = text.to_ascii_lowercase();
    if [
        "<at ",
        "<at>",
        "<at\n",
        "<@",
        "@all",
        "@everyone",
        "@所有人",
        "@全体成员",
    ]
    .iter()
    .any(|marker| lowercase.contains(marker))
    {
        return Err(AuthError::InvalidSetting("template"));
    }
    Ok(text)
}

pub(super) fn feishu_request(
    url: Url,
    notice: &Notice,
    signing_key: Option<&Secret>,
    now: i64,
) -> Result<PreparedRequest, AuthError> {
    let mut payload = json!({"msg_type": "text", "content": {"text": group_text(notice)?}});
    if let Some(secret) = signing_key {
        // Feishu uses the timestamp and secret as the HMAC key for an empty message.
        let key = Zeroizing::new(format!("{now}\n{}", secret.as_str()));
        let signature = Hmac::<Sha256>::new_from_slice(key.as_bytes())
            .map_err(|_| AuthError::InvalidSetting("signingKey"))?
            .finalize()
            .into_bytes();
        payload["timestamp"] = json!(now.to_string());
        payload["sign"] = json!(STANDARD.encode(signature));
    }
    let request = PreparedRequest::json(url, &payload, None)?;
    if request.body.len() > 20 * 1024 {
        return Err(AuthError::InvalidSetting("template"));
    }
    Ok(request)
}

pub(super) fn wecom_request(url: Url, notice: &Notice) -> Result<PreparedRequest, AuthError> {
    let text = group_text(notice)?;
    if text.len() > 2048 {
        return Err(AuthError::InvalidSetting("template"));
    }
    PreparedRequest::json(
        url,
        &json!({"msgtype": "text", "text": {"content": text}}),
        None,
    )
}

pub(super) fn feishu_result(body: &[u8]) -> Option<Outcome> {
    #[derive(Deserialize)]
    struct Receipt {
        code: i64,
        #[serde(rename = "StatusCode")]
        status_code: Option<i64>,
    }
    let receipt: Receipt = serde_json::from_slice(body).ok()?;
    if receipt
        .status_code
        .is_some_and(|code| (code == 0) != (receipt.code == 0))
    {
        return Some(Outcome::Unknown);
    }
    Some(match receipt.code {
        0 => Outcome::Accepted,
        // Custom bot pressure limit and the Open Platform gateway limit.
        11232 | 99991400 => Outcome::RateLimited(None),
        19021 => Outcome::Rejected("feishuSignature"),
        19022 => Outcome::Rejected("feishuIp"),
        19024 => Outcome::Rejected("feishuKeyword"),
        _ => Outcome::Rejected("rejected"),
    })
}

pub(super) fn wecom_result(body: &[u8]) -> Option<Outcome> {
    #[derive(Deserialize)]
    struct Receipt {
        errcode: i64,
    }
    let receipt: Receipt = serde_json::from_slice(body).ok()?;
    Some(match receipt.errcode {
        0 => Outcome::Accepted,
        // Group webhooks have a minute window. Avoid exhausting all attempts within it.
        45009 => Outcome::RateLimited(Some(60)),
        93000 => Outcome::Suspend("wecomRemoved"),
        93001 => Outcome::Rejected("wecomGroup"),
        93004 => Outcome::Suspend("wecomDisabled"),
        _ => Outcome::Rejected("rejected"),
    })
}
