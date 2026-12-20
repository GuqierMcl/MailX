import type { DraftSummary, OutboxItem } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { render, screen } from '@/test/render'
import { describe, expect, it } from 'vitest'
import { DraftPlaceholder, OutboxPlaceholder } from './compose-details'
import { DraftList, OutboxList } from './compose-lists'

// `Empty` is flex-1: it only centres when the pane around it is a full-height flex column.
function fillsPane(node: HTMLElement) {
  const pane = node.closest('[data-slot=list-empty], [data-slot=detail-empty]')
  expect(pane).not.toBeNull()
  expect(pane).toHaveClass('flex', 'h-full', 'flex-col')
  expect(pane).toContainElement(node.closest('[data-slot=empty]'))
}

describe('empty states fill their pane', () => {
  it('keeps the 草稿 title above a centred empty state', () => {
    render(<DraftList client={testClient()} drafts={[]} loading={false} error={null} accounts={[]} selectedId={null} onSelect={() => undefined} />)
    expect(screen.getByRole('heading', { name: '草稿' })).toBeInTheDocument()
    fillsPane(screen.getByText('没有草稿'))
  })

  it('keeps the 发件箱 title above a centred empty state', () => {
    render(<OutboxList items={[]} loading={false} error={null} accounts={[]} selectedId={null} onSelect={() => undefined} />)
    expect(screen.getByRole('heading', { name: '发件箱' })).toBeInTheDocument()
    fillsPane(screen.getByText('发件箱是空的'))
  })

  it('keeps the title above a load error', () => {
    render(<DraftList client={testClient()} drafts={undefined} loading={false} error="坏了" accounts={[]} selectedId={null} onSelect={() => undefined} />)
    expect(screen.getByRole('heading', { name: '草稿' })).toBeInTheDocument()
    fillsPane(screen.getByText('无法加载草稿'))
  })

  it('centres the detail placeholders', () => {
    render(<><DraftPlaceholder /><OutboxPlaceholder /></>)
    fillsPane(screen.getByText('未选择草稿'))
    fillsPane(screen.getByText('未选择邮件'))
  })
})

