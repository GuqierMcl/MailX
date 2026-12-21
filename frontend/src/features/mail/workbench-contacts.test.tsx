import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Contact, EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱', emailAddress: 'me@example.com' })
const inbox: Folder = { id: 'inbox', accountId: account.id, parentId: null, name: 'inbox', role: 'inbox', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 }

function email(id: string, from: { name: string | null; address: string }): EmailSummary {
  return {
    senderGroup: null, id, accountId: account.id, folderId: inbox.id, subject: `主题 ${id}`, from, preview: '',
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false, hasAttachment: false, bodyState: 'ready',
    previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null,
    to: { addresses: [], total: 0 }, localOnly: false, archived: false,
  }
}

function page(rows: EmailSummary[]): EmailPage {
  return { items: rows, nextCursor: null, coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } }
}

function savedContact(displayName: string, address: string): Contact {
  return {
    id: `c-${address}`, bookId: 'local-default', displayName,
    emails: [{ address, label: '', isPrimary: true }],
    company: '星海科技', title: '', phone: '', notes: '', isStarred: false, source: 'manual', groupIds: [],
    createdAt: '2026-10-18T00:00:00.000Z', updatedAt: '2026-10-18T00:00:00.000Z',
  }
}

async function setup(items: EmailSummary[], contacts: Contact[]) {
  const client = testClient([account])
  client.listFolders.mockResolvedValue([inbox])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id)] })])
  client.listContacts.mockResolvedValue(contacts)
  client.listContactGroups.mockResolvedValue([])
  client.listEmails.mockImplementation(async (query) => page(items.filter((row) => {
    if (query.correspondentAddresses?.length) {
      return query.correspondentAddresses.some((address) => row.from.address.toLowerCase() === address.toLowerCase())
    }
    return true
  })))
  client.getEmail.mockImplementation(async (id): Promise<EmailDetail> =>
    ({ summary: items.find((row) => row.id === id)!, to: [], cc: [], replyTo: [], body: null, receivedAs: null, bodyFailure: null, attachments: [] }))
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  await screen.findByRole('list', { name: '邮件列表' })
  return { client }
}

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
const rowFor = (subject: string) => rows().find((row) => within(row).queryByText(subject))!

afterEach(() => vi.restoreAllMocks())

describe('Contacts workspace entry', () => {
  it('opens from the sidebar and returns to mail when viewing correspondence', async () => {
    const zhang = savedContact('张总', 'zhang@corp.test')
    const { client } = await setup([email('z1', { name: 'Zhang San', address: 'zhang@corp.test' })], [zhang])

    const nav = screen.getByRole('navigation', { name: '邮箱导航' })
    await userEvent.click(within(nav).getByRole('button', { name: '联系人' }))
    expect(await screen.findByRole('heading', { level: 1, name: '联系人' })).toBeInTheDocument()

    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(within(list).getByText('张总'))
    expect(await screen.findByRole('heading', { level: 2, name: '张总' })).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '查看往来邮件' }))
    const backBtn = await screen.findByRole('button', { name: '返回联系人：张总' })
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      correspondentAddresses: ['zhang@corp.test'],
    })))
    expect(screen.getByRole('heading', { level: 1, name: '张总' })).toBeInTheDocument()
    expect(screen.queryByRole('heading', { level: 1, name: '联系人' })).not.toBeInTheDocument()

    // Clicking the contact back button returns straight to the Contacts workspace with state preserved.
    await userEvent.click(backBtn)
    expect(await screen.findByRole('heading', { level: 1, name: '联系人' })).toBeInTheDocument()
    expect(await screen.findByRole('heading', { level: 2, name: '张总' })).toBeInTheDocument()
  })

  it('prefers a saved contact name in the list while the reader header keeps the real address', async () => {
    await setup(
      [
        email('a1', { name: 'Alice Header', address: 'alice@example.com' }),
        email('b1', { name: '张总', address: 'stranger@example.com' }),
      ],
      [savedContact('张总', 'alice@example.com')],
    )

    // The saved contact name replaces the raw header name on the list row.
    await waitFor(() => expect(within(rowFor('主题 a1')).getByText('张总')).toBeInTheDocument())
    // A stranger claiming the same name is not mapped to the saved contact's address.
    expect(within(rowFor('主题 b1')).getByText('张总')).toBeInTheDocument()

    await userEvent.click(rowFor('主题 a1'))
    expect(await screen.findByRole('button', { name: '张总 <alice@example.com>' })).toBeInTheDocument()

    await userEvent.click(rowFor('主题 b1'))
    expect((await screen.findAllByRole('button', { name: '张总 <stranger@example.com>' })).length).toBeGreaterThan(0)
    expect(screen.queryByRole('button', { name: '张总 <alice@example.com>' })).not.toBeInTheDocument()
  })

  it('opens a clicked correspondence email directly from the contacts workspace', async () => {
    const zhang = savedContact('张总', 'zhang@corp.test')
    const { client } = await setup([email('z1', { name: 'Zhang San', address: 'zhang@corp.test' })], [zhang])

    const nav = screen.getByRole('navigation', { name: '邮箱导航' })
    await userEvent.click(within(nav).getByRole('button', { name: '联系人' }))
    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(within(list).getByText('张总'))

    await userEvent.click(await screen.findByRole('button', { name: /主题 z1/ }))
    await waitFor(() => expect(client.getEmail).toHaveBeenCalledWith('z1'))
    expect(screen.queryByRole('heading', { level: 1, name: '联系人' })).not.toBeInTheDocument()
  })
})
