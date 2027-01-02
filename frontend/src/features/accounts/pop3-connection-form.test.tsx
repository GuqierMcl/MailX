import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { ConnectionInput } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { Pop3ConnectionForm } from './pop3-connection-form'
import { POP3_PROVIDER } from './providers'
import { examplePop3Account, testClient } from './test-fixtures'

const props = () => ({
  submitLabel: '下一步', submittingLabel: '保存中…',
  onBusyChange: vi.fn(), onDirtyChange: vi.fn(),
})

function field(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } })
}

function fillReceiveOnly(password = 'synthetic-secret', email = 'me@pop3.example.com') {
  field('邮箱地址', email)
  field('POP3 主机', 'pop3.example.com')
  field('收信密码', password)
}

describe('POP3 connection form', () => {
  it('builds a receive-only connection by default, with no outgoing server', async () => {
    const client = testClient()
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={onSubmit} />)

    fillReceiveOnly()
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce())
    const connection = onSubmit.mock.calls[0][0] as ConnectionInput & { pop3: Record<string, unknown> }
    expect(connection).toMatchObject({
      emailAddress: 'me@pop3.example.com', providerId: 'pop3', backend: 'pop3',
      pop3: {
        host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me@pop3.example.com',
        leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false,
        // The one-time history option is off unless the user turns it on.
        markHistoryReadOnFirstSync: false,
      },
      authentication: { kind: 'password', mode: 'pop3', password: { action: 'replace', value: 'synthetic-secret' }, smtpPassword: null },
      route: { kind: 'inherit' },
    })
    expect(connection).not.toHaveProperty('smtp')
    expect(connection).not.toHaveProperty('imap')
  })

  it('offers the first-sync history option and sends it when chosen', async () => {
    const client = testClient()
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={onSubmit} />)

    // The form is where a new account decides this, because the first round
    // starts as soon as the account exists.
    const toggle = screen.getByRole('switch', { name: '把历史邮件标记为已读' })
    expect(toggle).not.toBeChecked()
    fillReceiveOnly()
    await userEvent.click(toggle)
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce())
    const connection = onSubmit.mock.calls[0][0] as ConnectionInput & { pop3: Record<string, unknown> }
    expect(connection.pop3.markHistoryReadOnFirstSync).toBe(true)
  })

  it('adds an outgoing server only after the switch is turned on', async () => {
    const client = testClient()
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={onSubmit} />)

    fillReceiveOnly()
    // The form says what receive-only means before the switch is touched.
    expect(screen.getByText('只收信：不能发送、回复或转发邮件，也不会出现在发件账号列表中。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('switch', { name: '用 SMTP 发信' }))
    field('SMTP 主机', 'smtp.example.com')
    field('发信密码', 'synthetic-send-secret')
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce())
    const connection = onSubmit.mock.calls[0][0] as ConnectionInput & { smtp: Record<string, unknown> }
    // The outgoing server keeps the same default as an IMAP account's SMTP side.
    expect(connection.smtp).toMatchObject({ host: 'smtp.example.com', port: 465, tls: 'implicit', username: 'me@pop3.example.com' })
    expect(connection.authentication).toMatchObject({ mode: 'pop3', smtpPassword: { action: 'replace', value: 'synthetic-send-secret' } })
  })

  it('refuses an outgoing server without its password', async () => {
    const client = testClient()
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={onSubmit} />)

    fillReceiveOnly()
    await userEvent.click(screen.getByRole('switch', { name: '用 SMTP 发信' }))
    field('SMTP 主机', 'smtp.example.com')
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    expect(screen.getAllByText('请重新输入密码或授权码，空白不会覆盖已保存的凭证。').length).toBeGreaterThan(0)
    expect(onSubmit).not.toHaveBeenCalled()
  })

  it('reports the POP3 host field instead of sending', async () => {
    const client = testClient()
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={onSubmit} />)

    field('邮箱地址', 'me@pop3.example.com')
    field('POP3 主机', 'pop3://bad host')
    field('收信密码', 'synthetic-secret')
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    expect(screen.getByLabelText('POP3 主机')).toHaveAttribute('aria-invalid', 'true')
    expect(screen.getAllByText('请填写主机名或 IP 地址，不要包含协议、路径、用户名或密码。').length).toBeGreaterThan(0)
    expect(onSubmit).not.toHaveBeenCalled()
  })

  it('refuses an unencrypted endpoint that the user has not confirmed', async () => {
    const client = testClient()
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={onSubmit}
      initialDraft={{
        emailAddress: 'me@pop3.example.com', imap: { host: '', port: '993', tls: 'implicit', username: '' },
        smtp: { host: 'smtp.example.com', port: '587', tls: 'startTls', username: '' },
        pop3: { host: 'pop3.example.com', port: '110', tls: 'none', username: '' },
        pop3Smtp: false, pop3MarkHistoryRead: false, mode: 'shared', sharedPassword: { replace: true, value: '' }, imapPassword: { replace: true, value: '' },
        smtpPassword: { replace: true, value: '' }, pop3Password: { replace: true, value: 'synthetic-secret' },
        oauthClientId: '', oauthClientSecret: '', oauthTenant: '',
        routeKind: 'direct', proxyKind: 'socks5', proxyHost: '', proxyPort: '1080', proxyAuth: false,
        proxyUsername: '', proxyPassword: { replace: true, value: '' }, imageProxyDns: false, confirmImageProxyDns: false,
      }} />)

    await userEvent.click(screen.getByRole('button', { name: '下一步' }))
    expect(screen.getByText('未加密：密码和邮件以明文传输。')).toBeInTheDocument()
    expect(onSubmit).not.toHaveBeenCalled()
  })

  it('asks for confirmation before switching a POP3 server to no encryption', async () => {
    const client = testClient()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={vi.fn()} />)

    await userEvent.click(screen.getByRole('combobox', { name: 'POP3 连接安全' }))
    await userEvent.click(await screen.findByRole('option', { name: '不加密' }))

    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText('确定不加密 POP3 连接？')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    expect(screen.getByRole('combobox', { name: 'POP3 连接安全' })).toHaveTextContent('TLS')
  })

  it('keeps the saved server-copy policy and stored credentials when the endpoint is edited', async () => {
    const account = examplePop3Account({
      pop3: {
        host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
        leaveOnServer: 'deleteAfterDays', leaveOnServerDays: 7, deleteOnServerWhenDeletedLocally: true, supportsUidl: true,
        markHistoryReadOnFirstSync: false,
      },
    })
    const client = testClient([account])
    const onSubmit = vi.fn()
    render(<Pop3ConnectionForm client={client} account={account} {...props()} onSubmit={onSubmit} />)

    field('POP3 主机', 'pop3.new.example.com')
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce())
    const connection = onSubmit.mock.calls[0][0] as ConnectionInput & { pop3: Record<string, unknown> }
    expect(connection.pop3).toMatchObject({
      host: 'pop3.new.example.com', leaveOnServer: 'deleteAfterDays', leaveOnServerDays: 7, deleteOnServerWhenDeletedLocally: true,
    })
    expect(connection.authentication).toMatchObject({ mode: 'pop3', password: { action: 'keep' }, smtpPassword: null })
  })

  it('tests only the receiving server when no outgoing server is set', async () => {
    const client = testClient()
    render(<Pop3ConnectionForm client={client} account={null} provider={POP3_PROVIDER} {...props()} onSubmit={vi.fn()} />)

    fillReceiveOnly()
    await userEvent.click(screen.getByRole('button', { name: '测试登录' }))

    await waitFor(() => expect(client.verifyDraftConnection).toHaveBeenCalledOnce())
    const connection = vi.mocked(client.verifyDraftConnection).mock.calls[0][0] as ConnectionInput & { backend: string; pop3: Record<string, unknown> }
    expect(connection.backend).toBe('pop3')
    expect(connection).not.toHaveProperty('smtp')
  })

  it('asks before a new receive server deletes mail that exists only here, then resends the same draft', async () => {
    const account = examplePop3Account()
    const client = testClient([account])
    // The core refuses the first attempt and names how many local-only messages are at stake.
    const onSubmit = vi.fn()
      .mockRejectedValueOnce(new MailxClientError({
        code: 'authoritativeDestroyConfirmationRequired', message: '', field: null, affectedCount: 12,
      }))
      .mockResolvedValueOnce(undefined)
    render(<Pop3ConnectionForm client={client} account={account} {...props()} onSubmit={onSubmit} />)

    field('POP3 主机', 'pop3.other.example.com')
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))

    const dialog = await screen.findByRole('alertdialog')
    expect(within(dialog).getByText(/有 12 封邮件只保存在本机/)).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()

    await userEvent.click(within(dialog).getByRole('button', { name: '删除这些邮件并继续' }))
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(2))
    // The password was already sent and cleared from the visible form; the
    // confirmation carries the exact same connection.
    expect(onSubmit.mock.calls[1][0]).toEqual(onSubmit.mock.calls[0][0])
    expect(onSubmit.mock.calls[1][2]).toEqual({ confirmAuthoritativeDestroy: true })
  })

  it('keeps the account when the source change is not confirmed', async () => {
    const account = examplePop3Account()
    const onSubmit = vi.fn().mockRejectedValue(new MailxClientError({
      code: 'authoritativeDestroyConfirmationRequired', message: '', field: null, affectedCount: 3,
    }))
    render(<Pop3ConnectionForm client={testClient([account])} account={account} {...props()} onSubmit={onSubmit} />)

    field('POP3 主机', 'pop3.other.example.com')
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))
    const dialog = await screen.findByRole('alertdialog')
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))

    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())
    expect(onSubmit).toHaveBeenCalledOnce()
  })
})
