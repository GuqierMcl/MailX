import { describe, expect, it } from 'vitest'
import userEvent from '@testing-library/user-event'
import { render, screen, waitFor, within } from '@/test/render'
import { examplePop3Account } from '@/features/accounts/test-fixtures'
import { BackupManager } from './manager'
import { fixture, pendingPreview } from './test-fixtures'

async function setup() {
  const { client, api, policy, account, run } = fixture()
  const second = examplePop3Account()
  const since = '2025-01-02T00:00:00Z'
  const scope = await api.scope(account.id)
  client.listAccounts.mockResolvedValue([account, second])
  api.scope.mockImplementation(async id => id === account.id ? scope : {
    ...scope, accountId: second.id, mailboxSourceId: second.mailboxSourceId, backend: 'pop3', canFetchOriginal: false,
    folders: [{ ...scope.folders[0], id: 'pop-inbox' }],
  })
  api.policy.mockImplementation(async id => id === second.id ? { ...policy, folderIds: [] } :
    { ...policy, state: 'paused', version: 5, since, timeZone: 'UTC', folderIds: ['Sent'] })
  const user = userEvent.setup()
  render(<BackupManager client={client} api={api} />)
  await user.click(await screen.findByRole('button', { name: '全选邮箱' }))
  const ready = await screen.findByRole('button', { name: '核对并备份' })
  await waitFor(() => expect(ready).toBeEnabled())
  const click = async (name: string) => user.click(await screen.findByRole('button', { name }))
  return { account, second, api, user, click, ready, run, since, policy }
}

describe('back up selected mailboxes', () => {
  it('keeps the batch total visible while a mailbox is recalculating', async () => {
    const { api, click, ready } = await setup()
    const total = screen.getByText(/已覆盖 0 份 · 等待 2 份/)
    const previous = await api.preview.mock.results[0].value
    const pending = pendingPreview()
    api.preview.mockReturnValueOnce(pending.promise)
    await click('使用推荐')
    expect(total).toBeVisible()
    expect(total).toHaveAttribute('aria-busy', 'true')
    expect(ready).toBeDisabled()
    pending.resolve({ ...previous, waiting: 4 })
    await waitFor(() => expect(ready).toBeEnabled())
    expect(total).toHaveTextContent('已覆盖 0 份 · 等待 5 份')
    expect(total).toHaveAttribute('aria-busy', 'false')
    expect(api.start).not.toHaveBeenCalled()
  })
  it('keeps the policy date and folder IDs, and retries only the failed job with the same request ID', async () => {
    const { account, second, api, click, run, since } = await setup()
    api.start.mockResolvedValueOnce(run).mockRejectedValueOnce(new Error('network')).mockResolvedValue(run)
    await click('核对并备份')
    expect(api.start).not.toHaveBeenCalled()
    const dialog = within(screen.getByRole('dialog'))
    expect(dialog.getByText('已发送')).toBeVisible()
    expect(dialog.getByText('收件箱')).toBeVisible()
    await click('立即备份')
    await dialog.findByText('提交失败')
    expect(api.start.mock.calls[0][1]).toMatchObject({ accountId: account.id, since, folderIds: ['Sent'] })
    expect(api.start.mock.calls[1][1]).toMatchObject({ accountId: second.id, since: null, folderIds: ['pop-inbox'] })
    await click('仅重试失败项')
    await dialog.findByText('完成')
    expect(api.start).toHaveBeenCalledTimes(3)
    expect(api.start.mock.calls[2]).toEqual(api.start.mock.calls[1])
    expect(api.updatePolicy).not.toHaveBeenCalled()
  })
  it('edits only dates, confirms the paused state and keeps POP3 restricted to its inbox', async () => {
    const { api, user, click, account, second } = await setup()
    await user.click(screen.getByRole('radio', { name: '自动备份' }))
    await user.click(screen.getByRole('radio', { name: '从现在开始' }))
    await click('核对自动备份')
    expect(screen.getByText('更新范围，保持暂停')).toBeVisible()
    expect(api.updatePolicy).not.toHaveBeenCalled()
    await click('确认应用')
    await screen.findByRole('button', { name: '完成' })
    expect(api.updatePolicy).toHaveBeenCalledTimes(2)
    const options = api.updatePolicy.mock.calls.map(([op]) => op)
    expect(options[0]).toMatchObject({ action: 'enable', version: 5, fromNow: true,
      selection: { accountId: account.id, folderIds: ['Sent'], since: null } })
    expect(options[1]).toMatchObject({ action: 'enable', version: 0, fromNow: true,
      selection: { accountId: second.id, folderIds: ['pop-inbox'], since: null } })
    expect(api.start).not.toHaveBeenCalled()
  })
  it('applies only supported roles and lets a mailbox override its folder selection', async () => {
    const { api, user, click, second, since } = await setup()
    expect(screen.getByRole('checkbox', { name: '收件箱' })).toBePartiallyChecked()
    await click('使用推荐')
    expect(screen.getByRole('checkbox', { name: '收件箱' })).toBeChecked()
    await user.click(screen.getByRole('button', { name: /已选 3 .* 3/ }))
    await user.click(screen.getAllByRole('checkbox', { name: '归档' }).at(-1)!)
    await click('核对并备份')
    await click('立即备份')
    await screen.findByRole('button', { name: '完成' })
    expect(api.start.mock.calls[0][1]).toMatchObject({ folderIds: ['INBOX', 'Sent'], since })
    expect(api.start.mock.calls[1][1]).toMatchObject({ accountId: second.id, folderIds: ['pop-inbox'] })
  })
  it('keeps unchanged policies paused and drops a removed mailbox from the selection', async () => {
    const { api, user, click, account, second } = await setup()
    await user.click(screen.getByRole('radio', { name: '自动备份' }))
    await click('核对自动备份')
    expect(screen.getByText('保持暂停')).toBeVisible()
    await click('返回修改')
    await click('已选 2 个邮箱')
    await user.click(await screen.findByRole('checkbox', { name: new RegExp(account.emailAddress) }))
    await click('开启自动备份')
    await waitFor(() => expect(api.updatePolicy).toHaveBeenCalledOnce())
    expect(api.updatePolicy.mock.calls[0][0].selection.accountId).toEqual(second.id)
  })
})
