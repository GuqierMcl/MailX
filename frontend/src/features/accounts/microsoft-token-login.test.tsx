import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { Account } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import * as capabilitiesModule from '@/lib/host/capabilities'
import * as clipboardModule from '@/lib/clipboard'
import { toast } from '@/components/ui/toast'
import { OnboardingStage } from '@/features/onboarding/onboarding-stage'
import { AddAccountDialog } from './add-account-dialog'
import { VerificationSummary } from './connection-verification'
import { SignInAgain } from './sign-in-again'
import { exampleAccount, testClient } from './test-fixtures'

const CLIENT_A = '11111111-2222-3333-4444-555555555555'
const RT_A = 'M.C500_BAY.0.U.-CgAB_ExampleRefreshTokenValue1234567890'
const RT_B = '0.AQoA_Part1---Part2---Part3_ValidBase64UrlToken1234567890'

vi.mock('@/components/ui/toast', () => ({
  toast: { info: vi.fn(), success: vi.fn(), error: vi.fn(), close: vi.fn() },
}))

function importedTokenAccount(overrides: Partial<Account> = {}): Account {
  const endpoint = { id: 'oauth-token-profile', generation: 1, credentialConfigured: true, trust: 'trusted' as const }
  return exampleAccount({
    id: '22222222-2222-4222-8222-222222222222',
    providerId: 'microsoft-personal',
    emailAddress: 'alice@outlook.com',
    revision: 2,
    authentication: {
      kind: 'oauth2',
      configuration: {
        providerId: 'microsoft-personal',
        issuer: 'https://login.microsoftonline.com/consumers/v2.0',
        clientRegistrationId: 'ms-token-v1:personal:g-rws:pub:consumers:0123456789abcdef',
        customClientId: CLIENT_A,
        authorizationSubject: 'graph-inbox:INBOX-1',
        targetMailboxResource: 'alice@outlook.com',
        reauthorization: 'importedToken',
        canSend: true,
        canWrite: true,
      },
      state: 'needsReauthorization',
      imap: endpoint,
      smtp: endpoint,
    },
    ...overrides,
  })
}

async function openOutlookTokenMode(dialog: HTMLElement) {
  await userEvent.click(within(dialog).getByRole('radio', { name: 'Outlook' }))
  await userEvent.click(within(dialog).getByRole('button', { name: '下一步' }))
  await userEvent.click(within(dialog).getByRole('radio', { name: /已有 OAuth 令牌/ }))
}

