import { convertFileSrc } from '@tauri-apps/api/core'
import { getActiveWebBodyOrigin } from '@/features/web-auth/auth-api'
import { currentHost, currentTransport } from './env'

/**
 * The reading sandbox. Both hosts serve the document with a script-hash
 * whitelist and an opaque origin: the only script that may run is the shared
 * host link interceptor, and the frame gets no same-origin access to the body
 * listener or the app. The attribute here and the response CSP must agree — the
 * server drops `allow-same-origin` for documents even though its resource
 * responses keep it.
 */
export function bodySandbox(): 'allow-scripts' | 'allow-same-origin' {
  return servesScriptedBody() ? 'allow-scripts' : 'allow-same-origin'
}

/** Whether the frame is served a document whose CSP allows the host script. */
export function bodyScriptsEnabled(): boolean {
  return servesScriptedBody()
}

function servesScriptedBody(): boolean {
  return currentHost() === 'desktop' || currentTransport() === 'http'
}

/** Desktop can fall back to fixed-height scrolling cards if a WebView layout issue surfaces. */
export function bodyAutoSizeEnabled(): boolean {
  if (currentTransport() === 'http') return false
  if (typeof import.meta !== 'undefined' && import.meta.env?.VITE_MAILX_DISABLE_BODY_AUTOSIZE === '1') return false
  try {
    if (typeof window !== 'undefined' && window.localStorage?.getItem('mailx.disableBodyAutosize') === '1') return false
  } catch {
    // Ignore storage access errors in restricted environments.
  }
  return true
}

/** Where the isolated reading document is served from: custom protocol or the body listener. */
export function bodyDocumentUrl(
  emailId: string,
  documentToken: string,
  options: { dark: boolean; autoSize: boolean },
): string {
  if (currentHost() === 'browser') {
    const base = getActiveWebBodyOrigin() ?? window.location.origin
    const url = new URL(`${base}/body/${encodeURIComponent(emailId)}/${encodeURIComponent(documentToken)}/document`)
    if (options.dark) url.searchParams.set('scheme', 'dark')
    if (options.autoSize) url.searchParams.set('autosize', '1')
    return url.href
  }
  const url = new URL(convertFileSrc('', 'mailx-body'))
  url.pathname = `/document/${encodeURIComponent(emailId)}`
  url.searchParams.set('token', documentToken)
  if (options.dark) url.searchParams.set('scheme', 'dark')
  if (options.autoSize) url.searchParams.set('autosize', '1')
  return url.href
}
