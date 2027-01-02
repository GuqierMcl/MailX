//! Shared print / PDF-export document preparation and HTML assembly used by
//! host-isolated print endpoints (`desktop` and `server`).
//!
//! Security and rendering invariants:
//! - Always renders a single flat light-paper HTML document (no nested iframes,
//!   never injects `DARK_BODY_CSS` / `filter: invert(1)` so exported PDFs keep
//!   selectable vector text and clean ink-friendly contrast).
//! - Escapes every metadata header, attachment filename, and attribute value.
//! - Uses a single static host script whose SHA-256 CSP hash is constant;
//!   dynamic URLs and flags travel solely via escaped `data-*` attributes on the
//!   root element.
//! - OpenPGP decrypted plaintext stays strictly in memory (never written to
//!   disk) and never fetches remote images or applies translation.

use std::sync::OnceLock;

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

use crate::mail::{
    BodySource, BodyState, EmailDetail, LOCAL_SENT_PREFIX, MailAddress,
    render::{self, ResourceBinding},
};
use crate::openpgp::{OpenPgpDecryptedMessage, OpenPgpMessageResult, OpenPgpSignatureStatus};
use crate::settings::{
    AppearanceSettings, RemoteImagePolicy, TranslationComparisonLayout, TranslationComparisonStyle,
    mail_body_css,
};
use crate::{AppError, ErrorCode, MailxCore, SupportedLocale, translate};

/// Maximum number of messages accepted in a single print job.
pub const MAX_PRINT_MESSAGES: usize = 50;

/// One message entry requested for printing, capturing the reader's visible
/// presentation state ("what you see is what you print") while enforcing all
/// security/policy checks server-side.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrintEmailItemRequest {
    pub email_id: String,
    #[serde(default)]
    pub load_remote_images: bool,
    #[serde(default)]
    pub translation: Option<String>,
    #[serde(default)]
    pub comparison_layout: Option<TranslationComparisonLayout>,
    #[serde(default)]
    pub comparison_style: Option<TranslationComparisonStyle>,
    #[serde(default)]
    pub openpgp_decrypted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintAttachmentItem {
    pub filename: String,
    pub size: u64,
}

/// Separate translated HTML payload for Stacked bilingual print mode so
/// original and translated fragments bind their own `0..N-1` remote-image slots
/// independently without index collision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackedPrintTranslation {
    pub lang: String,
    pub heading: String,
    pub body_html: String,
}

/// Prepared per-message print content before the host binds its own isolated
/// subresource URLs (`part`, `partindex`, `remote`).
pub struct PreparedPrintSection {
    pub email_id: String,
    pub account_id: String,
    pub subject: String,
    pub translated_subject: Option<String>,
    pub from: MailAddress,
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub reply_to: Vec<MailAddress>,
    pub timestamp_rfc3339: String,
    pub attachments: Vec<PrintAttachmentItem>,
    pub security_badge: Option<String>,
    pub body_html: String,
    pub stacked_translation: Option<StackedPrintTranslation>,
    pub links: Vec<String>,
    pub binding: Option<BodySource>,
    pub openpgp_guard: Option<crate::OpenPgpLiveGuard>,
    pub allow_remote_images: bool,
    pub explicit_remote_images: bool,
    pub lang: Option<String>,
}

/// Host-bound section ready for final HTML assembly.
pub struct BoundPrintSection<'a> {
    pub section: &'a PreparedPrintSection,
    pub bound_body_html: String,
}

/// How the static host script triggers printing and closing in the target host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintTriggerMode {
    DesktopNavigation {
        print_url: String,
        close_url: String,
        auto_close_on_afterprint: bool,
    },
    BrowserWindowPrint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintDocumentOutput {
    pub title: String,
    pub html: String,
    pub script_sha256: &'static str,
}

/// Static host-only print lifecycle script placed in `<head>` before any
/// untrusted message HTML parses. Caches native getters/methods up front to
/// resist DOM clobbering, waits for bound images & fonts (with a 3s timeout),
/// triggers print once, handles toolbar buttons / `Cmd/Ctrl+P` / `Cmd+W` /
/// `Escape`, and blocks accidental in-preview anchor navigation (`click` and
/// `auxclick`) while preserving `<a href>` annotations for exported PDFs.
pub const PRINT_HOST_SCRIPT: &str = "(function(){var doc=document;var win=window;var addEvt=EventTarget.prototype.addEventListener;var prevent=Event.prototype.preventDefault;var closest=Element.prototype.closest;var getAttr=Element.prototype.getAttribute;var qsa=Document.prototype.querySelectorAll;var getById=Document.prototype.getElementById;var docElDesc=Object.getOwnPropertyDescriptor(Document.prototype,'documentElement');var targetDesc=Object.getOwnPropertyDescriptor(Event.prototype,'target');var nodeTypeDesc=Object.getOwnPropertyDescriptor(Node.prototype,'nodeType');var parentElDesc=Object.getOwnPropertyDescriptor(Node.prototype,'parentElement');var keyDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'key');var metaDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'metaKey');var ctrlDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'ctrlKey');var shiftDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'shiftKey');var altDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'altKey');var imgCompDesc=typeof HTMLImageElement!=='undefined'?Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'complete'):null;var loc=win.location;var locAssign=loc&&typeof loc.assign==='function'?loc.assign.bind(loc):null;var winPrint=typeof win.print==='function'?win.print.bind(win):null;var winClose=typeof win.close==='function'?win.close.bind(win):null;var rAF=typeof win.requestAnimationFrame==='function'?win.requestAnimationFrame.bind(win):function(fn){setTimeout(fn,16);};if(!docElDesc||!docElDesc.get||!addEvt||!getAttr)return;var root=docElDesc.get.call(doc);if(!root)return;var mode=getAttr.call(root,'data-print-mode')||'browser';var printUrl=getAttr.call(root,'data-print-url')||'';var closeUrl=getAttr.call(root,'data-close-url')||'';var autoClose=getAttr.call(root,'data-autoclose')==='1';var autoTriggered=false;var closing=false;function triggerPrint(){if(mode==='desktop'){if(printUrl&&locAssign)locAssign(printUrl);}else if(winPrint){winPrint();}}function triggerClose(){if(mode==='desktop'){if(closing)return;closing=true;if(closeUrl&&locAssign)locAssign(closeUrl);}else if(winClose){try{winClose();}catch(_){}}}function onAfterPrint(){if(autoClose)triggerClose();}function waitReadyAndPrint(){if(autoTriggered)return;autoTriggered=true;var done=false;var fire=function(){if(done)return;done=true;rAF(function(){rAF(triggerPrint);});};var timer=setTimeout(fire,3000);var imgs=qsa?qsa.call(doc,'.mailx-print-sheet img[src]'):[];var pending=0;function settle(){if(pending>0){pending--;if(pending===0)finishImages();}}function finishImages(){if(doc.fonts&&doc.fonts.ready&&typeof doc.fonts.ready.then==='function'){var ft=setTimeout(function(){clearTimeout(timer);fire();},1000);doc.fonts.ready.then(function(){clearTimeout(ft);clearTimeout(timer);fire();},function(){clearTimeout(ft);clearTimeout(timer);fire();});}else{clearTimeout(timer);fire();}}for(var i=0;i<imgs.length;i++){var img=imgs[i];var comp=imgCompDesc&&imgCompDesc.get?imgCompDesc.get.call(img):img.complete;if(!comp){pending++;addEvt.call(img,'load',settle,{once:true});addEvt.call(img,'error',settle,{once:true});}}if(pending===0)finishImages();}function blockSheetLink(ev){try{var t=targetDesc&&targetDesc.get?targetDesc.get.call(ev):null;var el=t?(nodeTypeDesc&&nodeTypeDesc.get&&nodeTypeDesc.get.call(t)===1?t:(parentElDesc&&parentElDesc.get?parentElDesc.get.call(t):null)):null;if(el&&closest&&closest.call(el,'.mailx-print-sheet a[href]')&&prevent)prevent.call(ev);}catch(_){}}function bindUi(){var printBtn=getById?getById.call(doc,'mailx-print-btn'):null;if(printBtn)addEvt.call(printBtn,'click',function(ev){if(prevent)prevent.call(ev);triggerPrint();});var closeBtn=getById?getById.call(doc,'mailx-print-close'):null;if(closeBtn)addEvt.call(closeBtn,'click',function(ev){if(prevent)prevent.call(ev);triggerClose();});addEvt.call(doc,'click',blockSheetLink,true);addEvt.call(doc,'auxclick',blockSheetLink,true);addEvt.call(doc,'keydown',function(ev){try{var k=keyDesc&&keyDesc.get?keyDesc.get.call(ev):'';var meta=Boolean(metaDesc&&metaDesc.get&&metaDesc.get.call(ev));var ctrl=Boolean(ctrlDesc&&ctrlDesc.get&&ctrlDesc.get.call(ev));var shift=Boolean(shiftDesc&&shiftDesc.get&&shiftDesc.get.call(ev));var alt=Boolean(altDesc&&altDesc.get&&altDesc.get.call(ev));if((meta||ctrl)&&!alt&&!shift&&(k==='p'||k==='P')){if(prevent)prevent.call(ev);triggerPrint();return;}if(mode==='desktop'&&meta&&!ctrl&&!alt&&!shift&&(k==='w'||k==='W')){if(prevent)prevent.call(ev);triggerClose();return;}if(!meta&&!ctrl&&!alt&&!shift&&k==='Escape'){if(prevent)prevent.call(ev);triggerClose();}}catch(_){}},true);addEvt.call(win,'afterprint',onAfterPrint);}function start(){bindUi();if(doc.readyState==='complete')waitReadyAndPrint();else addEvt.call(win,'load',waitReadyAndPrint,{once:true});}if(doc.readyState==='loading')addEvt.call(doc,'DOMContentLoaded',start,{once:true});else start();})();";

