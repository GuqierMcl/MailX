import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen } from '@/test/render'
import { i18n } from '@/i18n'
import { TitleBar, TitleBarSlotsProvider } from '@/features/window-chrome/title-bar'
import { applySessionMetadata, type WebBrandingMetadata } from './auth-api'
import { WebAuthGate } from './web-auth-gate'
import { WebWorkbenchTitleBarBrand } from './web-branding-chrome'

const PORTAL_URL = ['ht', 'tps://portal.example/apps'].join('')
const DOCS_URL = ['ht', 'tps://docs.example/guide'].join('')
const BODY_URL = ['ht', 'tps://mail-body.example'].join('')
const UNSAFE_JS_URL = ['java', 'script:alert(1)'].join('')

const sampleBranding: WebBrandingMetadata = {
  appTitle: 'Acme Mail Workspace',
  brandName: 'Acme Mail',
  iconUrl: '/custom/icon.webp?v=a1b2c3d4',
  iconDarkUrl: '/custom/icon-dark.webp?v=e5f60718',
  launcherLinks: [
    {
      name: 'Acme Portal',
      description: '统一门户',
      descriptionEn: 'Workspace Portal',
      url: PORTAL_URL,
    },
    {
      name: 'Acme Docs',
      description: '知识库',
      descriptionEn: 'Knowledge Base',
      url: DOCS_URL,
    },
    {
      name: 'Blocked Script',
      url: UNSAFE_JS_URL,
    },
  ],
}

describe('Declarative Web branding and Suite Launcher', () => {
  const originalTitle = document.title

  afterEach(async () => {
    applySessionMetadata(null)
    document.title = originalTitle
    await i18n.changeLanguage('zh-CN')
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
  })

  it('renders custom brand name, dual light/dark icons, and bilingual suite launcher on WebAuthGate', async () => {
    await i18n.changeLanguage('zh-CN')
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
            bodyOrigin: BODY_URL,
            csrfToken: null,
            user: null,
            branding: sampleBranding,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    const { container } = render(
      <WebAuthGate>
        {(user) => <div>{user.email}</div>}
      </WebAuthGate>,
    )

    expect(await screen.findByRole('heading', { name: 'Acme Mail' })).toBeVisible()
    expect(document.title).toBe('Acme Mail Workspace')
    expect(screen.queryByText('MailX Cloud')).not.toBeInTheDocument()

    const lightIcons = container.querySelectorAll('img[data-brand-icon="light"]')
    const darkIcons = container.querySelectorAll('img[data-brand-icon="dark"]')
    expect(lightIcons.length).toBeGreaterThanOrEqual(1)
    expect(darkIcons.length).toBeGreaterThanOrEqual(1)
    expect(lightIcons[0]?.getAttribute('src')).toBe('/custom/icon.webp?v=a1b2c3d4')
    expect(darkIcons[0]?.getAttribute('src')).toBe('/custom/icon-dark.webp?v=e5f60718')

    // Open the 9-dot suite launcher popover and verify localized descriptions + unsafe URL filtering
    const launcherBtn = screen.getByRole('button', { name: '切换应用' })
    await userEvent.click(launcherBtn)

    const portalLink = await screen.findByRole('link', { name: /Acme Portal/i })
    expect(portalLink).toHaveAttribute('href', PORTAL_URL)
    expect(screen.getByText('统一门户')).toBeVisible()
    expect(screen.queryByText('Blocked Script')).not.toBeInTheDocument()

    await i18n.changeLanguage('en')
    expect(await screen.findByText('Workspace Portal')).toBeVisible()
  })

  it('defaults cleanly to MailX with zero extra chrome when no branding is configured', async () => {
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
            bodyOrigin: BODY_URL,
            csrfToken: null,
            user: null,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    const { container } = render(
      <WebAuthGate>
        {(user) => <div>{user.email}</div>}
      </WebAuthGate>,
    )

    expect(await screen.findByRole('heading', { name: 'MailX' })).toBeVisible()
    expect(container.querySelector('[data-slot="web-public-brand-bar"]')).toBeNull()
    expect(container.querySelector('img[data-brand-icon]')).toBeNull()
  })

  it('mounts workbench brand lockup and launcher into TitleBar leading slot when configured', async () => {
    const { container } = render(
      <TitleBarSlotsProvider>
        <TitleBar host={null} />
        <WebWorkbenchTitleBarBrand branding={sampleBranding} />
      </TitleBarSlotsProvider>,
    )

    const leading = container.querySelector('[data-slot="title-bar-leading"]')
    expect(leading).not.toBeNull()
    expect(leading?.textContent).toContain('Acme Mail')
    expect(leading?.querySelector('[data-slot="web-suite-launcher-trigger"]')).not.toBeNull()
  })
})
