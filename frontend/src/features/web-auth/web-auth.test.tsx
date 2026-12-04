import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor } from '@/test/render'
import { createHttpClient } from '@/lib/http-client'
import {
  applySessionMetadata,
  getActiveCsrfToken,
  getActiveWebBodyOrigin,
} from './auth-api'
import { WebAccountButton } from './web-account-security'
import { WebAuthGate } from './web-auth-gate'

describe('HttpMailxClient and WebAuthGate', () => {
  afterEach(() => {
    applySessionMetadata(null)
    vi.restoreAllMocks()
  })

  it('attaches X-CSRF-Token on mutating HTTP calls and triggers session expiration on 401', async () => {
    applySessionMetadata({
      authenticated: true,
      authMode: 'both',
      oidcEnabled: true,
      localEnabled: true,
      setupRequired: false,
      remoteMcpEnabled: true,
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

    await expect(client.listAccounts()).rejects.toThrow()
    expect(getActiveCsrfToken()).toBeNull()
  })

  it('renders initial local admin setup flow, displays one-time TOTP + recovery codes, and enters workbench', async () => {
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
            remoteMcpEnabled: true,
            bodyOrigin: 'https://mail-body.example.com',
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
            totpSecret: 'JBSWY3DPEHPK3PXP',
            otpauthUri: 'otpauth://totp/MailX:admin@example.com?secret=JBSWY3DPEHPK3PXP',
            recoveryCodes: ['AAAA-1111', 'BBBB-2222'],
            session: {
              authenticated: true,
              authMode: 'both',
              oidcEnabled: true,
              localEnabled: true,
              setupRequired: false,
              remoteMcpEnabled: true,
              bodyOrigin: 'https://mail-body.example.com',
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
    await userEvent.type(screen.getByPlaceholderText(/Setup Token/i), 'setup-secret-token')
    await userEvent.type(screen.getByPlaceholderText(/邮箱|Email/i), 'admin@example.com')
    await userEvent.type(screen.getByPlaceholderText(/密码|Password/i), 'StrongPass!123')
    await userEvent.click(screen.getByRole('button', { name: /初始化管理员|Create admin/i }))

    expect(await screen.findByText('JBSWY3DPEHPK3PXP')).toBeInTheDocument()
    expect(screen.getByText('AAAA-1111')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: /进入 MailX|continue to MailX/i }))
    await waitFor(() => {
      expect(screen.getByTestId('authed-user')).toHaveTextContent('admin@example.com')
    })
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
})