pub fn print_host_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| render::csp_sha256_hash(PRINT_HOST_SCRIPT))
}

const PRINT_LAYOUT_CSS: &str = concat!(
    ":root{color-scheme:light}",
    "@page{margin:14mm 14mm 16mm 14mm}",
    "html,body{margin:0;padding:0;background:#f3f4f6;color:#111827;font-family:-apple-system,BlinkMacSystemFont,\"Segoe UI\",\"PingFang SC\",\"Microsoft YaHei\",sans-serif;-webkit-font-smoothing:antialiased}",
    ".mailx-print-toolbar{position:fixed;inset:0 0 auto 0;z-index:20;display:flex;align-items:center;justify-content:space-between;gap:12px;height:48px;padding:0 16px;background:#ffffff;border-bottom:1px solid #e5e7eb;box-shadow:0 1px 2px rgba(0,0,0,0.04);box-sizing:border-box}",
    ".mailx-print-toolbar-title{min-width:0;flex:1;font-size:13px;font-weight:600;color:#111827;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}",
    ".mailx-print-toolbar-actions{display:flex;align-items:center;gap:8px;flex-shrink:0}",
    ".mailx-print-btn{appearance:none;border:1px solid #d1d5db;background:#ffffff;color:#111827;border-radius:6px;padding:6px 12px;font-size:12.5px;font-weight:500;line-height:1.2;cursor:pointer}",
    ".mailx-print-btn:hover{background:#f9fafb}",
    ".mailx-print-btn-primary{border-color:#111827;background:#111827;color:#ffffff}",
    ".mailx-print-btn-primary:hover{background:#1f2937}",
    ".mailx-print-sheet{max-width:820px;margin:64px auto 32px;background:#ffffff;color:#111827;padding:28px 32px;border-radius:8px;box-shadow:0 1px 3px rgba(0,0,0,0.08);box-sizing:border-box}",
    ".mailx-print-doc-header{margin:0 0 18px;padding-bottom:12px;border-bottom:2px solid #e5e7eb;break-inside:avoid;page-break-inside:avoid;break-after:avoid;page-break-after:avoid}",
    ".mailx-print-subject{margin:0;font-size:20px;line-height:1.35;font-weight:700;color:#111827;word-break:break-word}",
    ".mailx-print-translated-subject{margin:4px 0 0;font-size:14px;line-height:1.4;font-weight:500;color:#4b5563;word-break:break-word}",
    ".mailx-print-thread-meta{margin:6px 0 0;font-size:12px;color:#6b7280}",
    ".mailx-print-message{margin:0}",
    ".mailx-print-message+.mailx-print-message{margin-top:22px;padding-top:18px;border-top:1px solid #d1d5db}",
    ".mailx-print-header{margin:0 0 12px;padding:10px 12px;background:#f9fafb;border:1px solid #e5e7eb;border-radius:6px;font-size:12.5px;line-height:1.5;color:#111827;break-inside:avoid;page-break-inside:avoid;break-after:avoid;page-break-after:avoid}",
    ".mailx-print-header-top{display:flex;align-items:baseline;justify-content:space-between;gap:12px;flex-wrap:wrap;margin-bottom:4px}",
    ".mailx-print-sender{font-weight:600;color:#111827;word-break:break-word}",
    ".mailx-print-date{font-size:12px;color:#4b5563;white-space:nowrap}",
    ".mailx-print-meta-grid{display:grid;grid-template-columns:max-content 1fr;gap:2px 10px;margin:0}",
    ".mailx-print-meta-grid dt{color:#6b7280;font-weight:500}",
    ".mailx-print-meta-grid dd{margin:0;color:#1f2937;word-break:break-word}",
    ".mailx-print-security{display:inline-block;margin-top:6px;padding:2px 8px;border-radius:999px;background:#ecfdf5;border:1px solid #a7f3d0;color:#065f46;font-size:11.5px;font-weight:500}",
    ".mailx-print-attachments{margin:0 0 14px;padding:8px 12px;border:1px solid #e5e7eb;border-radius:6px;background:#ffffff;font-size:12px;color:#374151;break-inside:avoid;page-break-inside:avoid}",
    ".mailx-print-attachments-title{font-weight:600;color:#4b5563;margin:0 0 6px}",
    ".mailx-print-attachments-list{display:flex;flex-wrap:wrap;gap:6px;margin:0;padding:0;list-style:none}",
    ".mailx-print-attachment-chip{display:inline-flex;align-items:baseline;gap:6px;padding:3px 8px;border:1px solid #e5e7eb;border-radius:4px;background:#f9fafb;max-width:100%}",
    ".mailx-print-attachment-name{font-weight:500;color:#111827;word-break:break-all}",
    ".mailx-print-attachment-size{color:#6b7280;white-space:nowrap}",
    ".mailx-print-body{min-height:0;overflow-wrap:anywhere}",
    ".mailx-print-body img{max-width:100%!important;height:auto!important;break-inside:avoid;page-break-inside:avoid}",
    ".mailx-print-body table{max-width:100%!important}",
    ".mailx-print-body pre,.mailx-print-body code{white-space:pre-wrap;overflow-wrap:anywhere}",
    ".mailx-print-stacked-translation{margin-top:16px;padding-top:14px;border-top:1px dashed #d1d5db}",
    ".mailx-print-stacked-label{margin:0 0 8px;font-size:11.5px;font-weight:600;color:#6b7280;text-transform:uppercase;letter-spacing:0.02em}",
    ".mailx-print-notice{margin:8px 0;padding:10px 12px;border:1px solid #e5e7eb;border-radius:6px;background:#f9fafb;color:#4b5563;font-size:13px}",
    "details.mailx-quote[open]{border-left:2px solid #d1d5db;padding-left:12px;margin-top:12px}",
    "@media print{",
    ".mailx-print-toolbar{display:none!important}",
    "html,body{background:#ffffff!important;color:#111827!important;margin:0!important;padding:0!important;height:auto!important;overflow:visible!important}",
    ".mailx-print-sheet{max-width:none!important;margin:0!important;padding:0!important;border-radius:0!important;box-shadow:none!important;background:#ffffff!important}",
    "details.mailx-quote[open]>summary{display:none!important}",
    "}",
);

