//! Isolated, read-only body resources. Protocol GET can request confirmation but
//! never opens an external application; only the trusted command can do that.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Instant,
};

use base64::Engine;

#[cfg(test)]
use mailx_core::mail::DARK_BODY_CSS as DARK_CSS;
use mailx_core::{
    AppError, AppearanceSettings, DetectedActionItem, ErrorCode, LOCAL_SENT_PREFIX, MailxCore,
    TranslationComparisonStyle,
    mail::{
        BODY_TOKEN_LIFETIME, BodySource, action_detect, prune_body_tokens,
        render::{self, EmbeddedImage, ResourceBinding},
        render_body_css,
    },
    translate,
};
use serde::{Deserialize, Serialize};
use tauri::{
    Url,
    http::{Method, Request, Response, StatusCode},
};
use uuid::Uuid;

const MAX_DOCUMENTS: usize = 128;
const MAX_PRINT_JOBS: usize = 32;
const MAX_PRINT_DOCUMENTS: usize = MAX_PRINT_JOBS * mailx_core::mail::print::MAX_PRINT_MESSAGES;
pub(crate) const LINK_EVENT: &str = "mailx://link-request";
pub(crate) const ACTION_ITEM_EVENT: &str = "mailx://action-item-request";
/// The origin body frames load from. wry hands the handler a request rewritten
/// to `mailx-body://localhost` on every platform, so bound URLs must come from
/// here rather than from the request.
pub(crate) const BODY_ORIGIN: &str = if cfg!(target_os = "windows") {
    "http://mailx-body.localhost"
} else {
    "mailx-body://localhost"
};

/// Pages allowed to embed body resources: this build's own app origins. Fixed
/// rather than read from the embedding window per request, because a failed or
/// unexpected lookup turned into `frame-ancestors 'none'` and WebView2 replaced
/// the body with a "refused to connect" error page.
pub(crate) const FRAME_ANCESTORS: &str = if cfg!(debug_assertions) {
    "tauri://localhost http://tauri.localhost http://localhost:5173"
} else {
    "tauri://localhost http://tauri.localhost"
};

pub(crate) fn register(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    use tauri::{Emitter, EventTarget, Manager};
    builder
        .manage(Arc::new(BodyProtocol::default()))
        .register_asynchronous_uri_scheme_protocol("mailx-body", |context, request, responder| {
            let app = context.app_handle().clone();
            let label = context.webview_label().to_owned();
            let protocol = app.state::<Arc<BodyProtocol>>().inner().clone();
            let origin = FRAME_ANCESTORS;
            let reply_app = app.clone();
            tauri::async_runtime::spawn(async move {
                // The work runs as its own task so that a panic in it still
                // answers the frame: an unanswered request leaves a blank
                // body, a 404 lets the reader retry and then explain.
                let work = tauri::async_runtime::spawn(async move {
                    let parsed_route = parse_route(&request.uri().to_string());
                    let authorized = parsed_route
                        .as_ref()
                        .is_some_and(|(r, _)| protocol.authorize_window_route(&label, r));
                    let mut core = authorized
                        .then(|| app.try_state::<crate::state::DesktopState>())
                        .flatten()
                        .and_then(|state| state.core().ok());
                    if matches!(parsed_route, Some((Route::Document { .. }, _)))
                        && let Some(state) = app.try_state::<crate::state::DesktopState>()
                        && let Ok(snapshot) = state.settings(|store| store.get()).await
                    {
                        protocol.set_appearance(snapshot.settings.appearance);
                        protocol.set_locale(snapshot.effective_locale);
                        protocol
                            .set_detect_action_items(snapshot.settings.mail.detect_action_items);
                    }
                    if let Some((Route::Remote { id, token, .. }, _)) = parsed_route {
                        let allowed =
                            if let Some(state) = app.try_state::<crate::state::DesktopState>() {
                                state
                                    .settings(|store| store.get())
                                    .await
                                    .is_ok_and(|snapshot| {
                                        protocol.permits_remote_request(
                                            &request.uri().to_string(),
                                            snapshot.settings.security.remote_images,
                                        )
                                    })
                            } else {
                                false
                            };
                        if !allowed {
                            if label == "main" {
                                protocol.record_subresource_hit(&id, &token);
                            }
                            core = None;
                        }
                    }
                    match core {
                        Some(core) => protocol.serve(&core, request, origin).await,
                        None => (not_found(origin), None),
                    }
                });
                let (reply, event) = work.await.unwrap_or_else(|_| (not_found(origin), None));
                let app = reply_app;
                if let Some(event) = event {
                    match event {
                        ProtocolEvent::Link(link) => {
                            let _ =
                                app.emit_to(EventTarget::webview_window("main"), LINK_EVENT, link);
                        }
                        ProtocolEvent::Action(action) => {
                            let _ = app.emit_to(
                                EventTarget::webview_window("main"),
                                ACTION_ITEM_EVENT,
                                action,
                            );
                        }
                    }
                }
                responder.respond(reply);
            });
        })
}

/// Cancel before WebKit commits a custom-scheme subframe navigation. WebView2
/// can also reach this hook; its subframe protocol fallback remains a 204.
pub(crate) fn navigation(app: &tauri::AppHandle, url: &Url) -> bool {
    use tauri::{Emitter, EventTarget, Manager};
    let Some((route, _)) = parse_route(url.as_str()) else {
        return true;
    };
    match route {
        Route::Link { id, index, token } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let protocol = app.state::<std::sync::Arc<BodyProtocol>>();
                let Some(core) = app
                    .try_state::<crate::state::DesktopState>()
                    .and_then(|s| s.core().ok())
                else {
                    return;
                };
                if let Ok(document) = protocol.resolve(&id, &token)
                    && let Ok(event) = protocol.prepare_link(&core, document, id, index).await
                {
                    let _ = app.emit_to(EventTarget::webview_window("main"), LINK_EVENT, event);
                }
            });
            false
        }
        Route::Action { id, index, token } => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let protocol = app.state::<std::sync::Arc<BodyProtocol>>();
                if !protocol.numbered_links
                    && let Ok(event) = protocol.prepare_action(&id, &token, index)
                {
                    let _ = app.emit_to(
                        EventTarget::webview_window("main"),
                        ACTION_ITEM_EVENT,
                        event,
                    );
                }
            });
            false
        }
        _ => true,
    }
}

#[derive(Clone)]
struct Document {
    token: String,
    binding: BodySource,
    expires_at: Instant,
    remote_images: bool,
    explicit_images: bool,
    /// Translated variant of a received message: validated target language and
    /// the quote setting it was prepared with. Never set for drafts.
    translation: Option<(String, bool)>,
    /// L1 action items bound strictly to this document's lifetime.
    actions: Arc<Mutex<Vec<DetectedActionItem>>>,
    /// Whether the latest request for the document itself was served. An
    /// iframe also fires `load` for a WebView error page, so the UI asks this
    /// to tell them apart. Each request clears it first, so a reused token
    /// whose reload fails is not reported as delivered.
    delivered: Arc<AtomicBool>,
    /// Number of image resource slots (`part`, `partindex`, permitted `remote`)
    /// bound when serving the latest document HTML. Counts only — never URLs.
    bound_image_slots: Arc<AtomicU32>,
    /// Number of image subresource requests (`Route::Part`, `Route::PartIndex`,
    /// `Route::Remote`) that actually reached this protocol handler for this document.
    subresource_hits: Arc<AtomicU32>,
}

#[derive(Clone)]
struct PrintJob {
    html: String,
    image_scope: String,
    script_sha256: &'static str,
    members: Vec<(String, String)>,
    openpgp_guards: Vec<mailx_core::OpenPgpLiveGuard>,
    account_ids: Vec<String>,
    expires_at: Instant,
}

#[derive(Clone)]
struct Confirmation {
    document: Document,
    index: usize,
    url: String,
}

pub(crate) struct BodyProtocol {
    numbered_links: bool,
    appearance: Mutex<AppearanceSettings>,
    /// Language of host-generated text in reader documents (quote fold label).
    locale: Mutex<mailx_core::SupportedLocale>,
    detect_action_items: Mutex<bool>,
    webview_runtime: Mutex<crate::webview_runtime::WebViewRuntimeStatus>,
    documents: Mutex<HashMap<String, Document>>,
    print_documents: Mutex<HashMap<String, Document>>,
    print_jobs: Mutex<HashMap<String, PrintJob>>,
    confirmations: Mutex<HashMap<String, Confirmation>>,
}

