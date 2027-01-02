import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { Account } from '@/generated/accounts'
import { i18n } from '@/i18n'
import * as capabilitiesModule from '@/lib/host/capabilities'
import { MailxClientError } from '@/lib/mailx-client'
import { connectionMethod } from './account-status'
import { AddAccountDialog } from './add-account-dialog'
import { ConnectionDetails } from './connection-details'
import { SignInAgain } from './sign-in-again'
import { exampleAccount, testClient } from './test-fixtures'

const CLIENT_CN = '11111111-2222-3333-4444-555555555555'
const CLIENT_CN_ROTATED = '22222222-3333-4444-5555-666666666666'
const RT_CN = '0.AQoA_21VianetRefreshTokenValue1234567890'

vi.mock('@/components/ui/toast', () => ({
  toast: { info: vi.fn(() => 'waiting-toast'), success: vi.fn(), error: vi.fn(), close: vi.fn() },
}))

function chinaByoGraphAccount(overrides: { credentialConfigured?: boolean; confidential?: boolean; tenant?: string } = {}): Account {
  const { credentialConfigured = true, confidential = false, tenant = 'contoso.partner.onmschina.cn' } = overrides
  const endpoint = { id: 'cn-graph-profile', generation: 1, credentialConfigured, trust: 'trusted' as const }
  const base = exampleAccount({
    id: '33333333-3333-4333-8333-333333333333',
    providerId: 'microsoft-work',
    emailAddress: 'lin@contoso.partner.onmschina.cn',
    revision: 2,
    authentication: {
      kind: 'oauth2',
      configuration: {
        providerId: 'microsoft-work',
        issuer: 'https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0',
        clientRegistrationId: `ms-cn-byo-v1:${confidential ? 'sec' : 'pub'}:${tenant}:0123456789abcdef`,
        customClientId: CLIENT_CN,
        authorizationSubject: '11111111-2222-3333-4444-555555555555/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee',
        targetMailboxResource: 'lin@contoso.partner.onmschina.cn',
        reauthorization: 'browser',
        canSend: true,
        canWrite: true,
      },
      state: 'needsReauthorization',
      imap: endpoint,
      smtp: endpoint,
    },
  })
  const copy = { ...(base as Record<string, unknown>) }
  delete copy.imap
  delete copy.smtp
  return { ...copy, backend: 'graph' } as unknown as Account
}

function chinaImportedTokenAccount(): Account {
  const endpoint = { id: 'cn-token-profile', generation: 1, credentialConfigured: false, trust: 'trusted' as const }
  const base = exampleAccount({
    id: '44444444-4444-4444-8444-444444444444',
    providerId: 'microsoft-work',
    emailAddress: 'ops@contoso.partner.onmschina.cn',
    revision: 5,
    authentication: {
      kind: 'oauth2',
      configuration: {
        providerId: 'microsoft-work',
        issuer: 'https://login.partner.microsoftonline.cn/11111111-2222-3333-4444-555555555555/v2.0',
        clientRegistrationId: 'ms-token-cn-v1:work:g-rws:pub:contoso.partner.onmschina.cn:0123456789abcdef',
        customClientId: CLIENT_CN,
        authorizationSubject: 'graph-inbox:CN-INBOX-1',
        targetMailboxResource: 'ops@contoso.partner.onmschina.cn',
        reauthorization: 'importedToken',
        canSend: true,
        canWrite: true,
      },
      state: 'needsReauthorization',
      imap: endpoint,
      smtp: endpoint,
    },
  })
  const copy = { ...(base as Record<string, unknown>) }
  delete copy.imap
  delete copy.smtp
  return { ...copy, backend: 'graph' } as unknown as Account
}

