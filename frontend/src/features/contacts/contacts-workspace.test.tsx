import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import type { CollectedContact, Contact, ContactGroup } from '@/generated/accounts'
import { ContactsWorkspace } from './contacts-workspace'

function contact(overrides: Partial<Contact> = {}): Contact {
  return {
    id: 'c-1', bookId: 'local-default', displayName: '张总',
    emails: [
      { address: 'zhang@corp.test', label: 'work', isPrimary: true },
      { address: 'zhang.home@example.test', label: 'personal', isPrimary: false },
    ],
    company: '星海科技', title: '财务总监', phone: '13800001111', notes: '负责华东采购',
    isStarred: true, source: 'manual', groupIds: ['g-1'],
    createdAt: '2026-12-17T00:00:00.000Z', updatedAt: '2026-12-17T00:00:00.000Z',
    ...overrides,
  }
}

function group(): ContactGroup {
  return {
    id: 'g-1', bookId: 'local-default', name: '核心团队', sortOrder: 0, memberCount: 1, memberContactIds: ['c-1'],
    createdAt: '2026-12-17T00:00:00.000Z', updatedAt: '2026-12-17T00:00:00.000Z',
  }
}

afterEach(() => vi.restoreAllMocks())

describe('Contacts workspace', () => {
  it('lists saved contacts and groups, and shows details with correspondence queries', async () => {
    const client = testClient()
    client.listContacts.mockResolvedValue([contact()])
    client.listContactGroups.mockResolvedValue([group()])
    client.listSenderRules.mockResolvedValue({
      rules: [{
        address: 'zhang@corp.test', name: '张总', isPriority: true, isBlocked: false,
        messageCount: 2, latestReceivedAt: '2026-12-17T00:00:00.000Z', updatedAt: '2026-12-17T00:00:00.000Z',
      }],
      ownAddresses: [],
    })

    render(<><Toaster /><ContactsWorkspace client={client} /></>)

    expect(await screen.findByRole('list', { name: '联系人列表' })).toBeInTheDocument()
    expect(await screen.findByText('张总')).toBeInTheDocument()
    expect(screen.getByText('核心团队')).toBeInTheDocument()

    await userEvent.click(screen.getByText('张总'))
    expect(await screen.findByRole('heading', { name: '张总' })).toBeInTheDocument()
    expect(screen.getByText('zhang@corp.test')).toBeInTheDocument()
    expect(screen.getByText('负责华东采购')).toBeInTheDocument()
    expect(screen.getByText('优先发件人')).toBeInTheDocument()

    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      correspondentAddresses: ['zhang@corp.test', 'zhang.home@example.test'],
      hasAttachment: null,
    })))

    await userEvent.click(screen.getByRole('tab', { name: /往来附件/ }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ hasAttachment: true })))
  })

  it('creates a new contact with multiple addresses', async () => {
    const client = testClient()
    client.upsertContact.mockResolvedValue(contact({ id: 'c-new', displayName: '新朋友', emails: [{ address: 'friend@example.test', label: '', isPrimary: true }], groupIds: [] }))

    render(<><Toaster /><ContactsWorkspace client={client} /></>)
    await screen.findByRole('button', { name: /新建联系人/ })
    await userEvent.click(screen.getByRole('button', { name: /新建联系人/ }))
    await userEvent.type(screen.getByPlaceholderText('联系人名称'), '新朋友')
    await userEvent.type(screen.getByPlaceholderText('name@example.com'), 'friend@example.test')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => expect(client.upsertContact).toHaveBeenCalledWith(expect.objectContaining({
      displayName: '新朋友',
      emails: [expect.objectContaining({ address: 'friend@example.test', isPrimary: true })],
    })))
  })

  it('saves and suppresses collected correspondents', async () => {
    const client = testClient()
    const collected: CollectedContact = {
      address: 'history@example.test', name: '旧联系人', sentCount: 2, receivedCount: 3,
      lastInteractionAt: '2026-12-17T00:00:00.000Z',
    }
    client.listCollectedContacts.mockResolvedValue([collected])

    render(<><Toaster /><ContactsWorkspace client={client} /></>)
    await userEvent.click(screen.getByRole('button', { name: '往来联系人' }))
    const list = await screen.findByRole('list', { name: '联系人列表' })
    expect(await within(list).findByText('旧联系人')).toBeInTheDocument()
    await userEvent.click(within(list).getByText('旧联系人'))

    // Saving a correspondent prefills the new-contact form.
    await userEvent.click(await screen.findByRole('button', { name: '存为联系人' }))
    expect(await screen.findByDisplayValue('旧联系人')).toBeInTheDocument()
    expect(screen.getByDisplayValue('history@example.test')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    await userEvent.click(within(list).getByText('旧联系人'))
    await userEvent.click(await screen.findByRole('button', { name: '不再提示补全' }))
    await waitFor(() => expect(client.setSuggestionSuppression).toHaveBeenCalledWith('history@example.test', true))
  })

  it('starts a compose draft to a saved contact', async () => {
    const client = testClient()
    const onComposeTo = vi.fn()
    client.listContacts.mockResolvedValue([contact()])

    render(<><Toaster /><ContactsWorkspace client={client} onComposeTo={onComposeTo} /></>)
    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(await within(list).findByText('张总'))
    await userEvent.click(await screen.findByRole('button', { name: '写邮件' }))
    expect(onComposeTo).toHaveBeenCalledWith({ name: '张总', address: 'zhang@corp.test' })

    // Each secondary address can also start its own draft.
    await userEvent.click(screen.getByRole('button', { name: 'zhang.home@example.test' }))
    expect(onComposeTo).toHaveBeenLastCalledWith({ name: '张总', address: 'zhang.home@example.test' })
  })

  it('creates a group from the sidebar', async () => {
    const client = testClient()
    render(<><Toaster /><ContactsWorkspace client={client} /></>)
    await userEvent.click(screen.getByRole('button', { name: '新建分组' }))
    await userEvent.type(screen.getByPlaceholderText('分组名称'), '客户')
    await userEvent.click(screen.getByRole('button', { name: '创建' }))
    await waitFor(() => expect(client.upsertContactGroup).toHaveBeenCalledWith({ name: '客户' }))
  })

  it('shows a friendly empty state when there are no contacts', async () => {
    const client = testClient()
    render(<ContactsWorkspace client={client} />)
    const list = await screen.findByRole('list', { name: '联系人列表' })
    expect(await within(list).findByText('还没有保存联系人')).toBeInTheDocument()
  })
})
