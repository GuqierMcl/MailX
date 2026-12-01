import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱' })
function folder(id: string, role: Folder['role'], name = id, parentId: string | null = null): Folder {
  return { id, accountId: account.id, parentId, name, role, selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
}
const inbox = folder('inbox', 'inbox')
const trash = folder('trash', 'trash')
const drafts = folder('drafts', 'drafts', '草稿箱')
const projects = folder('projects', 'other', '项目')
const clients = folder('clients', 'other', '客户', 'projects')
const all = [inbox, trash, drafts, projects, clients]

function email(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: `邮件 ${id}`,
    from: { name: '发件人', address: 'sender@example.com' }, preview: '',
    receivedAt: '2026-10-18T08:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

function page(items: EmailSummary[]): EmailPage {
  return { items, nextCursor: null, coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } }
}

function detail(summary: EmailSummary): EmailDetail {
  return { summary, to: [], cc: [], replyTo: [], body: null, bodyFailure: null, attachments: [] }
}

async function setup(items: EmailSummary[]) {
  localStorage.removeItem('mailx.move.recent')
  const client = testClient([account])
  client.listFolders.mockResolvedValue(all)
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: all.map((row) => exampleFolderSyncState(row.id)) })])
  client.listEmails.mockResolvedValue(page(items))
  client.getEmail.mockImplementation(async (id) => detail(items.find((item) => item.id === id)!))
  const user = userEvent.setup()
  render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)
  await screen.findByRole('list', { name: '邮件列表' })
  await waitFor(() => expect(client.getSettings).toHaveBeenCalled())
  return { client, user }
}

it('queries MailHub scope before listing and keeps local actions while blocking remote controls', async () => {
  const fixture = exampleAccount()
  const hub = {
    ...fixture, displayName: 'Test Hub', emailAddress: '', backend: 'mailHub' as const,
    mailHub: { name: 'Test Hub', origin: 'https://mail.example.test', instanceId: 'instance', mailEpoch: 'epoch' },
    authentication: { kind: 'mailHub' as const, credential: { ...fixture.authentication.imap, credentialConfigured: true } },
  }
  const hubInbox = { ...inbox, accountId: hub.id, name: 'Hub Inbox' }
  const message = email('a', { accountId: hub.id })
  const client = testClient([hub])
  client.listFolders.mockResolvedValue([hubInbox])
  client.listEmails.mockResolvedValue(page([message]))
  client.getEmail.mockResolvedValue(detail(message))
  client.mailHubDirectory.mockResolvedValue({ addresses: ['empty@example.test'], projects: [{ id: 'p', name: 'Project One' }] })
  const user = userEvent.setup()
  render(withTitleBar(<Workbench client={client} />))
  const accountButton = await screen.findByRole('button', { name: 'Test Hub' })
  if (accountButton.getAttribute('aria-expanded') === 'false') await user.click(accountButton)
  await user.click(await within(accountButton.closest('li')!).findByRole('button', { name: '收件箱' }))
  const scope = await screen.findByRole('combobox', { name: '邮箱或项目' })
  expect(await within(scope).findByRole('option', { name: /empty@example.test/ })).toBeInTheDocument()
  await user.selectOptions(scope, await within(scope).findByRole('option', { name: /Project One/ }))
  await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({
    accountIds: [hub.id], mailHub: { kind: 'project', id: 'p' }, cursor: null,
  })))
  await user.click(rows()[0])
  await screen.findByRole('heading', { name: message.subject! })
  expect(reader().getByRole('button', { name: '回复' })).toBeDisabled()
  expect(reader().getByRole('button', { name: '移动到…' })).toBeDisabled()
  expect(reader().getByRole('button', { name: '归档' })).toBeEnabled()
  expect(reader().getByRole('button', { name: '删除' })).toBeDisabled()
  expect(reader().getByRole('button', { name: '加星标' })).toBeEnabled()
})

