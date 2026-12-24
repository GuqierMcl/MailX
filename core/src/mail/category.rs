//! Offline mail category classification (`personal`, `notifications`, `newsletters`)
//! and category summary contracts.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Logical inbox triage category assigned offline from mail headers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum MailCategory {
    #[default]
    Personal,
    Notifications,
    Newsletters,
}

impl MailCategory {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Notifications => "notifications",
            Self::Newsletters => "newsletters",
        }
    }

    pub fn from_db_str(value: &str) -> Option<Self> {
        match value {
            "personal" => Some(Self::Personal),
            "notifications" => Some(Self::Notifications),
            "newsletters" => Some(Self::Newsletters),
            _ => None,
        }
    }
}

/// Folded inbox row representing unread/total counts and recent senders of one
/// non-personal category (`notifications` or `newsletters`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CategoryGroup {
    pub category: MailCategory,
    #[ts(type = "number")]
    pub total: u32,
    #[ts(type = "number")]
    pub unread: u32,
    /// Display names (or addresses when unnamed) of up to three most recent distinct senders.
    pub senders: Vec<String>,
}

/// Unread counts of folded inbox categories exposed for lightweight navigation summaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct CategoryUnreadCounts {
    #[ts(type = "number")]
    pub notifications: u32,
    #[ts(type = "number")]
    pub newsletters: u32,
}

/// Scope for archiving all visible inbox mail matching a category in one undoable batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveInboxCategoryRequest {
    pub category: MailCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account_id: Option<String>,
    /// Omit for all accounts. An empty list matches no accounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub account_ids: Option<Vec<String>>,
    /// When true, archive only folded items (excluding main-list passthrough items).
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub focused_only: bool,
}

/// Header inputs used for offline category detection.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ClassificationInput<'a> {
    pub from_address: &'a str,
    pub from_name: Option<&'a str>,
    pub subject: &'a str,
    pub list_unsubscribe: Option<&'a str>,
    pub list_id: Option<&'a str>,
    pub precedence: Option<&'a str>,
    pub auto_submitted: Option<&'a str>,
    pub auto_response_suppress: Option<&'a str>,
    pub in_reply_to_present: bool,
}

const NEWSLETTER_LOCAL_TOKENS: &[&str] = &[
    "newsletter",
    "newsletters",
    "digest",
    "weekly",
    "monthly",
    "marketing",
    "promo",
    "promotions",
    "editorial",
    "bulletin",
    "campaign",
];

const NEWSLETTER_DOMAINS: &[&str] = &[
    "substack.com",
    "beehiiv.com",
    "mail.beehiiv.com",
    "buttondown.email",
    "convertkit.com",
    "ck.page",
    "ghost.io",
];

const NEWSLETTER_SUBJECT_TERMS: &[&str] = &[
    "newsletter",
    "weekly digest",
    "daily digest",
    "周刊",
    "月刊",
    "新闻通讯",
];

/// Sending subdomains that bulk mail infrastructure uses instead of the
/// organization's own mailbox domain (`message.example.com`, `news.example.com`).
/// Only labels in front of the registrable domain are matched, so a mailbox at
/// `news.example` or `message.com` is unaffected.
const NEWSLETTER_SUBDOMAINS: &[&str] = &[
    "bulk",
    "campaign",
    "campaigns",
    "digest",
    "edm",
    "mailing",
    "marketing",
    "news",
    "newsletter",
    "newsletters",
    "promo",
    "promos",
    "promotions",
];

const NOTIFICATION_SUBDOMAINS: &[&str] = &[
    "alert",
    "alerts",
    "automated",
    "bill",
    "bills",
    "billing",
    "bounce",
    "bounces",
    "ebill",
    "epaper",
    "estatement",
    "invoice",
    "invoices",
    "mailer",
    "mailout",
    "message",
    "messages",
    "mta",
    "notice",
    "notices",
    "notification",
    "notifications",
    "notify",
    "receipt",
    "receipts",
    "sender",
    "statement",
    "statements",
];