describe('Microsoft 365 operated by 21Vianet (China Cloud)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.restoreAllMocks()
  })

  it('shows the Global vs China (21Vianet) cloud selector only for Microsoft 365 (not Outlook) and signs in with BYO 21Vianet Client ID', async () => {
    const client = testClient()
    render(
      <AddAccountDialog
        client={client}
        open
        accounts={[]}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '添加邮箱账号' })

    // Personal Outlook does NOT show the cloud selector.
    await userEvent.click(within(dialog).getByRole('radio', { name: 'Outlook' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    expect(within(dialog).queryByRole('radiogroup', { name: '云环境' })).not.toBeInTheDocument()

    // Go back and pick Microsoft 365 (`microsoft-work`).
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    await userEvent.click(within(dialog).getByRole('radio', { name: 'Microsoft 365' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))

    const cloudGroup = within(dialog).getByRole('radiogroup', { name: '云环境' })
    expect(within(cloudGroup).getByRole('radio', { name: /全球版（默认）/ })).toBeChecked()

    // Switch to China (operated by 21Vianet): Client ID, optional Tenant, and portal.azure.cn guide appear.
    await userEvent.click(within(cloudGroup).getByRole('radio', { name: /中国版（世纪互联）/ }))
    expect(within(dialog).getByText(/如何在世纪互联 Azure 门户（portal\.azure\.cn）注册获取 Client ID/)).toBeInTheDocument()

    const clientIdInput = within(dialog).getByLabelText('应用程序（客户端）ID（Client ID）')
    const tenantInput = within(dialog).getByLabelText('目录（租户）ID 或域名（可选）')
    await userEvent.type(clientIdInput, CLIENT_CN)

    // Rejects `consumers` on China Cloud before calling backend.
    await userEvent.type(tenantInput, 'consumers')
    await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))
    expect(await within(dialog).findByText(/不支持 consumers 或 common/)).toBeInTheDocument()
    expect(client.beginOAuthAccount).not.toHaveBeenCalled()

    // Valid tenant domain submits `cloud: 'china21Vianet'` without requiring any client secret.
    await userEvent.clear(tenantInput)
    await userEvent.type(tenantInput, 'contoso.partner.onmschina.cn')
    await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))

    await waitFor(() =>
      expect(client.beginOAuthAccount).toHaveBeenCalledWith({
        providerId: 'microsoft-work',
        cloud: 'china21Vianet',
        clientId: CLIENT_CN,
        tenant: 'contoso.partner.onmschina.cn',
        route: { kind: 'inherit' },
      }),
    )
  })

  it('preserves China (21Vianet) cloud selection across Token Import and Batch Import', async () => {
    const client = testClient()
    client.verifyOAuthTokenAccount.mockResolvedValue({
      sessionId: 'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee',
      emailAddress: 'lin@contoso.partner.onmschina.cn',
      providerId: 'microsoft-work',
      protocol: 'graph',
      canWrite: true,
      canSend: true,
    })
    client.createOAuthTokenAccount.mockResolvedValue({
      account: chinaImportedTokenAccount(),
      protocol: 'graph',
      canWrite: true,
      canSend: true,
    })

    render(
      <AddAccountDialog
        client={client}
        open
        accounts={[]}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '添加邮箱账号' })
    await userEvent.click(within(dialog).getByRole('radio', { name: 'Microsoft 365' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await userEvent.click(within(dialog).getByRole('radio', { name: /中国版（世纪互联）/ }))
    await userEvent.click(within(dialog).getByRole('radio', { name: /已有 OAuth 令牌/ }))

    // Single token verification sends `cloud: 'china21Vianet'`.
    fireEvent.paste(within(dialog).getByLabelText('邮箱地址'), {
      clipboardData: {
        getData: () => `lin@contoso.partner.onmschina.cn----${CLIENT_CN}----${RT_CN}`,
      },
    })
    await userEvent.click(within(dialog).getByRole('button', { name: '验证并下一步' }))
    await waitFor(() =>
      expect(client.verifyOAuthTokenAccount).toHaveBeenCalledWith(
        expect.objectContaining({
          providerId: 'microsoft-work',
          cloud: 'china21Vianet',
          emailAddress: 'lin@contoso.partner.onmschina.cn',
          clientId: CLIENT_CN,
          refreshToken: RT_CN,
        }),
      ),
    )

    // Go back, open Batch Import, confirm China (21Vianet) remains selected, and run batch import.
    await userEvent.click(await within(dialog).findByRole('button', { name: '上一步' }))
    await userEvent.click(await within(dialog).findByRole('button', { name: '批量导入…' }))
    expect(within(dialog).getByRole('radio', { name: /中国版（世纪互联）/ })).toBeChecked()

    const textarea = await within(dialog).findByLabelText('批量导入微软邮箱令牌')
    fireEvent.change(textarea, {
      target: { value: `ops@contoso.partner.onmschina.cn----${CLIENT_CN}----${RT_CN}` },
    })
    await userEvent.click(within(dialog).getByRole('button', { name: '开始导入（1）' }))
    await waitFor(() =>
      expect(client.createOAuthTokenAccount).toHaveBeenCalledWith(
        expect.objectContaining({
          providerId: 'microsoft-work',
          cloud: 'china21Vianet',
          emailAddress: 'ops@contoso.partner.onmschina.cn',
          clientId: CLIENT_CN,
          refreshToken: RT_CN,
        }),
      ),
    )
  })

  it('supports 1-click SignInAgain on synced Device B (credentialConfigured=false, Desktop & Web) and rotating 21Vianet Client ID / Tenant', async () => {
    // Simulate self-hosted Web host (`customOAuthClient` false): 21Vianet BYO MUST still enable Sign in again!
    vi.spyOn(capabilitiesModule, 'supports').mockImplementation((cap) => cap !== 'customOAuthClient')

    const client = testClient()
    const onSignedIn = vi.fn()
    const syncedAccount = chinaByoGraphAccount({ credentialConfigured: false })

    render(<SignInAgain client={client} account={syncedAccount} onSignedIn={onSignedIn} />)

    // 1-click "重新登录" works without opening a modal dialog because Entra public clients need no secret!
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledOnce())
    expect(client.reauthorizeOAuthAccount).toHaveBeenCalledWith({
      providerId: 'microsoft-work',
      accountId: syncedAccount.id,
      expectedRevision: 2,
    })

    // Clicking "更换客户端" shows the China 21Vianet endpoint badge, pre-fills saved Client ID & Tenant, and rotates cleanly.
    await userEvent.click(screen.getByRole('button', { name: '更换客户端' }))
    expect(await screen.findByText(/login\.partner\.microsoftonline\.cn · microsoftgraph\.chinacloudapi\.cn/)).toBeInTheDocument()
    const idInput = screen.getByLabelText('应用程序（客户端）ID（Client ID）')
    const tenantInput = screen.getByLabelText('目录（租户）ID 或域名（可选）')
    expect(idInput).toHaveValue(CLIENT_CN)
    expect(tenantInput).toHaveValue('contoso.partner.onmschina.cn')

    await userEvent.clear(idInput)
    await userEvent.type(idInput, CLIENT_CN_ROTATED)
    await userEvent.clear(tenantInput)
    await userEvent.click(screen.getByRole('button', { name: '前往浏览器重新登录' }))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledTimes(2))
    expect(client.reauthorizeOAuthAccount).toHaveBeenLastCalledWith({
      providerId: 'microsoft-work',
      accountId: syncedAccount.id,
      expectedRevision: 2,
      clientId: CLIENT_CN_ROTATED,
      tenant: '',
      clientSecret: { action: 'keep' },
    })
  })

  it('displays microsoftgraph.chinacloudapi.cn and China 21Vianet badge in ConnectionDetails and UpdateTokenDialog', async () => {
    const chinaGraph = chinaByoGraphAccount()
    render(
      <ConnectionDetails
        account={chinaGraph}
        verification={{ kind: 'idle' }}
        open
        onOpenChange={vi.fn()}
      />,
    )
    expect(screen.getByText('HTTPS · microsoftgraph.chinacloudapi.cn · lin@contoso.partner.onmschina.cn')).toBeInTheDocument()
    expect(screen.getByText('中国版（世纪互联）')).toBeInTheDocument()
    expect(screen.queryByText(/graph\.microsoft\.com/)).not.toBeInTheDocument()

    // Also verify UpdateTokenDialog for a China token-imported account preserves China endpoint hint & saved tenant.
    const client = testClient()
    const tokenAccount = chinaImportedTokenAccount()
    render(<SignInAgain client={client} account={tokenAccount} onSignedIn={vi.fn()} />)
    await userEvent.click(screen.getByRole('button', { name: '更新令牌' }))
    expect(await screen.findByText(/login\.partner\.microsoftonline\.cn · microsoftgraph\.chinacloudapi\.cn/)).toBeInTheDocument()
    expect(screen.getByLabelText('租户 ID 或域名（可选）')).toHaveValue('contoso.partner.onmschina.cn')
  })

  it('clears stale validation errors and Step-3 resume state when toggling China (21Vianet) and Global', async () => {
    const client = testClient()
    render(
      <AddAccountDialog
        client={client}
        open
        accounts={[]}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '添加邮箱账号' })
    await userEvent.click(within(dialog).getByRole('radio', { name: 'Microsoft 365' }))
    await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
    await userEvent.click(within(dialog).getByRole('radio', { name: /中国版（世纪互联）/ }))
    await userEvent.click(within(dialog).getByRole('radio', { name: /已有 OAuth 令牌/ }))

    // 1. Trigger tenant="common" client-side validation error on China (21Vianet), then toggle to Global.
    fireEvent.paste(within(dialog).getByLabelText('邮箱地址'), {
      clipboardData: {
        getData: () => `lin@contoso.partner.onmschina.cn----${CLIENT_CN}----${RT_CN}`,
      },
    })
    fireEvent.click(within(dialog).getByText('高级设置'))
    await userEvent.type(within(dialog).getByLabelText('租户 ID 或域名（可选）'), 'common')
    await userEvent.click(within(dialog).getByRole('button', { name: '验证并下一步' }))
    expect(await within(dialog).findByText(/不支持 consumers 或 common/)).toBeInTheDocument()
    expect(client.verifyOAuthTokenAccount).not.toHaveBeenCalled()

    await userEvent.click(within(dialog).getByRole('radio', { name: /全球版（默认）/ }))
    expect(within(dialog).queryByText(/不支持 consumers 或 common/)).not.toBeInTheDocument()
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(dialog).getByLabelText('租户 ID 或域名（可选）')).toHaveValue('')
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('')

    // 2. Trigger a Global error, then toggle back to China (21Vianet).
    client.verifyOAuthTokenAccount.mockRejectedValueOnce(
      new MailxClientError({ code: 'unsupported', field: null, message: '' }),
    )
    fireEvent.paste(within(dialog).getByLabelText('邮箱地址'), {
      clipboardData: {
        getData: () => `global@contoso.com----${CLIENT_CN}----${RT_CN}`,
      },
    })
    await userEvent.click(within(dialog).getByRole('button', { name: '验证并下一步' }))
    expect(await within(dialog).findByRole('alert')).toBeInTheDocument()

    await userEvent.click(within(dialog).getByRole('radio', { name: /中国版（世纪互联）/ }))
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('')

    // 3. Step 3 -> Step 2 (oauthSessionExpired) in MicrosoftTokenStep, then toggle cloud: error & resume must vanish.
    client.verifyOAuthTokenAccount.mockResolvedValueOnce({
      sessionId: '12121212-1212-4121-8121-121212121212',
      emailAddress: 'lin@contoso.partner.onmschina.cn',
      providerId: 'microsoft-work',
      protocol: 'graph',
      canWrite: true,
      canSend: true,
    })
    client.createOAuthAccount.mockRejectedValueOnce(
      new MailxClientError({ code: 'oauthSessionExpired', field: null, message: '' }),
    )
    fireEvent.paste(within(dialog).getByLabelText('邮箱地址'), {
      clipboardData: {
        getData: () => `lin@contoso.partner.onmschina.cn----${CLIENT_CN}----${RT_CN}`,
      },
    })
    await userEvent.click(within(dialog).getByRole('button', { name: '验证并下一步' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(await within(dialog).findByRole('alert')).toBeInTheDocument()
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('lin@contoso.partner.onmschina.cn')

    await userEvent.click(within(dialog).getByRole('radio', { name: /全球版（默认）/ }))
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(dialog).getByLabelText('邮箱地址')).toHaveValue('')

    // 4. Step 3 -> Step 2 (oauthSessionExpired) in SignInStep, then toggle cloud: error & resume must vanish.
    await userEvent.click(within(dialog).getByRole('radio', { name: /浏览器登录/ }))
    await userEvent.click(within(dialog).getByRole('radio', { name: /中国版（世纪互联）/ }))
    client.beginOAuthAccount.mockResolvedValueOnce({ sessionId: '34343434-3434-4343-8343-343434343434' })
    client.finishOAuthAccount.mockResolvedValueOnce({
      kind: 'verified',
      emailAddress: 'lin@contoso.partner.onmschina.cn',
    })
    client.createOAuthAccount.mockRejectedValueOnce(
      new MailxClientError({ code: 'oauthSessionExpired', field: null, message: '' }),
    )
    await userEvent.type(within(dialog).getByLabelText('应用程序（客户端）ID（Client ID）'), CLIENT_CN)
    await userEvent.click(within(dialog).getByRole('button', { name: '在浏览器中登录' }))
    await within(dialog).findByLabelText('账号名称')
    await userEvent.click(within(dialog).getByRole('button', { name: '完成' }))
    expect(await within(dialog).findByRole('alert')).toBeInTheDocument()

    await userEvent.click(within(dialog).getByRole('radio', { name: /全球版（默认）/ }))
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('radio', { name: /中国版（世纪互联）/ }))
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(dialog).getByLabelText('应用程序（客户端）ID（Client ID）')).toHaveValue('')
  })

  it('formats 21Vianet connectionMethod with locale-appropriate parentheses', async () => {
    const chinaGraph = chinaByoGraphAccount()
    expect(connectionMethod(chinaGraph)).toBe('Microsoft 365（世纪互联） · 浏览器登录')
    await i18n.changeLanguage('en')
    try {
      expect(connectionMethod(chinaGraph)).toBe('Microsoft 365 (21Vianet) · Browser sign-in')
    } finally {
      await i18n.changeLanguage('zh-CN')
    }
  })
})
