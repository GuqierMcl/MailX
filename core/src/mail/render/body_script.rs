//! Static host scripts injected into the isolated body document, plus their CSP
//! `'sha256-...'` hashes.
//!
//! Both hosts serve the same document shape: sanitized mail HTML, resource slots
//! rewritten to the host's own body origin, and — in `<head>`, before any
//! untrusted markup — these scripts. They never read or transmit the document
//! token or the email id; the parent frame identifies them by `event.source`.
//!
//! The scripts are deliberately written defensively: every native getter and
//! method is captured from the prototype before untrusted HTML parses, so a
//! crafted message cannot clobber them, and each entry point validates its own
//! arguments before doing anything.

use std::sync::OnceLock;

use super::csp_sha256_hash;

/// Progressive-enhancement CSS for auto-sized conversation cards. Keeps vertical
/// scrolling enabled in the document stylesheet by default until the host script
/// toggles `.mailx-autosize-active` after parent ACK; the parent frame pairs this
/// with `scrolling="no"` while un-clamped and un-timed-out (and reverts to a
/// scrollable 400px box after the 1.5s ACK timeout or removes `scrolling="no"`
/// when clamped at 16000px). Keeping `overflow:hidden` on `html`/`body` (and
/// enabling horizontal scroll on `.mailx-page.mailx-wide` only when content
/// actually overflows horizontally) avoids creating a subframe scroll layer that
/// traps trackpad wheel scrolling in macOS WKWebView.
pub const AUTOSIZE_CSS: &str = "html,body{height:auto;min-height:0}.mailx-page{min-height:0;padding:6px 16px 8px}.mailx-body{min-height:0;margin:-6px -16px -8px;padding:6px 16px 8px}html.mailx-autosize-active,html.mailx-autosize-active body{overflow:hidden}html.mailx-autosize-active .mailx-page.mailx-wide{overflow-x:auto;overflow-y:hidden;overscroll-behavior-y:auto}html.mailx-autosize-clamped,html.mailx-autosize-clamped body{overflow:auto}";

/// Static host-only height & focus reporter placed in `<head>` before any untrusted
/// HTML parses. Caches native prototype getters/methods up front to resist DOM
/// clobbering, never reads or sends the document token, toggles `.mailx-autosize-active`
/// only after the trusted parent acknowledges receipt (`mailx:body-height-ack`),
/// responds to parent `mailx:body-height-probe` on load, notifies parent on
/// pointerdown/focus (`mailx:body-focus`) so clicking a body selects its card,
/// and switches back to `.mailx-autosize-clamped` above 16000px or when parent
/// requests `overflow:'auto'`.
pub const AUTOSIZE_SCRIPT: &str = "(function(){var MAX=16000;var doc=document;var parentWin=window.parent;var bodyDesc=Object.getOwnPropertyDescriptor(Document.prototype,'body')||(typeof HTMLDocument!=='undefined'?Object.getOwnPropertyDescriptor(HTMLDocument.prototype,'body'):null);var docElDesc=Object.getOwnPropertyDescriptor(Document.prototype,'documentElement');var addEvt=EventTarget.prototype.addEventListener;var getRect=Element.prototype.getBoundingClientRect;var clsAdd=DOMTokenList.prototype.add;var clsRm=DOMTokenList.prototype.remove;var RO=window.ResizeObserver;var rAF=window.requestAnimationFrame;var post=parentWin&&typeof parentWin.postMessage==='function'?parentWin.postMessage.bind(parentWin):null;if(!post||!bodyDesc||!bodyDesc.get||!docElDesc||!docElDesc.get)return;var lastH=-1,lastClamped=null,parentAllowsHide=false,scheduled=false;function getBody(){return bodyDesc.get.call(doc);}function getDocEl(){return docElDesc.get.call(doc);}function applyOverflow(){var de=getDocEl();var cl=de&&de.classList;if(!cl)return;if(parentAllowsHide&&!lastClamped){clsRm.call(cl,'mailx-autosize-clamped');clsAdd.call(cl,'mailx-autosize-active');}else if(lastClamped||!parentAllowsHide){clsRm.call(cl,'mailx-autosize-active');clsAdd.call(cl,'mailx-autosize-clamped');}}function measure(force){scheduled=false;var b=getBody(),de=getDocEl();if(!b||!de)return;var root=b.firstElementChild;if(!root)return;var wide=root.scrollWidth>root.clientWidth+1;if(root.classList){if(wide)clsAdd.call(root.classList,'mailx-wide');else clsRm.call(root.classList,'mailx-wide');}var rectH=getRect.call(root).height||0;var rootH=root.scrollHeight||0;var sbH=wide?Math.max(0,(root.offsetHeight||0)-(root.clientHeight||0)):0;var h=Math.max(rectH,rootH+sbH);if(de.scrollHeight>de.clientHeight)h=Math.max(h,de.scrollHeight);h=Math.ceil(h);var clamped=h>MAX;var reported=clamped?MAX:h;if(force||reported!==lastH||clamped!==lastClamped){lastH=reported;lastClamped=clamped;applyOverflow();post({type:'mailx:body-height',height:reported,clamped:clamped},'*');}}function schedule(){if(scheduled)return;scheduled=true;if(typeof rAF==='function')rAF(function(){measure(false);});else setTimeout(function(){measure(false);},16);}function notifyFocus(){post({type:'mailx:body-focus'},'*');}function onMsg(ev){if(!ev||ev.source!==parentWin||!ev.data||typeof ev.data!=='object')return;if(ev.data.type==='mailx:body-height-ack'){parentAllowsHide=ev.data.overflow==='hidden';applyOverflow();}else if(ev.data.type==='mailx:body-height-probe'){measure(true);}}function start(){var b=getBody(),de=getDocEl();if(!b||!de)return;var root=b.firstElementChild;if(!root)return;addEvt.call(window,'message',onMsg);addEvt.call(doc,'pointerdown',notifyFocus,true);addEvt.call(win,'focus',notifyFocus);if(typeof RO==='function')new RO(schedule).observe(root);addEvt.call(doc,'toggle',schedule,true);addEvt.call(doc,'load',schedule,true);addEvt.call(doc,'error',schedule,true);addEvt.call(window,'load',schedule);measure(true);}if(doc.readyState==='loading')addEvt.call(doc,'DOMContentLoaded',start,{once:true});else start();})();";

