import { QueryClientProvider } from '@tanstack/react-query'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, renderHook, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { testClient } from '@/features/accounts/test-fixtures'
import { createQueryClient } from '@/lib/query-client'
import type { DetectedActionItem, EmailSummary } from '@/generated/accounts'
import { ActionItemDialog } from './action-item-dialog'
import { ActionItemsBar, ActionItemsPromptBanner } from './action-items-bar'
import { useEmailActionItems, type EmailActionItemsState } from './use-email-action-items'

afterEach(() => {
  cleanup()
})

const SAMPLE_SUMMARY: EmailSummary = {
  id: 'email-1',
  accountId: 'acc-1',
  folderId: 'folder-1',
  from: { name: 'Alice', address: 'alice@example.com' },
  to: { addresses: [], total: 0 },
  subject: 'Q4 Review',
  preview: 'Let us meet tomorrow',
  previewState: 'ready',
  receivedAt: '2026-11-28T02:00:00Z',
  isRead: true,
  isStarred: false,
  archived: false,
  hasAttachment: false,
  bodyState: 'ready',
  offlineState: 'offlineReady',
  pendingChanges: false,
  localOnly: false,
  matchSnippet: null,
  senderGroup: null,
}

function makeItem(overrides: Partial<DetectedActionItem> = {}): DetectedActionItem {
  return {
    id: 'ai:event:2026-12-03:abc',
    kind: 'event',
    source: 'ai',
    status: 'pending',
    title: 'Q4 Product Review',
    startAt: '2026-12-03T14:30:00+08:00',
    endAt: '2026-12-03T15:30:00+08:00',
    allDay: false,
    rrule: null,
    cancelled: false,
    location: 'Room 302',
    url: 'https://meet.example.com/q4',
    notes: 'Bring Q4 slides',
    matchedText: 'Dec 3 at 2:30 PM',
    ...overrides,
  }
}

function makeState(overrides: Partial<EmailActionItemsState> = {}): EmailActionItemsState {
  return {
    aiAvailable: true,
    phase: 'done',
    error: null,
    service: 'OpenAI',
    icsItems: [],
    aiItems: [],
    l1Items: [],
    visibleItems: [],
    showPromptBanner: false,
    showEmptyNotice: false,
    autoExtract: false,
    editingItem: null,
    setL1Items: vi.fn(),
    openItem: vi.fn(),
    closeDialog: vi.fn(),
    extract: vi.fn(),
    stop: vi.fn(),
    resume: vi.fn(),
    dismissEmptyNotice: vi.fn(),
    setAutoExtract: vi.fn(),
    enableAutoFromBanner: vi.fn(),
    dismissPromptForever: vi.fn(),
    closePromptForSession: vi.fn(),
    markStatus: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  }
}

