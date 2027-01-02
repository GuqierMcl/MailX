import { afterEach, describe, expect, it, vi } from 'vitest'
import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import { useQueryClient } from '@tanstack/react-query'
import userEvent from '@testing-library/user-event'
import { toast } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { ConnectionDialog } from '@/features/accounts/connection-dialog'
import { RemoveAccountDialog } from '@/features/accounts/remove-account-dialog'
import type { Folder, MoveBatch, MoveItem } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { batchKey, latestBatches, readBatches, useMoveHistory } from './move-history'
import { MoveRecoveryDialog } from './move-recovery-dialog'

const account = exampleAccount()
const batch: MoveBatch = {
  batchId: 'batch', version: '9007199254740993', updatedAt: '2026-12-01T00:00:00Z', total: 1,
  unresolved: 1, executing: 0, pending: 0, confirmed: 0, returned: 0, cancelled: 0, unconfirmed: 0, needsNotice: false,
}
const original = { batch: batchKey(account.id, batch), emailId: 'source' }
const folder: Folder = {
  id: 'local-1', accountId: 'local', parentId: null, name: '资料', role: 'other', origin: 'local',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
}
const item: MoveItem = {
  emailId: 'source', state: 'unresolved', subject: '原始记录', reason: 'source_marked', hasBody: true,
  complete: true, pinned: true, actionIds: ['task-a'], hasDraft: true, flags: [{ operation: '94391', wanted: true, flag: 'flagged' }],
}
const confirmation = new MailxClientError({ code: 'authoritativeDestroyConfirmationRequired', field: null, message: '', affectedCount: 1 })

function setup(overrides: Partial<MoveItem> = {}) {
  const client = testClient([account])
  client.moveBatches.mockResolvedValue({ batches: [batch], next: null })
  client.moveDetails.mockResolvedValue({ items: [{ ...item, ...overrides }], next: null })
  return client
}

const click = async (name: string) => userEvent.click(await screen.findByRole('button', { name }))
afterEach(() => vi.restoreAllMocks())