describe('Microsoft OAuth token login, batch import & renewal', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    vi.restoreAllMocks()
  })

  it('shows the 2-card Microsoft method switcher on both Desktop and Web hosts, supports Smart Paste, read-only Step 3 notice, and back-navigation secret clearing', async () => {
    // Simulate self-hosted Web host where Gmail customOAuthClient is unavailable:
    // Microsoft OAuth token mode must STILL be available!
    vi.spyOn(capabilitiesModule, 'supports').mockImplementation((cap) => cap !== 'customOAuthClient')

    const client = testClient()
    client.verifyOAuthTokenAccount.mockResolvedValue({
      sessionId: 'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee',
      emailAddress: 'alice@outlook.com',
      providerId: 'microsoft-personal',
      protocol: 'graph',
      canWrite: false,
      canSend: false,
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
    await openOutlookTokenMode(dialog)

    // Smart Paste single 4-field line strips password and fills all 3 inputs.
    const emailInput = within(dialog).getByLabelText('邮箱地址')
    fireEvent.paste(emailInput, {
      clipboardData: {
        getData: () => `alice@outlook.com----PlainPass!----${CLIENT_A}----${RT_A}`,
      },
    })
    expect(emailInput).toHaveValue('alice@outlook.com')
    expect(within(dialog).getByLabelText('客户端 ID（Client ID）')).toHaveValue(CLIENT_A)
    expect(within(dialog).getByLabelText('刷新令牌（Refresh Token）')).toHaveValue(RT_A)
    expect(toast.success).toHaveBeenCalledWith('已自动识别并填入凭据，并已丢弃其中的明文密码列。')

    // Verify & advance to Step 3: read-only notice appears.
    await userEvent.click(within(dialog).getByRole('button', { name: '验证并下一步' }))
    expect(await within(dialog).findByText(/该令牌当前为只读收信权限/)).toBeInTheDocument()

    // Back button returns to microsoftToken with refreshToken cleared and email/clientId retained.
    await userEvent.click(within(dialog).getByRole('button', { name: '上一步' }))
    expect(await within(dialog).findByLabelText('邮箱地址')).toHaveValue('alice@outlook.com')
    expect(within(dialog).getByLabelText('客户端 ID（Client ID）')).toHaveValue(CLIENT_A)
    expect(within(dialog).getByLabelText('刷新令牌（Refresh Token）')).toHaveValue('')
  })

  it('keeps OnboardingStage mounted mid-batch when accounts update, retries network failures with idempotent Profile assignment, and copies failures without tokens', async () => {
    const copySpy = vi.spyOn(clipboardModule, 'writeClipboardText').mockResolvedValue(true)
    const client = testClient()
    let aliceAttempts = 0
    const createdAccountA = importedTokenAccount({ id: 'aaaa1111-1111-4111-8111-111111111111', emailAddress: 'a@outlook.com' })
    const createdAccountB = importedTokenAccount({ id: 'bbbb2222-2222-4222-8222-222222222222', emailAddress: 'b@outlook.com' })

    const onAccountCreated = vi.fn()
    const onComplete = vi.fn()

    let currentAccounts: Account[] = []
    const { rerender } = render(
      <OnboardingStage
        client={client}
        initialAct="account"
        mode="firstRun"
        accounts={currentAccounts}
        syncStates={{}}
        onAccountCreated={onAccountCreated}
        onOpenSettings={vi.fn()}
        onComplete={onComplete}
      />,
    )

    client.createOAuthTokenAccount.mockImplementation(async (input) => {
      if (input.emailAddress === 'a@outlook.com') {
        // Simulate background tree refresh updating OnboardingStage's `accounts` prop mid-batch!
        currentAccounts = [createdAccountA]
        rerender(
          <OnboardingStage
            client={client}
            initialAct="account"
            mode="firstRun"
            accounts={currentAccounts}
            syncStates={{}}
            onAccountCreated={onAccountCreated}
            onOpenSettings={vi.fn()}
            onComplete={onComplete}
          />,
        )
        return { account: createdAccountA, protocol: 'graph', canWrite: true, canSend: true }
      }
      aliceAttempts += 1
      if (aliceAttempts === 1) {
        throw new MailxClientError({ code: 'oauthTimeout', message: '', field: null })
      }
      return { account: createdAccountB, protocol: 'imapSmtp', canWrite: true, canSend: false }
    })

    // Navigate to Outlook -> Existing OAuth token -> paste 2 lines -> jump to batch import.
    await userEvent.click(screen.getByRole('radio', { name: 'Outlook' }))
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))
    await userEvent.click(screen.getByRole('radio', { name: /已有 OAuth 令牌/ }))

    fireEvent.paste(screen.getByLabelText('邮箱地址'), {
      clipboardData: {
        getData: () => [
          `a@outlook.com----Pass1----${CLIENT_A}----${RT_A}`,
          `b@outlook.com----Pass2----${CLIENT_A}----${RT_B}`,
        ].join('\n'),
      },
    })
    await userEvent.click(await screen.findByRole('button', { name: '切换到批量导入' }))

    // Verify password columns were already stripped from the batch textarea!
    const textarea = await screen.findByLabelText('批量导入微软邮箱令牌')
    expect((textarea as HTMLTextAreaElement).value).not.toContain('Pass1')
    expect((textarea as HTMLTextAreaElement).value).not.toContain('Pass2')

    await userEvent.click(screen.getByRole('button', { name: '开始导入（2）' }))

    // OnboardingStage must remain on the batch summary screen even though `accounts` became non-empty!
    expect(await screen.findByText('导入完成：成功 1 个 · 跳过 0 个 · 失败 1 个')).toBeInTheDocument()

    // Copy failure list must include email & reason, NEVER any refresh token!
    await userEvent.click(screen.getByRole('button', { name: '复制失败列表' }))
    await waitFor(() => expect(copySpy).toHaveBeenCalledOnce())
    const copiedText = copySpy.mock.calls[0][0]
    expect(copiedText).toContain('b@outlook.com')
    expect(copiedText).not.toContain(RT_A)
    expect(copiedText).not.toContain(RT_B)

    // Retry network failure succeeds and transitions to 2 succeeded.
    await userEvent.click(screen.getByRole('button', { name: '重试网络失败项（1）' }))
    expect(await screen.findByText('导入完成：成功 2 个 · 跳过 0 个 · 失败 0 个')).toBeInTheDocument()
  })

  it('renders [更新令牌] in SignInAgain on Web & Desktop, rejects Smart Paste for a different email, and updates token in place', async () => {
    vi.spyOn(capabilitiesModule, 'supports').mockReturnValue(false)
    const client = testClient()
    const account = importedTokenAccount()
    const renewed = importedTokenAccount({ revision: 3, authentication: { ...account.authentication, state: 'connected' } as Account['authentication'] })
    client.reauthorizeOAuthTokenAccount.mockResolvedValue({
      account: renewed,
      protocol: 'graph',
      canWrite: true,
      canSend: true,
    })
    const onSignedIn = vi.fn()

    render(<SignInAgain client={client} account={account} onSignedIn={onSignedIn} />)
    await userEvent.click(screen.getByRole('button', { name: '更新令牌' }))

    const clientIdInput = await screen.findByLabelText('客户端 ID（Client ID）')
    expect(clientIdInput).toHaveValue(CLIENT_A)

    // Smart Paste with a DIFFERENT email is rejected and does NOT overwrite refresh token.
    fireEvent.paste(clientIdInput, {
      clipboardData: {
        getData: () => `other@outlook.com----${CLIENT_A}----${RT_B}`,
      },
    })
    expect(await screen.findByText(/与当前账号 alice@outlook.com 不一致/)).toBeInTheDocument()
    expect(screen.getByLabelText('刷新令牌（Refresh Token）')).toHaveValue('')

    // Smart Paste with the MATCHING email populates fields cleanly and submits.
    fireEvent.paste(clientIdInput, {
      clipboardData: {
        getData: () => `ALICE@outlook.com----Pass!----${CLIENT_A}----${RT_B}`,
      },
    })
    await userEvent.click(screen.getByRole('button', { name: '验证并更新' }))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledWith(renewed))
    expect(client.reauthorizeOAuthTokenAccount).toHaveBeenCalledWith({
      accountId: account.id,
      expectedRevision: 2,
      clientId: CLIENT_A,
      refreshToken: RT_B,
      clientSecret: { action: 'keep' },
    })
  })

  it('returns to the Microsoft token step from Onboarding batch summary when 0 accounts succeeded', async () => {
    const client = testClient()
    client.createOAuthTokenAccount.mockRejectedValue(
      new MailxClientError({ code: 'oauthReauthorizationRequired', message: '', field: null }),
    )

    render(
      <OnboardingStage
        client={client}
        initialAct="account"
        mode="firstRun"
        accounts={[]}
        syncStates={{}}
        onAccountCreated={vi.fn()}
        onOpenSettings={vi.fn()}
        onComplete={vi.fn()}
      />,
    )

    await userEvent.click(screen.getByRole('radio', { name: 'Outlook' }))
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))
    await userEvent.click(screen.getByRole('radio', { name: /已有 OAuth 令牌/ }))
    await userEvent.click(screen.getByRole('button', { name: '批量导入…' }))

    const textarea = await screen.findByLabelText('批量导入微软邮箱令牌')
    fireEvent.change(textarea, { target: { value: `fail@outlook.com----${CLIENT_A}----${RT_A}` } })
    await userEvent.click(screen.getByRole('button', { name: '开始导入（1）' }))
    expect(await screen.findByText('导入完成：成功 0 个 · 跳过 0 个 · 失败 1 个')).toBeInTheDocument()

    // Clicking Finish when 0 accounts succeeded must leave the summary screen cleanly (not dead no-op).
    await userEvent.click(screen.getByRole('button', { name: '完成' }))
    expect(await screen.findByText('使用已有 OAuth 令牌登录')).toBeInTheDocument()
  })

  it('auto-opens Advanced Settings in SignInAgain when reauthorization returns a clientSecret validation error', async () => {
    const reauthClient = testClient()
    reauthClient.reauthorizeOAuthTokenAccount.mockRejectedValue(
      new MailxClientError({ code: 'validation', message: '', field: 'clientSecret' }),
    )
    render(<SignInAgain client={reauthClient} account={importedTokenAccount()} onSignedIn={vi.fn()} />)
    await userEvent.click(screen.getByRole('button', { name: '更新令牌' }))
    await userEvent.type(await screen.findByLabelText('刷新令牌（Refresh Token）'), RT_B)
    await userEvent.click(screen.getByRole('button', { name: '验证并更新' }))
    expect(await screen.findByText('该微软应用需要提供有效的客户端密钥（Client Secret）。')).toBeVisible()
  })

  it('shows passed instead of outgoing failure in VerificationSummary for receive-only IMAP accounts', () => {
    render(
      <VerificationSummary
        receiveOnly
        state={{
          kind: 'ready',
          report: {
            accountId: 'acc-1',
            revision: 1,
            imap: { status: 'verified', stage: 'complete', code: null },
            smtp: { status: 'failed', stage: 'configuration', code: 'unsupported' },
          },
        }}
      />,
    )
    expect(screen.getByText(/已通过/)).toBeInTheDocument()
    expect(screen.queryByText(/发信未通过/)).not.toBeInTheDocument()
  })
})