impl Default for BodyProtocol {
    fn default() -> Self {
        // Native navigation cancellation keeps WKWebView/WebKitGTK frames intact.
        // WebView2 also retains its document for the protocol's 204 fallback.
        Self::new(false)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BodyLinks {
    pub document_token: String,
    pub links: Vec<ListedLink>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreparedBody {
    pub document_token: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hydrate_images: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_webview_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BodySubresourceStatus {
    pub bound_image_slots: u32,
    pub subresource_hits: u32,
    pub hydrate_images: bool,
    pub reactive_fallback_allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_webview_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HydratedBodyImage {
    pub mime_type: String,
    pub data_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListedLink {
    pub email_id: String,
    pub index: usize,
    pub url: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkRequest {
    pub email_id: String,
    pub index: usize,
    pub url: String,
    pub document_token: String,
    pub request_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ActionItemRequest {
    pub email_id: String,
    pub index: usize,
    pub document_token: String,
    pub request_id: String,
    pub item: DetectedActionItem,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DocumentActions {
    pub document_token: String,
    pub items: Vec<DetectedActionItem>,
}

pub(crate) enum ProtocolEvent {
    Link(LinkRequest),
    Action(ActionItemRequest),
}

#[cfg(test)]
impl ProtocolEvent {
    fn into_link(self) -> Option<LinkRequest> {
        match self {
            Self::Link(link) => Some(link),
            Self::Action(_) => None,
        }
    }
}

fn not_found(origin: &str) -> Response<Vec<u8>> {
    response(
        StatusCode::NOT_FOUND,
        "text/plain; charset=utf-8",
        vec![],
        origin,
        None,
        None,
    )
}

/// Progressive-enhancement CSS for auto-sized conversation cards. Keeps vertical
/// scrolling enabled in the document stylesheet by default until the host script
/// toggles `.mailx-autosize-active` after parent ACK; the parent frame pairs this
/// with `scrolling="no"` while un-clamped and un-timed-out (and reverts to a
/// scrollable 400px box after the 1.5s ACK timeout or removes `scrolling="no"`
/// when clamped at 16000px). Keeping `overflow:hidden` on `html`/`body` (and
/// enabling horizontal scroll on `.mailx-page.mailx-wide` only when content
/// actually overflows horizontally) avoids creating a subframe scroll layer that
/// traps trackpad wheel scrolling in macOS WKWebView.
const AUTOSIZE_CSS: &str = "html:root,html:root>body{height:auto!important;min-height:0!important}.mailx-page{display:flow-root!important;min-height:0;padding:6px 16px 8px}.mailx-body{display:flow-root;min-height:0;margin:-6px -16px -8px;padding:6px 16px 8px}html.mailx-autosize-active,html.mailx-autosize-active body{overflow:hidden}html.mailx-autosize-active .mailx-page.mailx-wide{overflow-x:auto;overflow-y:hidden;overscroll-behavior-y:auto}html.mailx-autosize-clamped,html.mailx-autosize-clamped body{overflow:auto}";

/// Static host-only height, scale-to-fit & focus reporter placed in `<head>`
/// before any untrusted HTML parses. Caches native prototype getters/methods up
/// front to resist DOM clobbering, never reads or sends the document token,
/// scales moderately wide fixed-width layouts (`<= 1.5x` available content
/// width after subtracting `html`/`body` horizontal box chrome) to fit cleanly
/// without horizontal scrollbars (falling back to `.mailx-wide` above `1.5x` or
/// if percentage-width content keeps widening on rescale; every rescale step
/// runs inside one `measure()`, so only the settled height is reported and
/// interim heights cannot toggle the reading pane scrollbar, whose width change
/// would restart the steps forever), toggles
/// `.mailx-autosize-active` only after the trusted parent acknowledges receipt
/// (`mailx:body-height-ack`), forces a paint-only compositing flush on
/// ACK/resize so macOS WKWebView immediately rasterizes filtered/scaled
/// subframes while slow remote images are still loading, responds to parent
/// `mailx:body-height-probe` on load, notifies parent on pointer release/focus
/// (`mailx:body-focus`, deferring primary pointerdown until release so card
/// activation banners never shift link targets mid-click), and switches back
/// to `.mailx-autosize-clamped` above 16000px or when parent requests
/// `overflow:'auto'`. Paired with `display:flow-root!important` on `.mailx-page`
/// so floated layout tables (`<table align="left">`) stay inside the measured
/// root box instead of collapsing and flip-flopping via `html.scrollHeight`.
/// Scaled or not, the height adds the vertical padding, border and margin of
/// the document's own `html`/`body` from computed styles: message CSS often
/// pads `body`, and reading that through `html.scrollHeight` only works once
/// the frame is already too short, which made the report depend on the frame's
/// current height and flip-flop with the reading pane scrollbar.
pub(crate) const AUTOSIZE_SCRIPT: &str = "(function(){var MAX=16000,MAX_SCALE_RATIO=1.5;var doc=document;var parentWin=window.parent;var bodyDesc=Object.getOwnPropertyDescriptor(Document.prototype,'body')||(typeof HTMLDocument!=='undefined'?Object.getOwnPropertyDescriptor(HTMLDocument.prototype,'body'):null);var docElDesc=Object.getOwnPropertyDescriptor(Document.prototype,'documentElement');var styleDesc=typeof HTMLElement!=='undefined'?Object.getOwnPropertyDescriptor(HTMLElement.prototype,'style'):null;var btnDesc=typeof MouseEvent!=='undefined'?Object.getOwnPropertyDescriptor(MouseEvent.prototype,'button'):null;var addEvt=EventTarget.prototype.addEventListener;var getRect=Element.prototype.getBoundingClientRect;var clsAdd=DOMTokenList.prototype.add;var clsRm=DOMTokenList.prototype.remove;var RO=window.ResizeObserver;var rAF=window.requestAnimationFrame;var post=parentWin&&typeof parentWin.postMessage==='function'?parentWin.postMessage.bind(parentWin):null;if(!post||!bodyDesc||!bodyDesc.get||!docElDesc||!docElDesc.get)return;var lastH=-1,lastClamped=null,parentAllowsHide=false,scheduled=false,flushing=false,lastViewW=-1,lastAvailW=-1,scaledNatW=0,scaleSteps=0,scaleBlocked=false;function getBody(){return bodyDesc.get.call(doc);}function getDocEl(){return docElDesc.get.call(doc);}function getStyle(el){return el&&(styleDesc&&styleDesc.get?styleDesc.get.call(el):el.style);}var getCompStyle=window.getComputedStyle;function boxChrome(el,baseW){if(!getCompStyle)return 0;var cs=getCompStyle.call(window,el);if(!cs)return 0;var v=function(k){var s=cs[k];if(typeof s!=='string')return 0;var n=parseFloat(s);if(!(n>0))return 0;return s.indexOf('%')>0?n*baseW/100:n;};return v('marginTop')+v('borderTopWidth')+v('paddingTop')+v('paddingBottom')+v('borderBottomWidth')+v('marginBottom');}function boxChromeX(el,baseW){if(!getCompStyle)return 0;var cs=getCompStyle.call(window,el);if(!cs)return 0;var v=function(k){var s=cs[k];if(typeof s!=='string')return 0;var n=parseFloat(s);if(!(n>0))return 0;return s.indexOf('%')>0?n*baseW/100:n;};return v('marginLeft')+v('borderLeftWidth')+v('paddingLeft')+v('paddingRight')+v('borderRightWidth')+v('marginRight');}function clearScale(root){if(scaledNatW===0)return;scaledNatW=0;var st=getStyle(root);if(st){st.width='';st.transform='';st.transformOrigin='';}}function applyScale(root,natW,viewW){var s=viewW/natW;scaledNatW=natW;var st=getStyle(root);if(st){st.width=natW+'px';st.transformOrigin='0 0';st.transform='scale('+s+')';}}function applyOverflow(){var de=getDocEl();var cl=de&&de.classList;if(!cl)return;if(parentAllowsHide&&!lastClamped){clsRm.call(cl,'mailx-autosize-clamped');clsAdd.call(cl,'mailx-autosize-active');}else if(lastClamped||!parentAllowsHide){clsRm.call(cl,'mailx-autosize-active');clsAdd.call(cl,'mailx-autosize-clamped');}}function flushPaint(){if(flushing)return;flushing=true;var step1=function(){var st=getStyle(getBody());if(!st){flushing=false;return;}st.opacity='0.9999';var step2=function(){var st2=getStyle(getBody());if(st2)st2.opacity='';flushing=false;};if(typeof rAF==='function')rAF(step2);else setTimeout(step2,16);};if(typeof rAF==='function')rAF(step1);else setTimeout(step1,16);}function measure(force){scheduled=false;var b=getBody(),de=getDocEl();if(!b||!de)return;var root=b.firstElementChild;if(!root)return;var viewW=de.clientWidth||b.clientWidth||0;var availW=Math.max(0,viewW-boxChromeX(b,viewW)-boxChromeX(de,viewW));if(availW>0&&(viewW!==lastViewW||availW!==lastAvailW)){lastViewW=viewW;lastAvailW=availW;scaleSteps=0;scaleBlocked=false;clearScale(root);}else if(availW===0&&scaledNatW>0){lastViewW=viewW;lastAvailW=0;scaleSteps=0;scaleBlocked=false;clearScale(root);}while(!scaleBlocked){var sw=root.scrollWidth||0;if(scaledNatW>0){if(sw<=scaledNatW+1)break;if(scaleSteps<3&&availW>0&&sw<=availW*MAX_SCALE_RATIO){scaleSteps++;applyScale(root,sw,availW);}else{scaleBlocked=true;clearScale(root);}}else{if(!(availW>0&&sw>availW+2&&sw<=availW*MAX_SCALE_RATIO))break;scaleSteps=1;applyScale(root,sw,availW);}}var wide=scaledNatW===0&&(root.scrollWidth>root.clientWidth+1);if(root.classList){if(wide)clsAdd.call(root.classList,'mailx-wide');else clsRm.call(root.classList,'mailx-wide');}var rectH=getRect.call(root).height||0;var h=rectH;if(scaledNatW===0){var rootH=root.scrollHeight||0;var sbH=wide?Math.max(0,(root.offsetHeight||0)-(root.clientHeight||0)):0;h=Math.max(rectH,rootH+sbH);}h+=boxChrome(b,viewW)+boxChrome(de,viewW);if(scaledNatW===0&&de.scrollHeight>de.clientHeight)h=Math.max(h,de.scrollHeight);h=Math.ceil(h);var clamped=h>MAX;var reported=clamped?MAX:h;if(force||reported!==lastH||clamped!==lastClamped){lastH=reported;lastClamped=clamped;applyOverflow();post({type:'mailx:body-height',height:reported,clamped:clamped},'*');}}function schedule(){if(scheduled)return;scheduled=true;if(typeof rAF==='function')rAF(function(){measure(false);});else setTimeout(function(){measure(false);},16);}function onResize(){schedule();flushPaint();}var pDown=false;function notifyFocus(){post({type:'mailx:body-focus'},'*');}function clearPDown(){pDown=false;}function flushFocus(){if(!pDown)return;pDown=false;setTimeout(notifyFocus,0);}function onPDown(ev){var b=ev&&btnDesc&&btnDesc.get?btnDesc.get.call(ev):0;if(b===0||b===1)pDown=true;else if(b===2)notifyFocus();}function onWinFocus(){if(!pDown)notifyFocus();}function onMsg(ev){if(!ev||ev.source!==parentWin||!ev.data||typeof ev.data!=='object')return;if(ev.data.type==='mailx:body-height-ack'){parentAllowsHide=ev.data.overflow==='hidden';applyOverflow();flushPaint();}else if(ev.data.type==='mailx:body-height-probe'){measure(true);}}function start(){var b=getBody(),de=getDocEl();if(!b||!de)return;var root=b.firstElementChild;if(!root)return;addEvt.call(window,'message',onMsg);addEvt.call(window,'resize',onResize);addEvt.call(doc,'pointerdown',onPDown,true);addEvt.call(window,'pointerup',flushFocus,true);addEvt.call(doc,'pointercancel',clearPDown,true);addEvt.call(window,'blur',clearPDown);addEvt.call(window,'focus',onWinFocus);if(typeof RO==='function')new RO(schedule).observe(root);addEvt.call(doc,'toggle',schedule,true);addEvt.call(doc,'load',schedule,true);addEvt.call(doc,'error',schedule,true);addEvt.call(window,'load',schedule);measure(true);}if(doc.readyState==='loading')addEvt.call(doc,'DOMContentLoaded',start,{once:true});else start();})();";

pub(crate) fn autosize_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| render::csp_sha256_hash(AUTOSIZE_SCRIPT))
}

const BODY_THEME_SCRIPT: &str = include_str!("body_protocol/theme.js");

fn body_theme_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| render::csp_sha256_hash(BODY_THEME_SCRIPT))
}

/// Static host-only body context-menu, inline image lightbox, and navigation
/// interceptor placed in `<head>` before any untrusted HTML parses. Caches
/// native prototype getters/methods up front to resist DOM clobbering, never
/// reads or sends the document token, email ID, or external image URLs,
/// intercepts `contextmenu` across the entire body frame so MailX renders its
/// unified menu, intercepts primary, Cmd/Ctrl, and middle clicks on bound
/// `/link/` and `/action/` anchors (`mailx:body-link-click`) so opening links
/// never waits on slow remote image `onload` or aborts subframe loading,
/// intercepts primary clicks on non-link `>= 64x64` bound or
/// inline `data:` body images to open the host lightbox, reports a click, Enter
/// or Space on the notice of an oversized embedded image
/// (`mailx:body-image-save`), forwards mouse Back/Forward buttons
/// (`mailx:body-navigate`) and whitelisted navigation or single-key shortcuts
/// (`mailx:body-key`), handles `mailx:body-select-all`
/// from the trusted parent, and notifies the parent to dismiss an open menu on
/// primary pointerdown, Escape, or scroll.
pub(crate) const LINK_MENU_SCRIPT: &str = "(function(){var doc=document;var win=window;var parentWin=win.parent;var post=parentWin&&typeof parentWin.postMessage==='function'?parentWin.postMessage.bind(parentWin):null;var addEvt=EventTarget.prototype.addEventListener;var prevent=Event.prototype.preventDefault;var closest=Element.prototype.closest;var getAttr=Element.prototype.getAttribute;var setAttr=Element.prototype.setAttribute;var getRect=Element.prototype.getBoundingClientRect;var qsa=Document.prototype.querySelectorAll;var qs=Document.prototype.querySelector;var clsAdd=DOMTokenList.prototype.add;var clsRm=DOMTokenList.prototype.remove;var WM=typeof WeakMap==='function'?WeakMap:null;var hydratedDescs=WM?new WM():null;var slotByEl=WM?new WM():null;var slotEls=[];var MAX_HYDRATE_SLOTS=200;var getSel=typeof win.getSelection==='function'?win.getSelection.bind(win):null;var selToStr=typeof Selection!=='undefined'&&Selection.prototype&&typeof Selection.prototype.toString==='function'?Selection.prototype.toString:null;var selRmAll=typeof Selection!=='undefined'&&Selection.prototype&&typeof Selection.prototype.removeAllRanges==='function'?Selection.prototype.removeAllRanges:null;var selAllCh=typeof Selection!=='undefined'&&Selection.prototype&&typeof Selection.prototype.selectAllChildren==='function'?Selection.prototype.selectAllChildren:null;var URLCtor=win.URL;var bodyDesc=Object.getOwnPropertyDescriptor(Document.prototype,'body')||(typeof HTMLDocument!=='undefined'?Object.getOwnPropertyDescriptor(HTMLDocument.prototype,'body'):null);var targetDesc=Object.getOwnPropertyDescriptor(Event.prototype,'target');var defPrevDesc=Object.getOwnPropertyDescriptor(Event.prototype,'defaultPrevented');var nodeTypeDesc=Object.getOwnPropertyDescriptor(Node.prototype,'nodeType');var parentElDesc=Object.getOwnPropertyDescriptor(Node.prototype,'parentElement');var tagDesc=Object.getOwnPropertyDescriptor(Element.prototype,'tagName');var clientXDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'clientX');var clientYDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'clientY');var buttonDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'button');var metaDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'metaKey');var ctrlDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'ctrlKey');var shiftDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'shiftKey');var altDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'altKey');var keyDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'key');var kMetaDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'metaKey');var kCtrlDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'ctrlKey');var kShiftDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'shiftKey');var kAltDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'altKey');var kCompDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'isComposing');var kCodeDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'keyCode');var kRepeatDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'repeat');var imgCompDesc=typeof HTMLImageElement!=='undefined'?Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'complete'):null;var imgNatWDesc=typeof HTMLImageElement!=='undefined'?Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'naturalWidth'):null;var imgNatHDesc=typeof HTMLImageElement!=='undefined'?Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'naturalHeight'):null;if(!post||!addEvt||!prevent||!closest||!getAttr||!setAttr||!getRect||!URLCtor||!targetDesc||!targetDesc.get||!nodeTypeDesc||!nodeTypeDesc.get||!parentElDesc||!parentElDesc.get)return;function dismiss(){try{post({type:'mailx:body-dismiss-menu'},'*');}catch(_){}}function parseBodyOrigin(u){return (u.protocol==='mailx-body:'&&u.hostname==='localhost')||(u.protocol==='http:'&&u.hostname==='mailx-body.localhost');}function parseNonNegInt(raw){if(!raw||!/^(0|[1-9]\\d*)$/.test(raw))return null;var n=Number(raw);return Number.isSafeInteger(n)&&n>=0?n:null;}function parseImgDesc(img){if(!img)return null;var comp=imgCompDesc&&imgCompDesc.get?imgCompDesc.get.call(img):true;var nw=imgNatWDesc&&imgNatWDesc.get?imgNatWDesc.get.call(img):0;var nh=imgNatHDesc&&imgNatHDesc.get?imgNatHDesc.get.call(img):0;var loaded=Boolean(comp&&nw>0&&nh>0);var alt=(getAttr.call(img,'alt')||'').slice(0,200);var saved=hydratedDescs?hydratedDescs.get(img):null;if(saved){return saved.kind==='part'?{kind:'part',cid:saved.cid,alt:alt,loaded:loaded,nw:nw,nh:nh}:{kind:saved.kind,index:saved.index,alt:alt,loaded:loaded,nw:nw,nh:nh};}var src=getAttr.call(img,'src');if(!src)return null;if(src.indexOf('data:image/')===0){var di=parseNonNegInt(getAttr.call(img,'data-inline-image'));if(di===null)return null;return {kind:'data',index:di,alt:alt,loaded:loaded,nw:nw,nh:nh};}var u;try{u=new URLCtor(src);}catch(_){return null;}if(!parseBodyOrigin(u))return null;var parts=u.pathname.split('/');if(parts.length!==4)return null;if(parts[1]==='part'){if(!parts[3])return null;try{return {kind:'part',cid:decodeURIComponent(parts[3]),alt:alt,loaded:loaded,nw:nw,nh:nh};}catch(_){return null;}}if(parts[1]==='partindex'||parts[1]==='remote'){var idx=parseNonNegInt(parts[3]);if(idx===null)return null;return {kind:parts[1]==='partindex'?'partIndex':'remote',index:idx,alt:alt,loaded:loaded,nw:nw,nh:nh};}return null;}function toGalleryItem(d){return d.kind==='part'?{kind:'part',cid:d.cid,alt:d.alt}:{kind:d.kind,index:d.index,alt:d.alt};}function toHydrateSource(d){if(!d||d.kind==='data')return null;return d.kind==='part'?{kind:'part',cid:d.cid}:{kind:d.kind,index:d.index};}function registerHydrateSlot(img,d){var srcObj=toHydrateSource(d);if(!srcObj)return null;if(slotByEl&&slotByEl.has(img))return {slotId:slotByEl.get(img),source:srcObj};if(slotEls.length>=MAX_HYDRATE_SLOTS)return null;var slotId=slotEls.length;slotEls.push(img);if(slotByEl)slotByEl.set(img,slotId);if(hydratedDescs)hydratedDescs.set(img,srcObj);return {slotId:slotId,source:srcObj};}function collectHydrateSlots(){var out=[];if(!qsa)return out;var list=qsa.call(doc,'img[src]');for(var i=0;i<list.length&&out.length<MAX_HYDRATE_SLOTS;i++){var img=list[i];var d=parseImgDesc(img);if(!d||d.kind==='data'||d.loaded)continue;var reg=registerHydrateSlot(img,d);if(reg)out.push(reg);}return out;}function parseZoomable(img){if(!img)return null;if(closest.call(img,'a[href],summary'))return null;var d=parseImgDesc(img);if(!d||!d.loaded||d.nw<64||d.nh<64)return null;var r=getRect.call(img);if(r.width<48||r.height<48)return null;return toGalleryItem(d);}function buildGallery(targetImg,targetItem){var items=[];var activeIndex=0;var found=false;var list=qsa?qsa.call(doc,'img[src]'):[targetImg];for(var i=0;i<list.length&&items.length<50;i++){var item=list[i]===targetImg?targetItem:parseZoomable(list[i]);if(!item)continue;if(list[i]===targetImg){activeIndex=items.length;found=true;}items.push(item);}if(!found){if(items.length>=50)items[49]=targetItem;else items.push(targetItem);activeIndex=items.length-1;}return {items:items,activeIndex:activeIndex};}function parseLink(a){if(!a)return null;var href=getAttr.call(a,'href');if(!href)return null;var u;try{u=new URLCtor(href);}catch(_){return null;}if(!parseBodyOrigin(u))return null;var parts=u.pathname.split('/');if(parts.length!==4||(parts[1]!=='link'&&parts[1]!=='action'))return null;var idx=parseNonNegInt(parts[3]);if(idx===null)return null;return {kind:parts[1],index:idx};}function parseOversized(el){var o=el?closest.call(el,'[data-oversized-cid],[data-oversized-part]'):null;if(!o)return null;var cid=getAttr.call(o,'data-oversized-cid');if(cid)return {el:o,kind:'part',cid:cid};var idx=parseNonNegInt(getAttr.call(o,'data-oversized-part'));return idx===null?null:{el:o,kind:'partIndex',index:idx};}function saveOversized(ev,el,repeated){var o=parseOversized(el);if(!o||getAttr.call(o.el,'role')!=='button')return false;prevent.call(ev);if(!repeated)post({type:'mailx:body-image-save',source:toHydrateSource(o)},'*');return true;}function markZoomable(img){if(!img||!img.classList)return;if(parseZoomable(img))clsAdd.call(img.classList,'mailx-zoomable');else clsRm.call(img.classList,'mailx-zoomable');}function scanImages(){try{if(!qsa)return;var list=qsa.call(doc,'img[src]');for(var i=0;i<list.length;i++)markZoomable(list[i]);}catch(_){}}function onClick(ev){try{var btn=buttonDesc&&buttonDesc.get?buttonDesc.get.call(ev):0;if(btn!==0)return;var meta=Boolean(metaDesc&&metaDesc.get&&metaDesc.get.call(ev));var ctrl=Boolean(ctrlDesc&&ctrlDesc.get&&ctrlDesc.get.call(ev));var shift=Boolean(shiftDesc&&shiftDesc.get&&shiftDesc.get.call(ev));var alt=Boolean(altDesc&&altDesc.get&&altDesc.get.call(ev));if(shift||alt)return;var t=targetDesc.get.call(ev);var el=t?(nodeTypeDesc.get.call(t)===1?t:parentElDesc.get.call(t)):null;if(!el)return;var a=closest.call(el,'a[href]');var link=parseLink(a);if(link){prevent.call(ev);post({type:'mailx:body-link-click',kind:link.kind,index:link.index},'*');return;}if(meta||ctrl)return;var tag=tagDesc&&tagDesc.get?tagDesc.get.call(el):'';if(tag!=='IMG'){saveOversized(ev,el,false);return;}var clicked=parseZoomable(el);if(!clicked)return;prevent.call(ev);var g=buildGallery(el,clicked);post({type:'mailx:body-image-open',activeIndex:g.activeIndex,items:g.items},'*');}catch(_){}}function onContext(ev){var fromGesture=rightPress;rightPress=false;resetDrag();try{prevent.call(ev);var t=targetDesc.get.call(ev);var el=t?(nodeTypeDesc.get.call(t)===1?t:parentElDesc.get.call(t)):null;var a=el?closest.call(el,'a[href]'):null;var link=parseLink(a);var tag=el&&tagDesc&&tagDesc.get?tagDesc.get.call(el):'';var imgEl=el?(tag==='IMG'?el:closest.call(el,'img')):null;var imgDesc=imgEl?parseImgDesc(imgEl):null;var image=null;if(imgDesc){var item=toGalleryItem(imgDesc);var g=imgDesc.loaded?buildGallery(imgEl,item):null;image=imgDesc.kind==='part'?{kind:'part',cid:imgDesc.cid,alt:imgDesc.alt,loaded:imgDesc.loaded,gallery:g?g.items:null,activeIndex:g?g.activeIndex:0}:{kind:imgDesc.kind,index:imgDesc.index,alt:imgDesc.alt,loaded:imgDesc.loaded,gallery:g?g.items:null,activeIndex:g?g.activeIndex:0};}var ov=imgDesc?null:parseOversized(el);if(ov){image=toHydrateSource(ov);image.alt='';image.loaded=false;image.oversized=true;}var blockedEl=!imgDesc&&el?closest.call(el,'[data-blocked-remote]'):null;var blockedRemoteIndex=blockedEl?parseNonNegInt(getAttr.call(blockedEl,'data-blocked-remote')):null;var x=clientXDesc&&clientXDesc.get?clientXDesc.get.call(ev):0;var y=clientYDesc&&clientYDesc.get?clientYDesc.get.call(ev):0;if(!Number.isFinite(x)||!Number.isFinite(y)||(x<=0&&y<=0)){var anchorEl=imgEl||(ov&&ov.el)||blockedEl||a||el||(bodyDesc&&bodyDesc.get?bodyDesc.get.call(doc):null);if(anchorEl){var r=getRect.call(anchorEl);if(!r.width&&!r.height&&el&&el!==anchorEl)r=getRect.call(el);x=r.left+Math.min(16,(r.width||0)/2);y=r.top+(r.height||0)/2;}else{x=16;y=16;}}var sel='';if(getSel){var s=getSel();if(s){sel=(selToStr?selToStr.call(s):String(s)).slice(0,1000000);}}var menu={type:'mailx:body-context-menu',x:x,y:y,selection:sel,link:link,image:image,blockedRemoteIndex:blockedRemoteIndex};if(fromGesture&&buttonDesc.get.call(ev)===2)menu.fromGesture=true;post(menu,'*');}catch(_){dismiss();}}function onMsg(ev){try{if(!ev||ev.source!==parentWin||!ev.data||typeof ev.data!=='object')return;if(ev.data.type==='mailx:body-select-all'){var root=(qs&&qs.call(doc,'.mailx-page'))||(bodyDesc&&bodyDesc.get?bodyDesc.get.call(doc):null);var s=getSel&&getSel();if(root&&s&&selRmAll&&selAllCh){selRmAll.call(s);selAllCh.call(s,root);}}else if(ev.data.type==='mailx:body-collect-images'){post({type:'mailx:body-hydrate-slots',slots:collectHydrateSlots()},'*');}else if(ev.data.type==='mailx:body-hydrate-image'){var sid=ev.data.slotId;var du=ev.data.dataUrl;if(typeof sid==='number'&&Number.isSafeInteger(sid)&&sid>=0&&sid<slotEls.length&&typeof du==='string'&&/^data:image\\/(png|jpeg|gif|webp|avif|bmp|x-icon);base64,/i.test(du)){setAttr.call(slotEls[sid],'src',du);}}}catch(_){}}var capturePointer=Element.prototype.setPointerCapture;function onPointer(ev){try{var btn=buttonDesc&&buttonDesc.get?buttonDesc.get.call(ev):0;if(btn!==2&&btn!==3&&btn!==4)dismiss();if(btn===2&&ev.buttons===2&&capturePointer&&rightPoint(ev))capturePointer.call(targetDesc.get.call(ev),ev.pointerId);}catch(_){}}var dragStart=null,rightPress=false;function resetDrag(){if(!dragStart)return;dragStart=null;post({type:'mailx:body-gesture',end:true},'*');}function traceDrag(ev){if(!dragStart)return;try{if(ev.buttons!==2){resetDrag();return;}var x=clientXDesc.get.call(ev),y=clientYDesc.get.call(ev);post({type:'mailx:body-gesture',startX:dragStart[0],startY:dragStart[1],x:x,y:y},'*');}catch(_){resetDrag();}}function rightPoint(ev){if(buttonDesc.get.call(ev)!==2||shiftDesc.get.call(ev)||altDesc.get.call(ev)||ctrlDesc.get.call(ev)||metaDesc.get.call(ev))return null;var t=targetDesc.get.call(ev);if(t&&nodeTypeDesc.get.call(t)===1&&closest.call(t,'input,textarea,select,[contenteditable]:not([contenteditable=false])'))return null;return [clientXDesc.get.call(ev),clientYDesc.get.call(ev)];}function onMouseNavDown(ev){resetDrag();rightPress=false;try{var btn=buttonDesc&&buttonDesc.get?buttonDesc.get.call(ev):-1;if(btn===2&&(ev.buttons&~2)===0){dragStart=rightPoint(ev);if(dragStart){rightPress=true;post({type:'mailx:body-gesture',begin:true,startX:dragStart[0],startY:dragStart[1],x:dragStart[0],y:dragStart[1]},'*');}}if(btn===3||btn===4)prevent.call(ev);}catch(_){}}function onAuxClick(ev){try{var btn=buttonDesc&&buttonDesc.get?buttonDesc.get.call(ev):-1;if(btn===3||btn===4){prevent.call(ev);return;}if(btn!==1)return;var shift=Boolean(shiftDesc&&shiftDesc.get&&shiftDesc.get.call(ev));var alt=Boolean(altDesc&&altDesc.get&&altDesc.get.call(ev));if(shift||alt)return;var t=targetDesc.get.call(ev);var el=t?(nodeTypeDesc.get.call(t)===1?t:parentElDesc.get.call(t)):null;var a=el?closest.call(el,'a[href]'):null;var link=parseLink(a);if(link&&link.kind==='link'){prevent.call(ev);post({type:'mailx:body-link-click',kind:'link',index:link.index},'*');}}catch(_){}}function onMouseNavUp(ev){try{var btn=buttonDesc&&buttonDesc.get?buttonDesc.get.call(ev):-1;var end=dragStart&&rightPoint(ev);if(end){dragStart=null;post({type:'mailx:body-gesture',end:true,release:true,x:end[0],y:end[1]},'*');}else resetDrag();if(btn===3||btn===4){prevent.call(ev);post({type:'mailx:body-navigate',direction:btn===3?'back':'forward'},'*');}}catch(_){resetDrag();}}function onKey(ev){try{var k=keyDesc&&keyDesc.get?keyDesc.get.call(ev):'';var esc=k==='Escape';if((defPrevDesc&&defPrevDesc.get&&defPrevDesc.get.call(ev))||(kCompDesc&&kCompDesc.get&&kCompDesc.get.call(ev))||(kCodeDesc&&kCodeDesc.get&&kCodeDesc.get.call(ev)===229)){if(esc)dismiss();return;}var t=targetDesc.get.call(ev);var el=t?(nodeTypeDesc.get.call(t)===1?t:parentElDesc.get.call(t)):null;if(el&&closest.call(el,'input,textarea,select,[contenteditable]:not([contenteditable=false])')){if(esc)dismiss();return;}var meta=Boolean(kMetaDesc&&kMetaDesc.get&&kMetaDesc.get.call(ev));var ctrl=Boolean(kCtrlDesc&&kCtrlDesc.get&&kCtrlDesc.get.call(ev));var shift=Boolean(kShiftDesc&&kShiftDesc.get&&kShiftDesc.get.call(ev));var alt=Boolean(kAltDesc&&kAltDesc.get&&kAltDesc.get.call(ev));var rep=Boolean(kRepeatDesc&&kRepeatDesc.get&&kRepeatDesc.get.call(ev));if(!meta&&!ctrl&&!shift&&!alt&&(k==='Enter'||k===' ')&&saveOversized(ev,el,rep))return;if(!meta&&!ctrl&&!shift&&!alt&&(k==='BrowserBack'||k==='BrowserForward')){prevent.call(ev);if(!rep)post({type:'mailx:body-navigate',direction:k==='BrowserBack'?'back':'forward'},'*');return;}if(!meta&&!ctrl&&!shift&&alt&&(k==='ArrowLeft'||k==='ArrowRight')){prevent.call(ev);if(!rep)post({type:'mailx:body-key',key:k,shiftKey:false,altKey:true,metaKey:false,ctrlKey:false},'*');return;}if(meta&&!ctrl&&!shift&&!alt&&(k==='['||k===']')){prevent.call(ev);if(!rep)post({type:'mailx:body-key',key:k,shiftKey:false,altKey:false,metaKey:true,ctrlKey:false},'*');return;}if((meta!==ctrl)&&!alt&&!shift&&(k==='p'||k==='P')){prevent.call(ev);if(!rep)post({type:'mailx:body-key',key:'p',shiftKey:false,altKey:false,metaKey:meta,ctrlKey:ctrl},'*');return;}if(meta||ctrl||alt){if(esc)dismiss();return;}var s=getSel?getSel():null;var selTxt=s?(selToStr?selToStr.call(s):String(s)):'';if(selTxt&&selTxt.length>0){if(esc)dismiss();return;}if(esc){if(shift){dismiss();return;}if(!rep)post({type:'mailx:body-key',key:'Escape',shiftKey:false,altKey:false,metaKey:false,ctrlKey:false},'*');return;}var lk=k.length===1?k.toLowerCase():k;var ok=(!shift&&(lk==='j'||lk==='k'||lk==='o'||lk==='e'||lk==='b'||lk==='l'||lk==='v'||lk==='s'||lk==='u'||lk==='r'||lk==='a'||lk==='f'||k==='Delete'||k==='Backspace'))||k==='/'||k==='?'||k==='#';if(ok){prevent.call(ev);if(!rep||lk==='j'||lk==='k')post({type:'mailx:body-key',key:k,shiftKey:shift,altKey:false,metaKey:false,ctrlKey:false},'*');}}catch(_){}}function onLoadImg(ev){try{var t=targetDesc.get.call(ev);if(t&&nodeTypeDesc.get.call(t)===1&&tagDesc&&tagDesc.get&&tagDesc.get.call(t)==='IMG')markZoomable(t);}catch(_){}}function onErrorImg(ev){try{var t=targetDesc.get.call(ev);if(!t||nodeTypeDesc.get.call(t)!==1||!tagDesc||!tagDesc.get||tagDesc.get.call(t)!=='IMG')return;if(slotByEl&&slotByEl.has(t))return;var d=parseImgDesc(t);var reg=registerHydrateSlot(t,d);if(reg)post({type:'mailx:body-subresource-error',slotId:reg.slotId,source:reg.source},'*');}catch(_){}}addEvt.call(win,'message',onMsg);addEvt.call(doc,'click',onClick,true);addEvt.call(doc,'contextmenu',onContext,true);addEvt.call(doc,'pointerdown',onPointer,true);addEvt.call(win,'blur',resetDrag,false);addEvt.call(doc,'mousemove',traceDrag,true);addEvt.call(doc,'pointercancel',resetDrag,true);addEvt.call(doc,'mousedown',onMouseNavDown,true);addEvt.call(doc,'auxclick',onAuxClick,true);addEvt.call(doc,'pointerup',function(ev){if(dragStart&&buttonDesc.get.call(ev)===2)onMouseNavUp(ev);},true);addEvt.call(doc,'mouseup',onMouseNavUp,true);addEvt.call(doc,'keydown',onKey,true);addEvt.call(doc,'keydown',resetDrag,true);addEvt.call(doc,'scroll',dismiss,true);addEvt.call(win,'scroll',dismiss,true);addEvt.call(doc,'load',onLoadImg,true);addEvt.call(doc,'error',onErrorImg,true);addEvt.call(win,'load',scanImages);if(doc.readyState!=='loading')scanImages();else addEvt.call(doc,'DOMContentLoaded',scanImages,{once:true});})();";

pub(crate) fn link_menu_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| render::csp_sha256_hash(LINK_MENU_SCRIPT))
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Document {
        id: String,
        token: String,
        dark: bool,
        autosize: bool,
        bilingual: Option<TranslationComparisonStyle>,
        conversation: bool,
    },
    Print {
        token: String,
    },
    Remote {
        id: String,
        index: usize,
        token: String,
    },
    Part {
        id: String,
        cid: String,
        token: String,
    },
    PartIndex {
        id: String,
        index: usize,
        token: String,
    },
    Link {
        id: String,
        index: usize,
        token: String,
    },
    Action {
        id: String,
        index: usize,
        token: String,
    },
}

fn missing() -> AppError {
    AppError::new(ErrorCode::NotFound)
}

fn decode_segment(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'%'
            && (i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit())
        {
            return None;
        }
    }
    let decoded = percent_encoding::percent_decode_str(value)
        .decode_utf8()
        .ok()?
        .into_owned();
    (!decoded.chars().any(char::is_control)).then_some(decoded)
}

fn parse_route(value: &str) -> Option<(Route, String)> {
    let url = Url::parse(value).ok()?;
    if !matches!(
        (url.scheme(), url.host_str(), url.port()),
        ("mailx-body", Some("localhost"), None) | ("http", Some("mailx-body.localhost"), None)
    ) {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
        return None;
    }
    let segments = url
        .path()
        .strip_prefix('/')?
        .split('/')
        .map(decode_segment)
        .collect::<Option<Vec<_>>>()?;
    let id = segments.get(1)?;
    if !crate::window_access::valid_email_id(id) {
        return None;
    }
    let pairs: Vec<_> = url.query_pairs().collect();
    if pairs.is_empty() || pairs[0].0 != "token" {
        return None;
    }
    let token = pairs[0].1.to_string();
    if Uuid::parse_str(&token).ok()?.to_string() != token {
        return None;
    }
    // Only a document may carry presentation hints; they grant no capabilities.
    let is_document = segments.first().map(String::as_str) == Some("document");
    let (dark, autosize, bilingual, conversation) = {
        let mut rest = pairs.get(1..).unwrap_or(&[]);
        if !rest.is_empty() && !is_document {
            return None;
        }
        let dark = match rest.first() {
            Some((k, v)) if k == "scheme" && v == "dark" => {
                rest = &rest[1..];
                true
            }
            _ => false,
        };
        let autosize = match rest.first() {
            Some((k, v)) if k == "autosize" && v == "1" => {
                rest = &rest[1..];
                true
            }
            _ => false,
        };
        let bilingual = match rest.first() {
            Some((k, v)) if k == "bilingual" => {
                let style = TranslationComparisonStyle::from_query(v)?;
                rest = &rest[1..];
                Some(style)
            }
            _ => None,
        };
        let conversation = match rest.first() {
            Some((k, v)) if k == "conversation" && v == "1" => {
                rest = &rest[1..];
                true
            }
            _ => false,
        };
        if !rest.is_empty() {
            return None;
        }
        (dark, autosize, bilingual, conversation)
    };
    let route = match segments.first()?.as_str() {
        "remote" if segments.len() == 3 => {
            let index = segments[2].parse::<usize>().ok()?;
            if index.to_string() != segments[2] {
                return None;
            }
            Route::Remote {
                id: id.clone(),
                index,
                token,
            }
        }
        "document" if segments.len() == 2 => Route::Document {
            id: id.clone(),
            token,
            dark,
            autosize,
            bilingual,
            conversation,
        },
        "print" if segments.len() == 2 && *id == token => Route::Print { token },
        kind @ ("part" | "partindex" | "link" | "action") if segments.len() == 3 => {
            if kind == "part" {
                if segments[2].is_empty() {
                    return None;
                }
                Route::Part {
                    id: id.clone(),
                    cid: segments[2].clone(),
                    token,
                }
            } else {
                let index = segments[2].parse::<usize>().ok()?;
                if index.to_string() != segments[2] {
                    return None;
                }
                match kind {
                    "partindex" => Route::PartIndex {
                        id: id.clone(),
                        index,
                        token,
                    },
                    "link" => Route::Link {
                        id: id.clone(),
                        index,
                        token,
                    },
                    _ => Route::Action {
                        id: id.clone(),
                        index,
                        token,
                    },
                }
            }
        }
        _ => return None,
    };
    Some((route, BODY_ORIGIN.into()))
}

fn resource_url(origin: &str, route: &str, id: &str, tail: &str, token: &str) -> String {
    let mut url = Url::parse(origin).expect("fixed body origin");
    url.path_segments_mut()
        .expect("body URL supports paths")
        .extend([route, id, tail]);
    url.query_pairs_mut().append_pair("token", token);
    url.to_string()
}

fn response(
    status: StatusCode,
    mime: &str,
    bytes: Vec<u8>,
    app_origin: &str,
    image_scope: Option<&str>,
    script_src: Option<&str>,
) -> Response<Vec<u8>> {
    let images = image_scope.map_or_else(|| "data:".into(), |scope| format!("data: {scope}"));
    let script = script_src.map_or_else(String::new, |src| format!(" script-src {src};"));
    let sandbox = match (image_scope.is_some(), script_src.is_some()) {
        (true, true) => " sandbox allow-scripts;",
        (true, false) => " sandbox;",
        (false, _) => "",
    };
    let csp = format!(
        "default-src 'none';{sandbox}{script} style-src 'unsafe-inline'; img-src {images}; font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors {app_origin}"
    );
    let mut builder = Response::builder()
        .status(status)
        .header("Content-Type", mime)
        .header("Content-Security-Policy", csp)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Cache-Control", "no-store");
    if status == StatusCode::METHOD_NOT_ALLOWED {
        builder = builder.header("Allow", "GET");
    }
    builder.body(bytes).expect("fixed response headers")
}

fn print_response(html: Vec<u8>, image_scope: &str, script_src: &str) -> Response<Vec<u8>> {
    let images = if image_scope.is_empty() {
        "data:".to_owned()
    } else {
        format!("data: {image_scope}")
    };
    let csp = format!(
        "default-src 'none'; sandbox allow-scripts allow-modals; script-src {script_src}; style-src 'unsafe-inline'; img-src {images}; font-src data:; form-action 'none'; base-uri 'none'; frame-ancestors 'none'"
    );
    Response::builder()
        .status(StatusCode::OK)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Security-Policy", csp)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Cache-Control", "no-store")
        .body(html)
        .expect("fixed print response headers")
}

impl BodyProtocol {
    fn new(numbered_links: bool) -> Self {
        Self {
            numbered_links,
            appearance: Mutex::new(AppearanceSettings::default()),
            locale: Mutex::new(Default::default()),
            detect_action_items: Mutex::new(true),
            webview_runtime: Mutex::new(crate::webview_runtime::WebViewRuntimeStatus::default()),
            documents: Mutex::new(HashMap::new()),
            print_documents: Mutex::new(HashMap::new()),
            print_jobs: Mutex::new(HashMap::new()),
            confirmations: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn set_webview_runtime(&self, status: crate::webview_runtime::WebViewRuntimeStatus) {
        if let Ok(mut current) = self.webview_runtime.lock() {
            *current = status;
        }
    }

    pub(crate) fn webview_runtime_status(&self) -> crate::webview_runtime::WebViewRuntimeStatus {
        self.webview_runtime
            .lock()
            .map(|current| current.clone())
            .unwrap_or_default()
    }

    fn prepared(&self, document_token: String) -> PreparedBody {
        let runtime = self.webview_runtime_status();
        let hydrate_images = runtime.is_legacy();
        PreparedBody {
            document_token,
            hydrate_images,
            legacy_webview_version: hydrate_images.then_some(runtime.version).flatten(),
        }
    }

    pub(crate) fn record_subresource_hit(&self, id: &str, token: &str) {
        if let Ok(document) = self.resolve(id, token) {
            document.subresource_hits.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn issue(
        &self,
        binding: impl Into<BodySource>,
        translation: Option<(String, bool)>,
    ) -> Result<String, AppError> {
        let binding = binding.into();
        let mut documents = self.documents.lock().map_err(|_| missing())?;
        let now = Instant::now();
        prune_body_tokens(
            &mut documents,
            MAX_DOCUMENTS,
            now,
            |document| document.expires_at,
            |document| document.binding.release_remote_images(),
        );
        let token = Uuid::new_v4().to_string();
        documents.insert(
            token.clone(),
            Document {
                token: token.clone(),
                binding,
                expires_at: now + BODY_TOKEN_LIFETIME,
                remote_images: false,
                explicit_images: false,
                translation,
                actions: Arc::new(Mutex::new(Vec::new())),
                delivered: Arc::new(AtomicBool::new(false)),
                bound_image_slots: Arc::new(AtomicU32::new(0)),
                subresource_hits: Arc::new(AtomicU32::new(0)),
            },
        );
        Ok(token)
    }

    /// Untranslated preparation, for tests.
    #[cfg(test)]
    pub(crate) async fn prepare(
        &self,
        core: &MailxCore,
        id: String,
    ) -> Result<PreparedBody, AppError> {
        self.prepare_variant(core, id, None).await
    }

    /// Each preparation creates an independent capability. There is deliberately
    /// no email-to-current-token pointer: a late prepare/GET for A cannot replace
    /// the token selected by a newer A -> B -> A view. The trusted UI accepts
    /// results/events only for its current view generation and exact token.
    /// The UI releases unselected tokens; TTL/eviction is a fallback.
    ///
    /// `translation` is `(target, include_quotes)`. No token is issued for a
    /// translated document that could not be served right now.
    async fn prepare_variant(
        &self,
        core: &MailxCore,
        id: String,
        translation: Option<(String, bool)>,
    ) -> Result<PreparedBody, AppError> {
        let links = core.body_links(id, None).await?;
        if let Some((target, include_quotes)) = &translation
            && core
                .body_translation(&links.binding, target.clone(), *include_quotes)
                .await?
                .is_none()
        {
            return Err(missing());
        }
        Ok(self.prepared(self.issue(links.binding, translation)?))
    }

    pub(crate) async fn prepare_with_images(
        &self,
        core: &MailxCore,
        id: String,
        allow: bool,
        explicit: bool,
        translation: Option<(String, bool)>,
    ) -> Result<PreparedBody, AppError> {
        let sender_blocked = {
            let core = core.clone();
            let id_check = id.clone();
            tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id_check))
                .await
                .map_err(|_| missing())??
        };
        let allow = allow && !sender_blocked;
        let explicit = explicit && !sender_blocked;
        let prepared = self.prepare_variant(core, id, translation).await?;
        if allow {
            let mut documents = self.documents.lock().map_err(|_| missing())?;
            let document = documents
                .get_mut(&prepared.document_token)
                .ok_or_else(missing)?;
            document.remote_images = true;
            document.explicit_images = explicit;
        }
        Ok(prepared)
    }

    pub(crate) async fn prepare_draft(
        &self,
        core: &MailxCore,
        draft_id: String,
        expected_revision: u32,
    ) -> Result<PreparedBody, AppError> {
        let binding = core.prepare_draft_body(draft_id, expected_revision).await?;
        Ok(self.prepared(self.issue(BodySource::Draft(binding), None)?))
    }

    /// A decrypted OpenPGP message (docs/architecture/openpgp.md). No remote
    /// images and no translation, whatever the settings say.
    pub(crate) async fn prepare_openpgp(
        &self,
        core: &MailxCore,
        email_id: String,
    ) -> Result<PreparedBody, AppError> {
        let binding = core.prepare_openpgp_body(email_id).await?;
        Ok(self.prepared(self.issue(BodySource::OpenPgp(binding), None)?))
    }

    pub(crate) fn set_appearance(&self, appearance: AppearanceSettings) {
        if let Ok(mut current) = self.appearance.lock() {
            *current = appearance;
        }
    }

    pub(crate) fn set_locale(&self, locale: mailx_core::SupportedLocale) {
        if let Ok(mut current) = self.locale.lock() {
            *current = locale;
        }
    }

    fn issue_print_member(
        &self,
        binding: BodySource,
        allow_remote: bool,
        explicit_remote: bool,
    ) -> Result<String, AppError> {
        let mut documents = self.print_documents.lock().map_err(|_| missing())?;
        let now = Instant::now();
        prune_body_tokens(
            &mut documents,
            MAX_PRINT_DOCUMENTS,
            now,
            |document| document.expires_at,
            |document| document.binding.release_remote_images(),
        );
        let token = Uuid::new_v4().to_string();
        documents.insert(
            token.clone(),
            Document {
                token: token.clone(),
                binding,
                expires_at: now + BODY_TOKEN_LIFETIME,
                remote_images: allow_remote,
                explicit_images: explicit_remote,
                translation: None,
                actions: Arc::new(Mutex::new(Vec::new())),
                delivered: Arc::new(AtomicBool::new(false)),
                bound_image_slots: Arc::new(AtomicU32::new(0)),
                subresource_hits: Arc::new(AtomicU32::new(0)),
            },
        );
        Ok(token)
    }

    fn release_print_member(&self, id: &str, token: &str) {
        if let Ok(mut documents) = self.print_documents.lock()
            && let Some(document) = documents.get(token)
            && document.binding.email_id() == id
        {
            document.binding.release_remote_images();
            documents.remove(token);
        }
    }

    fn resolve_print_member(&self, id: &str, token: &str) -> Result<Document, AppError> {
        self.print_documents
            .lock()
            .map_err(|_| missing())?
            .get(token)
            .filter(|document| {
                document.binding.email_id() == id && Instant::now() < document.expires_at
            })
            .cloned()
            .ok_or_else(missing)
    }

    fn resolve_subresource(&self, id: &str, token: &str) -> Result<Document, AppError> {
        self.resolve(id, token)
            .or_else(|_| self.resolve_print_member(id, token))
    }

    fn authorize_window_route(&self, label: &str, route: &Route) -> bool {
        match route {
            Route::Print { token } => {
                label.strip_prefix(crate::print::PRINT_WINDOW_PREFIX) == Some(token.as_str())
            }
            Route::Part { id, token, .. }
            | Route::PartIndex { id, token, .. }
            | Route::Remote { id, token, .. } => {
                if label == "main" {
                    self.resolve(id, token).is_ok()
                } else {
                    label
                        .strip_prefix(crate::print::PRINT_WINDOW_PREFIX)
                        .is_some_and(|job| self.print_job_allows_member(job, id, token))
                }
            }
            _ => label == "main",
        }
    }

    pub(crate) async fn prepare_print(
        &self,
        core: &MailxCore,
        items: &[mailx_core::mail::print::PrintEmailItemRequest],
        policy: mailx_core::RemoteImagePolicy,
        include_quotes: bool,
    ) -> Result<(String, String), AppError> {
        let locale = *self.locale.lock().map_err(|_| missing())?;
        let appearance = self.appearance.lock().map_err(|_| missing())?.clone();
        let sections = mailx_core::mail::print::prepare_print_sections(
            core,
            items,
            policy,
            include_quotes,
            locale,
        )
        .await?;

        let job_token = Uuid::new_v4().to_string();
        let mut members: Vec<(String, String)> = Vec::new();
        let mut openpgp_guards: Vec<mailx_core::OpenPgpLiveGuard> = Vec::new();
        let mut account_ids: Vec<String> = Vec::new();
        let mut scopes: Vec<String> = Vec::new();
        let mut bound_sections: Vec<mailx_core::mail::print::BoundPrintSection<'_>> =
            Vec::with_capacity(sections.len());

        for section in &sections {
            if !account_ids.iter().any(|id| id == &section.account_id) {
                account_ids.push(section.account_id.clone());
            }
            if let Some(guard) = &section.openpgp_guard {
                openpgp_guards.push(guard.clone());
            }
            let bound_body_html = if let Some(binding) = &section.binding {
                let member_token = match self.issue_print_member(
                    binding.clone(),
                    section.allow_remote_images,
                    section.explicit_remote_images,
                ) {
                    Ok(token) => token,
                    Err(err) => {
                        for (email_id, token) in members {
                            self.release_print_member(&email_id, &token);
                        }
                        return Err(err);
                    }
                };
                members.push((section.email_id.clone(), member_token.clone()));
                let email_id = &section.email_id;
                let allow_remote = section.allow_remote_images;
                let scope_prefix = format!(
                    "{BODY_ORIGIN}/part/{email_id}/ {BODY_ORIGIN}/partindex/{email_id}/ {BODY_ORIGIN}/remote/{email_id}/"
                );
                if !scopes.contains(&scope_prefix) {
                    scopes.push(scope_prefix);
                }
                mailx_core::mail::print::bind_print_body_html(section, |resource| match resource {
                    ResourceBinding::Remote { index } => allow_remote.then(|| {
                        resource_url(
                            BODY_ORIGIN,
                            "remote",
                            email_id,
                            &index.to_string(),
                            &member_token,
                        )
                    }),
                    ResourceBinding::Part { content_id } => Some(resource_url(
                        BODY_ORIGIN,
                        "part",
                        email_id,
                        content_id,
                        &member_token,
                    )),
                    ResourceBinding::PartIndex { index } => Some(resource_url(
                        BODY_ORIGIN,
                        "partindex",
                        email_id,
                        &index.to_string(),
                        &member_token,
                    )),
                    ResourceBinding::Link { .. } | ResourceBinding::Action { .. } => None,
                })
            } else {
                section.body_html.clone()
            };
            bound_sections.push(mailx_core::mail::print::BoundPrintSection {
                section,
                bound_body_html,
            });
        }

        let trigger_mode = mailx_core::mail::print::PrintTriggerMode::DesktopNavigation {
            print_url: format!("{BODY_ORIGIN}/print-action/{job_token}/print"),
            close_url: format!("{BODY_ORIGIN}/print-action/{job_token}/close"),
            auto_close_on_afterprint: cfg!(target_os = "windows"),
        };
        let rendered = mailx_core::mail::print::render_print_document(
            &bound_sections,
            &appearance,
            locale,
            &trigger_mode,
        );
        let window_title = mailx_core::mail::print::print_window_title(locale, &rendered.title);
        let image_scope = scopes.join(" ");
        let now = Instant::now();
        let mut evicted_members: Vec<(String, String)> = Vec::new();
        {
            let Ok(mut jobs) = self.print_jobs.lock() else {
                for (email_id, token) in members {
                    self.release_print_member(&email_id, &token);
                }
                return Err(missing());
            };
            prune_body_tokens(
                &mut jobs,
                MAX_PRINT_JOBS,
                now,
                |job| job.expires_at,
                |job| evicted_members.extend(job.members.iter().cloned()),
            );
            jobs.insert(
                job_token.clone(),
                PrintJob {
                    html: rendered.html,
                    image_scope,
                    script_sha256: rendered.script_sha256,
                    members,
                    openpgp_guards,
                    account_ids,
                    expires_at: now + BODY_TOKEN_LIFETIME,
                },
            );
        }
        for (email_id, token) in evicted_members {
            self.release_print_member(&email_id, &token);
        }
        Ok((job_token, window_title))
    }

    pub(crate) fn print_job_allows_member(
        &self,
        job_token: &str,
        email_id: &str,
        member_token: &str,
    ) -> bool {
        let now = Instant::now();
        self.print_jobs
            .lock()
            .ok()
            .and_then(|jobs| {
                jobs.get(job_token)
                    .filter(|job| now < job.expires_at)
                    .map(|job| {
                        job.members
                            .iter()
                            .any(|(id, tok)| id == email_id && tok == member_token)
                    })
            })
            .unwrap_or(false)
    }

    pub(crate) fn release_print_job(&self, job_token: &str) {
        let removed = self
            .print_jobs
            .lock()
            .ok()
            .and_then(|mut jobs| jobs.remove(job_token));
        if let Some(job) = removed {
            for (email_id, token) in job.members {
                self.release_print_member(&email_id, &token);
            }
        }
    }

    fn set_detect_action_items(&self, enabled: bool) {
        if let Ok(mut current) = self.detect_action_items.lock() {
            *current = enabled;
        }
    }

    fn permits_remote_request(&self, value: &str, policy: mailx_core::RemoteImagePolicy) -> bool {
        let Some((Route::Remote { id, token, .. }, _)) = parse_route(value) else {
            return false;
        };
        self.resolve_subresource(&id, &token).is_ok_and(|document| {
            document.remote_images
                && match policy {
                    mailx_core::RemoteImagePolicy::Never => false,
                    mailx_core::RemoteImagePolicy::Ask => document.explicit_images,
                    mailx_core::RemoteImagePolicy::Automatic => true,
                }
        })
    }

    pub(crate) fn revoke_remote_images(&self) {
        if let Ok(mut documents) = self.documents.lock() {
            for document in documents.values_mut() {
                document.remote_images = false;
                document.binding.release_remote_images();
            }
        }
        if let Ok(mut documents) = self.print_documents.lock() {
            for document in documents.values_mut() {
                document.remote_images = false;
                document.binding.release_remote_images();
            }
        }
    }

    /// A saved connection replaces the route and invalidates its open readers.
    pub(crate) fn revoke_account(&self, account_id: &str) {
        if let Ok(mut documents) = self.documents.lock() {
            documents.retain(|_, document| {
                if document.binding.account_id() != account_id {
                    return true;
                }
                document.binding.release_remote_images();
                false
            });
        }
        let mut dropped_members: Vec<(String, String)> = Vec::new();
        if let Ok(mut jobs) = self.print_jobs.lock() {
            jobs.retain(|_, job| {
                if job.account_ids.iter().any(|id| id == account_id) {
                    dropped_members.extend(job.members.iter().cloned());
                    return false;
                }
                true
            });
        }
        for (email_id, token) in dropped_members {
            self.release_print_member(&email_id, &token);
        }
        if let Ok(mut documents) = self.print_documents.lock() {
            documents.retain(|_, document| {
                if document.binding.account_id() != account_id {
                    return true;
                }
                document.binding.release_remote_images();
                false
            });
        }
        if let Ok(mut confirmations) = self.confirmations.lock() {
            confirmations
                .retain(|_, confirmation| confirmation.document.binding.account_id() != account_id);
        }
    }

    /// Drops every cached reader document and confirmation when the main
    /// window is released to background.
    pub(crate) fn revoke_all(&self) {
        if let Ok(mut documents) = self.documents.lock() {
            for document in documents.values() {
                document.binding.release_remote_images();
            }
            documents.clear();
        }
        if let Ok(mut documents) = self.print_documents.lock() {
            for document in documents.values() {
                document.binding.release_remote_images();
            }
            documents.clear();
        }
        if let Ok(mut jobs) = self.print_jobs.lock() {
            jobs.clear();
        }
        if let Ok(mut confirmations) = self.confirmations.lock() {
            confirmations.clear();
        }
    }

    pub(crate) async fn image_status(
        &self,
        core: &MailxCore,
        id: &str,
        token: &str,
        policy: mailx_core::RemoteImagePolicy,
    ) -> Result<Vec<mailx_core::RemoteImageStatus>, AppError> {
        let allowed = || {
            let document = self.resolve(id, token)?;
            if !document.remote_images
                || matches!(policy, mailx_core::RemoteImagePolicy::Never)
                || (matches!(policy, mailx_core::RemoteImagePolicy::Ask)
                    && !document.explicit_images)
            {
                return Err(missing());
            }
            Ok(document)
        };
        let document = allowed()?;
        let sender_blocked = {
            let core = core.clone();
            let id_check = id.to_owned();
            tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id_check))
                .await
                .map_err(|_| missing())??
        };
        if sender_blocked {
            return Err(missing());
        }
        let statuses = core.body_image_status(document.binding.email()?).await?;
        allowed()?;
        Ok(statuses)
    }

