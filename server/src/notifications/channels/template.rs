use serde::{Deserialize, Serialize};

use crate::auth::AuthError;

const MAX_TITLE_BYTES: usize = 256;
const MAX_TEXT_BYTES: usize = 4096;
const TEST_COUNT: usize = 2;
const TEST_PREFIX: &str = "[Test] ";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Template {
    pub title: String,
    pub text: String,
}

/// The Webhook wire schema is also the complete set of fields supplied to adapters.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Notice {
    event: &'static str,
    delivery_id: String,
    pub(super) title: String,
    pub(super) text: String,
    count: usize,
}

impl Template {
    pub(crate) fn render(
        &self,
        delivery_id: &str,
        count: usize,
        test: bool,
    ) -> Result<Notice, AuthError> {
        let count = if test { TEST_COUNT } else { count };
        if !(1..=super::super::MAX_MESSAGES).contains(&count) {
            return Err(AuthError::InvalidSetting("count"));
        }
        let digits = count.to_string();
        let mut title = render_field(&self.title, &digits, MAX_TITLE_BYTES, false)?;
        if test {
            title.insert_str(0, TEST_PREFIX);
            if title.len() > MAX_TITLE_BYTES {
                return Err(AuthError::InvalidSetting("template"));
            }
        }
        Ok(Notice {
            event: if test { "test" } else { "newMail" },
            delivery_id: delivery_id.to_owned(),
            title,
            text: render_field(&self.text, &digits, MAX_TEXT_BYTES, true)?,
            count,
        })
    }
}

fn render_field(
    value: &str,
    digits: &str,
    limit: usize,
    multiline: bool,
) -> Result<String, AuthError> {
    if value.len() > limit
        || value.trim().is_empty()
        || value
            .chars()
            .any(|c| c.is_control() && !(multiline && c == '\n'))
    {
        return Err(AuthError::InvalidSetting("template"));
    }
    let rendered = value.replace("{{count}}", digits);
    if rendered.len() > limit || rendered.contains(['{', '}']) {
        return Err(AuthError::InvalidSetting("template"));
    }
    Ok(rendered)
}
