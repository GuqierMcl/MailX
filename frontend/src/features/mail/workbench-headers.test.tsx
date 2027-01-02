import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { QueryClientProvider } from '@tanstack/react-query'
import { describe, expect, it, vi } from 'vitest'
import type { AccountSyncState, DraftSummary, EmailDetail, EmailPage, EmailSummary, FlagWriteBack, Folder, MailProfile, OutboxItem } from '@/generated/accounts'
import { exampleAccount, exampleEwsAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { DEFAULT_LAYOUT } from '@/features/shell/layout-defaults'
import { DEFAULT_APPEARANCE } from '@/lib/appearance'
import * as hostEnv from '@/lib/host/env'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { MailxClientError } from '@/lib/mailx-client'
import { Toaster, toast } from '@/components/ui/toast'
import { createQueryClient, composeKeys, identityKeys, mailKeys } from '@/lib/query-client'
import { searchFor } from '@/test/search'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'
import { expandAccount } from '@/test/sidebar'

const DEFAULT_SETTINGS = { profiles: { profiles: [], activeProfileId: null, shortcutSlots: [] }, network: { route: { kind: 'system' as const } }, mail: DEFAULT_MAIL_SETTINGS, appearance: DEFAULT_APPEARANCE, security: { remoteImages: 'ask' as const, senderAvatars: false }, layout: DEFAULT_LAYOUT, notifications: DEFAULT_NOTIFICATIONS, badge: DEFAULT_BADGE, now: DEFAULT_NOW, compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window' as const }, mcp: { enabled: false, allowTrash: false, readHtml: false, maxConnections: 32, excludedAccounts: [] }, assistant: { enabled: true, model: null, consented: null, excludedAccounts: [], organize: 'direct' as const, aiDrafts: 'direct' as const, send: 'confirm' as const, instructions: '', saveHistory: true, readHtml: false, summary: { auto: false, senders: [], style: 'brief' as const, language: { mode: 'interface' as const }, collapsed: false }, actionItems: { autoExtract: false, promptDismissed: false } }, translation: { provider: null, microsoftRegion: '', route: { kind: 'direct' as const }, targetLanguage: 'auto', suggest: true, neverSuggest: [], alwaysTranslate: [], includeQuotes: false, comparisonLayout: 'inline' as const, comparisonStyle: 'quote' as const, consentedProvider: null, consentedAi: null } }
const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: `邮件 ${id}`,
    from: { name: '发件人', address: 'sender@example.com' }, preview: '',
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: false, isStarred: false,
    hasAttachment: false, bodyState: 'missing', previewState: 'missing', offlineState: 'headersOnly', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

function detail(summary: EmailSummary): EmailDetail {
  return { summary, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }
}

async function selectUnreadFilter(user: Pick<typeof userEvent, 'click'> = userEvent) {
  if (screen.queryByRole('button', { name: '筛选：仅看未读' })) return
  await user.click(await screen.findByRole('button', { name: '筛选邮件' }))
  await user.click(await screen.findByRole('menuitemcheckbox', { name: '仅看未读' }))
}

async function clearListFilter(user: Pick<typeof userEvent, 'click'> = userEvent) {
  await user.click(screen.getByRole('button', { name: '清除筛选' }))
}

function page(items: EmailSummary[] = [], nextCursor: string | null = null, headersComplete = true): EmailPage {
  return {
    items, nextCursor,
    coverage: { headersComplete, bodiesComplete: false, indexedBodies: 0, syncedAfter: '2026-09-18', syncedBefore: null, windowCapped: false, historyReachedEnd: false },
  }
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((complete, fail) => {
    resolve = complete
    reject = fail
  })
  return { promise, resolve, reject }
}

function setup(items: EmailSummary[] = []) {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox, { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent')] })])
  client.listEmails.mockResolvedValue(page(items))
  client.getEmail.mockImplementation(async (id) => detail(items.find((item) => item.id === id)!))
  let listener: (state: AccountSyncState) => void = () => undefined
  client.onSyncState.mockImplementation((next) => {
    listener = next
    return () => undefined
  })
  let revision = 1
  const emit = (state: AccountSyncState) => act(() => listener(state))
  const idle = () => emit(exampleSyncState({ sequence: ++revision, folders: [exampleFolderSyncState('inbox', { dataRevision: revision }), exampleFolderSyncState('sent')] }))
  return { client, idle, emit }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
/** Like `rows`, but an empty list (which renders an empty state instead of a list) counts as no rows. */
const listedRows = () => screen.queryAllByRole('listitem').filter((row) => row.closest('[aria-label="邮件列表"]'))

describe('synced inbox headers', () => {
  it('discards the server menu and scroll on fallback to a cached local archive', async () => {
    const { client, emit } = setup()
    client.listAccounts.mockResolvedValue([exampleEwsAccount(account)])
    const archive = { ...inbox, id: 'server', role: 'archive' as const, name: 'Stored' }
    client.listFolders.mockResolvedValue([inbox, archive])
    const local = email('local', { archived: true })
    const remote = email('remote', { folderId: archive.id })
    client.listEmails.mockImplementation(async (query) => query.folderRole === 'archive'
      ? page([remote]) : query.archive === 'only' ? page([local]) : page())
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '归档' }))
    await screen.findByText(local.subject)
    await userEvent.click(screen.getByRole('tab', { name: '服务器' }))
    await screen.findByText(remote.subject)

    // Let a sender lookup outlive the archive where it started.
    const lookup = deferred<Awaited<ReturnType<typeof client.inspectContactAggregation>>>()
    const preview = await client.inspectContactAggregation.getMockImplementation()!(remote.from.address, remote.from.name)
    client.inspectContactAggregation.mockReturnValueOnce(lookup.promise)
    fireEvent.contextMenu(rows()[0])
    await userEvent.click(await screen.findByRole('menuitem', { name: '查看此联系人的邮件' }))
    expect(client.inspectContactAggregation).toHaveBeenCalledTimes(1)
    await waitFor(() => expect(screen.queryByRole('menu', { name: '邮件菜单' })).not.toBeInTheDocument())
    const viewport = () => screen.getByRole('list', { name: '邮件列表' }).closest('[data-slot="scroll-area-viewport"]')!
    viewport().scrollTop = 80
    fireEvent.contextMenu(rows()[0])
    const menu = await screen.findByRole('menu', { name: '邮件菜单' })
    expect(within(menu).getByRole('menuitem', { name: '删除' })).toBeInTheDocument()
    client.listFolders.mockResolvedValue([inbox, { ...archive, role: 'other' }])
    emit(exampleSyncState({ sequence: 2, folderRevision: 1 }))
    await screen.findByText(local.subject)
    expect(menu).not.toBeInTheDocument()
    expect(viewport().scrollTop).toBe(0)
    await act(async () => lookup.resolve(preview))
    expect(screen.queryByText(remote.subject)).not.toBeInTheDocument()
    expect(client.listEmails.mock.calls.some(([query]) => query.fromAddress)).toBe(false)
    expect(client.setFlag).not.toHaveBeenCalled()
    expect(client.deleteEmails).not.toHaveBeenCalled()
  })

  it('drops late server pages and selection on archive fallback, even when the folder returns', async () => {
    const { client, emit } = setup()
    client.listAccounts.mockResolvedValue([exampleEwsAccount(account)])
    const archive = { ...inbox, id: 'server', role: 'archive' as const, name: 'Stored' }
    client.listFolders.mockResolvedValue([inbox, archive])
    const later = deferred<EmailPage>()
    const remote = email('remote', { folderId: archive.id })
    const local = email('local', { archived: true })
    client.listEmails.mockImplementation(async (query) => {
      if (query.folderRole === 'archive') return query.cursor ? later.promise : page([remote], 'next')
      return query.archive === 'only' ? page([local]) : page()
    })
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '归档' }))
    await screen.findByText(local.subject)
    await userEvent.click(screen.getByRole('tab', { name: '服务器' }))
    await screen.findByText(remote.subject)
    expect(screen.queryByText(local.subject)).not.toBeInTheDocument()
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ accountIds: [account.id], cursor: 'next', folderRole: 'archive' })))
    await userEvent.click(screen.getByRole('tab', { name: '本机' }))
    await act(async () => later.resolve(page([email('late', { folderId: archive.id })])))
    expect(rows()).toHaveLength(1)
    expect(rows()[0]).toHaveTextContent(local.subject)

    await userEvent.click(screen.getByRole('tab', { name: '服务器' }))
    await screen.findByText(remote.subject)
    client.listFolders.mockRejectedValueOnce(new Error('offline'))
    await act(async () => { await cache.invalidateQueries({ queryKey: mailKeys.tree() }) })
    expect(screen.getByRole('tab', { name: '服务器' })).toHaveAttribute('aria-selected', 'true')
    await act(async () => { await cache.invalidateQueries({ queryKey: mailKeys.tree() }) })
    await screen.findByText(remote.subject)
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(rows()[0])
    const toolbar = within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))
    expect(toolbar.getByRole('button', { name: '移回收件箱' })).toBeEnabled()
    await userEvent.click(toolbar.getByRole('button', { name: '全选' }))
    expect(client.selectEmails).toHaveBeenCalledWith(expect.objectContaining({ accountIds: [account.id], folderRole: 'archive', archive: null }))
    client.listFolders.mockResolvedValue([inbox, { ...archive, role: 'other' }])
    emit(exampleSyncState({ sequence: 2, folderRevision: 1 }))
    await screen.findByText(local.subject)
    expect(screen.queryByRole('toolbar', { name: '所选邮件的操作' })).not.toBeInTheDocument()
    expect(screen.queryByRole('tab', { name: '服务器' })).not.toBeInTheDocument()
    client.listFolders.mockResolvedValue([inbox, archive])
    emit(exampleSyncState({ sequence: 3, folderRevision: 2 }))
    expect(await screen.findByRole('tab', { name: '本机' })).toHaveAttribute('aria-selected', 'true')
    expect(client.archiveEmails).not.toHaveBeenCalled()
    expect(client.unarchiveEmails).not.toHaveBeenCalled()
    expect(client.moveEmails).not.toHaveBeenCalled()
  })

  it('allows single-message unarchive in Server Archive view and enables Unarchive selection in a directly opened remote Archive folder', async () => {
    const archive = { ...inbox, id: 'server', role: 'archive' as const, name: 'Stored', serverArchiveTarget: true }
    const remote = email('remote', { folderId: archive.id })
    const local = email('local', { archived: true })
    const { client } = setup([remote, local])
    client.listAccounts.mockResolvedValue([exampleEwsAccount(account)])
    client.listFolders.mockResolvedValue([inbox, archive])
    client.listEmails.mockImplementation(async (query) => {
      if (query.serverArchive || query.folderRole === 'archive' || query.folderId === archive.id) {
        return page([remote])
      }
      return query.archive === 'only' ? page([local]) : page()
    })
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '归档' }))
    await userEvent.click(await screen.findByRole('tab', { name: '服务器' }))
    await screen.findByText(remote.subject)
    await userEvent.click(rows()[0])
    await userEvent.keyboard('e')
    await waitFor(() => expect(client.unarchiveEmails).toHaveBeenCalledWith([remote.id]))
    expect(client.archiveEmails).not.toHaveBeenCalled()

    // Open the remote Archive folder directly and verify multi-select toolbar enables Unarchive.
    await expandAccount(account.displayName)
    const tree = within(screen.getByRole('button', { name: account.displayName }).closest('li')!)
    await userEvent.click(tree.getByRole('button', { name: '归档' }))
    await screen.findByText(remote.subject)
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(rows()[0])
    const toolbar = within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))
    expect(toolbar.getByRole('button', { name: '移回收件箱' })).toBeEnabled()
  })

  it('invalidates cached identity suggestions after Sent data and role changes with settings closed', async () => {
    const cache = createQueryClient()
    const { client, emit } = setup([email('first')])
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    const key = identityKeys.suggestions()
    cache.setQueryData(key, [])
    emit(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent', { dataRevision: 1 })] }))
    await waitFor(() => expect(cache.getQueryState(key)?.isInvalidated).toBe(true))
    cache.setQueryData(key, [])
    client.listFolders.mockResolvedValue([inbox, { ...inbox, id: 'sent', name: 'Sent', role: 'other' }])
    emit(exampleSyncState({ sequence: 3, folderRevision: 1, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent', { dataRevision: 1 })] }))
    await waitFor(() => expect(cache.getQueryState(key)?.isInvalidated).toBe(true))
    expect(client.listIdentitySuggestions).not.toHaveBeenCalled()
  })

  it('refreshes receivedAs in the open reader and stales inactive details when identities change', async () => {
    const cache = createQueryClient()
    const item = email('first', { isRead: true, bodyState: 'ready' })
    const { client } = setup([item])
    const loaded: EmailDetail = { ...detail(item), body: { text: 'Read this', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }
    client.getEmail.mockResolvedValue(loaded)
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await screen.findByText('Read this')
    const inactive = [...mailKeys.email('another'), 'other-source']
    cache.setQueryData(inactive, loaded)
    client.getEmail.mockResolvedValue({ ...loaded, receivedAs: 'desk@example.net' })
    act(() => client.onIdentitiesChanged.mock.calls[0][0]([]))
    expect(await screen.findByText('发给 desk@example.net')).toBeInTheDocument()
    expect(cache.getQueryState(inactive)?.isInvalidated).toBe(true)
  })

  it('uses the saved owning provider for policy help and waits for an explicit body retry', async () => {
    const item = email('policy', { bodyState: 'failed', from: { name: null, address: 'sender@163.com' } })
    const { client } = setup([item])
    client.listAccounts.mockResolvedValue([exampleAccount({ providerId: 'netease126', emailAddress: 'synthetic@126.com' })])
    client.getEmail.mockResolvedValue({ ...detail(item), bodyFailure: 'providerPolicy' })
    client.fetchBody.mockResolvedValue({ ...detail({ ...item, bodyState: 'ready' }), body: { text: 'after explicit retry', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    expect(await screen.findByText(/阻止了正文下载/)).toBeInTheDocument()
    expect(client.fetchBody).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '查看官方帮助' }))
    expect(client.openProviderHelp).toHaveBeenCalledWith('netease126')
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(await screen.findByText('after explicit retry')).toBeInTheDocument()
    expect(client.fetchBody).toHaveBeenCalledExactlyOnceWith(item.id)
  })

  it('requests 100 headers, auto-loads the cursor page near the end and hides load more', async () => {
    const items = Array.from({ length: 103 }, (_, index) => email(String(index)))
    const { client } = setup(items)
    client.listEmails.mockImplementation(async (query) => query.cursor ? page(items.slice(100)) : page(items.slice(0, 100), 'page-two'))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({ limit: 100, cursor: null, folderRole: 'inbox' }))
    // The rows fill the viewport, so the list asks for the next page without a click.
    await waitFor(() => expect(rows()).toHaveLength(103))
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ limit: 100, cursor: 'page-two', folderRole: 'inbox' }))
    expect(new Set(rows().map((row) => row.textContent)).size).toBe(103)
    expect(screen.queryByRole('button', { name: '加载更多' })).not.toBeInTheDocument()
  })

  it('retains both loaded pages and the selection when a body completes and refreshes previews', async () => {
    const first = email('first')
    const last = email('last')
    const { client } = setup([first, last])
    let ready = false
    client.listEmails.mockImplementation(async (query) => query.cursor
      ? page([{ ...last, preview: ready ? 'new preview' : '', bodyState: ready ? 'ready' : 'missing' }])
      : page([first], 'second-page'))
    const pending = deferred<EmailDetail>()
    client.fetchBody.mockReturnValue(pending.promise)
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(rows()).toHaveLength(2))
    await userEvent.click(rows()[1])
    await screen.findByRole('status', { name: '正在加载正文' })
    ready = true
    await act(async () => pending.resolve({ ...detail({ ...last, preview: 'new preview', bodyState: 'ready' }),
      body: { text: 'downloaded body', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } }))
    expect(await screen.findByText('downloaded body')).toBeInTheDocument()
    await waitFor(() => expect(rows()[1]).toHaveTextContent('new preview'))
    expect(rows()).toHaveLength(2)
    expect(rows()[1]).toHaveAttribute('aria-current', 'true')
    expect(client.fetchBody).toHaveBeenCalledTimes(1)
    expect(client.listEmails.mock.calls.slice(-2).map(([query]) => query.cursor)).toEqual([null, 'second-page'])
  })

  it('reloads folders once for a burst of folder changes, and not at all when revisions stay put', async () => {
    const { client, emit } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(1))

    // A round that changed nothing repeats the same revisions.
    emit(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent')] }))
    await new Promise((resolve) => setTimeout(resolve, 400))
    expect(client.listFolders).toHaveBeenCalledTimes(1)

    for (const [sequence, revision] of [[3, 2], [4, 3], [5, 4]]) {
      emit(exampleSyncState({ sequence, folders: [exampleFolderSyncState('inbox', { dataRevision: revision }), exampleFolderSyncState('sent', { dataRevision: revision })] }))
    }
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(2), { timeout: 3000 })
    await new Promise((resolve) => setTimeout(resolve, 400))
    expect(client.listFolders).toHaveBeenCalledTimes(2)
  })

  it('refetches a cached list that changed while another mailbox was shown', async () => {
    const { client, idle } = setup([email('before')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByText('邮件 before')
    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    await screen.findByRole('heading', { name: '已发送' })

    // New inbox mail arrives while Sent is on screen.
    client.listEmails.mockResolvedValue(page([email('after'), email('before')]))
    idle()
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    expect(await screen.findByText('邮件 after')).toBeInTheDocument()
  })

  it('serves an unchanged mailbox from cache when switching back', async () => {
    const { client } = setup([email('cached')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByText('邮件 cached')
    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    await screen.findByRole('heading', { name: '已发送' })
    const calls = client.listEmails.mock.calls.length
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    expect(screen.getByText('邮件 cached')).toBeInTheDocument()
    expect(client.listEmails).toHaveBeenCalledTimes(calls)
  })

  it('refreshes the first page and folders on idle without clearing the selected header or flashing skeletons', async () => {
    const selected = email('selected')
    const { client, idle } = setup([selected])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: selected.subject })
    // Opening an unread message marks it read and refreshes folder counts.
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(2))
    const refreshed = deferred<EmailPage>()
    client.listEmails.mockReturnValueOnce(refreshed.promise)
    idle()
    expect(rows()[0]).toHaveAttribute('aria-current', 'true')
    expect(screen.getByRole('heading', { name: selected.subject })).toBeInTheDocument()
    expect(screen.queryByRole('status', { name: '正在加载邮件' })).not.toBeInTheDocument()
    await act(async () => refreshed.resolve(page([email('new'), { ...selected, isRead: true }])))
    // Query results reach components on the next notification tick.
    await waitFor(() => expect(rows()[1]).toHaveAttribute('aria-current', 'true'))
    expect(within(rows()[1]).queryByLabelText('未读')).not.toBeInTheDocument()
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ cursor: null, limit: 100 }))
    // Folder reloads are coalesced, so they land shortly after the event.
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(3), { timeout: 3000 })
    // The open message is read again with them. The core has no trace of the failed
    // download, but the reader keeps the error instead of a placeholder that never ends.
    await waitFor(() => expect(client.getEmail).toHaveBeenCalledTimes(2))
    expect(await screen.findByText('正文暂时无法加载。')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '重试' })).toBeInTheDocument()
    expect(client.fetchBody).toHaveBeenCalledTimes(1)
  })

  it('keeps the opened message when a refreshed list no longer contains it, and only drops the highlight', async () => {
    const opened = email('removed')
    const { client, idle } = setup([opened])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: opened.subject })
    client.listEmails.mockResolvedValue(page([email('remaining')]))
    idle()
    await waitFor(() => expect(rows()[0]).toHaveTextContent('邮件 remaining'))
    // The list moved on; the reader did not.
    expect(rows()[0]).not.toHaveAttribute('aria-current')
    expect(screen.getByRole('heading', { name: opened.subject })).toBeInTheDocument()
    expect(screen.queryByText('未选择邮件')).not.toBeInTheDocument()
  })

  it('ignores a pagination response that arrives after a sync refresh', async () => {
    const { client, idle } = setup([email('initial')])
    const pendingPage = deferred<EmailPage>()
    let refreshed = false
    client.listEmails.mockImplementation((query) => query.cursor
      ? pendingPage.promise
      : Promise.resolve(refreshed ? page([email('fresh')]) : page([email('initial')], 'old-cursor')))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    // The near-end list requests the old cursor page by itself and leaves it pending.
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({ cursor: 'old-cursor' })))
    refreshed = true
    idle()
    await waitFor(() => expect(rows()[0]).toHaveTextContent('邮件 fresh'))
    await act(async () => pendingPage.resolve(page([email('stale')], 'stale-cursor')))
    expect(rows()).toHaveLength(1)
    expect(screen.queryByText('邮件 stale')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '加载更多' })).not.toBeInTheDocument()
  })

  it('ignores an older query response after changing to unread', async () => {
    const { client } = setup()
    const pendingAll = deferred<EmailPage>()
    client.listEmails.mockImplementation((query) => query.unread ? Promise.resolve(page([email('unread')])) : pendingAll.promise)
    render(withTitleBar(<Workbench client={client} />))
    await selectUnreadFilter()
    await screen.findByRole('list', { name: '邮件列表' })
    await act(async () => pendingAll.resolve(page([email('old', { isRead: true })])))
    expect(rows()).toHaveLength(1)
    expect(rows()[0]).toHaveTextContent('邮件 unread')
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true, cursor: null, limit: 100 }))
  })

  it('retries the same All Unread page and refreshes it when a custom folder changes', async () => {
    const { client, emit } = setup()
    const custom = { ...inbox, id: 'rules', name: 'Rules', role: 'other' as const }
    client.listFolders.mockResolvedValue([inbox, custom])
    let failing = true
    client.listEmails.mockImplementation(async (query) => {
      if (!query.unread) return page([email('first')])
      if (!query.cursor) return page([email('first')], 'more')
      if (failing) throw new Error('offline')
      return page([email('first'), email('second', { folderId: custom.id })])
    })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '未读' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('操作未完成，请重试。')
    expect(rows()).toHaveLength(1)
    failing = false
    await userEvent.click(screen.getByRole('button', { name: '加载更多' }))
    await waitFor(() => expect(rows()).toHaveLength(2))
    client.listEmails.mockClear()
    emit(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('rules', { dataRevision: 1 })] }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ cursor: 'more', unread: true, folderRole: null })))
  })

  it('invalidates an open move picker as soon as a grouped cursor expires', async () => {
    const { client } = setup()
    client.listFolders.mockResolvedValue([inbox, { ...inbox, id: 'projects', name: '项目', role: 'other' }])
    const more = deferred<EmailPage>()
    let fresh = false
    client.listEmails.mockImplementation(async (query) => {
      if (query.cursor) return more.promise
      return fresh ? page([email('fresh')]) : page([email('old')], 'more')
    })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByText('邮件 old')
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(rows()[0])
    const bar = within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))
    await userEvent.click(bar.getByRole('button', { name: '移动到…' }))
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    fresh = true
    more.reject(new MailxClientError({ code: 'validation', field: 'cursorGrouping', message: 'changed' }))
    await screen.findByText('邮件 fresh')
    const option = within(picker).queryByRole('option', { name: '项目' })
    if (option && picker.isConnected) await userEvent.click(option)
    expect(client.moveEmails).not.toHaveBeenCalled()
    expect(picker).not.toBeInTheDocument()
  })

  it('blocks old targets after the replacement fails and retries only the first page by hand', async () => {
    const { client } = setup()
    const returning = deferred<EmailPage>()
    let patchPreview = () => {}
    client.onEmailPreviews.mockImplementation((listener) => {
      patchPreview = () => listener({ items: [{ emailId: 'old', preview: '迟到预览', previewState: 'ready' }] })
      return () => undefined
    })
    const cursors: (string | null | undefined)[] = []
    client.listEmails.mockImplementation(async (query) => {
      if (!query.unread || query.folderRole) return page([email('inbox')])
      cursors.push(query.cursor)
      if (query.cursor) throw new MailxClientError({ code: 'validation', field: 'cursorGrouping', message: 'changed' })
      if (cursors.length === 3) throw new Error('offline')
      if (cursors.length === 4) return returning.promise
      return cursors.length === 1 ? page([email('old')], 'next') : page([email('fresh')])
    })
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: '未读' }))
    await screen.findByRole('alert')
    expect(screen.getByRole('list', { name: '邮件列表' })).toHaveAttribute('inert')
    expect(cursors).toEqual([null, 'next', null])
    act(patchPreview)
    await screen.findByText('迟到预览')
    expect(screen.getByRole('list', { name: '邮件列表' })).toHaveAttribute('inert')
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    await screen.findByText('邮件 inbox')
    expect(cursors).toEqual([null, 'next', null])
    await userEvent.click(screen.getByRole('button', { name: '未读' }))
    await waitFor(() => expect(cursors).toEqual([null, 'next', null, null]))
    returning.reject(new Error('still offline'))
    await screen.findByRole('alert')
    expect(screen.getByRole('list', { name: '邮件列表' })).toHaveAttribute('inert')
    await userEvent.click(screen.getByRole('button', { name: '加载更多' }))
    await screen.findByText('邮件 fresh')
    expect(cursors).toEqual([null, 'next', null, null, null])
    expect(screen.getByRole('list', { name: '邮件列表' })).not.toHaveAttribute('inert')
  })

  it('does not restart for a different error that names the grouping field', async () => {
    const { client } = setup()
    client.listEmails.mockImplementation(async (query) => {
      if (!query.unread || query.folderRole) return page([email('inbox')])
      if (query.cursor) throw new MailxClientError({ code: 'conflict', field: 'cursorGrouping', message: 'offline' })
      return page([email('old')], 'next')
    })
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: '未读' }))
    expect(await screen.findByRole('alert')).not.toHaveTextContent('邮件分组已变化')
    expect(client.listEmails.mock.calls.filter(([q]) => q.unread && !q.folderRole)).toHaveLength(2)
  })

  it('allows one more restart after loading a valid continuation', async () => {
    const { client } = setup()
    const cursors: (string | null | undefined)[] = []
    client.listEmails.mockImplementation(async (query) => {
      if (!query.unread || query.folderRole) return page([email('inbox')])
      cursors.push(query.cursor)
      if (query.cursor === 'ok') return page([email('second')], 'changed')
      if (query.cursor) throw new MailxClientError({ code: 'validation', field: 'cursorGrouping', message: 'changed' })
      if (cursors.length === 1) return page([email('old')], 'first')
      return cursors.length === 3 ? page([email('fresh')], 'ok') : page([email('final')])
    })
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: '未读' }))
    await screen.findByText('邮件 final')
    expect(cursors).toEqual([null, 'first', null, 'ok', 'changed', null])
  })

  it('cancels permanent deletion when its member leaves and returns during normal sync', async () => {
    const { client, idle } = setup([email('same'), email('gone'), email('other')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByText('邮件 gone')
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(rows()[0])
    await userEvent.click(rows()[1])
    const bar = within(screen.getByRole('toolbar', { name: '所选邮件的操作' }))
    await userEvent.click(bar.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    client.listEmails.mockResolvedValue(page([email('same'), email('gone')]))
    idle()
    await waitFor(() => expect(screen.queryByText('邮件 other')).not.toBeInTheDocument())
    expect(dialog).toBeInTheDocument()
    client.listEmails.mockResolvedValue(page([email('same'), email('new')]))
    idle()
    await screen.findByText('邮件 new')
    await waitFor(() => expect(dialog).not.toBeInTheDocument())
    client.listEmails.mockResolvedValue(page([email('same'), email('gone')]))
    idle()
    await screen.findByText('邮件 gone')
    expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument()
    expect(client.deleteEmails).not.toHaveBeenCalled()
    expect(screen.getByRole('button', { name: '删除' })).toBeEnabled()
  })

  it('discards regrouped pages, reloads once and stops on a second invalidation', async () => {
    const { client } = setup()
    const cursors: (string | null | undefined)[] = []
    client.listEmails.mockImplementation(async (query) => {
      if (!query.unread || query.folderRole) return page([email('inbox')])
      cursors.push(query.cursor)
      if (query.cursor) throw new MailxClientError({ code: 'validation', field: 'cursorGrouping', message: 'changed' })
      return page([email(cursors.length === 1 ? 'obsolete' : 'current')], 'more')
    })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '未读' }))
    expect(await screen.findByText('邮件 current')).toBeInTheDocument()
    expect(screen.queryByText('邮件 obsolete')).not.toBeInTheDocument()
    expect(await screen.findByRole('alert')).toHaveTextContent('邮件分组已变化')
    expect(cursors).toEqual([null, 'more', null, 'more'])
  })

  it('keeps existing rows and retries the same cursor after a pagination failure', async () => {
    const { client } = setup([email('first')])
    let failing = true
    client.listEmails.mockImplementation(async (query) => {
      if (!query.cursor) return page([email('first')], 'retry-cursor')
      if (failing) throw new Error('private transport detail')
      return page([email('second')])
    })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(await screen.findByRole('alert')).toHaveTextContent('操作未完成，请重试。')
    expect(rows()).toHaveLength(1)
    // A failed load is retried only by the button, never automatically.
    const calls = client.listEmails.mock.calls.length
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(client.listEmails).toHaveBeenCalledTimes(calls)
    failing = false
    await userEvent.click(screen.getByRole('button', { name: '加载更多' }))
    await waitFor(() => expect(rows()).toHaveLength(2))
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ cursor: 'retry-cursor' }))
  })

  it('distinguishes waiting, syncing, failed and completed empty folders without inferring progress from coverage', async () => {
    const { client, emit } = setup()
    client.listEmails.mockResolvedValue(page([], null, false))
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox', { phase: 'syncing' }), exampleFolderSyncState('sent', { phase: 'waiting' })] })])
    render(withTitleBar(<Workbench client={client} />))
    expect(await screen.findByText('正在同步邮件…')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    expect(await screen.findByText('等待同步邮件…')).toBeInTheDocument()
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ folderId: null, folderRole: 'sent' }))
    emit(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent', { phase: 'failed', failure: { code: 'protocol', message: '此文件夹暂时不可用。', detail: null, willRetry: true } })] }))
    expect(await screen.findByText('邮件同步失败')).toBeInTheDocument()
    expect(screen.getByText('邮箱服务器返回了无法识别的回复。')).toBeInTheDocument()
    emit(exampleSyncState({ sequence: 3, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent')] }))
    expect(await screen.findByText('这里还没有邮件')).toBeInTheDocument()
    // Incomplete coverage alone cannot label an idle folder as still syncing.
    expect(screen.queryByText('正在同步邮件…')).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    expect(await screen.findByText('这里还没有邮件')).toBeInTheDocument()
  })

  it('does not show a loading skeleton when an empty completed inbox refreshes', async () => {
    const { client, idle } = setup()
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByText('这里还没有邮件')
    const pending = deferred<EmailPage>()
    client.listEmails.mockReturnValueOnce(pending.promise)
    idle()
    expect(screen.getByText('这里还没有邮件')).toBeInTheDocument()
    expect(screen.queryByRole('status', { name: '正在加载邮件' })).not.toBeInTheDocument()
    await act(async () => pending.resolve(page()))
  })

  it('shows a missing subject, reserves an empty preview slot and shows a controlled body download failure', async () => {
    const { client } = setup([email('empty-fields', { subject: '', preview: '', previewState: 'ready' })])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(within(rows()[0]).getByText('（无主题）')).toBeInTheDocument()
    // The preview slot stays reserved (empty) so every row keeps one height.
    expect(rows()[0].querySelector('p')).toBeEmptyDOMElement()
    await userEvent.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '（无主题）' })).toBeInTheDocument()
    expect(await screen.findByRole('alert')).toHaveTextContent('正文暂时无法加载。')
    expect(screen.queryByRole('region', { name: '附件' })).not.toBeInTheDocument()
  })

  it('starts a search with the first-page cursor and preserves the page limit', async () => {
    const { client } = setup([email('first')])
    client.listEmails.mockImplementation(async (query) => query.cursor ? page() : page([email('first')], 'unused-cursor'))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    client.listEmails.mockResolvedValueOnce(page())
    await searchFor('  收件人  ')
    await screen.findByText('没有匹配的邮件')
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ text: '收件人', cursor: null, limit: 100 }))
  })

  it('keeps search, extra pages and selection when an unrelated folder finishes', async () => {
    const items = Array.from({ length: 103 }, (_, index) => email(String(index)))
    const { client, emit } = setup(items)
    client.listEmails.mockImplementation(async (query) => query.cursor ? page(items.slice(100)) : page(items.slice(0, 100), 'page-two'))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await searchFor('邮件')
    // The palette runs its own short search while the text is typed, so a call with
    // this text alone does not mean the list has switched: on a slow runner the old
    // 103 rows are still shown, not dimmed yet, and the row clicked next is replaced.
    // Only the list asks for the second page, after its first page has rendered.
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({ text: '邮件', cursor: 'page-two' })))
    await waitFor(() => {
      expect(screen.getByRole('list', { name: '邮件列表' })).not.toHaveAttribute('aria-busy')
      expect(rows()).toHaveLength(103)
    })
    await userEvent.click(rows()[102])
    // Opening the row loads its detail and its conversation; allow a slow runner.
    await screen.findByRole('heading', { name: items[102].subject }, { timeout: 3000 })
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(2))
    const calls = client.listEmails.mock.calls.length
    emit(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent', { dataRevision: 1 })] }))
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(3), { timeout: 3000 })
    expect(client.listEmails).toHaveBeenCalledTimes(calls)
    expect(rows()).toHaveLength(103)
    expect(rows()[102]).toHaveAttribute('aria-current', 'true')
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('邮件')
    // Two of the waits above allow 3 s each on a slow runner; the whole test needs more than the 5 s default.
  }, 15_000)

  it('shows committed folder results before the account finishes and refreshes all loaded pages', async () => {
    let items = Array.from({ length: 103 }, (_, index) => email(String(index)))
    const { client, emit } = setup(items)
    client.listEmails.mockImplementation(async (query) => query.cursor ? page(items.slice(100)) : page(items.slice(0, 100), 'page-two'))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(rows()).toHaveLength(103))
    await userEvent.click(rows()[102])
    // Opening the row loads its detail and its conversation; allow a slow runner.
    await screen.findByRole('heading', { name: items[102].subject }, { timeout: 3000 })
    items = [email('new'), ...items.map((item) => ({ ...item, isRead: true }))]
    emit(exampleSyncState({ phase: 'syncing', sequence: 2, folders: [exampleFolderSyncState('inbox', { dataRevision: 1 }), exampleFolderSyncState('sent', { phase: 'syncing' })] }))
    await waitFor(() => expect(rows()).toHaveLength(104))
    expect(rows()[0]).toHaveTextContent('邮件 new')
    expect(rows()[103]).toHaveAttribute('aria-current', 'true')
    expect(within(rows()[103]).queryByLabelText('未读')).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: '邮件 102' })).toBeInTheDocument()
    expect(screen.queryByText('正在同步邮件…')).not.toBeInTheDocument()
  })

  it('rejects stale source and task events without replacing cache or the current status', async () => {
    const { client, emit } = setup([email('cached')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    emit(exampleSyncState({ generation: 2, sequence: 1, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent')] }))
    const calls = client.listEmails.mock.calls.length
    for (const stale of [
      exampleSyncState({ mailboxSourceId: 'old-source', generation: 10, sequence: 10 }),
      exampleSyncState({ generation: 1, sequence: 100 }),
      exampleSyncState({ generation: 2, sequence: 0 }),
    ]) {
      emit({ ...stale, folders: [exampleFolderSyncState('inbox', { phase: 'failed', dataRevision: 99 })] })
    }
    expect(client.listEmails).toHaveBeenCalledTimes(calls)
    expect(rows()[0]).toHaveTextContent('邮件 cached')
    expect(screen.queryByText('邮件同步失败')).not.toBeInTheDocument()
  })

  it('keeps cached rows on sync failure and distinguishes a capped idle window from syncing', async () => {
    const { client, emit } = setup([email('cached')])
    client.listEmails.mockResolvedValue({ ...page([email('cached')], null, false), coverage: { ...page().coverage, headersComplete: false, windowCapped: true } })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(screen.getByText(/同步覆盖受限/)).toBeInTheDocument()
    expect(screen.queryByText('正在同步邮件…')).not.toBeInTheDocument()
    emit(exampleSyncState({ sequence: 2, folders: [exampleFolderSyncState('inbox', { phase: 'failed', failure: { code: 'protocol', message: '目录暂时不可用。', detail: null, willRetry: true } })] }))
    expect(rows()[0]).toHaveTextContent('邮件 cached')
    // A failure no longer inserts a banner above the rows (it made the list jump);
    // the empty and filtered states below still explain it.
    expect(screen.queryByRole('status', { name: '邮件同步状态' })).not.toBeInTheDocument()
    expect(screen.queryByText(/邮件同步失败/)).not.toBeInTheDocument()
    await selectUnreadFilter()
    client.listEmails.mockResolvedValue(page([], null, false))
    await searchFor('没有')
    expect(await screen.findByText('没有匹配的邮件')).toBeInTheDocument()
    expect(screen.getByText(/邮件同步失败/)).toBeInTheDocument()
  })

  it('does not let a late state query overwrite a newer event', async () => {
    const { client, emit } = setup()
    const snapshot = deferred<AccountSyncState[]>()
    client.listSyncStates.mockReturnValue(snapshot.promise)
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByText('等待同步邮件…')
    emit(exampleSyncState({ sequence: 5, folders: [exampleFolderSyncState('inbox', { phase: 'syncing' })] }))
    expect(await screen.findByText('正在同步邮件…')).toBeInTheDocument()
    await act(async () => snapshot.resolve([exampleSyncState({ sequence: 1, folders: [exampleFolderSyncState('inbox', { phase: 'failed' })] })]))
    expect(screen.getByText('正在同步邮件…')).toBeInTheDocument()
    expect(screen.queryByText('邮件同步失败')).not.toBeInTheDocument()
  })

  it('recovers missed directory notifications from the state query without repeated tree refreshes', async () => {
    const { client, emit } = setup()
    const oldFolders = deferred<Folder[]>()
    const sent: Folder = { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }
    client.listFolders.mockReturnValueOnce(oldFolders.promise).mockResolvedValue([sent])
    const fresh = exampleSyncState({ sequence: 20, folderRevision: 1, folders: [exampleFolderSyncState('sent', { dataRevision: 2 })] })
    client.listSyncStates.mockResolvedValue([fresh])
    render(withTitleBar(<Workbench client={client} />))
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(1))
    // The initial account identity is not known yet, so this event cannot be accepted.
    emit(fresh)
    await act(async () => oldFolders.resolve([]))
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(2))
    emit({ ...fresh, sequence: 21 })
    expect(client.listFolders).toHaveBeenCalledTimes(2)
    expect(client.listSyncStates).toHaveBeenCalledTimes(2)
  })

  it('refreshes directory and message results when a new task reuses the same revision numbers', async () => {
    const { client, emit } = setup([email('before-restart')])
    const archive: Folder = { ...inbox, id: 'archive', name: 'Removed', role: 'other' }
    client.listFolders.mockResolvedValue([inbox, archive])
    client.listSyncStates.mockResolvedValue([exampleSyncState({
      generation: 1, sequence: 20, folderRevision: 1,
      folders: [exampleFolderSyncState('inbox', { dataRevision: 1 }), exampleFolderSyncState('archive', { dataRevision: 1 })],
    })])
    render(withTitleBar(<Workbench client={client} />))
    await expandAccount(account.displayName)
    await screen.findByRole('button', { name: 'Removed' })
    await screen.findByText('邮件 before-restart')
    await waitFor(() => expect(client.listFolders).toHaveBeenCalledTimes(2), { timeout: 3000 })
    client.listFolders.mockResolvedValue([inbox])
    client.listEmails.mockResolvedValue(page([email('after-restart')]))
    emit(exampleSyncState({
      generation: 2, sequence: 20, folderRevision: 1,
      folders: [exampleFolderSyncState('inbox', { dataRevision: 1 })],
    }))
    await screen.findByText('邮件 after-restart')
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Removed' })).not.toBeInTheDocument())
    expect(client.listFolders).toHaveBeenCalledTimes(3)
    expect(screen.queryByText('邮件 before-restart')).not.toBeInTheDocument()
  })

  it('hides old source rows and detail while the replacement query is still pending', async () => {
    const selected = email('old-source')
    const { client, emit } = setup([selected])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: selected.subject })
    const replacement = deferred<EmailPage>()
    client.listEmails.mockReturnValue(replacement.promise)
    client.listAccounts.mockResolvedValue([exampleAccount({ mailboxSourceId: 'new-source' })])
    emit(exampleSyncState({ sequence: 2, folderRevision: 1, folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent')] }))
    await waitFor(() => expect(screen.queryByText(selected.subject)).not.toBeInTheDocument())
    expect(screen.queryByRole('heading', { name: selected.subject })).not.toBeInTheDocument()
    emit(exampleSyncState({ generation: 99, sequence: 99, folders: [exampleFolderSyncState('inbox', { dataRevision: 99 })] }))
    await act(async () => replacement.resolve(page([email('replacement')])))
    await waitFor(() => expect(rows()).toHaveLength(1))
    expect(rows()[0]).toHaveTextContent('邮件 replacement')
    expect(screen.queryByText(selected.subject)).not.toBeInTheDocument()
  })

  it('leaves a folder that becomes a Noselect container, and keeps the message that was open in it', async () => {
    const sentMail = email('sent-only', { folderId: 'sent' })
    const { client, emit } = setup([sentMail])
    client.listEmails.mockImplementation(async (query) => page(query.folderId === 'sent' ? [sentMail] : []))
    render(withTitleBar(<Workbench client={client} />))
    await expandAccount(account.displayName)
    const tree = within(screen.getByRole('button', { name: account.displayName }).closest('li')!)
    await userEvent.click(tree.getByRole('button', { name: '已发送' }))
    await screen.findByRole('heading', { name: '已发送' })
    await waitFor(() => expect(rows()).toHaveLength(1))
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: sentMail.subject })
    client.listFolders.mockResolvedValue([inbox, { ...inbox, id: 'sent', name: 'Sent', role: 'sent', selectable: false }])
    emit(exampleSyncState({ sequence: 2, folderRevision: 1, folders: [exampleFolderSyncState('inbox')] }))
    await screen.findByRole('heading', { name: '收件箱' })
    // The list is back on the unified inbox and no longer lists the message...
    expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ folderRole: 'inbox', folderId: null }))
    expect(listedRows()).toHaveLength(0)
    // ...but the reader is not part of the list, so the message stays open.
    expect(screen.getByRole('heading', { name: sentMail.subject })).toBeInTheDocument()
    await userEvent.click(screen.getAllByRole('button', { name: '已发送' })[0])
    expect(await screen.findByRole('heading', { name: '已发送' })).toBeInTheDocument()
  })

  it('keeps the open message when the user switches to another mailbox', async () => {
    const opened = email('keep-me')
    const { client } = setup([opened])
    client.listEmails.mockImplementation(async (query) => page(query.folderRole === 'sent' ? [] : [opened]))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: opened.subject })
    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    await screen.findByRole('heading', { name: '已发送' })
    expect(listedRows()).toHaveLength(0)
    expect(screen.getByRole('heading', { name: opened.subject })).toBeInTheDocument()
  })

  it('keeps a message open after reading it removes it from the unread filter', async () => {
    const unread = email('unread-one', { isRead: false })
    const { client } = setup([unread])
    // The list answers like the core: once a message is read it is not unread any more.
    let readIds = new Set<string>()
    let confirmWriteBack: (written: FlagWriteBack) => void = () => undefined
    client.onFlagWriteBack.mockImplementation((listener) => { confirmWriteBack = listener; return () => undefined })
    client.setFlag.mockImplementation(async (id) => { readIds = new Set([...readIds, id]); return 'queued' })
    client.listEmails.mockImplementation(async (query) => page(query.unread && readIds.has(unread.id) ? [] : [{ ...unread, isRead: readIds.has(unread.id) }]))
    client.getEmail.mockImplementation(async (id) => ({ ...detail(unread), summary: { ...unread, id, isRead: readIds.has(id) } }))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await selectUnreadFilter()
    await waitFor(() => expect(rows()).toHaveLength(1))
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: unread.subject })
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith(unread.id, 'read', true))
    // Until the list is refreshed the row stays, now shown as read: nothing jumps.
    await waitFor(() => expect(within(rows()[0]).queryByLabelText('未读')).not.toBeInTheDocument())
    // The server confirms, the list is re-read and the message leaves the unread filter...
    act(() => confirmWriteBack({ accountId: unread.accountId, sent: 1, localOnlyStars: 0 }))
    await waitFor(() => expect(listedRows()).toHaveLength(0))
    // ...and the message is still open, and can be marked unread again.
    expect(screen.getByRole('heading', { name: unread.subject })).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('button', { name: '标为未读' }))
    await waitFor(() => expect(client.setFlag).toHaveBeenLastCalledWith(unread.id, 'read', false))
    expect(screen.getByRole('heading', { name: unread.subject })).toBeInTheDocument()
  })

  it('keeps the unread list cache through auto-read and clears it when leaving the view', async () => {
    const unread = email('auto-read', { bodyState: 'ready' })
    const other = email('still-unread', { bodyState: 'ready' })
    const { client } = setup([unread, other])
    const folder = { ...inbox, unreadCount: 2, totalCount: 2 }
    const refreshed = deferred<EmailPage>()
    const cache = createQueryClient()
    let confirmWriteBack: (written: FlagWriteBack) => void = () => undefined
    client.onFlagWriteBack.mockImplementation((listener) => { confirmWriteBack = listener; return () => undefined })
    client.listFolders.mockResolvedValue([folder])
    client.setFlag.mockImplementation(async () => {
      client.listFolders.mockResolvedValue([{ ...folder, unreadCount: 1 }])
      client.listEmails.mockImplementation(() => refreshed.promise)
      client.onMailStateChanged.mock.calls[0][0]({
        accountIds: [account.id], emailIds: [unread.id], source: 'user', kind: 'flags', changedCount: 1, undoToken: null,
      })
      return 'queued'
    })
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    await selectUnreadFilter()
    const list = screen.getByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(list).not.toHaveAttribute('aria-busy'))
    const [unreadQuery] = cache.getQueryCache().findAll({ queryKey: mailKeys.emailLists(), type: 'active' })

    await userEvent.click(screen.getByText(unread.subject))
    await waitFor(() => expect(cache.getQueryData<{ folders: Folder[] }>(mailKeys.tree())?.folders[0].unreadCount).toBe(1))
    act(() => confirmWriteBack({ accountId: account.id, sent: 1, localOnlyStars: 0 }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true, keepIds: [unread.id] })))
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBe(unreadQuery)
    expect(screen.getByRole('list', { name: '邮件列表' })).toBe(list)
    expect(list).not.toHaveAttribute('aria-busy')

    await act(async () => refreshed.resolve(page([{ ...unread, isRead: true }, other])))
    await clearListFilter()
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBeUndefined()
  })

  it.each(['folder tree', 'mail list'] as const)('shows loadMailFailed when the initial %s load fails', async (source) => {
    const { client } = setup([email('never-seen')])
    const failure = new MailxClientError({ code: 'storageUnavailable', message: 'db locked', field: null })
    if (source === 'folder tree') client.listFolders.mockRejectedValue(failure)
    else client.listEmails.mockRejectedValue(failure)
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const emptyTitle = await screen.findByText('无法加载邮件')
    const empty = emptyTitle.closest('[data-slot="empty"]')
    expect(empty).not.toBeNull()
    expect(within(empty as HTMLElement).getByText('无法读写本地数据，请检查可用空间与访问权限。')).toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()
    expect(screen.queryByText('还没有邮箱账号')).not.toBeInTheDocument()
    expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(0)
    expect(client.reportUiFailure).not.toHaveBeenCalled()
  })

  it('shows loadMailFailed without leftover inbox rows when an uncached folder fails after placeholderData', async () => {
    const inboxMsg = email('inbox-only', { isRead: true, bodyState: 'ready' })
    const sentPending = deferred<EmailPage>()
    const { client } = setup([inboxMsg])
    const baseSettings = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...baseSettings,
      settings: { ...baseSettings.settings, mail: { ...baseSettings.settings.mail, inboxView: 'simple' } },
    })
    client.listEmails.mockImplementation((query) => query.folderRole === 'sent'
      ? sentPending.promise
      : Promise.resolve(page([inboxMsg])))
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    await screen.findByRole('list', { name: '邮件列表' })

    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(list).toHaveAttribute('aria-busy', 'true'))
    expect(within(list).getByText(inboxMsg.subject)).toBeInTheDocument()

    await act(async () => sentPending.reject(new MailxClientError({ code: 'internal', message: 'sent read error', field: null })))
    const emptyTitle = await screen.findByText('无法加载邮件')
    const empty = emptyTitle.closest('[data-slot="empty"]')
    expect(empty).not.toBeNull()
    expect(within(empty as HTMLElement).getByText('操作未完成，请重试。')).toBeInTheDocument()
    expect(screen.queryByText(inboxMsg.subject)).not.toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()
    expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(0)
    expect(client.reportUiFailure).not.toHaveBeenCalled()
  })

  it.each(['folder tree', 'mail list'] as const)('keeps loaded inbox rows when the background %s refresh fails', async (source) => {
    const unread = email('auto-read', { bodyState: 'ready' })
    const other = email('already-read', { isRead: true, bodyState: 'ready' })
    const { client } = setup([unread, other])
    const cache = createQueryClient()
    const toastSpy = vi.spyOn(toast, 'error')
    try {
      render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}<Toaster /></QueryClientProvider>)
      const list = await screen.findByRole('list', { name: '邮件列表' })
      const [listQuery] = cache.getQueryCache().findAll({ queryKey: mailKeys.emailLists(), type: 'active' })
      const failure = new MailxClientError({ code: 'internal', message: 'Temporary refresh error', field: null })
      if (source === 'folder tree') client.listFolders.mockRejectedValue(failure)
      else client.listEmails.mockRejectedValue(failure)
      client.setFlag.mockImplementation(async () => {
        client.onMailStateChanged.mock.calls[0][0]({
          accountIds: [account.id], emailIds: [unread.id], source: 'user', kind: 'flags', changedCount: 1, undoToken: null,
        })
        return 'queued'
      })

      await userEvent.click(screen.getByText(unread.subject))
      const failedKey = source === 'folder tree' ? mailKeys.tree() : listQuery.queryKey
      await waitFor(() => expect(cache.getQueryState(failedKey)?.status).toBe('error'))
      expect(screen.getByRole('list', { name: '邮件列表' })).toBe(list)
      expect(within(list).getByText(other.subject)).toBeInTheDocument()
      expect(screen.getByRole('heading', { name: unread.subject })).toBeInTheDocument()
      expect(document.querySelector('[data-slot="empty"]')).toBeNull()

      await waitFor(() => expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(1))
      const errorToast = () => document.querySelector<HTMLElement>('[data-slot="toast"]')!
      expect(errorToast()).toHaveTextContent('无法加载邮件')
      expect(errorToast()).toHaveTextContent('操作未完成，请重试。')
      expect(within(errorToast()).getByRole('button', { name: '重试', hidden: true })).toBeInTheDocument()
      expect(toastSpy).toHaveBeenCalledTimes(1)
      expect(client.reportUiFailure).toHaveBeenCalledTimes(1)
      expect(client.reportUiFailure).toHaveBeenCalledWith('app')

      // Unrelated re-render (opening an already-read message) must not repeat the toast or diagnostic log.
      await userEvent.click(within(list).getByText(other.subject))
      await screen.findByRole('heading', { name: other.subject })
      expect(toastSpy).toHaveBeenCalledTimes(1)
      expect(client.reportUiFailure).toHaveBeenCalledTimes(1)

      // Retrying while still failing replaces the toast and logs the new error occurrence once.
      const callsBeforeRetry = source === 'folder tree' ? client.listFolders.mock.calls.length : client.listEmails.mock.calls.length
      await userEvent.click(within(errorToast()).getByRole('button', { name: '重试', hidden: true }))
      await waitFor(() => {
        const callsNow = source === 'folder tree' ? client.listFolders.mock.calls.length : client.listEmails.mock.calls.length
        expect(callsNow).toBeGreaterThan(callsBeforeRetry)
        expect(client.reportUiFailure).toHaveBeenCalledTimes(2)
      })
      await waitFor(() => expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(1))
      expect(toastSpy).toHaveBeenCalledTimes(2)

      // Once the backend recovers, retrying closes the toast and keeps loaded rows visible.
      if (source === 'folder tree') client.listFolders.mockResolvedValue([inbox, { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }])
      else client.listEmails.mockResolvedValue(page([{ ...unread, isRead: true }, other]))
      await userEvent.click(within(errorToast()).getByRole('button', { name: '重试', hidden: true }))
      await waitFor(() => expect(cache.getQueryState(failedKey)?.status).toBe('success'))
      await waitFor(() => expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(0))
      expect(screen.getByRole('list', { name: '邮件列表' })).toBe(list)
      expect(within(list).getByText(other.subject)).toBeInTheDocument()
    } finally {
      toastSpy.mockRestore()
    }
  })

  it.each(['drafts', 'outbox'] as const)('keeps loaded %s rows on background refresh failure and shows a deduplicated retry toast', async (kind) => {
    const { client } = setup()
    const cache = createQueryClient()
    const draftItem: DraftSummary = {
      id: 'draft-1', accountId: account.id, senderAddress: null, kind: 'new', sourceEmailId: null,
      to: [{ name: 'Alice', address: 'alice@example.com' }], subject: '保留草稿', preview: '草稿内容',
      revision: 1, origin: 'user', updatedAt: '2026-12-01T08:00:00Z',
    }
    const outboxItem: OutboxItem = {
      id: 'outbox-1', draftId: 'draft-1', accountId: account.id, senderEmailAddress: account.emailAddress,
      messageId: '<msg-1@example.com>', subject: '保留待发', recipients: ['bob@example.com'], recipientCount: 1,
      state: 'failed', notBefore: '2026-12-01T08:00:00Z', scheduledAt: null, dataStartedAt: null,
      attempts: 1, nextAttemptAt: null, firstQueuedAt: '2026-12-01T08:00:00Z', error: null, acceptedAt: null,
      serverReply: null, serverCopyMessageId: null, copyStatus: 'notNeeded', copyError: null,
      resolution: null, supersededBy: null, createdAt: '2026-12-01T08:00:00Z', updatedAt: '2026-12-01T08:00:00Z',
    }
    if (kind === 'drafts') client.listDrafts.mockResolvedValue([draftItem])
    else client.listOutbox.mockResolvedValue([outboxItem])
    const toastSpy = vi.spyOn(toast, 'error')
    try {
      render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}<Toaster /></QueryClientProvider>)
      await screen.findByText('这里还没有邮件')
      await userEvent.click(await screen.findByRole('button', { name: kind === 'drafts' ? '草稿' : '发件箱' }))
      const rowSubject = kind === 'drafts' ? draftItem.subject : outboxItem.subject
      const listName = kind === 'drafts' ? '草稿列表' : '发件箱列表'
      const list = await screen.findByRole('list', { name: listName })
      expect(within(list).getByText(rowSubject)).toBeInTheDocument()

      const failure = new MailxClientError({ code: 'internal', message: 'Temporary compose error', field: null })
      const key = kind === 'drafts' ? composeKeys.drafts() : composeKeys.outbox()
      if (kind === 'drafts') client.listDrafts.mockRejectedValue(failure)
      else client.listOutbox.mockRejectedValue(failure)
      await act(async () => { await cache.invalidateQueries({ queryKey: key }) })
      await waitFor(() => expect(cache.getQueryState(key)?.status).toBe('error'))

      expect(screen.getByRole('list', { name: listName })).toBe(list)
      expect(within(list).getByText(rowSubject)).toBeInTheDocument()
      expect(list.closest('[data-slot="workbench-list"]')?.querySelector('[data-slot="empty"]')).toBeNull()
      await waitFor(() => expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(1))
      const errorToast = () => document.querySelector<HTMLElement>('[data-slot="toast"]')!
      expect(errorToast()).toHaveTextContent(kind === 'drafts' ? '无法加载草稿' : '无法加载发件箱')
      expect(toastSpy).toHaveBeenCalledTimes(1)
      expect(client.reportUiFailure).toHaveBeenCalledTimes(1)
      expect(client.reportUiFailure).toHaveBeenCalledWith('app')

      // Selecting the row triggers a re-render without repeating the toast.
      await userEvent.click(within(list).getByText(rowSubject))
      expect(toastSpy).toHaveBeenCalledTimes(1)
      expect(client.reportUiFailure).toHaveBeenCalledTimes(1)

      if (kind === 'drafts') client.listDrafts.mockResolvedValue([draftItem])
      else client.listOutbox.mockResolvedValue([outboxItem])
      await userEvent.click(within(errorToast()).getByRole('button', { name: '重试', hidden: true }))
      await waitFor(() => expect(cache.getQueryState(key)?.status).toBe('success'))
      await waitFor(() => expect(document.querySelectorAll('[data-slot="toast"]')).toHaveLength(0))
      expect(within(screen.getByRole('list', { name: listName })).getByText(rowSubject)).toBeInTheDocument()
    } finally {
      toastSpy.mockRestore()
    }
  })

  it.each(['folder', 'account', 'profile'] as const)('clears the unread list cache when leaving via %s switch', async (exit) => {
    const second = exampleAccount({ id: 'account-2', displayName: '备用邮箱', emailAddress: 'second@example.com' })
    const secondInbox: Folder = { ...inbox, id: 'inbox-2', accountId: second.id, unreadCount: 1, totalCount: 1 }
    const unread = email('leave-unread', { bodyState: 'ready' })
    const other = email('leave-other', { bodyState: 'ready' })
    const workProfile: MailProfile = { id: 'work', name: 'Work', color: '#1d4ed8', accountIds: [account.id], defaultSenderAccountId: account.id }
    const homeProfile: MailProfile = { id: 'home', name: 'Home', color: '#0d9488', accountIds: [second.id], defaultSenderAccountId: second.id }
    const client = testClient([account, second])
    const allFolders: Folder[] = [{ ...inbox, unreadCount: 2, totalCount: 2 }, { ...inbox, id: 'sent', name: 'Sent', role: 'sent' }, secondInbox]
    client.listFolders.mockImplementation(async (accountId) => allFolders.filter((folder) => folder.accountId === accountId))
    client.listSyncStates.mockResolvedValue([
      exampleSyncState({ folders: [exampleFolderSyncState('inbox'), exampleFolderSyncState('sent')] }),
      exampleSyncState({ accountId: second.id, folders: [exampleFolderSyncState(secondInbox.id)] }),
    ])
    client.listEmails.mockImplementation(async (query) => {
      if (query.folderId === secondInbox.id || (query.accountIds?.includes(second.id) && !query.accountIds.includes(account.id))) {
        return page([email('second-msg', { accountId: second.id, folderId: secondInbox.id })])
      }
      if (query.folderRole === 'sent') return page([])
      return page([unread, other])
    })
    client.getEmail.mockImplementation(async (id) => detail(id === other.id ? other : unread))
    if (exit === 'profile') {
      await client.updateSettings({ profiles: { profiles: [workProfile, homeProfile], activeProfileId: workProfile.id } })
    }
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    await selectUnreadFilter()
    const list = screen.getByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(list).not.toHaveAttribute('aria-busy'))
    const [unreadQuery] = cache.getQueryCache().findAll({ queryKey: mailKeys.emailLists(), type: 'active' })

    await userEvent.click(within(list).getByText(unread.subject))
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith(unread.id, 'read', true))
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBe(unreadQuery)

    if (exit === 'folder') {
      await userEvent.click(screen.getByRole('button', { name: '已发送' }))
      await screen.findByRole('heading', { name: '已发送' })
    } else if (exit === 'account') {
      await expandAccount(second.displayName)
      const secondTree = within(screen.getByRole('button', { name: second.displayName }).closest('li')!)
      await userEvent.click(secondTree.getByRole('button', { name: '收件箱' }))
      await screen.findByText('邮件 second-msg')
    } else {
      fireEvent.click(screen.getByRole('button', { name: '切换邮箱分组，当前为Work' }))
      fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Home' }))
      await screen.findByRole('button', { name: '切换邮箱分组，当前为Home' })
    }
    await waitFor(() => expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBeUndefined())
  })

  it('ignores an in-flight unread refresh that resolves after leaving the unread view', async () => {
    const unread = email('auto-read', { bodyState: 'ready' })
    const other = email('still-unread', { bodyState: 'ready' })
    const { client } = setup([unread, other])
    const cache = createQueryClient()
    let confirmWriteBack: (written: FlagWriteBack) => void = () => undefined
    client.onFlagWriteBack.mockImplementation((listener) => { confirmWriteBack = listener; return () => undefined })
    const staleRefresh = deferred<EmailPage>()
    client.listEmails.mockImplementation((query) => {
      if (query.unread) return Promise.resolve(page([other]))
      return Promise.resolve(page([unread, other]))
    })

    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    await selectUnreadFilter()
    const list = screen.getByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(list).not.toHaveAttribute('aria-busy'))

    // Case 1: leave to Sent while refresh is in flight; resolving later must not recreate the cache entry.
    client.listEmails.mockImplementation((query) => {
      if (query.unread && query.keepIds?.length) return staleRefresh.promise
      if (query.folderRole === 'sent') return Promise.resolve(page([]))
      return Promise.resolve(page([unread, other]))
    })
    const [unreadQuery] = cache.getQueryCache().findAll({ queryKey: mailKeys.emailLists(), type: 'active' })
    await userEvent.click(within(list).getByText(other.subject))
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith(other.id, 'read', true))
    act(() => confirmWriteBack({ accountId: account.id, sent: 1, localOnlyStars: 0 }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true, keepIds: [other.id] })))

    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    await screen.findByRole('heading', { name: '已发送' })
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBeUndefined()
    await act(async () => staleRefresh.resolve(page([{ ...other, isRead: true }])))
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBeUndefined()

    // Case 2: re-enter Unread before an in-flight refresh settles; the stale payload must not overwrite fresh results.
    const lateRefresh = deferred<EmailPage>()
    client.listEmails.mockImplementation((query) => {
      if (query.unread && query.keepIds?.length) return lateRefresh.promise
      if (query.folderRole === 'sent') return Promise.resolve(page([]))
      if (query.unread) return Promise.resolve(page([unread, other]))
      return Promise.resolve(page([unread, other]))
    })
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    await selectUnreadFilter()
    const freshUnreadList = await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(freshUnreadList).not.toHaveAttribute('aria-busy'))
    await userEvent.click(within(freshUnreadList).getByText(unread.subject))
    await waitFor(() => expect(client.setFlag).toHaveBeenLastCalledWith(unread.id, 'read', true))
    act(() => confirmWriteBack({ accountId: account.id, sent: 1, localOnlyStars: 0 }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true, keepIds: [unread.id] })))

    await userEvent.click(screen.getByRole('button', { name: '已发送' }))
    await screen.findByRole('heading', { name: '已发送' })
    client.listEmails.mockImplementation(async (query) => {
      if (query.folderRole === 'sent') return page([])
      if (query.unread) return page([other])
      return page([unread, other])
    })
    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    await selectUnreadFilter()
    const reenteredList = await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(reenteredList).not.toHaveAttribute('aria-busy'))
    expect(within(reenteredList).getByText(other.subject)).toBeInTheDocument()
    expect(within(reenteredList).queryByText(unread.subject)).not.toBeInTheDocument()

    await act(async () => lateRefresh.resolve(page([{ ...unread, isRead: true }, other])))
    expect(within(reenteredList).getByText(other.subject)).toBeInTheDocument()
    expect(within(reenteredList).queryByText(unread.subject)).not.toBeInTheDocument()
  })

  it('keeps all loaded pages in the unread list after auto-mark-as-read', async () => {
    const u1 = email('u1', { bodyState: 'ready' })
    const u2 = email('u2', { bodyState: 'ready' })
    const u3 = email('u3', { bodyState: 'ready' })
    const u4 = email('u4', { bodyState: 'ready' })
    const { client } = setup([u1, u2, u3, u4])
    const folder = { ...inbox, unreadCount: 4, totalCount: 4 }
    let read = false
    let confirmWriteBack: (written: FlagWriteBack) => void = () => undefined
    client.onFlagWriteBack.mockImplementation((listener) => { confirmWriteBack = listener; return () => undefined })
    client.listFolders.mockResolvedValue([folder])
    client.listEmails.mockImplementation(async (query) => {
      if (query.unread) {
        if (query.cursor === 'page-2') return page([{ ...u3, isRead: read }, u4])
        return page([u1, u2], 'page-2')
      }
      return page([u1, u2, u3, u4])
    })
    client.setFlag.mockImplementation(async () => {
      read = true
      client.listFolders.mockResolvedValue([{ ...folder, unreadCount: 3 }])
      client.onMailStateChanged.mock.calls[0][0]({
        accountIds: [account.id], emailIds: [u3.id], source: 'user', kind: 'flags', changedCount: 1, undoToken: null,
      })
      return 'queued'
    })
    const cache = createQueryClient()
    render(<QueryClientProvider client={cache}>{withTitleBar(<Workbench client={client} />)}</QueryClientProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    await selectUnreadFilter()
    const list = screen.getByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(within(list).getAllByRole('listitem')).toHaveLength(4))
    const [unreadQuery] = cache.getQueryCache().findAll({ queryKey: mailKeys.emailLists(), type: 'active' })

    client.listEmails.mockClear()
    await userEvent.click(within(list).getByText(u3.subject))
    await waitFor(() => expect(cache.getQueryData<{ folders: Folder[] }>(mailKeys.tree())?.folders[0].unreadCount).toBe(3))
    act(() => confirmWriteBack({ accountId: account.id, sent: 1, localOnlyStars: 0 }))

    await waitFor(() => {
      const cursors = client.listEmails.mock.calls
        .filter(([query]) => query.unread && query.keepIds?.includes(u3.id))
        .map(([query]) => query.cursor)
      expect(cursors.slice(0, 2)).toEqual([null, 'page-2'])
    })
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBe(unreadQuery)
    expect(within(list).getAllByRole('listitem')).toHaveLength(4)
    const u3Row = within(list).getAllByRole('listitem')[2]
    expect(u3Row).toHaveAttribute('aria-current', 'true')
    expect(within(u3Row).queryByLabelText('未读')).not.toBeInTheDocument()
    expect(screen.getByRole('heading', { name: u3.subject })).toBeInTheDocument()

    await clearListFilter()
    expect(cache.getQueryCache().get(unreadQuery.queryHash)).toBeUndefined()
  })

  it('waits for settings and keeps an opened unread message unread when auto-mark-as-read is off', async () => {
    const unread = email('unread-keep', { isRead: false })
    const { client } = setup([unread])
    const baseSettings = await client.getSettings()
    let resolveSettings: (value: typeof baseSettings) => void = () => undefined
    client.getSettings.mockImplementation(() => new Promise((resolve) => { resolveSettings = resolve }))
    let openNotification: (request: { kind: 'message'; accountId: string; emailId: string }) => void = () => undefined
    client.onNotificationOpen.mockImplementation((listener) => { openNotification = listener; return () => undefined })
    render(withTitleBar(<Workbench client={client} />))
    // Even if a notification opens an unread message before settings finish loading,
    // nothing marks it read until the preference is known.
    act(() => openNotification({ kind: 'message', accountId: unread.accountId, emailId: unread.id }))
    await waitFor(() => expect(client.getEmail).toHaveBeenCalledWith(unread.id))
    await new Promise((resolve) => setTimeout(resolve, 30))
    expect(client.setFlag).not.toHaveBeenCalled()
    await act(async () => {
      resolveSettings({
        ...baseSettings,
        settings: { ...baseSettings.settings, mail: { ...baseSettings.settings.mail, autoMarkAsRead: false } },
      })
    })
    await screen.findByRole('heading', { name: unread.subject })
    await new Promise((resolve) => setTimeout(resolve, 30))
    expect(client.setFlag).not.toHaveBeenCalled()
    const toolbarMarkRead = screen.getAllByRole('button', { name: '标为已读' })
      .filter((button) => !button.closest('[aria-label="邮件列表"]'))
    expect(toolbarMarkRead).toHaveLength(1)
    await userEvent.click(toolbarMarkRead[0])
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith(unread.id, 'read', true))
  })

  it('closes the reader when the message turns out to be gone for good', async () => {
    const gone = email('gone')
    const { client } = setup([gone])
    // The core refuses a message that was deleted or replaced: its detail is "not found".
    client.getEmail.mockRejectedValue(new MailxClientError({ code: 'notFound', message: '内容不存在。', field: null }))
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await waitFor(() => expect(screen.getAllByText('未选择邮件').length).toBeGreaterThan(0))
    expect(screen.queryByRole('button', { name: '关闭邮件' })).not.toBeInTheDocument()
  })

  it('closes with the close button and with Esc, and a search box keeps Esc for itself', async () => {
    const opened = email('closable')
    const { client } = setup([opened])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await userEvent.click(await screen.findByRole('button', { name: '关闭邮件' }))
    expect(screen.getAllByText('未选择邮件').length).toBeGreaterThan(0)
    // With nothing open there is nothing to act on, so the toolbar is gone entirely.
    expect(screen.queryByRole('toolbar', { name: '邮件操作' })).not.toBeInTheDocument()

    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: opened.subject })
    expect(screen.getByRole('toolbar', { name: '邮件操作' })).toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.getAllByText('未选择邮件').length).toBeGreaterThan(0))

    // Esc inside the search palette dismisses the palette, not the message.
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: opened.subject })
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await screen.findByRole('combobox')
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('combobox')).not.toBeInTheDocument())
    expect(screen.getByRole('heading', { name: opened.subject })).toBeInTheDocument()
  })
})