struct PrintLabels {
    print_action: &'static str,
    close_action: &'static str,
    no_subject: &'static str,
    to: &'static str,
    cc: &'static str,
    reply_to: &'static str,
    subject: &'static str,
    attachments: &'static str,
    messages_count_prefix: &'static str,
    messages_count_suffix: &'static str,
    empty_body: &'static str,
    undecrypted_notice: &'static str,
    openpgp_decrypted: &'static str,
    openpgp_decrypted_verified: &'static str,
    translation_heading: &'static str,
    print_window_prefix: &'static str,
}

fn labels_for(locale: SupportedLocale) -> PrintLabels {
    match locale {
        SupportedLocale::ZhCn => PrintLabels {
            print_action: "打印 / 另存为 PDF",
            close_action: "关闭",
            no_subject: "（无主题）",
            to: "收件人",
            cc: "抄送",
            reply_to: "回复地址",
            subject: "主题",
            attachments: "附件",
            messages_count_prefix: "共 ",
            messages_count_suffix: " 封邮件",
            empty_body: "（无正文内容）",
            undecrypted_notice: "此加密邮件尚未解密，无法打印正文。",
            openpgp_decrypted: "OpenPGP 已解密",
            openpgp_decrypted_verified: "OpenPGP 已解密 · 签名已验证",
            translation_heading: "译文",
            print_window_prefix: "打印",
        },
        SupportedLocale::En => PrintLabels {
            print_action: "Print / Save as PDF",
            close_action: "Close",
            no_subject: "(No subject)",
            to: "To",
            cc: "Cc",
            reply_to: "Reply-To",
            subject: "Subject",
            attachments: "Attachments",
            messages_count_prefix: "",
            messages_count_suffix: " messages",
            empty_body: "(No message content)",
            undecrypted_notice: "This encrypted message has not been decrypted.",
            openpgp_decrypted: "OpenPGP decrypted",
            openpgp_decrypted_verified: "OpenPGP decrypted · Signature verified",
            translation_heading: "Translation",
            print_window_prefix: "Print",
        },
        SupportedLocale::ZhTw => PrintLabels {
            print_action: "列印 / 另存為 PDF",
            close_action: "關閉",
            no_subject: "（無主旨）",
            to: "收件者",
            cc: "副本",
            reply_to: "回覆至",
            subject: "主旨",
            attachments: "附件",
            messages_count_prefix: "共 ",
            messages_count_suffix: " 封郵件",
            empty_body: "（無內文）",
            undecrypted_notice: "此加密郵件需先解密後才能列印。",
            openpgp_decrypted: "OpenPGP 已解密",
            openpgp_decrypted_verified: "OpenPGP 已解密 · 簽章已驗證",
            translation_heading: "譯文",
            print_window_prefix: "列印",
        },
        SupportedLocale::Ja => PrintLabels {
            print_action: "印刷・PDF として保存",
            close_action: "閉じる",
            no_subject: "（件名なし）",
            to: "宛先",
            cc: "Cc",
            reply_to: "返信先",
            subject: "件名",
            attachments: "添付ファイル",
            messages_count_prefix: "全 ",
            messages_count_suffix: " 件",
            empty_body: "（本文なし）",
            undecrypted_notice: "この暗号化されたメッセージは復号するまで印刷できません。",
            openpgp_decrypted: "OpenPGP 復号済み",
            openpgp_decrypted_verified: "OpenPGP 復号済み · 署名検証済み",
            translation_heading: "翻訳",
            print_window_prefix: "印刷",
        },
    }
}

/// Window title prefix for the desktop print preview window.
pub fn print_window_title(locale: SupportedLocale, subject: &str) -> String {
    let labels = labels_for(locale);
    let trimmed = subject.trim();
    let title = if trimmed.is_empty() {
        labels.no_subject
    } else {
        trimmed
    };
    format!("{} — {title}", labels.print_window_prefix)
}

fn looks_encrypted_only(detail: &EmailDetail) -> bool {
    let has_pgp_encrypted_part = detail.attachments.iter().any(|att| {
        att.mime_type
            .eq_ignore_ascii_case("application/pgp-encrypted")
    });
    if has_pgp_encrypted_part {
        return true;
    }
    detail
        .body
        .as_ref()
        .and_then(|body| body.text.as_deref())
        .is_some_and(|text| text.contains("-----BEGIN PGP MESSAGE-----"))
}

fn expand_folded_quotes(html: &str) -> String {
    html.replace(
        "<details class=\"mailx-quote\">",
        "<details class=\"mailx-quote\" open>",
    )
}