describe('move recovery', () => {
  it('merges reordered pages and compares versions without losing precision', async () => {
    const client = setup()
    const older = { ...batch, version: '9007199254740992' }
    const next = { batchId: batch.batchId, updatedAt: batch.updatedAt }
    client.moveBatches.mockResolvedValueOnce({ batches: [older], next })
    expect(await readBatches(client, account.id)).toEqual([batch])
    expect(client.moveBatches).toHaveBeenLastCalledWith({ accountId: account.id, before: next })
    expect(latestBatches([batch], [older, older])).toEqual([batch])
    expect(latestBatches([batch], [])).toEqual([])
  })

  it('claims once across two caches and recovers a missed update by reading on resync', async () => {
    const client = setup()
    client.moveBatches.mockResolvedValue({ batches: [{ ...batch, needsNotice: true }], next: null })
    client.claimMoveNotice.mockResolvedValueOnce(true)
    const notice = vi.spyOn(toast, 'error')
    function Session() {
      const cache = useQueryClient()
      const entries = useMoveHistory(client, [account])
      return <button onClick={() => void cache.invalidateQueries()}>{entries[0]?.batches[0]?.version}</button>
    }
    render(<Session />)
    render(<Session />)
    await waitFor(() => expect(client.claimMoveNotice).toHaveBeenCalledTimes(2))
    expect(notice).toHaveBeenCalledOnce()
    client.moveBatches.mockResolvedValue({ batches: [{ ...batch, version: '9007199254740995' }], next: null })
    for (const button of screen.getAllByRole('button')) await userEvent.click(button)
    await waitFor(() => expect(screen.getAllByText('9007199254740995')).toHaveLength(2))
    expect(client.claimMoveNotice).toHaveBeenCalledTimes(2)
  })

  it('selects a different move batch with the keyboard and retains its full label', async () => {
    const client = setup()
    const next = { ...batch, batchId: 'batch-2', total: 123456789 }
    client.moveBatches.mockResolvedValue({ batches: [batch, next], next: null })
    render(<MoveRecoveryDialog client={client} account={account} folders={[folder]} onClose={vi.fn()} />)
    const trigger = await screen.findByRole('combobox', { name: '移动批次' })
    trigger.focus()
    await userEvent.keyboard('{Enter}')
    expect(await screen.findByRole('option', { name: /123456789/ })).toBeInTheDocument()
    await userEvent.keyboard('{End}{Enter}')
    await waitFor(() => expect(trigger).toHaveTextContent('123456789'))
    expect(client.moveDetails).toHaveBeenCalledWith({ batch: batchKey(account.id, next), after: null })
  })

  it('reads a partial body only through the batch and releases the document on close', async () => {
    const client = setup({ complete: false })
    render(<MoveRecoveryDialog client={client} account={account} folders={[folder]} onClose={vi.fn()} />)
    await click('查看本地内容')
    expect(screen.queryByText('另存到本机')).toBeNull()
    expect(client.prepareBody).toHaveBeenCalledWith('source', false, undefined, original.batch)
    await click('收起正文')
    expect(client.releaseBody).toHaveBeenCalledWith('source', 'test-document')
    client.moveDetails.mockResolvedValue({ items: [{ ...item, hasBody: false, complete: false }], next: null })
    await click('刷新记录')
    expect(await screen.findByText('仅有信头')).toBeInTheDocument()
  })

  it('keeps a lost save receipt across reopening without offering deletion', async () => {
    const client = setup()
    client.saveMoveOriginal.mockRejectedValueOnce(new Error('lost response')).mockResolvedValueOnce('copy')
    const dialog = <MoveRecoveryDialog client={client} account={account} folders={[folder]} onClose={vi.fn()} />
    const first = render(dialog)
    await click('另存到本机')
    expect(screen.queryByRole('checkbox')).toBeNull()
    expect(screen.getByText(/选择本地文件夹保存独立副本/)).toBeInTheDocument()
    await click('资料')
    await waitFor(() => expect(client.saveMoveOriginal).toHaveBeenCalledOnce())
    first.unmount()
    render(dialog)
    await click('另存到本机')
    await click('资料')
    await waitFor(() => expect(client.saveMoveOriginal).toHaveBeenCalledTimes(2))
    const [request] = client.saveMoveOriginal.mock.calls[0]!
    expect(request).toMatchObject({ original, targetFolderId: folder.id, requestId: expect.any(String) })
    expect(client.saveMoveOriginal).toHaveBeenLastCalledWith(request)
    expect(client.saveEmailsToLocal).not.toHaveBeenCalled()
  })

  it('requires confirmation for one specific operation or pin and scopes a manual check', async () => {
    const client = setup()
    render(<MoveRecoveryDialog client={client} account={account} folders={[]} onClose={vi.fn()} />)
    await click('重新核验')
    expect(client.recheckMove).toHaveBeenCalledWith(original)
    await click('放弃此更改')
    expect(client.discardMoveFlag).not.toHaveBeenCalled()
    await userEvent.click(within(screen.getByRole('alert')).getByRole('button', { name: '放弃此更改' }))
    expect(client.discardMoveFlag).toHaveBeenCalledWith({ original, flag: 'flagged', operation: '94391' })
    await click('解除关联')
    expect(client.setActionItemStatus).not.toHaveBeenCalled()
    await userEvent.click(within(screen.getByRole('alert')).getByRole('button', { name: '解除关联' }))
    expect(client.setActionItemStatus).toHaveBeenCalledWith('source', 'task-a', 'pending', original.batch)
    await click('清除固定内容')
    expect(client.clearMovePin).not.toHaveBeenCalled()
    await userEvent.click(within(screen.getByRole('alert')).getByRole('button', { name: '清除固定内容' }))
    expect(client.clearMovePin).toHaveBeenCalledWith(original)
  })

  it('refreshes the removal warning after the core requires confirmation', async () => {
    const client = setup()
    client.removeAccount.mockRejectedValueOnce(confirmation)
    render(<RemoveAccountDialog account={account} client={client} onBusyChange={vi.fn()} onClose={vi.fn()} onRemoved={vi.fn()} onReload={vi.fn()} />)
    await screen.findByText(/1 封有完整本地内容/)
    client.moveDetails.mockResolvedValue({ items: [{ ...item, complete: false }], next: null })
    await click('移除账号')
    await screen.findByText(/0 封有完整本地内容/)
    expect(client.removeAccount).toHaveBeenCalledOnce()
    await click('删除这些邮件并移除账号')
    expect(client.removeAccount).toHaveBeenLastCalledWith({ accountId: account.id, expectedRevision: 3, confirmAuthoritativeDestroy: true })
  })

  it('cancels a change of mail source and reuses only the freshly confirmed connection request', async () => {
    const client = setup()
    const saved = vi.fn()
    client.updateConnection.mockRejectedValueOnce(confirmation).mockRejectedValueOnce(confirmation)
    render(<ConnectionDialog accountId={account.id} client={client} onClose={vi.fn()} onSaved={saved} />)
    fireEvent.change(await screen.findByLabelText('IMAP 主机'), { target: { value: 'imap.moved.example' } })
    await click('保存并重新连接')
    await screen.findByText(/1 封有完整本地内容/)
    await click('继续编辑')
    expect(saved).not.toHaveBeenCalled()
    expect(client.updateConnection).toHaveBeenCalledOnce()
    await click('保存并重新连接')
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '保存并重新连接' }))
    await waitFor(() => expect(saved).toHaveBeenCalledOnce())
    expect(client.updateConnection).toHaveBeenLastCalledWith({ ...client.updateConnection.mock.calls[1]![0], confirmAuthoritativeDestroy: true })
  })
})