describe('clicked notifications', () => {
  function withNotifications(items: EmailSummary[]) {
    const context = setup(items)
    let open: (request: { accountId: string; emailId: string | null }) => void = () => undefined
    context.client.onNotificationOpen.mockImplementation((listener) => { open = listener; return () => undefined })
    return { ...context, click: (request: { accountId: string; emailId: string | null }) => act(() => open(request)) }
  }

  it('opens the one message a notification was about, even when the list shows another mailbox', async () => {
    const arrived = email('arrived', { subject: '新到的周报' })
    const { client, click } = withNotifications([arrived])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: /已发送/ }))
    await screen.findByRole('heading', { name: '已发送' })

    click({ accountId: account.id, emailId: arrived.id })
    expect(await screen.findByRole('heading', { name: '新到的周报' })).toBeInTheDocument()
    // The list is left where the user put it.
    expect(screen.getByRole('heading', { name: '已发送' })).toBeInTheDocument()
  })

  it.each([true, false])('keeps notification targets readable below the split minimum only on Web (web=%s)', async (web) => {
    const host = vi.spyOn(hostEnv, 'webTransport', 'get').mockReturnValue(web)
    const width = vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(590)
    try {
      const arrived = email('arrived', { subject: '窄窗通知' })
      const { client, click } = withNotifications([arrived])
      render(withTitleBar(<Workbench client={client} />))
      await screen.findByRole('list', { name: '邮件列表' })
      click({ accountId: account.id, emailId: arrived.id })
      await screen.findByRole('heading', { name: arrived.subject })
      const list = () => screen.queryByRole('list', { name: '邮件列表' })
      if (web) {
        expect(list()).toBeNull()
        expect(screen.getByRole('button', { name: '返回邮件列表' })).toBeVisible()
      } else {
        expect(list()).toBeVisible()
      }

      width.mockReturnValue(1280)
      fireEvent.resize(window)
      expect(list()).toBeVisible()
      expect(screen.getByRole('heading', { name: arrived.subject })).toBeVisible()
    } finally {
      width.mockRestore()
      host.mockRestore()
    }
  })

  it.each([
    { web: true, windowWidth: 800, expanded: 256, restored: 48 },
    { web: true, windowWidth: 900, expanded: 420, restored: 224 },
    { web: false, windowWidth: 800, expanded: 256, restored: 48 },
  ])('tracks the room left by a $expanded px sidebar at $windowWidth px (web=$web)', async ({ web, windowWidth, expanded, restored }) => {
    vi.spyOn(hostEnv, 'webTransport', 'get').mockReturnValue(web)
    vi.spyOn(window, 'innerWidth', 'get').mockReturnValue(windowWidth)
    // jsdom has no layout. Report only the island's width, without a window resize.
    const original = globalThis.ResizeObserver
    const observers = new Map<ResizeObserver, ResizeObserverCallback>()
    globalThis.ResizeObserver = class extends original {
      private readonly callback: ResizeObserverCallback
      constructor(callback: ResizeObserverCallback) { super(callback); this.callback = callback }
      observe(target: Element) {
        if (target.matches('[data-slot="island"]')) observers.set(this, this.callback)
      }
      disconnect() { observers.delete(this) }
    }
    try {
      const arrived = email('arrived', { subject: '侧栏旁的通知' })
      const { client, click } = withNotifications([arrived])
      const view = render(withTitleBar(<Workbench client={client} />))
      const list = await screen.findByRole('list', { name: '邮件列表' })
      const target = list.closest('[data-slot="island"]')!
      const group = list.closest<HTMLElement>('[data-slot="resizable-panel-group"]')!
      expect(group.style.minWidth).toBe(web ? '660px' : '')
      const resizeSidebar = (width: number) => {
        const contentRect = new DOMRect(0, 0, windowWidth - width - 16, 800)
        for (const [observer, callback] of observers) callback([{ target, contentRect } as ResizeObserverEntry], observer)
      }
      const nextFrame = () => new Promise(requestAnimationFrame)
      await act(async () => { resizeSidebar(expanded); await nextFrame() })
      click({ accountId: account.id, emailId: arrived.id })
      await screen.findByRole('heading', { name: arrived.subject })
      if (web) {
        expect(group.style.minWidth).toBe('')
        expect(list.closest('[inert]')).toBeInTheDocument()
        expect(screen.getByRole('button', { name: '返回邮件列表' })).toBeVisible()
      } else {
        expect(screen.getByRole('list', { name: '邮件列表' })).toBe(list)
      }

      // Folding the sidebar or dragging it back to exactly 660px of free space restores the split.
      const request = vi.spyOn(window, 'requestAnimationFrame')
      const cancel = vi.spyOn(window, 'cancelAnimationFrame')
      await act(async () => {
        resizeSidebar(expanded)
        const previous = request.mock.results.at(-1)?.value
        resizeSidebar(restored)
        if (web) expect(cancel).toHaveBeenCalledWith(previous)
        await nextFrame()
      })
      expect(screen.getByRole('list', { name: '邮件列表' })).toBe(list)
      expect(screen.getByRole('heading', { name: arrived.subject })).toBeVisible()
      await act(async () => { fireEvent(window, new Event('pagehide')) })
      expect(client.updateSettings).not.toHaveBeenCalled()
      resizeSidebar(expanded)
      const pending = request.mock.results.at(-1)?.value
      view.unmount()
      if (web) expect(cancel).toHaveBeenCalledWith(pending)
      expect(observers.size).toBe(0)
    } finally {
      globalThis.ResizeObserver = original
    }
  })

  it('closes the previous message when a Web Push click falls back to the unified inbox', async () => {
    const web = vi.spyOn(hostEnv, 'webTransport', 'get').mockReturnValue(true)
    try {
      const previous = email('previous', { subject: '上一封邮件' })
      const { client, click } = withNotifications([previous])
      render(withTitleBar(<Workbench client={client} />))
      await screen.findByRole('list', { name: '邮件列表' })
      click({ accountId: account.id, emailId: previous.id })
      await screen.findByRole('heading', { name: previous.subject })

      click({ accountId: '', emailId: null })
      expect(screen.queryByRole('heading', { name: previous.subject })).not.toBeInTheDocument()
      expect(screen.getByRole('list', { name: '邮件列表' })).toBeVisible()
    } finally {
      web.mockRestore()
    }
  })

  it("shows the account's inbox for a notification about several messages", async () => {
    const { client, click } = withNotifications([email('one'), email('two')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await searchFor('周报 今天')
    await userEvent.click(screen.getByRole('button', { name: /已发送/ }))
    await screen.findByRole('heading', { name: '已发送' })
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveAccessibleDescription('今天 · 周报')

    click({ accountId: account.id, emailId: null })
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
      folderId: inbox.id, text: null, receivedAfter: null, receivedBefore: null,
    })))
  })

  it('leaves the Now page for the inbox to show a single-message notification', async () => {
    const arrived = email('arrived', { subject: '新到的周报' })
    const { client, click } = withNotifications([arrived])
    const snapshot = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...snapshot,
      settings: { ...snapshot.settings, general: { ...snapshot.settings.general, startupView: 'now' } },
    })
    render(withTitleBar(<Workbench client={client} />))
    const now = await screen.findByRole('button', { name: '此刻' })
    await waitFor(() => expect(now).toHaveAttribute('data-active'))

    click({ accountId: account.id, emailId: arrived.id })
    expect(await screen.findByRole('heading', { name: '新到的周报' })).toBeInTheDocument()
    expect(await screen.findByRole('list', { name: '邮件列表' })).toBeInTheDocument()
    expect(now).not.toHaveAttribute('data-active')
  })

  it('ignores a notification of an account that no longer exists', async () => {
    const { client, click } = withNotifications([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    const calls = client.getEmail.mock.calls.length
    click({ accountId: 'gone', emailId: 'one' })
    expect(client.getEmail.mock.calls.length).toBe(calls)
  })
})