async fn build_decrypted_openpgp_section(
    core: &MailxCore,
    email_id: &str,
    detail: EmailDetail,
    message: OpenPgpDecryptedMessage,
    labels: &PrintLabels,
    locale: SupportedLocale,
) -> Result<PreparedPrintSection, AppError> {
    let openpgp_guard = core
        .openpgp_live_guard(email_id.to_owned(), message.decrypted_with.clone())
        .await?;
    let subject = message
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| detail.summary.subject.clone());
    let attachments = message
        .attachments
        .iter()
        .map(|att| PrintAttachmentItem {
            filename: att.file_name.clone(),
            size: att.size,
        })
        .collect();
    let security_badge = Some(
        if matches!(
            message.signature,
            OpenPgpSignatureStatus::Verified {
                matches_sender: true,
                ..
            }
        ) {
            labels.openpgp_decrypted_verified.to_owned()
        } else {
            labels.openpgp_decrypted.to_owned()
        },
    );
    let (body_html, links, binding) = if message.has_html {
        let pgp_binding = core.prepare_openpgp_body(email_id.to_owned()).await?;
        let source = BodySource::OpenPgp(pgp_binding);
        let raw_html = source.document(core).await?;
        let links = source.links(core).await?;
        let html = source
            .explain_oversized_images(core, raw_html, locale, false)
            .await;
        (html, links, Some(source))
    } else if message.text.trim().is_empty() {
        (
            format!(
                "<p class=\"mailx-print-notice\">{}</p>",
                escape_html(labels.empty_body)
            ),
            Vec::new(),
            None,
        )
    } else {
        (render::plain_to_html(&message.text), Vec::new(), None)
    };

    Ok(PreparedPrintSection {
        email_id: email_id.to_owned(),
        account_id: detail.summary.account_id,
        subject,
        translated_subject: None,
        from: detail.summary.from,
        to: detail.to,
        cc: detail.cc,
        reply_to: detail.reply_to,
        timestamp_rfc3339: detail.summary.received_at,
        attachments,
        security_badge,
        body_html,
        stacked_translation: None,
        links,
        binding,
        openpgp_guard: Some(openpgp_guard),
        allow_remote_images: false,
        explicit_remote_images: false,
        lang: None,
    })
}

/// Prepares 1..=MAX_PRINT_MESSAGES messages for isolated print rendering.
pub async fn prepare_print_sections(
    core: &MailxCore,
    items: &[PrintEmailItemRequest],
    policy: RemoteImagePolicy,
    include_quotes: bool,
    locale: SupportedLocale,
) -> Result<Vec<PreparedPrintSection>, AppError> {
    if items.is_empty() || items.len() > MAX_PRINT_MESSAGES {
        return Err(AppError::validation("items"));
    }
    let expand_quotes = items.len() == 1;
    let labels = labels_for(locale);
    let mut sections = Vec::with_capacity(items.len());

    for item in items {
        let (detail, sender_blocked) = {
            let core = core.clone();
            let email_id = item.email_id.clone();
            tokio::task::spawn_blocking(move || {
                let detail = core.get_email(&email_id)?;
                let blocked = core.is_email_sender_blocked(&email_id)?;
                Ok::<_, AppError>((detail, blocked))
            })
            .await
            .map_err(|_| AppError::new(ErrorCode::Internal))??
        };

        if detail.body.is_none() && detail.summary.body_state != BodyState::Ready {
            return Err(AppError::new(ErrorCode::BodyNotCached));
        }

        let allow_remote = !sender_blocked
            && match policy {
                RemoteImagePolicy::Automatic => true,
                RemoteImagePolicy::Ask => item.load_remote_images,
                RemoteImagePolicy::Never => false,
            };
        let explicit_remote =
            !sender_blocked && policy == RemoteImagePolicy::Ask && item.load_remote_images;

        if item.openpgp_decrypted || looks_encrypted_only(&detail) {
            let pgp_result = core.openpgp_decrypt_message(item.email_id.clone()).await;
            match pgp_result {
                Ok(OpenPgpMessageResult::Decrypted { message }) => {
                    sections.push(
                        build_decrypted_openpgp_section(
                            core,
                            &item.email_id,
                            detail,
                            message,
                            &labels,
                            locale,
                        )
                        .await?,
                    );
                    continue;
                }
                Ok(OpenPgpMessageResult::NoSecretKey { .. }) | Err(_) => {
                    if item.openpgp_decrypted || items.len() == 1 {
                        return Err(AppError::new(ErrorCode::OpenPgpDecryptFailed));
                    }
                    sections.push(PreparedPrintSection {
                        email_id: item.email_id.clone(),
                        account_id: detail.summary.account_id,
                        subject: detail.summary.subject,
                        translated_subject: None,
                        from: detail.summary.from,
                        to: detail.to,
                        cc: detail.cc,
                        reply_to: detail.reply_to,
                        timestamp_rfc3339: detail.summary.received_at,
                        attachments: Vec::new(),
                        security_badge: None,
                        body_html: format!(
                            "<p class=\"mailx-print-notice\">{}</p>",
                            escape_html(labels.undecrypted_notice)
                        ),
                        stacked_translation: None,
                        links: Vec::new(),
                        binding: None,
                        openpgp_guard: None,
                        allow_remote_images: false,
                        explicit_remote_images: false,
                        lang: None,
                    });
                    continue;
                }
                Ok(OpenPgpMessageResult::NotEncrypted | OpenPgpMessageResult::Signed { .. }) => {
                    if item.openpgp_decrypted {
                        return Err(AppError::new(ErrorCode::OpenPgpDecryptFailed));
                    }
                }
            }
        }

        let attachments = detail
            .attachments
            .iter()
            .filter(|att| !att.is_inline)
            .map(|att| PrintAttachmentItem {
                filename: att.filename.clone(),
                size: att.size,
            })
            .collect();

        let has_html = detail.body.as_ref().is_some_and(|body| body.has_html);
        if has_html {
            let body_links = core.body_links(item.email_id.clone(), None).await?;
            let email_binding = body_links.binding;
            let links = body_links.links;
            let source = BodySource::Email(email_binding.clone());
            let raw_html = source.document(core).await?;
            let folded = render::fold_quotes(&raw_html, locale.quoted_text_label());

            let mut subject = detail.summary.subject;
            let mut translated_subject = None;
            let mut lang = None;
            let mut html = folded.clone();
            let mut stacked_translation = None;

            if let Some(target) = item.translation.as_deref()
                && !item.email_id.starts_with(LOCAL_SENT_PREFIX)
                && let Ok(Some((trans_subj, segments))) = core
                    .body_stored_translation(&email_binding, target.to_owned(), include_quotes)
                    .await
            {
                let cleaned_subj = trans_subj
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                match item.comparison_layout {
                    None => {
                        if let Some(applied) = translate::apply(&folded, include_quotes, &segments)
                        {
                            html = applied;
                            if let Some(ts) = cleaned_subj {
                                subject = ts;
                            }
                            lang = Some(target.to_owned());
                        }
                    }
                    Some(TranslationComparisonLayout::Inline) => {
                        let style = item
                            .comparison_style
                            .unwrap_or(TranslationComparisonStyle::Quote);
                        if let Some(applied) = translate::apply_bilingual(
                            &folded,
                            include_quotes,
                            &segments,
                            style,
                            Some(target),
                        ) {
                            html = applied;
                            translated_subject = cleaned_subj;
                        }
                    }
                    Some(TranslationComparisonLayout::Stacked) => {
                        if let Some(applied) = translate::apply(&folded, include_quotes, &segments)
                        {
                            let mut translated_part = if expand_quotes {
                                expand_folded_quotes(&applied)
                            } else {
                                applied
                            };
                            translated_part = source
                                .explain_oversized_images(core, translated_part, locale, false)
                                .await;
                            stacked_translation = Some(StackedPrintTranslation {
                                lang: target.to_owned(),
                                heading: labels.translation_heading.to_owned(),
                                body_html: translated_part,
                            });
                            translated_subject = cleaned_subj;
                        }
                    }
                }
            }

            if expand_quotes {
                html = expand_folded_quotes(&html);
            }

            html = source
                .explain_oversized_images(core, html, locale, false)
                .await;

            sections.push(PreparedPrintSection {
                email_id: item.email_id.clone(),
                account_id: detail.summary.account_id,
                subject,
                translated_subject,
                from: detail.summary.from,
                to: detail.to,
                cc: detail.cc,
                reply_to: detail.reply_to,
                timestamp_rfc3339: detail.summary.received_at,
                attachments,
                security_badge: None,
                body_html: html,
                stacked_translation,
                links,
                binding: Some(source),
                openpgp_guard: None,
                allow_remote_images: allow_remote,
                explicit_remote_images: explicit_remote,
                lang,
            });
        } else {
            let text = detail
                .body
                .as_ref()
                .and_then(|body| body.text.as_deref())
                .unwrap_or("");
            let body_html = if text.trim().is_empty() {
                format!(
                    "<p class=\"mailx-print-notice\">{}</p>",
                    escape_html(labels.empty_body)
                )
            } else {
                render::plain_to_html(text)
            };
            sections.push(PreparedPrintSection {
                email_id: item.email_id.clone(),
                account_id: detail.summary.account_id,
                subject: detail.summary.subject,
                translated_subject: None,
                from: detail.summary.from,
                to: detail.to,
                cc: detail.cc,
                reply_to: detail.reply_to,
                timestamp_rfc3339: detail.summary.received_at,
                attachments,
                security_badge: None,
                body_html,
                stacked_translation: None,
                links: Vec::new(),
                binding: None,
                openpgp_guard: None,
                allow_remote_images: false,
                explicit_remote_images: false,
                lang: None,
            });
        }
    }

    Ok(sections)
}