    pub(crate) async fn retry_images(
        &self,
        core: &MailxCore,
        id: &str,
        token: &str,
        policy: mailx_core::RemoteImagePolicy,
    ) -> Result<PreparedBody, AppError> {
        self.image_status(core, id, token, policy).await?;
        let previous = self.resolve(id, token)?;
        let binding = core.body_retry_images(previous.binding.email()?).await?;
        let next = Uuid::new_v4().to_string();
        {
            let mut documents = self.documents.lock().map_err(|_| missing())?;
            let current = documents
                .get(token)
                .filter(|document| {
                    document.binding.email_id() == id
                        && document.remote_images
                        && Instant::now() < document.expires_at
                })
                .cloned()
                .ok_or_else(missing)?;
            // Rotate under the same lock used by revocation: a stale retry
            // cannot recreate a grant after the user tightened image policy.
            documents.insert(
                next.clone(),
                Document {
                    token: next.clone(),
                    binding: binding.into(),
                    expires_at: Instant::now() + BODY_TOKEN_LIFETIME,
                    remote_images: true,
                    explicit_images: current.explicit_images,
                    translation: current.translation.clone(),
                    actions: Arc::new(Mutex::new(Vec::new())),
                    delivered: Arc::new(AtomicBool::new(false)),
                    bound_image_slots: Arc::new(AtomicU32::new(0)),
                    subresource_hits: Arc::new(AtomicU32::new(0)),
                },
            );
            documents.remove(token);
            current.binding.release_remote_images();
        }
        // Removes old pending link confirmations; the old binding is gone.
        self.release(id, token)?;
        Ok(self.prepared(next))
    }

