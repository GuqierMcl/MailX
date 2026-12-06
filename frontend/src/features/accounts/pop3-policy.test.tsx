import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { Account, ConnectionInput } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { Pop3PolicyFields } from './pop3-policy'
import { testClient } from './test-fixtures'

const WARNING = /该服务器不支持 UIDL/

function pop3Account(overrides: Partial<Extract<Account, { backend: 'pop3' }>> = {}): Extract<Account, { backend: 'pop3' }> {
  const base: Account = {
    id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', revision: 4,
    displayName: '旧邮箱', color: null, senderName: null, useProviderIcon: false, syncWindow: null,
    emailAddress: 'me@pop3.example.com', providerId: null, mailboxSourceId: 'source-p',
    backend: 'pop3',
    pop3: {
      host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
      leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false, supportsUidl: false,
    },
    authentication: { kind: 'pop3', pop3: { id: 'auth-p', generation: 1, credentialConfigured: true, trust: 'trusted' } },
    route: { kind: 'direct' }, routeRevision: 1, defaultRouteRevision: null,
    connectionStatus: 'unverified', createdAt: '2026-11-01T00:00:00Z', updatedAt: '2026-11-01T00:00:00Z',
  }
  return { ...base, ...overrides } as Extract<Account, { backend: 'pop3' }>
}

function renderFields(account: Extract<Account, { backend: 'pop3' }>, client: MailxClient) {
  const onSaved = vi.fn()
  render(<Pop3PolicyFields client={client} account={account} disabled={false} onSaved={onSaved} />)
  return { onSaved, client }
}

describe('POP3 server-copy policy', () => {
  it('warns only when the server lacks UIDL and the choice deletes', async () => {
    const account = pop3Account()
    renderFields(account, testClient([account]))
    expect(screen.queryByText(WARNING)).not.toBeInTheDocument()

    // A local delete is a server delete too, so it warns.
    await userEvent.click(screen.getByRole('switch', { name: '在本机删除时也删除服务器副本' }))
    expect(screen.getByText(WARNING)).toBeInTheDocument()
  })

  it('does not warn when the server reported UIDL support', () => {
    const account = pop3Account({
      pop3: {
        host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
        leaveOnServer: 'deleteAfterFetch', deleteOnServerWhenDeletedLocally: true, supportsUidl: true,
      },
    })
    renderFields(account, testClient([account]))
    expect(screen.queryByText(WARNING)).not.toBeInTheDocument()
  })

  it('states the consequence of deleting server copies even when the server has UIDL', async () => {
    const account = pop3Account({
      pop3: {
        host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
        leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false, supportsUidl: true,
      },
    })
    renderFields(account, testClient([account]))
    const risk = /删除服务器副本后无法恢复/
    expect(screen.queryByText(risk)).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('combobox', { name: '服务器副本' }))
    await userEvent.click(await screen.findByRole('option', { name: '下载后删除' }))
    expect(screen.getByText(risk)).toBeInTheDocument()
    // The UIDL-specific warning stays for servers that cannot name a message.
    expect(screen.queryByText(WARNING)).not.toBeInTheDocument()
  })

  it('saves the chosen policy and keeps the stored password', async () => {
    const account = pop3Account()
    const client = testClient([account])
    const { onSaved } = renderFields(account, client)

    await userEvent.click(screen.getByRole('combobox', { name: '服务器副本' }))
    await userEvent.click(await screen.findByRole('option', { name: '下载后删除' }))
    expect(screen.getByText(WARNING)).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce())
    const request = vi.mocked(client.updateConnection).mock.calls[0][0]
    expect(request.accountId).toBe(account.id)
    expect(request.expectedRevision).toBe(account.revision)
    const connection = request.connection as ConnectionInput & { backend: string; pop3: Record<string, unknown> }
    expect(connection.backend).toBe('pop3')
    expect(connection.pop3.leaveOnServer).toBe('deleteAfterFetch')
    expect(connection.pop3).not.toHaveProperty('leaveOnServerDays')
    expect(connection.authentication).toEqual({
      kind: 'password', mode: 'pop3', password: { action: 'keep' }, smtpPassword: null,
    })
  })

  it('refuses a day count outside 1–3650 without sending anything', async () => {
    const account = pop3Account({
      pop3: {
        host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
        leaveOnServer: 'deleteAfterDays', leaveOnServerDays: 30, deleteOnServerWhenDeletedLocally: false, supportsUidl: false,
      },
    })
    const client = testClient([account])
    renderFields(account, client)

    const days = screen.getByLabelText('保留天数')
    await userEvent.clear(days)
    await userEvent.type(days, '0')
    expect(screen.getByText('请输入 1 到 3650 之间的天数。')).toBeInTheDocument()
    const save = screen.getByRole('button', { name: '保存' })
    expect(save).toBeDisabled()
    expect(client.updateConnection).not.toHaveBeenCalled()
  })
})
