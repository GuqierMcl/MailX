//! Endpoint-scoped provider compatibility implementations.

pub(crate) mod gmail;
pub(crate) mod microsoft;
pub(crate) mod oauth;
mod qq;

use crate::error::AppError;
use crate::mail::compatibility::{ProviderCompatibility, StandardCompatibility};

static STANDARD: StandardCompatibility = StandardCompatibility;
static QQ: qq::QqCompatibility = qq::QqCompatibility;
static GMAIL: gmail::GmailCompatibility = gmail::GmailCompatibility;

/// Where a provider documents third-party / app-password sign-in, when the
/// project keeps a known page. Shared by every host so the same button opens
/// the same page in the desktop and the web workbench.
pub fn help_url(provider_id: &str) -> Result<&'static str, AppError> {
    match provider_id {
        "qq" => Ok("https://help.mail.qq.com/detail/0/1087"),
        "linuxdo" => Ok("https://webmail.linux.do/"),
        "139" => Ok("https://help.mail.10086.cn/statichtml/22/Content/1234606.html"),
        "189" => Ok("https://help.189.cn/client/client.html"),
        "icloud" => Ok("https://support.apple.com/en-us/102654"),
        "gmail" => Ok("https://support.google.com/accounts/answer/185833"),
        "sina" => Ok("https://help.sina.com.cn/comquestiondetail/view/1566/"),
        "feishu" => Ok("https://www.feishu.cn/hc/zh-CN/articles/902478147400"),
        "lark" => Ok(
            "https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client",
        ),
        "netease163" | "netease126" | "neteaseYeah" => Ok(
            "https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b",
        ),
        "aliyun" | "aliyun-qiye" => Ok("https://help.aliyun.com/zh/document_detail/36576.html"),
        "yahoo" => Ok("https://help.yahoo.com/kb/generate-third-party-passwords-sln15241.html"),
        "yandex" => {
            Ok("https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others")
        }
        _ => Err(AppError::validation("providerId")),
    }
}

/// Manual accounts use the same adaptation as presets when they connect to the
/// same endpoint. Unknown endpoints retain standard RFC header interpretation.
pub(crate) fn for_imap_host(host: &str) -> &'static dyn ProviderCompatibility {
    if host.eq_ignore_ascii_case("imap.qq.com") {
        &QQ
    } else if host.eq_ignore_ascii_case("imap.gmail.com")
        || host.eq_ignore_ascii_case("imap.googlemail.com")
    {
        &GMAIL
    } else {
        &STANDARD
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_requires_the_exact_imap_endpoint() {
        let qq = for_imap_host("imap.qq.com");
        assert_eq!(for_imap_host("IMAP.QQ.COM").policy_key(), qq.policy_key());
        assert!(!qq.uses_overlapping_label_folders());
        assert!(!qq.supports_compound_uid_sets());
        assert!(!for_imap_host("IMAP.QQ.COM").supports_compound_uid_sets());
        for host in ["imap.gmail.com", "IMAP.GMAIL.COM", "imap.googlemail.com"] {
            let gmail = for_imap_host(host);
            assert_eq!(gmail.policy_key(), STANDARD.policy_key(), "{host}");
            assert!(gmail.folder_delete_preserves_messages(), "{host}");
            assert!(gmail.is_protected_namespace_folder("[Gmail]"), "{host}");
            assert!(gmail.uses_overlapping_label_folders(), "{host}");
            assert!(gmail.supports_compound_uid_sets(), "{host}");
        }
        for host in [
            "imap.example.com",
            "imap.qq.com.evil.example",
            "evil-imap.qq.com",
            "imap.gmail.com.evil.example",
            "evil-imap.gmail.com",
            "qq.com",
            "vip.qq.com",
            "imap.qq.com.",
            " imap.qq.com",
            "imap.qq.com:993",
        ] {
            let policy = for_imap_host(host);
            assert_eq!(policy.policy_key(), STANDARD.policy_key(), "{host}");
            assert!(policy.extra_header_fields().is_empty(), "{host}");
            assert!(!policy.folder_delete_preserves_messages(), "{host}");
            assert!(!policy.is_protected_namespace_folder("[Gmail]"), "{host}");
            assert!(!policy.uses_overlapping_label_folders(), "{host}");
            assert!(policy.supports_compound_uid_sets(), "{host}");
        }
    }

    #[test]
    fn unknown_endpoints_ignore_provider_headers() {
        let message = mail_parser::MessageParser::default()
            .parse(b"X-OQ-MSGID: <original@qq.com>\r\n\r\nbody")
            .unwrap();
        assert_eq!(
            for_imap_host("imap.example.com").original_message_id(&message),
            None
        );
    }

    #[test]
    fn policy_key_bump_triggers_resync() {
        // v1 stamps predate In-Reply-To / References; they must not match.
        assert_ne!(for_imap_host("imap.example.com").policy_key(), "default:v1");
        assert_ne!(for_imap_host("imap.qq.com").policy_key(), "qq:v1");
        assert_ne!(
            for_imap_host("imap.qq.com").policy_key(),
            for_imap_host("imap.example.com").policy_key()
        );
    }
}