/// Static host-only link context-menu interceptor placed in `<head>` before any
/// untrusted HTML parses. Caches native prototype getters/methods up front to
/// resist DOM clobbering, never reads or sends the document token or email ID,
/// intercepts `contextmenu` only on bound `/link/` and `/action/` anchors so
/// right-clicking a link opens MailX's own menu (preventing the WebView or
/// browser from copying the internal body address and document token), and
/// notifies the parent to dismiss an open menu on non-secondary pointerdown,
/// Escape, or scroll.
///
/// Recognises both bound shapes: the desktop custom protocol
/// (`mailx-body://localhost/link/{id}/{n}`) and the web body origin
/// (`{body}/body/{id}/{token}/link/{n}`). A web anchor is accepted only when its
/// origin equals the document's own URL origin — read from `location.href`
/// rather than `location.origin`, which is opaque inside a sandboxed frame.
pub const LINK_MENU_SCRIPT: &str = "(function(){var doc=document;var win=window;var parentWin=win.parent;var post=parentWin&&typeof parentWin.postMessage==='function'?parentWin.postMessage.bind(parentWin):null;var addEvt=EventTarget.prototype.addEventListener;var prevent=Event.prototype.preventDefault;var closest=Element.prototype.closest;var getAttr=Element.prototype.getAttribute;var getRect=Element.prototype.getBoundingClientRect;var getSel=typeof win.getSelection==='function'?win.getSelection.bind(win):null;var selToStr=typeof Selection!=='undefined'&&Selection.prototype&&typeof Selection.prototype.toString==='function'?Selection.prototype.toString:null;var URLCtor=win.URL;var targetDesc=Object.getOwnPropertyDescriptor(Event.prototype,'target');var nodeTypeDesc=Object.getOwnPropertyDescriptor(Node.prototype,'nodeType');var parentElDesc=Object.getOwnPropertyDescriptor(Node.prototype,'parentElement');var clientXDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'clientX');var clientYDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'clientY');var buttonDesc=Object.getOwnPropertyDescriptor(MouseEvent.prototype,'button');var keyDesc=Object.getOwnPropertyDescriptor(KeyboardEvent.prototype,'key');if(!post||!addEvt||!prevent||!closest||!getAttr||!getRect||!URLCtor||!targetDesc||!targetDesc.get||!nodeTypeDesc||!nodeTypeDesc.get||!parentElDesc||!parentElDesc.get)return;var ownOrigin=null;try{ownOrigin=new URLCtor(win.location.href).origin;}catch(_){ownOrigin=null;}function dismiss(){try{post({type:'mailx:body-dismiss-menu'},'*');}catch(_){}}function bound(u){if(u.protocol==='mailx-body:'&&u.hostname==='localhost')return true;if(u.protocol==='http:'&&u.hostname==='mailx-body.localhost')return true;return Boolean(ownOrigin)&&ownOrigin!=='null'&&u.origin===ownOrigin;}function onContext(ev){try{var t=targetDesc.get.call(ev);if(!t){dismiss();return;}var el=nodeTypeDesc.get.call(t)===1?t:parentElDesc.get.call(t);var a=el?closest.call(el,'a[href]'):null;if(!a){dismiss();return;}var href=getAttr.call(a,'href');if(!href){dismiss();return;}var u=new URLCtor(href);if(!bound(u)){dismiss();return;}var parts=u.pathname.split('/');var n=parts.length;var route='';var raw='';if(n===4&&(parts[1]==='link'||parts[1]==='action')){route=parts[1];raw=parts[3];}else if(n>=4&&(parts[n-2]==='link'||parts[n-2]==='action')){route=parts[n-2];raw=parts[n-1];}else{dismiss();return;}if(!/^(0|[1-9]\\d*)$/.test(raw)){dismiss();return;}var idx=Number(raw);if(!Number.isSafeInteger(idx)||idx<0){dismiss();return;}prevent.call(ev);var x=clientXDesc&&clientXDesc.get?clientXDesc.get.call(ev):0;var y=clientYDesc&&clientYDesc.get?clientYDesc.get.call(ev):0;if(!Number.isFinite(x)||!Number.isFinite(y)||(x<=0&&y<=0)){var r=getRect.call(a);if(!r.width&&!r.height&&el&&el!==a)r=getRect.call(el);x=r.left+Math.min(16,(r.width||0)/2);y=r.top+(r.height||0)/2;}var sel='';if(getSel){var s=getSel();if(s){sel=(selToStr?selToStr.call(s):String(s)).slice(0,1000000);}}post({type:'mailx:body-link-menu',kind:route,index:idx,x:x,y:y,selection:sel},'*');}catch(_){dismiss();}}function onPointer(ev){try{var btn=buttonDesc&&buttonDesc.get?buttonDesc.get.call(ev):0;if(btn!==2)dismiss();}catch(_){}}function onKey(ev){try{var k=keyDesc&&keyDesc.get?keyDesc.get.call(ev):'';if(k==='Escape')dismiss();}catch(_){}}addEvt.call(doc,'contextmenu',onContext,true);addEvt.call(doc,'pointerdown',onPointer,true);addEvt.call(doc,'keydown',onKey,true);addEvt.call(doc,'scroll',dismiss,true);addEvt.call(win,'scroll',dismiss,true);})();";

