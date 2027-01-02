import { describe, expect, it } from 'vitest'
import userEvent from '@testing-library/user-event'
import { act, render, screen, waitFor } from '@/test/render'
import { BackupManager } from './manager'
import { fixture, pendingPreview } from './test-fixtures'

async function setup() {
  const { client, api, account } = fixture()
  const base = await api.preview({ accountId: account.id, mailboxSourceId: account.mailboxSourceId,
    binding: null, folderIds: ['INBOX'], since: null, timeZone: null })
  const scope = await api.scope(account.id)
  api.scope.mockResolvedValue({ ...scope, folders: [...scope.folders,
    { id: 'Junk', name: 'Junk', role: 'junk', onDemand: false, selectedByDefault: false }] })
  const preview = { ...base, protectedCopies: 14, waiting: 21, more: true,
    details: [{ folderId: 'INBOX', subject: 'First gap', reason: 'unavailable' }] }
  api.preview.mockResolvedValue(preview)
  const user = userEvent.setup()
  render(<BackupManager client={client} api={api} />)
  const bar = await screen.findByRole('progressbar')
  const start = screen.getByRole('button', { name: '立即备份' })
  await waitFor(() => expect(start).toBeEnabled())
  const toggle = (name: string) => user.click(screen.getByRole('checkbox', { name }))
  return { user, api, preview, bar, start, toggle, scope, client, account }
}

describe('backup range preview', () => {
  it('updates the same progress bar and expanded details, returning gaps to the first page', async () => {
    const { user, api, preview, bar, start, toggle } = await setup()
    const pending = pendingPreview()
    api.preview.mockReturnValueOnce(pending.promise)
    api.coverage.mockResolvedValue({ ...preview, details: [{ ...preview.details[0], subject: 'Later gap' }], more: false })
    const details = screen.getByText('查看范围明细')
    const gaps = screen.getByText('查看当前缺口')
    await user.click(details)
    await user.click(gaps)
    await user.click(screen.getByRole('button', { name: '加载更多' }))
    await screen.findByText('Later gap')
    await toggle('垃圾邮件')
    expect(start).toBeDisabled()
    expect(screen.getByRole('progressbar')).toBe(bar)
    expect(bar).toHaveAttribute('aria-valuemax', '35')
    expect(screen.getByText('Later gap')).toBeVisible()
    pending.resolve({ ...preview, waiting: 22 })
    await waitFor(() => expect(bar).toHaveAttribute('aria-valuemax', '36'))
    expect(screen.getByRole('progressbar')).toBe(bar)
    expect(details.closest('details')).toHaveAttribute('open')
    expect(gaps.closest('details')).toHaveAttribute('open')
    expect(screen.getByText('First gap')).toBeVisible()
    expect(api.coverage).toHaveBeenCalledOnce()
    expect(start).toBeEnabled()
    expect(api.start).not.toHaveBeenCalled()
  })

  it('ignores a late response after another folder change', async () => {
    const { api, preview, bar, start, toggle } = await setup()
    const slow = pendingPreview()
    api.preview.mockReturnValueOnce(slow.promise).mockResolvedValueOnce({ ...preview, waiting: 12 })
    await toggle('垃圾邮件')
    await toggle('归档')
    await waitFor(() => expect(bar).toHaveAttribute('aria-valuemax', '26'))
    await act(async () => { slow.resolve({ ...preview, waiting: 22 }) })
    expect(bar).toHaveAttribute('aria-valuemax', '26')
    expect(start).toBeEnabled()
  })

  it('drops the previous result on a preview failure', async () => {
    const { api, toggle, start } = await setup()
    api.preview.mockRejectedValueOnce(new Error('offline'))
    await toggle('垃圾邮件')
    await screen.findByRole('alert')
    expect(screen.queryByRole('progressbar')).toBeNull()
    expect(start).toBeDisabled()
  })

  it('keeps a replacement mailbox clear of late responses from the previous source', async () => {
    const { api, user, scope, bar, client, account, toggle, preview } = await setup()
    const old = pendingPreview()
    const next = pendingPreview()
    api.preview.mockReturnValueOnce(old.promise).mockReturnValue(next.promise)
    await toggle('垃圾邮件')
    client.listAccounts.mockResolvedValue([{ ...account, mailboxSourceId: 'replacement' }])
    api.scope.mockResolvedValue({ ...scope, mailboxSourceId: 'replacement' })
    await user.click(screen.getByRole('button', { name: '刷新' }))
    await waitFor(() => expect(api.preview).toHaveBeenCalledWith(expect.objectContaining({ mailboxSourceId: 'replacement' })))
    await act(async () => { old.resolve(preview) })
    expect(screen.queryByRole('progressbar')).toBeNull()
    next.resolve({ ...preview, waiting: 1 })
    const current = await screen.findByRole('progressbar')
    expect(current).not.toBe(bar)
    expect(current).toHaveAttribute('aria-valuemax', '15')
  })

  it('does not carry a preview over to a different backup binding', async () => {
    const { api, user, scope, bar, start } = await setup()
    api.scope.mockResolvedValue({ ...scope, binding: { sourceId: 'new', collectionId: 'other', version: 1 } })
    await user.click(screen.getByRole('button', { name: '刷新' }))
    await waitFor(() => expect(bar).not.toBeInTheDocument())
    expect(start).toBeDisabled()
  })
})
