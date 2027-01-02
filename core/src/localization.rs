//! Host-independent text adapters. Dates, numbers and list joining keep their
//! existing format; the host supplies the effective UI language.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;
use ts_rs::TS;

use crate::mail::render::OversizedReason;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum SupportedLocale {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "ja")]
    Ja,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum LanguagePreference {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "ja")]
    Ja,
}

impl SupportedLocale {
    // Canonical UI language order: zh-CN, en, zh-TW, ja (future: ko).
    pub const ALL: [Self; 4] = [Self::ZhCn, Self::En, Self::ZhTw, Self::Ja];

    pub fn as_tag(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::En => "en",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja",
        }
    }

    /// Map a system language tag. Other languages and failures use English.
    pub fn from_system_tag(tag: Option<&str>) -> Self {
        let cleaned = tag
            .unwrap_or_default()
            .trim()
            .split(['.', '@'])
            .next()
            .unwrap_or_default();
        let mut subtags = cleaned.split(['-', '_']);
        let language = subtags.next().unwrap_or_default();
        if language.eq_ignore_ascii_case("zh") {
            let rest: Vec<&str> = subtags.collect();
            if rest.iter().any(|part| part.eq_ignore_ascii_case("hant")) {
                Self::ZhTw
            } else if rest.iter().any(|part| part.eq_ignore_ascii_case("hans")) {
                Self::ZhCn
            } else if rest.iter().any(|part| {
                part.eq_ignore_ascii_case("tw")
                    || part.eq_ignore_ascii_case("hk")
                    || part.eq_ignore_ascii_case("mo")
            }) {
                Self::ZhTw
            } else {
                Self::ZhCn
            }
        } else if language.eq_ignore_ascii_case("ja") {
            Self::Ja
        } else {
            Self::En
        }
    }

    pub fn resolve(preference: &str, system: Self) -> Self {
        match preference {
            "zh-CN" => Self::ZhCn,
            "en" => Self::En,
            "zh-TW" => Self::ZhTw,
            "ja" => Self::Ja,
            _ => system,
        }
    }

    fn text(self, templates: bool, key: &str, values: &[(&str, &str)]) -> String {
        let catalog = catalogs(self);
        let resources = if templates { &catalog.1 } else { &catalog.0 };
        let fallback = catalogs(match self {
            Self::ZhTw => Self::ZhCn,
            Self::Ja | Self::ZhCn => Self::En,
            Self::En => Self::ZhCn,
        });
        let fallback = if templates { &fallback.1 } else { &fallback.0 };
        let template = resources
            .get(key)
            .or_else(|| fallback.get(key))
            .and_then(Value::as_str)
            .unwrap_or("MailX");
        interpolate(template, values)
    }

    /// Label of the control that unfolds a quoted earlier message in the reader.
    pub fn quoted_text_label(self) -> &'static str {
        match self {
            Self::ZhCn => "显示引用内容",
            Self::En => "Show quoted text",
            Self::ZhTw => "顯示引用內容",
            Self::Ja => "引用文を表示",
        }
    }

    /// Notice in the reader in place of an embedded image it does not show.
    pub fn oversized_image_label(self, reason: OversizedReason) -> &'static str {
        match (self, reason) {
            (Self::ZhCn, OversizedReason::Resolution) => "图片分辨率过高，无法直接预览",
            (Self::ZhCn, OversizedReason::FileSize) => "图片文件过大，无法直接预览",
            (Self::En, OversizedReason::Resolution) => "Image resolution is too high to preview",
            (Self::En, OversizedReason::FileSize) => "Image file is too large to preview",
            (Self::ZhTw, OversizedReason::Resolution) => "圖片解析度過高，無法直接預覽",
            (Self::ZhTw, OversizedReason::FileSize) => "圖片檔案過大，無法直接預覽",
            (Self::Ja, OversizedReason::Resolution) => {
                "画像の解像度が高すぎるためプレビューできません"
            }
            (Self::Ja, OversizedReason::FileSize) => {
                "画像ファイルが大きすぎるためプレビューできません"
            }
        }
    }

    /// Action of that notice: saves the file the message carries, unchanged.
    pub fn save_original_image_label(self) -> &'static str {
        match self {
            Self::ZhCn => "保存原图",
            Self::En => "Save original",
            Self::ZhTw => "儲存原圖",
            Self::Ja => "元の画像を保存",
        }
    }

    pub fn no_subject(self) -> String {
        self.text(false, "noSubject", &[])
    }
    pub fn new_mail_title(self) -> String {
        self.text(true, "newMailTitle", &[])
    }
    pub fn test_notification(self) -> String {
        self.text(false, "test", &[])
    }

    pub fn verification_code(self, code: &str) -> String {
        self.text(false, "verificationCode", &[("code", code)])
    }
    pub fn copy_verification_code(self) -> String {
        self.text(false, "copyVerificationCode", &[])
    }
    pub fn copy_code_unavailable(self) -> String {
        self.text(false, "copyCodeUnavailable", &[])
    }
    pub fn copy_code_open_mail(self) -> String {
        self.text(false, "copyCodeOpenMail", &[])
    }
    pub fn code_copied_and_trashed(self) -> String {
        self.text(false, "codeCopiedAndTrashed", &[])
    }
    pub fn code_undo_hint(self) -> String {
        self.text(false, "codeUndoHint", &[])
    }
    pub fn code_undo(self) -> String {
        self.text(false, "codeUndo", &[])
    }
    pub fn code_undo_failed(self) -> String {
        self.text(false, "codeUndoFailed", &[])
    }
    pub fn code_undo_failed_hint(self) -> String {
        self.text(false, "codeUndoFailedHint", &[])
    }
    pub fn code_copied_mail_kept(self) -> String {
        self.text(false, "codeCopiedMailKept", &[])
    }
    pub fn code_cleanup_failed_hint(self) -> String {
        self.text(false, "codeCleanupFailedHint", &[])
    }
    pub fn code_undo_unavailable(self) -> String {
        self.text(false, "codeUndoUnavailable", &[])
    }
    pub fn code_undo_unavailable_hint(self) -> String {
        self.text(false, "codeUndoUnavailableHint", &[])
    }
    pub fn notification_action(self, action: crate::NotificationAction) -> String {
        let key = match action {
            crate::NotificationAction::Star => "actionStar",
            crate::NotificationAction::Read => "actionRead",
            crate::NotificationAction::Archive => "actionArchive",
            crate::NotificationAction::Delete => "actionDelete",
        };
        self.text(false, key, &[])
    }
    pub fn notification_action_failed(self) -> String {
        self.text(false, "actionFailed", &[])
    }
    pub fn notification_action_failed_hint(self) -> String {
        self.text(false, "actionFailedHint", &[])
    }
    pub fn notification_action_unavailable(self) -> String {
        self.text(false, "actionUnavailable", &[])
    }
    pub fn notification_action_unavailable_hint(self) -> String {
        self.text(false, "actionUnavailableHint", &[])
    }

    pub fn new_mail(self, count: u32) -> String {
        let key = if self == Self::En && count == 1 {
            "newMail_one"
        } else {
            "newMail_other"
        };
        self.text(false, key, &[("count", &count.to_string())])
    }

    pub fn new_mail_from(self, count: u32, senders: &str, more: bool) -> String {
        let key = if self == Self::En && count == 1 {
            "newMailFrom_one"
        } else {
            "newMailFrom_other"
        };
        let more = if more {
            self.text(false, "moreSenders", &[])
        } else {
            String::new()
        };
        self.text(
            false,
            key,
            &[
                ("count", &count.to_string()),
                ("senders", senders),
                ("more", &more),
            ],
        )
    }

    pub fn send_result(self, state: crate::OutboxState) -> Option<String> {
        let key = match state {
            crate::OutboxState::Accepted => "sent",
            crate::OutboxState::Failed => "failed",
            crate::OutboxState::Unknown => "unknown",
            _ => return None,
        };
        Some(self.text(false, key, &[]))
    }

    pub fn snooze_due_title(self) -> String {
        self.text(false, "snoozeDueTitle", &[])
    }

    pub fn snooze_due_count(self, count: u32) -> String {
        let key = if self == Self::En && count == 1 {
            "snoozeDueCount_one"
        } else {
            "snoozeDueCount_other"
        };
        self.text(false, key, &[("count", &count.to_string())])
    }

    pub fn snooze_due_single(self, sender: &str, subject: &str) -> String {
        self.text(
            false,
            "snoozeDueSingle",
            &[("sender", sender), ("subject", subject)],
        )
    }

    pub fn reminders_due_title(self) -> String {
        self.text(false, "remindersDueTitle", &[])
    }

    pub fn reminders_due_count(self, count: u32) -> String {
        let key = if self == Self::En && count == 1 {
            "remindersDueCount_one"
        } else {
            "remindersDueCount_other"
        };
        self.text(false, key, &[("count", &count.to_string())])
    }

    pub fn watch_reply_due_title(self) -> String {
        self.text(false, "watchReplyDueTitle", &[])
    }

    pub fn watch_reply_due_single(self, recipient: &str, subject: &str) -> String {
        self.text(
            false,
            "watchReplyDueSingle",
            &[("recipient", recipient), ("subject", subject)],
        )
    }

    pub fn action_snooze_1h(self) -> String {
        self.text(false, "actionSnooze1h", &[])
    }

    pub fn action_dismiss_reminder(self) -> String {
        self.text(false, "actionDismissReminder", &[])
    }

    pub fn action_end_watch(self) -> String {
        self.text(false, "actionEndWatch", &[])
    }

    pub(crate) fn reply_intro(self, date: &str, sender: &str) -> String {
        self.text(true, "replyIntro", &[("date", date), ("sender", sender)])
    }

    pub(crate) fn image_alt(self, alt: &str) -> String {
        self.text(true, "imageAlt", &[("alt", alt)])
    }

    pub(crate) fn forward_header(
        self,
        date: &str,
        sender: &str,
        subject: &str,
        recipients: &str,
    ) -> String {
        self.text(
            true,
            "forwardHeader",
            &[
                ("date", date),
                ("sender", sender),
                ("subject", subject),
                ("recipients", recipients),
            ],
        )
    }
}