pub fn autosize_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| csp_sha256_hash(AUTOSIZE_SCRIPT))
}

pub fn link_menu_script_hash() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| csp_sha256_hash(LINK_MENU_SCRIPT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_carry_no_document_capability() {
        for script in [AUTOSIZE_SCRIPT, LINK_MENU_SCRIPT] {
            assert!(
                !script.contains("documentToken"),
                "script must not name the token"
            );
            assert!(
                !script.contains("token="),
                "script must not build a token URL"
            );
        }
    }

    #[test]
    fn the_link_script_accepts_both_bound_shapes_but_nothing_else() {
        // Guard against a later edit quietly widening the origin check.
        assert!(LINK_MENU_SCRIPT.contains("u.protocol==='mailx-body:'&&u.hostname==='localhost'"));
        assert!(LINK_MENU_SCRIPT.contains("u.origin===ownOrigin"));
        assert!(LINK_MENU_SCRIPT.contains("parts[n-2]"));
        assert!(!LINK_MENU_SCRIPT.contains("u.origin==='*'"));
    }

    #[test]
    fn hashes_are_stable_sha256_sources() {
        assert!(link_menu_script_hash().starts_with("'sha256-"));
        assert!(autosize_script_hash().starts_with("'sha256-"));
        assert_ne!(link_menu_script_hash(), autosize_script_hash());
    }
}
