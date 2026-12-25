//! Template variables (sending.md section 17.11).
//!
//! In a template, and in a draft while a value is still unknown, a variable is
//! `<span data-mailx-var="key" data-fallback="…">label</span>`. The label is
//! only for display; the key decides the value. Applying a template replaces
//! every variable whose value is known with plain text wrapped in
//! `<span data-mailx-filled>` (a short highlight the composer removes again);
//! recipient variables in a draft without recipients stay as they are until a
//! recipient is added. Nothing of this reaches a sent message: the outgoing
//! HTML and text write a pending variable as its fallback, or drop it.
use chrono::{DateTime, FixedOffset, Local};
use ego_tree::NodeRef;
use scraper::{ElementRef, Html, Node};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::mail::MailAddress;

/// Characters a fallback may have.
pub(crate) const MAX_FALLBACK_CHARS: usize = 100;
/// Beyond this many recipients, a recipient variable uses its fallback.
const MAX_JOINED_RECIPIENTS: usize = 3;

/// A variable a template can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum TemplateVariable {
    RecipientName,
    RecipientEmail,
    MyName,
    MyEmail,
    Today,
    OriginalSender,
    OriginalSubject,
    OriginalDate,
}

impl TemplateVariable {
    pub const ALL: [Self; 8] = [
        Self::RecipientName,
        Self::RecipientEmail,
        Self::MyName,
        Self::MyEmail,
        Self::Today,
        Self::OriginalSender,
        Self::OriginalSubject,
        Self::OriginalDate,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::RecipientName => "recipientName",
            Self::RecipientEmail => "recipientEmail",
            Self::MyName => "myName",
            Self::MyEmail => "myEmail",
            Self::Today => "today",
            Self::OriginalSender => "originalSender",
            Self::OriginalSubject => "originalSubject",
            Self::OriginalDate => "originalDate",
        }
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|variable| variable.key() == key)
    }

    /// Whether a subject may use it: subjects are plain text, so only values
    /// that are known when a new message starts.
    pub(crate) fn allowed_in_subject(self) -> bool {
        matches!(self, Self::MyName | Self::MyEmail | Self::Today)
    }

    /// Whether the value follows the recipients or the sender, so a draft
    /// fills it again when they change. The rest (today, the original
    /// message) are fixed once set.
    pub(crate) fn refreshes(self) -> bool {
        matches!(
            self,
            Self::RecipientName | Self::RecipientEmail | Self::MyName | Self::MyEmail
        )
    }
}

