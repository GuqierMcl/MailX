import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { CollectedContact, Contact, ContactGroup, EmailSummary } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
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

  it('supports renaming groups, composing to a group, copying emails, full rules, clickable correspondence and search preservation', async () => {
    const client = testClient([exampleAccount()])
    const copyText = vi.fn<NonNullable<MailxClient['copyText']>>().mockResolvedValue(undefined)
    ;(client as MailxClient).copyText = copyText
    const onComposeToGroup = vi.fn()
    const onOpenEmail = vi.fn()
    const item = contact()
    const grp = group()
    const corrEmail: EmailSummary = {
      senderGroup: null, id: 'm-1', accountId: 'acc-1', folderId: 'inbox',
      subject: '季度报价单', from: { name: '张总', address: 'zhang@corp.test' }, preview: '',
      receivedAt: '2026-12-17T00:00:00.000Z', isRead: true, isStarred: false, hasAttachment: false,
      bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false,
      matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false,
    }
    client.listContacts.mockResolvedValue([item])
    client.listContactGroups.mockResolvedValue([grp])
    client.listContactAggregations.mockResolvedValue([{
      address: 'zhang@corp.test', name: '张总',
      multiSenderAddress: false, messageCount: 2, latestReceivedAt: '2026-12-17T00:00:00.000Z',
      createdAt: '2026-12-17T00:00:00.000Z',
    }])
    const baseSettings = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...baseSettings,
      settings: {
        ...baseSettings.settings,
        notifications: { ...baseSettings.settings.notifications, mutedSenders: ['zhang@corp.test'] },
      },
    })
    client.listEmails.mockResolvedValue({
      items: [corrEmail], nextCursor: null,
      coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false },
    })
    client.upsertContactGroup.mockResolvedValue({ ...grp, name: 'VIP 客户' })

    render(
      <>
        <Toaster />
        <ContactsWorkspace client={client} onComposeToGroup={onComposeToGroup} onOpenEmail={onOpenEmail} />
      </>,
    )

    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(await within(list).findByText('张总'))

    // Full rules include grouped and muted states alongside copied emails.
    expect(await screen.findByText('聚合邮件')).toBeInTheDocument()
    expect(screen.getByText('已静音通知')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '复制邮箱地址 zhang@corp.test' }))
    expect(copyText).toHaveBeenCalledWith('zhang@corp.test')

    // Filtering out the selected contact keeps its details open in the right pane.
    await userEvent.type(screen.getByRole('textbox', { name: '搜索姓名、邮箱、公司或备注' }), '不存在的人')
    expect(screen.getByRole('heading', { name: '张总' })).toBeInTheDocument()

    // Clicking correspondence opens that email.
    await userEvent.click(await screen.findByRole('button', { name: /季度报价单/ }))
    expect(onOpenEmail).toHaveBeenCalledWith(corrEmail)

    // Group compose & group rename work from the sidebar.
    await userEvent.click(screen.getByRole('button', { name: '给分组写邮件 核心团队' }))
    expect(onComposeToGroup).toHaveBeenCalledWith([{ name: '张总', address: 'zhang@corp.test' }])

    await userEvent.click(screen.getByRole('button', { name: '重命名分组 核心团队' }))
    const renameInput = screen.getByRole('textbox', { name: '重命名分组 核心团队' })
    await userEvent.clear(renameInput)
    await userEvent.type(renameInput, 'VIP 客户{Enter}')
    await waitFor(() => expect(client.upsertContactGroup).toHaveBeenCalledWith({ id: 'g-1', name: 'VIP 客户' }))
  })
})