describe('folding the reader away', () => {
  const toggle = () => screen.getByRole('button', { name: /^(收起|展开)邮件内容$/ })

  it('has a fold button whose label and state follow the reader', async () => {
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(toggle()).toHaveAttribute('aria-label', '收起邮件内容')
    expect(toggle()).toHaveAttribute('aria-expanded', 'true')
    await userEvent.click(toggle())
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容'))
    expect(toggle()).toHaveAttribute('aria-expanded', 'false')
    await userEvent.click(toggle())
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '收起邮件内容'))
  })

  it('lets both panels glide to their new widths instead of snapping, and only while folding', async () => {
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    const group = () => document.querySelector('[data-slot="resizable-panel-group"]')
    const readerSurface = () => document.querySelector('[data-slot="workbench-reader"] > div')
    expect(group()?.className).not.toContain('transition-[flex-grow]')
    expect(readerSurface()?.className).not.toContain('overflow-hidden!')

    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    // While folding, the reader clips its held-width content instead of reflowing it.
    expect(readerSurface()?.className).toContain('overflow-hidden!')
    // The transition comes off once the panels arrive, so dragging the handle stays direct.
    await waitFor(() => expect(group()?.className).not.toContain('transition-[flex-grow]'))
    expect(readerSurface()?.className).not.toContain('overflow-hidden!')

    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
  })

  it('opens the reader again when a message is clicked, and keeps it folded otherwise', async () => {
    const one = email('one')
    const { client } = setup([one])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容'))
    // Sync and list refreshes do not unfold it.
    await selectUnreadFilter()
    expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容')
    await clearListFilter()

    await userEvent.click(rows()[0])
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '收起邮件内容'))
    expect(await screen.findByRole('heading', { name: one.subject })).toBeInTheDocument()
  })

  it('does not close a message with Esc while the reader is out of sight', async () => {
    const one = email('one')
    const { client } = setup([one])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await screen.findByRole('heading', { name: one.subject })
    await userEvent.click(toggle())
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容'))
    await userEvent.keyboard('{Escape}')
    await userEvent.click(toggle())
    // Still the same message when it is shown again.
    expect(await screen.findByRole('heading', { name: one.subject })).toBeInTheDocument()
  })

  it('unfolds the reader for a clicked notification about one message', async () => {
    const arrived = email('arrived', { subject: '新到的周报' })
    const { client } = setup([arrived])
    let open: (request: { accountId: string; emailId: string | null }) => void = () => undefined
    client.onNotificationOpen.mockImplementation((listener) => { open = listener; return () => undefined })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容'))
    act(() => open({ accountId: account.id, emailId: arrived.id }))
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '收起邮件内容'))
    expect(await screen.findByRole('heading', { name: '新到的周报' })).toBeInTheDocument()
  })

  /** jsdom has no layout: pin the split and panel widths the fold reads. */
  const pinSplitWidths = (widths: { group: number; list: number; reader: number }) => {
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(function (this: HTMLElement) {
      return this.getAttribute('data-slot') === 'resizable-panel-group' ? widths.group : 0
    })
    vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockImplementation(function (this: HTMLElement) {
      const slot = this.getAttribute('data-slot')
      return slot === 'workbench-list' ? widths.list : slot === 'workbench-reader' ? widths.reader : 0
    })
    return widths
  }
  const group = () => document.querySelector('[data-slot="resizable-panel-group"]')
  const readerPanel = () => document.querySelector('[data-slot="workbench-reader"] > div') as HTMLElement
  const readerContent = () => readerPanel().querySelector(':scope > div') as HTMLElement
  const nav = () => within(screen.getByRole('navigation', { name: '邮箱导航' }))
  /** A matchMedia stand-in whose reduced-motion flag the test can flip while mounted. */
  const reducedMotion = () => {
    const listeners: (() => void)[] = []
    let matches = false
    const media = vi.mocked(window.matchMedia)
    const baseline = media.getMockImplementation()
    media.mockImplementation((query: string) => ({
      get matches() { return query === '(prefers-reduced-motion: reduce)' && matches },
      media: query, onchange: null,
      addListener: vi.fn(), removeListener: vi.fn(), dispatchEvent: vi.fn(),
      addEventListener: (_: string, listener: () => void) => { listeners.push(listener) },
      removeEventListener: vi.fn(),
    }) as unknown as MediaQueryList)
    return {
      set(next: boolean) {
        matches = next
        act(() => listeners.forEach((listener) => listener()))
      },
      restore() {
        if (baseline) media.mockImplementation(baseline)
        else media.mockReset()
      },
    }
  }
  const settled = () => waitFor(() => expect(group()?.className).not.toContain('transition-[flex-grow]'))

  it('holds the reader at its open width while folding and eases it back in on expand', async () => {
    pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })

    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('780px')
    expect(readerContent().className).toContain('shrink-0')
    expect(readerContent().className).not.toContain('animate-in')
    expect(readerPanel().className).toContain('flex justify-end')
    expect(readerPanel().className).toContain('overflow-hidden!')
    expect(group()?.className).toContain('transition-[flex-grow]')
    await settled()
    expect(readerContent().style.width).toBe('')

    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('780px')
    expect(readerContent().className).toContain('animate-in')
    expect(group()?.className).toContain('transition-[flex-grow]')
    await settled()
    expect(readerContent().style.width).toBe('')
    expect(readerPanel().className).not.toContain('overflow-hidden!')
  })

  it('clamps the held width to the reader minimum after the window shrinks while folded', async () => {
    // A narrower saved list puts the reader at 800 of 1200px: 33% instead of 65%.
    const { client } = setup([email('one')])
    const snapshot = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...snapshot,
      settings: { ...snapshot.settings, layout: { ...snapshot.settings.layout, listWidth: 800 } },
    })
    const widths = pinSplitWidths({ group: 1200, list: 800, reader: 400 })
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('400px')
    await settled()

    // 33% of 800 would be 267px; the reader never opens narrower than 360px.
    widths.group = 800
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('360px')
  })

  it('leaves the list its minimum when the window shrinks while folded', async () => {
    const widths = pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('780px')
    await settled()

    // 65% of 800 would leave the list 280px; it keeps its 300px minimum instead.
    widths.group = 800
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('500px')
  })

  it.each([628, 350])('reflows instead of holding a distorted width when expanding at %ipx', async (narrowWidth) => {
    const widths = pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('780px')
    await settled()

    // Below LIST_MIN + READER_MIN (660px), clamping would invert min > max.
    widths.group = narrowWidth
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    expect(readerPanel().className).toContain('overflow-hidden!')
    expect(readerPanel().className).not.toContain('flex justify-end')
    expect(readerContent().className).toContain('w-full')
    expect(readerContent().className).not.toContain('shrink-0')
    expect(readerContent().style.width).toBe('')
  })

  it('keeps the held width at the exact combined minimum width (660px)', async () => {
    const widths = pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    await settled()

    widths.group = 660
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('360px')
    expect(readerPanel().className).toContain('flex justify-end')
  })

  it('reflows when collapsing directly inside a 628px split', async () => {
    pinSplitWidths({ group: 628, list: 300, reader: 328 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })

    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    expect(readerPanel().className).toContain('overflow-hidden!')
    expect(readerPanel().className).not.toContain('flex justify-end')
    expect(readerContent().className).toContain('w-full')
    expect(readerContent().className).not.toContain('shrink-0')
    expect(readerContent().style.width).toBe('')
  })

  it('reflows when collapsing after the open split shrinks to 350px', async () => {
    // Mounting directly at 350px makes react-resizable-panels start collapsed because
    // list.defaultSize (420) and reader.minSize (360) both exceed 350px; shrink while open
    // to exercise readerFoldWidth(share, 350) === 0 on the collapse path.
    const widths = pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })

    widths.group = 350
    widths.list = 300
    widths.reader = 50
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    expect(readerPanel().className).toContain('overflow-hidden!')
    expect(readerPanel().className).not.toContain('flex justify-end')
    expect(readerContent().className).toContain('w-full')
    expect(readerContent().className).not.toContain('shrink-0')
    expect(readerContent().style.width).toBe('')
  })

  it('reflows instead of holding a width when the split has not been measured yet', async () => {
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    expect(readerPanel().className).toContain('overflow-hidden!')
    expect(readerPanel().className).not.toContain('flex justify-end')
    expect(readerContent().className).toContain('w-full')
    expect(readerContent().style.width).toBe('')
  })

  it('does not fade the reader back in when a collapse is reversed mid-flight', async () => {
    pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    await userEvent.click(toggle())
    expect(readerContent().style.width).toBe('780px')
    expect(readerContent().className).not.toContain('animate-in')
    await settled()
    await userEvent.click(toggle())
    await settled()
    // Once it has settled folded, the next expand is a fresh entrance.
    await userEvent.click(toggle())
    expect(readerContent().className).toContain('animate-in')
  })

  it('skips the glide in reduced motion and stops one already under way', async () => {
    pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const motion = reducedMotion()
    try {
      const { client } = setup([email('one')])
      render(withTitleBar(<Workbench client={client} />))
      await screen.findByRole('list', { name: '邮件列表' })
      await userEvent.click(toggle())
      expect(group()?.className).toContain('transition-[flex-grow]')
      motion.set(true)
      await waitFor(() => expect(group()?.className).not.toContain('transition-[flex-grow]'))
      expect(readerContent().style.width).toBe('')
      expect(readerContent().className).not.toContain('animate-in')
      await userEvent.click(toggle())
      expect(readerContent().className).not.toContain('animate-in')
      expect(group()?.className).not.toContain('transition-[flex-grow]')
      await userEvent.click(toggle())
      expect(group()?.className).not.toContain('transition-[flex-grow]')
    } finally {
      motion.restore()
    }
  })

  it('lets a drag, a window resize or the sidebar folding beside it interrupt the glide at once', async () => {
    pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    const handle = () => document.querySelector('[data-slot="resizable-handle"]') as HTMLElement

    await userEvent.click(toggle())
    await settled()
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    fireEvent.pointerDown(handle())
    expect(group()?.className).not.toContain('transition-[flex-grow]')
    expect(readerContent().style.width).toBe('')

    await userEvent.click(toggle())
    await settled()
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    act(() => { window.dispatchEvent(new Event('resize')) })
    expect(group()?.className).not.toContain('transition-[flex-grow]')
    expect(readerContent().style.width).toBe('')

    // The sidebar folding changes the group's width without a window resize.
    const OriginalResizeObserver = globalThis.ResizeObserver
    const observers: ResizeObserverCallback[] = []
    class CapturingResizeObserver {
      callback: ResizeObserverCallback
      constructor(callback: ResizeObserverCallback) { this.callback = callback }
      observe(target: Element) {
        if (target !== group()) return
        observers.push(this.callback)
        // Simulate the browser's immediate initial observe() callback at 125%/150% DPI,
        // where contentRect.width can round 1px away from the integer clientWidth.
        this.callback([{ target, contentRect: { width: (target as HTMLElement).clientWidth + 0.6 } }] as unknown as ResizeObserverEntry[], this as unknown as ResizeObserver)
      }
      unobserve() {}
      disconnect() {}
    }
    try {
      globalThis.ResizeObserver = CapturingResizeObserver as unknown as typeof ResizeObserver
      await userEvent.click(toggle())
      await settled()
      await userEvent.click(toggle())
      expect(observers.length).toBeGreaterThan(0)
      expect(group()?.className).toContain('transition-[flex-grow]')
      expect(readerContent().style.width).toBe('780px')
      const observer = observers[observers.length - 1]
      // Subpixel jitter within 1px of the observer baseline must not cancel the glide.
      act(() => { observer([{ contentRect: { width: 1201.4 } }] as unknown as ResizeObserverEntry[], null as never) })
      expect(group()?.className).toContain('transition-[flex-grow]')
      expect(readerContent().style.width).toBe('780px')
      // A real width change interrupts the glide immediately.
      act(() => { observer([{ contentRect: { width: 900 } }] as unknown as ResizeObserverEntry[], null as never) })
      expect(group()?.className).not.toContain('transition-[flex-grow]')
      expect(readerContent().style.width).toBe('')
    } finally {
      globalThis.ResizeObserver = OriginalResizeObserver
    }
  })

  it('drops a fold in flight when the split gives way to Now or Contacts', async () => {
    pinSplitWidths({ group: 1200, list: 420, reader: 780 })
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')

    await userEvent.click(nav().getByRole('button', { name: '此刻' }))
    await userEvent.click(nav().getByRole('button', { name: '收件箱' }))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(group()?.className).not.toContain('transition-[flex-grow]')
    expect(readerPanel().className).not.toContain('overflow-hidden!')

    await userEvent.click(toggle())
    await settled()
    await userEvent.click(toggle())
    expect(group()?.className).toContain('transition-[flex-grow]')
    await userEvent.click(nav().getByRole('button', { name: '联系人' }))
    await userEvent.click(nav().getByRole('button', { name: '收件箱' }))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(group()?.className).not.toContain('transition-[flex-grow]')
    expect(readerPanel().className).not.toContain('overflow-hidden!')
  })

})


