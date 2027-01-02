import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import type { EmailSummary } from '@/generated/accounts'
import { i18n } from '@/i18n'
import { ReaderToolbar } from './reader-toolbar'
import { labelTextPx, labelledSlotPx, pickLabelMode } from './reader-toolbar-metrics'
import type { EmailSummaryState } from './summary/use-email-summary'
import type { EmailTranslation } from './translation/use-email-translation'

const resizeCallbacks: ResizeObserverCallback[] = []

class FakeResizeObserver {
  private cb: ResizeObserverCallback
  constructor(cb: ResizeObserverCallback) {
    this.cb = cb
    resizeCallbacks.push(cb)
  }
  observe() {}
  unobserve() {}
  disconnect() {
    const idx = resizeCallbacks.indexOf(this.cb)
    if (idx !== -1) resizeCallbacks.splice(idx, 1)
  }
}

function sampleSummary(overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    id: 'msg-1',
    accountId: 'acc-1',
    folderId: 'inbox-1',
    subject: 'Weekly Sync',
    from: { name: 'Alice', address: 'alice@example.com' },
    to: { addresses: [], total: 0 },
    preview: 'See you tomorrow',
    receivedAt: '2026-10-20T09:00:00.000Z',
    isRead: false,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    localOnly: false,
    archived: false,
    matchSnippet: null,
    senderGroup: null,
    ...overrides,
  }
}

function fireToolbarWidth(width: number) {
  if (resizeCallbacks.length === 0) throw new Error('ResizeObserver was not registered')
  act(() => {
    for (const cb of [...resizeCallbacks]) {
      cb([{ contentRect: { width } } as ResizeObserverEntry], {} as ResizeObserver)
    }
  })
}