describe('compose lists follow list density', () => {
  const draft: DraftSummary = {
    id: 'draft-1',
    accountId: 'acc-1',
    senderAddress: null,
    kind: 'new',
    sourceEmailId: null,
    to: [{ name: 'Alice', address: 'alice@example.com' }],
    subject: '草稿主题',
    preview: '正文摘要',
    revision: 1,
    origin: 'user',
    updatedAt: '2026-12-01T08:00:00Z',
  }
  const outboxItem: OutboxItem = {
    id: 'outbox-1',
    draftId: 'draft-1',
    accountId: 'acc-1',
    senderEmailAddress: 'me@example.com',
    messageId: '<msg-1@example.com>',
    subject: '待发主题',
    recipients: ['bob@example.com'],
    recipientCount: 1,
    state: 'queued',
    notBefore: '2026-12-01T08:00:00Z',
    scheduledAt: null,
    dataStartedAt: null,
    attempts: 0,
    nextAttemptAt: null,
    firstQueuedAt: '2026-12-01T08:00:00Z',
    error: null,
    acceptedAt: null,
    serverReply: null,
    serverCopyMessageId: null, copyStatus: 'notNeeded', copyError: null,
    resolution: null,
    supersededBy: null,
    createdAt: '2026-12-01T08:00:00Z',
    updatedAt: '2026-12-01T08:00:00Z',
  }

  it.each([
    ['compact', 'gap-0.5', 'py-1.5'],
    ['default', 'gap-1', 'py-2'],
    ['comfortable', 'gap-2', 'py-3'],
  ] as const)('applies %s spacing to DraftList and OutboxList', (listDensity, listGap, rowPadding) => {
    const { rerender } = render(
      <DraftList client={testClient()} drafts={[draft]} loading={false} error={null} accounts={null} selectedId={null} listDensity={listDensity} onSelect={() => undefined} />,
    )
    expect(screen.getByRole('list', { name: '草稿列表' })).toHaveClass(listGap)
    expect(screen.getByRole('listitem')).toHaveAttribute('data-density', listDensity)
    expect(screen.getByRole('listitem')).toHaveClass(rowPadding)

    rerender(
      <OutboxList items={[outboxItem]} loading={false} error={null} accounts={null} selectedId={null} listDensity={listDensity} onSelect={() => undefined} />,
    )
    expect(screen.getByRole('list', { name: '发件箱列表' })).toHaveClass(listGap)
    expect(screen.getByRole('listitem')).toHaveAttribute('data-density', listDensity)
    expect(screen.getByRole('listitem')).toHaveClass(rowPadding)
  })

  it('shows account ownership in DraftList and OutboxList across name, bar, and icon modes', () => {
    const account = exampleAccount({ id: 'acc-1', displayName: '工作邮箱', emailAddress: 'work@example.com', color: '#2563eb' })
    const { container, rerender } = render(
      <DraftList client={testClient()} drafts={[draft]} loading={false} error={null} accounts={[account]} selectedId={null} mailboxLabel="name" onSelect={() => undefined} />,
    )
    expect(container.querySelector('[data-slot="account-tag"]')).toHaveStyle({ '--account-color': '#2563eb' })
    expect(screen.getByText('工作邮箱')).toBeInTheDocument()

    rerender(
      <DraftList client={testClient()} drafts={[draft]} loading={false} error={null} accounts={[account]} selectedId={null} mailboxLabel="bar" onSelect={() => undefined} />,
    )
    expect(container.querySelector('[data-slot="mailbox-bar"]')).toHaveStyle({ '--account-color': '#2563eb' })
    expect(screen.getByText('所属邮箱：工作邮箱 <work@example.com>')).toHaveClass('sr-only')

    rerender(
      <OutboxList items={[outboxItem]} loading={false} error={null} accounts={[account]} selectedId={null} mailboxLabel="icon" onSelect={() => undefined} />,
    )
    expect(screen.getByRole('img', { name: /工作邮箱/ })).toBeInTheDocument()
  })

  it('renders optional dividers in DraftList and OutboxList and hides adjacent to selected row', () => {
    const drafts = [draft, { ...draft, id: 'draft-2', subject: '第二封草稿' }, { ...draft, id: 'draft-3', subject: '第三封草稿' }]
    const outboxItems = [outboxItem, { ...outboxItem, id: 'outbox-2', subject: '第二封待发' }, { ...outboxItem, id: 'outbox-3', subject: '第三封待发' }]
    const dividers = () => Array.from(document.querySelectorAll<HTMLElement>('[data-slot="mail-list-divider"]'))

    const { rerender } = render(
      <DraftList client={testClient()} drafts={drafts} loading={false} error={null} accounts={null} selectedId={null} onSelect={() => undefined} />,
    )
    expect(dividers()).toHaveLength(0)

    rerender(
      <DraftList client={testClient()} drafts={drafts} loading={false} error={null} accounts={null} selectedId="draft-1" listDensity="comfortable" listDividers onSelect={() => undefined} />,
    )
    expect(screen.getByRole('list', { name: '草稿列表' })).toHaveClass('gap-2')
    expect(dividers()).toHaveLength(2)
    expect(dividers()[0]).toHaveAttribute('data-hidden')
    expect(dividers()[1]).not.toHaveAttribute('data-hidden')

    rerender(
      <OutboxList items={outboxItems} loading={false} error={null} accounts={null} selectedId="outbox-2" listDensity="compact" listDividers onSelect={() => undefined} />,
    )
    expect(screen.getByRole('list', { name: '发件箱列表' })).toHaveClass('gap-0.5')
    expect(dividers()).toHaveLength(2)
    expect(dividers()[0]).toHaveAttribute('data-hidden')
    expect(dividers()[1]).toHaveAttribute('data-hidden')
  })
})
