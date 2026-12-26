import { act, createEvent, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { useState } from 'react'
import { Toaster } from '@/components/ui/toast'
import { TooltipProvider } from '@/components/ui/tooltip'
import {
  exampleAccount,
  exampleFolderSyncState,
  exampleSyncState,
  testClient,
} from '@/features/accounts/test-fixtures'
import { DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import type { Recipient } from '@/features/composer/address-parse'
import { RecipientField } from '@/features/composer/recipient-field'
import { DEFAULT_ASSISTANT } from '@/features/settings/settings-queries'
import type {
  AiState,
  ConversationPage,
  Draft,
  EmailDetail,
  EmailPage,
  EmailSummary,
  Folder,
  MailAddress,
} from '@/generated/accounts'
import { i18n } from '@/i18n'
import { withTitleBar } from '@/test/title-bar'
import { EmailView } from './email-view'
import { distinctReplyTo } from './format'
import { Workbench } from './workbench'

const account = exampleAccount({ emailAddress: 'work@example.com' })
const inbox: Folder = {
  id: 'inbox',
  accountId: account.id,
  parentId: null,
  name: 'INBOX',
  role: 'inbox',
  selectable: true,
  countsKnown: true,
  unreadCount: 1,
  totalCount: 1,
  archivedCount: 0,
  origin: 'remote',
  archivedUnreadCount: 0,
}

const ALICE: MailAddress = { name: 'Alice', address: 'alice@example.com' }
const BOB: MailAddress = { name: 'Bob', address: 'bob@example.com' }
const CAROL: MailAddress = { name: 'Carol', address: 'carol@example.com' }
const REPLY: MailAddress = { name: 'Reply Desk', address: 'reply@example.com' }

const CONNECTION = {
  id: 'c1',
  providerId: 'openai',
  name: 'OpenAI',
  protocol: 'openaiCompatible' as const,
  baseUrl: 'https://api.openai.com/v1',
  useProxy: false,
  hasKey: true,
}

const readyAi: AiState = {
  connections: [CONNECTION],
  defaultModel: { connectionId: 'c1', modelId: 'gpt-4o-mini', name: 'GPT-4o mini', contextLength: null, outputLength: null },
  translationModel: null,
  route: { kind: 'direct' },
  proxyPasswordSet: false,
}

function makeSummary(overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id: 'm1',
    accountId: account.id,
    folderId: inbox.id,
    subject: '项目进度同步',
    from: ALICE,
    preview: '正文预览',
    receivedAt: '2026-10-18T10:00:00.000Z',
    isRead: true,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    matchSnippet: null,
    to: { addresses: [BOB], total: 1 },
    localOnly: false,
    archived: false,
    ...overrides,
  }
}

function makeDetail(
  summary: EmailSummary = makeSummary(),
  overrides: Partial<EmailDetail> = {},
): EmailDetail {
  return {
    summary,
    to: [BOB],
    cc: [CAROL],
    replyTo: [REPLY],
    attachments: [],
    receivedAs: null,
    bodyFailure: null,
    body: { text: `正文 ${summary.id}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
    ...overrides,
  }
}

function makeDraft(overrides: Partial<Draft> = {}): Draft {
  return {
    id: '11111111-1111-4111-8111-111111111111',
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

function page(items: EmailSummary[]): EmailPage {
  return {
    items,
    nextCursor: null,
    coverage: {
      headersComplete: true,
      bodiesComplete: false,
      indexedBodies: 0,
      syncedAfter: '2026-09-18',
      syncedBefore: null,
      windowCapped: false,
      historyReachedEnd: false,
    },
  }
}

afterEach(() => {
  window.getSelection()?.removeAllRanges()
  vi.restoreAllMocks()
})

describe('distinctReplyTo', () => {
  it('hides empty or redundant reply-to addresses and keeps distinct ones', () => {
    expect(distinctReplyTo(ALICE, [])).toEqual([])
    expect(distinctReplyTo(ALICE, [{ name: null, address: '  ' }])).toEqual([])
    expect(distinctReplyTo(ALICE, [{ name: 'Alice', address: 'ALICE@Example.com' }])).toEqual([])
    expect(distinctReplyTo(ALICE, [REPLY])).toEqual([REPLY])
  })
})

describe('reader address chips and popovers', () => {
  it('renders clickable From/To/Cc/distinct Reply-To in EmailView, hides redundant Reply-To, and copies address', async () => {
    const client = testClient([account])
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    const writeText = vi.fn().mockResolvedValue(undefined)
    const user = userEvent.setup()
    const clipboard: Clipboard | undefined = navigator.clipboard
    if (clipboard) {
      vi.spyOn(clipboard, 'writeText').mockImplementation(writeText)
    } else {
      Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    }

    try {
      const { rerender } = render(
        <TooltipProvider>
          <EmailView
            client={client}
            email={makeDetail()}
            accounts={[account]}
            folders={[inbox]}
            loading={false}
            error={null}
            downloading={false}
            onDownload={vi.fn()}
            onFlag={vi.fn()}
            onClose={vi.fn()}
            onRespond={vi.fn()}
          />
          <Toaster />
        </TooltipProvider>,
      )

      // Compact single-line header surfaces distinct Reply-To even before expanding details.
      expect(screen.getByText('回复给：')).toBeInTheDocument()
      expect(screen.getByRole('button', { name: 'Reply Desk <reply@example.com>' })).toBeInTheDocument()

      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))

      const fromButtons = screen.getAllByRole('button', { name: 'Alice <alice@example.com>' })
      expect(fromButtons).toHaveLength(1)
      const fullFromTrigger = fromButtons[0]
      expect(within(fullFromTrigger).getByText('Alice')).toHaveClass('font-bold')
      expect(within(fullFromTrigger).getByText('alice@example.com')).toHaveClass('text-blue-600')
      expect(fullFromTrigger).not.toHaveTextContent('<alice@example.com>')

      const toTrigger = screen.getByRole('button', { name: 'Bob <bob@example.com>' })
      expect(toTrigger).toHaveClass('text-blue-600')
      expect(within(toTrigger).getByText('Bob')).toHaveClass('font-semibold')
      expect(within(toTrigger).getByText('<bob@example.com>')).toBeInTheDocument()

      expect(screen.getByText('收件人')).toBeInTheDocument()
      expect(screen.getByText('抄送')).toBeInTheDocument()
      expect(screen.getByRole('button', { name: 'Carol <carol@example.com>' })).toBeInTheDocument()
      expect(screen.getByText('位置')).toBeInTheDocument()
      expect(screen.getByText(/收件箱/)).toBeInTheDocument()

      await user.click(fromButtons[0])
      const card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
      expect(within(card).getByText('Alice')).toHaveClass('select-text')
      expect(within(card).getByText('alice@example.com')).toHaveClass('select-text')
      expect(within(card).queryByRole('switch', { name: '自动摘要' })).not.toBeInTheDocument()
      await user.click(within(card).getByRole('button', { name: '复制邮箱地址' }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('alice@example.com'))
      expect(await screen.findByText('已复制邮箱地址')).toBeInTheDocument()
      await user.click(within(card).getByRole('button', { name: '复制姓名与地址' }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith('Alice <alice@example.com>'))
      expect(await screen.findByText('已复制姓名与邮箱地址')).toBeInTheDocument()

      rerender(
        <TooltipProvider>
          <EmailView
            client={client}
            email={makeDetail(makeSummary(), { replyTo: [{ name: 'Alice', address: 'ALICE@example.com' }] })}
            accounts={[account]}
            folders={[inbox]}
            loading={false}
            error={null}
            downloading={false}
            onDownload={vi.fn()}
            onFlag={vi.fn()}
            onClose={vi.fn()}
            onRespond={vi.fn()}
          />
          <Toaster />
        </TooltipProvider>,
      )
      expect(screen.queryByText('回复给：')).not.toBeInTheDocument()
    } finally {
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
      else Reflect.deleteProperty(navigator, 'clipboard')
    }
  })

  it('keeps sender inline without duplicating the address when the display name is absent or equals the address', () => {
    const client = testClient([account])
    const renderView = (from: MailAddress) => (
      <TooltipProvider>
        <EmailView
          client={client}
          email={makeDetail(makeSummary({ from }))}
          accounts={[account]}
          folders={[inbox]}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
        />
      </TooltipProvider>
    )
    const { rerender } = render(renderView(ALICE))
    const namedButton = screen.getByRole('button', { name: 'Alice <alice@example.com>' })
    expect(Array.from(namedButton.children).map((child) => child.textContent)).toEqual([
      'Alice',
      'alice@example.com',
    ])

    const addressOnly: MailAddress = { name: null, address: 'plain@example.com' }
    rerender(renderView(addressOnly))
    const addressOnlyButton = screen.getByRole('button', { name: addressOnly.address })
    expect(Array.from(addressOnlyButton.children).map((child) => child.textContent)).toEqual([
      addressOnly.address,
    ])

    rerender(renderView({ name: 'PLAIN@example.com', address: addressOnly.address }))
    const duplicateNameButton = screen.getByRole('button', { name: addressOnly.address })
    expect(Array.from(duplicateNameButton.children).map((child) => child.textContent)).toEqual([
      addressOnly.address,
    ])
  })

  it('shows a compact second-row recipient summary with up to five names and accurate remaining counts in zh-CN and en', async () => {
    const client = testClient([account])
    const renderView = (detail: EmailDetail) => (
      <TooltipProvider>
        <EmailView
          client={client}
          email={detail}
          accounts={[account]}
          folders={[inbox]}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
        />
      </TooltipProvider>
    )
    const user = userEvent.setup()
    const { rerender } = render(renderView(makeDetail(makeSummary(), {
      to: [BOB, CAROL, ALICE],
      cc: [REPLY],
      replyTo: [],
    })))

    expect(screen.getByText('收件人：')).toBeInTheDocument()
    expect(screen.getByText('Bob，Carol，Alice，Reply Desk')).toBeInTheDocument()

    const many = Array.from({ length: 6 }, (_, index) => ({
      name: `Person ${index + 1}`,
      address: `p${index + 1}@example.com`,
    }))
    rerender(renderView(makeDetail(makeSummary(), { to: many, cc: [], replyTo: [] })))
    expect(screen.getByText('Person 1，Person 2，Person 3，Person 4，Person 5 +1 人')).toBeInTheDocument()

    try {
      await act(async () => { await i18n.changeLanguage('en') })
      expect(screen.getByText('To:')).toBeInTheDocument()
      expect(screen.getByText('Person 1, Person 2, Person 3, Person 4, Person 5 +1 more')).toBeInTheDocument()
    } finally {
      await act(async () => { await i18n.changeLanguage('zh-CN') })
    }

    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    const toggle = screen.getByRole('button', { name: '收起收件人详情' })
    expect(toggle).toHaveAttribute('aria-expanded', 'true')
    const details = screen.getByText('位置').closest('dl')!
    expect(within(details).queryByText(/\+1 人/)).not.toBeInTheDocument()
    expect(within(details).getByRole('button', { name: 'Person 6 <p6@example.com>' })).toBeInTheDocument()
    expect(within(details).getByText('收件人')).toBeInTheDocument()
    expect(within(details).getByText('位置')).toBeInTheDocument()
  })

  it('activates inactive ConversationView card on compact sender click and exposes expanded From/To/Cc/Reply-To chips', async () => {
    const client = testClient([account])
    const m1 = makeSummary({ id: 'm1', receivedAt: '2026-10-18T08:00:00.000Z' })
    const m2 = makeSummary({
      id: 'm2',
      receivedAt: '2026-10-18T09:00:00.000Z',
      from: { name: 'Frank', address: 'frank@example.com' },
    })
    const conversation: ConversationPage = { messages: [m1, m2], possiblyIncomplete: false }
    const details: Record<string, EmailDetail> = {
      m1: makeDetail(m1),
      m2: makeDetail(m2, { to: [ALICE], cc: [], replyTo: [] }),
    }
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(page([m2]))
    client.getEmail.mockImplementation(async (id) => details[id] ?? details.m2)
    client.getConversation.mockResolvedValue(conversation)

    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()
    expect(await screen.findByText('正文 m2')).toBeInTheDocument()
    expect(screen.getByText('正文 m2').closest('article')).toHaveAttribute('data-active', 'true')

    // Clicking the compact sender chip on an inactive card activates that card and opens the popover.
    await user.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    expect(await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })).toBeInTheDocument()
    expect(screen.getByText('正文 m1').closest('article')).toHaveAttribute('data-active', 'true')

    // Expand m1's recipient summary to reveal clickable To/Cc/Reply-To chips, and verify clicking inside details does not collapse the card.
    await user.keyboard('{Escape}')
    const m1Card = screen.getByText('正文 m1').closest('article')!
    await user.click(within(m1Card).getByRole('button', { name: '展开收件人详情' }))
    expect(within(m1Card).getByRole('button', { name: 'Bob <bob@example.com>' })).toBeInTheDocument()
    expect(within(m1Card).getByRole('button', { name: 'Carol <carol@example.com>' })).toBeInTheDocument()
    expect(within(m1Card).getByRole('button', { name: 'Reply Desk <reply@example.com>' })).toBeInTheDocument()
    await user.click(within(m1Card).getByText('位置'))
    expect(within(m1Card).getByText('正文 m1')).toBeInTheDocument()
    expect(within(m1Card).getByRole('button', { name: '收起收件人详情' })).toBeInTheDocument()
  })

  it('supports compose (+Shift), view contact, search exit from contact view, group, notifications, auto-summary, and Escape in Workbench', async () => {
    const client = testClient([account])
    const summary = makeSummary()
    const emailDetail = makeDetail(summary)
    client.listFolders.mockResolvedValue([inbox])
    client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState('inbox')] })])
    client.listEmails.mockResolvedValue(page([summary]))
    client.getEmail.mockResolvedValue(emailDetail)
    client.aiState.mockResolvedValue(readyAi)
    client.createDraft.mockImplementation(async (req) => makeDraft({ to: req.to ?? [] }))
    client.getDraft.mockImplementation(async () => makeDraft())

    const user = userEvent.setup()
    render(<>{withTitleBar(<Workbench client={client} />)}<Toaster /></>)

    const list = await screen.findByRole('list', { name: '邮件列表' })
    await user.click(within(list).getAllByRole('listitem')[0])
    expect(await screen.findByText('正文 m1')).toBeInTheDocument()

    // 1. Escape closes only the open popover, keeping the opened email open.
    await user.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    expect(await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })).toBeInTheDocument()
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'alice@example.com 联系人卡片' })).not.toBeInTheDocument())
    expect(screen.getByText('正文 m1')).toBeInTheDocument()

    // 2. Group mail, New mail notifications, and Auto-summary switches when AI assistant is usable.
    await user.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    let card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })

    await user.click(within(card).getByRole('switch', { name: '聚合邮件' }))
    await waitFor(() => expect(client.setContactAggregation).toHaveBeenCalledWith(
      'alice@example.com',
      true,
    ))

    await user.click(within(card).getByRole('switch', { name: '新邮件通知' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({
      notifications: {
        ...DEFAULT_NOTIFICATIONS,
        mutedSenders: ['alice@example.com'],
      },
    }))

    const autoSummarySwitch = await within(card).findByRole('switch', { name: '自动摘要' })
    await user.click(autoSummarySwitch)
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledWith({
      assistant: expect.objectContaining({
        summary: expect.objectContaining({ senders: ['alice@example.com'] }),
      }),
    }))

    await user.keyboard('{Escape}')

    // 3. View contact hides "查看此联系人的邮件" for that active contact and keeps split reader open;
    // clicking Search exits Contact view rather than searching within the old contact's fromAddress.
    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    const bobChip = screen.getByRole('button', { name: 'Bob <bob@example.com>' })
    await user.click(bobChip)
    card = await screen.findByRole('dialog', { name: 'bob@example.com 联系人卡片' })
    await user.click(within(card).getByRole('button', { name: '查看此联系人的邮件' }))
    await waitFor(() => expect(client.listEmails).toHaveBeenCalledWith(
      expect.objectContaining({ correspondentAddresses: ['bob@example.com'] }),
    ))
    expect(screen.getByText('正文 m1')).toBeInTheDocument()

    await user.click(bobChip)
    card = await screen.findByRole('dialog', { name: 'bob@example.com 联系人卡片' })
    expect(within(card).queryByRole('button', { name: '查看此联系人的邮件' })).not.toBeInTheDocument()
    await user.keyboard('{Escape}')

    await user.click(screen.getByRole('button', { name: 'Carol <carol@example.com>' }))
    card = await screen.findByRole('dialog', { name: 'carol@example.com 联系人卡片' })
    await user.click(within(card).getByRole('button', { name: '搜索相关邮件' }))
    await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(
      expect.objectContaining({
        text: 'carol@example.com',
        fromAddress: null,
      }),
    ))

    // 4. Compose to Bob: default openMode is 'window' -> normal click calls openComposer; Shift+click flips to inline.
    await user.click(bobChip)
    card = await screen.findByRole('dialog', { name: 'bob@example.com 联系人卡片' })
    await user.click(within(card).getByRole('button', { name: '撰写邮件' }))
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({
      accountId: account.id,
      to: [{ name: 'Bob', address: 'bob@example.com' }],
    })))
    await waitFor(() => expect(client.openComposer).toHaveBeenCalledExactlyOnceWith(
      '11111111-1111-4111-8111-111111111111',
      true,
    ))

    await user.click(bobChip)
    card = await screen.findByRole('dialog', { name: 'bob@example.com 联系人卡片' })
    await user.keyboard('{Shift>}')
    await user.click(within(card).getByRole('button', { name: '撰写邮件' }))
    await user.keyboard('{/Shift}')
    await waitFor(() => expect(client.createDraft).toHaveBeenCalledTimes(2))
    expect(client.openComposer).toHaveBeenCalledTimes(1)
  })

  it('hides auto-summary for excluded accounts and disables notification toggle when muted at account or global level', async () => {
    const client = testClient([account])
    client.aiState.mockResolvedValue(readyAi)
    await client.updateSettings({
      assistant: { ...DEFAULT_ASSISTANT, enabled: true, excludedAccounts: [account.id] },
      notifications: { ...DEFAULT_NOTIFICATIONS, mutedAccounts: [account.id] },
    })
    client.updateSettings.mockClear()

    const user = userEvent.setup()
    const first = render(
      <TooltipProvider>
        <EmailView
          client={client}
          email={makeDetail()}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
        />
      </TooltipProvider>,
    )

    await user.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    let card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
    expect(within(card).queryByRole('switch', { name: '自动摘要' })).not.toBeInTheDocument()
    expect(await within(card).findByText('当前邮箱已静音')).toBeInTheDocument()
    const accountMutedSwitch = within(card).getByRole('switch', { name: '新邮件通知' })
    expect(accountMutedSwitch).toHaveAttribute('aria-disabled', 'true')
    await user.click(accountMutedSwitch)
    expect(client.updateSettings).not.toHaveBeenCalled()
    first.unmount()

    const client2 = testClient([account])
    await client2.updateSettings({
      notifications: { ...DEFAULT_NOTIFICATIONS, enabled: false },
    })
    render(
      <TooltipProvider>
        <EmailView
          client={client2}
          email={makeDetail()}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
        />
      </TooltipProvider>,
    )

    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    await user.click(screen.getByRole('button', { name: 'Bob <bob@example.com>' }))
    card = await screen.findByRole('dialog', { name: 'bob@example.com 联系人卡片' })
    expect(await within(card).findByText('全局通知已关闭')).toBeInTheDocument()
    expect(within(card).getByRole('switch', { name: '新邮件通知' })).toHaveAttribute('aria-disabled', 'true')
  })

  it('supports priority switch, priorityOnly notification hint, own-address guard, and block/unblock callbacks', async () => {
    const client = testClient([account])
    await client.updateSettings({
      notifications: { ...DEFAULT_NOTIFICATIONS, priorityOnly: true },
    })
    const onSetPriority = vi.fn()
    const onBlock = vi.fn()
    const onUnblock = vi.fn()
    const user = userEvent.setup()

    const first = render(
      <TooltipProvider>
        <EmailView
          client={client}
          email={makeDetail()}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
          addressActions={{
            isPriority: (addr) => addr === 'bob@example.com',
            onSetPriority,
            isBlocked: (addr) => addr === 'carol@example.com',
            onBlock,
            onUnblock,
            isOwnAddress: (addr) => addr === 'reply@example.com',
          }}
        />
      </TooltipProvider>,
    )

    // Non-priority sender gets priorityOnly hint and offers priority switch + block button.
    await user.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    let card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
    expect(await within(card).findByText('已开启仅优先发件人发送通知')).toBeInTheDocument()
    await user.click(within(card).getByRole('switch', { name: '标记为优先' }))
    expect(onSetPriority).toHaveBeenCalledWith(ALICE, true)
    await user.click(within(card).getByRole('button', { name: '屏蔽发件人' }))
    expect(onBlock).toHaveBeenCalledWith(ALICE)

    // Blocked sender offers Unblock and no Block button.
    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    await user.click(screen.getByRole('button', { name: 'Carol <carol@example.com>' }))
    card = await screen.findByRole('dialog', { name: 'carol@example.com 联系人卡片' })
    expect(within(card).queryByRole('button', { name: '屏蔽发件人' })).not.toBeInTheDocument()
    await user.click(within(card).getByRole('button', { name: '解除屏蔽' }))
    expect(onUnblock).toHaveBeenCalledWith(CAROL)

    // Own address never offers Block.
    await user.click(screen.getByRole('button', { name: 'Reply Desk <reply@example.com>' }))
    card = await screen.findByRole('dialog', { name: 'reply@example.com 联系人卡片' })
    expect(within(card).queryByRole('button', { name: '屏蔽发件人' })).not.toBeInTheDocument()
    first.unmount()
  })

  it('offers category pill dropdown and conditional show-in-main-list switch in AddressPopover', async () => {
    const client = testClient([account])
    const onSetSenderCategory = vi.fn()
    const onSetShowInMainList = vi.fn()
    const user = userEvent.setup()

    render(
      <TooltipProvider>
        <EmailView
          client={client}
          email={makeDetail()}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
          addressActions={{
            isPriority: (addr) => addr === 'bob@example.com',
            getSenderCategory: (addr) => {
              if (addr === 'alice@example.com') return { effective: 'notifications', override: 'notifications', showInMainList: false }
              if (addr === 'bob@example.com') return { effective: 'newsletters', override: null, showInMainList: false }
              return { effective: 'personal', override: null, showInMainList: false }
            },
            onSetSenderCategory,
            onSetShowInMainList,
          }}
        />
      </TooltipProvider>,
    )

    // Non-personal, non-priority sender shows enabled main-list switch and category dropdown with reset.
    await user.click(screen.getByRole('button', { name: 'Alice <alice@example.com>' }))
    let card = await screen.findByRole('dialog', { name: 'alice@example.com 联系人卡片' })
    const mainListSwitch = within(card).getByRole('switch', { name: '在主列表中显示' })
    expect(mainListSwitch).not.toBeChecked()
    expect(mainListSwitch).not.toHaveAttribute('aria-disabled', 'true')
    await user.click(mainListSwitch)
    expect(onSetShowInMainList).toHaveBeenCalledWith(ALICE, true)

    await user.click(within(card).getByRole('button', { name: '更改发件人分类' }))
    await user.click(await screen.findByText('恢复自动判断'))
    expect(onSetSenderCategory).toHaveBeenCalledWith(ALICE, null)

    // Priority sender in non-personal category has main-list switch checked & disabled with hint.
    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    await user.click(screen.getByRole('button', { name: 'Bob <bob@example.com>' }))
    card = await screen.findByRole('dialog', { name: 'bob@example.com 联系人卡片' })
    const priorityMainList = within(card).getByRole('switch', { name: '在主列表中显示' })
    expect(priorityMainList).toBeChecked()
    expect(priorityMainList).toHaveAttribute('aria-disabled', 'true')
    expect(within(card).getByText('优先发件人始终在主列表中显示')).toBeInTheDocument()

    // Personal sender hides the show-in-main-list switch.
    await user.click(screen.getByRole('button', { name: 'Carol <carol@example.com>' }))
    card = await screen.findByRole('dialog', { name: 'carol@example.com 联系人卡片' })
    expect(within(card).queryByRole('switch', { name: '在主列表中显示' })).not.toBeInTheDocument()
  })
})

function setClipboard(writeText = vi.fn().mockResolvedValue(undefined)) {
  const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
  return {
    writeText,
    restore() {
      if (original) Object.defineProperty(navigator, 'clipboard', original)
      else Reflect.deleteProperty(navigator, 'clipboard')
    },
  }
}

function breakClipboard() {
  const clipboard = setClipboard(vi.fn().mockRejectedValue(new Error('clipboard denied')))
  const originalExecCommand = Object.getOwnPropertyDescriptor(document, 'execCommand')
  Object.defineProperty(document, 'execCommand', { configurable: true, value: undefined })
  return () => {
    clipboard.restore()
    if (originalExecCommand) Object.defineProperty(document, 'execCommand', originalExecCommand)
    else Reflect.deleteProperty(document, 'execCommand')
  }
}

function renderEmailDetail(detail: EmailDetail) {
  const client = testClient([account])
  return render(
    <TooltipProvider>
      <EmailView
        client={client}
        email={detail}
        accounts={[account]}
        folders={[inbox]}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
      />
      <Toaster />
    </TooltipProvider>,
  )
}

function domRect(left: number, top: number, width: number, height: number): DOMRect {
  return {
    x: left,
    y: top,
    left,
    top,
    width,
    height,
    right: left + width,
    bottom: top + height,
    toJSON: () => ({}),
  } as DOMRect
}

function layoutAddressRow(row: HTMLElement, count: number) {
  const items = Array.from(row.querySelectorAll<HTMLElement>('[data-reader-address-index]'))
  expect(items).toHaveLength(count)
  vi.spyOn(row, 'getBoundingClientRect').mockReturnValue(domRect(0, 0, 1000, 32))
  items.forEach((item, index) => {
    vi.spyOn(item, 'getBoundingClientRect').mockReturnValue(domRect(index * 90, 4, 80, 20))
  })
  return items
}

const pointerMouse = { pointerId: 1, pointerType: 'mouse', isPrimary: true } as const

function sweepAddressRow(target: Element, fromX: number, toX: number) {
  fireEvent.pointerDown(target, { ...pointerMouse, button: 0, buttons: 1, clientX: fromX, clientY: 12 })
  fireEvent.pointerMove(window, { ...pointerMouse, buttons: 1, clientX: toX, clientY: 12 })
  fireEvent.pointerUp(window, { ...pointerMouse, button: 0, clientX: toX, clientY: 12 })
}

function PasteHarness() {
  const [value, setValue] = useState<Recipient[]>([])
  return (
    <>
      <RecipientField label="新邮件收件人" value={value} onChange={setValue} />
      <output aria-label="pasted-recipients">{value.map((item) => item.address).join(', ')}</output>
      <output aria-label="pasted-has-names">{String(value.some((item) => item.name !== null))}</output>
    </>
  )
}

describe('reader recipient batch copy', () => {
  it('copies the full folded To/Cc lists as bare addresses and pastes back into Compose', async () => {
    const user = userEvent.setup()
    const clipboard = setClipboard()
    const to: MailAddress[] = [
      { name: 'Doe, "Jo"', address: 'jo@example.test' },
      { name: 'Person 2', address: 'p2@example.test' },
      { name: 'Person 3', address: 'p3@example.test' },
      { name: 'Person 4', address: 'p4@example.test' },
      { name: 'Person 5', address: 'p5@example.test' },
      { name: 'Person 6', address: 'p6@example.test' },
    ]
    const cc: MailAddress[] = [
      { name: 'Carol', address: 'carol@example.test' },
      { name: 'Dana', address: 'dana@example.test' },
    ]
    let view: ReturnType<typeof render> | null = null
    try {
      view = renderEmailDetail(makeDetail(makeSummary(), { to, cc, replyTo: [REPLY] }))
      expect(screen.getByText('Doe, "Jo"，Person 2，Person 3，Person 4，Person 5 +3 人')).toBeInTheDocument()
      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))

      const expectedTo = 'jo@example.test, p2@example.test, p3@example.test, p4@example.test, p5@example.test, p6@example.test'
      await user.click(screen.getByRole('button', { name: '复制全部收件人邮箱地址（6 个）' }))
      await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledWith(expectedTo))
      expect(await screen.findByText('已复制 6 个邮箱地址')).toBeInTheDocument()

      await user.click(screen.getByRole('button', { name: '复制全部抄送邮箱地址（2 个）' }))
      await waitFor(() => expect(clipboard.writeText).toHaveBeenLastCalledWith('carol@example.test, dana@example.test'))
      expect(await screen.findByText('已复制 2 个邮箱地址')).toBeInTheDocument()

      await user.click(screen.getByRole('button', { name: '复制全部回复给邮箱地址（1 个）' }))
      await waitFor(() => expect(clipboard.writeText).toHaveBeenLastCalledWith('reply@example.com'))
      expect(await screen.findByText('已复制 1 个邮箱地址')).toBeInTheDocument()

      const personChip = screen.getByRole('button', { name: 'Person 2 <p2@example.test>' })
      expect(personChip.tagName).toBe('SPAN')
      expect(personChip).toHaveAttribute('tabindex', '0')
      expect(personChip).toHaveStyle({ userSelect: 'text' })
      fireEvent.contextMenu(personChip, { clientX: 20, clientY: 20 })
      const menu = await screen.findByRole('menu', { name: 'p2@example.test 地址菜单' })
      await user.click(within(menu).getByRole('menuitem', { name: '复制邮箱地址' }))
      await waitFor(() => expect(clipboard.writeText).toHaveBeenLastCalledWith('p2@example.test'))
      personChip.focus()
      await user.keyboard('{Enter}')
      expect(await screen.findByRole('dialog', { name: 'p2@example.test 联系人卡片' })).toBeInTheDocument()
      await user.keyboard('{Escape}')
      await waitFor(() => expect(screen.queryByRole('dialog', { name: 'p2@example.test 联系人卡片' })).not.toBeInTheDocument())

      view.unmount()
      view = null
      render(
        <TooltipProvider>
          <PasteHarness />
        </TooltipProvider>,
      )
      const input = screen.getByRole('combobox', { name: '新邮件收件人' })
      await user.click(input)
      await user.paste(expectedTo)
      expect(screen.getByLabelText('pasted-recipients')).toHaveTextContent(expectedTo)
      expect(screen.getByLabelText('pasted-has-names')).toHaveTextContent('false')
    } finally {
      view?.unmount()
      clipboard.restore()
    }
  })

  it('deduplicates copied addresses case-insensitively and keeps first-seen order', async () => {
    const user = userEvent.setup()
    const clipboard = setClipboard()
    try {
      renderEmailDetail(makeDetail(makeSummary(), {
        to: [
          { name: 'Doe, Jo', address: 'jo@example.test' },
          { name: 'Beta', address: 'beta@example.test' },
          { name: 'Duplicate', address: ' JO@EXAMPLE.TEST ' },
          { name: 'Gamma', address: 'gamma@example.test' },
          { name: 'Beta again', address: 'BETA@example.test' },
        ],
        cc: [],
        replyTo: [],
      }))
      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
      await user.click(screen.getByRole('button', { name: '复制全部收件人邮箱地址（3 个）' }))
      await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledWith('jo@example.test, beta@example.test, gamma@example.test'))
      expect(await screen.findByText('已复制 3 个邮箱地址')).toBeInTheDocument()
    } finally {
      clipboard.restore()
    }
  })

  it('marquee-selects a subset, suppresses the trailing contact-card click, and copies only selected addresses', async () => {
    const user = userEvent.setup()
    const clipboard = setClipboard()
    try {
      renderEmailDetail(makeDetail(makeSummary(), { to: [ALICE, BOB, CAROL], cc: [], replyTo: [] }))
      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
      const row = screen.getByRole('group', { name: '收件人' })
      const items = layoutAddressRow(row, 3)

      sweepAddressRow(row, 300, 100)

      expect(items[0]).not.toHaveAttribute('data-selected')
      expect(items[1]).toHaveAttribute('data-selected')
      expect(items[2]).toHaveAttribute('data-selected')
      const status = within(row).getByRole('status')
      expect(status).toHaveAttribute('aria-live', 'polite')
      expect(status).toHaveTextContent('已选 2 个地址')

      fireEvent.click(within(items[1]).getByRole('button'))
      expect(screen.queryByRole('dialog', { name: 'bob@example.com 联系人卡片' })).not.toBeInTheDocument()
      expect(status).toHaveTextContent('已选 2 个地址')

      await user.click(within(row).getByRole('button', { name: '复制所选的 2 个收件人邮箱地址' }))
      await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledWith('bob@example.com, carol@example.com'))
      expect(await screen.findByText('已复制 2 个邮箱地址')).toBeInTheDocument()
    } finally {
      clipboard.restore()
    }
  })

  it('supports modifier-click selection and keyboard copy, and ignores box selection on touch', async () => {
    const user = userEvent.setup()
    const clipboard = setClipboard()
    try {
      renderEmailDetail(makeDetail(makeSummary(), { to: [ALICE, BOB, CAROL], cc: [], replyTo: [] }))
      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
      const row = screen.getByRole('group', { name: '收件人' })
      const items = layoutAddressRow(row, 3)

      fireEvent.pointerDown(row, { ...pointerMouse, pointerType: 'touch', button: 0, buttons: 1, clientX: 300, clientY: 12 })
      fireEvent.pointerMove(window, { ...pointerMouse, pointerType: 'touch', clientX: 10, clientY: 12 })
      fireEvent.pointerUp(window, { ...pointerMouse, pointerType: 'touch', button: 0, clientX: 10, clientY: 12 })
      expect(items.some((item) => item.hasAttribute('data-selected'))).toBe(false)

      await user.keyboard('{Shift>}')
      await user.click(within(items[0]).getByRole('button'))
      await user.keyboard('{/Shift}')
      fireEvent.click(within(items[2]).getByRole('button'), { metaKey: true })
      expect(within(items[0]).getByRole('button')).toHaveAttribute('aria-pressed', 'true')
      expect(items[1]).not.toHaveAttribute('data-selected')
      expect(items[2]).toHaveAttribute('data-selected')
      const status = within(row).getByRole('status')
      expect(status).toHaveTextContent('已选 2 个地址')

      fireEvent.keyDown(within(items[2]).getByRole('button'), { key: 'c', metaKey: true })
      await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledWith('alice@example.com, carol@example.com'))

      fireEvent.keyDown(within(items[0]).getByRole('button'), { key: ' ', shiftKey: true })
      expect(items[0]).not.toHaveAttribute('data-selected')
      expect(status).toHaveTextContent('已选 1 个地址')

      fireEvent.pointerDown(document.body, { button: 0 })
      expect(status).toHaveTextContent('')

      fireEvent.keyDown(within(items[1]).getByRole('button'), { key: ' ', shiftKey: true })
      expect(items[1]).toHaveAttribute('data-selected')
      const firstChip = within(items[1]).getByRole('button')
      firstChip.focus()
      fireEvent.blur(firstChip, { relatedTarget: document.body })
      expect(items[1]).not.toHaveAttribute('data-selected')

      fireEvent.keyDown(within(items[1]).getByRole('button'), { key: ' ', shiftKey: true })
      expect(items[1]).toHaveAttribute('data-selected')
      fireEvent.keyDown(window, { key: 'Escape' })
      expect(items[1]).not.toHaveAttribute('data-selected')
    } finally {
      clipboard.restore()
    }
  })

  it('canonicalizes a native text-selection copy and suppresses the contact-card click', async () => {
    const user = userEvent.setup()
    renderEmailDetail(makeDetail(makeSummary(), { to: [ALICE, BOB, CAROL], cc: [], replyTo: [] }))
    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    const row = screen.getByRole('group', { name: '收件人' })
    const items = layoutAddressRow(row, 3)

    const range = document.createRange()
    range.setStartBefore(items[0])
    range.setEndAfter(items[1])
    const selection = window.getSelection()!
    selection.removeAllRanges()
    selection.addRange(range)
    fireEvent(document, new Event('selectionchange'))
    const status = within(row).getByRole('status')
    expect(status).toHaveTextContent('已选 2 个地址')

    fireEvent.click(within(items[1]).getByRole('button'))
    expect(screen.queryByRole('dialog', { name: 'bob@example.com 联系人卡片' })).not.toBeInTheDocument()

    const setData = vi.fn()
    const copyEvent = createEvent.copy(document)
    Object.defineProperty(copyEvent, 'clipboardData', { value: { setData } })
    fireEvent(document, copyEvent)
    expect(setData).toHaveBeenCalledWith('text/plain', 'alice@example.com, bob@example.com')
    selection.removeAllRanges()
  })

  it('shows an error toast when copying addresses fails', async () => {
    const user = userEvent.setup()
    const restoreClipboard = breakClipboard()
    try {
      renderEmailDetail(makeDetail(makeSummary(), { to: [ALICE, BOB], cc: [], replyTo: [] }))
      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
      await user.click(screen.getByRole('button', { name: '复制全部收件人邮箱地址（2 个）' }))
      await waitFor(() => expect(document.querySelector('[data-type="error"]')).toHaveTextContent('无法复制邮箱地址'))
    } finally {
      restoreClipboard()
    }
  })
})
