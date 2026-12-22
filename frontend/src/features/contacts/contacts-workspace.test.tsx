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
  it('lists saved contacts with group popover, interactive rules, real attachments, and correspondence queries', async () => {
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
    client.listCorrespondentAttachments.mockResolvedValue({
      items: [{
        emailId: 'm-1', accountId: 'acc-1',
        attachment: { id: 'm-1:1', filename: '报价单.pdf', mimeType: 'application/pdf', size: 12000, isInline: false },
        subject: '季度报价单', from: { name: '张总', address: 'zhang@corp.test' },
        receivedAt: '2026-12-17T00:00:00.000Z', isOutbound: false,
      }],
      uncachedMessageCount: 0,
    })

    render(<><Toaster /><ContactsWorkspace client={client} /></>)

    const list = await screen.findByRole('list', { name: '联系人列表' })
    expect(await within(list).findByText('张总')).toBeInTheDocument()
    expect(within(list).getByText('核心团队')).toBeInTheDocument()

    await userEvent.click(within(list).getByText('张总'))
    expect(await screen.findByRole('heading', { name: '张总' })).toBeInTheDocument()
    expect(screen.getByText('zhang@corp.test')).toBeInTheDocument()
    expect(screen.getByText('负责华东采购')).toBeInTheDocument()
    expect(screen.getByRole('switch', { name: '优先发件人' })).toBeChecked()

    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(expect.objectContaining({
      correspondentAddresses: ['zhang@corp.test', 'zhang.home@example.test'],
      hasAttachment: null,
    })))

    await userEvent.click(screen.getByRole('tab', { name: /往来附件/ }))
    await waitFor(() => expect(client.listCorrespondentAttachments).toHaveBeenCalledWith(expect.objectContaining({
      addresses: ['zhang@corp.test', 'zhang.home@example.test'],
    })))
    expect(await screen.findByText('报价单.pdf')).toBeInTheDocument()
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

  it('saves, suppresses, and restores collected correspondents via footer modal', async () => {
    const client = testClient()
    const collected: CollectedContact = {
      address: 'history@example.test', name: '旧联系人', sentCount: 2, receivedCount: 3,
      lastInteractionAt: '2026-12-17T00:00:00.000Z',
    }
    client.listCollectedContacts.mockResolvedValue([collected])
    client.listSuppressedSuggestions.mockResolvedValue(['typo@example.test'])

    render(<><Toaster /><ContactsWorkspace client={client} /></>)
    await userEvent.click(screen.getByRole('tab', { name: '往来联系人' }))
    const list = await screen.findByRole('list', { name: '联系人列表' })
    expect(await within(list).findByText('旧联系人')).toBeInTheDocument()
    await userEvent.click(within(list).getByText('旧联系人'))

    const detail = screen.getByRole('region', { name: '联系人详情' })
    // Saving a correspondent prefills the new-contact form.
    await userEvent.click(await within(detail).findByRole('button', { name: '存为联系人' }))
    expect(await screen.findByDisplayValue('旧联系人')).toBeInTheDocument()
    expect(screen.getByDisplayValue('history@example.test')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    await userEvent.click(within(list).getByText('旧联系人'))
    await userEvent.click(await within(detail).findByRole('button', { name: '不再提示补全' }))
    await waitFor(() => expect(client.setSuggestionSuppression).toHaveBeenCalledWith('history@example.test', true))

    // Suppressed addresses live in the quiet footer button + dialog, not under detail pane.
    await userEvent.click(await screen.findByRole('button', { name: /已隐藏 1 个补全地址/ }))
    expect(await screen.findByText('typo@example.test')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '恢复提示' }))
    await waitFor(() => expect(client.setSuggestionSuppression).toHaveBeenCalledWith('typo@example.test', false))
  })

  it('starts a compose draft to a saved contact', async () => {
    const client = testClient()
    const onComposeTo = vi.fn()
    client.listContacts.mockResolvedValue([contact()])

    render(<><Toaster /><ContactsWorkspace client={client} onComposeTo={onComposeTo} /></>)
    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(await within(list).findByText('张总'))
    const detail = screen.getByRole('region', { name: '联系人详情' })
    await userEvent.click(await within(detail).findByRole('button', { name: '写邮件' }))
    expect(onComposeTo).toHaveBeenCalledWith({ name: '张总', address: 'zhang@corp.test' })

    // Each secondary address can also start its own draft.
    await userEvent.click(screen.getByRole('button', { name: 'zhang.home@example.test' }))
    expect(onComposeTo).toHaveBeenLastCalledWith({ name: '张总', address: 'zhang.home@example.test' })
  })

  it('creates, renames, and composes to groups from the header group popover', async () => {
    const client = testClient()
    const grp = group()
    const onComposeToGroup = vi.fn()
    client.listContacts.mockResolvedValue([contact()])
    client.listContactGroups.mockResolvedValue([grp])
    client.upsertContactGroup.mockResolvedValue({ ...grp, name: 'VIP 客户' })

    render(<><Toaster /><ContactsWorkspace client={client} onComposeToGroup={onComposeToGroup} /></>)
    await userEvent.click(await screen.findByRole('button', { name: '筛选分组' }))
    await userEvent.type(screen.getByRole('textbox', { name: '分组名称' }), '客户')
    await userEvent.click(screen.getByRole('button', { name: '创建' }))
    await waitFor(() => expect(client.upsertContactGroup).toHaveBeenCalledWith({ name: '客户' }))

    await userEvent.click(screen.getByRole('button', { name: '重命名分组 核心团队' }))
    const renameInput = screen.getByRole('textbox', { name: '重命名分组 核心团队' })
    await userEvent.clear(renameInput)
    await userEvent.type(renameInput, 'VIP 客户{Enter}')
    await waitFor(() => expect(client.upsertContactGroup).toHaveBeenCalledWith({ id: 'g-1', name: 'VIP 客户' }))

    await userEvent.click(screen.getByRole('button', { name: '给分组写邮件 核心团队' }))
    expect(onComposeToGroup).toHaveBeenCalledWith([{ name: '张总', address: 'zhang@corp.test' }])
  })

  it('supports inline profile card editing while keeping lower sections mounted, duplicate merge banner, and signature suggestion', async () => {
    const client = testClient([exampleAccount()])
    const c1 = contact({ id: 'c-1', displayName: 'Alice', company: '', title: '', phone: '', emails: [{ address: 'alice@acme.io', label: 'Work', isPrimary: true }] })
    const c2 = contact({ id: 'c-2', displayName: 'alice', company: 'Acme Corp', title: 'CTO', phone: '13800002222', emails: [{ address: 'alice@gmail.com', label: '', isPrimary: true }] })
    client.listContacts.mockResolvedValue([c1, c2])
    client.extractContactSignature.mockResolvedValue({
      displayName: null, company: 'Acme Tech', title: 'VP Eng', phone: '13900001111',
      sourceEmailId: 'm-sig', sourceReceivedAt: '2026-12-19T00:00:00.000Z',
    })

    render(<><Toaster /><ContactsWorkspace client={client} /></>)
    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(await within(list).findByText('Alice'))

    // Duplicate merge banner and offline signature suggestion both appear quietly.
    expect(await screen.findByText(/发现 1 位可能重复的联系人/)).toBeInTheDocument()
    expect(await screen.findByText(/从最近来信识别到：VP Eng · Acme Tech · 13900001111/)).toBeInTheDocument()

    // Inline edit keeps lower correspondence & rules sections mounted.
    await userEvent.click(screen.getByRole('button', { name: '编辑' }))
    expect(screen.getByRole('form', { name: '编辑' })).toBeInTheDocument()
    expect(screen.getByText('规则与加密')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    // Open merge dialog and submit.
    await userEvent.click(screen.getByRole('button', { name: '查看合并' }))
    expect(await screen.findByRole('heading', { name: '合并联系人' })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '确认合并' }))
    await waitFor(() => expect(client.mergeContacts).toHaveBeenCalledWith(expect.objectContaining({
      targetId: 'c-1',
      sourceIds: ['c-2'],
    })))
  })

  it('shows a friendly empty state when there are no contacts', async () => {
    const client = testClient()
    render(<ContactsWorkspace client={client} />)
    const list = await screen.findByRole('list', { name: '联系人列表' })
    expect(await within(list).findByText('还没有保存联系人')).toBeInTheDocument()
  })

  it('copies emails, opens correspondence, and preserves selection while searching', async () => {
    const client = testClient([exampleAccount()])
    const copyText = vi.fn<NonNullable<MailxClient['copyText']>>().mockResolvedValue(undefined)
    ;(client as MailxClient).copyText = copyText
    const onOpenEmail = vi.fn()
    const item = contact()
    const corrEmail: EmailSummary = {
      senderGroup: null, id: 'm-1', accountId: 'acc-1', folderId: 'inbox',
      subject: '季度报价单', from: { name: '张总', address: 'zhang@corp.test' }, preview: '附件请查收',
      receivedAt: '2026-12-17T00:00:00.000Z', isRead: true, isStarred: false, hasAttachment: false,
      bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false,
      matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false,
    }
    client.listContacts.mockResolvedValue([item])
    client.listContactAggregations.mockResolvedValue([{
      address: 'zhang@corp.test', name: '张总', customName: '客户', groupBySubject: true,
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

    render(<><Toaster /><ContactsWorkspace client={client} onOpenEmail={onOpenEmail} /></>)

    const list = await screen.findByRole('list', { name: '联系人列表' })
    await userEvent.click(await within(list).findByText('张总'))

    expect(await screen.findByText('聚合邮件')).toBeInTheDocument()
    const groupingMode = screen.getByRole('combobox', { name: '聚合粒度' })
    expect(groupingMode).toHaveTextContent('同发件人下按主题分别聚合')
    await userEvent.click(groupingMode)
    await userEvent.click(await screen.findByRole('option', { name: '按发件人合并为一行' }))
    await waitFor(() => expect(client.setContactAggregation).toHaveBeenCalledWith('zhang@corp.test', true, {
      customName: '客户', groupBySubject: false,
    }))
    expect(screen.getByText('已静音通知')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '复制邮箱地址 zhang@corp.test' }))
    expect(copyText).toHaveBeenCalledWith('zhang@corp.test')

    // Filtering out the selected contact keeps its details open in the right pane.
    await userEvent.type(screen.getByRole('textbox', { name: '搜索姓名、邮箱、公司或备注' }), '不存在的人')
    expect(screen.getByRole('heading', { name: '张总' })).toBeInTheDocument()

    // Clicking correspondence opens that email with contact return metadata.
    await userEvent.click(await screen.findByRole('button', { name: /季度报价单/ }))
    expect(onOpenEmail).toHaveBeenCalledWith(corrEmail, { address: 'zhang@corp.test', name: '张总', returnLabel: '张总' })
  })

  it('shows right-pane selection summary, supports batch compose, Ctrl+A, and removing from active group', async () => {
    const client = testClient([exampleAccount()])
    const onComposeToGroup = vi.fn()
    const g1 = { id: 'g-1', bookId: 'local-default', name: '项目组', sortOrder: 0, memberContactIds: ['c-1', 'c-2'], memberCount: 2, createdAt: '2026-12-01T00:00:00Z', updatedAt: '2026-12-01T00:00:00Z' }
    const c1 = contact({ id: 'c-1', displayName: '张总', emails: [{ address: 'zhang@corp.test', label: '', isPrimary: true }], groupIds: ['g-1'] })
    const c2 = contact({ id: 'c-2', displayName: '李经理', emails: [{ address: 'li@corp.test', label: '', isPrimary: true }], groupIds: ['g-1'] })
    client.listContacts.mockResolvedValue([c1, c2])
    client.listContactGroups.mockResolvedValue([g1])
    client.upsertContactGroup.mockResolvedValue({ ...g1, memberContactIds: ['c-2'], memberCount: 1 })
    const user = userEvent.setup()

    render(<><Toaster /><ContactsWorkspace client={client} onComposeToGroup={onComposeToGroup} /></>)
    const list = await screen.findByRole('list', { name: '联系人列表' })
    await within(list).findByText('张总')

    // Filter by group "项目组".
    await user.click(screen.getByRole('button', { name: '筛选分组' }))
    const popover = document.querySelector<HTMLElement>('[data-slot="popover-content"]')!
    await user.click(within(popover).getByRole('button', { name: /^项目组/ }))

    // Enter multi-select -> right pane switches to SelectionSummary; Ctrl+A selects all visible contacts.
    await user.click(screen.getAllByRole('button', { name: '选择' })[0])
    const detail = within(screen.getByRole('region', { name: '联系人详情' }))
    expect(detail.getByText('点选联系人')).toBeInTheDocument()

    await user.keyboard('{Control>}a{/Control}')
    expect(await detail.findByText('已选 2 位')).toBeInTheDocument()

    // Click "给所选联系人写信" inside the right-pane SelectionSummary.
    await user.click(detail.getByRole('button', { name: '给所选联系人写信' }))
    expect(onComposeToGroup).toHaveBeenCalledWith([
      { name: '张总', address: 'zhang@corp.test' },
      { name: '李经理', address: 'li@corp.test' },
    ])

    // Uncheck c2, then remove c1 from active group "项目组".
    await user.click(within(screen.getByRole('list', { name: '联系人列表' })).getByText('李经理'))
    expect(detail.getByText('已选 1 位')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '从「项目组」移出' }))
    await user.click(await screen.findByRole('menuitem', { name: '从「项目组」移出' }))

    await waitFor(() => expect(client.upsertContactGroup).toHaveBeenCalledWith({
      id: 'g-1',
      name: '项目组',
      memberContactIds: ['c-2'],
    }))
    expect(await screen.findByText('已从「项目组」移出')).toBeInTheDocument()
  })

  it('filters saved contacts by Chinese pinyin initials across name, company, notes, and groups', async () => {
    const client = testClient()
    client.listContacts.mockResolvedValue([
      contact({
        id: 'c-1',
        displayName: '张三',
        emails: [{ address: '13800138000@163.com', label: 'work', isPrimary: true }],
        company: '星海科技',
        notes: '负责华东采购',
        groupIds: ['g-1'],
      }),
      contact({
        id: 'c-2',
        displayName: '李四',
        emails: [{ address: '837492@qq.com', label: 'work', isPrimary: true }],
        company: '南方物流',
        notes: '',
        groupIds: [],
      }),
    ])
    client.listContactGroups.mockResolvedValue([group()])

    render(<><Toaster /><ContactsWorkspace client={client} /></>)

    const list = await screen.findByRole('list', { name: '联系人列表' })
    expect(await within(list).findByText('张三')).toBeInTheDocument()
    expect(within(list).getByText('李四')).toBeInTheDocument()

    const search = screen.getByRole('textbox', { name: '搜索姓名、邮箱、公司或备注' })
    await userEvent.type(search, 'zs')
    expect(within(list).getByText('张三')).toBeInTheDocument()
    expect(within(list).queryByText('李四')).not.toBeInTheDocument()

    await userEvent.clear(search)
    await userEvent.type(search, 'nfwl')
    expect(within(list).getByText('李四')).toBeInTheDocument()
    expect(within(list).queryByText('张三')).not.toBeInTheDocument()

    await userEvent.clear(search)
    await userEvent.type(search, 'hxtd')
    expect(within(list).getByText('张三')).toBeInTheDocument()
    expect(within(list).queryByText('李四')).not.toBeInTheDocument()
  })
})
