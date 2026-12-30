import { convertFileSrc } from '@tauri-apps/api/core'
import { getActiveWebBodyOrigin } from '@/features/web-auth/auth-api'
import type { TranslationComparisonStyle } from '@/generated/accounts'
import { currentHost, currentTransport } from './env'

/**
 * The reading sandbox. Desktop frames run the body's own script for height
 * reporting and stay opaque; web frames are scriptless by server CSP.
 * In dual-origin mode (`bodyOrigin` configured), `allow-same-origin` pairs with
 * the isolated body origin; in zero-config single-port mode (`bodyOrigin` empty),
 * an empty sandbox attribute enforces an opaque unique origin.
 */
export function bodySandbox(): 'allow-scripts' | 'allow-same-origin' | '' {
  if (currentHost() === 'desktop') return 'allow-scripts'
  return getActiveWebBodyOrigin() ? 'allow-same-origin' : ''
}

export function bodyScriptsEnabled(): boolean {
  return currentHost() === 'desktop'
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
  options: { dark: boolean; autoSize: boolean; bilingualStyle?: TranslationComparisonStyle; inConversation?: boolean },
): string {
  if (currentHost() === 'browser') {
    const base = getActiveWebBodyOrigin() || window.location.origin
    const url = new URL(`${base}/body/${encodeURIComponent(emailId)}/${encodeURIComponent(documentToken)}/document`)
    if (options.dark) url.searchParams.set('scheme', 'dark')
    if (options.autoSize) url.searchParams.set('autosize', '1')
    if (options.bilingualStyle) url.searchParams.set('bilingual', options.bilingualStyle)
    if (options.inConversation) url.searchParams.set('conversation', '1')
    return url.href
  }
  const url = new URL(convertFileSrc('', 'mailx-body'))
  url.pathname = `/document/${encodeURIComponent(emailId)}`
  url.searchParams.set('token', documentToken)
  if (options.dark) url.searchParams.set('scheme', 'dark')
  if (options.autoSize) url.searchParams.set('autosize', '1')
  if (options.bilingualStyle) url.searchParams.set('bilingual', options.bilingualStyle)
  if (options.inConversation) url.searchParams.set('conversation', '1')
  return url.href
}

/** Where a prepared standalone print document is served on the self-hosted web host. */
export function bodyPrintUrl(printToken: string): string {
  const base = getActiveWebBodyOrigin() || window.location.origin
  return new URL(`${base}/body/print/${encodeURIComponent(printToken)}`).href
}
