import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { TooltipProvider } from '@/components/ui/tooltip'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Workbench } from '@/features/mail/workbench'
import type { ComposeOpenMode, Draft, DraftSummary, EmailDetail, EmailSummary, Folder } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'
import { withTitleBar } from '@/test/title-bar'
import { clampFloatingBounds, defaultFloatingBounds, resizeFloatingBounds } from './floating-composer-geometry'
import { flipComposeOpenMode, resolveComposeOpenMode } from './use-compose'

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))
vi.mock('@/features/composer/mail-body-editor', () => ({
  default: ({ value, onChange, readOnly }: { value: string; onChange: (html: string) => void; readOnly?: boolean }) => (
    <textarea aria-label="正文" value={value} disabled={readOnly} onChange={(event) => onChange(event.target.value)} />
  ),
}))

const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox',
  accountId: account.id,
  parentId: null,
  name: 'INBOX',
  role: 'inbox',
  selectable: true,
  countsKnown: true,
  unreadCount: 0,
  totalCount: 2,
  archivedCount: 0,
  origin: 'remote',
  archivedUnreadCount: 0,
}

function mail(id: string, subject: string): EmailSummary {
  return {
    senderGroup: null,
    id,
    accountId: account.id,
    folderId: 'inbox',
    subject,
    from: { name: '陈晓', address: 'chen@example.com' },
    preview: '',
    receivedAt: '2026-10-18T08:00:00.000Z',
    isRead: true,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    matchSnippet: null,
    to: { addresses: [], total: 0 },
    localOnly: false,
    archived: false,
  }
}

