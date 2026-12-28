// Appended to Tauri's IPC setup, which runs before the scripts that install
// `invoke`, callbacks and the global API. WebView2 runs every initialization
// script in every frame (wry ignores main-frame-only there), so an untrusted
// subframe (or an isolated top-level `mailx-body` print window) would otherwise
// get the IPC bridge. Freezing the internals makes those later scripts fail in
// subframes and isolated body origins while keeping trusted app windows intact.
;(function () {
  var loc = window.location
  var isBodyOrigin = Boolean(
    loc && (loc.protocol === 'mailx-body:' || loc.hostname === 'mailx-body.localhost'),
  )
  if (window.top === window && !isBodyOrigin) return
  for (const name of ['__TAURI__', '__TAURI_IIFE__']) {
    Object.defineProperty(window, name, { value: undefined })
  }
  const internals = window.__TAURI_INTERNALS__
  if (internals) {
    Object.freeze(internals.plugins)
    Object.freeze(internals)
  }
})()
