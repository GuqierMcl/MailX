import { createRef } from 'react'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { Toaster, toast } from '@/components/ui/toast'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { SubscriptionSummary } from '@/generated/accounts'
import { BatchUnsubscribeDialog } from './batch-unsubscribe-dialog'
import { SubscriptionManagerPane, type SubscriptionManagerHandle } from './subscription-manager'

function makeSubscription(overrides: Partial<SubscriptionSummary> & Pick<SubscriptionSummary, 'senderAddress'>): SubscriptionSummary {
  return {
    accountId: 'acc-1',
    senderName: null,
    totalCount: 1,
    unreadCount: 0,
    recent30dCount: 1,
    latestReceivedAt: '2026-12-08T08:00:00Z',
    sampleEmailId: `sample-${overrides.senderAddress}`,
    unsubscribeEmailId: `sample-${overrides.senderAddress}`,
    capabilities: {
      oneClick: false,
      webUrl: null,
      webIsHttp: false,
      mailtoUrl: null,
    },
    state: 'active',
    method: null,
    unsubscribedAt: null,
    resumedAfterUnsubscribe: false,
    isBlocked: false,
    ...overrides,
  }
}

describe('SubscriptionManagerPane', () => {
  it('filters active vs unsubscribed, sorts by count vs recent date, and searches keywords', async () => {
    const client = testClient()
    const items: SubscriptionSummary[] = [
      makeSubscription({
        senderAddress: 'alpha@news.example.com',
        senderName: 'Alpha Weekly',
        totalCount: 40,
        unreadCount: 12,
        recent30dCount: 4,
        latestReceivedAt: '2026-12-01T08:00:00Z',
        capabilities: { oneClick: true, webUrl: 'https://alpha.example.com/u', webIsHttp: false, mailtoUrl: null },
      }),
      makeSubscription({
        senderAddress: 'beta@digest.example.com',
        senderName: 'Beta Daily',
        totalCount: 5,
        unreadCount: 2,
        recent30dCount: 5,
        latestReceivedAt: '2026-12-10T08:00:00Z',
        capabilities: { oneClick: false, webUrl: 'https://beta.example.com/u', webIsHttp: false, mailtoUrl: null },
      }),
      makeSubscription({
        senderAddress: 'stubborn@spam.example.com',
        senderName: 'Stubborn Promo',
        totalCount: 9,
        state: 'unsubscribed',
        method: 'oneClickPost',
        unsubscribedAt: '2026-12-01T00:00:00Z',
        resumedAfterUnsubscribe: true,
      }),
    ]
    client.listSubscriptions.mockResolvedValue(items)
    const onSelect = vi.fn()
    const onBlock = vi.fn()

    render(
      <SubscriptionManagerPane
        client={client}
        scope={{ accountId: 'acc-1' }}
        accounts={[exampleAccount({ id: 'acc-1', displayName: 'Work' })]}
        onBack={vi.fn()}
        onSelectSubscription={onSelect}
        onBlockSender={onBlock}
      />,
    )

    expect(await screen.findByText('Alpha Weekly')).toBeInTheDocument()
    expect(screen.getByText('Beta Daily')).toBeInTheDocument()
    expect(screen.queryByText('Stubborn Promo')).not.toBeInTheDocument()

    // Default sort is by message count: Alpha (40) precedes Beta (5).
    const rowsByCount = screen.getAllByRole('listitem')
    expect(within(rowsByCount[0]!).getByText('Alpha Weekly')).toBeInTheDocument()

    // Switch sort to most recent: Beta (Dec 10) precedes Alpha (Dec 1).
    await userEvent.click(screen.getByRole('button', { name: '排序方式' }))
    await userEvent.click(await screen.findByRole('menuitemradio', { name: '按最近来信' }))
    await waitFor(() => {
      const rowsByRecent = screen.getAllByRole('listitem')
      expect(within(rowsByRecent[0]!).getByText('Beta Daily')).toBeInTheDocument()
    })

    // Keyword filter narrows visible rows.
    await userEvent.type(screen.getByPlaceholderText('搜索发件人名称或邮箱'), 'alpha')
    expect(screen.getByText('Alpha Weekly')).toBeInTheDocument()
    expect(screen.queryByText('Beta Daily')).not.toBeInTheDocument()

    // Clicking a row selects its sample email for reader preview.
    await userEvent.click(screen.getByText('Alpha Weekly'))
    expect(onSelect).toHaveBeenCalledWith(expect.objectContaining({ senderAddress: 'alpha@news.example.com' }))

    // Switch to Unsubscribed tab: stubborn sender shows 48h warning + one-click block button.
    await userEvent.clear(screen.getByPlaceholderText('搜索发件人名称或邮箱'))
    await userEvent.click(screen.getByRole('tab', { name: '已退订 (1)' }))
    expect(await screen.findByText('Stubborn Promo')).toBeInTheDocument()
    expect(screen.getByText('退订后仍有新信')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '屏蔽发件人' }))
    expect(onBlock).toHaveBeenCalledExactlyOnceWith('stubborn@spam.example.com')
  })

  it('partitions batch unsubscribe honestly between One-Click and manual web/mailto senders', async () => {
    const client = testClient()
    const items: SubscriptionSummary[] = [
      makeSubscription({
        senderAddress: 'oneclick@news.example.com',
        senderName: 'OneClick News',
        totalCount: 15,
        capabilities: { oneClick: true, webUrl: 'https://oneclick.example.com/u', webIsHttp: false, mailtoUrl: null },
      }),
      makeSubscription({
        senderAddress: 'manual@news.example.com',
        senderName: 'Manual Mailto',
        totalCount: 8,
        capabilities: { oneClick: false, webUrl: 'https://manual.example.com/u', webIsHttp: false, mailtoUrl: 'mailto:stop@manual.example.com' },
      }),
    ]
    client.listSubscriptions.mockResolvedValue(items)
    client.unsubscribeOneClick.mockResolvedValue({
      status: 'completed',
      httpStatus: 200,
      failure: null,
      unsubscribedAt: '2026-12-08T10:00:00.000Z',
    })
    const onMailto = vi.fn()

    render(
      <SubscriptionManagerPane
        client={client}
        scope={{ accountId: 'acc-1' }}
        accounts={[exampleAccount({ id: 'acc-1' })]}
        onBack={vi.fn()}
        onSelectSubscription={vi.fn()}
        onMailto={onMailto}
      />,
    )

    expect(await screen.findByText('OneClick News')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    await userEvent.click(screen.getByRole('button', { name: '全选' }))
    await userEvent.click(screen.getByRole('button', { name: '批量退订' }))

    expect(await screen.findByText('批量退订 2 个发件人')).toBeInTheDocument()
    expect(screen.getByText('支持后台一键退订')).toBeInTheDocument()
    expect(screen.getByText('需手动确认（网页 / 邮件 / 无退订头）')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '开始一键退订 (1)' }))
    await waitFor(() => expect(client.unsubscribeOneClick).toHaveBeenCalledTimes(1))
    expect(client.unsubscribeOneClick).toHaveBeenCalledWith({
      accountId: 'acc-1',
      senderAddress: 'oneclick@news.example.com',
      emailId: 'sample-oneclick@news.example.com',
    })
    expect(onMailto).not.toHaveBeenCalled()
    expect(client.openExternalLink).not.toHaveBeenCalled()

    // Manual group exposes explicit per-sender buttons in the results dialog.
    expect(await screen.findByText('已成功一键退订 1 个发件人')).toBeInTheDocument()
    expect(screen.getByText('需手动处理')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '邮件' }))
    expect(onMailto).toHaveBeenCalledExactlyOnceWith('mailto:stop@manual.example.com', 'acc-1')
  })

  it('auto-chunks cleanupSubscriptions over 200 targets and invokes onCleanedUp via handle selection', async () => {
    const client = testClient()
    const items: SubscriptionSummary[] = Array.from({ length: 250 }, (_, index) =>
      makeSubscription({
        senderAddress: `list-${index}@news.example.com`,
        senderName: `List ${index}`,
        totalCount: 2,
      }),
    )
    client.listSubscriptions.mockResolvedValue(items)
    client.cleanupSubscriptions
      .mockResolvedValueOnce({
        action: 'archive',
        changedCount: 400,
        skippedNoTrashCount: 0,
        archiveUndoToken: 'undo-chunk-1',
        deletion: null,
      })
      .mockResolvedValueOnce({
        action: 'archive',
        changedCount: 100,
        skippedNoTrashCount: 0,
        archiveUndoToken: 'undo-chunk-2',
        deletion: null,
      })
    const onCleanedUp = vi.fn()
    const ref = createRef<SubscriptionManagerHandle>()

    render(
      <SubscriptionManagerPane
        ref={ref}
        client={client}
        scope={{ accountId: 'acc-1' }}
        accounts={[exampleAccount({ id: 'acc-1' })]}
        onBack={vi.fn()}
        onSelectSubscription={vi.fn()}
        onCleanedUp={onCleanedUp}
      />,
    )

    expect(await screen.findByText('List 0')).toBeInTheDocument()
    act(() => {
      ref.current?.selectAllVisible()
    })
    expect(ref.current?.isSelecting()).toBe(true)
    expect(screen.getByText('已选 250 项')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '归档历史邮件' }))
    await waitFor(() => expect(client.cleanupSubscriptions).toHaveBeenCalledTimes(2))
    expect(client.cleanupSubscriptions.mock.calls[0]![0].targets).toHaveLength(200)
    expect(client.cleanupSubscriptions.mock.calls[1]![0].targets).toHaveLength(50)
    await waitFor(() => expect(onCleanedUp).toHaveBeenCalledTimes(1))
    expect(onCleanedUp.mock.calls[0]![0]).toBe('archive')
    expect(onCleanedUp.mock.calls[0]![1]).toHaveLength(250)
  })

  it('stops issuing batch one-click waves and skips cleanup when unmounted mid-run', async () => {
    const client = testClient()
    const resolvers: Array<(value: { status: 'completed'; httpStatus: number; failure: null; unsubscribedAt: string }) => void> = []
    client.unsubscribeOneClick.mockImplementation(() => new Promise((resolve) => {
      resolvers.push(resolve)
    }))
    const items: SubscriptionSummary[] = Array.from({ length: 6 }, (_, index) =>
      makeSubscription({
        senderAddress: `wave-${index}@news.example.com`,
        senderName: `Wave ${index}`,
        capabilities: { oneClick: true, webUrl: `https://wave-${index}.example.com/u`, webIsHttp: false, mailtoUrl: null },
      }),
    )

    const { unmount } = render(
      <BatchUnsubscribeDialog
        client={client}
        open
        onOpenChange={vi.fn()}
        items={items}
      />,
    )

    await userEvent.click(screen.getByRole('radio', { name: '归档' }))
    await userEvent.click(screen.getByRole('button', { name: '开始一键退订 (6)' }))
    await waitFor(() => expect(client.unsubscribeOneClick).toHaveBeenCalledTimes(3))

    unmount()
    for (const resolve of resolvers) {
      resolve({ status: 'completed', httpStatus: 200, failure: null, unsubscribedAt: '2026-12-08T10:00:00.000Z' })
    }
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(client.unsubscribeOneClick).toHaveBeenCalledTimes(3)
    expect(client.cleanupSubscriptions).not.toHaveBeenCalled()
  })

  it('handles window Ctrl+A without hijacking the search input, syncs select-all availability, and avoids initial empty flash', async () => {
    const client = testClient()
    let resolveList!: (value: SubscriptionSummary[]) => void
    client.listSubscriptions.mockImplementationOnce(() => new Promise((resolve) => {
      resolveList = resolve
    }))
    const onSelectAllAvailableChange = vi.fn()

    render(
      <SubscriptionManagerPane
        client={client}
        scope={{ accountId: 'acc-1' }}
        accounts={[exampleAccount({ id: 'acc-1' })]}
        onBack={vi.fn()}
        onSelectSubscription={vi.fn()}
        onSelectAllAvailableChange={onSelectAllAvailableChange}
      />,
    )

    // Initial 0–150ms pending render shows blank placeholder instead of flashing empty state.
    expect(screen.queryByText('暂无活跃订阅')).not.toBeInTheDocument()
    expect(onSelectAllAvailableChange).toHaveBeenCalledWith(false)

    act(() => {
      resolveList([
        makeSubscription({ senderAddress: 'a@news.example.com', senderName: 'Digest A' }),
        makeSubscription({ senderAddress: 'b@news.example.com', senderName: 'Digest B' }),
      ])
    })

    expect(await screen.findByText('Digest A')).toBeInTheDocument()
    await waitFor(() => expect(onSelectAllAvailableChange).toHaveBeenCalledWith(true))

    // Ctrl+A inside the search input must NOT be intercepted.
    const searchInput = screen.getByPlaceholderText('搜索发件人名称或邮箱')
    searchInput.focus()
    const inputEvent = new KeyboardEvent('keydown', { key: 'a', ctrlKey: true, bubbles: true, cancelable: true })
    searchInput.dispatchEvent(inputEvent)
    expect(inputEvent.defaultPrevented).toBe(false)
    expect(screen.queryByText(/已选/)).not.toBeInTheDocument()

    // Window-level Ctrl+A outside inputs selects all visible subscriptions.
    searchInput.blur()
    act(() => {
      fireEvent.keyDown(window, { key: 'a', ctrlKey: true })
    })
    expect(screen.getByText('已选 2 项')).toBeInTheDocument()
  })

  it('keeps partial-chunk undo on error and passes undoTimeout for Trash cleanup', async () => {
    const client = testClient()
    const errorSpy = vi.spyOn(toast, 'error')
    const infoSpy = vi.spyOn(toast, 'info')
    const items: SubscriptionSummary[] = Array.from({ length: 250 }, (_, index) =>
      makeSubscription({
        senderAddress: `err-${index}@news.example.com`,
        senderName: `Err ${index}`,
      }),
    )
    client.listSubscriptions.mockResolvedValue(items)
    client.cleanupSubscriptions
      .mockResolvedValueOnce({
        action: 'archive',
        changedCount: 200,
        skippedNoTrashCount: 0,
        archiveUndoToken: 'undo-partial-1',
        deletion: null,
      })
      .mockRejectedValueOnce(new Error('disk busy'))

    const ref = createRef<SubscriptionManagerHandle>()
    render(
      <>
        <SubscriptionManagerPane
          ref={ref}
          client={client}
          scope={{ accountId: 'acc-1' }}
          accounts={[exampleAccount({ id: 'acc-1' })]}
          onBack={vi.fn()}
          onSelectSubscription={vi.fn()}
        />
        <Toaster />
      </>,
    )

    expect(await screen.findByText('Err 0')).toBeInTheDocument()
    act(() => {
      ref.current?.selectAllVisible()
    })
    await userEvent.click(screen.getByRole('button', { name: '归档历史邮件' }))
    await waitFor(() => expect(errorSpy).toHaveBeenCalled())
    const errCall = errorSpy.mock.calls[0]!
    expect(errCall[1]?.action?.label).toBe('撤销')
    act(() => {
      errCall[1]?.action?.onClick()
    })
    await waitFor(() => expect(client.undoArchive).toHaveBeenCalledExactlyOnceWith('undo-partial-1'))

    // Trash cleanup passes explicit positive timeout derived from deletion.undoUntil.
    const futureUndoUntil = new Date(Date.now() + 4500).toISOString()
    client.cleanupSubscriptions.mockReset()
    client.cleanupSubscriptions
      .mockResolvedValueOnce({
        action: 'trash',
        changedCount: 200,
        skippedNoTrashCount: 0,
        archiveUndoToken: null,
        deletion: { batchId: 'del-1', undoUntil: futureUndoUntil, permanent: false, skippedIds: [] },
      })
      .mockResolvedValueOnce({
        action: 'trash',
        changedCount: 50,
        skippedNoTrashCount: 0,
        archiveUndoToken: null,
        deletion: { batchId: 'del-2', undoUntil: futureUndoUntil, permanent: false, skippedIds: [] },
      })
    await userEvent.click(screen.getByRole('button', { name: '将历史邮件移入已删除' }))
    await waitFor(() => expect(infoSpy).toHaveBeenCalled())
    const trashCall = infoSpy.mock.calls[0]!
    expect(typeof trashCall[1]?.timeout).toBe('number')
    expect(trashCall[1]!.timeout!).toBeGreaterThan(0)
    expect(trashCall[1]!.timeout!).toBeLessThanOrEqual(4500)

    errorSpy.mockRestore()
    infoSpy.mockRestore()
  })

  it('does not trigger row selection from child button keys or portaled unsubscribe dialog events', async () => {
    const client = testClient()
    const onSelectSubscription = vi.fn()
    client.listSubscriptions.mockResolvedValue([
      makeSubscription({
        senderAddress: 'portal@news.example.com',
        senderName: 'Portal Digest',
        capabilities: {
          oneClick: true,
          webUrl: 'https://portal.news.example.com/u',
          webIsHttp: false,
          mailtoUrl: null,
        },
      }),
    ])

    render(
      <>
        <SubscriptionManagerPane
          client={client}
          scope={{ accountId: 'acc-1' }}
          accounts={[exampleAccount({ id: 'acc-1' })]}
          onBack={vi.fn()}
          onSelectSubscription={onSelectSubscription}
        />
        <Toaster />
      </>,
    )

    expect(await screen.findByText('Portal Digest')).toBeInTheDocument()
    const row = document.querySelector('[data-subscription-key="acc-1:portal@news.example.com"]') as HTMLElement
    expect(row).toBeTruthy()

    // Keyboard activation on the avatar select button must NOT invoke onSelectSubscription.
    const avatarBtn = screen.getByRole('button', { name: /选择.*Portal Digest/ })
    avatarBtn.focus()
    fireEvent.keyDown(avatarBtn, { key: 'Enter', bubbles: true, cancelable: true })
    fireEvent.keyDown(avatarBtn, { key: ' ', bubbles: true, cancelable: true })
    expect(onSelectSubscription).not.toHaveBeenCalled()

    // Keyboard activation on the inline Unsubscribe button must NOT invoke onSelectSubscription.
    const unsubBtn = screen.getByRole('button', { name: '一键退订' })
    unsubBtn.focus()
    const enterEvent = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    const spaceEvent = new KeyboardEvent('keydown', { key: ' ', bubbles: true, cancelable: true })
    unsubBtn.dispatchEvent(enterEvent)
    unsubBtn.dispatchEvent(spaceEvent)
    expect(enterEvent.defaultPrevented).toBe(false)
    expect(spaceEvent.defaultPrevented).toBe(false)
    expect(onSelectSubscription).not.toHaveBeenCalled()

    // Open the portaled AlertDialog: dialog button keys and backdrop clicks must NOT bubble to the row.
    await userEvent.click(unsubBtn)
    const dialog = await screen.findByRole('alertdialog')
    const cancelBtn = within(dialog).getByRole('button', { name: '取消' })
    cancelBtn.focus()
    fireEvent.keyDown(cancelBtn, { key: 'Enter', bubbles: true, cancelable: true })
    fireEvent.keyDown(cancelBtn, { key: ' ', bubbles: true, cancelable: true })
    expect(onSelectSubscription).not.toHaveBeenCalled()

    const overlay = document.querySelector('[data-slot="alert-dialog-overlay"]')
    expect(overlay).toBeTruthy()
    fireEvent.click(overlay!)
    expect(onSelectSubscription).not.toHaveBeenCalled()

    const viewport = document.querySelector('[data-slot="alert-dialog-viewport"]')
    expect(viewport).toBeTruthy()
    fireEvent.click(viewport!)
    expect(onSelectSubscription).not.toHaveBeenCalled()

    // Close dialog and verify direct keyboard activation on the row itself still works.
    await userEvent.click(cancelBtn)
    row.focus()
    fireEvent.keyDown(row, { key: 'Enter', bubbles: true, cancelable: true })
    expect(onSelectSubscription).toHaveBeenCalledTimes(1)
  })
})
