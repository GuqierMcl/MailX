import { fireEvent } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { expect, it } from 'vitest'
import { render, screen, waitFor, within } from '@/test/render'
import type { Account, IdentitySmtpSummary, SenderIdentity } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { exampleAccount, testClient } from './test-fixtures'
import { SenderAddresses } from './sender-addresses'

const account = exampleAccount()
const configured: IdentitySmtpSummary = {
  host: 'relay.example.com', port: 587, tls: 'startTls', username: 'sales', passwordConfigured: true, trust: 'trusted',
}
const alias: SenderIdentity = {
  id: 'id-sales', accountId: account.id, address: 'sales@example.com', senderName: null, replyTo: null, bcc: [],
  signature: { mode: 'followAccount' }, replySignature: { mode: 'auto' }, smtp: configured, sentFolder: null, template: [], isWildcard: false, isPrimary: false,
  isDefault: false, hidden: false,
}
const primary = { ...alias, id: null, isPrimary: true, address: account.emailAddress, smtp: null, isDefault: true }
const target = { accountId: account.id, identityId: alias.id! }
const changeInput = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } })
const click = async (name: string) => userEvent.click(await screen.findByRole('button', { name }))

function setup(rows: SenderIdentity[] = [primary, alias], owner: Account = account) {
  const client = testClient([owner])
  client.listIdentities.mockResolvedValue(rows)
  client.saveIdentity.mockResolvedValue(rows)
  client.saveIdentitySmtp.mockResolvedValue(rows)
  client.removeIdentitySmtp.mockResolvedValue([primary, { ...alias, smtp: null }])
  render(<SenderAddresses account={owner} client={client} />)
  return client
}

it('saves a new address and retries its separate server without adding a second alias', async () => {
  const client = setup([primary])
  client.listFolders.mockResolvedValue([{
    id: 'project', accountId: account.id, parentId: null, role: 'other', name: 'Project', selectable: true,
    countsKnown: false, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
  }])
  client.saveIdentity.mockResolvedValue([primary, { ...alias, smtp: null }])
  client.saveIdentitySmtp.mockRejectedValueOnce(new MailxClientError({ code: 'storageUnavailable', message: '', field: null }))
  await click('添加别名')
  changeInput('邮箱地址', alias.address)
  await userEvent.click(screen.getByRole('combobox', { name: '已发送副本' }))
  await userEvent.click(await screen.findByRole('option', { name: 'Project' }))
  expect(screen.getByText('使用账号的发信服务器')).toBeVisible()
  await click('单独设置')
  changeInput('SMTP 主机', 'out.example.com')
  changeInput('发信密码', 'auth-code')
  await click('保存')
  expect(await screen.findByText('地址已保存，发信服务器设置保存失败。')).toBeVisible()
  expect(client.saveIdentitySmtp).toHaveBeenCalledWith({
    ...target, smtp: { host: 'out.example.com', username: alias.address, tls: 'implicit', port: 465 },
    password: { action: 'replace', value: 'auth-code' },
  })
  expect(screen.getByLabelText('发信密码')).toHaveValue('')
  expect(client.saveIdentity.mock.lastCall?.[0].sentFolder).toBe('project')
  const folder = screen.getByRole('combobox', { name: '已发送副本' })
  folder.focus()
  await userEvent.keyboard('{ArrowDown}')
  await userEvent.click(await screen.findByRole('option', { name: '默认' }))
  changeInput('发信密码', 'corrected-code')
  await click('保存')
  await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
  expect(client.saveIdentity.mock.lastCall?.[0].id).toBe(alias.id)
  expect(client.saveIdentity.mock.lastCall?.[0].sentFolder).toBeNull()
  expect(client.saveIdentitySmtp.mock.lastCall?.[0].password).toEqual({ action: 'replace', value: 'corrected-code' })
})

it.each([false, true])('edits a configured server, replace=%s, dropping a pin on host change', async (replace) => {
  const client = setup([primary, { ...alias, smtp: { ...configured, trustedCertificate: 'ab'.repeat(32) } }])
  expect(await screen.findByText('relay.example.com:587 · 已设置密码')).toBeVisible()
  await click('编辑 sales@example.com')
  expect(screen.queryByLabelText('发信密码')).not.toBeInTheDocument()
  changeInput('SMTP 主机', 'new.example.com')
  if (replace) {
    await userEvent.click(screen.getByRole('switch', { name: '替换发信密码' }))
    changeInput('发信密码', 'replacement')
  }
  await click('保存')
  await waitFor(() => expect(client.saveIdentitySmtp).toHaveBeenCalledWith({
    ...target, smtp: { host: 'new.example.com', port: 587, tls: 'startTls', username: 'sales' },
    password: replace ? { action: 'replace', value: 'replacement' } : { action: 'keep' },
  }))
})