    /// End one reading without affecting a newer opening of the same email.
    pub(crate) fn release(&self, id: &str, token: &str) -> Result<(), AppError> {
        {
            let mut documents = self.documents.lock().map_err(|_| missing())?;
            if let Some(document) = documents.get(token) {
                if document.binding.email_id() != id {
                    return Err(missing());
                }
                document.binding.release_remote_images();
                documents.remove(token);
            }
        }
        self.confirmations
            .lock()
            .map_err(|_| missing())?
            .retain(|_, confirmation| confirmation.document.token != token);
        Ok(())
    }

    fn resolve(&self, id: &str, token: &str) -> Result<Document, AppError> {
        self.documents
            .lock()
            .map_err(|_| missing())?
            .get(token)
            .filter(|document| {
                document.binding.email_id() == id && Instant::now() < document.expires_at
            })
            .cloned()
            .ok_or_else(missing)
    }

    pub(crate) async fn serve(
        &self,
        core: &MailxCore,
        request: Request<Vec<u8>>,
        app_origin: &str,
    ) -> (Response<Vec<u8>>, Option<ProtocolEvent>) {
        if request.method() != Method::GET {
            return (
                response(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "text/plain; charset=utf-8",
                    vec![],
                    app_origin,
                    None,
                    None,
                ),
                None,
            );
        }
        let Some((route, origin)) = parse_route(&request.uri().to_string()) else {
            return (
                response(
                    StatusCode::NOT_FOUND,
                    "text/plain; charset=utf-8",
                    vec![],
                    app_origin,
                    None,
                    None,
                ),
                None,
            );
        };
        match self.resource(core, route, &origin, app_origin).await {
            Ok(result) => result,
            Err(_) => (
                response(
                    StatusCode::NOT_FOUND,
                    "text/plain; charset=utf-8",
                    vec![],
                    app_origin,
                    None,
                    None,
                ),
                None,
            ),
        }
    }

