import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster, toast } from '@/components/ui/toast'
import { i18n } from '@/i18n'
import { TooltipProvider } from '@/components/ui/tooltip'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Workbench } from '@/features/mail/workbench'
import type { Draft, DraftChanged, DraftSummary, EmailDetail, EmailSummary, Folder, OutboxChanged, OutboxItem } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { withTitleBar } from '@/test/title-bar'
import { OutboxDetail } from './compose-details'

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))

const account = exampleAccount()
const inbox: Folder = { id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 1, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 }
const mail: EmailSummary = {
  senderGroup: null,
  id: 'mail-1', accountId: account.id, folderId: 'inbox', subject: '季度计划', from: { name: '陈晓', address: 'chen@example.com' }, preview: '',
  receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false,
}
const detail: EmailDetail = { summary: mail, to: [], cc: [], replyTo: [], body: { text: '正文', hasHtml: false, truncated: false, remoteImagesBlocked: 0 }, receivedAs: null, bodyFailure: null, attachments: [] }

function draft(id = '3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b'): Draft {
  return { id, accountId: account.id, senderAddress: null, kind: 'new', origin: 'user', sourceEmailId: null, to: [{ name: null, address: 'li@example.org' }], cc: [], bcc: [], subject: '草稿主题', bodyHtml: '<p>草稿正文</p>', bodyText: '草稿正文', inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null, createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z', revision: 2, attachments: [] }
}
const summary = (d: Draft): DraftSummary => ({ id: d.id, accountId: d.accountId, senderAddress: null, kind: d.kind, origin: d.origin, sourceEmailId: null, to: d.to, subject: d.subject, preview: d.bodyText, updatedAt: d.updatedAt, revision: d.revision })

function item(overrides: Partial<OutboxItem> = {}): OutboxItem {
  return {
    id: 'out-1', draftId: 'draft-1', accountId: account.id, senderEmailAddress: account.emailAddress, messageId: '<m@x>', subject: '外发邮件', recipients: ['li@example.org'], recipientCount: 1,
    state: 'queued', notBefore: '2026-10-23T12:00:10.000Z', scheduledAt: null, dataStartedAt: null, attempts: 0, nextAttemptAt: null, firstQueuedAt: '2026-10-23T12:00:00.000Z',
    error: null, acceptedAt: null, serverReply: null, serverCopyMessageId: null, copyStatus: 'notNeeded', copyError: null, resolution: null, supersededBy: null, createdAt: '2026-10-23T12:00:00.000Z', updatedAt: '2026-10-23T12:00:00.000Z', ...overrides,
  }
}

const second = exampleAccount({ id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', displayName: '个人邮箱', emailAddress: 'me@example.com', mailboxSourceId: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc' })
const secondInbox: Folder = { ...inbox, id: 'inbox-2', accountId: second.id }
const secondMail: EmailSummary = { ...mail, id: 'mail-2', accountId: second.id, folderId: 'inbox-2', subject: '周末安排' }

function setup(options: { drafts?: Draft[]; outbox?: OutboxItem[]; defaultAccountId?: string; twoAccounts?: boolean } = {}) {
  const client = testClient(options.twoAccounts ? [account, second] : [account])
  if (options.defaultAccountId) {
    const base = client.getSettings.getMockImplementation()!
    const fixed = options.defaultAccountId
    client.getSettings.mockImplementation(async () => {
      const snapshot = await base()
      return { ...snapshot, settings: { ...snapshot.settings, compose: { ...snapshot.settings.compose, defaultAccountId: fixed } } }
    })
  }
  client.listFolders.mockResolvedValue([inbox])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
  client.listEmails.mockResolvedValue({ items: [mail], nextCursor: null, coverage: { headersComplete: true, bodiesComplete: true, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } })
  client.getEmail.mockResolvedValue(detail)
  const drafts = options.drafts ?? []
  const outbox = { current: options.outbox ?? [] }
  client.listDrafts.mockImplementation(async () => drafts.map(summary))
  client.getDraft.mockImplementation(async (id) => drafts.find((d) => d.id === id) ?? draft(id))
  client.listOutbox.mockImplementation(async () => structuredClone(outbox.current))
  client.createDraft.mockResolvedValue(draft('11111111-1111-4111-8111-111111111111'))
  client.createDraftFrom.mockResolvedValue(draft('22222222-2222-4222-8222-222222222222'))
  const draftListeners = new Set<(change: DraftChanged) => void>()
  client.onDrafts.mockImplementation((listener) => { draftListeners.add(listener); return () => { draftListeners.delete(listener) } })
  const listeners: {
    outbox: (change: OutboxChanged) => void
    open: (request: { accountId: string; emailId: string | null; outboxId?: string | null }) => void
  } = { outbox: () => undefined, open: () => undefined }
  client.onOutbox.mockImplementation((listener) => { listeners.outbox = listener; return () => undefined })
  client.onNotificationOpen.mockImplementation((listener) => { listeners.open = listener; return () => undefined })
  if (options.twoAccounts) {
    client.listFolders.mockResolvedValue([inbox, secondInbox])
    client.listSyncStates.mockResolvedValue([
      exampleSyncState({ folders: [exampleFolderSyncState('inbox')] }),
      exampleSyncState({ accountId: second.id, mailboxSourceId: second.mailboxSourceId, folders: [exampleFolderSyncState('inbox-2')] }),
    ])
    client.listEmails.mockResolvedValue({ items: [secondMail, mail], nextCursor: null, coverage: { headersComplete: true, bodiesComplete: true, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } })
    client.getEmail.mockImplementation(async (id) => id === secondMail.id ? { ...detail, summary: secondMail } : detail)
  }
  render(withTitleBar(<TooltipProvider><Toaster /><Workbench client={client} /></TooltipProvider>))
  return { client, listeners, outbox, drafts, emitDraft: (change: DraftChanged) => draftListeners.forEach((listener) => listener(change)) }
}

/** The island's rows; navigation items are list items too. */
const rows = (label: string) => within(screen.getByRole('list', { name: label })).getAllByRole('listitem')
const row = async (label: string) => (await screen.findByRole('list', { name: label }) && rows(label)[0])
afterEach(() => vi.restoreAllMocks())

describe('compose entry points', () => {
  it('"写邮件" in the navigation creates a draft for the context account and opens its window', async () => {
    const { client } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '写邮件' }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111', true))
    // The unified inbox is not one account, so the host's default applies.
    expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: null, to: [], subject: '', bodyHtml: '' }))
  })

  it('uses the account of the folder being viewed', async () => {
    const { client } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    // One account: the sidebar's 收件箱 is the view across accounts, so open the folder itself.
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: `${account.displayName} · 收件箱` }))
    await screen.findByRole('heading', { name: '收件箱' })
    await userEvent.click(screen.getByRole('button', { name: '写邮件' }))
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: account.id })))
  })

  it('with no fixed sender, writes from the account of the message open in the unified inbox', async () => {
    const { client } = setup({ twoAccounts: true })
    await userEvent.click(await row('邮件列表'))
    await screen.findByRole('heading', { level: 2, name: '周末安排' })
    await userEvent.click(screen.getByRole('button', { name: '写邮件' }))
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: second.id })))
  })

  it('a fixed sender wins over the open message in the unified inbox', async () => {
    const { client } = setup({ twoAccounts: true, defaultAccountId: account.id })
    await userEvent.click(await row('邮件列表'))
    await screen.findByRole('heading', { level: 2, name: '周末安排' })
    await userEvent.click(screen.getByRole('button', { name: '写邮件' }))
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: null })))
  })

  it('Cmd+N does the same', async () => {
    const { client } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.keyboard('{Meta>}n{/Meta}')
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledTimes(1))
    await userEvent.keyboard('{Control>}n{/Control}')
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledTimes(2))
  })

  it('the command palette offers 写邮件', async () => {
    const { client } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    await userEvent.click(await screen.findByRole('option', { name: '写邮件' }))
    await waitFor(() => expect(client.createDraft).toHaveBeenCalled())
    await waitFor(() => expect(client.openComposer).toHaveBeenCalled())
  })

  it.each([['回复', 'reply'], ['全部回复', 'replyAll'], ['转发', 'forward']] as const)('the reader button %s creates a %s draft from the open message', async (label, kind) => {
    const { client } = setup()
    await userEvent.click(await row('邮件列表'))
    await screen.findByRole('heading', { level: 2, name: '季度计划' })
    await userEvent.click(screen.getByRole('button', { name: label }))
    await waitFor(() => expect(client.createDraftFrom).toHaveBeenCalledWith({ emailId: 'mail-1', kind, clientMutationId: expect.any(String) }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('22222222-2222-4222-8222-222222222222', true))
  })

  it('the reader more menu edits the open message as a brand-new mail', async () => {
    const { client } = setup()
    await userEvent.click(await row('邮件列表'))
    await screen.findByRole('heading', { level: 2, name: '季度计划' })
    await screen.findByText('正文')
    const toolbar = screen.getByRole('toolbar', { name: '邮件操作' })
    // jsdom has no layout, so pointerdown is claimed by the panel resize handle;
    // fireEvent.click opens Base UI menus (see workbench-conversation.test.tsx).
    fireEvent.click(within(toolbar).getByRole('button', { name: '更多操作' }))
    await userEvent.click(await screen.findByRole('menuitem', { name: '再次编辑' }))
    await waitFor(() => expect(client.createDraftFrom).toHaveBeenCalledWith({ emailId: 'mail-1', kind: 'new', clientMutationId: expect.any(String) }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('22222222-2222-4222-8222-222222222222', true))
  })

  it('fetches the body and retries once when the core says bodyNotCached', async () => {
    const { client } = setup()
    client.createDraftFrom.mockRejectedValueOnce(new MailxClientError({ code: 'bodyNotCached', message: 'x', field: null }))
    client.fetchBody.mockResolvedValue(detail)
    await userEvent.click(await row('邮件列表'))
    await screen.findByRole('heading', { level: 2, name: '季度计划' })
    await userEvent.click(screen.getByRole('button', { name: '回复' }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('22222222-2222-4222-8222-222222222222', true))
    expect(client.fetchBody).toHaveBeenCalledWith('mail-1')
    expect(client.createDraftFrom).toHaveBeenCalledTimes(2)
    // The retry reuses the mutation id, so a landed first attempt cannot make two drafts.
    expect(client.createDraftFrom.mock.calls[0][0].clientMutationId).toBe(client.createDraftFrom.mock.calls[1][0].clientMutationId)
  })

  it('says so when the body cannot be fetched', async () => {
    const { client } = setup()
    client.createDraftFrom.mockRejectedValue(new MailxClientError({ code: 'bodyNotCached', message: 'x', field: null }))
    client.fetchBody.mockRejectedValue(new MailxClientError({ code: 'storageUnavailable', message: '网络错误', field: null }))
    await userEvent.click(await row('邮件列表'))
    await screen.findByRole('heading', { level: 2, name: '季度计划' })
    await userEvent.click(screen.getByRole('button', { name: '回复' }))
    expect((await screen.findAllByText('无法打开写信窗口')).length).toBeGreaterThan(0)
    expect(client.openComposer).not.toHaveBeenCalled()
  })
})

describe('drafts and outbox navigation', () => {
  it('always lists 草稿 without a standing number, and hides 发件箱 while nothing is unfinished', async () => {
    setup({ drafts: [draft()] })
    await screen.findByRole('list', { name: '邮件列表' })
    // The count is in the row's tooltip, not a badge that never clears itself.
    await waitFor(() => expect(screen.getByRole('button', { name: '草稿' })).toHaveAttribute('title', '草稿 · 1 份草稿'))
    expect(screen.getByRole('button', { name: '草稿' }).closest('li')).not.toHaveTextContent('1')
    expect(screen.queryByRole('button', { name: '发件箱' })).not.toBeInTheDocument()
  })

  it('shows 发件箱 with its count once something is queued, sending, failed or unknown', async () => {
    setup({ outbox: [item(), item({ id: 'out-2', draftId: 'draft-2', state: 'failed' })] })
    const outbox = await screen.findByRole('button', { name: '发件箱' })
    expect(within(outbox.closest('li')!).getByLabelText('2 封未完成的邮件')).toHaveTextContent('2')
  })

  it('marks only drafts created via MCP in the list', async () => {
    const mcp = { ...draft('33333333-3333-4333-8333-333333333333'), origin: 'mcp' as const, subject: '代理草稿' }
    setup({ drafts: [draft(), mcp] })
    await userEvent.click((await screen.findAllByRole('button', { name: '草稿' }))[0])
    await screen.findByRole('list', { name: '草稿列表' })
    const items = rows('草稿列表')
    expect(items).toHaveLength(2)
    const marked = items.filter((item) => within(item).queryByText('由 MCP 创建'))
    expect(marked).toHaveLength(1)
    expect(marked[0]).toHaveTextContent('代理草稿')
  })

  it('marks only drafts created by the built-in AI with 由 AI 创建', async () => {
    const ai = { ...draft('44444444-4444-4444-8444-444444444444'), origin: 'ai' as const, subject: 'AI 草稿' }
    setup({ drafts: [draft(), ai] })
    await userEvent.click((await screen.findAllByRole('button', { name: '草稿' }))[0])
    await screen.findByRole('list', { name: '草稿列表' })
    const items = rows('草稿列表')
    expect(items).toHaveLength(2)
    const marked = items.filter((item) => within(item).queryByText('由 AI 创建'))
    expect(marked).toHaveLength(1)
    expect(marked[0]).toHaveTextContent('AI 草稿')
    expect(items.filter((item) => within(item).queryByText('由 MCP 创建'))).toHaveLength(0)
  })

  it('lists drafts in the island and shows a preview with 继续编辑 and 删除', async () => {
    const d = draft()
    const { client } = setup({ drafts: [d] })
    await userEvent.click((await screen.findAllByRole('button', { name: '草稿' }))[0])
    const draftRow = await row('草稿列表')
    expect(draftRow).toHaveTextContent('草稿主题')
    await userEvent.click(draftRow)
    expect(await screen.findByRole('heading', { level: 2, name: '草稿主题' })).toBeInTheDocument()
    expect(await within(screen.getByRole('article')).findByTitle('邮件 HTML 正文')).toHaveAttribute('sandbox', 'allow-scripts')
    expect(client.prepareDraftBody).toHaveBeenCalledWith(d.id, d.revision)
    const edit = screen.getByRole('button', { name: '继续编辑' })
    for (let i = 0; i < 40 && document.activeElement !== edit; i++) await userEvent.tab()
    expect(await screen.findByText('继续编辑')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '继续编辑' }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith(d.id, false))

    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteDraft).toHaveBeenCalledWith(d.id))
  })

  it('clears the selection instead of showing 已不存在 when the selected draft is deleted', async () => {
    const d = draft()
    const { drafts, emitDraft } = setup({ drafts: [d] })
    await userEvent.click((await screen.findAllByRole('button', { name: '草稿' }))[0])
    await userEvent.click(await row('草稿列表'))
    await screen.findByRole('heading', { level: 2, name: '草稿主题' })
    drafts.splice(0)
    act(() => emitDraft({ draftId: d.id, accountId: account.id, change: 'deleted' }))
    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '草稿主题' })).not.toBeInTheDocument())
    expect(screen.queryByText('这份草稿已不存在')).not.toBeInTheDocument()
  })
})

