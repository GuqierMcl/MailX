//! Isolated body document and resource protocol for mobile WebViews.
//!
//! Supports two host-selected origin modes without exposing untrusted email HTML
//! or image bytes across JSON IPC:
//! - Custom scheme (iOS `WKURLSchemeHandler`): `mailx-body://localhost/{route}/{id}[/{tail}]?token={token}`
//! - HTTP(S) virtual origin prefix (Android `WebViewAssetLoader`):
//!   `https://appassets.androidplatform.net/mailx-body/{token}/{route}/{id}[/{tail}]`
//!
//! Every served document carries a strict CSP with `script-src 'sha256-...'`
//! locking script execution exclusively to the static host measurement and
//! width-fitting script (untrusted email scripts remain blocked).

use std::collections::HashMap;
use std::ffi::{CString, c_char};
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use mailx_core::mail::render::{self, ResourceBinding};
use mailx_core::mail::{BODY_TOKEN_LIFETIME, BodySource, body_dark_css, prune_body_tokens};
use mailx_core::settings::RemoteImagePolicy;
use mailx_core::{AppError, ErrorCode, MailxCore, SettingsStore};
use percent_encoding::percent_decode_str;
use serde::Serialize;
use url::Url;
use uuid::Uuid;

pub(crate) const DEFAULT_BODY_ORIGIN: &str = "mailx-body://localhost";
const MAX_DOCUMENTS: usize = 64;

const RESOURCE_CSP: &str = "default-src 'none'; form-action 'none'; base-uri 'none'";

/// Mobile autosize stylesheet layered on top of `mail_body_css`.
/// Overrides `min-height: 100vh` so content height is strictly intrinsic,
/// avoids `table { max-width: 100% }` so nested fixed-width email tables keep
/// their authored geometry before uniform scaling, and enables horizontal
/// scrolling on `.mailx-page.mailx-wide` only when an ultra-wide table exceeds
/// `MAX_SCALE_RATIO`.
const MOBILE_AUTOSIZE_CSS: &str = concat!(
    "html:root,html:root>body{height:auto!important;min-height:0!important;margin:0;padding:0;-webkit-text-size-adjust:100%}",
    "body{word-wrap:break-word;overflow-wrap:break-word}",
    ".mailx-page{display:flow-root!important;box-sizing:border-box;height:auto;min-height:0;padding:8px 14px 12px}",
    ".mailx-body{display:flow-root;box-sizing:border-box;height:auto;min-height:0;margin:-8px -14px -12px;padding:8px 14px 12px}",
    "pre,code{white-space:pre-wrap;word-break:break-word}",
    "blockquote{margin:8px 0;padding-left:12px;border-left:3px solid #d1d5db;color:#4b5563}",
    "a{color:#2563eb;text-decoration:underline}",
    "html.mailx-autosize-active,html.mailx-autosize-active body{overflow:hidden}",
    "html.mailx-autosize-active .mailx-page.mailx-wide{overflow-x:auto;overflow-y:hidden;-webkit-overflow-scrolling:touch;overscroll-behavior-y:auto}",
    "html.mailx-autosize-clamped,html.mailx-autosize-clamped body{overflow:auto}",
);

