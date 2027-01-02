import { act, fireEvent, render, screen } from '@/test/render'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Toaster, toast } from './toast'

function setVisibilityState(state: DocumentVisibilityState) {
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    value: state,
  })
}

async function flushToastRemoval() {
  // Base UI waits one animation frame + Promise.all(getAnimations()) microtask before unmounting a closed toast.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(32)
  })
}

describe('toast wall-clock expiry', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date('2026-12-14T10:00:00Z'))
    setVisibilityState('visible')
  })

  afterEach(async () => {
    act(() => {
      toast.close()
    })
    await flushToastRemoval()
    setVisibilityState('visible')
    vi.useRealTimers()
  })

  it.each(['hover', 'keyboard'])('keeps absolute deadlines while %s pauses regular toasts', async interaction => {
    render(<Toaster />)
    act(() => {
      toast.info('Regular', { timeout: 800 })
      toast.info('Fixed', { expiresAt: Date.now() + 1000, action: { label: 'Undo', onClick: vi.fn() } })
    })
    if (interaction === 'hover') fireEvent.mouseEnter(screen.getByLabelText('通知'))
    else act(() => screen.getByRole('button', { name: 'Undo' }).focus())
    await act(async () => { await vi.advanceTimersByTimeAsync(1100) })
    await flushToastRemoval()
    expect(screen.queryByText('Fixed')).not.toBeInTheDocument()
    expect(screen.getByText('Regular')).toBeInTheDocument()
    fireEvent.blur(window)
    await act(async () => { await vi.advanceTimersByTimeAsync(900) })
    expect(screen.queryByText('Regular')).not.toBeInTheDocument()
  })

  it('removes an overdue fixed action on resume after background timers were throttled', async () => {
    render(<Toaster />)
    act(() => { toast.info('Fixed', { expiresAt: Date.now() + 1000 }) })
    fireEvent.mouseEnter(screen.getByLabelText('通知'))
    setVisibilityState('hidden')
    fireEvent(document, new Event('visibilitychange'))
    vi.setSystemTime(Date.now() + 1100)
    setVisibilityState('visible')
    fireEvent(document, new Event('visibilitychange'))
    await flushToastRemoval()
    expect(screen.queryByText('Fixed')).not.toBeInTheDocument()
  })

  it('auto-dismisses foreground toasts after their timeout', async () => {
    render(<Toaster />)
    act(() => {
      toast.info('已移到“已删除”')
    })
    expect(screen.getByText('已移到“已删除”')).toBeInTheDocument()

    await act(async () => {
      await vi.advanceTimersByTimeAsync(4900)
    })
    expect(screen.getByText('已移到“已删除”')).toBeInTheDocument()

    await act(async () => {
      await vi.advanceTimersByTimeAsync(150)
    })
    expect(screen.queryByText('已移到“已删除”')).not.toBeInTheDocument()
  })

  it('keeps a burst within four rows through dismissal and preserves the next Undo action', async () => {
    render(<Toaster />)
    const undo = vi.fn()
    act(() => {
      for (let batch = 1; batch <= 11; batch++) {
        toast.info(`Archived batch ${batch}`, { action: { label: 'Undo', onClick: () => undo(batch) } })
      }
    })

    expect(screen.getAllByRole('dialog')).toHaveLength(4)
    expect(screen.getByText('Archived batch 8')).toBeVisible()
    expect(screen.getByText('Archived batch 7')).not.toBeVisible()
    fireEvent.click(screen.getAllByText('×')[0])
    // The exiting row still occupies a slot until its animation finishes.
    expect(screen.getAllByRole('dialog')).toHaveLength(4)
    await flushToastRemoval()
    expect(screen.queryByText('Archived batch 11')).not.toBeInTheDocument()
    expect(screen.getByText('Archived batch 7')).toBeVisible()
    expect(screen.getByText('Archived batch 6')).not.toBeVisible()
    fireEvent.click(screen.getAllByRole('button', { name: 'Undo' })[3])
    expect(undo).toHaveBeenCalledExactlyOnceWith(7)
  })

  it('resumes the remaining timeout when a hovered, focused close button disappears without leave or blur', async () => {
    render(<Toaster />)
    act(() => {
      toast.info('Remaining')
      toast.info('Dismiss me')
    })
    await act(async () => { await vi.advanceTimersByTimeAsync(2000) })
    const close = screen.getAllByText('×')[0]
    fireEvent.mouseEnter(close)
    fireEvent.focusIn(close)
    await act(async () => { await vi.advanceTimersByTimeAsync(6000) })
    expect(screen.getByText('Remaining')).toBeVisible()
    fireEvent.click(close)
    await flushToastRemoval()
    expect(screen.queryByText('Dismiss me')).not.toBeInTheDocument()
    await act(async () => { await vi.advanceTimersByTimeAsync(2900) })
    expect(screen.getByText('Remaining')).toBeVisible()
    await act(async () => { await vi.advanceTimersByTimeAsync(200) })
    expect(screen.queryByText('Remaining')).not.toBeInTheDocument()
  })

  it('keeps expiry paused when keyboard focus moves to the next toast', async () => {
    render(<Toaster />)
    act(() => {
      toast.info('Focused')
      toast.info('Dismiss me')
    })
    const close = screen.getAllByText('×')[0]
    act(() => { close.focus() })
    fireEvent.click(close)
    await flushToastRemoval()
    const next = screen.getByRole('dialog', { name: 'Focused' })
    expect(next).toHaveFocus()
    await act(async () => { await vi.advanceTimersByTimeAsync(6000) })
    expect(next).toHaveFocus()
    act(() => { next.blur() })
    await act(async () => { await vi.advanceTimersByTimeAsync(5050) })
    expect(screen.queryByText('Focused')).not.toBeInTheDocument()
  })

  it('hands keyboard focus to the queued toast once the fourth row finishes exiting', async () => {
    render(<Toaster />)
    act(() => {
      for (let batch = 1; batch <= 5; batch++) toast.info(`Batch ${batch}`)
    })
    const fourth = screen.getByRole('dialog', { name: 'Batch 2' })
    act(() => { fourth.focus() })
    fireEvent.keyDown(fourth, { key: 'Escape' })
    expect(screen.getByLabelText('通知')).toHaveFocus()
    expect(screen.getByText('Batch 1')).not.toBeVisible()
    await flushToastRemoval()

    const promoted = screen.getByRole('dialog', { name: 'Batch 1' })
    expect(promoted).toHaveFocus()
    await act(async () => { await vi.advanceTimersByTimeAsync(6000) })
    expect(promoted).toHaveFocus()
    act(() => { promoted.blur() })
    await act(async () => { await vi.advanceTimersByTimeAsync(5050) })
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument()
  })

  it('does not take focus back if the user leaves during the fourth row exit', async () => {
    render(<><button>Outside</button><Toaster /></>)
    act(() => {
      for (let batch = 1; batch <= 5; batch++) toast.info(`Batch ${batch}`)
    })
    const close = screen.getAllByText('×')[3]
    act(() => { close.focus() })
    fireEvent.keyDown(close, { key: 'Escape' })
    expect(screen.getByLabelText('通知')).toHaveFocus()
    const outside = screen.getByRole('button', { name: 'Outside' })
    act(() => { outside.focus() })
    await flushToastRemoval()
    expect(screen.getByText('Batch 1')).toBeVisible()
    expect(outside).toHaveFocus()
  })

  it('dismisses stacked delete-undo toasts even after window blur and minimize to tray', async () => {
    render(<Toaster />)
    act(() => {
      toast.info('已移到“已删除” #1', { action: { label: '撤销', onClick: vi.fn() } })
      toast.info('已移到“已删除” #2', { action: { label: '撤销', onClick: vi.fn() } })
      toast.info('已移到“已删除” #3', { action: { label: '撤销', onClick: vi.fn() } })
    })
    expect(screen.getByText('已移到“已删除” #1')).toBeInTheDocument()
    expect(screen.getByText('已移到“已删除” #2')).toBeInTheDocument()
    expect(screen.getByText('已移到“已删除” #3')).toBeInTheDocument()

    act(() => {
      fireEvent.blur(window)
      setVisibilityState('hidden')
      document.dispatchEvent(new Event('visibilitychange'))
    })

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5050)
    })

    expect(screen.queryByText('已移到“已删除” #1')).not.toBeInTheDocument()
    expect(screen.queryByText('已移到“已删除” #2')).not.toBeInTheDocument()
    expect(screen.queryByText('已移到“已删除” #3')).not.toBeInTheDocument()
  })

  it('immediately clears overdue toasts upon returning from tray when background timers were throttled', async () => {
    render(<Toaster />)
    act(() => {
      toast.info('历史删除提示', { action: { label: '撤销', onClick: vi.fn() } })
    })
    expect(screen.getByText('历史删除提示')).toBeInTheDocument()

    act(() => {
      fireEvent.blur(window)
      setVisibilityState('hidden')
      document.dispatchEvent(new Event('visibilitychange'))
    })

    // Simulate OS sleep / background timer throttling: wall clock advances 60s
    // without firing pending setTimeout callbacks.
    vi.setSystemTime(Date.now() + 60_000)

    act(() => {
      setVisibilityState('visible')
      document.dispatchEvent(new Event('visibilitychange'))
    })
    await flushToastRemoval()

    expect(screen.queryByText('历史删除提示')).not.toBeInTheDocument()
  })

  it('pauses expiry while hovered in a focused visible window, but clears hover pause on tray hide', async () => {
    render(<Toaster />)
    act(() => {
      toast.info('悬停测试')
    })
    const viewport = screen.getByLabelText('通知')

    // Hover in visible focused window pauses wall-clock countdown.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000)
      fireEvent.mouseEnter(viewport)
      await vi.advanceTimersByTimeAsync(10_000)
    })
    expect(screen.getByText('悬停测试')).toBeInTheDocument()

    // Leaving viewport resumes remaining 3000ms.
    await act(async () => {
      fireEvent.mouseLeave(viewport)
      await vi.advanceTimersByTimeAsync(2900)
    })
    expect(screen.getByText('悬停测试')).toBeInTheDocument()

    await act(async () => {
      await vi.advanceTimersByTimeAsync(150)
    })
    expect(screen.queryByText('悬停测试')).not.toBeInTheDocument()

    // Hovering then immediately minimizing to tray must not leave hover pause stuck.
    act(() => {
      toast.info('托盘清除悬停测试')
    })
    act(() => {
      fireEvent.mouseEnter(viewport)
      fireEvent.blur(window)
      setVisibilityState('hidden')
      document.dispatchEvent(new Event('visibilitychange'))
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5050)
    })
    expect(screen.queryByText('托盘清除悬停测试')).not.toBeInTheDocument()
  })

  it('updates a toast title in place without extending its deadline', async () => {
    render(<Toaster />)
    let id = ''
    act(() => {
      id = toast.info('将在 10 秒后发送', { timeout: 3000, action: { label: '撤销', onClick: vi.fn() } })
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500)
    })
    act(() => {
      toast.update(id, '将在 9 秒后发送')
    })
    expect(screen.getByText('将在 9 秒后发送')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '撤销' })).toBeInTheDocument()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1400)
    })
    expect(screen.getByText('将在 9 秒后发送')).toBeInTheDocument()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200)
    })
    expect(screen.queryByText('将在 9 秒后发送')).not.toBeInTheDocument()
  })

  it('keeps toasts with timeout: 0 open until explicitly closed', async () => {
    render(<Toaster />)
    let id = ''
    act(() => {
      id = toast.info('持久提示', { timeout: 0 })
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000)
    })
    expect(screen.getByText('持久提示')).toBeInTheDocument()

    act(() => {
      toast.close(id)
    })
    await flushToastRemoval()
    expect(screen.queryByText('持久提示')).not.toBeInTheDocument()
  })

  it('lets the user select an error reason but not a success message', () => {
    render(<Toaster />)
    act(() => {
      toast.success('保存成功')
      toast.error('发送失败', { description: 'SMTP 535 认证失败' })
    })

    const errorToast = screen.getAllByText('SMTP 535 认证失败')
      .map((node) => node.closest('[data-slot="toast"]'))
      .find((node) => node !== null)
    expect(errorToast?.querySelector('.select-text')).toHaveTextContent('发送失败')
    const successToast = screen.getAllByText('保存成功')
      .map((node) => node.closest('[data-slot="toast"]'))
      .find((node) => node !== null)
    expect(successToast?.querySelector('.select-text')).toBeNull()
  })
})
