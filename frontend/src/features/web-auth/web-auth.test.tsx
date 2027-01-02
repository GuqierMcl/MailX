import { afterEach, describe, expect, it, vi } from 'vitest'
import { useEffect } from 'react'
import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { watchPushClicks } from '@/features/notifications/web-push-notices'
import { createHttpClient } from '@/lib/http-client'
import { errorText } from '@/i18n/errors'
import {
  applySessionMetadata,
  getActiveCsrfToken,
  getActiveWebBodyOrigin,
} from './auth-api'
import { localPasswordError } from './auth-errors'
import { WebAccountPane, WebRemoteMcpOAuthClients } from './web-account-security'
import { WebSessionContext, type WebSession } from './web-instance-security-context'
import { McpOAuthConsentPage } from './mcp-oauth-consent-page'
import { WebAuthGate } from './web-auth-gate'

const instanceId = '11223344-5566-4788-9900-aabbccddeeff'
const owner = { email: 'alice@example.com', displayName: 'Alice', totpEnabled: false }
const displayId = '8ae75605-add1-4207-b60d-627b98de0420'

function PushClicks() {
  useEffect(() => watchPushClicks(createHttpClient(), 'token'), [])
  return <div>workbench</div>
}

describe('HttpMailxClient and WebAuthGate', () => {
  afterEach(() => {
    applySessionMetadata(null)
    vi.unstubAllGlobals()
    vi.restoreAllMocks()
    window.history.replaceState(null, '', '/')
  })

  it('attaches X-CSRF-Token on mutating HTTP calls and triggers session expiration on 401', async () => {
    applySessionMetadata({
      expiresAt: null,
      authenticated: true,
      oidcEnabled: true,
      setupRequired: false,
      bodyOrigin: 'https://mail-body.example.com/',
      csrfToken: 'csrf-test-123',
      owner, instanceId, loginMethod: 'oidc',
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
    expect(await client.saveAttachmentArchive('email', ['file']).catch(errorText)).toBe('登录状态已变化，请重新确认后重试。')
    expect(await client.listAccounts().catch(errorText)).toBe('登录已过期，请重新登录。')
  })

  it('registers locally with TOTP and shows recovery codes before entering the workbench', async () => {
    const fetchMock = vi.fn<typeof fetch>()
    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          ok: true,
          data: {
            authenticated: false,
            oidcEnabled: false,
            setupRequired: true,
            csrfToken: null,
            owner: null, instanceId: null, loginMethod: null,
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
            otpauthUri: 'otpauth://totp/MailX:owner@example.com?secret=JBSWY3DPEHPK3PXP&issuer=MailX',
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
            recoveryCodes: ['AAAA-1111', 'BBBB-2222'],
            recoveryCodesVersion: 'setup',
            session: {
              authenticated: true,
              oidcEnabled: false,
              setupRequired: false,
              bodyOrigin: '',
              csrfToken: 'csrf-after-setup',
              owner: { email: 'owner@example.com', displayName: 'Owner', totpEnabled: true },
              instanceId,
              loginMethod: 'local',
            },
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    fetchMock.mockResolvedValueOnce(Response.json({
      ok: true, data: { totpEnabled: true, remainingRecoveryCodes: 2, recoveryCodesVersion: 'setup' },
    }))
    vi.stubGlobal('fetch', fetchMock)

    render(
      <WebAuthGate>
        {(account) => <div data-testid="authed-owner">{account.email}</div>}
      </WebAuthGate>,
    )

    const email = await screen.findByPlaceholderText(/邮箱|Email/i)
    expect(screen.queryByRole('button', { name: /OIDC/i })).not.toBeInTheDocument()
    await userEvent.type(email, 'owner@example.com')
    await userEvent.type(screen.getByPlaceholderText(/显示名称|Display name/i), ' Owner ')
    const passphrase = 'StrongPass!123'
    await userEvent.type(screen.getByPlaceholderText(/密码|Password/i), passphrase)
    await userEvent.click(screen.getByRole('button', { name: /下一步：绑定两步验证|Next: Set up 2FA/i }))

    expect(await screen.findByText('JBSWY3DPEHPK3PXP')).toBeInTheDocument()
    expect(screen.getByTestId('totp-qr-code')).toBeInTheDocument()
    await userEvent.type(screen.getByPlaceholderText(/123456/), '654321')
    await userEvent.click(screen.getByRole('button', { name: /验证并创建主人账号|Verify & create owner account/i }))

    expect(await screen.findByText('AAAA-1111')).toBeInTheDocument()
    expect(screen.queryByText('JBSWY3DPEHPK3PXP')).toBeNull()
    const continueBtn = screen.getByRole('button', { name: /继续：连接我的邮箱|Continue: Connect mailboxes/i })
    expect(continueBtn).toBeDisabled()

    await userEvent.click(screen.getByRole('checkbox'))
    expect(continueBtn).toBeEnabled()
    await userEvent.click(continueBtn)

    await waitFor(() => {
      expect(screen.getByTestId('authed-owner')).toHaveTextContent('owner@example.com')
    })
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/v1/auth/local/setup/prepare',
      expect.objectContaining({ method: 'POST', cache: 'no-store' }),
    )
    expect(fetchMock).toHaveBeenCalledWith(
      '/api/v1/auth/local/setup/complete',
      expect.objectContaining({ method: 'POST', cache: 'no-store' }),
    )
    expect(JSON.parse(String(fetchMock.mock.calls[1][1]?.body))).toEqual({
      email: 'owner@example.com', displayName: 'Owner', password: passphrase,
    })
    expect(JSON.parse(String(fetchMock.mock.calls[2][1]?.body))).toEqual({
      prepareToken: 'prep-tok-1', totpCode: '654321',
    })
  })

  it('displays the OIDC provider or local login method in account settings', () => {
    const session: WebSession = {
      owner, instanceId, sessionGeneration: 1, loginMethod: 'oidc',
      updateSession: vi.fn(), notifyOtherTabs: vi.fn(), onLoggedOut: vi.fn(),
    }
    const pane = (value: WebSession) => (
      <WebSessionContext.Provider value={value}>
        <WebAccountPane />
      </WebSessionContext.Provider>
    )
    const { rerender } = render(pane({ ...session, oidcProviderName: 'Acme SSO' }))
    expect(screen.getByText('Acme SSO')).toBeInTheDocument()
    rerender(pane(session))
    expect(screen.getByText('OIDC')).toBeInTheDocument()
    rerender(pane({ ...session, loginMethod: 'local', oidcProviderName: 'Acme SSO' }))
    expect(screen.getByText('本地密码')).toBeInTheDocument()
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
            oidcEnabled: true,
            oidcProviderName: 'Acme SSO',
            setupRequired: false,
            owner: null, instanceId: null, loginMethod: null,
            csrfToken: null,
          },
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    render(
      <WebAuthGate>
        {(account) => <div>{account.email}</div>}
      </WebAuthGate>,
    )

    const oidcBtn = await screen.findByRole('button', { name: /Acme SSO/i })
    expect(assignMock).not.toHaveBeenCalled()
    await userEvent.click(oidcBtn)

    expect(assignMock).toHaveBeenCalledWith(
      '/api/v1/auth/oidc/login?return_to=%2Foauth%2Fauthorize%3Fclient_id%3Ddemo-client%26redirect_uri%3Dhttps%253A%252F%252Fapp.example%252Fcb',
    )
  })

  it.each([displayId, 'inbox', 'copy.' + displayId])('carries only a one-shot inbox intent across OIDC for %s', async target => {
    const assign = vi.fn()
    history.replaceState(null, '', '/#mailx-push=' + target)
    vi.stubGlobal('location', { ...location, assign })
    const anonymous = { authenticated: false, oidcEnabled: true, setupRequired: false, csrfToken: null }
    vi.stubGlobal('fetch', vi.fn(async () => Response.json({ ok: true, data: anonymous })))
    const gate = <WebAuthGate>{() => <PushClicks />}</WebAuthGate>
    const login = render(gate)
    const signIn = await screen.findByRole('button', { name: /OIDC/ })
    const writes = vi.spyOn(Storage.prototype, 'setItem')
    fireEvent.click(signIn)
    expect(assign).toHaveBeenCalledExactlyOnceWith('/api/v1/auth/oidc/login')
    expect(writes.mock.calls).toEqual([['mailx.web-push.pending-inbox', '1']])
    expect(writes.mock.contexts[0]).toBe(sessionStorage)
    login.unmount()
    vi.unstubAllGlobals()
    expect(location.hash).toBe('')

    const signedIn = { ...anonymous, authenticated: true, loginMethod: 'oidc', owner, instanceId, csrfToken: 'token' }
    const fetch = vi.fn(async () => Response.json({ ok: true, data: signedIn }))
    vi.stubGlobal('fetch', fetch)
    const open = vi.fn()
    const off = createHttpClient().onNotificationOpen(open)
    try {
      const first = render(gate)
      await waitFor(() => expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: '', emailId: null }))
      first.unmount()
      render(gate)
      await screen.findByText('workbench')
      expect(open).toHaveBeenCalledOnce()
      expect(fetch).toHaveBeenCalledTimes(2)
    } finally {
      off()
    }
  })

  it('keeps the display ID through local sign-in and resolves it only in the authenticated workbench', async () => {
    history.replaceState(null, '', '/#mailx-push=' + displayId)
    const fetch = vi.fn<typeof window.fetch>()
      .mockResolvedValueOnce(Response.json({ ok: true, data: { authenticated: false, oidcEnabled: true } }))
      .mockResolvedValueOnce(Response.json({ ok: true, data: {
        authenticated: true, loginMethod: 'local', owner, instanceId, csrfToken: 'token',
      } }))
      .mockResolvedValueOnce(Response.json({ ok: true, data: { accountId: 'account', emailId: 'mail' } }))
    vi.stubGlobal('fetch', fetch)
    const open = vi.fn()
    const off = createHttpClient().onNotificationOpen(open)
    try {
      render(<WebAuthGate>{() => <PushClicks />}</WebAuthGate>)
      fireEvent.change(await screen.findByPlaceholderText(/邮箱|Email/i), { target: { value: owner.email } })
      fireEvent.change(screen.getByPlaceholderText(/密码|Password/i), { target: { value: 'test password' } })
      expect(location.hash).toBe('#mailx-push=' + displayId)
      expect(open).not.toHaveBeenCalled()
      fireEvent.click(screen.getByRole('button', { name: /使用本地账号登录|Sign in locally/i }))
      await waitFor(() => expect(open).toHaveBeenCalledExactlyOnceWith({ accountId: 'account', emailId: 'mail' }))
      expect(location.hash).toBe('')
      expect(fetch).toHaveBeenLastCalledWith('/api/v1/rpc/instance_resolve_web_push_click',
        expect.objectContaining({ body: JSON.stringify({ displayId }) }))
    } finally {
      off()
    }
  })

  it('creates, displays one-time secret for, lists, and revokes self-service MCP OAuth clients', async () => {
    applySessionMetadata({
      expiresAt: null,
      authenticated: true,
      oidcEnabled: true,
      setupRequired: false,
      owner, instanceId, loginMethod: 'oidc',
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
    const pendingClient = {
      ...dcrClient,
      clientId: 'dcr_pending',
      name: 'Pending Assistant',
      lastUsedAt: null,
      activeTokenCount: 0,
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
              clients: [dcrClient, pendingClient],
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

    render(<WebRemoteMcpOAuthClients endpoint="https://mail.example.com/mcp" canIssue dcrEnabled />)

    expect(await screen.findByText('Cloud Assistant')).toBeInTheDocument()
    expect(screen.getByText('Pending Assistant')).toBeVisible()
    expect(screen.getAllByRole('button', { name: /Revoke|吊销/i })).toHaveLength(2)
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

  it.each(['dcr', 'manual'])('reloads stale MCP consent before allowing another %s approval', async (source) => {
    applySessionMetadata({
      authenticated: true, setupRequired: false, oidcEnabled: false, expiresAt: null,
      owner, instanceId, loginMethod: 'local', csrfToken: 'test-session', bodyOrigin: 'https://body.example.test',
    })
    const assign = vi.fn()
    const search = '?client_id=client-1&response_type=code&redirect_uri=https%3A%2F%2Fagent.example.test%2Fcb'
    vi.stubGlobal('location', { ...window.location, pathname: '/oauth/authorize', search, assign })
    const context = (consentRevision: string, mcpEnabled: boolean) => Response.json({
      ok: true,
      data: {
        clientId: 'client-1', clientName: 'Test Agent', registrationSource: source,
        redirectUri: 'https://agent.example.test/cb', redirectHost: 'agent.example.test',
        scope: 'mcp:tools', scopes: ['mcp:tools'], resource: 'https://mail.example.test/mcp',
        consentRevision, mcpEnabled,
      },
    })
    const redirectTo = 'https://agent.example.test/cb?code=fresh'
    const fetchMock = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(context('first', true))
      .mockResolvedValueOnce(Response.json({ ok: false, error: { code: 'revision_conflict' } }, { status: 409 }))
      .mockResolvedValueOnce(source === 'manual'
        ? Response.json({ ok: false, error: { code: 'validation' } }, { status: 400 })
        : context('second', false))
      .mockResolvedValueOnce(Response.json({ ok: true, data: { redirectTo } }))
    vi.stubGlobal('fetch', fetchMock)
    render(<McpOAuthConsentPage owner={owner} />)

    const approve = { name: /Authorize|允许授权/i }
    await userEvent.click(await screen.findByRole('button', approve))
    expect(await screen.findByRole('alert')).toHaveTextContent(/settings have changed|配置已被修改/i)
    expect(screen.queryByRole('button', approve)).toBeNull()
    expect(screen.queryByText('Test Agent')).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(2)

    await userEvent.click(screen.getByRole('button', { name: /Reload|重新加载/i }))
    if (source === 'manual') {
      expect(await screen.findByText(/Unable to authorize MCP access|无法完成 MCP 授权/)).toBeVisible()
      expect(screen.queryByRole('button', approve)).toBeNull()
      expect(screen.getByRole('button', { name: /Back to MailX|返回 MailX/i })).toBeVisible()
      expect(fetchMock).toHaveBeenCalledTimes(3)
      expect(assign).not.toHaveBeenCalled()
      return
    }
    const checkbox = await screen.findByRole('checkbox')
    expect(checkbox).toBeChecked()
    expect(fetchMock).toHaveBeenCalledTimes(3)
    expect(fetchMock.mock.calls[2][0]).toBe('/api/v1/mcp/oauth/authorize-context' + search)
    expect(assign).not.toHaveBeenCalled()
    await userEvent.click(checkbox)
    await userEvent.click(screen.getByRole('button', approve))
    expect(JSON.parse(String(fetchMock.mock.calls[3][1]?.body))).toMatchObject({
      approve: true, consentRevision: 'second', enableMcp: false,
    })
    expect(assign).toHaveBeenCalledWith(redirectTo)
  })

  it('loads /oauth/authorize consent page, defaults auto-enable MCP, and handles approve, deny, and error states', async () => {
    applySessionMetadata({
      expiresAt: null,
      authenticated: true,
      oidcEnabled: true,
      setupRequired: false,
      owner, instanceId, loginMethod: 'oidc',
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
              scope: 'mcp:tools',
              scopes: ['mcp:tools'],
              state: 'st-1',
              codeChallenge: 'cc-1',
              codeChallengeMethod: 'S256',
              resource: 'https://mail.example.com/mcp',
              consentRevision: 'consent-1',
              mcpEnabled: false,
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

    const { unmount } = render(
      <McpOAuthConsentPage owner={owner} />,
    )

    expect(await screen.findByText('Assistant Cloud')).toBeInTheDocument()
    expect(screen.getByText('assistant.example.com')).toBeInTheDocument()
    expect(screen.getByText('Alice (alice@example.com)')).toBeVisible()
    const autoEnableCheckbox = screen.getByRole('checkbox', { name: /同时开启 MCP 工具授权|Also allow MCP tools/ })
    expect(autoEnableCheckbox).toBeChecked()

    await userEvent.click(screen.getByRole('button', { name: /Authorize|允许授权/i }))

    await waitFor(() => {
      expect(assignMock).toHaveBeenCalledWith(
        'https://assistant.example.com/cb?code=auth-code-1&state=st-1',
      )
    })
    const [, decisionInit] = fetchMock.mock.calls[1]!
    expect(fetchMock.mock.calls[0][1]).toMatchObject({ cache: 'no-store', redirect: 'error' })
    expect(decisionInit).toMatchObject({ cache: 'no-store', redirect: 'error' })
    expect(JSON.parse(String(decisionInit?.body))).toMatchObject({
      consentRevision: 'consent-1',
      approve: true,
      enableMcp: true,
      clientId: 'dcr-1',
      scope: 'mcp:tools',
      resource: 'https://mail.example.com/mcp',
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
              scope: 'openid',
              scopes: ['openid'],
              state: 'st-2',
              codeChallenge: null,
              codeChallengeMethod: null,
              resource: null,
              consentRevision: 'consent-2',
              mcpEnabled: false,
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
      <McpOAuthConsentPage owner={owner} />,
    )

    expect(await screen.findByText('Assistant Cloud')).toBeInTheDocument()
    expect(screen.queryByRole('checkbox')).not.toBeInTheDocument()
    expect(screen.getByText('openid')).toBeVisible()

    await userEvent.click(screen.getByRole('button', { name: /Deny|拒绝/i }))
    await waitFor(() => {
      expect(assignMock).toHaveBeenCalledWith(
        'https://assistant.example.com/cb?error=access_denied&state=st-2',
      )
    })
    unmountDeny()

    render(<McpOAuthConsentPage owner={owner} />)
    expect(await screen.findByText(/请确认内置 OAuth 已开启|Check that built-in OAuth is enabled/)).toBeVisible()
    expect(screen.queryByText('Unknown client_id')).toBeNull()
    expect(screen.getByRole('button', { name: /Back to MailX|返回 MailX/i })).toBeInTheDocument()
  })

  it('validates local password byte bounds and confirmation after trimming outer whitespace', () => {
    const padding = '\ufeff\u0085\u3000 '
    expect(localPasswordError(padding + '密码1' + padding)).toBe('webPasswordLength')
    expect(localPasswordError(padding + '密码12', '密码12' + padding)).toBeNull()
    expect(localPasswordError('密'.repeat(85) + 'a' + padding)).toBeNull()
    expect(localPasswordError('密'.repeat(85) + 'ab' + padding)).toBe('webPasswordLength')
    expect(localPasswordError('  correct horse  ')).toBeNull()
    expect(localPasswordError('  correct horse  ', 'correct horse')).toBeNull()
    expect(localPasswordError('correct horse', 'correct  horse')).toBe('webPasswordMismatch')
  })
})