/// Static host-only height & proportional width-fit script placed in `<head>`
/// before any untrusted HTML parses. Caches native prototype getters/methods
/// up front to resist DOM clobbering, never reads or sends the document URL or
/// token, scales fixed-width layouts (`<= 2.4x` available content width after
/// subtracting `html`/`body` horizontal box chrome) symmetrically to fit phone
/// cards cleanly without clipping, falls back to `.mailx-wide` horizontal touch
/// scrolling above `2.4x` or if percentage-width content keeps widening on
/// rescale, trims unscaled `body` flow height when transformed so no trailing
/// white space appears, and reports only `(height, viewWidth, clamped)` to the
/// zero-privilege native bridge.
pub(crate) const MOBILE_AUTOSIZE_SCRIPT: &str = "(function(){var MAX=16000,MAX_SCALE_RATIO=2.4;var doc=document;var win=window;var bodyDesc=Object.getOwnPropertyDescriptor(Document.prototype,'body')||(typeof HTMLDocument!=='undefined'?Object.getOwnPropertyDescriptor(HTMLDocument.prototype,'body'):null);var docElDesc=Object.getOwnPropertyDescriptor(Document.prototype,'documentElement');var styleDesc=typeof HTMLElement!=='undefined'?Object.getOwnPropertyDescriptor(HTMLElement.prototype,'style'):null;var addEvt=EventTarget.prototype.addEventListener;var getRect=Element.prototype.getBoundingClientRect;var clsAdd=DOMTokenList.prototype.add;var clsRm=DOMTokenList.prototype.remove;var getCompStyle=win.getComputedStyle;var RO=win.ResizeObserver;var rAF=win.requestAnimationFrame;var iosHandler=win.webkit&&win.webkit.messageHandlers&&win.webkit.messageHandlers.mailxBody;var sendIos=iosHandler&&typeof iosHandler.postMessage==='function'?iosHandler.postMessage.bind(iosHandler):null;var andBridge=win.__mailxBody;var sendAndroid=andBridge&&typeof andBridge.reportHeight==='function'?andBridge.reportHeight.bind(andBridge):null;if((!sendIos&&!sendAndroid)||!bodyDesc||!bodyDesc.get||!docElDesc||!docElDesc.get)return;var lastH=-1,lastClamped=null,lastReportedW=-1,scheduled=false,lastViewW=-1,lastAvailW=-1,scaledNatW=0,scaleSteps=0,scaleBlocked=false;function getBody(){return bodyDesc.get.call(doc);}function getDocEl(){return docElDesc.get.call(doc);}function getStyle(el){return el&&(styleDesc&&styleDesc.get?styleDesc.get.call(el):el.style);}function sendHeight(height,viewW,clamped){try{if(sendIos)sendIos({height:height,viewWidth:viewW,clamped:clamped});else if(sendAndroid)sendAndroid(height,viewW,clamped);}catch(_){}}function boxChrome(el,baseW){if(!getCompStyle)return 0;var cs=getCompStyle.call(win,el);if(!cs)return 0;var v=function(k){var s=cs[k];if(typeof s!=='string')return 0;var n=parseFloat(s);if(!(n>0))return 0;return s.indexOf('%')>0?n*baseW/100:n;};return v('marginTop')+v('borderTopWidth')+v('paddingTop')+v('paddingBottom')+v('borderBottomWidth')+v('marginBottom');}function boxChromeX(el,baseW){if(!getCompStyle)return 0;var cs=getCompStyle.call(win,el);if(!cs)return 0;var v=function(k){var s=cs[k];if(typeof s!=='string')return 0;var n=parseFloat(s);if(!(n>0))return 0;return s.indexOf('%')>0?n*baseW/100:n;};return v('marginLeft')+v('borderLeftWidth')+v('paddingLeft')+v('paddingRight')+v('borderRightWidth')+v('marginRight');}function padRight(el){if(!getCompStyle||!el)return 0;var cs=getCompStyle.call(win,el);if(!cs)return 0;var n=parseFloat(cs.paddingRight);return n>0?n:0;}function clearScale(root){if(scaledNatW===0)return;scaledNatW=0;var st=getStyle(root);if(st){st.width='';st.transform='';st.transformOrigin='';}var bst=getStyle(getBody());if(bst)bst.height='';}function applyScale(root,natW,availW){var s=availW/natW;scaledNatW=natW;var st=getStyle(root);if(st){st.width=natW+'px';st.transformOrigin='0 0';st.transform='scale('+s+')';}}function applyOverflow(){var de=getDocEl();var cl=de&&de.classList;if(!cl)return;if(lastClamped){clsRm.call(cl,'mailx-autosize-active');clsAdd.call(cl,'mailx-autosize-clamped');}else{clsRm.call(cl,'mailx-autosize-clamped');clsAdd.call(cl,'mailx-autosize-active');}}function measure(force){scheduled=false;var b=getBody(),de=getDocEl();if(!b||!de)return;var root=b.firstElementChild;if(!root)return;var viewW=de.clientWidth||b.clientWidth||0;var availW=Math.max(0,viewW-boxChromeX(b,viewW)-boxChromeX(de,viewW));if(availW>0&&(viewW!==lastViewW||availW!==lastAvailW)){lastViewW=viewW;lastAvailW=availW;scaleSteps=0;scaleBlocked=false;clearScale(root);}else if(availW===0&&scaledNatW>0){lastViewW=viewW;lastAvailW=0;scaleSteps=0;scaleBlocked=false;clearScale(root);}var pr=padRight(root);var sw=root.scrollWidth||0;if(!scaleBlocked){if(scaledNatW>0){if(sw>scaledNatW+1){if(scaleSteps<3&&availW>0&&sw<=availW*MAX_SCALE_RATIO){scaleSteps++;applyScale(root,sw,availW);}else{scaleBlocked=true;clearScale(root);}}}else if(availW>0&&sw>availW+2){var targetW=sw+pr;if(targetW<=availW*MAX_SCALE_RATIO){scaleSteps=1;applyScale(root,targetW,availW);var sw2=root.scrollWidth||0;if(sw2>scaledNatW+1){if(sw2<=availW*MAX_SCALE_RATIO){scaleSteps=2;applyScale(root,sw2,availW);}else{scaleBlocked=true;clearScale(root);}}}}}var wide=scaledNatW===0&&(root.scrollWidth>root.clientWidth+1);if(root.classList){if(wide)clsAdd.call(root.classList,'mailx-wide');else clsRm.call(root.classList,'mailx-wide');}var rectH=getRect.call(root).height||0;var h=rectH;var bst=getStyle(b);if(scaledNatW>0){if(bst)bst.height=Math.ceil(rectH)+'px';}else{if(bst&&bst.height)bst.height='';var rootH=root.scrollHeight||0;var sbH=wide?Math.max(0,(root.offsetHeight||0)-(root.clientHeight||0)):0;h=Math.max(rectH,rootH+sbH);}h+=boxChrome(b,viewW)+boxChrome(de,viewW);if(scaledNatW===0&&de.scrollHeight>de.clientHeight)h=Math.max(h,de.scrollHeight);h=Math.ceil(h);var clamped=h>MAX;var reported=clamped?MAX:h;if(force||reported!==lastH||clamped!==lastClamped||viewW!==lastReportedW){lastH=reported;lastClamped=clamped;lastReportedW=viewW;applyOverflow();sendHeight(reported,viewW,clamped);}}function schedule(){if(scheduled)return;scheduled=true;if(typeof rAF==='function')rAF(function(){measure(false);});else setTimeout(function(){measure(false);},16);}function start(){var b=getBody(),de=getDocEl();if(!b||!de)return;var root=b.firstElementChild;if(!root)return;addEvt.call(win,'resize',schedule);if(typeof RO==='function')new RO(schedule).observe(root);addEvt.call(doc,'toggle',schedule,true);addEvt.call(doc,'load',schedule,true);addEvt.call(doc,'error',schedule,true);addEvt.call(win,'load',schedule);measure(true);if(typeof rAF==='function')rAF(function(){measure(false);});}if(doc.readyState==='loading')addEvt.call(doc,'DOMContentLoaded',start,{once:true});else start();})();";