describe('ActionItems UI', () => {
  it('only skips a status write when the host confirmed persistence', async () => {
    const client = testClient()
    const cache = createQueryClient()
    const email = {
      summary: SAMPLE_SUMMARY, to: [], cc: [], replyTo: [], attachments: [],
      receivedAs: null, bodyFailure: null, body: null,
    }
    const { result } = renderHook(() => useEmailActionItems(client, email), {
      wrapper: ({ children }) => <QueryClientProvider client={cache}>{children}</QueryClientProvider>,
    })
    const item = makeItem({ source: 'rule', kind: 'task' })
    act(() => result.current.setL1Items([item]))
    await act(() => result.current.markStatus(item.id, 'added', true))
    expect(result.current.l1Items[0]?.status).toBe('added')
    expect(client.setActionItemStatus).not.toHaveBeenCalled()

    await act(() => result.current.markStatus(item.id, 'dismissed'))
    expect(client.setActionItemStatus).toHaveBeenCalledExactlyOnceWith(email.summary.id, item.id, 'dismissed')

    client.setActionItemStatus.mockRejectedValueOnce(new Error('storage unavailable'))
    await act(() => result.current.markStatus(item.id, 'added'))
    expect(client.setActionItemStatus).toHaveBeenLastCalledWith(email.summary.id, item.id, 'added')
    expect(result.current.l1Items[0]?.status).toBe('dismissed')
  })

  it('shows the first-hit guidance banner and wires Enable / Never / Close actions', async () => {
    const state = makeState({ showPromptBanner: true, phase: 'idle' })
    render(<ActionItemsPromptBanner state={state} />)
    await userEvent.click(screen.getByRole('button', { name: '启用' }))
    expect(state.enableAutoFromBanner).toHaveBeenCalledOnce()
    await userEvent.click(screen.getByRole('button', { name: '不再提示' }))
    expect(state.dismissPromptForever).toHaveBeenCalledOnce()
    await userEvent.click(screen.getByRole('button', { name: '关闭提示' }))
    expect(state.closePromptForSession).toHaveBeenCalledOnce()
  })

  it('merges L0 and L2 items, folds extras beyond two, and opens/dismisses items', async () => {
    const client = testClient()
    const items = [
      makeItem({ id: 'ics:1', source: 'ics', title: 'Kickoff' }),
      makeItem({ id: 'ai:1', source: 'ai', title: 'Design Sync' }),
      makeItem({ id: 'ai:2', source: 'ai', kind: 'task', title: 'Sign NDA', startAt: null }),
    ]
    const state = makeState({ visibleItems: items })
    render(<ActionItemsBar state={state} client={client} onOpenSettings={vi.fn()} />)
    expect(screen.getByText('Kickoff')).toBeInTheDocument()
    expect(screen.getByText('Design Sync')).toBeInTheDocument()
    expect(screen.queryByText('Sign NDA')).not.toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: /展开全部/ }))
    expect(screen.getByText('Sign NDA')).toBeInTheDocument()

    await userEvent.click(screen.getAllByRole('button', { name: '添加' })[0])
    expect(state.openItem).toHaveBeenCalledWith(items[0])
  })

  it('allows switching between Event and Task in the confirmation dialog and calls client', async () => {
    const client = testClient()
    client.copyActionItemText.mockResolvedValueOnce('added')
    const onAdded = vi.fn()
    const onClose = vi.fn()
    render(
      <ActionItemDialog
        client={client}
        emailSummary={SAMPLE_SUMMARY}
        item={makeItem()}
        onClose={onClose}
        onAdded={onAdded}
      />,
    )
    expect(screen.getByRole('button', { name: '添加到系统日历' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '保存 .ics' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('tab', { name: '待办' }))
    await userEvent.click(screen.getByRole('button', { name: '复制待办文本' }))
    expect(client.copyActionItemText).toHaveBeenCalledOnce()
    expect(onAdded).toHaveBeenCalledWith('ai:event:2026-12-03:abc', true)
  })

  it('shows a gentle empty-result notice with re-extract and close actions', async () => {
    const client = testClient()
    const state = makeState({ showEmptyNotice: true, visibleItems: [] })
    render(<ActionItemsBar state={state} client={client} onOpenSettings={vi.fn()} />)
    expect(screen.getByText('未在这封邮件中发现日程或待办。')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '重新提取' }))
    expect(state.extract).toHaveBeenCalledWith(true)
    await userEvent.click(screen.getByRole('button', { name: '关闭提示' }))
    expect(state.dismissEmptyNotice).toHaveBeenCalledOnce()
  })

  it('uses native EventKit on macOS and shows permission guidance with fallback when denied', async () => {
    const client = testClient()
    client.getActionItemCapabilities.mockResolvedValue({ calendarWrite: true, remindersWrite: true })
    client.addActionItemNative.mockResolvedValueOnce('permissionDenied')
    const onAdded = vi.fn()
    render(
      <ActionItemDialog
        client={client}
        emailSummary={SAMPLE_SUMMARY}
        item={makeItem()}
        onClose={vi.fn()}
        onAdded={onAdded}
      />,
    )
    await userEvent.click(screen.getByRole('button', { name: '添加到系统日历' }))
    expect(client.addActionItemNative).toHaveBeenCalledOnce()
    expect(await screen.findByText('未获得系统日历写入权限，无法直接添加。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '打开系统设置' }))
    expect(client.openCalendarPrivacySettings).toHaveBeenCalledWith('event')

    await userEvent.click(screen.getByRole('button', { name: '改用 .ics 打开' }))
    expect(client.openActionItemCalendar).toHaveBeenCalledOnce()
    expect(onAdded).toHaveBeenCalledWith('ai:event:2026-12-03:abc')
  })
})
