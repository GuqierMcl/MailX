import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EmailContextSnapshot, EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

function makeSummary(id: string, subject: string, fromAddress: string, fromName: string): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject, preview: `${subject} preview`,
    from: { name: fromName, address: fromAddress }, receivedAt: '2026-12-20T10:00:00.000Z',
    isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready', previewState: 'ready',
    offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
    to: { addresses: [], total: 0 }, localOnly: false, archived: false,
  }
}

const anchorSummary = makeSummary('m-anchor', 'Q4 Launch Plan', 'alice@acme.io', 'Alice')
const coSummary = makeSummary('m-co', 'Budget Signoff', 'bob@acme.io', 'Bob')
const fromSummary = makeSummary('m-from', 'Contract Draft', 'alice@acme.io', 'Alice')

const contextSnapshot: EmailContextSnapshot = {
  anchorEmailId: anchorSummary.id,
  focusAddress: 'alice@acme.io',
  focusName: 'Alice',
  participants: [
    {
      key: 'contact:c-alice',
      contactId: 'c-alice',
      displayName: 'Alice',
      primaryAddress: 'alice@acme.io',
      addresses: ['alice@acme.io'],
      role: 'from',
      isSelf: false,
      isStarred: true,
      isPriority: true,
      company: 'Acme Corp',
      title: 'Director',
      notes: '偏好周三下午沟通',
    },
    {
      key: 'addr:bob@acme.io',
      contactId: null,
      displayName: 'Bob',
      primaryAddress: 'bob@acme.io',
      addresses: ['bob@acme.io'],
      role: 'cc',
      isSelf: false,
      isStarred: false,
      isPriority: false,
      company: '',
      title: '',
      notes: '',
    },
  ],
  coRecipientEmails: [coSummary],
  fromCorrespondent: [fromSummary],
  toCorrespondent: [],
  sharedAttachments: [
    {
      emailId: fromSummary.id,
      accountId: account.id,
      attachment: { id: `${fromSummary.id}:1`, filename: 'contract.pdf', mimeType: 'application/pdf', size: 20480, isInline: false },
      subject: fromSummary.subject,
      from: fromSummary.from,
      receivedAt: fromSummary.receivedAt,
      isOutbound: false,
    },
  ],
  sameOrgPeers: [
    { contactId: 'c-bob', displayName: 'Bob', address: 'bob@acme.io', company: 'Acme Corp', title: 'PM', isSaved: true },
  ],
}

afterEach(() => vi.restoreAllMocks())

describe('Reader Context Inspector (#379)', () => {
  it('toggles via toolbar button or I shortcut, renders 4 sections, and supports anchor back-stack', async () => {
    const client = testClient([account])
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    const page: EmailPage = {
      items: [anchorSummary], nextCursor: null,
      coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: '2026-09-18', syncedBefore: null, windowCapped: false, historyReachedEnd: false },
    }
    client.listEmails.mockResolvedValue(page)
    client.getEmail.mockImplementation(async (id): Promise<EmailDetail> => {
      const target = id === coSummary.id ? coSummary : id === fromSummary.id ? fromSummary : anchorSummary
      return {
        summary: target, to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, bodyFailure: null,
        body: { text: `Body of ${target.subject}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
      }
    })
    client.getEmailContext.mockResolvedValue(contextSnapshot)
    const copyAttachment = vi.fn().mockResolvedValue({ status: 'copied', fileName: 'contract.pdf' })
    const desktopClient = { ...client, copyAttachment }

    render(withTitleBar(<Workbench client={desktopClient} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(within(list).getByText('Q4 Launch Plan'))
    expect(await screen.findByRole('heading', { level: 2, name: 'Q4 Launch Plan' })).toBeInTheDocument()

    // Closed by default
    expect(screen.queryByRole('complementary', { name: '关联上下文' })).not.toBeInTheDocument()

    // Open with single-key shortcut `i`
    await userEvent.keyboard('i')
    const inspector = await screen.findByRole('complementary', { name: '关联上下文' })
    expect(await within(inspector).findByText('偏好周三下午沟通')).toBeInTheDocument()
    expect(within(inspector).getByText('同组其他讨论')).toBeInTheDocument()
    expect(within(inspector).getByText('Budget Signoff')).toBeInTheDocument()
    expect(within(inspector).getByText('Contract Draft')).toBeInTheDocument()
    expect(within(inspector).getByText('contract.pdf')).toBeInTheDocument()

    // Copy a shared attachment via inline button and context menu.
    await userEvent.click(within(inspector).getByRole('button', { name: '复制附件' }))
    await waitFor(() => expect(copyAttachment).toHaveBeenCalledWith(fromSummary.id, `${fromSummary.id}:1`))

    // Right-click a shared attachment to access quick actions including Copy attachment and Open source email.
    fireEvent.contextMenu(within(inspector).getByText('contract.pdf'))
    const attachmentMenu = await screen.findByRole('menu', { name: '附件' })
    expect(within(attachmentMenu).getByRole('menuitem', { name: '复制附件' })).toBeInTheDocument()
    expect(within(attachmentMenu).getByRole('menuitem', { name: '保存到…' })).toBeInTheDocument()
    expect(within(attachmentMenu).getByRole('menuitem', { name: '复制文件名' })).toBeInTheDocument()
    await userEvent.click(within(attachmentMenu).getByRole('menuitem', { name: '复制附件' }))
    await waitFor(() => expect(copyAttachment).toHaveBeenCalledTimes(2))

    fireEvent.contextMenu(within(inspector).getByText('contract.pdf'))
    await userEvent.click(within(await screen.findByRole('menu', { name: '附件' })).getByRole('menuitem', { name: '打开原邮件' }))
    expect(await screen.findByRole('heading', { level: 2, name: 'Contract Draft' })).toBeInTheDocument()
    await userEvent.click(await within(inspector).findByRole('button', { name: /回到锚点邮件：Q4 Launch Plan/ }))
    expect(await screen.findByRole('heading', { level: 2, name: 'Q4 Launch Plan' })).toBeInTheDocument()

    // Clicking a related email opens it in the reader and shows back-to-anchor pill
    await userEvent.click(within(inspector).getByText('Budget Signoff'))
    expect(await screen.findByRole('heading', { level: 2, name: 'Budget Signoff' })).toBeInTheDocument()
    const backBtn = await within(inspector).findByRole('button', { name: /回到锚点邮件：Q4 Launch Plan/ })
    await userEvent.click(backBtn)
    expect(await screen.findByRole('heading', { level: 2, name: 'Q4 Launch Plan' })).toBeInTheDocument()
    await waitFor(() => expect(within(inspector).queryByRole('button', { name: /回到锚点邮件/ })).not.toBeInTheDocument())
  })
})
