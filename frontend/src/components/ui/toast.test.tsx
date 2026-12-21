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