it('asks before removing an existing endpoint and commits the choice on Save', async () => {
  const client = setup()
  await click('编辑 sales@example.com')
  await click('移除单独服务器')
  await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '取消' }))
  expect(screen.getByLabelText('SMTP 主机')).toBeVisible()
  await click('移除单独服务器')
  await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '移除单独服务器' }))
  expect(screen.getByText('使用账号的发信服务器')).toBeVisible()
  expect(client.removeIdentitySmtp).not.toHaveBeenCalled()
  await click('保存')
  await waitFor(() => expect(client.removeIdentitySmtp).toHaveBeenCalledWith(target))
})

it('verifies the saved endpoint and requires explicit certificate trust', async () => {
  const client = setup()
  const sha256 = 'ab'.repeat(32)
  client.verifyIdentitySmtp.mockResolvedValueOnce({
    status: 'failed', stage: 'tls', code: 'certificate', certificate: {
      problem: 'revoked', subject: 'CN=relay', issuer: 'CN=test', names: [], notBefore: '', notAfter: '', selfSigned: false, sha256,
    },
  }).mockResolvedValueOnce({ status: 'verified', stage: 'complete', code: null })
  await click('验证登录')
  expect(client.verifyIdentitySmtp).toHaveBeenCalledWith(target, expect.any(AbortSignal))
  await click('查看证书')
  const prompt = within(await screen.findByRole('alertdialog'))
  const trust = prompt.getByRole('button', { name: '信任此证书' })
  expect(trust).toBeDisabled()
  await userEvent.click(prompt.getByRole('checkbox'))
  await userEvent.click(trust)
  expect(client.saveIdentitySmtp).toHaveBeenCalledWith({
    ...target, smtp: { host: configured.host, port: 587, tls: 'startTls', username: 'sales', trustedCertificate: sha256 }, password: { action: 'keep' },
  })
  await click('验证登录')
  expect(await screen.findByText('已通过')).toBeVisible()
})

it.each(['host', 'port'] as const)('requires fresh plaintext approval when the saved %s changes', async (field) => {
  const smtp = { ...configured, tls: 'none' as const }
  const client = setup([primary, { ...alias, smtp }])
  await click('编辑 sales@example.com')
  const next = field === 'host' ? { host: 'new.example.com' } : { port: 2525 }
  changeInput(field === 'host' ? 'SMTP 主机' : 'SMTP 端口', String(next.host ?? next.port))
  await click('保存')
  const confirm = within(await screen.findByRole('alertdialog'))
  expect(confirm.getByText(`${next.host ?? smtp.host}:${next.port ?? smtp.port}`)).toBeVisible()
  await userEvent.click(confirm.getByRole('button', { name: '取消' }))
  expect(client.saveIdentitySmtp).not.toHaveBeenCalled()
  await click('保存')
  await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '不加密' }))
  await click('保存')
  await waitFor(() => expect(client.saveIdentitySmtp).toHaveBeenCalledWith({
    ...target, password: { action: 'keep' },
    smtp: { host: smtp.host, port: smtp.port, tls: 'none', username: smtp.username, ...next },
  }))
})

it('only enables plaintext after confirmation', async () => {
  setup()
  await click('编辑 sales@example.com')
  const security = screen.getByRole('combobox', { name: /SMTP.*安全/ })
  await userEvent.click(security)
  await userEvent.click(await screen.findByRole('option', { name: '不加密' }))
  await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '取消' }))
  expect(security).toHaveTextContent('STARTTLS')
  await userEvent.click(security)
  await userEvent.click(await screen.findByRole('option', { name: '不加密' }))
  await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '不加密' }))
  expect(await screen.findByText('未加密：密码和邮件以明文传输。')).toBeVisible()
})

it.each(['primary', 'ews'])('hides separate SMTP settings for %s', async (kind) => {
  const ews: Account = { ...account, backend: 'ews', ews: { url: 'https://exchange.test/', username: 'work' } }
  setup([primary, { ...alias, smtp: null }], kind === 'ews' ? ews : account)
  await click(kind === 'ews' ? '编辑 sales@example.com' : '编辑 work@example.com')
  expect(screen.queryByText('使用账号的发信服务器')).not.toBeInTheDocument()
  expect(screen.queryByRole('button', { name: '单独设置' })).not.toBeInTheDocument()
  expect(screen.queryByRole('button', { name: '验证登录' })).not.toBeInTheDocument()
})