const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
const reader = () => within(screen.getByRole('toolbar', { name: '邮件操作' }))

async function open(user: ReturnType<typeof userEvent.setup>, index: number, subject: string) {
  await user.click(rows()[index])
  expect(await screen.findByRole('heading', { name: subject })).toBeInTheDocument()
  await waitFor(() => expect(reader().getByRole('button', { name: '移动到…' })).toBeEnabled())
  act(() => (document.activeElement as HTMLElement | null)?.blur())
}

describe('moving mail to a folder', () => {
  it('picks a folder from the reader toolbar, moves the message and offers undo', async () => {
    const { client, user } = await setup([email('a'), email('b')])
    await open(user, 0, '邮件 a')
    await user.click(reader().getByRole('button', { name: '移动到…' }))
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    // Drafts and the folder the message is in are not offered; subfolders are.
    const options = within(picker).getAllByRole('option').map((option) => [option.textContent, option.getAttribute('aria-disabled')])
    expect(options).toEqual([['已删除', 'false'], ['项目', 'false'], ['客户', 'false']])
    await user.click(within(picker).getByRole('option', { name: '客户' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['a'], 'clients', false))
    const toast = await screen.findByText('已移到“客户”')
    await user.click(within(toast.closest('[data-slot="toast"]') ?? document.body).getByRole('button', { name: '撤销' }))
    await waitFor(() => expect(client.undoMove).toHaveBeenCalledWith('move-1'))
  })

  it('v opens the picker for the opened message, typing filters and Enter moves; the folder is remembered', async () => {
    const { client, user } = await setup([email('a'), email('b')])
    await open(user, 0, '邮件 a')
    await user.keyboard('v')
    const picker = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    await user.keyboard('项')
    expect(within(picker).getAllByRole('option').map((option) => option.textContent)).toEqual(['项目'])
    await user.keyboard('{Enter}')
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['a'], 'projects', false))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '移动 1 封邮件' })).not.toBeInTheDocument())

    await open(user, 1, '邮件 b')
    await user.keyboard('v')
    const again = await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    // The last target comes first, under "Recent"; Enter takes it.
    expect(within(again).getByText('最近')).toBeInTheDocument()
    expect(within(again).getAllByRole('option')[0]).toHaveTextContent('项目')
    await user.keyboard('{Enter}')
    await waitFor(() => expect(client.moveEmails).toHaveBeenLastCalledWith(['b'], 'projects', false))
  })

  it('moves mail in Trash back to the inbox in one step', async () => {
    const { client, user } = await setup([email('t', { folderId: trash.id })])
    await user.click(rows()[0])
    expect(await screen.findByRole('heading', { name: '邮件 t' })).toBeInTheDocument()
    await user.click(await screen.findByRole('button', { name: '移回收件箱' }))
    await waitFor(() => expect(client.moveEmails).toHaveBeenCalledWith(['t'], 'inbox', false))
    expect(await screen.findByText('已移到“收件箱”')).toBeInTheDocument()
  })

  it('shows no move button for an inbox message outside Trash, and none for a local sent copy', async () => {
    const { user } = await setup([email('a'), email('local', { localOnly: true })])
    await open(user, 0, '邮件 a')
    expect(reader().queryByRole('button', { name: '移回收件箱' })).not.toBeInTheDocument()
    await user.click(rows()[1])
    expect(await screen.findByRole('heading', { name: '邮件 local' })).toBeInTheDocument()
    await waitFor(() => expect(reader().queryByRole('button', { name: '移动到…' })).not.toBeInTheDocument())
  })

  it('cancelling the picker moves nothing', async () => {
    const { client, user } = await setup([email('a')])
    await open(user, 0, '邮件 a')
    await user.keyboard('v')
    await screen.findByRole('dialog', { name: '移动 1 封邮件' })
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '移动 1 封邮件' })).not.toBeInTheDocument())
    expect(client.moveEmails).not.toHaveBeenCalled()
  })
})