fn format_stacked_translation(
    bound_original: String,
    stacked: &StackedPrintTranslation,
    bound_translated: String,
) -> String {
    format!(
        "{bound_original}<div class=\"mailx-print-stacked-translation\" lang=\"{}\"><div class=\"mailx-print-stacked-label\">{}</div>{bound_translated}</div>",
        escape_html(&stacked.lang),
        escape_html(&stacked.heading),
    )
}

/// Resolves a resource slot for print documents: images go through the host's
/// isolated subresource handler (`resolve_image`), external links resolve to
/// validated `https:`/`http:`/`mailto:` URLs so exported PDFs keep clickable
/// links, and interactive L1 action links are stripped.
pub fn bind_print_body_html(
    section: &PreparedPrintSection,
    mut resolve_image: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    let bind_fragment = |fragment: &str,
                         resolve_image: &mut dyn FnMut(ResourceBinding<'_>) -> Option<String>|
     -> String {
        render::bind_print_resources(fragment, |binding| match binding {
            ResourceBinding::Remote { .. }
            | ResourceBinding::Part { .. }
            | ResourceBinding::PartIndex { .. } => resolve_image(binding),
            ResourceBinding::Link { index } => section
                .links
                .get(index)
                .filter(|url| render::is_allowed_link(url))
                .cloned(),
            ResourceBinding::Action { .. } => None,
        })
    };
    let bound_original = bind_fragment(&section.body_html, &mut resolve_image);
    match &section.stacked_translation {
        Some(stacked) => {
            let bound_translated = bind_fragment(&stacked.body_html, &mut resolve_image);
            format_stacked_translation(bound_original, stacked, bound_translated)
        }
        None => bound_original,
    }
}

/// Same as [`bind_print_body_html`], using `bind_print_resources_with_prefix` for
/// hosts whose subresource URLs share a prefix (e.g. `mailx-server`).
pub fn bind_print_body_html_with_prefix(
    section: &PreparedPrintSection,
    prefix: &str,
    mut resolve_image: impl FnMut(ResourceBinding<'_>) -> Option<String>,
) -> String {
    let bind_fragment = |fragment: &str,
                         resolve_image: &mut dyn FnMut(ResourceBinding<'_>) -> Option<String>|
     -> String {
        render::bind_print_resources_with_prefix(fragment, prefix, |binding| match binding {
            ResourceBinding::Remote { .. }
            | ResourceBinding::Part { .. }
            | ResourceBinding::PartIndex { .. } => resolve_image(binding),
            ResourceBinding::Link { index } => section
                .links
                .get(index)
                .filter(|url| render::is_allowed_link(url))
                .cloned(),
            ResourceBinding::Action { .. } => None,
        })
    };
    let bound_original = bind_fragment(&section.body_html, &mut resolve_image);
    match &section.stacked_translation {
        Some(stacked) => {
            let bound_translated = bind_fragment(&stacked.body_html, &mut resolve_image);
            format_stacked_translation(bound_original, stacked, bound_translated)
        }
        None => bound_original,
    }
}

/// Assembles a complete, light-paper standalone print HTML document from
/// host-bound sections.
pub fn render_print_document(
    sections: &[BoundPrintSection<'_>],
    appearance: &AppearanceSettings,
    locale: SupportedLocale,
    trigger_mode: &PrintTriggerMode,
) -> PrintDocumentOutput {
    let labels = labels_for(locale);
    let primary_subject = sections
        .first()
        .map(|entry| entry.section.subject.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or(labels.no_subject);
    let primary_translated_subject = if sections.len() == 1 {
        sections[0]
            .section
            .translated_subject
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && *value != primary_subject)
    } else {
        None
    };

    let doc_lang = if sections.len() == 1 {
        sections[0]
            .section
            .lang
            .as_deref()
            .unwrap_or_else(|| locale.as_tag())
    } else {
        locale.as_tag()
    };

    let root_attrs = match trigger_mode {
        PrintTriggerMode::DesktopNavigation {
            print_url,
            close_url,
            auto_close_on_afterprint,
        } => format!(
            " lang=\"{}\" data-print-mode=\"desktop\" data-print-url=\"{}\" data-close-url=\"{}\" data-autoclose=\"{}\"",
            escape_html(doc_lang),
            escape_html(print_url),
            escape_html(close_url),
            if *auto_close_on_afterprint { "1" } else { "0" },
        ),
        PrintTriggerMode::BrowserWindowPrint => format!(
            " lang=\"{}\" data-print-mode=\"browser\" data-autoclose=\"1\"",
            escape_html(doc_lang),
        ),
    };

    let base_css = mail_body_css(appearance);
    let mut messages_html = String::new();

    for (idx, entry) in sections.iter().enumerate() {
        let s = entry.section;
        messages_html.push_str("<section class=\"mailx-print-message\">");
        messages_html.push_str("<div class=\"mailx-print-header\">");
        messages_html.push_str("<div class=\"mailx-print-header-top\">");
        messages_html.push_str("<div class=\"mailx-print-sender\">");
        messages_html.push_str(&escape_html(&format_address(&s.from)));
        messages_html.push_str("</div>");
        let formatted_date = format_timestamp(&s.timestamp_rfc3339, locale);
        if !formatted_date.is_empty() {
            messages_html.push_str("<div class=\"mailx-print-date\">");
            messages_html.push_str(&escape_html(&formatted_date));
            messages_html.push_str("</div>");
        }
        messages_html.push_str("</div>");

        let mut meta_rows = String::new();
        if idx > 0 {
            let trimmed_sub = s.subject.trim();
            if !trimmed_sub.is_empty() && trimmed_sub != primary_subject {
                append_meta_row(&mut meta_rows, labels.subject, trimmed_sub);
            }
        }
        if sections.len() > 1
            && let Some(ts) = s
                .translated_subject
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
        {
            append_meta_row(&mut meta_rows, labels.translation_heading, ts);
        }
        if !s.to.is_empty() {
            append_meta_row(&mut meta_rows, labels.to, &format_address_list(&s.to));
        }
        if !s.cc.is_empty() {
            append_meta_row(&mut meta_rows, labels.cc, &format_address_list(&s.cc));
        }
        if !s.reply_to.is_empty() && !same_addresses(&s.reply_to, &s.from) {
            append_meta_row(
                &mut meta_rows,
                labels.reply_to,
                &format_address_list(&s.reply_to),
            );
        }
        if !meta_rows.is_empty() {
            messages_html.push_str("<dl class=\"mailx-print-meta-grid\">");
            messages_html.push_str(&meta_rows);
            messages_html.push_str("</dl>");
        }
        if let Some(badge) = &s.security_badge {
            messages_html.push_str("<div class=\"mailx-print-security\">");
            messages_html.push_str(&escape_html(badge));
            messages_html.push_str("</div>");
        }
        messages_html.push_str("</div>");

        if !s.attachments.is_empty() {
            messages_html.push_str("<div class=\"mailx-print-attachments\">");
            messages_html.push_str("<div class=\"mailx-print-attachments-title\">");
            messages_html.push_str(&escape_html(&format!(
                "{} ({})",
                labels.attachments,
                s.attachments.len()
            )));
            messages_html.push_str("</div><ul class=\"mailx-print-attachments-list\">");
            for att in &s.attachments {
                messages_html.push_str("<li class=\"mailx-print-attachment-chip\">");
                messages_html.push_str("<span class=\"mailx-print-attachment-name\">");
                messages_html.push_str(&escape_html(&att.filename));
                messages_html.push_str("</span><span class=\"mailx-print-attachment-size\">");
                messages_html.push_str(&escape_html(&format_bytes(att.size)));
                messages_html.push_str("</span></li>");
            }
            messages_html.push_str("</ul></div>");
        }

        messages_html.push_str("<div class=\"mailx-print-body mailx-page\">");
        messages_html.push_str(&entry.bound_body_html);
        messages_html.push_str("</div></section>");
    }

    let translated_subject_html = primary_translated_subject
        .map(|value| {
            format!(
                "<p class=\"mailx-print-translated-subject\">{}</p>",
                escape_html(value)
            )
        })
        .unwrap_or_default();

    let thread_meta_html = if sections.len() > 1 {
        format!(
            "<p class=\"mailx-print-thread-meta\">{}{}{}</p>",
            escape_html(labels.messages_count_prefix),
            sections.len(),
            escape_html(labels.messages_count_suffix),
        )
    } else {
        String::new()
    };

    let escaped_title = escape_html(primary_subject);
    let html = format!(
        "<!doctype html><html{root_attrs}><head><meta charset=\"utf-8\"><title>{escaped_title}</title><style>{base_css}{PRINT_LAYOUT_CSS}</style><script>{PRINT_HOST_SCRIPT}</script></head><body>\
         <header class=\"mailx-print-toolbar\">\
         <div class=\"mailx-print-toolbar-title\">{escaped_title}</div>\
         <div class=\"mailx-print-toolbar-actions\">\
         <button type=\"button\" id=\"mailx-print-btn\" class=\"mailx-print-btn mailx-print-btn-primary\">{}</button>\
         <button type=\"button\" id=\"mailx-print-close\" class=\"mailx-print-btn\">{}</button>\
         </div></header>\
         <main class=\"mailx-print-sheet\">\
         <header class=\"mailx-print-doc-header\">\
         <h1 class=\"mailx-print-subject\">{escaped_title}</h1>\
         {translated_subject_html}{thread_meta_html}\
         </header>\
         {messages_html}\
         </main></body></html>",
        escape_html(labels.print_action),
        escape_html(labels.close_action),
    );

    PrintDocumentOutput {
        title: primary_subject.to_owned(),
        html,
        script_sha256: print_host_script_hash(),
    }
}

fn append_meta_row(out: &mut String, label: &str, value: &str) {
    out.push_str("<dt>");
    out.push_str(&escape_html(label));
    out.push_str("</dt><dd>");
    out.push_str(&escape_html(value));
    out.push_str("</dd>");
}

fn format_address(address: &MailAddress) -> String {
    let addr = address.address.trim();
    match address.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() && !addr.is_empty() => format!("{name} <{addr}>"),
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => addr.to_owned(),
    }
}

fn format_address_list(list: &[MailAddress]) -> String {
    list.iter()
        .map(format_address)
        .filter(|entry| !entry.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn same_addresses(reply_to: &[MailAddress], from: &MailAddress) -> bool {
    reply_to.len() == 1 && reply_to[0].address.eq_ignore_ascii_case(&from.address)
}

fn format_timestamp(raw: &str, locale: SupportedLocale) -> String {
    let Ok(parsed) = DateTime::parse_from_rfc3339(raw) else {
        return raw.trim().to_owned();
    };
    let local = parsed.with_timezone(&Local);
    match locale {
        SupportedLocale::ZhCn | SupportedLocale::ZhTw => local.format("%Y-%m-%d %H:%M").to_string(),
        SupportedLocale::En => local.format("%b %d, %Y, %H:%M").to_string(),
        SupportedLocale::Ja => local.format("%Y/%m/%d %H:%M").to_string(),
    }
}

fn format_bytes(size: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if size >= GB {
        format!("{:.1} GB", size as f64 / GB as f64)
    } else if size >= MB {
        format!("{:.1} MB", size as f64 / MB as f64)
    } else if size >= KB {
        format!("{} KB", (size + KB / 2) / KB)
    } else {
        format!("{size} B")
    }
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::DARK_BODY_CSS;

    fn sample_section(id: &str, subject: &str, body_html: &str) -> PreparedPrintSection {
        PreparedPrintSection {
            email_id: id.to_owned(),
            account_id: "acc-1".to_owned(),
            subject: subject.to_owned(),
            translated_subject: None,
            from: MailAddress {
                name: Some("Alice <script>alert(1)</script>".to_owned()),
                address: "alice@example.com".to_owned(),
            },
            to: vec![MailAddress {
                name: Some("Bob".to_owned()),
                address: "bob@example.com".to_owned(),
            }],
            cc: vec![MailAddress {
                name: None,
                address: "cc@example.com".to_owned(),
            }],
            reply_to: Vec::new(),
            timestamp_rfc3339: "2026-04-01T10:30:00Z".to_owned(),
            attachments: vec![PrintAttachmentItem {
                filename: "report\"><img src=x onerror=alert(1)>.pdf".to_owned(),
                size: 1_572_864,
            }],
            security_badge: None,
            body_html: body_html.to_owned(),
            stacked_translation: None,
            links: vec![
                "https://example.com/docs".to_owned(),
                "javascript:alert(1)".to_owned(),
            ],
            binding: None,
            openpgp_guard: None,
            allow_remote_images: false,
            explicit_remote_images: false,
            lang: None,
        }
    }

    #[test]
    fn escapes_headers_and_attachments_and_enforces_light_mode_without_dark_invert() {
        let section = sample_section(
            "m-1",
            "Quarterly <script>xss()</script> \"Report\"",
            "<p>Hello</p><a data-mailx-link=\"0\">Docs</a><a data-mailx-link=\"1\">Bad</a>",
        );
        let bound_body = bind_print_body_html(&section, |_| None);
        let output = render_print_document(
            &[BoundPrintSection {
                section: &section,
                bound_body_html: bound_body,
            }],
            &AppearanceSettings::default(),
            SupportedLocale::ZhCn,
            &PrintTriggerMode::DesktopNavigation {
                print_url: "http://mailx-body.localhost/print-action/tok/print".to_owned(),
                close_url: "http://mailx-body.localhost/print-action/tok/close".to_owned(),
                auto_close_on_afterprint: true,
            },
        );

        assert!(!output.html.contains("<script>xss()</script>"));
        assert!(!output.html.contains("<script>alert(1)</script>"));
        assert!(!output.html.contains("<img src=x onerror=alert(1)>"));
        assert!(
            output
                .html
                .contains("Quarterly &lt;script&gt;xss()&lt;/script&gt; &quot;Report&quot;")
        );
        assert!(output.html.contains("1.5 MB"));
        assert!(output.html.contains("href=\"https://example.com/docs\""));
        assert!(!output.html.contains("javascript:alert(1)"));
        assert!(!output.html.contains(DARK_BODY_CSS));
        assert!(!output.html.contains("filter:invert(1)"));
        assert!(output.html.contains("color-scheme:light"));
        assert!(output.script_sha256.starts_with("'sha256-"));
    }

    #[test]
    fn expand_folded_quotes_opens_only_host_quote_disclosures() {
        let folded = "<p>Reply</p><details class=\"mailx-quote\"><summary>Show</summary><p>Old</p></details>";
        let expanded = expand_folded_quotes(folded);
        assert!(expanded.contains("<details class=\"mailx-quote\" open>"));
    }

    #[test]
    fn multi_message_render_includes_count_and_distinct_sub_subjects() {
        let first = sample_section("m-1", "Project kickoff", "<p>First</p>");
        let second = sample_section("m-2", "Re: Project kickoff (updated)", "<p>Second</p>");
        let output = render_print_document(
            &[
                BoundPrintSection {
                    section: &first,
                    bound_body_html: "<p>First</p>".to_owned(),
                },
                BoundPrintSection {
                    section: &second,
                    bound_body_html: "<p>Second</p>".to_owned(),
                },
            ],
            &AppearanceSettings::default(),
            SupportedLocale::En,
            &PrintTriggerMode::BrowserWindowPrint,
        );

        assert!(output.html.contains("2 messages"));
        assert!(output.html.contains("Re: Project kickoff (updated)"));
        assert!(output.html.contains("data-print-mode=\"browser\""));
    }

    #[tokio::test]
    async fn prepare_print_sections_validates_bounds_and_expands_quotes_only_for_single_message() {
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        let raw = format!(
            "From: Alice <alice@example.com>\r\n\
             To: Bob <bob@example.com>\r\n\
             Subject: Hello\r\n\
             Date: Wed, 01 Apr 2026 10:30:00 +0000\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=mix\r\n\r\n\
             --mix\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
             <p>Latest reply</p><div class=\"gmail_quote\"><p>Earlier quoted line</p></div>\r\n\
             --mix\r\nContent-Type: application/pdf; name=\"invoice.pdf\"\r\n\
             Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{PNG}\r\n--mix--\r\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let (core, ids) = MailxCore::body_test_fixture(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[raw.as_bytes()],
        )
        .unwrap();
        let email_id = ids[0].clone();

        let empty_err = prepare_print_sections(
            &core,
            &[],
            RemoteImagePolicy::Ask,
            false,
            SupportedLocale::En,
        )
        .await;
        assert!(empty_err.is_err());

        let single = prepare_print_sections(
            &core,
            &[PrintEmailItemRequest {
                email_id: email_id.clone(),
                load_remote_images: false,
                translation: None,
                comparison_layout: None,
                comparison_style: None,
                openpgp_decrypted: false,
            }],
            RemoteImagePolicy::Ask,
            false,
            SupportedLocale::En,
        )
        .await
        .unwrap();
        assert_eq!(single.len(), 1);
        assert!(
            single[0]
                .body_html
                .contains("<details class=\"mailx-quote\" open>")
        );
        assert_eq!(single[0].attachments.len(), 1);
        assert_eq!(single[0].attachments[0].filename, "invoice.pdf");

        let multi = prepare_print_sections(
            &core,
            &[
                PrintEmailItemRequest {
                    email_id: email_id.clone(),
                    load_remote_images: false,
                    translation: None,
                    comparison_layout: None,
                    comparison_style: None,
                    openpgp_decrypted: false,
                },
                PrintEmailItemRequest {
                    email_id: email_id.clone(),
                    load_remote_images: false,
                    translation: None,
                    comparison_layout: None,
                    comparison_style: None,
                    openpgp_decrypted: false,
                },
            ],
            RemoteImagePolicy::Ask,
            false,
            SupportedLocale::En,
        )
        .await
        .unwrap();
        assert_eq!(multi.len(), 2);
        assert!(
            multi[0]
                .body_html
                .contains("<details class=\"mailx-quote\">")
        );
        assert!(
            !multi[0]
                .body_html
                .contains("<details class=\"mailx-quote\" open>")
        );
    }

    #[test]
    fn bind_print_body_html_with_prefix_validates_image_prefix_and_preserves_safe_links() {
        let mut section = sample_section(
            "m-1",
            "Prefix test",
            "<p><img data-mailx-remote=\"1\"><a data-mailx-link=\"0\">Docs</a><a data-mailx-link=\"1\">Bad</a><a data-mailx-action=\"0\">Act</a></p>",
        );
        section.stacked_translation = Some(StackedPrintTranslation {
            lang: "zh-Hans".to_owned(),
            heading: "译文".to_owned(),
            body_html: "<p><img data-mailx-remote=\"1\"><a data-mailx-link=\"0\">文档</a></p>"
                .to_owned(),
        });

        let mut seen_indices = Vec::new();
        let allowed = bind_print_body_html_with_prefix(&section, "/body/m-1/tok", |binding| {
            if let ResourceBinding::Remote { index } = binding {
                seen_indices.push(index);
                Some(format!("/body/m-1/tok/remote/{index}"))
            } else {
                None
            }
        });
        // Both original and stacked translation fragments independently bind remote slot 0.
        assert_eq!(seen_indices, vec![0, 0]);
        assert_eq!(allowed.matches("/body/m-1/tok/remote/0").count(), 2);
        assert!(allowed.contains("href=\"https://example.com/docs\""));
        assert!(!allowed.contains("javascript:alert(1)"));
        assert!(!allowed.contains("data-mailx-action"));

        // Mismatched / cross-origin image URLs are rejected by bind_print_resources_with_prefix.
        let rejected = bind_print_body_html_with_prefix(&section, "/body/m-1/tok", |_| {
            Some("https://evil.example.com/tracker.png".to_owned())
        });
        assert!(!rejected.contains("evil.example.com"));
        assert!(rejected.contains("href=\"https://example.com/docs\""));
    }

    #[tokio::test]
    async fn prepare_print_sections_handles_openpgp_auto_decrypt_missing_key_and_live_guard_revocation()
     {
        use crate::openpgp::compose::{self, Protection, Recipients};
        use crate::openpgp::tests::armored_secret;
        use crate::openpgp::{
            self, DeleteOpenPgpKeyRequest, ImportOpenPgpKeysRequest, OpenPgpKeyAlgorithm,
            OpenPgpKeySource, manage,
        };
        use pgp::types::Password;

        let key = manage::generate(
            "Lin <lin@example.com>",
            OpenPgpKeyAlgorithm::Curve25519,
            None,
            chrono::Utc::now().timestamp(),
        )
        .unwrap();
        let public = openpgp::clean(key.to_public_key()).unwrap();
        let fingerprint = openpgp::fingerprint_hex(&public);
        let plain_inner = concat!(
            "From: fixture@example.invalid\r\n",
            "To: lin@example.com\r\n",
            "Subject: Protected Secret Subject\r\n",
            "Message-ID: <pgp-plain@example.invalid>\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Top secret launch code 9421\r\n"
        )
        .as_bytes();
        let encrypted_raw = compose::protect(
            plain_inner,
            &Protection {
                signer: Some((&key, Password::empty())),
                encrypt: Some(Recipients {
                    visible: vec![&public],
                    hidden: Vec::new(),
                }),
                now: chrono::Utc::now().timestamp(),
            },
        )
        .unwrap();
        let normal_raw = concat!(
            "From: Alice <alice@example.com>\r\n",
            "To: Bob <bob@example.com>\r\n",
            "Subject: Regular\r\n",
            "Date: Wed, 01 Apr 2026 10:30:00 +0000\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Regular body\r\n"
        )
        .as_bytes();

        let dir = tempfile::tempdir().unwrap();
        let (core, ids) = MailxCore::body_test_fixture_with_secrets(
            dir.path(),
            tokio::runtime::Handle::current(),
            &[&encrypted_raw, normal_raw],
            std::sync::Arc::new(crate::secrets::test_support::MemorySecrets::default()),
        )
        .unwrap();
        let enc_id = ids[0].clone();
        let normal_id = ids[1].clone();

        // Without the secret key: single encrypted print rejects; multi-message uses placeholder.
        let single_err = prepare_print_sections(
            &core,
            &[PrintEmailItemRequest {
                email_id: enc_id.clone(),
                load_remote_images: true,
                translation: None,
                comparison_layout: None,
                comparison_style: None,
                openpgp_decrypted: false,
            }],
            RemoteImagePolicy::Automatic,
            false,
            SupportedLocale::En,
        )
        .await
        .err()
        .expect("missing secret key rejects single print");
        assert_eq!(single_err.code, ErrorCode::OpenPgpDecryptFailed);

        let multi_locked = prepare_print_sections(
            &core,
            &[
                PrintEmailItemRequest {
                    email_id: enc_id.clone(),
                    load_remote_images: true,
                    translation: None,
                    comparison_layout: None,
                    comparison_style: None,
                    openpgp_decrypted: false,
                },
                PrintEmailItemRequest {
                    email_id: normal_id.clone(),
                    load_remote_images: false,
                    translation: None,
                    comparison_layout: None,
                    comparison_style: None,
                    openpgp_decrypted: false,
                },
            ],
            RemoteImagePolicy::Automatic,
            false,
            SupportedLocale::En,
        )
        .await
        .unwrap();
        assert_eq!(multi_locked.len(), 2);
        assert!(
            multi_locked[0]
                .body_html
                .contains("This encrypted message has not been decrypted.")
        );
        assert!(!multi_locked[0].body_html.contains("9421"));

        // Import the secret key; even when openpgp_decrypted == false (e.g. list right-click),
        // printing decrypts in memory, disables remote images, and attaches an OpenPgpLiveGuard.
        core.openpgp_import(ImportOpenPgpKeysRequest {
            source: OpenPgpKeySource::Armored {
                text: armored_secret(&key),
            },
            fingerprints: vec![fingerprint.clone()],
            passphrase: None,
        })
        .unwrap();

        let decrypted = prepare_print_sections(
            &core,
            &[PrintEmailItemRequest {
                email_id: enc_id.clone(),
                load_remote_images: true,
                translation: None,
                comparison_layout: None,
                comparison_style: None,
                openpgp_decrypted: false,
            }],
            RemoteImagePolicy::Automatic,
            false,
            SupportedLocale::En,
        )
        .await
        .unwrap();
        assert_eq!(decrypted.len(), 1);
        assert_eq!(decrypted[0].subject, "Protected Secret Subject");
        assert!(
            decrypted[0]
                .body_html
                .contains("Top secret launch code 9421")
        );
        assert!(!decrypted[0].allow_remote_images);
        assert!(decrypted[0].security_badge.is_some());
        let guard = decrypted[0]
            .openpgp_guard
            .clone()
            .expect("plain-text OpenPGP print section must carry a live guard");
        core.check_openpgp_live_guard(guard.clone()).await.unwrap();

        // Deleting the secret key immediately invalidates the live guard.
        core.openpgp_delete_key(DeleteOpenPgpKeyRequest {
            fingerprint: fingerprint.clone(),
            confirm_secret: true,
        })
        .unwrap();
        assert_eq!(
            core.check_openpgp_live_guard(guard).await.unwrap_err().code,
            ErrorCode::NotFound
        );
    }
}