async function openOutbox(entry: OutboxItem) {
  const ctx = setup({ outbox: [entry] })
  await userEvent.click(await screen.findByRole('button', { name: '发件箱' }))
  await userEvent.click(await row('发件箱列表'))
  await screen.findByRole('heading', { level: 2, name: entry.subject })
  return ctx
}

describe('outbox items', () => {
  it.each([
    ['notNeeded', 'MailX 未保存到服务器'],
    ['pending', '正在保存'],
    ['written', '已保存'],
  ] as const)('accepted: shows the %s copy state', async (copyStatus, label) => {
    await openOutbox(item({ state: 'accepted', copyStatus }))
    expect(await row('发件箱列表')).toHaveTextContent('已发送')
    expect(await row('发件箱列表')).toHaveTextContent(label)
    expect(screen.getByRole('region', { name: '已发送副本' })).toHaveTextContent(label)
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })

  it('retries a failed copy from the main window and refreshes after a background change', async () => {
    const entry = item({ state: 'accepted', copyStatus: 'failed', copyError: 'noFolder' })
    const { client, outbox } = await openOutbox(entry)
    const copy = screen.getByRole('region', { name: '已发送副本' })
    expect(copy).toHaveTextContent('保存失败')
    expect(copy).toHaveTextContent('没有找到已发送文件夹')
    client.retrySentCopy.mockImplementation(async () => {
      const pending = item({ state: 'accepted', copyStatus: 'pending' })
      outbox.current = [pending]
      return pending
    })
    await userEvent.click(within(copy).getByRole('button', { name: '重试' }))
    expect(client.retrySentCopy).toHaveBeenCalledWith(entry.id)
    expect(client.retryOutboxNow).not.toHaveBeenCalled()
    await waitFor(() => expect(copy).toHaveTextContent('正在保存'))
    expect(within(copy).queryByRole('button')).not.toBeInTheDocument()

    outbox.current = []
    const onCopies = client.onSentCopiesChanged.mock.lastCall![0]
    await act(async () => onCopies({ accountId: account.id }))
    expect(await screen.findByRole('heading', { name: '收件箱' })).toBeInTheDocument()
  })

  it('shows the copy error without a retry button when rendered without the main-window action', () => {
    const failed = item({ state: 'accepted', copyStatus: 'failed', copyError: 'sourceChanged' })
    render(<OutboxDetail client={testClient([account])} item={failed} accounts={[account]} onEdit={vi.fn()} />)
    expect(screen.getByText('账号的收信来源已更换。')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()
  })

  it('queued: 撤销 cancels and reopens the composer; 立即重试 only when a retry is scheduled', async () => {
    const { client } = await openOutbox(item())
    client.cancelOutbox.mockResolvedValue(item({ state: 'canceled' }))
    expect(screen.queryByRole('button', { name: '立即重试' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(client.cancelOutbox).toHaveBeenCalledWith('out-1'))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('draft-1', false))
  })

  it('queued with a scheduled retry offers 立即重试', async () => {
    const { client } = await openOutbox(item({ attempts: 1, nextAttemptAt: '2026-10-23T12:00:30.000Z', error: { reason: 'connect', smtpCode: null, text: null, rejected: [] } }))
    client.retryOutboxNow.mockResolvedValue(item())
    expect(screen.getByText(/无法连接发信服务器/)).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '立即重试' }))
    await waitFor(() => expect(client.retryOutboxNow).toHaveBeenCalledWith('out-1'))
  })

  it('queued but held for sign-in shows why in the list and the detail instead of a send time', async () => {
    const reason = '邮箱登录已过期，请在账号设置中重新登录，之后会自动继续发送'
    await openOutbox(item({
      scheduledAt: '2026-10-23T12:00:10.000Z',
      error: { reason: 'authorizationRequired', smtpCode: null, text: null, rejected: [] },
    }))
    const listed = screen.getByTitle(reason)
    expect(listed).toHaveTextContent('等待发送')
    expect(listed).toHaveClass('text-amber-600')
    expect(screen.getByText(reason)).toBeInTheDocument()
    expect(screen.queryByText(/预计发送时间|将在 .* 自动发出/)).not.toBeInTheDocument()
    expect(screen.queryByText('定时发送')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '立即发送' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '立即重试' })).not.toBeInTheDocument()
  })

  it('failed: shows rejected recipients and the Chinese reason, and 编辑并重新发送 opens the draft', async () => {
    const { client } = await openOutbox(item({
      state: 'failed', attempts: 1,
      error: { reason: 'recipientsRejected', smtpCode: 550, text: null, rejected: [{ address: 'bad@example.org', code: 550, text: 'no such user' }] },
    }))
    expect(screen.getByText('服务器拒绝了部分收件人，邮件没有发出')).toBeInTheDocument()
    const list = screen.getByRole('list', { name: '被拒绝的收件人' })
    expect(list).toHaveTextContent('bad@example.org')
    expect(list).toHaveTextContent('no such user')
    await userEvent.click(screen.getByRole('button', { name: '编辑并重新发送' }))
    expect(client.openComposer).toHaveBeenCalledWith('draft-1', false)
  })

  it('failed: 删除 asks first, then deletes the item with its draft', async () => {
    const { client, outbox } = await openOutbox(item({ state: 'failed', attempts: 1, error: { reason: 'permanent', smtpCode: 554, text: 'nope', rejected: [] } }))
    client.deleteFailedOutbox.mockImplementation(async () => { outbox.current = [] })
    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('邮件和它的草稿都会从这台电脑上删除')
    expect(client.deleteFailedOutbox).not.toHaveBeenCalled()
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteFailedOutbox).toHaveBeenCalledWith('out-1'))
    // The outbox empties and closes once its last item is gone.
    expect(await screen.findByRole('heading', { name: '收件箱' })).toBeInTheDocument()
  })

  it('failed without a draft: 删除 still works and says only the message goes', async () => {
    const { client } = await openOutbox(item({ state: 'failed', draftId: null, attempts: 1, error: { reason: 'permanent', smtpCode: 554, text: 'nope', rejected: [] } }))
    client.deleteFailedOutbox.mockResolvedValue(undefined)
    expect(screen.getByRole('button', { name: '编辑并重新发送' })).toBeDisabled()
    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('这封邮件会从发件箱删除')
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteFailedOutbox).toHaveBeenCalledWith('out-1'))
  })

  it('a deleted draft refreshes the outbox, which may have held its failed send', async () => {
    const { client, emitDraft, outbox } = await openOutbox(item({ state: 'failed', attempts: 1, error: { reason: 'permanent', smtpCode: 554, text: 'nope', rejected: [] } }))
    const before = client.listOutbox.mock.calls.length
    outbox.current = []
    await act(async () => emitDraft({ draftId: 'draft-1', accountId: account.id, change: 'deleted' }))
    await waitFor(() => expect(client.listOutbox.mock.calls.length).toBeGreaterThan(before))
    expect(await screen.findByRole('heading', { name: '收件箱' })).toBeInTheDocument()
  })

  it('unknown: explains, marks as sent directly, and confirms before a resend', async () => {
    const { client } = await openOutbox(item({ state: 'unknown', error: { reason: 'unknown', smtpCode: null, text: 'connectionLost', rejected: [] } }))
    client.resolveUnknown.mockResolvedValue(item({ state: 'accepted' }))
    expect(screen.getByText('服务器可能已收到这封邮件')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '确认未发出，重新发送' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(client.resolveUnknown).not.toHaveBeenCalled()
    await userEvent.click(within(dialog).getByRole('button', { name: '取消' }))
    await waitFor(() => expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument())

    await userEvent.click(screen.getByRole('button', { name: '标记为已发出' }))
    await waitFor(() => expect(client.resolveUnknown).toHaveBeenCalledWith({ id: 'out-1', resolution: 'markSent', clientMutationId: expect.any(String) }))

    await userEvent.click(screen.getByRole('button', { name: '确认未发出，重新发送' }))
    await userEvent.click(within(await screen.findByRole('alertdialog')).getByRole('button', { name: '确认未发出，重新发送' }))
    await waitFor(() => expect(client.resolveUnknown).toHaveBeenLastCalledWith({ id: 'out-1', resolution: 'resend', clientMutationId: expect.any(String) }))
  })

  it('hides a failed item whose draft was sent again', async () => {
    setup({ outbox: [
      item({ id: 'old', state: 'failed', createdAt: '2026-10-23T11:00:00.000Z' }),
      item({ id: 'new', state: 'sending', createdAt: '2026-10-23T12:00:00.000Z' }),
    ] })
    await userEvent.click(await screen.findByRole('button', { name: '发件箱' }))
    await screen.findByRole('list', { name: '发件箱列表' })
    expect(rows('发件箱列表')).toHaveLength(1)
  })

  it('falls back to the inbox when the last unfinished item completes', async () => {
    const { listeners, outbox } = await openOutbox(item())
    outbox.current = []
    await act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'accepted', attempts: 1, nextAttemptAt: null, errorReason: null }))
    expect(await screen.findByRole('heading', { name: '收件箱' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '发件箱' })).not.toBeInTheDocument()
  })
})