describe('the folded reader survives a restart', () => {
  const toggle = () => screen.getByRole('button', { name: /^(收起|展开)邮件内容$/ })
  const savedLayout = (client: ReturnType<typeof setup>['client'], readerCollapsed: boolean) =>
    client.getSettings.mockResolvedValue({
      settings: { ...DEFAULT_SETTINGS, general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true }, layout: { ...DEFAULT_LAYOUT, readerCollapsed } }, effectiveLocale: 'zh-CN', revision: 0, stored: true, recovered: false,
    })

  it('starts folded when it was left folded, and shown by default', async () => {
    const folded = setup([email('one')])
    savedLayout(folded.client, true)
    render(withTitleBar(<Workbench client={folded.client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容')
    cleanup()

    const shown = setup([email('one')])
    render(withTitleBar(<Workbench client={shown.client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    expect(toggle()).toHaveAttribute('aria-label', '收起邮件内容')
  })

  it('saves the choice once things settle, not on every toggle, and carries the other widths along', async () => {
    const { client } = setup([email('one')])
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    for (let index = 0; index < 4; index += 1) await userEvent.click(toggle())
    await userEvent.click(toggle())
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '展开邮件内容'))
    expect(client.updateSettings).not.toHaveBeenCalled()
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledOnce(), { timeout: 2000 })
    expect(client.updateSettings).toHaveBeenCalledWith({ layout: { readerCollapsed: true } })
  })

  it('opening a message unfolds the reader and saves that too', async () => {
    const one = email('one')
    const { client } = setup([one])
    savedLayout(client, true)
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(rows()[0])
    await waitFor(() => expect(toggle()).toHaveAttribute('aria-label', '收起邮件内容'))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ layout: { readerCollapsed: false } }), { timeout: 2000 })
  })
})

