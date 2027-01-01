import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState, EmailDetail, EmailPage, EmailSummary, Folder, MailStateChanged } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ emailAddress: 'work@example.com' })
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 1, totalCount: 500, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

/** Five pages of 100 rows — the page size the workbench asks for. */
const mail: EmailSummary[] = Array.from({ length: 500 }, (_, index) => ({
  senderGroup: null,
  id: `m${index}`,
  accountId: account.id,
  folderId: inbox.id,
  subject: `主题 m${index}`,
  from: { name: '王芳', address: 'wang@example.com' },
  preview: `预览 m${index}`,
  receivedAt: new Date(Date.UTC(2026, 11, 25, 8, 0, 0) - index * 60_000).toISOString(),
  isRead: index !== 0,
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
}))

const detail = (summary: EmailSummary): EmailDetail => ({
  summary, to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, bodyFailure: null,
  body: { text: `正文 ${summary.id}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
})

const coverage = {
  headersComplete: true, bodiesComplete: false, indexedBodies: 0,
  syncedAfter: '2026-11-25', syncedBefore: null, windowCapped: false, historyReachedEnd: false,
}

describe('workbench — five loaded pages', () => {
  it('opens an unread message without calling listEmails again (loaded 5 pages)', async () => {
    const client = testClient([account])
    const existing = (id: string) => mail.find((item) => item.id === id)!
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockImplementation(async (query): Promise<EmailPage> => {
      const offset = query.cursor ? Number(query.cursor) : 0
      const limit = query.limit ?? 50
      const items = mail.slice(offset, offset + limit)
      return {
        items: structuredClone(items),
        nextCursor: offset + items.length < mail.length ? String(offset + items.length) : null,
        coverage,
      }
    })
    client.getEmail.mockImplementation(async (id) => detail(existing(id)))
    client.getConversation.mockImplementation(async (id) => ({ messages: [existing(id)], possiblyIncomplete: false }))
    client.onSyncState.mockImplementation(() => () => undefined)
    let stateListener: (change: MailStateChanged) => void = () => undefined
    client.onMailStateChanged.mockImplementation((listener) => { stateListener = listener; return () => undefined })
    let syncListener: (state: AccountSyncState) => void = () => undefined
    client.onSyncState.mockImplementation((listener) => { syncListener = listener; return () => undefined })
    void syncListener

    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
    const list = await screen.findByRole('list', { name: '邮件列表' })

    // Five pages of 100 rows. The list may auto-load as the end of the window
    // becomes visible, so click "加载更多" whenever it is present and enabled
    // until all 500 rows are loaded (the button disappears at the last page).
    for (let step = 0; step < 10; step += 1) {
      if (client.listEmails.mock.calls.length >= 5 && !screen.queryByRole('button', { name: '加载更多' })) break
      const button = screen.queryByRole('button', { name: '加载更多' })
      if (button && !button.hasAttribute('disabled')) {
        const before = client.listEmails.mock.calls.length
        await userEvent.click(button)
        await waitFor(() => expect(client.listEmails.mock.calls.length).toBeGreaterThan(before), { timeout: 5000 })
      } else {
        await act(async () => { await new Promise((resolve) => setTimeout(resolve, 50)) })
      }
    }
    await waitFor(() => expect(client.listEmails.mock.calls.length).toBe(5))
    expect(screen.queryByRole('button', { name: '加载更多' })).not.toBeInTheDocument()
    const baseline = client.listEmails.mock.calls.length

    // Opening the unread first row auto-marks it read through setFlag.
    await userEvent.click(within(list).getByText('主题 m0'))
    await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('m0', 'read', true))

    // The core answers with the flags change event for the same message. The
    // optimistic patch is already in cache and the local echo marks the event as
    // ours, so the loaded pages must not be re-read (that would be five calls).
    act(() => stateListener({
      accountIds: [account.id], emailIds: ['m0'], source: 'user', kind: 'flags', changedCount: 1, undoToken: null,
    }))
    await act(async () => { await new Promise((resolve) => setTimeout(resolve, 250)) })
    expect(client.listEmails.mock.calls.length).toBe(baseline)
  }, 30000)
})