/// A fallback as stored: one line, trimmed, at most `MAX_FALLBACK_CHARS`.
pub(crate) fn clean_fallback(value: &str) -> Option<String> {
    let cleaned: String = value
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_FALLBACK_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

/// What the variables of one draft stand for right now.
pub(crate) struct VariableValues {
    pub to: Vec<MailAddress>,
    pub my_name: String,
    pub my_email: String,
    pub today: String,
    /// The message a reply or forward answers; `None` for new mail, or when it
    /// is gone.
    pub original: Option<OriginalValues>,
}

pub(crate) struct OriginalValues {
    pub sender: String,
    pub subject: String,
    pub date: String,
}

impl VariableValues {
    pub(crate) fn today_local() -> String {
        Local::now().format("%Y-%m-%d").to_string()
    }

    pub(crate) fn original_date(received_at: &str, offset: FixedOffset) -> String {
        DateTime::parse_from_rfc3339(received_at)
            .map(|date| {
                date.with_timezone(&offset)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    }
}

/// What a variable becomes.
#[derive(Debug, PartialEq, Eq)]
enum Resolution {
    Text(String),
    /// Unknown for now (no recipient yet): the variable stays in the draft.
    Pending,
}

fn display_name(address: &MailAddress) -> String {
    match address
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(name) => name.to_owned(),
        None => address
            .address
            .split('@')
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// `、` between names written in Chinese, Japanese or Korean, `, ` otherwise.
fn join(parts: &[String]) -> String {
    let cjk = parts.iter().all(|part| {
        part.chars().any(|c| {
            matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xac00..=0xd7af)
        })
    });
    parts.join(if cjk { "、" } else { ", " })
}

fn resolve(
    variable: TemplateVariable,
    fallback: Option<&str>,
    values: &VariableValues,
) -> Resolution {
    let fallback_or_empty = || Resolution::Text(fallback.unwrap_or_default().to_owned());
    let recipients = |each: &dyn Fn(&MailAddress) -> String| {
        if values.to.is_empty() {
            return Resolution::Pending;
        }
        if values.to.len() > MAX_JOINED_RECIPIENTS
            && let Some(fallback) = fallback
        {
            return Resolution::Text(fallback.to_owned());
        }
        Resolution::Text(join(&values.to.iter().map(each).collect::<Vec<_>>()))
    };
    match variable {
        TemplateVariable::RecipientName => recipients(&display_name),
        TemplateVariable::RecipientEmail => recipients(&|a| a.address.clone()),
        TemplateVariable::MyName => Resolution::Text(values.my_name.clone()),
        TemplateVariable::MyEmail => Resolution::Text(values.my_email.clone()),
        TemplateVariable::Today => Resolution::Text(values.today.clone()),
        TemplateVariable::OriginalSender => match &values.original {
            Some(original) if !original.sender.is_empty() => {
                Resolution::Text(original.sender.clone())
            }
            _ => fallback_or_empty(),
        },
        TemplateVariable::OriginalSubject => match &values.original {
            Some(original) if !original.subject.trim().is_empty() => {
                Resolution::Text(original.subject.clone())
            }
            _ => fallback_or_empty(),
        },
        TemplateVariable::OriginalDate => match &values.original {
            Some(original) if !original.date.is_empty() => Resolution::Text(original.date.clone()),
            _ => fallback_or_empty(),
        },
    }
}

/// A variable span's key and fallback, when `element` is one.
pub(crate) fn variable_of(element: ElementRef<'_>) -> Option<(TemplateVariable, Option<String>)> {
    if element.value().name() != "span" {
        return None;
    }
    let variable = TemplateVariable::parse(element.value().attr("data-mailx-var")?)?;
    let fallback = element
        .value()
        .attr("data-fallback")
        .and_then(clean_fallback);
    Some((variable, fallback))
}

pub(crate) fn is_filled_span(element: ElementRef<'_>) -> bool {
    element.value().name() == "span" && element.value().attr("data-mailx-filled").is_some()
}

/// A variable span whose value the app filled in:
/// `<span data-mailx-var="key" data-mailx-value="…">value</span>`. Its text is
/// the recorded value. An edit makes the two differ, and normalization then
/// turns the span back into ordinary text.
pub(crate) fn filled_value_of(element: ElementRef<'_>) -> Option<(TemplateVariable, String)> {
    if element.value().name() != "span" {
        return None;
    }
    let variable = TemplateVariable::parse(element.value().attr("data-mailx-var")?)?;
    let value = element.value().attr("data-mailx-value")?.to_owned();
    Some((variable, value))
}

/// Whether `element` is a variable span the app still owns: a chip waiting for
/// its value, or a filled value whose text is unchanged.
pub(crate) fn app_variable(element: ElementRef<'_>) -> bool {
    match variable_of(element) {
        Some(_) => match filled_value_of(element) {
            Some((_, value)) => element.text().collect::<String>() == value,
            None => true,
        },
        None => false,
    }
}

/// The variables `html` uses, each once, in order.
pub(crate) fn variables_in(html: &str) -> Vec<TemplateVariable> {
    let mut found = Vec::new();
    if !html.contains("data-mailx-var") {
        return found;
    }
    for node in Html::parse_fragment(html).tree.nodes() {
        if let Some((variable, _)) = ElementRef::wrap(node).and_then(variable_of)
            && !found.contains(&variable)
        {
            found.push(variable);
        }
    }
    found
}

/// Applies variables to normalized draft or template HTML. A variable whose
/// value is known becomes `<span data-mailx-var="key" data-mailx-value="…">`;
/// one still unknown stays a chip. A value that follows the recipient or the
/// sender is filled again with the new value, and goes back to a chip when it
/// has none (the recipients were cleared). Other values keep what they were
/// given. The caller normalizes the result again.
pub(crate) fn fill(html: &str, values: &VariableValues) -> String {
    transform(html, Mode::Fill(values))
}

/// Turns the values a draft carries back into variables, for "save as
/// template": applying that template asks for them again.
pub(crate) fn to_template(html: &str) -> String {
    if !html.contains("data-mailx-value") {
        return html.to_owned();
    }
    transform(html, Mode::Template)
}

enum Mode<'a> {
    Fill(&'a VariableValues),
    Template,
}

fn transform(html: &str, mode: Mode<'_>) -> String {
    if !html.contains("data-mailx-var") {
        return html.to_owned();
    }
    let document = Html::parse_fragment(html);
    let mut out = String::with_capacity(html.len());
    let root = document.tree.root();
    for child in root.children() {
        // `parse_fragment` wraps the fragment in an implicit `<html>`.
        match ElementRef::wrap(child) {
            Some(element) if element.value().name() == "html" => {
                for inner in child.children() {
                    write(inner, &mode, &mut out);
                }
            }
            _ => write(child, &mode, &mut out),
        }
    }
    out
}

const VOID: &[&str] = &["br", "img"];

fn write(node: NodeRef<'_, Node>, mode: &Mode<'_>, out: &mut String) {
    match node.value() {
        Node::Text(text) => escape(&text.text, out),
        Node::Element(_) => {
            let Some(element) = ElementRef::wrap(node) else {
                return;
            };
            match variable_of(element) {
                Some((variable, fallback)) => {
                    write_variable(element, node, variable, fallback, mode, out)
                }
                None => write_element(element, node, mode, out),
            }
        }
        _ => {}
    }
}

fn write_element(
    element: ElementRef<'_>,
    node: NodeRef<'_, Node>,
    mode: &Mode<'_>,
    out: &mut String,
) {
    let name = element.value().name();
    out.push('<');
    out.push_str(name);
    for (attribute, value) in element.value().attrs() {
        out.push(' ');
        out.push_str(attribute);
        out.push_str("=\"");
        escape(value, out);
        out.push('"');
    }
    out.push('>');
    if VOID.contains(&name) {
        return;
    }
    for child in node.children() {
        write(child, mode, out);
    }
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

const VARIABLE_STYLE_ATTRS: &[&str] = &["data-color", "data-font", "data-size"];

fn variable_style_attrs<'a>(element: ElementRef<'a>) -> Vec<(&'static str, &'a str)> {
    VARIABLE_STYLE_ATTRS
        .iter()
        .filter_map(|&attr| {
            element
                .value()
                .attr(attr)
                .filter(|v| !v.is_empty())
                .map(|val| (attr, val))
        })
        .collect()
}

fn write_variable(
    element: ElementRef<'_>,
    node: NodeRef<'_, Node>,
    variable: TemplateVariable,
    fallback: Option<String>,
    mode: &Mode<'_>,
    out: &mut String,
) {
    let recorded = element.value().attr("data-mailx-value");
    let style_attrs = variable_style_attrs(element);
    let Mode::Fill(values) = mode else {
        // A template asks for its values again when it is applied.
        match recorded {
            Some(_) => emit_pending(variable, fallback.as_deref(), &style_attrs, out),
            None => write_element(element, node, mode, out),
        }
        return;
    };
    // A value that follows nothing keeps what it was given, formatting and all.
    if recorded.is_some() && !variable.refreshes() {
        write_element(element, node, mode, out);
        return;
    }
    match resolve(variable, fallback.as_deref(), values) {
        Resolution::Pending => {
            if recorded.is_some() {
                // The recipients are gone: the value waits again.
                emit_pending(variable, fallback.as_deref(), &style_attrs, out);
            } else {
                write_element(element, node, mode, out);
            }
        }
        Resolution::Text(text) if text.is_empty() => {}
        Resolution::Text(text) => {
            if recorded == Some(text.as_str()) {
                write_element(element, node, mode, out);
            } else {
                emit_filled(variable, fallback.as_deref(), &style_attrs, &text, out);
            }
        }
    }
}

fn emit_style_attrs(style_attrs: &[(&str, &str)], out: &mut String) {
    for &(attr, val) in style_attrs {
        out.push(' ');
        out.push_str(attr);
        out.push_str("=\"");
        escape(val, out);
        out.push('"');
    }
}

fn emit_filled(
    variable: TemplateVariable,
    fallback: Option<&str>,
    style_attrs: &[(&str, &str)],
    text: &str,
    out: &mut String,
) {
    out.push_str("<span data-mailx-var=\"");
    out.push_str(variable.key());
    out.push_str("\" data-mailx-value=\"");
    escape(text, out);
    out.push('"');
    emit_fallback(fallback, out);
    emit_style_attrs(style_attrs, out);
    out.push('>');
    escape(text, out);
    out.push_str("</span>");
}

fn emit_pending(
    variable: TemplateVariable,
    fallback: Option<&str>,
    style_attrs: &[(&str, &str)],
    out: &mut String,
) {
    out.push_str("<span data-mailx-var=\"");
    out.push_str(variable.key());
    out.push('"');
    emit_fallback(fallback, out);
    emit_style_attrs(style_attrs, out);
    out.push_str("></span>");
}

fn emit_fallback(fallback: Option<&str>, out: &mut String) {
    if let Some(fallback) = fallback {
        out.push_str(" data-fallback=\"");
        escape(fallback, out);
        out.push('"');
    }
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            _ => out.push(c),
        }
    }
}

/// Replaces `{{key}}` in a template subject. Only subject variables count;
/// anything else stays as typed.
pub(crate) fn fill_subject(subject: &str, values: &VariableValues) -> String {
    let mut out = String::with_capacity(subject.len());
    let mut rest = subject;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}").and_then(|end| {
            TemplateVariable::parse(after[..end].trim())
                .filter(|variable| variable.allowed_in_subject())
                .map(|variable| (variable, end))
        }) {
            Some((variable, end)) => {
                if let Resolution::Text(text) = resolve(variable, None, values) {
                    out.push_str(&text);
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str("{{");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The subject variables a template subject uses.
pub(crate) fn subject_variables(subject: &str) -> Vec<TemplateVariable> {
    let mut found = Vec::new();
    let mut rest = subject;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        if let Some(variable) = TemplateVariable::parse(after[..end].trim())
            && variable.allowed_in_subject()
            && !found.contains(&variable)
        {
            found.push(variable);
        }
        rest = &after[end + 2..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who(name: Option<&str>, address: &str) -> MailAddress {
        MailAddress {
            name: name.map(str::to_owned),
            address: address.to_owned(),
        }
    }

    fn values(to: Vec<MailAddress>) -> VariableValues {
        VariableValues {
            to,
            my_name: "Lin".into(),
            my_email: "lin@example.com".into(),
            today: "2026-12-02".into(),
            original: None,
        }
    }

    fn var(key: &str, fallback: &str) -> String {
        format!("<span data-mailx-var=\"{key}\" data-fallback=\"{fallback}\">x</span>")
    }

    #[test]
    fn recipients_join_up_to_three_then_use_the_fallback() {
        let html = format!("<p>{}</p>", var("recipientName", "各位"));
        let pending = fill(&html, &values(vec![]));
        assert!(
            pending.contains("data-mailx-var=\"recipientName\"") && !pending.contains("filled"),
            "{pending}"
        );
        let one = fill(&html, &values(vec![who(Some("张三"), "z@x.cn")]));
        assert_eq!(
            one,
            "<p><span data-mailx-var=\"recipientName\" data-mailx-value=\"张三\" data-fallback=\"各位\">张三</span></p>"
        );
        let three = fill(
            &html,
            &values(vec![
                who(Some("张三"), "z@x.cn"),
                who(None, "li@x.cn"),
                who(Some("王五"), "w@x.cn"),
            ]),
        );
        assert!(three.contains("张三, li, 王五"), "{three}");
        let cjk = fill(
            &html,
            &values(vec![
                who(Some("张三"), "z@x.cn"),
                who(Some("王五"), "w@x.cn"),
            ]),
        );
        assert!(cjk.contains("张三、王五"), "{cjk}");
        let many = fill(
            &html,
            &values((0..4).map(|i| who(None, &format!("u{i}@x.cn"))).collect()),
        );
        assert!(many.contains(">各位<"), "{many}");
    }

    #[test]
    fn unknown_originals_use_the_fallback_and_values_are_escaped() {
        let html = format!(
            "<p>{}{}</p>",
            var("originalSubject", "那封邮件"),
            var("originalDate", "")
        );
        let mut v = values(vec![]);
        assert_eq!(
            fill(&html, &v),
            "<p><span data-mailx-var=\"originalSubject\" data-mailx-value=\"那封邮件\" data-fallback=\"那封邮件\">那封邮件</span></p>"
        );
        v.original = Some(OriginalValues {
            sender: "Bo".into(),
            subject: "<b>Plans</b>".into(),
            date: "2026-12-01 09:00".into(),
        });
        let filled = fill(&html, &v);
        assert!(filled.contains("&lt;b&gt;Plans&lt;/b&gt;"), "{filled}");
        assert!(filled.contains("2026-12-01 09:00"));
    }

    #[test]
    fn subjects_fill_only_subject_variables() {
        let v = values(vec![]);
        assert_eq!(
            fill_subject("{{today}} 周报 - {{myName}}", &v),
            "2026-12-02 周报 - Lin"
        );
        assert_eq!(
            fill_subject("{{recipientName}} {{nope}} {{", &v),
            "{{recipientName}} {{nope}} {{"
        );
        assert_eq!(
            subject_variables("{{today}}{{recipientName}}{{today}}"),
            vec![TemplateVariable::Today]
        );
    }

    #[test]
    fn fallbacks_are_one_short_line() {
        assert_eq!(clean_fallback("  hi\n there "), Some("hi there".into()));
        assert_eq!(clean_fallback("   "), None);
        assert_eq!(
            clean_fallback(&"x".repeat(300)).unwrap().chars().count(),
            MAX_FALLBACK_CHARS
        );
    }

    #[test]
    fn variable_fill_and_reset_preserve_inline_style_attributes() {
        let html = r#"<p><span data-mailx-var="recipientName" data-fallback="各位" data-color="red" data-font="serif" data-size="18">收件人姓名</span></p>"#;
        let filled = fill(html, &values(vec![who(Some("张三"), "z@x.cn")]));
        assert_eq!(
            filled,
            r#"<p><span data-mailx-var="recipientName" data-mailx-value="张三" data-fallback="各位" data-color="red" data-font="serif" data-size="18">张三</span></p>"#
        );
        let reset = fill(&filled, &values(vec![]));
        assert_eq!(
            reset,
            r#"<p><span data-mailx-var="recipientName" data-fallback="各位" data-color="red" data-font="serif" data-size="18"></span></p>"#
        );
        let back_to_template = to_template(&filled);
        assert_eq!(back_to_template, reset);
    }
}
