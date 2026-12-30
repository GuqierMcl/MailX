import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, render, screen, waitFor, within } from '@/test/render'
import { searchFor } from '@/test/search'
import { expandAccount } from '@/test/sidebar'
import { withTitleBar } from '@/test/title-bar'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import type { EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { Workbench } from './workbench'

const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox', selectable: true,
  countsKnown: true, unreadCount: 2, totalCount: 2, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

function email(id: string, date: Date): EmailSummary {
  return {
    id, folderId: inbox.id, accountId: account.id, senderGroup: null, subject: '发票 ' + id,
    from: { name: 'Alice', address: 'alice@example.com' }, to: { addresses: [], total: 0 },
    receivedAt: date.toISOString(), isRead: false, isStarred: false, archived: false, localOnly: false,
    preview: '', matchSnippet: null, previewState: 'ready', bodyState: 'ready', offlineState: 'offlineReady', hasAttachment: false, pendingChanges: false,
  }
}

function setup({ returnOlder = true, historyReachedEnd = false, folders = [inbox] } = {}) {
  const now = new Date(2026, 10, 29, 12)
  vi.useFakeTimers({ now, toFake: ['Date'] })
  const today = email('new', now)
  const earlier = email('old', new Date(2026, 9, 5, 12))
  const client = testClient([account])
  client.listFolders.mockResolvedValue(folders)
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
  const coverage: EmailPage['coverage'] = {
    headersComplete: true, bodiesComplete: false, indexedBodies: 17,
    syncedAfter: '2026-11-01', syncedBefore: null, windowCapped: false, historyReachedEnd,
  }
  client.listEmails.mockImplementation(async (query) => {
    const items = [today, earlier].filter((row) =>
      (!query.receivedAfter || row.receivedAt >= query.receivedAfter)
      && (!query.receivedBefore || row.receivedAt < query.receivedBefore)
      && (returnOlder || !query.receivedBefore || row !== earlier))
    return { items, coverage, nextCursor: null }
  })
  render(withTitleBar(<Workbench client={client} />))
  return client
}

const list = () => screen.findByRole('list', { name: '邮件列表' })
const dateButton = async (name: string) => within(await list()).findByRole('button', { name })
const coverageNotice = /更早的邮件尚未全部同步/

describe('date search in the mail workbench', () => {
  afterEach(() => {
    vi.useRealTimers()
    vi.unstubAllEnvs()
  })

  it('preserves unread and keywords when clicking a date heading and disables it while selecting', async () => {
    const client = setup()
    await userEvent.click(await screen.findByRole('button', { name: '筛选邮件' }))
    await userEvent.click(await screen.findByRole('menuitemcheckbox', { name: '仅看未读' }))
    await searchFor('发票')
    const heading = await dateButton('今天')
    expect(heading.parentElement).toHaveRole('presentation')
    expect(heading).toHaveAttribute('tabindex', '-1')
    const unread = screen.getByRole('button', { name: '筛选：仅看未读' })
    act(() => unread.focus())
    // jsdom places the resize handle at (0, 0). Click inside the list, away from its drag target.
    await userEvent.pointer({ target: heading, keys: '[MouseLeft]', coords: { x: 100, y: 100 } })
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      limit: 100, unread: true, text: '发票', receivedAfter: new Date(2026, 10, 29).toISOString(),
    })))
    expect(await screen.findByText('已在本地索引 17 封邮件的正文中搜索')).toBeInTheDocument()
    expect(unread).toHaveFocus()
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    expect(within(await list()).queryByRole('button', { name: '今天' })).not.toBeInTheDocument()
    expect(within(await list()).getByText('今天')).toBeInTheDocument()
  })

  it('searches individual messages including local archives, and refreshes today on focus', async () => {
    const client = setup()
    await userEvent.click(await dateButton('今天'))
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      limit: 100, archive: 'include', groupSenders: false, text: null,
      receivedAfter: new Date(2026, 10, 29).toISOString(), receivedBefore: new Date(2026, 10, 30).toISOString(),
    })))
    expect(screen.queryByText(/封邮件的正文中搜索/)).not.toBeInTheDocument()
    expect(screen.queryByText(coverageNotice)).not.toBeInTheDocument()
    vi.setSystemTime(new Date(2026, 11, 1, 9))
    act(() => { window.dispatchEvent(new Event('focus')) })
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      limit: 100, receivedAfter: new Date(2026, 11, 1).toISOString(), receivedBefore: new Date(2026, 11, 2).toISOString(),
    })))
  })

  it.each([true, false])('offers folder history actions when an earlier-date search returns matches: %s', async (returnOlder) => {
    const client = setup({ returnOlder })
    await list()
    await expandAccount(account.displayName)
    const tree = within(screen.getByRole('button', { name: account.displayName }).closest('li')!)
    await userEvent.click(tree.getByRole('button', { name: '收件箱' }))
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({ folderId: inbox.id })))
    await userEvent.click(await dateButton('更早'))
    await screen.findByText(coverageNotice)
    expect(screen.getByRole('button', { name: '调整同步范围' })).toBeEnabled()
    if (returnOlder) expect(within(await list()).getAllByRole('listitem')).toHaveLength(1)
    else expect(screen.getByText('没有匹配的邮件')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '加载更早' }))
    expect(client.loadOlderFolder).toHaveBeenCalledWith(inbox.id)
  })

  it('ignores a late history failure from another folder', async () => {
    const other = { ...inbox, id: 'other', role: 'other', name: '项目' } as const
    const client = setup({ folders: [inbox, other] })
    let fail!: () => void
    client.loadOlderFolder.mockReturnValueOnce(new Promise((_, reject) => {
      fail = () => reject(new Error('history unavailable'))
    })).mockResolvedValueOnce([])
    await list()
    await expandAccount(account.displayName)
    const tree = within(screen.getByRole('button', { name: account.displayName }).closest('li')!)
    for (const name of ['收件箱', other.name]) {
      await userEvent.click(tree.getByRole('button', { name }))
      await userEvent.click(await dateButton('更早'))
      await userEvent.click(await screen.findByRole('button', { name: '加载更早' }))
    }
    expect(client.loadOlderFolder).toHaveBeenLastCalledWith(other.id)
    await act(async () => fail())
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '加载更早' })).toBeEnabled()
  })

  it('omits the history prompt once folder history is complete', async () => {
    setup({ returnOlder: false, historyReachedEnd: true })
    await userEvent.click(await dateButton('更早'))
    expect(await screen.findByText('没有匹配的邮件')).toBeInTheDocument()
    expect(screen.queryByText(coverageNotice)).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '调整同步范围' })).not.toBeInTheDocument()
  })

  it('includes the entire local day at the start of sync coverage', async () => {
    vi.stubEnv('TZ', 'Asia/Shanghai')
    const client = setup()
    await list()
    await searchFor('2026-11-01')
    expect(await screen.findByText('没有匹配的邮件')).toBeInTheDocument()
    expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      receivedAfter: '2026-10-31T16:00:00.000Z', limit: 100,
    }))
    expect(screen.queryByText(coverageNotice)).not.toBeInTheDocument()
  })
})