pub(crate) fn mobile_autosize_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| render::csp_sha256_hash(MOBILE_AUTOSIZE_SCRIPT))
}

#[repr(C)]
pub struct MailxBodyResponse {
    pub status: u16,
    pub mime_type: *mut c_char,
    pub csp: *mut c_char,
    pub body_ptr: *mut u8,
    pub body_len: usize,
}

/// Transfers ownership of a freshly allocated `MailxBodyResponse` from a Tokio
/// worker thread back to the FFI caller thread.
pub(crate) struct SendBodyResponse(pub(crate) MailxBodyResponse);

// SAFETY: Every pointer inside `MailxBodyResponse` is a uniquely owned heap
// allocation (`CString::into_raw` or `Box<[u8]>` via `Box::into_raw`) with no
// thread-local affinity, transferred exclusively to the caller.
unsafe impl Send for SendBodyResponse {}

impl MailxBodyResponse {
    pub(crate) fn from_parts(status: u16, mime: &str, csp: &str, bytes: Vec<u8>) -> Self {
        let mime_c = CString::new(mime)
            .unwrap_or_else(|_| CString::new("application/octet-stream").unwrap())
            .into_raw();
        let csp_c = CString::new(csp)
            .unwrap_or_else(|_| CString::new(RESOURCE_CSP).unwrap())
            .into_raw();
        let (body_ptr, body_len) = if bytes.is_empty() {
            (ptr::null_mut(), 0)
        } else {
            let boxed: Box<[u8]> = bytes.into_boxed_slice();
            let len = boxed.len();
            let raw = Box::into_raw(boxed) as *mut u8;
            (raw, len)
        };
        Self {
            status,
            mime_type: mime_c,
            csp: csp_c,
            body_ptr,
            body_len,
        }
    }