const NOTIFICATION_LOCAL_TOKENS: &[&str] = &[
    "noreply",
    "donotreply",
    "notification",
    "notifications",
    "notify",
    "alert",
    "alerts",
    "security",
    "billing",
    "receipt",
    "receipts",
    "invoice",
    "invoices",
    "verify",
    "verification",
    "auth",
    "builds",
    "ci",
    "bot",
    "dependabot",
    "status",
    "daemon",
    "automated",
    "system",
    "bounce",
    "bounces",
    "postmaster",
    "mailer-daemon",
];

fn split_address(address: &str) -> (String, String) {
    let trimmed = address.trim().to_ascii_lowercase();
    match trimmed.rsplit_once('@') {
        Some((local, domain)) => (local.to_owned(), domain.to_owned()),
        None => (trimmed, String::new()),
    }
}

fn has_local_token(local: &str, tokens: &[&str]) -> bool {
    if tokens.contains(&local) {
        return true;
    }
    local
        .split(['.', '-', '_', '+'])
        .filter(|part| !part.is_empty())
        .any(|part| tokens.contains(&part))
}

fn has_automated_local_address(local: &str) -> bool {
    local == "no-reply"
        || local == "do-not-reply"
        || local.contains("noreply")
        || local.contains("no-reply")
        || local.contains("donotreply")
        || local.contains("do-not-reply")
        || local == "mailer-daemon"
        || has_local_token(local, NOTIFICATION_LOCAL_TOKENS)
}

fn is_newsletter_domain(domain: &str) -> bool {
    !domain.is_empty()
        && NEWSLETTER_DOMAINS.iter().any(|candidate| {
            domain == *candidate
                || domain
                    .strip_suffix(candidate)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        })
}

/// Second-level labels that make `example.com.cn` rather than `com.cn` the
/// registrable name. A heuristic in place of the public suffix list, in line
/// with the avatar lookup in `app::avatars`: a two-letter ccTLD below one of
/// these keeps three labels (e.g. `.co.uk`, `.com.cn`, `.com.au`).
const COMPOUND_SECOND_LEVELS: &[&str] =
    &["com", "net", "org", "edu", "gov", "ac", "co", "ne", "or"];

/// The labels in front of the registrable (eTLD+1) domain: `message` for
/// `message.example.com` or `message.example.co.uk`, none for a mailbox on the
/// registrable domain itself (`news.com.cn`, `billing.co.uk`).
fn sender_subdomain_labels(domain: &str) -> impl Iterator<Item = &str> {
    let labels: Vec<&str> = domain
        .split('.')
        .filter(|label| !label.is_empty())
        .collect();
    let compound = labels.len() >= 3
        && labels[labels.len() - 1].len() == 2
        && COMPOUND_SECOND_LEVELS.contains(&labels[labels.len() - 2]);
    let keep = if compound { 3 } else { 2 };
    let subdomain_len = labels.len().saturating_sub(keep);
    labels.into_iter().take(subdomain_len)
}

/// A label in front of the registrable domain names a bulk sending host
/// (`message.example.com`, `notify.example.co.uk`) rather than a mailbox.
fn has_bulk_sender_subdomain(domain: &str, tokens: &[&str]) -> bool {
    sender_subdomain_labels(domain).any(|label| {
        // `e-bill` and `ebill` name the same kind of sending host.
        tokens.contains(&label)
            || (label.contains('-') && tokens.contains(&label.replace('-', "").as_str()))
    })
}