describe('single-pane reading', () => {
  async function singlePane(client: ReturnType<typeof setup>['client'], startupView: 'inbox' | 'now' = 'inbox') {
    const snapshot = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...snapshot,
      settings: {
        ...snapshot.settings,
        general: { ...snapshot.settings.general, startupView },
        layout: { ...snapshot.settings.layout, readingMode: 'single', readerCollapsed: true },
      },
    })
    render(withTitleBar(<Workbench client={client} />))
  }

  it('returns to the same filtered list with its scroll position and row focus', async () => {
    const item = email('one', { bodyState: 'ready' })
    const { client } = setup([item])
    const user = userEvent.setup()
    await singlePane(client)
    const list = await screen.findByRole('list', { name: '邮件列表' })
    expect(screen.queryByRole('button', { name: /^(收起|展开)邮件内容$/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('heading', { name: '未选择邮件' })).not.toBeInTheDocument()

    await selectUnreadFilter(user)
    const row = within(list).getByRole('button', { name: /邮件 one/ })
    const viewport = list.closest('[data-slot="scroll-area-viewport"]')!
    viewport.scrollTop = 80
    await user.click(row)
    expect(await screen.findByRole('heading', { name: item.subject })).toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()
    expect(list.closest('[inert]')).toBeInTheDocument()
    const back = screen.getByRole('button', { name: '返回邮件列表' })
    expect(back).toHaveFocus()

    await user.click(back)
    expect(screen.getByRole('list', { name: '邮件列表' })).toBe(list)
    expect(screen.getByRole('button', { name: '筛选：仅看未读' })).toBeInTheDocument()
    expect(viewport.scrollTop).toBe(80)
    await waitFor(() => expect(row).toHaveFocus())

    await user.keyboard('{Enter}')
    expect(await screen.findByRole('heading', { name: item.subject })).toBeInTheDocument()
    await user.keyboard('{Escape}')
    expect(await screen.findByRole('list', { name: '邮件列表' })).toBe(list)
    expect(screen.queryByRole('heading', { name: item.subject })).not.toBeInTheDocument()
    // Writing immediately when the window closes would expose any queued layout change.
    await act(async () => { fireEvent(window, new Event('pagehide')) })
    expect(client.updateSettings).not.toHaveBeenCalled()
  })

  it('opens a search result in the reader and returns to the search results', async () => {
    const item = email('one', { subject: '季度周报', bodyState: 'ready' })
    const { client } = setup([item])
    const user = userEvent.setup()
    await singlePane(client)
    await screen.findByRole('list', { name: '邮件列表' })
    await user.click(screen.getByRole('button', { name: '搜索邮件' }))
    await user.type(await screen.findByRole('combobox'), '季度周报')
    await user.click(await screen.findByRole('option', { name: /发件人\s*季度周报/ }))

    expect(await screen.findByRole('heading', { name: item.subject })).toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '返回邮件列表' }))
    expect(await screen.findByRole('list', { name: '邮件列表' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('季度周报')
  })

  it('opens a single-message notification even when Now is the startup page', async () => {
    const item = email('one', { bodyState: 'ready' })
    const { client } = setup([item])
    let open: (request: { accountId: string; emailId: string | null }) => void = () => undefined
    client.onNotificationOpen.mockImplementation((listener) => { open = listener; return () => undefined })
    await singlePane(client, 'now')
    const now = await screen.findByRole('button', { name: '此刻' })
    await waitFor(() => expect(now).toHaveAttribute('data-active'))

    act(() => open({ accountId: account.id, emailId: item.id }))
    expect(await screen.findByRole('heading', { name: item.subject })).toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '返回邮件列表' }))
    expect(await screen.findByRole('list', { name: '邮件列表' })).toBeInTheDocument()
  })

  it('shows replied and forwarded status in the single-message reader and switches to conversation view', async () => {
    const first = email('first', { subject: '项目进度', bodyState: 'ready', isRead: true, isReplied: true })
    const second = email('second', { subject: 'Re: 项目进度', bodyState: 'ready', isRead: true })
    const forwarded = email('fwd', { subject: '转发资料', bodyState: 'ready', isRead: true, isForwarded: true })
    const { client } = setup([first, forwarded])
    client.getEmail.mockImplementation(async (id) => ({
      ...detail(id === first.id ? first : id === forwarded.id ? forwarded : second),
      to: [{ name: null, address: 'lin@example.com' }],
    }))
    client.getConversation.mockImplementation(async (id) => ({
      messages: id === first.id ? [first, second] : [forwarded],
      possiblyIncomplete: false,
    }))
    const user = userEvent.setup()
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })

    // Open replied message (starts in conversation mode because it has 2 messages); switch to single view.
    await user.click(rows()[0])
    await user.click(await screen.findByRole('tab', { name: '单封' }))
    const status = await screen.findByText('你已回复此邮件')
    expect(status.closest('[data-slot="reader-response-status"]')).toBeInTheDocument()

    // Clicking "查看对话" switches back to conversation mode where compact header markers replace the status line.
    await user.click(screen.getByRole('button', { name: '查看对话' }))
    await waitFor(() => {
      expect(screen.getByRole('tab', { name: '对话' })).toHaveAttribute('aria-selected', 'true')
    })
    expect(document.querySelector('[data-slot="reader-response-status"]')).toBeNull()

    // Opening a standalone forwarded message shows the forwarded status without a conversation jump button.
    await user.click(rows()[1])
    expect(await screen.findByText('你已转发此邮件')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '查看对话' })).not.toBeInTheDocument()
  })
})