describe('send toasts and notifications', () => {
  it('queued with an undo window: "将在 N 秒后发送" with 撤销, which cancels and reopens the composer', async () => {
    const { client, listeners } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    const now = Date.now()
    client.getOutbox.mockResolvedValue(item({ firstQueuedAt: new Date(now).toISOString(), notBefore: new Date(now + 10_000).toISOString() }))
    client.cancelOutbox.mockResolvedValue(item({ state: 'canceled' }))
    await act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'queued', attempts: 0, nextAttemptAt: null, errorReason: null }))
    expect((await screen.findAllByText('将在 10 秒后发送')).length).toBeGreaterThan(0)
    await userEvent.click((await screen.findAllByRole('button', { name: '撤销', hidden: true }))[0])
    await waitFor(() => expect(client.cancelOutbox).toHaveBeenCalledWith('out-1'))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('draft-1', false))
  })

  it('counts the undo window down by wall clock even while hovered and keeps its initial language', async () => {
    const { client, listeners } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-23T12:00:00.000Z'))
      client.getOutbox.mockResolvedValue(item({
        firstQueuedAt: '2026-10-23T12:00:00.000Z',
        notBefore: '2026-10-23T12:00:05.000Z',
      }))
      await act(async () => {
        listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'queued', attempts: 0, nextAttemptAt: null, errorReason: null })
        await Promise.resolve()
      })
      expect(screen.getAllByText('将在 5 秒后发送').length).toBeGreaterThan(0)

      fireEvent.mouseEnter(screen.getByLabelText('通知'))
      await act(async () => { await i18n.changeLanguage('en') })
      await act(async () => { await vi.advanceTimersByTimeAsync(1_100) })

      expect(screen.getAllByText('将在 4 秒后发送').length).toBeGreaterThan(0)
      expect(screen.queryByText('将在 5 秒后发送')).not.toBeInTheDocument()
      expect(screen.queryByText('Sending in 4 seconds')).not.toBeInTheDocument()
    } finally {
      act(() => toast.close())
      vi.useRealTimers()
    }
  })

  it('keeps a 60-second undo countdown active past 35 seconds', async () => {
    const { client, listeners } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    vi.useFakeTimers()
    try {
      vi.setSystemTime(new Date('2026-10-23T12:00:00.000Z'))
      client.getOutbox.mockResolvedValue(item({
        firstQueuedAt: '2026-10-23T12:00:00.000Z',
        notBefore: '2026-10-23T12:01:00.000Z',
      }))
      await act(async () => {
        listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'queued', attempts: 0, nextAttemptAt: null, errorReason: null })
        await Promise.resolve()
      })
      expect(screen.getAllByText('将在 60 秒后发送').length).toBeGreaterThan(0)

      await act(async () => { await vi.advanceTimersByTimeAsync(35_100) })

      expect(screen.getAllByText('将在 25 秒后发送').length).toBeGreaterThan(0)
      expect(screen.getAllByRole('button', { name: '撤销', hidden: true }).length).toBeGreaterThan(0)
    } finally {
      act(() => toast.close())
      vi.useRealTimers()
    }
  })

  it('ignores a stale getOutbox response when a newer outbox event arrives first', async () => {
    const { client, listeners } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    let resolveQueued!: (value: OutboxItem) => void
    client.getOutbox.mockImplementation(() => new Promise((resolve) => { resolveQueued = resolve }))
    const now = Date.now()
    await act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'queued', attempts: 0, nextAttemptAt: null, errorReason: null }))
    await act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'sending', attempts: 1, nextAttemptAt: null, errorReason: null }))
    await act(async () => {
      resolveQueued(item({ firstQueuedAt: new Date(now).toISOString(), notBefore: new Date(now + 10_000).toISOString() }))
      await Promise.resolve()
    })
    expect(screen.queryByText(/将在 \d+ 秒后发送/)).not.toBeInTheDocument()
    expect(screen.getAllByText('正在发送…').length).toBeGreaterThan(0)
  })

  it('says it cannot undo once sending has started', async () => {
    const { client, listeners } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    const now = Date.now()
    client.getOutbox.mockResolvedValue(item({ firstQueuedAt: new Date(now).toISOString(), notBefore: new Date(now + 10_000).toISOString() }))
    client.cancelOutbox.mockRejectedValue(new MailxClientError({ code: 'alreadySending', message: 'x', field: null }))
    await act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state: 'queued', attempts: 0, nextAttemptAt: null, errorReason: null }))
    await userEvent.click((await screen.findAllByRole('button', { name: '撤销', hidden: true }))[0])
    expect((await screen.findAllByText('已开始发送，无法撤销')).length).toBeGreaterThan(0)
    expect(client.openComposer).not.toHaveBeenCalled()
  })

  it('announces sending, sent, failed and unknown; failures link to the outbox item', async () => {
    const { listeners, outbox } = setup({ outbox: [item({ state: 'failed' })] })
    await screen.findByRole('list', { name: '邮件列表' })
    const emit = (state: OutboxChanged['state'], errorReason: string | null = null) =>
      act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-1', draftId: 'draft-1', state, attempts: 1, nextAttemptAt: null, errorReason }))
    await emit('sending')
    expect((await screen.findAllByText('正在发送…')).length).toBeGreaterThan(0)
    await emit('accepted')
    expect((await screen.findAllByText('已发送')).length).toBeGreaterThan(0)
    await emit('failed', 'authRejected')
    expect((await screen.findAllByText(/发送失败：发信服务器拒绝了账号登录/)).length).toBeGreaterThan(0)
    await userEvent.click((await screen.findAllByRole('button', { name: '查看', hidden: true }))[0])
    expect(await screen.findByRole('heading', { name: '发件箱' })).toBeInTheDocument()
    expect(outbox.current).toHaveLength(1)
    await emit('unknown')
    expect((await screen.findAllByText('可能已发送，需要确认')).length).toBeGreaterThan(0)
  })

  it('selects the outbox item named by a clicked notification', async () => {
    const { listeners } = setup({ outbox: [item({ id: 'out-9', subject: '通知里的邮件', state: 'failed' })] })
    await screen.findByRole('list', { name: '邮件列表' })
    await act(async () => listeners.open({ accountId: account.id, emailId: null, outboxId: 'out-9' }))
    expect(await screen.findByRole('heading', { level: 2, name: '通知里的邮件' })).toBeInTheDocument()
    expect(rows('发件箱列表')[0]).toHaveAttribute('aria-current', 'true')
  })

  it('queued scheduled item shows scheduled toast with 查看 instead of undo countdown', async () => {
    const { client, listeners, outbox } = setup()
    await screen.findByRole('list', { name: '邮件列表' })
    const scheduledTime = new Date(Date.now() + 2 * 3_600_000).toISOString()
    const scheduled = item({ id: 'out-sched', scheduledAt: scheduledTime, notBefore: scheduledTime })
    outbox.current = [scheduled]
    client.getOutbox.mockResolvedValue(scheduled)
    await act(async () => listeners.outbox({ accountId: account.id, outboxId: 'out-sched', draftId: 'draft-1', state: 'queued', attempts: 0, nextAttemptAt: null, errorReason: null }))
    expect((await screen.findAllByText(/已安排在 .+ 发送/)).length).toBeGreaterThan(0)
    expect(screen.queryByRole('button', { name: '撤销' })).not.toBeInTheDocument()
    await userEvent.click((await screen.findAllByRole('button', { name: '查看', hidden: true }))[0])
    expect(await screen.findByRole('heading', { name: '发件箱' })).toBeInTheDocument()
  })
})