    async fn resource(
        &self,
        core: &MailxCore,
        route: Route,
        origin: &str,
        app_origin: &str,
    ) -> Result<(Response<Vec<u8>>, Option<ProtocolEvent>), AppError> {
        match route {
            Route::Document {
                id,
                token,
                dark,
                autosize,
                bilingual,
                conversation,
            } => {
                let document = self.resolve(&id, &token)?;
                document.delivered.store(false, Ordering::SeqCst);
                document.bound_image_slots.store(0, Ordering::SeqCst);
                document.subresource_hits.store(0, Ordering::SeqCst);
                let allow_remote = document.remote_images;
                let html = document.binding.document(core).await?;
                self.resolve(&id, &token)?;
                let is_received_email = matches!(document.binding, BodySource::Email(_));
                let fold_quoted_replies = self
                    .appearance
                    .lock()
                    .map(|appearance| appearance.fold_quoted_replies.should_fold(conversation))
                    .unwrap_or(true);
                let detect_enabled = self.detect_action_items.lock().map(|v| *v).unwrap_or(true);
                let run_l1 =
                    detect_enabled && is_received_email && !id.starts_with(LOCAL_SENT_PREFIX);
                // Display-time only, and only for received mail: a draft preview
                // shows exactly what the user typed. When quote folding is off,
                // keep a marked temporary fold across translation and L1 action
                // detection so cached translation segments and quote-skipping
                // rules stay aligned, then unwrap the host wrapper before binding.
                let (html, unwrap_quote_after_addons) = if !is_received_email {
                    (html, false)
                } else if fold_quoted_replies {
                    let locale = *self.locale.lock().map_err(|_| missing())?;
                    (
                        render::fold_quotes(&html, locale.quoted_text_label()),
                        false,
                    )
                } else if document.translation.is_some() || run_l1 {
                    let locale = *self.locale.lock().map_err(|_| missing())?;
                    render::fold_quotes_for_unwrap(&html, locale.quoted_text_label())
                } else {
                    (html, false)
                };
                // Translation follows folding and precedes binding, so image and
                // link slots survive it. No translation is a 404, never the original.
                let html = match (&document.translation, &document.binding) {
                    (Some((target, include_quotes)), BodySource::Email(binding)) => {
                        let translations = core
                            .body_translation(binding, target.clone(), *include_quotes)
                            .await?
                            .ok_or_else(missing)?;
                        self.resolve(&id, &token)?;
                        match bilingual {
                            Some(style) => translate::apply_bilingual(
                                &html,
                                *include_quotes,
                                &translations,
                                style,
                                Some(target.as_str()),
                            )
                            .ok_or_else(missing)?,
                            None => translate::apply(&html, *include_quotes, &translations)
                                .ok_or_else(missing)?,
                        }
                    }
                    // Drafts and decrypted mail are never translated.
                    (Some(_), BodySource::Draft(_) | BodySource::OpenPgp(_)) => {
                        return Err(missing());
                    }
                    (None, _) => html,
                };
                // L1 local rule annotation runs after translation/folding and before
                // binding on received mail (both original and translated variants),
                // never on drafts or local sent copies.
                let html = if run_l1 {
                    let (subject, received_at) = core
                        .email_l1_context(id.clone())
                        .await
                        .unwrap_or_else(|_| (String::new(), None));
                    // Re-verify document grant after async lookup so a released
                    // token never writes orphaned data.
                    let current_doc = self.resolve(&id, &token)?;
                    // Convert UTC `received_at` into the user's local offset so
                    // inline relative dates & local clock times resolve accurately.
                    let local_ref = received_at.as_deref().and_then(|raw| {
                        chrono::DateTime::parse_from_rfc3339(raw).ok().map(|dt| {
                            dt.with_timezone(&chrono::Local)
                                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                        })
                    });
                    let (annotated, detected) = action_detect::annotate_html(
                        &html,
                        &subject,
                        local_ref.as_deref(),
                        action_detect::MAX_DETECTED_ITEMS,
                    );
                    if let Ok(mut actions) = current_doc.actions.lock() {
                        *actions = detected;
                    }
                    annotated
                } else {
                    if let Ok(mut actions) = document.actions.lock() {
                        actions.clear();
                    }
                    html
                };
                let html = if unwrap_quote_after_addons {
                    render::unwrap_folded_quotes(&html)
                } else {
                    html
                };
                // Before binding, so an image that cannot be shown never gets a
                // URL. Saving it takes the host script, which documents with
                // numbered links do not carry.
                let locale = *self.locale.lock().map_err(|_| missing())?;
                let html = document
                    .binding
                    .explain_oversized_images(core, html, locale, !self.numbered_links)
                    .await;
                self.resolve(&id, &token)?;
                let bound_image_slots = document.bound_image_slots.clone();
                let resolve = |binding: ResourceBinding<'_>| {
                    Some(match binding {
                        ResourceBinding::Remote { index } => {
                            if !allow_remote {
                                return None;
                            }
                            bound_image_slots.fetch_add(1, Ordering::Relaxed);
                            resource_url(origin, "remote", &id, &index.to_string(), &token)
                        }
                        ResourceBinding::Part { content_id } => {
                            bound_image_slots.fetch_add(1, Ordering::Relaxed);
                            resource_url(origin, "part", &id, content_id, &token)
                        }
                        ResourceBinding::PartIndex { index } => {
                            bound_image_slots.fetch_add(1, Ordering::Relaxed);
                            resource_url(origin, "partindex", &id, &index.to_string(), &token)
                        }
                        ResourceBinding::Link { index } => {
                            resource_url(origin, "link", &id, &index.to_string(), &token)
                        }
                        ResourceBinding::Action { index } => {
                            resource_url(origin, "action", &id, &index.to_string(), &token)
                        }
                    })
                };
                let html = if autosize {
                    render::prepare_autosize_html(&html)
                } else {
                    html
                };
                let html = if self.numbered_links {
                    render::bind_numbered_resources(&html, resolve)
                } else {
                    render::bind_resources(&html, resolve)
                };
                // The target was checked against core's fixed table at prepare time.
                // In bilingual mode, original text stays in the source language while each
                // translated block carries its own `lang="{target}"`.
                let lang = match (&document.translation, bilingual) {
                    (Some((target, _)), None) => format!(" lang=\"{target}\""),
                    _ => String::new(),
                };
                let autosize_css = if autosize { AUTOSIZE_CSS } else { "" };
                let mut scripts = Vec::new();
                if !self.numbered_links {
                    if dark {
                        scripts.push((BODY_THEME_SCRIPT, body_theme_script_hash()));
                    }
                    scripts.push((LINK_MENU_SCRIPT, link_menu_script_hash()));
                }
                if autosize {
                    scripts.push((AUTOSIZE_SCRIPT, autosize_script_hash()));
                }
                let script_html = scripts
                    .iter()
                    .map(|(script, _)| format!("<script>{script}</script>"))
                    .collect::<String>();
                let script_src = (!scripts.is_empty()).then(|| {
                    scripts
                        .iter()
                        .map(|(_, hash)| *hash)
                        .collect::<Vec<_>>()
                        .join(" ")
                });
                let theme_css = {
                    let appearance = self.appearance.lock().map_err(|_| missing())?;
                    render_body_css(&appearance, dark)
                };
                let html = format!(
                    "<!doctype html><html{lang}><head><meta charset=\"utf-8\"><style>{theme_css}{autosize_css}</style>{script_html}</head><body><div class=\"mailx-page\">{html}</div></body></html>",
                );
                let scope =
                    format!("{origin}/part/{id}/ {origin}/partindex/{id}/ {origin}/remote/{id}/");
                document.delivered.store(true, Ordering::SeqCst);
                Ok((
                    response(
                        StatusCode::OK,
                        "text/html; charset=utf-8",
                        html.into_bytes(),
                        app_origin,
                        Some(&scope),
                        script_src.as_deref(),
                    ),
                    None,
                ))
            }
            Route::Print { token } => {
                let job = {
                    let now = Instant::now();
                    self.print_jobs
                        .lock()
                        .map_err(|_| missing())?
                        .get(&token)
                        .filter(|job| now < job.expires_at)
                        .cloned()
                        .ok_or_else(missing)?
                };
                for (member_email_id, member_token) in &job.members {
                    let doc = self.resolve_print_member(member_email_id, member_token)?;
                    if matches!(doc.binding, BodySource::OpenPgp(_)) {
                        doc.binding.links(core).await?;
                    }
                }
                for guard in &job.openpgp_guards {
                    core.check_openpgp_live_guard(guard.clone()).await?;
                }
                Ok((
                    print_response(job.html.into_bytes(), &job.image_scope, job.script_sha256),
                    None,
                ))
            }
            Route::Remote { id, index, token } => {
                let document = self.resolve_subresource(&id, &token)?;
                document.subresource_hits.fetch_add(1, Ordering::Relaxed);
                if !document.remote_images {
                    return Err(missing());
                }
                let image = core
                    .body_remote_image(document.binding.email()?, index)
                    .await?;
                if !self.resolve_subresource(&id, &token)?.remote_images {
                    return Err(missing());
                }
                Ok((
                    response(
                        StatusCode::OK,
                        &image.mime_type,
                        image.bytes,
                        app_origin,
                        None,
                        None,
                    ),
                    None,
                ))
            }
            Route::Part { id, cid, token } => {
                let document = self.resolve_subresource(&id, &token)?;
                document.subresource_hits.fetch_add(1, Ordering::Relaxed);
                let image = document.binding.part(core, cid).await?;
                self.resolve_subresource(&id, &token)?;
                Ok((
                    response(
                        StatusCode::OK,
                        &image.mime_type,
                        image.bytes,
                        app_origin,
                        None,
                        None,
                    ),
                    None,
                ))
            }
            Route::PartIndex { id, index, token } => {
                let document = self.resolve_subresource(&id, &token)?;
                document.subresource_hits.fetch_add(1, Ordering::Relaxed);
                let image = document.binding.part_index(core, index).await?;
                self.resolve_subresource(&id, &token)?;
                Ok((
                    response(
                        StatusCode::OK,
                        &image.mime_type,
                        image.bytes,
                        app_origin,
                        None,
                        None,
                    ),
                    None,
                ))
            }
            Route::Link { id, index, token } => {
                if self.numbered_links {
                    return Err(missing());
                }
                let document = self.resolve(&id, &token)?;
                let event = self.prepare_link(core, document, id, index).await?;
                Ok((
                    response(
                        StatusCode::NO_CONTENT,
                        "text/plain; charset=utf-8",
                        vec![],
                        app_origin,
                        None,
                        None,
                    ),
                    Some(ProtocolEvent::Link(event)),
                ))
            }
            Route::Action { id, index, token } => {
                if self.numbered_links {
                    return Err(missing());
                }
                let event = self.prepare_action(&id, &token, index)?;
                Ok((
                    response(
                        StatusCode::NO_CONTENT,
                        "text/plain; charset=utf-8",
                        vec![],
                        app_origin,
                        None,
                        None,
                    ),
                    Some(ProtocolEvent::Action(event)),
                ))
            }
        }
    }

