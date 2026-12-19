import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { i18n } from '@/i18n'
import { applyLanguage, initializeLanguage } from '@/i18n/locale'
import { DEFAULT_APPEARANCE, applyAppearance, cacheAppearance, cachedAppearance } from '@/lib/appearance'
import indexHtml from '../../../index.html?raw'
import bootJs from '../../../public/boot.js?raw'
import { consumePreauthLanguage, consumePreauthTheme } from './preauth-preferences'
import { WebAuthGate } from './web-auth-gate'

describe('WebPageControls and first-frame boot', () => {
  afterEach(() => {
    localStorage.clear()
    sessionStorage.clear()
    document.documentElement.classList.remove('dark')
    applyAppearance(DEFAULT_APPEARANCE)
    applyLanguage('zh-CN')
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    window.history.replaceState(null, '', '/')
  })

  it('switches language and cycles color mode directly on the unauthenticated WebAuthGate page', async () => {
    applyLanguage('zh-CN', 'zh-CN')
    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            authenticated: false,
            authMode: 'local',
            oidcEnabled: false,
            localEnabled: true,
            setupRequired: false,
            remoteMcpEnabled: false,
            mcpOAuthMode: 'disabled',
            mcpOAuthDcrEnabled: false,
            mcpOAuthDcrAllowedHosts: [],
            allowPrivateOutbound: false,
            allowedPrivateHosts: [],
            allowCustomProxies: false,
            bodyOrigin: '',
            csrfToken: null,
            user: null,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    render(
      <WebAuthGate>
        {() => <div>authed</div>}
      </WebAuthGate>,
    )

    expect(await screen.findByPlaceholderText(/邮箱/)).toBeInTheDocument()

    // Switch language from zh-CN -> en on the login page before signing in.
    await userEvent.click(screen.getByRole('button', { name: '切换语言' }))
    await userEvent.click(await screen.findByRole('button', { name: 'English' }))

    await waitFor(() => {
      expect(i18n.language).toBe('en')
    })
    expect(document.documentElement.lang).toBe('en')
    expect(screen.getByPlaceholderText(/Email/i)).toBeInTheDocument()
    expect(consumePreauthLanguage()).toBe('en')

    // Cycle theme: system -> light -> dark.
    const systemToggle = screen.getByRole('button', { name: /Appearance: Follow system/i })
    await userEvent.click(systemToggle)
    expect(cachedAppearance().theme).toBe('light')
    expect(document.documentElement.classList.contains('dark')).toBe(false)

    const lightToggle = screen.getByRole('button', { name: /Appearance: Light/i })
    await userEvent.click(lightToggle)
    expect(cachedAppearance().theme).toBe('dark')
    expect(document.documentElement.classList.contains('dark')).toBe(true)
    expect(consumePreauthTheme()).toBe('dark')
  })

  it('applies ?lang= query parameter on browser startup and records preauth language', () => {
    cacheAppearance(DEFAULT_APPEARANCE)
    window.history.replaceState(null, '', '/?lang=en')
    initializeLanguage()

    expect(i18n.language).toBe('en')
    expect(document.documentElement.lang).toBe('en')
    expect(JSON.parse(localStorage.getItem('mailx.language') || 'null')).toEqual({
      language: 'en',
      effectiveLocale: 'en',
    })
    expect(consumePreauthLanguage()).toBe('en')
  })

  it('keeps index.html free of inline scripts or styles under script-src self CSP', () => {
    expect(indexHtml).toContain('src="%BASE_URL%boot.js"')
    expect(indexHtml).toContain('name="color-scheme" content="light dark"')
    expect(indexHtml).not.toMatch(/<style\b/i)
    for (const tag of indexHtml.match(/<script\b[^>]*>[\s\S]*?<\/script>/gi) ?? []) {
      expect(tag).toMatch(/\bsrc=/i)
      expect(tag.replace(/<script\b[^>]*>|<\/script>/gi, '').trim()).toBe('')
    }
    expect(bootJs.length).toBeGreaterThan(100)
  })
})