fn non_empty_header(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn is_auto_submitted_notification(value: Option<&str>) -> bool {
    let Some(raw) = non_empty_header(value) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    let token = lower.split([';', ' ']).next().unwrap_or("").trim();
    !token.is_empty() && token != "no"
}

fn is_auto_response_suppress_notification(value: Option<&str>, in_reply_to_present: bool) -> bool {
    if in_reply_to_present {
        return false;
    }
    let Some(raw) = non_empty_header(value) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower != "none" && lower.split(',').any(|part| part.trim() == "all")
}

fn has_bulk_precedence(value: Option<&str>) -> bool {
    let Some(raw) = non_empty_header(value) else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| matches!(token, "bulk" | "list" | "junk"))
}

/// Classifies a message offline from its metadata headers and verification-code subject signal.
///
/// Returns `(detected_category, is_code_candidate)`.
pub(crate) fn classify_message(input: ClassificationInput<'_>) -> (MailCategory, bool) {
    let (local, domain) = split_address(input.from_address);
    let subject_lower = input.subject.to_ascii_lowercase();
    let from_name_lower = input
        .from_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_ascii_lowercase);

    let has_newsletter_subject = NEWSLETTER_SUBJECT_TERMS
        .iter()
        .any(|term| subject_lower.contains(term) || input.subject.contains(term));
    // A reply from a bulk sending subdomain is a person answering, not a new
    // broadcast: the subdomain alone does not file it into a folded category.
    let bulk_newsletter_subdomain =
        !input.in_reply_to_present && has_bulk_sender_subdomain(&domain, NEWSLETTER_SUBDOMAINS);
    let bulk_notification_subdomain =
        !input.in_reply_to_present && has_bulk_sender_subdomain(&domain, NOTIFICATION_SUBDOMAINS);

    // Explicit verification-code phrases ("verification code", "login code", "otp", "验证码", ...)
    // always classify as Notifications with the short-window main-list passthrough flag, unless
    // the subject is explicitly a newsletter digest/issue discussing those topics.
    if !has_newsletter_subject
        && crate::mail::verification_code::has_explicit_code_keyword(input.subject)
    {
        return (MailCategory::Notifications, true);
    }

    let has_explicit_newsletter_signal = has_local_token(&local, NEWSLETTER_LOCAL_TOKENS)
        || local.contains("newsletter")
        || is_newsletter_domain(&domain)
        || bulk_newsletter_subdomain
        || has_newsletter_subject
        || from_name_lower
            .as_deref()
            .is_some_and(|name| name.contains("newsletter") || name.contains("digest"));

    // Evaluate automated / transactional notification signals before generic List-Unsubscribe /
    // List-Id headers so services like `notifications@github.com` or `noreply@linear.app`
    // stay in Notifications instead of being misfiled as Newsletters.
    if !has_explicit_newsletter_signal
        && (has_automated_local_address(&local)
            || is_auto_submitted_notification(input.auto_submitted)
            || is_auto_response_suppress_notification(
                input.auto_response_suppress,
                input.in_reply_to_present,
            )
            || bulk_notification_subdomain)
    {
        let is_code_candidate = crate::mail::verification_code::is_candidate_subject(input.subject);
        return (MailCategory::Notifications, is_code_candidate);
    }

    if has_explicit_newsletter_signal
        || non_empty_header(input.list_unsubscribe).is_some()
        || non_empty_header(input.list_id).is_some()
        || has_bulk_precedence(input.precedence)
    {
        return (MailCategory::Newsletters, false);
    }

    (MailCategory::Personal, false)
}

