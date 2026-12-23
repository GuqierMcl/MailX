import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { Account } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { toast } from '@/components/ui/toast'
import * as capabilitiesModule from '@/lib/host/capabilities'
import { exampleAccount, testClient } from './test-fixtures'
import { SignInAgain } from './sign-in-again'

function oauthAccount(state: 'connected' | 'needsReauthorization'): Account {
  const endpoint = { id: 'oauth-profile', generation: 1, credentialConfigured: true, trust: 'trusted' as const }
  return exampleAccount({
    providerId: 'microsoft-work', revision: 4,
    authentication: { kind: 'oauth2', configuration: { providerId: 'microsoft-work', issuer: 'https://issuer.example', clientRegistrationId: 'registration', authorizationSubject: 'subject', targetMailboxResource: null }, state, imap: endpoint, smtp: endpoint },
  })
}

vi.mock('@/components/ui/toast', () => ({ toast: { info: vi.fn(() => 'waiting-toast'), success: vi.fn(), error: vi.fn(), close: vi.fn() } }))

describe('sign in again', () => {
  beforeEach(() => vi.clearAllMocks())

  it('is the primary button when the account needs it, and starts the sign-in for the exact revision', async () => {
    const client = testClient()
    const onSignedIn = vi.fn()
    const account = oauthAccount('needsReauthorization')
    render(<SignInAgain client={client} account={account} onSignedIn={onSignedIn} />)
    // The page header says what is wrong; this component is only the button.
    expect(screen.queryByText('需要重新登录，这个邮箱才能继续使用')).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledOnce())
    expect(toast.success).toHaveBeenCalledWith('已重新登录')
    expect(client.reauthorizeOAuthAccount).toHaveBeenCalledWith({ providerId: 'microsoft-work', accountId: account.id, expectedRevision: 4 })
    expect(client.finishOAuthReauthorization).toHaveBeenCalledWith('dddddddd-dddd-4ddd-8ddd-dddddddddddd')
    // A sign-in again never goes through the new-account calls.
    expect(client.finishOAuthAccount).not.toHaveBeenCalled()
    expect(client.createOAuthAccount).not.toHaveBeenCalled()
  })

  it('is a quiet button while the sign-in works and the primary one when it is needed', () => {
    const { rerender } = render(<SignInAgain client={testClient()} account={oauthAccount('connected')} onSignedIn={vi.fn()} />)
    expect(screen.getByRole('button', { name: '重新登录' })).toHaveClass('border-border')
    rerender(<SignInAgain client={testClient()} account={oauthAccount('connected')} required onSignedIn={vi.fn()} />)
    expect(screen.getByRole('button', { name: '重新登录' })).toHaveClass('bg-primary')
  })

  it('reports a failed sign-in as a plain toast', async () => {
    const client = testClient()
    client.finishOAuthReauthorization.mockRejectedValue(new MailxClientError({ code: 'oauthMailboxRefused', message: '', field: null }))
    const onSignedIn = vi.fn()
    render(<SignInAgain client={client} account={oauthAccount('needsReauthorization')} onSignedIn={onSignedIn} />)
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith('重新登录没有成功', { description: expect.stringMatching(/无法用这个微软账号打开该邮箱/) }))
    expect(onSignedIn).not.toHaveBeenCalled()
  })

  it('cancels a pending sign-in and does not report it as a failure', async () => {
    const client = testClient()
    let release: (reason: unknown) => void = () => undefined
    client.finishOAuthReauthorization.mockImplementation(() => new Promise((_resolve, reject) => { release = reject }))
    client.cancelOAuthAccount.mockImplementation(async () => { release(new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null })) })
    render(<SignInAgain client={client} account={oauthAccount('needsReauthorization')} onSignedIn={vi.fn()} />)
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await userEvent.click(await screen.findByRole('button', { name: '取消' }))
    expect(toast.info).toHaveBeenCalledWith('请在浏览器中完成登录', expect.objectContaining({ description: expect.any(String) }))
    await waitFor(() => expect(client.cancelOAuthAccount).toHaveBeenCalledOnce())
    await waitFor(() => expect(toast.close).toHaveBeenCalledWith('waiting-toast'))
    expect(await screen.findByRole('button', { name: '重新登录' })).toBeInTheDocument()
    expect(toast.error).not.toHaveBeenCalled()
  })

  it('renders nothing for a password account', () => {
    const { container } = render(<SignInAgain client={testClient()} account={exampleAccount()} onSignedIn={vi.fn()} />)
    expect(container).toBeEmptyDOMElement()
  })

  it('shows the device code controls during web reauthorization until finished', async () => {
    const client = testClient()
    let resolveFinish!: (account: Account) => void
    client.reauthorizeOAuthAccount.mockResolvedValue({
      sessionId: 'dddddddd-dddd-4ddd-8ddd-dddddddddddd',
      deviceCode: {
        userCode: 'REAUTH-88',
        verificationUri: 'https://www.microsoft.com/link',
        expiresInSecs: 900,
      },
    })
    client.finishOAuthReauthorization.mockImplementation(() => new Promise((resolve) => { resolveFinish = resolve }))
    const onSignedIn = vi.fn()
    render(<SignInAgain client={client} account={oauthAccount('needsReauthorization')} onSignedIn={onSignedIn} />)
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    expect(await screen.findByText('REAUTH-88')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '打开微软验证页' })).toBeInTheDocument()
    resolveFinish(oauthAccount('connected'))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledOnce())
  })

  it('reuses stored client secret on 1-click Gmail re-sign-in and supports rotating client credentials', async () => {
    const endpoint = { id: 'gmail-oauth', generation: 1, credentialConfigured: true, trust: 'trusted' as const }
    const gmailAccount = exampleAccount({
      providerId: 'gmail',
      revision: 3,
      authentication: {
        kind: 'oauth2',
        configuration: {
          providerId: 'gmail',
          issuer: 'https://accounts.google.com',
          clientRegistrationId: 'gmail-custom-v1-abc',
          customClientId: 'fixture-old.apps.googleusercontent.com',
          authorizationSubject: 'google-sub-1',
          targetMailboxResource: 'alice@gmail.com',
        },
        state: 'needsReauthorization',
        imap: endpoint,
        smtp: endpoint,
      },
    })
    const client = testClient()
    const onSignedIn = vi.fn()
    render(<SignInAgain client={client} account={gmailAccount} onSignedIn={onSignedIn} />)

    // 1-click sign-in reuses stored secret without passing customClient.
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledOnce())
    expect(client.reauthorizeOAuthAccount).toHaveBeenCalledWith({
      providerId: 'gmail',
      accountId: gmailAccount.id,
      expectedRevision: 3,
    })

    // Clicking "Change client" opens the dialog pre-filled with customClientId and submits replacement credentials.
    await userEvent.click(screen.getByRole('button', { name: '更换客户端' }))
    const idInput = await screen.findByLabelText('客户端 ID（Client ID）')
    expect(idInput).toHaveValue('fixture-old.apps.googleusercontent.com')
    await userEvent.clear(idInput)
    await userEvent.type(idInput, 'fixture-new.apps.googleusercontent.com')
    await userEvent.type(screen.getByLabelText('客户端密钥（Client Secret）'), 'synthetic-rotated')
    await userEvent.click(screen.getByRole('button', { name: '前往浏览器重新登录' }))
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledTimes(2))
    expect(client.reauthorizeOAuthAccount).toHaveBeenLastCalledWith({
      providerId: 'gmail',
      accountId: gmailAccount.id,
      expectedRevision: 3,
      customClient: {
        clientId: 'fixture-new.apps.googleusercontent.com',
        clientSecret: 'synthetic-rotated',
      },
    })
  })

  it('opens the credentials dialog directly when a synced Gmail OAuth account has no stored secret, and disables on web host', async () => {
    const endpoint = { id: 'gmail-oauth', generation: 1, credentialConfigured: false, trust: 'trusted' as const }
    const syncedGmail = exampleAccount({
      providerId: 'gmail',
      revision: 2,
      authentication: {
        kind: 'oauth2',
        configuration: {
          providerId: 'gmail',
          issuer: 'https://accounts.google.com',
          clientRegistrationId: 'gmail-custom-v1-abc',
          customClientId: 'fixture-synced.apps.googleusercontent.com',
          authorizationSubject: 'google-sub-1',
          targetMailboxResource: 'alice@gmail.com',
        },
        state: 'needsReauthorization',
        imap: endpoint,
        smtp: endpoint,
      },
    })
    const client = testClient()
    const { rerender } = render(<SignInAgain client={client} account={syncedGmail} onSignedIn={vi.fn()} />)
    expect(screen.queryByRole('button', { name: '更换客户端' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    expect(await screen.findByLabelText('客户端 ID（Client ID）')).toHaveValue('fixture-synced.apps.googleusercontent.com')
    expect(client.reauthorizeOAuthAccount).not.toHaveBeenCalled()

    const spy = vi.spyOn(capabilitiesModule, 'supports').mockImplementation((cap) => cap !== 'customOAuthClient')
    try {
      rerender(<SignInAgain client={client} account={syncedGmail} onSignedIn={vi.fn()} />)
      expect(screen.getByRole('button', { name: '仅支持在桌面端重新登录' })).toBeDisabled()
    } finally {
      spy.mockRestore()
    }
  })

  it('clears clientSecret on Cancel, falls back to dialog on secretMissing, and shows Gmail-specific errors', async () => {
    const endpoint = { id: 'gmail-oauth', generation: 1, credentialConfigured: true, trust: 'trusted' as const }
    const gmailAccount = exampleAccount({
      providerId: 'gmail',
      revision: 3,
      authentication: {
        kind: 'oauth2',
        configuration: {
          providerId: 'gmail',
          issuer: 'https://accounts.google.com',
          clientRegistrationId: 'gmail-custom-v1-abc',
          customClientId: 'fixture-keep.apps.googleusercontent.com',
          authorizationSubject: 'google-sub-1',
          targetMailboxResource: 'alice@gmail.com',
        },
        state: 'needsReauthorization',
        imap: endpoint,
        smtp: endpoint,
      },
    })
    const client = testClient()
    render(<SignInAgain client={client} account={gmailAccount} onSignedIn={vi.fn()} />)

    // Typing a secret and clicking Cancel clears clientSecret before the dialog reopens.
    await userEvent.click(screen.getByRole('button', { name: '更换客户端' }))
    const secretInput = await screen.findByLabelText('客户端密钥（Client Secret）')
    await userEvent.type(secretInput, 'synthetic-ephemeral-secret')
    expect(secretInput).toHaveValue('synthetic-ephemeral-secret')
    await userEvent.click(screen.getByRole('button', { name: '取消' }))
    await userEvent.click(screen.getByRole('button', { name: '更换客户端' }))
    expect(await screen.findByLabelText('客户端密钥（Client Secret）')).toHaveValue('')
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    // If 1-click reauthorize hits secretMissing, fall back to opening the credentials dialog.
    client.reauthorizeOAuthAccount.mockRejectedValueOnce(new MailxClientError({ code: 'secretMissing', message: '', field: null }))
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    expect(await screen.findByLabelText('客户端 ID（Client ID）')).toHaveValue('fixture-keep.apps.googleusercontent.com')
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    // Gmail-specific error messages replace Microsoft wording.
    client.finishOAuthReauthorization.mockRejectedValueOnce(new MailxClientError({ code: 'oauthMailboxRefused', message: '', field: null }))
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith('重新登录没有成功', {
      description: expect.stringMatching(/无法用这个 Google 账号打开 Gmail 邮箱/),
    }))

    client.finishOAuthReauthorization.mockRejectedValueOnce(new MailxClientError({ code: 'oauthInvalidResponse', message: '', field: null }))
    await userEvent.click(screen.getByRole('button', { name: '重新登录' }))
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith('重新登录没有成功', {
      description: expect.stringMatching(/桌面应用（Desktop app）/),
    }))
  })
})
