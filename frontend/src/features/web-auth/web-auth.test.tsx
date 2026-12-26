import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { createHttpClient } from '@/lib/http-client'
import { errorText } from '@/i18n/errors'
import {
  applySessionMetadata,
  getActiveCsrfToken,
  getActiveWebBodyOrigin,
} from './auth-api'
import { WebAccountButton, WebInstanceSecuritySummary, WebRemoteMcpOAuthClients } from './web-account-security'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { WebAuthGate } from './web-auth-gate'

const instanceSecurity = {
  remoteMcpEnabled: true,
  mcpOAuthMode: 'builtin',
  mcpOAuthDcrEnabled: true,
  mcpOAuthDcrAllowedHosts: ['client.example.test'],
  allowPrivateOutbound: false,
  allowedPrivateHosts: ['imap.example.test'],
  allowCustomProxies: false,
} satisfies import('./auth-api').WebInstanceSecurity

describe('HttpMailxClient and WebAuthGate', () => {
  afterEach(() => {
    applySessionMetadata(null)
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    window.history.replaceState(null, '', '/')
  })

  it('shows the configured callback and private hosts in the security summary', () => {
    render(<WebInstanceSecuritySummary security={instanceSecurity} />)
    expect(screen.getByText('client.example.test')).toBeVisible()
    expect(screen.getByText('imap.example.test')).toBeVisible()
  })

  it('attaches X-CSRF-Token on mutating HTTP calls and triggers session expiration on 401', async () => {
    applySessionMetadata({
      expiresAt: null,
      authenticated: true,
      authMode: 'both',
      oidcEnabled: true,
      localEnabled: true,
      setupRequired: false,
      ...instanceSecurity,
      bodyOrigin: 'https://mail-body.example.com/',
      csrfToken: 'csrf-test-123',
      user: {
        id: 'u-1',
        email: 'alice@example.com',
        displayName: 'Alice',
        role: 'member',
        provider: 'oidc',
        totpEnabled: false,
      },
    })
    expect(getActiveCsrfToken()).toBe('csrf-test-123')
    expect(getActiveWebBodyOrigin()).toBe('https://mail-body.example.com')

    const fetchMock = vi.fn<typeof fetch>()
    fetchMock.mockResolvedValueOnce(
      new Response(JSON.stringify({ ok: true, data: [] }), {
        status: 200,
        headers: { 'Content-Type': 'application/json' },
      }),
    )
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            id: 'draft-1',
            accountId: 'acc-1',
            revision: 1,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({ ok: false, error: { code: 'unauthenticated', message: 'Expired' } }),
        { status: 401, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    const client = createHttpClient()
    await expect(client.listAccounts()).resolves.toEqual([])
    const [, getInit] = fetchMock.mock.calls[0]!
    expect(new Headers(getInit?.headers).get('X-CSRF-Token')).toBeNull()

    await client.createDraft({
      accountId: 'acc-1',
      to: [],
      cc: [],
      bcc: [],
      subject: '',
      bodyHtml: '',
      clientMutationId: 'mut-1',
    })
    const [, postInit] = fetchMock.mock.calls[1]!
    expect(new Headers(postInit?.headers).get('X-CSRF-Token')).toBe('csrf-test-123')

    await expect(client.listAccounts()).rejects.toMatchObject({ code: 'unauthenticated' })
    expect(getActiveCsrfToken()).toBeNull()
  })

  it.each(['json', 'binary'])('propagates session cancellation during a pending %s request', async (kind) => {
    const controller = new AbortController()
    const client = createHttpClient(controller.signal)
    vi.stubGlobal('fetch', (_url: string, init: RequestInit) => new Promise<Response>((_, reject) => {
      init.signal!.addEventListener('abort', () => reject(init.signal!.reason), { once: true })
    }))
    const pending = kind === 'json' ? client.listAccounts() : client.saveAttachmentArchive('email', ['file'])
    controller.abort()
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' })
  })

  it.each(['json', 'binary error', 'blob'])('preserves cancellation while reading the %s response', async (kind) => {
    const controller = new AbortController()
    const client = createHttpClient(controller.signal)
    const cancel = async () => {
      controller.abort()
      throw new TypeError('Response stream was closed')
    }
    vi.stubGlobal('fetch', async () => ({ ok: kind !== 'binary error', json: cancel, blob: cancel }))
    const pending = kind === 'json' ? client.listAccounts() : client.saveAttachmentArchive('email', ['file'])
    await expect(pending).rejects.toMatchObject({ name: 'AbortError' })
  })

  it('keeps network failures distinct from localized session errors', async () => {
    const client = createHttpClient()
    vi.stubGlobal('fetch', vi.fn().mockRejectedValueOnce(new TypeError('offline'))
      .mockResolvedValueOnce(Response.json({ ok: false, error: { code: 'csrf_invalid' } }, { status: 403 }))
      .mockResolvedValueOnce(Response.json({ ok: false, error: { code: 'unauthenticated' } }, { status: 401 })))
    await expect(client.listAccounts()).rejects.toMatchObject({ failure: { code: 'transport' } })
    expect(await client.saveAttachmentArchive('email', ['file']).catch(errorText)).toBe('登录状态已变化，请核对当前账号后重试。')
    expect(await client.listAccounts().catch(errorText)).toBe('登录已过期，请重新登录。')
  })

  it('renders unified 2-step local admin setup flow with QR + live TOTP check + recovery codes and enters workbench', async () => {
    const fetchMock = vi.fn<typeof fetch>()
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            authenticated: false,
            authMode: 'both',
            oidcEnabled: true,
            localEnabled: true,
            setupRequired: true,
            ...instanceSecurity,
            bodyOrigin: '',
            csrfToken: null,
            user: null,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            prepareToken: 'prep-tok-1',
            totpSecret: 'JBSWY3DPEHPK3PXP',
            otpauthUri: 'otpauth://totp/MailX:admin@example.com?secret=JBSWY3DPEHPK3PXP&issuer=MailX',
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            totpSecret: 'JBSWY3DPEHPK3PXP',
            otpauthUri: 'otpauth://totp/MailX:admin@example.com?secret=JBSWY3DPEHPK3PXP&issuer=MailX',
            recoveryCodes: ['AAAA-1111', 'BBBB-2222'],
            session: {
              authenticated: true,
              authMode: 'both',
              oidcEnabled: true,
              localEnabled: true,
              setupRequired: false,
              ...instanceSecurity,
              bodyOrigin: '',
              csrfToken: 'csrf-after-setup',
              user: {
                id: 'admin-1',
                email: 'admin@example.com',
                displayName: 'Admin',
                role: 'admin',
                provider: 'local',
                totpEnabled: true,
              },
            },
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    render(
      <WebAuthGate>
        {(user) => <div data-testid="authed-user">{user.email}</div>}
      </WebAuthGate>,
    )

    expect(await screen.findByRole('button', { name: /OIDC/i })).toBeInTheDocument()
    expect(screen.getByText(/或创建本地管理员账号|or create a local administrator account/i)).toBeVisible()
    expect(screen.queryByPlaceholderText(/Setup Token/i)).not.toBeInTheDocument()
    await userEvent.type(screen.getByPlaceholderText(/邮箱|Email/i), 'admin@example.com')
    await userEvent.type(screen.getByPlaceholderText(/密码|Password/i), 'StrongPass!123')
    await userEvent.click(screen.getByRole('button', { name: /下一步：绑定两步验证|Next: Set up 2FA/i }))

    expect(await screen.findByText('JBSWY3DPEHPK3PXP')).toBeInTheDocument()
    expect(screen.getByTestId('totp-qr-code')).toBeInTheDocument()
    await userEvent.type(screen.getByPlaceholderText(/123456/), '654321')
    await userEvent.click(screen.getByRole('button', { name: /验证并创建管理员|Verify & create admin/i }))

    expect(await screen.findByText('AAAA-1111')).toBeInTheDocument()
    const continueBtn = screen.getByRole('button', { name: /继续：连接我的邮箱|Continue: Connect mailboxes/i })
    expect(continueBtn).toBeDisabled()

    await userEvent.click(screen.getByRole('checkbox'))
    expect(continueBtn).toBeEnabled()
    await userEvent.click(continueBtn)

    await waitFor(() => {
      expect(screen.getByTestId('authed-user')).toHaveTextContent('admin@example.com')
    })
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/v1/auth/local/setup/prepare',
      expect.objectContaining({ method: 'POST' }),
    )
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/v1/auth/local/setup/complete',
      expect.objectContaining({ method: 'POST' }),
    )
  })

  it('displays configured oidcProviderName in WebAccountButton and falls back safely', async () => {
    const fetchMock = vi.fn<typeof fetch>()
    vi.stubGlobal('fetch', fetchMock)

    const { rerender } = render(
      <WebAccountButton
        user={{
          id: 'u-1',
          email: 'alice@example.com',
          displayName: 'Alice',
          role: 'user',
          provider: 'oidc',
          totpEnabled: false,
        }}
        oidcProviderName="Acme SSO"
        onLoggedOut={() => undefined}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: /Alice/ }))
    expect(await screen.findByText('Acme SSO · user')).toBeInTheDocument()

    rerender(
      <WebAccountButton
        user={{
          id: 'u-2',
          email: 'bob@example.com',
          displayName: 'Bob',
          role: 'user',
          provider: 'oidc',
          totpEnabled: false,
        }}
        onLoggedOut={() => undefined}
      />,
    )
    expect(screen.getByText('OIDC · user')).toBeInTheDocument()

    rerender(
      <WebAccountButton
        user={{
          id: 'u-3',
          email: 'admin@example.com',
          displayName: 'Root',
          role: 'admin',
          provider: 'local',
          totpEnabled: false,
        }}
        oidcProviderName="Acme SSO"
        onLoggedOut={() => undefined}
      />,
    )
    expect(screen.getByText('LOCAL · admin')).toBeInTheDocument()
  })

  it('preserves /oauth/authorize path and query in return_to when clicking OIDC sign-in', async () => {
    const assignMock = vi.fn()
    vi.stubGlobal('location', {
      ...window.location,
      pathname: '/oauth/authorize',
      search: '?client_id=demo-client&redirect_uri=https%3A%2F%2Fapp.example%2Fcb',
      assign: assignMock,
    })

    const fetchMock = vi.fn<typeof fetch>().mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            authenticated: false,
            authMode: 'both',
            oidcEnabled: true,
            oidcProviderName: 'Acme SSO',
            localEnabled: true,
            setupRequired: false,
            user: null,
            csrfToken: null,
            bodyOrigin: null,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    render(
      <WebAuthGate>
        {(user) => <div>{user.email}</div>}
      </WebAuthGate>,
    )

    const oidcBtn = await screen.findByRole('button', { name: /Acme SSO/i })
    await userEvent.click(oidcBtn)

    expect(assignMock).toHaveBeenCalledWith(
      '/api/v1/auth/oidc/login?return_to=%2Foauth%2Fauthorize%3Fclient_id%3Ddemo-client%26redirect_uri%3Dhttps%253A%252F%252Fapp.example%252Fcb',
    )
  })

  it('creates, displays one-time secret for, lists, and revokes self-service MCP OAuth clients', async () => {
    applySessionMetadata({
      expiresAt: null,
      authenticated: true,
      authMode: 'both',
      oidcEnabled: true,
      localEnabled: true,
      setupRequired: false,
      ...instanceSecurity,
      user: {
        id: 'u-1',
        email: 'alice@example.com',
        displayName: 'Alice',
        role: 'user',
        provider: 'oidc',
        totpEnabled: false,
      },
      csrfToken: 'csrf-oauth-1',
      bodyOrigin: 'https://body.example.com',
    })

    const dcrClient = {
      clientId: 'dcr_client_1',
      name: 'Cloud Assistant',
      redirectUris: ['https://assistant.example.com/cb'],
      tokenEndpointAuthMethod: 'none',
      registrationSource: 'dcr',
      clientSecretPrefix: null,
      createdAt: 1_700_000_000,
      lastUsedAt: 1_700_000_120,
      activeTokenCount: 2,
    }
    const manualClient = {
      clientId: 'mxoauth_manual_1',
      name: 'My Custom Agent',
      redirectUris: ['https://agent.example.com/callback'],
      tokenEndpointAuthMethod: 'client_secret_post',
      registrationSource: 'manual',
      clientSecretPrefix: 'mxocs_sec',
      createdAt: 1_700_000_200,
      lastUsedAt: null,
      activeTokenCount: 0,
    }

    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: {
              endpoint: 'https://mail.example.com/mcp',
              authorizationServerUrl: 'https://mail.example.com',
              enabled: true,
              oauthMode: 'builtin',
              dcrEnabled: true,
              clients: [dcrClient],
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: {
              clientId: manualClient.clientId,
              clientSecret: 'mxocs_secret_once_999',
              item: manualClient,
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: {
              endpoint: 'https://mail.example.com/mcp',
              authorizationServerUrl: 'https://mail.example.com',
              enabled: true,
              oauthMode: 'builtin',
              dcrEnabled: true,
              clients: [manualClient, dcrClient],
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({ ok: true, data: { revoked: true } }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: {
              endpoint: 'https://mail.example.com/mcp',
              authorizationServerUrl: 'https://mail.example.com',
              enabled: true,
              oauthMode: 'builtin',
              dcrEnabled: true,
              clients: [dcrClient],
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
    vi.stubGlobal('fetch', fetchMock)

    render(<WebRemoteMcpOAuthClients />)

    expect(await screen.findByText('Cloud Assistant')).toBeInTheDocument()
    expect(screen.getByText('https://mail.example.com/mcp')).toBeInTheDocument()

    await userEvent.type(
      screen.getByPlaceholderText(/Client name|客户端名称/i),
      'My Custom Agent',
    )
    await userEvent.type(
      screen.getByPlaceholderText(/Redirect URL|回调 URL/i),
      'https://agent.example.com/callback',
    )
    await userEvent.click(
      screen.getByRole('button', { name: /Create OAuth client|生成客户端凭证/i }),
    )

    expect(await screen.findByText('mxocs_secret_once_999')).toBeInTheDocument()
    expect(screen.getByText('My Custom Agent')).toBeInTheDocument()

    const [, createInit] = fetchMock.mock.calls[1]!
    expect(JSON.parse(String(createInit?.body))).toEqual({
      name: 'My Custom Agent',
      redirectUris: ['https://agent.example.com/callback'],
    })

    const revokeButtons = screen.getAllByRole('button', { name: /Revoke|吊销/i })
    await userEvent.click(revokeButtons[0]!)

    await waitFor(() => {
      expect(screen.queryByText('My Custom Agent')).not.toBeInTheDocument()
    })
    expect(screen.queryByText('mxocs_secret_once_999')).not.toBeInTheDocument()
  })

  it('loads /oauth/authorize consent page, defaults auto-enable MCP, and handles approve, deny, and error states', async () => {
    applySessionMetadata({
      expiresAt: null,
      authenticated: true,
      authMode: 'both',
      oidcEnabled: true,
      localEnabled: true,
      setupRequired: false,
      ...instanceSecurity,
      user: {
        id: 'u-1',
        email: 'alice@example.com',
        displayName: 'Alice',
        role: 'user',
        provider: 'oidc',
        totpEnabled: false,
      },
      csrfToken: 'csrf-consent-1',
      bodyOrigin: 'https://body.example.com',
    })

    const assignMock = vi.fn()
    vi.stubGlobal('location', {
      ...window.location,
      pathname: '/oauth/authorize',
      search:
        '?client_id=dcr-1&response_type=code&redirect_uri=https%3A%2F%2Fassistant.example.com%2Fcb&state=st-1&code_challenge=cc-1&code_challenge_method=S256',
      assign: assignMock,
    })

    const fetchMock = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: {
              clientId: 'dcr-1',
              clientName: 'Assistant Cloud',
              registrationSource: 'dcr',
              redirectUri: 'https://assistant.example.com/cb',
              redirectHost: 'assistant.example.com',
              scope: 'mailx:mcp',
              scopes: ['mailx:mcp'],
              state: 'st-1',
              codeChallenge: 'cc-1',
              codeChallengeMethod: 'S256',
              resource: 'https://mail.example.com/mcp',
              mcpEnabled: false,
              userEmail: 'alice@example.com',
              userDisplayName: 'Alice',
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: { redirectTo: 'https://assistant.example.com/cb?code=auth-code-1&state=st-1' },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
    vi.stubGlobal('fetch', fetchMock)

    const userProp = {
      id: 'u-1',
      email: 'alice@example.com',
      displayName: 'Alice',
      role: 'user' as const,
      provider: 'oidc' as const,
      totpEnabled: false,
    }

    const { unmount } = render(
      <McpOAuthConsentPage user={userProp} onLoggedOut={() => undefined} />,
    )

    expect(await screen.findByText('Assistant Cloud')).toBeInTheDocument()
    expect(screen.getByText('assistant.example.com')).toBeInTheDocument()
    const autoEnableCheckbox = screen.getByRole('checkbox')
    expect(autoEnableCheckbox).toBeChecked()

    await userEvent.click(screen.getByRole('button', { name: /Authorize|允许授权/i }))

    await waitFor(() => {
      expect(assignMock).toHaveBeenCalledWith(
        'https://assistant.example.com/cb?code=auth-code-1&state=st-1',
      )
    })
    const [, decisionInit] = fetchMock.mock.calls[1]!
    expect(JSON.parse(String(decisionInit?.body))).toMatchObject({
      approve: true,
      enableMcp: true,
      clientId: 'dcr-1',
      responseType: 'code',
    })

    unmount()
    assignMock.mockReset()

    const denyFetch = vi
      .fn<typeof fetch>()
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: {
              clientId: 'dcr-1',
              clientName: 'Assistant Cloud',
              registrationSource: 'manual',
              redirectUri: 'https://assistant.example.com/cb',
              redirectHost: 'assistant.example.com',
              scope: 'mailx:mcp',
              scopes: ['mailx:mcp'],
              state: 'st-2',
              codeChallenge: null,
              codeChallengeMethod: null,
              resource: null,
              mcpEnabled: true,
              userEmail: 'alice@example.com',
              userDisplayName: 'Alice',
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: true,
            data: { redirectTo: 'https://assistant.example.com/cb?error=access_denied&state=st-2' },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            ok: false,
            error: { code: 'validation_error', message: 'Unknown client_id' },
          }),
          { status: 400, headers: { 'Content-Type': 'application/json' } },
        ),
      )
    vi.stubGlobal('fetch', denyFetch)

    const { unmount: unmountDeny } = render(
      <McpOAuthConsentPage user={userProp} onLoggedOut={() => undefined} />,
    )

    expect(await screen.findByText('Assistant Cloud')).toBeInTheDocument()
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: /Deny|拒绝/i }))
    await waitFor(() => {
      expect(assignMock).toHaveBeenCalledWith(
        'https://assistant.example.com/cb?error=access_denied&state=st-2',
      )
    })
    unmountDeny()

    render(<McpOAuthConsentPage user={userProp} onLoggedOut={() => undefined} />)
    expect(await screen.findByText('Unknown client_id')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /Back to MailX|返回 MailX/i })).toBeInTheDocument()
  })
})
