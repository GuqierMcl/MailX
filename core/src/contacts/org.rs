//! Corporate / organization domain helpers for grouping contacts and
//! discovering peers within the same company while excluding public webmail providers.

const PUBLIC_EMAIL_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "hotmail.co.uk",
    "hotmail.fr",
    "live.com",
    "live.cn",
    "msn.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "yahoo.com",
    "yahoo.co.jp",
    "yahoo.co.uk",
    "ymail.com",
    "qq.com",
    "vip.qq.com",
    "foxmail.com",
    "163.com",
    "vip.163.com",
    "126.com",
    "yeah.net",
    "188.com",
    "sina.com",
    "sina.cn",
    "sohu.com",
    "139.com",
    "189.cn",
    "wo.cn",
    "aliyun.com",
    "proton.me",
    "protonmail.com",
    "pm.me",
    "tutanota.com",
    "tuta.com",
    "fastmail.com",
    "fastmail.fm",
    "zoho.com",
    "zohomail.com",
    "gmx.com",
    "gmx.net",
    "gmx.de",
    "web.de",
    "yandex.com",
    "yandex.ru",
    "mail.ru",
    "aol.com",
    "naver.com",
    "daum.net",
    "hanmail.net",
    "hey.com",
    "duck.com",
    "example.com",
    "example.org",
    "example.net",
];

/// Returns `true` when `domain` belongs to a public consumer email provider
/// where sharing a domain does not imply belonging to the same organization.
pub fn is_public_email_domain(domain: &str) -> bool {
    let lower = domain.trim().to_ascii_lowercase();
    PUBLIC_EMAIL_DOMAINS.contains(&lower.as_str())
}

/// Extracts a normalized corporate email domain from `address`, returning
/// `None` for invalid addresses or public consumer email providers.
pub fn extract_corporate_domain(address: &str) -> Option<String> {
    let (_, domain) = address.trim().rsplit_once('@')?;
    let lower = domain.trim().to_ascii_lowercase();
    if lower.is_empty() || !lower.contains('.') || is_public_email_domain(&lower) {
        return None;
    }
    Some(lower)
}

/// Normalizes a company display name for case- and whitespace-insensitive matching.
pub fn normalize_company_key(company: &str) -> Option<String> {
    let collapsed = company
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_public_providers_and_keeps_corporate_domains() {
        assert!(is_public_email_domain("gmail.com"));
        assert!(is_public_email_domain("QQ.COM"));
        assert!(is_public_email_domain("163.com"));
        assert!(is_public_email_domain("outlook.com"));
        assert_eq!(extract_corporate_domain("alice@gmail.com"), None);
        assert_eq!(extract_corporate_domain("bob@qq.com"), None);
        assert_eq!(
            extract_corporate_domain("Alice@Acme.IO"),
            Some("acme.io".to_owned())
        );
    }
}