describe('scheduled send in outbox', () => {
  const scheduledTime = '2026-12-20T09:00:00.000Z'
  const scheduledItem = (overrides: Partial<OutboxItem> = {}) => item({
    id: 'out-sched',
    subject: '定时周报',
    scheduledAt: scheduledTime,
    notBefore: scheduledTime,
    ...overrides,
  })

  it('keeps Outbox visible, displays scheduled label in list, and renders icon buttons for edit, cancel, send now, and delete', async () => {
    const { client, outbox } = setup({ outbox: [scheduledItem()] })
    const outboxNav = await screen.findByRole('button', { name: '发件箱' })
    await userEvent.click(outboxNav)
    const list = await screen.findByRole('list', { name: '发件箱列表' })
    expect(list).toHaveTextContent(/定时 · /)
    await userEvent.click(rows('发件箱列表')[0])

    expect(await screen.findByText(/将在 .+ 自动发出/)).toBeInTheDocument()

    // Send now
    client.sendOutboxNow.mockResolvedValue(scheduledItem({ scheduledAt: null }))
    await userEvent.click(screen.getByRole('button', { name: '立即发送' }))
    await waitFor(() => expect(client.sendOutboxNow).toHaveBeenCalledWith('out-sched'))

    // Cancel schedule (moves back to drafts without opening composer)
    client.cancelOutbox.mockResolvedValue(scheduledItem({ state: 'canceled' }))
    await userEvent.click(screen.getByRole('button', { name: '取消定时' }))
    await waitFor(() => expect(client.cancelOutbox).toHaveBeenCalledWith('out-sched'))
    expect(client.openComposer).not.toHaveBeenCalled()
    expect((await screen.findAllByText('已取消定时发送，邮件已移回草稿')).length).toBeGreaterThan(0)

    // Re-edit (cancels outbox and opens composer)
    await userEvent.click(screen.getByRole('button', { name: '重新编辑' }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith('draft-1', false))

    // Delete with confirmation
    client.deleteOutbox.mockImplementation(async () => { outbox.current = [] })
    await userEvent.click(screen.getByRole('button', { name: '删除' }))
    const dialog = await screen.findByRole('alertdialog')
    expect(dialog).toHaveTextContent('定时发送会被取消，邮件和它的草稿都会从这台电脑上删除')
    expect(client.deleteOutbox).not.toHaveBeenCalled()
    await userEvent.click(within(dialog).getByRole('button', { name: '删除' }))
    await waitFor(() => expect(client.deleteOutbox).toHaveBeenCalledWith('out-sched'))
    expect(await screen.findByRole('heading', { name: '收件箱' })).toBeInTheDocument()
  })

  it('hides 立即发送 and shows 立即重试 when a scheduled item enters retry backoff', async () => {
    const { client } = setup({
      outbox: [scheduledItem({
        attempts: 1,
        nextAttemptAt: '2026-12-20T09:05:00.000Z',
        error: { reason: 'connect', smtpCode: null, text: null, rejected: [] },
      })],
    })
    await userEvent.click(await screen.findByRole('button', { name: '发件箱' }))
    await screen.findByRole('list', { name: '发件箱列表' })
    await userEvent.click(rows('发件箱列表')[0])

    expect(screen.queryByRole('button', { name: '立即发送' })).not.toBeInTheDocument()
    client.retryOutboxNow.mockResolvedValue(scheduledItem())
    await userEvent.click(screen.getByRole('button', { name: '立即重试' }))
    await waitFor(() => expect(client.retryOutboxNow).toHaveBeenCalledWith('out-sched'))
  })
})
