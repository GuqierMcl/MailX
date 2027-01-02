import { StrictMode } from 'react'
import { CSPProvider } from '@base-ui/react/csp-provider'
import { createRoot } from 'react-dom/client'
import './index.css'
import App from './App.tsx'
import { host, isMac, os, transport } from './lib/host'
import { bootInstanceId } from './lib/instance-storage'
import { applyAppearance, cachedAppearance, installCrossTabAppearanceSync } from './lib/appearance'
import { installBrowserDefaultGuards } from './lib/browser-defaults'
import { initializeLanguage, installCrossTabLanguageSync } from './i18n/locale'

// Apply the last known appearance before the first paint to avoid a flash;
// the core's settings replace it once IPC answers.
const bootInstance = transport === 'http' ? bootInstanceId() : undefined
applyAppearance(cachedAppearance(bootInstance))
// macOS puts a window material behind the webview before JS runs; pre-enabling
// translucency avoids an opaque first frame before `window_get_chrome` replies.
if (host === 'desktop' && isMac) {
  document.documentElement.setAttribute('data-translucent', '')
}
// The desktop shell's platform, for rendering rules verified inside its webview
// (index.css restores text weight on 1x macOS screens). Set before the first text
// paint: a late switch would change glyph weight visibly.
if (host === 'desktop') document.documentElement.setAttribute('data-os', os)
const localeReady = initializeLanguage(bootInstance)
if (host === 'browser') {
  installCrossTabAppearanceSync()
  installCrossTabLanguageSync()
}

// A packaged app should not act like a browser tab. Development builds keep
// reload and the inspector for working on the UI.
if (import.meta.env.PROD && host === 'desktop') installBrowserDefaultGuards()

const mount = () => {
  createRoot(document.getElementById('root')!).render(
    <StrictMode>
      {/* The desktop CSP (style-src 'self') blocks the <style> tags Base UI would
          inject to hide native scrollbars; index.css carries those rules instead. */}
      <CSPProvider disableStyleElements>
        <App />
      </CSPProvider>
    </StrictMode>,
  )
}

if (localeReady) void localeReady.finally(mount)
else mount()