describe('ReaderToolbar responsive overflow', () => {
  const originalRO = globalThis.ResizeObserver

  beforeEach(() => {
    resizeCallbacks.length = 0
    globalThis.ResizeObserver = FakeResizeObserver as unknown as typeof ResizeObserver
  })

  afterEach(() => {
    globalThis.ResizeObserver = originalRO
  })

  it('keeps Close and Single/Thread tabs pinned while folding lower-priority buttons into the overflow menu at narrow widths', async () => {
    const user = userEvent.setup()
    const onClose = vi.fn()
    const onFlag = vi.fn()
    const onRespond = vi.fn()
    const onArchive = vi.fn()
    const onSnooze = vi.fn()
    const onDelete = vi.fn()
    const onToggleExpandAll = vi.fn()

    render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={onClose}
          onFlag={onFlag}
          onRespond={onRespond}
          onArchive={onArchive}
          onSnooze={onSnooze}
          onDelete={onDelete}
          threadControls={{
            canExpandAll: true,
            allExpanded: false,
            onToggleExpandAll,
          }}
          pinnedRight={(
            <Tabs value="thread">
              <TabsList aria-label="视图切换">
                <TabsTrigger value="single">单封</TabsTrigger>
                <TabsTrigger value="thread">会话</TabsTrigger>
              </TabsList>
            </Tabs>
          )}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )

    // Default (width 0 in jsdom): all buttons inline. The more menu stays for
    // "Edit as New", which received mail offers only there.
    expect(screen.getByRole('button', { name: '更多操作' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '归档' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '延后' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '加星标' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '全部展开' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '关闭邮件' })).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    expect(await screen.findByRole('menuitem', { name: '再次编辑' })).toBeInTheDocument()
    await user.keyboard('{Escape}')

    // Shrink available action width to 210px: Tier 4 (回复 | 归档, 删除) stays inline,
    // lower tiers (including 延后, 星标, 全部展开) fold into `···`, while Close and Single/Thread tabs stay pinned.
    fireToolbarWidth(210)
    expect(screen.getByRole('button', { name: '关闭邮件' })).toBeInTheDocument()
    expect(screen.getByRole('tab', { name: '会话' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '归档' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '删除' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '延后' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '加星标' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '全部展开' })).not.toBeInTheDocument()

    const more = screen.getByRole('button', { name: '更多操作' })
    await user.click(more)
    expect(await screen.findByRole('menuitem', { name: '延后' })).toBeInTheDocument()
    const starItem = await screen.findByRole('menuitem', { name: '加星标' })
    await user.click(starItem)
    expect(onFlag).toHaveBeenCalledWith(expect.objectContaining({ id: 'msg-1' }), 'starred', true)

    await user.click(screen.getByRole('button', { name: '关闭邮件' }))
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it('isolates a failing translation or summary addon inside FailureBoundary both inline and inside the collapsed overflow menu', async () => {
    const user = userEvent.setup()
    const report = vi.fn()
    const onFlag = vi.fn()
    const brokenSummary = {
      available: true,
      get preferredStyle(): never {
        throw new Error('summary boom')
      },
      get shown(): never {
        throw new Error('summary shown boom')
      },
    } as unknown as EmailSummaryState
    const brokenTranslation = {
      available: true,
      get translationVisible(): never {
        throw new Error('translation boom')
      },
    } as unknown as EmailTranslation

    const spy = vi.spyOn(console, 'error').mockImplementation(() => {})
    try {
      render(
        <TooltipProvider>
          <ReaderToolbar
            summary={sampleSummary()}
            onClose={vi.fn()}
            onFlag={onFlag}
            onRespond={vi.fn()}
            onArchive={vi.fn()}
            onSnooze={vi.fn()}
            onDelete={vi.fn()}
            aiSummary={brokenSummary}
            translation={brokenTranslation}
            report={report}
          />
        </TooltipProvider>,
      )

      // Inline mode: core reader buttons remain usable even though both addons threw.
      expect(screen.getByRole('button', { name: '归档' })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '延后' })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '关闭邮件' })).toBeInTheDocument()
      expect(report).toHaveBeenCalled()

      // Narrow width: Tier 1 folds into `···`; opening the overflow menu must NOT crash
      // even though translation.translationVisible throws inside the collapsed menu item.
      fireToolbarWidth(210)
      const more = screen.getByRole('button', { name: '更多操作' })
      await user.click(more)
      const starItem = await screen.findByRole('menuitem', { name: '加星标' })
      await user.click(starItem)
      expect(onFlag).toHaveBeenCalledWith(expect.objectContaining({ id: 'msg-1' }), 'starred', true)
      expect(screen.getByRole('button', { name: '关闭邮件' })).toBeInTheDocument()
    } finally {
      spy.mockRestore()
    }
  })

  it('exposes reload message content inside the more menu at wide widths and hides it for local-only copies', async () => {
    const user = userEvent.setup()
    const onRefetchBody = vi.fn()
    const { rerender } = render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onRefetchBody={onRefetchBody}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )

    await user.click(screen.getByRole('button', { name: '更多操作' }))
    const reloadItem = await screen.findByRole('menuitem', { name: '重新拉取正文' })
    await user.click(reloadItem)
    expect(onRefetchBody).toHaveBeenCalledTimes(1)

    rerender(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onRefetchBody={onRefetchBody}
          refetchingBody
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    expect(await screen.findByRole('menuitem', { name: '正在重新拉取…' })).toHaveAttribute('aria-disabled', 'true')
    await user.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menuitem', { name: '正在重新拉取…' })).not.toBeInTheDocument())

    rerender(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary({ localOnly: true })}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onRefetchBody={onRefetchBody}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    expect(screen.queryByRole('menuitem', { name: '重新拉取正文' })).not.toBeInTheDocument()
    expect(await screen.findByRole('menuitem', { name: '再次编辑' })).toBeInTheDocument()
  })

  it('exposes view headers & source inside the more menu when onViewHeaders is provided', async () => {
    const user = userEvent.setup()
    const onViewHeaders = vi.fn()
    render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onViewHeaders={onViewHeaders}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    const headersItem = await screen.findByRole('menuitem', { name: '查看邮件头与来源' })
    await user.click(headersItem)
    expect(onViewHeaders).toHaveBeenCalledTimes(1)
  })

  it('exposes print message and print conversation inside the more menu when onPrint is provided', async () => {
    const user = userEvent.setup()
    const onPrint = vi.fn()
    const { rerender } = render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onPrint={onPrint}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    const printItem = await screen.findByRole('menuitem', { name: '打印…' })
    await user.click(printItem)
    expect(onPrint).toHaveBeenCalledTimes(1)

    rerender(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onPrint={onPrint}
          printConversation
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    const printConvItem = await screen.findByRole('menuitem', { name: '打印对话…' })
    await user.click(printConvItem)
    expect(onPrint).toHaveBeenCalledTimes(2)
  })

  it('offers Edit as New inline for sent-like mail and inside the more menu for other mail', async () => {
    const user = userEvent.setup()
    const onRespond = vi.fn()
    const { rerender } = render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={onRespond}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    // Received mail: no inline button, only the more menu.
    expect(screen.queryByRole('button', { name: '再次编辑' })).not.toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    await user.click(await screen.findByRole('menuitem', { name: '再次编辑' }))
    expect(onRespond).toHaveBeenCalledWith('editAsNew', undefined)

    // Shift-click inside the more menu flips the compose open mode.
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '再次编辑' }), { shiftKey: true, detail: 1 })
    expect(onRespond).toHaveBeenLastCalledWith('editAsNew', { flip: true })

    rerender(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary({ localOnly: true })}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={onRespond}
          editAsNewProminent
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    const inline = screen.getByRole('button', { name: '再次编辑' })
    await user.click(inline)
    expect(onRespond).toHaveBeenLastCalledWith('editAsNew', undefined)
  })


  it('labels only the reply group once the row is wide enough, keeping triage actions icon-only', () => {
    const onRespond = vi.fn()
    render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={onRespond}
          onArchive={vi.fn()}
          onSnooze={vi.fn()}
          onDelete={vi.fn()}
          threadControls={{
            canExpandAll: true,
            allExpanded: false,
            onToggleExpandAll: vi.fn(),
          }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    const text = (name: string) => screen.getByRole('button', { name }).textContent

    // Width 0 (before layout / jsdom): icons only.
    expect(text('回复')).toBe('')
    expect(text('归档')).toBe('')

    // 480px of icons + reply labels + dividers plus the 40px `···` trigger: reply /
    // reply all / forward carry names, everything else stays icon-only.
    fireToolbarWidth(520)
    expect(text('回复')).toBe('回复')
    expect(text('全部回复')).toBe('全部回复')
    expect(text('转发')).toBe('转发')
    expect(text('归档')).toBe('')
    expect(text('删除')).toBe('')

    // A far wider row still names only the reply group: the triage group keeps
    // pure icons so long or state-dependent labels never resize the row.
    fireToolbarWidth(2000)
    expect(text('回复')).toBe('回复')
    expect(text('归档')).toBe('')
    expect(text('延后')).toBe('')
    expect(text('删除')).toBe('')
    expect(text('加星标')).toBe('')

    // Back to a narrow row: labels go away before any tier folds.
    fireToolbarWidth(420)
    expect(text('回复')).toBe('')
    expect(text('归档')).toBe('')
  })

  it('re-measures the reply names when the interface language changes', async () => {
    render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onArchive={vi.fn()}
          onSnooze={vi.fn()}
          onDelete={vi.fn()}
          threadControls={{ canExpandAll: true, allExpanded: false, onToggleExpandAll: vi.fn() }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )

    fireToolbarWidth(520)
    expect(screen.getByRole('button', { name: '回复' }).textContent).toBe('回复')

    // English names are longer (518px of content against a 480px budget), so
    // the already-mounted toolbar has to fold the names back to icons.
    await act(async () => {
      await i18n.changeLanguage('en')
    })
    expect(screen.getByRole('button', { name: 'Reply' }).textContent).toBe('')
    expect(screen.getByRole('button', { name: 'Forward' }).textContent).toBe('')

    fireToolbarWidth(558)
    expect(screen.getByRole('button', { name: 'Reply' }).textContent).toBe('Reply')
    expect(screen.getByRole('button', { name: 'Reply all' }).textContent).toBe('Reply all')

    await act(async () => {
      await i18n.changeLanguage('zh-CN')
    })
  })

  it('reserves overflow trigger width for received mail even without refetchBody', () => {
    render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          threadControls={{
            canExpandAll: true,
            allExpanded: false,
            onToggleExpandAll: vi.fn(),
          }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    // Total inline tiers = t4 (124) + t3 (72) + t2 (124) + t1 (52) = 372px.
    // Because received mail always renders the 40px `···` trigger for "Edit as New",
    // width 384px has budget 344px < 372px and must fold Tier 1 instead of clipping.
    fireToolbarWidth(384)
    expect(screen.queryByRole('button', { name: '全部展开' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '更多操作' })).toBeInTheDocument()

    // Once width reaches 412px (budget 372px >= 372px), Tier 1 fits inline alongside `···`.
    fireToolbarWidth(412)
    expect(screen.getByRole('button', { name: '全部展开' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '更多操作' })).toBeInTheDocument()
  })

  it('orders the four action zones from left to right and renders short dividers strictly between visible zones', () => {
    const aiSummary = {
      available: true,
      phase: 'idle',
      preferredStyle: 'brief',
      preferredLanguage: { mode: 'interface' },
      shown: false,
      generate: vi.fn(),
      toggleCollapsed: vi.fn(),
    } as unknown as EmailSummaryState
    const translation = {
      available: true,
      configured: true,
      phase: 'idle',
      translationVisible: false,
      status: null,
      target: 'zh-CN',
      detectedLanguage: null,
      alwaysTranslating: false,
      neverSuggesting: false,
      comparisonLayout: 'inline',
      comparisonStyle: 'quote',
      toggle: vi.fn(),
      translate: vi.fn(),
      retranslate: vi.fn(),
      openSettings: vi.fn(),
      toggleLanguageList: vi.fn(),
      setComparisonLayout: vi.fn(),
      setComparisonStyle: vi.fn(),
    } as unknown as EmailTranslation

    const { rerender } = render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onArchive={vi.fn()}
          onSnooze={vi.fn()}
          onDelete={vi.fn()}
          moving={{
            onMove: vi.fn(),
            canMove: () => true,
            onSaveToLocal: vi.fn(),
            canSaveToLocal: () => true,
            onExportLocal: vi.fn(),
            canExportLocal: () => true,
          }}
          tags={[]}
          onToggleTag={vi.fn()}
          onCreateAndApplyTag={vi.fn()}
          aiSummary={aiSummary}
          translation={translation}
          lightPreview={{ active: false, onToggle: vi.fn() }}
          threadControls={{
            canExpandAll: true,
            allExpanded: false,
            onToggleExpandAll: vi.fn(),
            threadOrder: 'newestFirst',
            onThreadOrderChange: vi.fn(),
          }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )

    const toolbar = screen.getByRole('toolbar', { name: '邮件操作' })
    const dividers = () => toolbar.querySelectorAll('[data-slot="toolbar-divider"]')
    const inlineActionLabels = () => Array.from(toolbar.querySelectorAll('button'))
      .map((button) => button.getAttribute('aria-label'))
      .filter((label): label is string => Boolean(label) && label !== '关闭邮件')

    expect(inlineActionLabels()).toEqual([
      '回复',
      '全部回复',
      '转发',
      '归档',
      '移动到…',
      '删除',
      '标为已读',
      '加星标',
      '标签',
      '延后',
      'AI 摘要',
      '翻译',
      '翻译选项',
      '以浅色查看此邮件',
      '全部展开',
      expect.stringMatching(/^排序：/),
      '更多操作',
    ])
    expect(dividers()).toHaveLength(3)

    // Fold Zone 4 (Tier 1) -> 3 zones visible, 2 dividers.
    fireToolbarWidth(500)
    expect(dividers()).toHaveLength(2)

    // Fold Zone 3 (Tier 2) -> 2 zones visible, 1 divider.
    fireToolbarWidth(320)
    expect(dividers()).toHaveLength(1)

    // Fold Tier 3 -> still 2 zones visible (Reply | Archive, Delete), 1 divider.
    fireToolbarWidth(200)
    expect(dividers()).toHaveLength(1)

    // Fold everything (Tier 5) -> 0 dividers.
    fireToolbarWidth(100)
    expect(dividers()).toHaveLength(0)

    // Single-zone toolbar (local-only copy without RemoveLocal and without tags) -> 0 dividers.
    rerender(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary({ localOnly: true })}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    fireToolbarWidth(800)
    expect(dividers()).toHaveLength(0)
  })

  it('keeps Save to local folder and Save as .eml permanently in the more menu without duplicating when narrow', async () => {
    const user = userEvent.setup()
    const onSaveToLocal = vi.fn()
    const onExportLocal = vi.fn()

    render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary()}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          editAsNewProminent
          onArchive={vi.fn()}
          onSnooze={vi.fn()}
          onDelete={vi.fn()}
          moving={{
            onMove: vi.fn(),
            canMove: () => true,
            onSaveToLocal,
            canSaveToLocal: () => true,
            onExportLocal,
            canExportLocal: () => true,
          }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )

    // Wide width: never rendered inline, yet `···` remains visible even on editAsNewProminent mail without refetchBody.
    fireToolbarWidth(1200)
    expect(screen.queryByRole('button', { name: '保存到本地文件夹…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '保存为 .eml…' })).not.toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: '更多操作' }))
    await user.click(await screen.findByRole('menuitem', { name: '保存到本地文件夹…' }))
    expect(onSaveToLocal).toHaveBeenCalledWith(expect.objectContaining({ id: 'msg-1' }))

    await user.click(screen.getByRole('button', { name: '更多操作' }))
    await user.click(await screen.findByRole('menuitem', { name: '保存为 .eml…' }))
    expect(onExportLocal).toHaveBeenCalledWith(expect.objectContaining({ id: 'msg-1' }))

    // Narrow width (Tiers 1-3 folded): local file actions and Snooze each appear once without duplication.
    fireToolbarWidth(210)
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    expect(await screen.findAllByRole('menuitem', { name: '保存到本地文件夹…' })).toHaveLength(1)
    expect(screen.getAllByRole('menuitem', { name: '保存为 .eml…' })).toHaveLength(1)
    expect(screen.getAllByRole('menuitem', { name: '延后' })).toHaveLength(1)
  })

  it('uses conversation triage labels in narrow overflow menus and handles localOnly / allLocalOnly states cleanly', async () => {
    const user = userEvent.setup()
    const onDelete = vi.fn()
    const onArchive = vi.fn()
    const onMove = vi.fn()
    const onRemoveLocal = vi.fn()
    const { rerender } = render(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary({ localOnly: true })}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onDelete={onDelete}
          onArchive={onArchive}
          onRemoveLocal={onRemoveLocal}
          moving={{ onMove, canMove: () => true }}
          conversationTriage={{ active: true, archived: false, allLocalOnly: false }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )

    // Wide: even when the active card is localOnly, a non-allLocalOnly conversation exposes conversation Archive/Move/Delete.
    fireToolbarWidth(1200)
    expect(screen.getByRole('button', { name: '归档对话' })).toBeEnabled()
    expect(screen.getByRole('button', { name: '移动对话到…' })).toBeEnabled()
    expect(screen.getByRole('button', { name: '删除对话' })).toBeEnabled()

    // Very narrow (Tiers 1-4 folded): overflow menu shows conversation labels.
    fireToolbarWidth(80)
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    expect(await screen.findByRole('menuitem', { name: '归档对话' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '移动对话到…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '删除对话' })).toBeInTheDocument()
    await user.keyboard('{Escape}')

    // When allLocalOnly is true, Move is omitted from both inline and overflow menus, and Remove local copy is shown.
    rerender(
      <TooltipProvider>
        <ReaderToolbar
          summary={sampleSummary({ localOnly: true })}
          onClose={vi.fn()}
          onFlag={vi.fn()}
          onRespond={vi.fn()}
          onDelete={onDelete}
          onArchive={onArchive}
          onRemoveLocal={onRemoveLocal}
          moving={{ onMove, canMove: () => false }}
          conversationTriage={{ active: true, archived: false, allLocalOnly: true }}
          report={vi.fn()}
        />
      </TooltipProvider>,
    )
    fireToolbarWidth(80)
    await user.click(screen.getByRole('button', { name: '更多操作' }))
    expect(await screen.findByRole('menuitem', { name: '从本机移除' })).toBeInTheDocument()
    expect(screen.queryByRole('menuitem', { name: '移动对话到…' })).not.toBeInTheDocument()
  })
})

describe('ReaderToolbar label metrics', () => {
  it('measures CJK names at full width and Latin names at about half', () => {
    expect(labelTextPx('回复')).toBe(24)
    expect(labelTextPx('Reply')).toBe(Math.ceil(5 * 6.3))
    expect(labelledSlotPx('回复')).toBe(36 + 4 + 24)
  })

  it('picks the label mode from the room the row has, keeping the overflow trigger in the budget', () => {
    const widths = {
      none: { 1: 36, 2: 84, 3: 72, 4: 156 },
      respond: { 1: 36, 2: 84, 3: 152, 4: 184 },
    }
    expect(pickLabelMode(0, widths)).toBe('none')
    expect(pickLabelMode(455, widths)).toBe('none')
    expect(pickLabelMode(456, widths)).toBe('respond')
    // There is no wider mode: extra room never labels anything beyond the reply group.
    expect(pickLabelMode(4000, widths)).toBe('respond')
    // With the overflow trigger always present, 40px of the width is reserved for it.
    expect(pickLabelMode(495, widths, true)).toBe('none')
    expect(pickLabelMode(496, widths, true)).toBe('respond')
  })
})