fn catalogs(locale: SupportedLocale) -> &'static (Value, Value) {
    static ZH_CN: OnceLock<(Value, Value)> = OnceLock::new();
    static EN: OnceLock<(Value, Value)> = OnceLock::new();
    static ZH_TW: OnceLock<(Value, Value)> = OnceLock::new();
    static JA: OnceLock<(Value, Value)> = OnceLock::new();
    let (cell, notifications, templates) = match locale {
        SupportedLocale::ZhCn => (
            &ZH_CN,
            include_str!("../../locales/zh-CN/notifications.json"),
            include_str!("../../locales/zh-CN/composeTemplates.json"),
        ),
        SupportedLocale::En => (
            &EN,
            include_str!("../../locales/en/notifications.json"),
            include_str!("../../locales/en/composeTemplates.json"),
        ),
        SupportedLocale::ZhTw => (
            &ZH_TW,
            include_str!("../../locales/zh-TW/notifications.json"),
            include_str!("../../locales/zh-TW/composeTemplates.json"),
        ),
        SupportedLocale::Ja => (
            &JA,
            include_str!("../../locales/ja/notifications.json"),
            include_str!("../../locales/ja/composeTemplates.json"),
        ),
    };
    cell.get_or_init(|| {
        (
            serde_json::from_str(notifications).expect("embedded notification resources"),
            serde_json::from_str(templates).expect("embedded compose resources"),
        )
    })
}

