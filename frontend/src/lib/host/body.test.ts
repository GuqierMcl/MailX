import { afterEach, describe, expect, it, vi } from 'vitest'

/** Loads the host body module against one shell and transport. */
async function loadBody(env: { host: 'desktop' | 'browser'; webTransport: boolean }) {
  vi.resetModules()
  vi.doMock('@/lib/host/env', () => ({
    currentHost: () => env.host,
    currentTransport: () => {
      if (env.webTransport) return 'http'
      return env.host === 'desktop' ? 'ipc' : 'mock'
    },
  }))
  vi.doMock('@/features/web-auth/auth-api', () => ({ getActiveWebBodyOrigin: () => null }))
  return import('./body')
}

afterEach(() => {
  vi.doUnmock('@/lib/host/env')
  vi.doUnmock('@/features/web-auth/auth-api')
  vi.resetModules()
})

describe('host body decisions', () => {
  it('lets desktop frames run scripts and keeps browser frames same-origin only', async () => {
    const desktop = await loadBody({ host: 'desktop', webTransport: false })
    expect(desktop.bodySandbox()).toBe('allow-scripts')
    expect(desktop.bodyScriptsEnabled()).toBe(true)
    const browser = await loadBody({ host: 'browser', webTransport: true })
    expect(browser.bodySandbox()).toBe('allow-same-origin')
    expect(browser.bodyScriptsEnabled()).toBe(false)
  })

  it('disables auto-size while the web transport serves the body', async () => {
    const browser = await loadBody({ host: 'browser', webTransport: true })
    expect(browser.bodyAutoSizeEnabled()).toBe(false)
    const desktop = await loadBody({ host: 'desktop', webTransport: false })
    expect(desktop.bodyAutoSizeEnabled()).toBe(true)
  })

  it('builds the body listener path for the web document', async () => {
    const browser = await loadBody({ host: 'browser', webTransport: true })
    const url = new URL(browser.bodyDocumentUrl('mail-1', 'tok-1', { dark: true, autoSize: true }))
    expect(url.origin).toBe(window.location.origin)
    expect(url.pathname).toBe('/body/mail-1/tok-1/document')
    expect(url.searchParams.get('scheme')).toBe('dark')
    expect(url.searchParams.get('autosize')).toBe('1')

    const plain = new URL(browser.bodyDocumentUrl('mail-1', 'tok-1', { dark: false, autoSize: false }))
    expect(plain.searchParams.has('scheme')).toBe(false)
    expect(plain.searchParams.has('autosize')).toBe(false)
  })
})