    pub(crate) fn not_found() -> Self {
        Self::from_parts(404, "text/plain; charset=utf-8", RESOURCE_CSP, Vec::new())
    }
}

pub(crate) unsafe fn free_body_response(response: MailxBodyResponse) {
    if !response.mime_type.is_null() {
        unsafe { drop(CString::from_raw(response.mime_type)) };
    }
    if !response.csp.is_null() {
        unsafe { drop(CString::from_raw(response.csp)) };
    }
    if !response.body_ptr.is_null() && response.body_len > 0 {
        let slice_ptr = ptr::slice_from_raw_parts_mut(response.body_ptr, response.body_len);
        unsafe { drop(Box::from_raw(slice_ptr)) };
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreparedMobileBody {
    pub token: String,
    pub email_id: String,
    pub body_url: String,
    pub link_count: usize,
    pub load_remote_images: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OriginMode {
    CustomScheme,
    HttpPrefix {
        /// Normalized HTTP(S) prefix without trailing slash, e.g.
        /// `https://appassets.androidplatform.net/mailx-body`.
        base_prefix: String,
        /// Serialized origin for CSP `img-src`, e.g.
        /// `https://appassets.androidplatform.net`.
        origin: String,
    },
}

impl OriginMode {
    fn parse(origin_prefix: Option<&str>) -> Result<Self, AppError> {
        let Some(raw) = origin_prefix.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::CustomScheme);
        };
        if raw.eq_ignore_ascii_case(DEFAULT_BODY_ORIGIN)
            || raw.eq_ignore_ascii_case("mailx-body://localhost/")
        {
            return Ok(Self::CustomScheme);
        }
        let trimmed = raw.trim_end_matches('/');
        if trimmed.contains('\\')
            || trimmed
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(AppError::validation("originPrefix"));
        }
        let parsed = Url::parse(trimmed).map_err(|_| AppError::validation("originPrefix"))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(AppError::validation("originPrefix"));
        }
        let normalized = parsed.as_str().trim_end_matches('/').to_owned();
        let origin = parsed.origin().ascii_serialization();
        Ok(Self::HttpPrefix {
            base_prefix: normalized,
            origin,
        })
    }

    fn document_csp(&self) -> String {
        let img_origin = match self {
            Self::CustomScheme => DEFAULT_BODY_ORIGIN,
            Self::HttpPrefix { origin, .. } => origin.as_str(),
        };
        let script_hash = mobile_autosize_script_hash();
        format!(
            "default-src 'none'; script-src {script_hash}; style-src 'unsafe-inline'; img-src data: {img_origin}; font-src data:; form-action 'none'; base-uri 'none'"
        )
    }

    fn scoped_prefix(&self, token: &str) -> Option<String> {
        match self {
            Self::CustomScheme => None,
            Self::HttpPrefix { base_prefix, .. } => Some(format!("{base_prefix}/{token}")),
        }
    }

    fn resource_url(&self, route: &str, id: &str, tail: Option<&str>, token: &str) -> String {
        match self {
            Self::CustomScheme => {
                let mut url = Url::parse(DEFAULT_BODY_ORIGIN).expect("static body origin");
                {
                    let mut segments = url.path_segments_mut().expect("body origin supports paths");
                    segments.push(route);
                    segments.push(id);
                    if let Some(tail) = tail {
                        segments.push(tail);
                    }
                }
                url.query_pairs_mut().append_pair("token", token);
                url.to_string()
            }
            Self::HttpPrefix { base_prefix, .. } => {
                let mut url = Url::parse(base_prefix).expect("validated HTTP(S) origin prefix");
                {
                    let mut segments = url
                        .path_segments_mut()
                        .expect("HTTP(S) origin prefix supports paths");
                    segments.pop_if_empty();
                    segments.push(token);
                    segments.push(route);
                    segments.push(id);
                    if let Some(tail) = tail {
                        segments.push(tail);
                    }
                }
                url.to_string()
            }
        }
    }
}