/// Process the template once. A sender containing `{{date}}` stays literal.
fn interpolate(template: &str, values: &[(&str, &str)]) -> String {
    let mut result = String::new();
    let mut remaining = template;
    while let Some(start) = remaining.find("{{") {
        result.push_str(&remaining[..start]);
        let token = &remaining[start + 2..];
        let Some(end) = token.find("}}") else {
            result.push_str(&remaining[start..]);
            return result;
        };
        let name = &token[..end];
        if let Some((_, value)) = values.iter().find(|(key, _)| *key == name) {
            result.push_str(value);
        }
        remaining = &token[end + 2..];
    }
    result.push_str(remaining);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_system_language_and_respects_explicit_preference() {
        for tag in [
            "zh",
            "zh-CN",
            " zh-CN ",
            "zh-SG",
            "zh-Hans",
            "zh-Hans-CN",
            "zh-Hans-HK",
            "zh-Hans-TW",
            "zh-Hans-MO",
            "ZH_cn.UTF-8",
        ] {
            assert_eq!(
                SupportedLocale::from_system_tag(Some(tag)),
                SupportedLocale::ZhCn,
                "{tag}"
            );
        }
        for tag in [
            "zh-TW",
            " zh-TW ",
            "zh-HK",
            "zh-MO",
            "zh-Hant",
            "zh-Hant-CN",
            "zh-Hant-TW",
            "zh-Hant-HK",
            "ZH_hk.UTF-8",
            "zh_TW.UTF-8",
        ] {
            assert_eq!(
                SupportedLocale::from_system_tag(Some(tag)),
                SupportedLocale::ZhTw,
                "{tag}"
            );
        }
        for tag in ["ja", "ja-JP", "JA_jp.UTF-8"] {
            assert_eq!(
                SupportedLocale::from_system_tag(Some(tag)),
                SupportedLocale::Ja,
                "{tag}"
            );
        }
        for tag in [None, Some(""), Some("fr-FR"), Some("en-GB"), Some("ko-KR")] {
            assert_eq!(SupportedLocale::from_system_tag(tag), SupportedLocale::En);
        }
        assert_eq!(
            SupportedLocale::resolve("en", SupportedLocale::ZhCn),
            SupportedLocale::En
        );
        assert_eq!(
            SupportedLocale::resolve("zh-TW", SupportedLocale::En),
            SupportedLocale::ZhTw
        );
        assert_eq!(
            SupportedLocale::resolve("ja", SupportedLocale::En),
            SupportedLocale::Ja
        );
    }

    #[test]
    fn text_uses_english_plurals_and_does_not_reinterpret_values() {
        assert_eq!(SupportedLocale::En.new_mail(1), "1 new message");
        assert_eq!(SupportedLocale::En.new_mail(2), "2 new messages");
        assert_eq!(SupportedLocale::ZhCn.new_mail(1), "1 封新邮件");
        assert_eq!(SupportedLocale::ZhTw.new_mail(1), "1 封新郵件");
        assert_eq!(SupportedLocale::Ja.new_mail(1), "新着メッセージ 1 件");
        assert_eq!(
            SupportedLocale::En.reply_intro("2026-10-25 14:00", "{{date}}"),
            "\nOn 2026-10-25 14:00, {{date}} wrote:"
        );
        for locale in SupportedLocale::ALL {
            assert!(!locale.new_mail_from(2, "A、B", false).contains("{{"));
            assert!(
                !locale
                    .forward_header("date", "sender", "subject", "recipients")
                    .contains("{{")
            );
        }
    }
}