    /// Whether this reading's document has been served. `notFound` once the
    /// token is released, expired or revoked.
    pub(crate) fn body_delivered(&self, id: &str, token: &str) -> Result<bool, AppError> {
        Ok(self.resolve(id, token)?.delivered.load(Ordering::SeqCst))
    }

    /// Reports bound image slot count vs protocol subresource hits for this
    /// document, alongside whether the host runtime requires fallback image
    /// hydration (Windows WebView2 < 122 lacking `ICoreWebView2_22`).
    pub(crate) fn subresource_status(
        &self,
        id: &str,
        token: &str,
    ) -> Result<BodySubresourceStatus, AppError> {
        let document = self.resolve(id, token)?;
        let runtime = self.webview_runtime_status();
        let hydrate_images = runtime.is_legacy();
        Ok(BodySubresourceStatus {
            bound_image_slots: document.bound_image_slots.load(Ordering::Relaxed),
            subresource_hits: document.subresource_hits.load(Ordering::Relaxed),
            hydrate_images,
            reactive_fallback_allowed: runtime.can_reactively_fallback(),
            legacy_webview_version: hydrate_images.then_some(runtime.version).flatten(),
        })
    }

    /// Resolves a bound raster image into a passive `data:image/...;base64,...`
    /// URL for legacy WebView2 runtimes whose cross-origin iframe subresources
    /// bypass Wry's custom protocol. Enforces the exact same token, policy,
    /// explicit grant, blocked-sender, and raster validation checks as
    /// `Route::Remote` / `Route::Part` / `Route::PartIndex`.
    pub(crate) async fn hydrate_image(
        &self,
        core: &MailxCore,
        id: &str,
        token: &str,
        source: BodyImageSource,
        policy: mailx_core::RemoteImagePolicy,
    ) -> Result<HydratedBodyImage, AppError> {
        if matches!(source, BodyImageSource::Data { .. }) {
            return Err(missing());
        }
        let image = self.preview_image(core, id, token, source, policy).await?;
        if !is_allowed_hydrated_raster_mime(&image.mime_type) {
            return Err(missing());
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
        Ok(HydratedBodyImage {
            data_url: format!("data:{};base64,{encoded}", image.mime_type),
            mime_type: image.mime_type,
        })
    }

    pub(crate) fn list_document_actions(
        &self,
        id: String,
        token: String,
    ) -> Result<DocumentActions, AppError> {
        let document = self.resolve(&id, &token)?;
        let items = document.actions.lock().map_err(|_| missing())?.clone();
        Ok(DocumentActions {
            document_token: token,
            items,
        })
    }

    fn prepare_action(
        &self,
        id: &str,
        token: &str,
        index: usize,
    ) -> Result<ActionItemRequest, AppError> {
        let document = self.resolve(id, token)?;
        let item = document
            .actions
            .lock()
            .map_err(|_| missing())?
            .get(index)
            .cloned()
            .ok_or_else(missing)?;
        Ok(ActionItemRequest {
            email_id: id.to_owned(),
            index,
            document_token: token.to_owned(),
            request_id: Uuid::new_v4().to_string(),
            item,
        })
    }

    pub(crate) async fn list_links(
        &self,
        core: &MailxCore,
        id: String,
        token: String,
    ) -> Result<BodyLinks, AppError> {
        let document = self.resolve(&id, &token)?;
        let links = document.binding.links(core).await?;
        self.resolve(&id, &token)?;
        Ok(BodyLinks {
            document_token: token,
            links: if self.numbered_links {
                links
                    .into_iter()
                    .enumerate()
                    .map(|(index, url)| ListedLink {
                        email_id: id.clone(),
                        index,
                        url,
                    })
                    .collect()
            } else {
                vec![]
            },
        })
    }

    pub(crate) async fn request_link(
        &self,
        core: &MailxCore,
        id: String,
        index: usize,
        token: String,
    ) -> Result<LinkRequest, AppError> {
        if !self.numbered_links {
            return Err(missing());
        }
        let document = self.resolve(&id, &token)?;
        self.prepare_link(core, document, id, index).await
    }

    async fn prepare_link(
        &self,
        core: &MailxCore,
        document: Document,
        id: String,
        index: usize,
    ) -> Result<LinkRequest, AppError> {
        let url = document.binding.link(core, index).await?;
        self.resolve(&id, &document.token)?;
        let request_id = Uuid::new_v4().to_string();
        let document_token = document.token.clone();
        let mut confirmations = self.confirmations.lock().map_err(|_| missing())?;
        confirmations.retain(|_, confirmation| Instant::now() < confirmation.document.expires_at);
        if confirmations.len() >= MAX_DOCUMENTS {
            confirmations.clear();
        }
        confirmations.insert(
            request_id.clone(),
            Confirmation {
                document,
                index,
                url: url.clone(),
            },
        );
        Ok(LinkRequest {
            email_id: id,
            index,
            url,
            document_token,
            request_id,
        })
    }

    /// Called only after a trusted main-window confirmation. Consuming the
    /// pending request prevents replay, and its document identity prevents an
    /// account edit or changed link mapping from opening a different target.
    pub(crate) async fn confirm_link(
        &self,
        core: &MailxCore,
        id: String,
        index: usize,
        token: String,
        request_id: String,
    ) -> Result<String, AppError> {
        let confirmation = {
            let mut confirmations = self.confirmations.lock().map_err(|_| missing())?;
            // A mismatched request must not consume a different dialog's grant.
            let pending = confirmations.get(&request_id).ok_or_else(missing)?;
            if pending.document.binding.email_id() != id
                || pending.index != index
                || pending.document.token != token
            {
                return Err(missing());
            }
            confirmations.remove(&request_id).ok_or_else(missing)?
        };
        self.resolve(&id, &token)?;
        let url = confirmation.document.binding.link(core, index).await?;
        self.resolve(&id, &token)?;
        if url != confirmation.url {
            return Err(missing());
        }
        Ok(url)
    }

    /// Resolves a sanitized link bound to an active document token for trusted
    /// main-window context-menu actions (copying or opening the real target URL).
    pub(crate) async fn resolve_link(
        &self,
        core: &MailxCore,
        id: &str,
        index: usize,
        token: &str,
    ) -> Result<String, AppError> {
        let document = self.resolve(id, token)?;
        let url = document.binding.link(core, index).await?;
        self.resolve(id, token)?;
        if !render::is_allowed_link(&url) {
            return Err(missing());
        }
        Ok(url)
    }

    /// Resolves a validated raster image bound to an active document token for
    /// the main-window in-app image lightbox, clipboard copy, or save-as.
    /// Remote images require the exact same explicit grant, security policy,
    /// and non-blocked-sender checks as `Route::Remote`.
    pub(crate) async fn preview_image(
        &self,
        core: &MailxCore,
        id: &str,
        token: &str,
        source: BodyImageSource,
        policy: mailx_core::RemoteImagePolicy,
    ) -> Result<render::InlineImage, AppError> {
        let document = self.resolve(id, token)?;
        let image = match source {
            BodyImageSource::Part { cid } => {
                if cid.is_empty() || cid.chars().any(char::is_control) {
                    return Err(missing());
                }
                document.binding.part(core, cid).await?
            }
            BodyImageSource::PartIndex { index } => {
                document.binding.part_index(core, index).await?
            }
            BodyImageSource::Data { index } => {
                let html = document.binding.document(core).await?;
                self.resolve(id, token)?;
                render::data_image_at(&html, index).map_err(|_| missing())?
            }
            BodyImageSource::Remote { index } => {
                if !document.remote_images
                    || matches!(policy, mailx_core::RemoteImagePolicy::Never)
                    || (matches!(policy, mailx_core::RemoteImagePolicy::Ask)
                        && !document.explicit_images)
                {
                    return Err(missing());
                }
                let sender_blocked = {
                    let core = core.clone();
                    let id_check = id.to_owned();
                    tokio::task::spawn_blocking(move || core.is_email_sender_blocked(&id_check))
                        .await
                        .map_err(|_| missing())??
                };
                if sender_blocked {
                    return Err(missing());
                }
                let image = core
                    .body_remote_image(document.binding.email()?, index)
                    .await?;
                if !self.resolve(id, token)?.remote_images {
                    return Err(missing());
                }
                image
            }
        };
        self.resolve(id, token)?;
        Ok(image)
    }

    /// The bytes and MIME type Save As writes: the image the reader shows, or
    /// the untouched original of an embedded image it only explains because of
    /// its size. Preview and clipboard copy never get the latter: those would
    /// decode it.
    pub(crate) async fn image_to_save(
        &self,
        core: &MailxCore,
        id: &str,
        token: &str,
        source: &BodyImageSource,
        policy: mailx_core::RemoteImagePolicy,
    ) -> Result<(Vec<u8>, String), AppError> {
        let error = match self
            .preview_image(core, id, token, source.clone(), policy)
            .await
        {
            Ok(image) => return Ok((image.bytes, image.mime_type)),
            Err(error) => error,
        };
        let image = match source {
            BodyImageSource::Part { cid } => EmbeddedImage::ContentId(cid.clone()),
            BodyImageSource::PartIndex { index } => EmbeddedImage::PartIndex(*index),
            BodyImageSource::Data { .. } | BodyImageSource::Remote { .. } => return Err(error),
        };
        let document = self.resolve(id, token)?;
        let original = document
            .binding
            .oversized_image(core, image)
            .await
            .map_err(|_| error)?;
        self.resolve(id, token)?;
        Ok((original.bytes, original.mime_type.to_owned()))
    }

    /// Resolves the original `http(s)` URL for a remote image slot bound to an
    /// active document token without making any network request. Works even
    /// while remote images are blocked.
    pub(crate) async fn resolve_remote_image_url(
        &self,
        core: &MailxCore,
        id: &str,
        index: usize,
        token: &str,
    ) -> Result<String, AppError> {
        let document = self.resolve(id, token)?;
        let url = core
            .body_remote_image_url(document.binding.email()?, index)
            .await?;
        self.resolve(id, token)?;
        if crate::commands::web_link(&url).is_none() {
            return Err(missing());
        }
        Ok(url)
    }

    /// Suggests a clean local filename (and canonical extension from the
    /// validated MIME type) for saving a body image.
    pub(crate) async fn suggested_image_filename(
        &self,
        core: &MailxCore,
        id: &str,
        token: &str,
        source: &BodyImageSource,
        mime_type: &str,
    ) -> (String, &'static str) {
        let ext = image_extension_for_mime(mime_type);
        let raw_name = match self.resolve(id, token).ok() {
            Some(document) => match source {
                BodyImageSource::Part { cid } => match document.binding.email().ok() {
                    Some(binding) => core
                        .body_part_filename(binding, Some(cid.clone()), None)
                        .await
                        .or_else(|| cid.split('@').next().map(str::to_owned)),
                    None => cid.split('@').next().map(str::to_owned),
                },
                BodyImageSource::PartIndex { index } => match document.binding.email().ok() {
                    Some(binding) => core.body_part_filename(binding, None, Some(*index)).await,
                    None => None,
                },
                BodyImageSource::Remote { index } => match document.binding.email().ok() {
                    Some(binding) => core
                        .body_remote_image_url(binding, *index)
                        .await
                        .ok()
                        .and_then(|url| filename_from_url(&url)),
                    None => None,
                },
                BodyImageSource::Data { .. } => None,
            },
            None => None,
        };
        let stem = raw_name
            .as_deref()
            .and_then(sanitize_image_stem)
            .unwrap_or_else(|| "image".to_owned());
        (format!("{stem}.{ext}"), ext)
    }
}

fn is_allowed_hydrated_raster_mime(mime_type: &str) -> bool {
    matches!(
        mime_type,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "image/bmp"
            | "image/x-icon"
    )
}

fn image_extension_for_mime(mime_type: &str) -> &'static str {
    match mime_type {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "image/x-icon" => "ico",
        // The reader shows these as PNG, so only an original still has them.
        "image/tiff" => "tif",
        "image/x-targa" => "tga",
        "image/vnd-ms.dds" => "dds",
        "image/vnd.radiance" => "hdr",
        "image/x-portable-anymap" => "pnm",
        "image/x-qoi" => "qoi",
        _ => "png",
    }
}

fn filename_from_url(raw_url: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    let segment = url.path_segments()?.next_back()?;
    if segment.is_empty() {
        return None;
    }
    percent_encoding::percent_decode_str(segment)
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

fn sanitize_image_stem(raw: &str) -> Option<String> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let stem = match base.rfind('.') {
        Some(index) if index > 0 => &base[..index],
        _ => base,
    };
    let cleaned: String = stem
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    let truncated: String = trimmed.chars().take(120).collect();
    let truncated = truncated.trim().trim_matches('.');
    if truncated.is_empty() || is_windows_reserved_stem(truncated) {
        return None;
    }
    Some(truncated.to_owned())
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum BodyImageSource {
    Part { cid: String },
    PartIndex { index: usize },
    Remote { index: usize },
    Data { index: usize },
}

/// Only the real app origin is allowed as frame ancestor; URL text from an
/// email, protocol request or IPC argument never contributes to this header.
#[cfg(test)]
mod tests;
