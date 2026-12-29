import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import type { Account, ConnectionInput, Pop3Connection } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { Pop3PolicyFields } from './pop3-policy'
import { testClient } from './test-fixtures'

const WARNING = /该服务器不支持 UIDL/
const MIRROR = '在本机删除时也删除服务器副本'

/** A POP3 account whose server-copy choice is whatever the test needs. */
function pop3Account(pop3: Partial<Pop3Connection> = {}): Extract<Account, { backend: 'pop3' }> {
  return {
    id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', revision: 4,
    displayName: '旧邮箱', color: null, senderName: null, useProviderIcon: false, syncWindow: null, syncInterval: null, offlineWindow: null,
    emailAddress: 'me@pop3.example.com', providerId: null, mailboxSourceId: 'source-p',
    backend: 'pop3',
    pop3: {
      host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
      leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false, supportsUidl: false,
      markHistoryReadOnFirstSync: false, ...pop3,
    },
    authentication: { kind: 'pop3', pop3: { id: 'auth-p', generation: 1, credentialConfigured: true, trust: 'trusted' } },
    route: { kind: 'direct' }, routeRevision: 1, defaultRouteRevision: null,
    connectionStatus: 'unverified', createdAt: '2026-11-01T00:00:00Z', updatedAt: '2026-11-01T00:00:00Z',
  }
}

function renderFields(account: Extract<Account, { backend: 'pop3' }>, client: MailxClient) {
  const onSaved = vi.fn()
  render(<Pop3PolicyFields client={client} account={account} disabled={false} onSaved={onSaved} />)
  return { onSaved, client }
}

function sentConnection(client: MailxClient) {
  const request = vi.mocked(client.updateConnection).mock.calls[0][0]
  return request.connection as ConnectionInput & { backend: string; pop3: Record<string, unknown> }
}

describe('POP3 server-copy policy', () => {
  it('warns only when the server lacks UIDL and the choice deletes', async () => {
    const account = pop3Account()
    renderFields(account, testClient([account]))
    expect(screen.queryByText(WARNING)).not.toBeInTheDocument()

    // Choosing a deleting policy is what may delete, so it warns.
    await userEvent.click(screen.getByRole('combobox', { name: '下载后如何处理服务器上的邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '下载后删除' }))
    expect(screen.getByText(WARNING)).toBeInTheDocument()
  })

  it('does not warn when the server reported UIDL support', () => {
    const account = pop3Account({ leaveOnServer: 'deleteAfterFetch', deleteOnServerWhenDeletedLocally: true, supportsUidl: true })
    renderFields(account, testClient([account]))
    expect(screen.queryByText(WARNING)).not.toBeInTheDocument()
  })

  it('states the consequence of deleting server copies even when the server has UIDL', async () => {
    const account = pop3Account({ supportsUidl: true })
    renderFields(account, testClient([account]))
    const risk = /删除服务器副本后无法恢复/
    expect(screen.queryByText(risk)).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('combobox', { name: '下载后如何处理服务器上的邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '下载后删除' }))
    expect(screen.getByText(risk)).toBeInTheDocument()
    // The UIDL-specific warning stays for servers that cannot name a message.
    expect(screen.queryByText(WARNING)).not.toBeInTheDocument()
  })

  it('disables the linked delete while every copy is kept, and explains why', () => {
    const account = pop3Account({ leaveOnServer: 'keepForever' })
    renderFields(account, testClient([account]))

    const mirror = screen.getByRole('switch', { name: MIRROR })
    expect(mirror).toHaveAttribute('aria-disabled', 'true')
    expect(mirror).not.toBeChecked()
    // The row says what to do instead of just refusing.
    expect(screen.getByText(/服务器保留全部副本时/)).toBeInTheDocument()
  })

  it('never submits the linked delete together with keep-forever', async () => {
    const account = pop3Account({ leaveOnServer: 'deleteAfterFetch', deleteOnServerWhenDeletedLocally: true, supportsUidl: true })
    const client = testClient([account])
    renderFields(account, client)

    // Turning the policy back to keep-forever shuts the linked delete off.
    await userEvent.click(screen.getByRole('combobox', { name: '下载后如何处理服务器上的邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '保留在服务器' }))
    const mirror = screen.getByRole('switch', { name: MIRROR })
    expect(mirror).toHaveAttribute('aria-disabled', 'true')
    expect(mirror).not.toBeChecked()

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.updateConnection).toHaveBeenCalledOnce())
    expect(sentConnection(client).pop3).toMatchObject({
      leaveOnServer: 'keepForever',
      deleteOnServerWhenDeletedLocally: false,
    })
  })

  it('saves the chosen policy and keeps the stored password', async () => {
    const account = pop3Account()
    const client = testClient([account])
    const { onSaved } = renderFields(account, client)

    await userEvent.click(screen.getByRole('combobox', { name: '下载后如何处理服务器上的邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '下载后删除' }))
    expect(screen.getByText(WARNING)).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce())
    const request = vi.mocked(client.updateConnection).mock.calls[0][0]
    expect(request.accountId).toBe(account.id)
    expect(request.expectedRevision).toBe(account.revision)
    const connection = sentConnection(client)
    expect(connection.backend).toBe('pop3')
    expect(connection.pop3.leaveOnServer).toBe('deleteAfterFetch')
    expect(connection.pop3).not.toHaveProperty('leaveOnServerDays')
    expect(connection.pop3.markHistoryReadOnFirstSync).toBe(false)
    expect(connection.authentication).toEqual({
      kind: 'password', mode: 'pop3', password: { action: 'keep' }, smtpPassword: null,
    })
  })

  it('refuses a day count outside 1–3650 without sending anything', async () => {
    const account = pop3Account({ leaveOnServer: 'deleteAfterDays', leaveOnServerDays: 30 })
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

describe('POP3 first-sync history option', () => {
  it('is off by default and saves as a new choice', async () => {
    const account = pop3Account({ supportsUidl: true })
    const client = testClient([account])
    renderFields(account, client)

    const toggle = screen.getByRole('switch', { name: '把历史邮件标记为已读' })
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)

    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(client.updateConnection).toHaveBeenCalledOnce())
    expect(sentConnection(client).pop3.markHistoryReadOnFirstSync).toBe(true)
  })

  it('cannot be changed once the first sync has finished', () => {
    const account = pop3Account({ markHistoryReadOnFirstSync: true, initialSyncCompletedAt: '2026-11-02T00:00:00Z' })
    renderFields(account, testClient([account]))

    expect(screen.getByRole('switch', { name: '把历史邮件标记为已读' })).toHaveAttribute('aria-disabled', 'true')
    expect(screen.getByText(/首次同步已经完成/)).toBeInTheDocument()
    // Nothing changed, so the save row stays inert.
    expect(screen.getByRole('button', { name: '保存' })).toBeDisabled()
  })
})