const mails = [mail('mail-1', '季度计划'), mail('mail-2', '周会纪要')]
const detail = (summary: EmailSummary): EmailDetail => ({
  summary,
  to: [],
  cc: [],
  replyTo: [],
  body: { text: '正文', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
  receivedAs: null,
  bodyFailure: null,
  attachments: [],
})

const NEW_ID = '11111111-1111-4111-8111-111111111111'
const REPLY_ID = '22222222-2222-4222-8222-222222222222'

function draft(id: string, overrides: Partial<Draft> = {}): Draft {
  return {
    id,
    accountId: account.id,
    senderAddress: null,
    kind: 'new',
    origin: 'user',
    sourceEmailId: null,
    to: [],
    cc: [],
    bcc: [],
    subject: '',
    bodyHtml: '',
    bodyText: '',
    inReplyTo: null,
    references: null,
    templateId: null,
    untouchedFingerprint: null,
    createdAt: '2026-10-23T00:00:00Z',
    updatedAt: '2026-10-23T00:00:00Z',
    revision: 1,
    attachments: [],
    ...overrides,
  }
}

const summary = (d: Draft): DraftSummary => ({
  id: d.id,
  accountId: d.accountId,
  senderAddress: null,
  kind: d.kind,
  origin: d.origin,
  sourceEmailId: null,
  to: d.to,
  subject: d.subject,
  preview: d.bodyText,
  updatedAt: d.updatedAt,
  revision: d.revision,
})

async function setup({ mode = 'floating', saved = [] }: { mode?: ComposeOpenMode; saved?: Draft[] } = {}) {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
  client.listEmails.mockResolvedValue({
    items: mails,
    nextCursor: null,
    coverage: { headersComplete: true, bodiesComplete: true, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false },
  })
  client.getEmail.mockImplementation(async (id) => detail(mails.find((row) => row.id === id)!))
  const drafts = new Map<string, Draft>(saved.map((row) => [row.id, row]))
  client.createDraft.mockImplementation(async () => {
    drafts.set(NEW_ID, draft(NEW_ID))
    return structuredClone(drafts.get(NEW_ID)!)
  })
  client.createDraftFrom.mockImplementation(async () => {
    drafts.set(REPLY_ID, draft(REPLY_ID, { kind: 'reply', to: [{ name: '陈晓', address: 'chen@example.com' }], subject: '回复：季度计划' }))
    return structuredClone(drafts.get(REPLY_ID)!)
  })
  client.listDrafts.mockImplementation(async () => [...drafts.values()].map(summary))
  client.getDraft.mockImplementation(async (id) => {
    const row = drafts.get(id)
    if (!row) throw new MailxClientError({ code: 'notFound', message: 'missing', field: null })
    return structuredClone(row)
  })
  client.updateDraft.mockImplementation(async (request) => {
    const row = drafts.get(request.id)!
    const next = {
      ...row,
      to: request.to,
      cc: request.cc,
      bcc: request.bcc,
      subject: request.subject,
      bodyHtml: request.bodyHtml,
      bodyText: request.bodyHtml.replace(/<[^>]+>/g, ''),
      revision: row.revision + 1,
    }
    drafts.set(request.id, next)
    return structuredClone(next)
  })
  client.deleteDraft.mockImplementation(async (id) => { drafts.delete(id) })
  await client.updateSettings({ compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: mode } })
  client.updateSettings.mockClear()
  const user = userEvent.setup()
  const view = render(withTitleBar(<TooltipProvider><Toaster /><Workbench client={client} /></TooltipProvider>))
  await screen.findByRole('list', { name: '邮件列表' })
  return { client, user, drafts, unmount: view.unmount }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
const composeButton = () => screen.getAllByRole('button', { name: '写邮件' })[0]
const floatingRoot = () => document.querySelector<HTMLElement>('[data-slot="floating-composer"]')
const shiftClick = (element: Element) => fireEvent.click(element, { shiftKey: true, detail: 1 })

async function typeInto(element: HTMLElement, text: string) {
  act(() => element.focus())
  await userEvent.keyboard(text)
}

afterEach(() => vi.restoreAllMocks())

describe('compose open mode resolution and Shift-click rules', () => {
  it('resolves Desktop and Web modes and flips per the cross-host rule', () => {
    expect(resolveComposeOpenMode('window', true)).toBe('window')
    expect(resolveComposeOpenMode('floating', true)).toBe('floating')
    expect(resolveComposeOpenMode('inline', true)).toBe('inline')
    expect(resolveComposeOpenMode('window', false)).toBe('floating')
    expect(resolveComposeOpenMode('floating', false)).toBe('floating')
    expect(resolveComposeOpenMode('inline', false)).toBe('inline')

    expect(flipComposeOpenMode('window', true)).toBe('floating')
    expect(flipComposeOpenMode('floating', true)).toBe('window')
    expect(flipComposeOpenMode('inline', true)).toBe('window')

    expect(flipComposeOpenMode('window', false)).toBe('inline')
    expect(flipComposeOpenMode('floating', false)).toBe('inline')
    expect(flipComposeOpenMode('inline', false)).toBe('floating')
  })

  it('clamps default, dragged and resized floating bounds within viewport', () => {
    const viewport = { width: 1280, height: 800 }
    const initial = defaultFloatingBounds(viewport, true)
    expect(initial).toEqual({ x: 700, y: 244, width: 560, height: 540 })

    expect(clampFloatingBounds({ x: -200, y: -50, width: 560, height: 540 }, viewport, true)).toEqual({
      x: 12,
      y: 36,
      width: 560,
      height: 540,
    })

    const grown = resizeFloatingBounds(initial, 'nw', -120, -80, viewport, true)
    expect(grown).toEqual({ x: 580, y: 164, width: 680, height: 620 })

    const shrunk = resizeFloatingBounds(initial, 'se', -500, -500, viewport, true)
    expect(shrunk.width).toBe(400)
    expect(shrunk.height).toBe(360)
  })
})

describe('floating composer in the workbench', () => {
  it('opens a non-modal floating composer while keeping the reader open across navigation', async () => {
    const { client, user } = await setup({ mode: 'floating' })
    await user.click(rows()[0])
    await screen.findByRole('heading', { level: 2, name: '季度计划' })

    await user.click(composeButton())
    const root = await waitFor(() => {
      const node = floatingRoot()
      expect(node).not.toBeNull()
      return node!
    })
    expect(client.openComposer).not.toHaveBeenCalled()
    expect(client.setInlineComposer).toHaveBeenLastCalledWith(NEW_ID)
    // Reading pane stays visible behind the floating card.
    expect(screen.getByRole('heading', { level: 2, name: '季度计划' })).toBeInTheDocument()

    await typeInto(within(root).getByRole('textbox', { name: '主题' }), '项目周报')
    expect(within(root).getByText('项目周报')).toBeInTheDocument()

    // Browsing another email and switching to Drafts keeps the floating composer open.
    await user.click(rows()[1])
    await screen.findByRole('heading', { level: 2, name: '周会纪要' })
    expect(floatingRoot()).not.toBeNull()
    expect(within(floatingRoot()!).getByRole('textbox', { name: '主题' })).toHaveValue('项目周报')

    await user.click(screen.getByRole('button', { name: /^草稿/ }))
    expect(floatingRoot()).not.toBeNull()
  })

  it('minimizes without losing draft content, restores, expands, drags, and pops out to a desktop window', async () => {
    const { client, user, drafts } = await setup({ mode: 'floating' })
    await user.click(composeButton())
    const root = await waitFor(() => {
      const node = floatingRoot()
      expect(node).not.toBeNull()
      return node!
    })
    await typeInto(within(root).getByRole('textbox', { name: '主题' }), '预算草案')

    // Drag header and verify left/top stay clamped inside viewport.
    const header = root.querySelector<HTMLElement>('[data-slot="floating-composer-header"]')!
    fireEvent.pointerDown(header, { button: 0, pointerId: 1, clientX: 600, clientY: 300 })
    fireEvent.pointerMove(window, { pointerId: 1, clientX: -500, clientY: -500 })
    fireEvent.pointerUp(window, { pointerId: 1 })
    expect(root.style.left).toBe('12px')
    expect(root.style.top).toBe('36px')

    // Expand and restore size.
    await user.click(within(root).getByRole('button', { name: '展开大窗' }))
    expect(root).toHaveAttribute('data-expanded', 'true')
    await user.click(within(root).getByRole('button', { name: '还原小窗' }))
    expect(root).not.toHaveAttribute('data-expanded')

    // Minimize keeps composer mounted & preserves input and host draft lock.
    await user.click(within(root).getByRole('button', { name: '最小化' }))
    expect(root).toHaveAttribute('data-minimized', 'true')
    expect(client.setInlineComposer).toHaveBeenLastCalledWith(NEW_ID)
    await user.click(within(root).getByRole('button', { name: '还原写信窗' }))
    expect(root).not.toHaveAttribute('data-minimized')
    expect(within(root).getByRole('textbox', { name: '主题' })).toHaveValue('预算草案')

    // Pop out to a standalone OS composer window.
    await user.click(within(root).getByRole('button', { name: '在新窗口中打开' }))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledWith(NEW_ID, true))
    expect(drafts.get(NEW_ID)?.subject).toBe('预算草案')
    await waitFor(() => expect(floatingRoot()).toBeNull())
  })

  it('Shift-click under window mode opens floating; Shift-click under floating opens a window', async () => {
    const first = await setup({ mode: 'window' })
    shiftClick(composeButton())
    await waitFor(() => expect(floatingRoot()).not.toBeNull())
    expect(first.client.openComposer).not.toHaveBeenCalled()
    await userEvent.click(within(floatingRoot()!).getByRole('button', { name: '关闭' }))
    await waitFor(() => expect(floatingRoot()).toBeNull())
    first.unmount()

    const second = await setup({ mode: 'floating' })
    shiftClick(composeButton())
    await waitFor(() => expect(second.client.openComposer).toHaveBeenCalledWith(NEW_ID, true))
    expect(floatingRoot()).toBeNull()
  })

  it('isolates single-key shortcuts and Escape inside the floating composer while keeping outside shortcuts working', async () => {
    const { client, user } = await setup({ mode: 'floating' })
    await user.click(rows()[0])
    await screen.findByRole('heading', { level: 2, name: '季度计划' })
    await user.click(composeButton())
    const root = await waitFor(() => {
      const node = floatingRoot()
      expect(node).not.toBeNull()
      return node!
    })

    // Focus a non-text button inside the floating composer: single-key shortcuts & Esc must not affect the open email behind it.
    act(() => within(root).getByRole('button', { name: '添加附件' }).focus())
    await user.keyboard('e#s{Escape}')
    expect(client.archiveEmails).not.toHaveBeenCalled()
    expect(client.deleteEmails).not.toHaveBeenCalled()
    expect(client.setFlag).not.toHaveBeenCalled()
    expect(floatingRoot()).not.toBeNull()
    expect(screen.getByRole('heading', { level: 2, name: '季度计划' })).toBeInTheDocument()

    // Focus back on the mail list: starring (`s`) works on the visible email behind the floating composer.
    const rowButton = within(rows()[0]).getAllByRole('button')[0]
    act(() => rowButton.focus())
    await user.keyboard('s')
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('mail-1', 'starred', true))
  })
})