#[derive(Clone)]
struct MobileBodyDocument {
    binding: BodySource,
    origin_mode: OriginMode,
    load_remote_images: bool,
    dark_mode: bool,
    in_conversation: bool,
    expires_at: Instant,
}

#[derive(Default)]
pub(crate) struct MobileBodyProtocol {
    documents: Mutex<HashMap<String, MobileBodyDocument>>,
}

enum Route {
    Document {
        id: String,
        token: String,
        http_prefix_url: Option<String>,
    },
    Part {
        id: String,
        cid: String,
        token: String,
        http_prefix_url: Option<String>,
    },
    PartIndex {
        id: String,
        index: usize,
        token: String,
        http_prefix_url: Option<String>,
    },
    Remote {
        id: String,
        index: usize,
        token: String,
        http_prefix_url: Option<String>,
    },
}

fn decode_segment(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    percent_decode_str(raw)
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

fn parse_route(raw_url: &str) -> Option<Route> {
    let url = Url::parse(raw_url).ok()?;
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return None;
    }

    if url.scheme() == "mailx-body" {
        if url.host_str() != Some("localhost") || url.port().is_some() {
            return None;
        }
        let token = url
            .query_pairs()
            .find_map(|(k, v)| (k == "token").then(|| v.into_owned()))?;
        if token.is_empty() {
            return None;
        }
        let segments: Vec<&str> = url.path_segments()?.collect();
        return match segments.as_slice() {
            ["document", id] => Some(Route::Document {
                id: decode_segment(id)?,
                token,
                http_prefix_url: None,
            }),
            ["part", id, cid] => Some(Route::Part {
                id: decode_segment(id)?,
                cid: decode_segment(cid)?,
                token,
                http_prefix_url: None,
            }),
            ["partindex", id, idx] => Some(Route::PartIndex {
                id: decode_segment(id)?,
                index: idx.parse().ok()?,
                token,
                http_prefix_url: None,
            }),
            ["remote", id, idx] => Some(Route::Remote {
                id: decode_segment(id)?,
                index: idx.parse().ok()?,
                token,
                http_prefix_url: None,
            }),
            _ => None,
        };
    }

    if matches!(url.scheme(), "http" | "https") && url.host_str().is_some() && url.query().is_none()
    {
        let segments: Vec<&str> = url.path_segments()?.collect();
        let canonical_url = url.as_str().to_owned();
        if segments.len() >= 3 {
            let tail3 = &segments[segments.len() - 3..];
            if tail3[1] == "document" && !tail3[0].is_empty() {
                return Some(Route::Document {
                    id: decode_segment(tail3[2])?,
                    token: decode_segment(tail3[0])?,
                    http_prefix_url: Some(canonical_url),
                });
            }
        }
        if segments.len() >= 4 {
            let tail4 = &segments[segments.len() - 4..];
            if !tail4[0].is_empty() {
                match tail4[1] {
                    "part" => {
                        return Some(Route::Part {
                            id: decode_segment(tail4[2])?,
                            cid: decode_segment(tail4[3])?,
                            token: decode_segment(tail4[0])?,
                            http_prefix_url: Some(canonical_url),
                        });
                    }
                    "partindex" => {
                        return Some(Route::PartIndex {
                            id: decode_segment(tail4[2])?,
                            index: tail4[3].parse().ok()?,
                            token: decode_segment(tail4[0])?,
                            http_prefix_url: Some(canonical_url),
                        });
                    }
                    "remote" => {
                        return Some(Route::Remote {
                            id: decode_segment(tail4[2])?,
                            index: tail4[3].parse().ok()?,
                            token: decode_segment(tail4[0])?,
                            http_prefix_url: Some(canonical_url),
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    None
}

fn wrap_mobile_document(body_html: &str, base_css: &str, dark_mode: bool, csp: &str) -> String {
    let dark_css = body_dark_css(dark_mode);
    let escaped_csp = csp.replace('&', "&amp;").replace('"', "&quot;");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{escaped_csp}\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0, maximum-scale=5.0, user-scalable=yes\"><style>{base_css}{MOBILE_AUTOSIZE_CSS}{dark_css}</style><script>{MOBILE_AUTOSIZE_SCRIPT}</script></head><body><div class=\"mailx-page\">{body_html}</div></body></html>"
    )
}

fn effective_remote_images(policy: RemoteImagePolicy, requested: bool) -> bool {
    match policy {
        RemoteImagePolicy::Never => false,
        RemoteImagePolicy::Automatic => true,
        RemoteImagePolicy::Ask => requested,
    }
}

pub(crate) struct PrepareMobileBodyOptions<'a> {
    pub(crate) load_remote_images: bool,
    pub(crate) origin_prefix: Option<&'a str>,
    pub(crate) dark_mode: bool,
    pub(crate) in_conversation: bool,
}

impl MobileBodyProtocol {
    pub(crate) async fn prepare(
        &self,
        core: &MailxCore,
        settings: &SettingsStore,
        email_id: String,
        options: PrepareMobileBodyOptions<'_>,
    ) -> Result<PreparedMobileBody, AppError> {
        let origin_mode = OriginMode::parse(options.origin_prefix)?;
        let policy = settings
            .get()
            .map(|snap| snap.settings.security.remote_images)
            .unwrap_or_default();
        let allow_remote = effective_remote_images(policy, options.load_remote_images);

        let body_links = core.body_links(email_id.clone(), None).await?;
        let token = Uuid::new_v4().to_string();
        let body_url = origin_mode.resource_url("document", &email_id, None, &token);
        let link_count = body_links.links.len();

        let mut docs = self
            .documents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        prune_body_tokens(
            &mut docs,
            MAX_DOCUMENTS,
            now,
            |doc| doc.expires_at,
            |doc| doc.binding.release_remote_images(),
        );
        docs.insert(
            token.clone(),
            MobileBodyDocument {
                binding: BodySource::from(body_links.binding),
                origin_mode,
                load_remote_images: allow_remote,
                dark_mode: options.dark_mode,
                in_conversation: options.in_conversation,
                expires_at: now + BODY_TOKEN_LIFETIME,
            },
        );
        Ok(PreparedMobileBody {
            token,
            email_id,
            body_url,
            link_count,
            load_remote_images: allow_remote,
        })
    }

    pub(crate) fn release(&self, token: &str) {
        let mut docs = self
            .documents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(doc) = docs.remove(token) {
            doc.binding.release_remote_images();
        }
    }

    pub(crate) fn revoke_remote_images(&self) {
        let mut docs = self
            .documents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for doc in docs.values_mut() {
            doc.load_remote_images = false;
            doc.binding.release_remote_images();
        }
    }

    pub(crate) fn revoke_account(&self, account_id: &str) {
        let mut docs = self
            .documents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        docs.retain(|_, doc| {
            if doc.binding.account_id() == account_id {
                doc.binding.release_remote_images();
                false
            } else {
                true
            }
        });
    }

    pub(crate) fn release_all(&self) {
        let mut docs = self
            .documents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (_, doc) in docs.drain() {
            doc.binding.release_remote_images();
        }
    }

    fn lookup(
        &self,
        id: &str,
        token: &str,
        http_prefix_url: Option<&str>,
    ) -> Option<MobileBodyDocument> {
        let mut docs = self
            .documents
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let doc = docs.get(token)?;
        if Instant::now() >= doc.expires_at {
            if let Some(expired) = docs.remove(token) {
                expired.binding.release_remote_images();
            }
            return None;
        }
        if doc.binding.email_id() != id {
            return None;
        }
        match (&doc.origin_mode, http_prefix_url) {
            (OriginMode::CustomScheme, None) => {}
            (OriginMode::HttpPrefix { .. }, Some(url)) => {
                let expected_prefix = format!("{}/", doc.origin_mode.scoped_prefix(token)?);
                if !url.starts_with(&expected_prefix) {
                    return None;
                }
            }
            _ => return None,
        }
        Some(doc.clone())
    }

    pub(crate) async fn resolve_link(
        &self,
        core: &MailxCore,
        email_id: &str,
        token: &str,
        index: usize,
    ) -> Result<String, AppError> {
        let doc = {
            let mut docs = self
                .documents
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let doc = docs
                .get(token)
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
            if Instant::now() >= doc.expires_at {
                if let Some(expired) = docs.remove(token) {
                    expired.binding.release_remote_images();
                }
                return Err(AppError::new(ErrorCode::NotFound));
            }
            if doc.binding.email_id() != email_id {
                return Err(AppError::new(ErrorCode::NotFound));
            }
            doc.clone()
        };
        let url = doc.binding.link(core, index).await?;
        if !render::is_allowed_link(&url) {
            return Err(AppError::new(ErrorCode::Forbidden));
        }
        Ok(url)
    }

    pub(crate) async fn fetch(
        &self,
        core: &MailxCore,
        settings: &SettingsStore,
        raw_url: &str,
    ) -> MailxBodyResponse {
        let Some(route) = parse_route(raw_url) else {
            return MailxBodyResponse::not_found();
        };
        match route {
            Route::Document {
                id,
                token,
                http_prefix_url,
            } => {
                let Some(doc) = self.lookup(&id, &token, http_prefix_url.as_deref()) else {
                    return MailxBodyResponse::not_found();
                };
                let Ok(body_html) = doc.binding.document(core).await else {
                    return MailxBodyResponse::not_found();
                };
                let snapshot = settings.get().ok();
                let locale = snapshot
                    .as_ref()
                    .map(|snap| snap.effective_locale)
                    .unwrap_or_default();
                let fold_quoted_replies = snapshot
                    .as_ref()
                    .map(|snap| {
                        snap.settings
                            .appearance
                            .fold_quoted_replies
                            .should_fold(doc.in_conversation)
                    })
                    .unwrap_or(true);
                let body_html =
                    if fold_quoted_replies && matches!(doc.binding, BodySource::Email(_)) {
                        render::fold_quotes(&body_html, locale.quoted_text_label())
                    } else {
                        body_html
                    };
                // Mobile autosize script does not expose an image-save action yet.
                let body_html = doc
                    .binding
                    .explain_oversized_images(core, body_html, locale, false)
                    .await;
                let body_html = render::prepare_autosize_html(&body_html);
                let policy = snapshot
                    .as_ref()
                    .map(|snap| snap.settings.security.remote_images)
                    .unwrap_or_default();
                let allow_remote = policy != RemoteImagePolicy::Never && doc.load_remote_images;
                let origin_mode = doc.origin_mode.clone();
                let resolve = |binding: ResourceBinding<'_>| match binding {
                    ResourceBinding::Part { content_id } => {
                        Some(origin_mode.resource_url("part", &id, Some(content_id), &token))
                    }
                    ResourceBinding::PartIndex { index } => {
                        let idx = index.to_string();
                        Some(origin_mode.resource_url("partindex", &id, Some(&idx), &token))
                    }
                    ResourceBinding::Remote { index } if allow_remote => {
                        let idx = index.to_string();
                        Some(origin_mode.resource_url("remote", &id, Some(&idx), &token))
                    }
                    ResourceBinding::Remote { .. } => None,
                    ResourceBinding::Link { index } => {
                        let idx = index.to_string();
                        Some(origin_mode.resource_url("link", &id, Some(&idx), &token))
                    }
                    ResourceBinding::Action { .. } => None,
                };
                let bound = match origin_mode.scoped_prefix(&token) {
                    Some(prefix) => {
                        render::bind_resources_with_prefix(&body_html, &prefix, resolve)
                    }
                    None => render::bind_resources(&body_html, resolve),
                };
                let base_css = snapshot
                    .as_ref()
                    .map(|snap| mailx_core::mail_body_css(&snap.settings.appearance))
                    .unwrap_or_else(|| mailx_core::mail_body_css(&Default::default()));
                let csp = doc.origin_mode.document_csp();
                let full_html = wrap_mobile_document(&bound, &base_css, doc.dark_mode, &csp);
                MailxBodyResponse::from_parts(
                    200,
                    "text/html; charset=utf-8",
                    &csp,
                    full_html.into_bytes(),
                )
            }
            Route::Part {
                id,
                cid,
                token,
                http_prefix_url,
            } => {
                let Some(doc) = self.lookup(&id, &token, http_prefix_url.as_deref()) else {
                    return MailxBodyResponse::not_found();
                };
                match doc.binding.part(core, cid).await {
                    Ok(image) => MailxBodyResponse::from_parts(
                        200,
                        &image.mime_type,
                        RESOURCE_CSP,
                        image.bytes,
                    ),
                    Err(_) => MailxBodyResponse::not_found(),
                }
            }
            Route::PartIndex {
                id,
                index,
                token,
                http_prefix_url,
            } => {
                let Some(doc) = self.lookup(&id, &token, http_prefix_url.as_deref()) else {
                    return MailxBodyResponse::not_found();
                };
                match doc.binding.part_index(core, index).await {
                    Ok(image) => MailxBodyResponse::from_parts(
                        200,
                        &image.mime_type,
                        RESOURCE_CSP,
                        image.bytes,
                    ),
                    Err(_) => MailxBodyResponse::not_found(),
                }
            }
            Route::Remote {
                id,
                index,
                token,
                http_prefix_url,
            } => {
                let Some(doc) = self.lookup(&id, &token, http_prefix_url.as_deref()) else {
                    return MailxBodyResponse::not_found();
                };
                let policy = settings
                    .get()
                    .map(|snap| snap.settings.security.remote_images)
                    .unwrap_or_default();
                if policy == RemoteImagePolicy::Never || !doc.load_remote_images {
                    return MailxBodyResponse::not_found();
                }
                let Ok(email_binding) = doc.binding.email() else {
                    return MailxBodyResponse::not_found();
                };
                match core.body_remote_image(email_binding, index).await {
                    Ok(image) => MailxBodyResponse::from_parts(
                        200,
                        &image.mime_type,
                        RESOURCE_CSP,
                        image.bytes,
                    ),
                    Err(_) => MailxBodyResponse::not_found(),
                }
            }
        }
    }
}