/// Best-effort fallback category for a sender address when no cached message row exists yet.
pub(crate) fn classify_sender_hint(address: &str) -> MailCategory {
    let (category, _) = classify_message(ClassificationInput {
        from_address: address,
        ..Default::default()
    });
    category
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_codes_classify_as_notifications_with_candidate_flag() {
        for (from, subject) in [
            ("auth@service.example", "Your verification code is 492817"),
            ("noreply@substack.com", "Login code: 839201"),
            ("security@bank.example", "您的登录验证码为 618204"),
        ] {
            let (category, is_code) = classify_message(ClassificationInput {
                from_address: from,
                subject,
                ..Default::default()
            });
            assert_eq!(category, MailCategory::Notifications, "{subject}");
            assert!(is_code, "{subject}");
        }
    }

    #[test]
    fn transactional_and_service_notifications_beat_list_headers() {
        let (github, code_github) = classify_message(ClassificationInput {
            from_address: "notifications@github.com",
            from_name: Some("GitHub"),
            subject: "[MailX] Fix inbox layout (#420)",
            list_id: Some("GuqierMcl/MailX <MailX.GuqierMcl.github.com>"),
            list_unsubscribe: Some("<https://github.com/notifications/unsubscribe/...>"),
            ..Default::default()
        });
        assert_eq!(github, MailCategory::Notifications);
        assert!(!code_github);

        for (from, auto_submitted, suppress) in [
            ("no-reply@linear.app", None, None),
            ("billing@vercel.com", None, None),
            ("receipts+123@stripe.com", None, None),
            ("team@acme.example", Some("auto-generated"), None),
            ("alerts@acme.example", None, Some("All")),
        ] {
            let (cat, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Account update",
                auto_submitted,
                auto_response_suppress: suppress,
                ..Default::default()
            });
            assert_eq!(cat, MailCategory::Notifications, "{from}");
        }
    }

    #[test]
    fn bulk_sending_subdomains_classify_without_any_header_signal() {
        // A dedicated bulk/notification sending host is an automated sender even
        // when the local part, subject and headers carry no other signal.
        for (from, expected) in [
            ("contact@message.example.com", MailCategory::Notifications),
            ("service@notify.example.com", MailCategory::Notifications),
            ("alerts@alerts.example.co.uk", MailCategory::Notifications),
            ("hello@mailer.example.com", MailCategory::Notifications),
            ("post@bounce.example.com", MailCategory::Notifications),
            ("service@ebill.example.com.cn", MailCategory::Notifications),
            ("service@e-bill.example.com", MailCategory::Notifications),
            ("billing@statement.example.com", MailCategory::Notifications),
            ("notice@bill.example.com", MailCategory::Notifications),
            ("editor@news.example.com", MailCategory::Newsletters),
            ("editor@marketing.example.com", MailCategory::Newsletters),
            ("editor@edm.example.com", MailCategory::Newsletters),
            ("noreply@news.example.com", MailCategory::Newsletters),
        ] {
            let (category, is_code) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                ..Default::default()
            });
            assert_eq!(category, expected, "{from}");
            assert!(!is_code, "{from}");
        }

        // The mailbox domain itself, a label that only ends with a token and a
        // plain mailbox domain all stay Personal.
        for from in [
            "alice@example.com",
            "alice@news.example",
            "alice@message.com",
            "partner@submessages.example.com",
            "alice@ebill.example",
            // A high-ambiguity business subdomain is not a bulk sender.
            "alice@auto.company.com",
            // Multi-part public suffixes: the registrable domain itself is not a
            // subdomain, and employee subdomains of such a domain are not bulk
            // sending hosts either.
            "alice@news.com.cn",
            "hr@auto.com.cn",
            "sales@billing.co.uk",
            "contact@alerts.com.cn",
            "alice@hr.auto.com.cn",
            "bob@eng.news.com.au",
            "service@news.com.au",
        ] {
            let (category, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                ..Default::default()
            });
            assert_eq!(category, MailCategory::Personal, "{from}");
        }
    }

    #[test]
    fn bulk_subdomains_keep_notifications_out_of_newsletters_and_honour_replies() {
        // `news.com.cn` / `news.com.au` are registrable domains, not a `news`
        // subdomain: these stay Notifications with their code candidate intact.
        for from in ["security@news.com.au", "alerts@news.com.cn"] {
            let (category, is_code) = classify_message(ClassificationInput {
                from_address: from,
                subject: "请登录",
                ..Default::default()
            });
            assert_eq!(category, MailCategory::Notifications, "{from}");
            assert!(is_code, "{from}");
        }

        // `promos` is part of the newsletter vocabulary.
        let (category, _) = classify_message(ClassificationInput {
            from_address: "editor@promos.example.com",
            subject: "",
            ..Default::default()
        });
        assert_eq!(category, MailCategory::Newsletters);

        // A reply from a bulk sending subdomain is a person answering, not a
        // new broadcast: the subdomain alone no longer folds it away.
        for from in ["contact@message.example.com", "editor@news.example.com"] {
            let (reply, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                in_reply_to_present: true,
                ..Default::default()
            });
            assert_eq!(reply, MailCategory::Personal, "{from}");
            let (fresh, _) = classify_message(ClassificationInput {
                from_address: from,
                subject: "Monthly statement notice",
                ..Default::default()
            });
            assert_ne!(fresh, MailCategory::Personal, "{from}");
        }
    }

    #[test]
    fn explicit_and_mailing_list_newsletters_classify_as_newsletters() {
        for input in [
            ClassificationInput {
                from_address: "newsletter@pragmatic.example",
                subject: "Issue #84",
                ..Default::default()
            },
            ClassificationInput {
                from_address: "writer@news.substack.com",
                subject: "Rust Async Patterns",
                list_unsubscribe: Some("<https://substack.com/unsubscribe>"),
                ..Default::default()
            },
            ClassificationInput {
                from_address: "alice@custom.example",
                subject: "Monthly Notes",
                list_unsubscribe: Some("<mailto:unsubscribe@custom.example>"),
                ..Default::default()
            },
            ClassificationInput {
                from_address: "editor@tech.example",
                subject: "前端架构周刊第 42 期",
                precedence: Some("bulk"),
                ..Default::default()
            },
        ] {
            let (cat, is_code) = classify_message(input);
            assert_eq!(cat, MailCategory::Newsletters, "{}", input.from_address);
            assert!(!is_code);
        }
    }

    #[test]
    fn human_mail_and_outlook_non_suppressed_replies_stay_personal() {
        let (plain, _) = classify_message(ClassificationInput {
            from_address: "alice@studio.example",
            from_name: Some("Alice"),
            subject: "Re: Coffee tomorrow?",
            auto_submitted: Some("no"),
            ..Default::default()
        });
        assert_eq!(plain, MailCategory::Personal);

        let (outlook_reply, _) = classify_message(ClassificationInput {
            from_address: "bob@corp.example",
            subject: "Re: Quarterly review",
            auto_response_suppress: Some("DR, OOF, AutoReply"),
            in_reply_to_present: true,
            ..Default::default()
        });
        assert_eq!(outlook_reply, MailCategory::Personal);

        // Plain human mail mentioning bare "verify" or "登录" stays Personal (not Notifications).
        for subject in ["Can you verify the Q3 numbers?", "登录页改版方案"] {
            let (cat, is_code) = classify_message(ClassificationInput {
                from_address: "alice@company.com",
                from_name: Some("Alice"),
                subject,
                ..Default::default()
            });
            assert_eq!(cat, MailCategory::Personal, "{subject}");
            assert!(!is_code, "{subject}");
        }

        // Newsletters mentioning login/OTP stay Newsletters.
        for subject in ["Weekly Digest: Passkey Login", "Weekly Digest: OTP Guide"] {
            let (cat, is_code) = classify_message(ClassificationInput {
                from_address: "writer@substack.com",
                subject,
                ..Default::default()
            });
            assert_eq!(cat, MailCategory::Newsletters, "{subject}");
            assert!(!is_code, "{subject}");
        }

        // Automated login-verification mail still classifies as Notifications + code candidate.
        let (auto_code_cat, auto_is_code) = classify_message(ClassificationInput {
            from_address: "noreply@github.com",
            subject: "Please verify your sign-in",
            ..Default::default()
        });
        assert_eq!(auto_code_cat, MailCategory::Notifications);
        assert!(auto_is_code);
    }
}
