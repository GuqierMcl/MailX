import { act, fireEvent, render, screen } from '@/test/render'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { AssistantCapsule, CAPSULE_ROTATE_MS, type AssistantView } from './assistant-island'

const EMAIL_VIEW: AssistantView = {
  context: { type: 'email', emailId: 'email-1' },
  label: 'Quarterly report',
}

const DRAFT_VIEW: AssistantView = {
  context: { type: 'draft', draftId: 'draft-1' },
  label: 'Draft reply',
}

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, 'visibilityState', { configurable: true, value: state })
  document.dispatchEvent(new Event('visibilitychange'))
}

function mockReducedMotion(matches: boolean) {
  const original = window.matchMedia
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({
    matches: query === '(prefers-reduced-motion: reduce)' ? matches : false,
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  })))
  return () => vi.stubGlobal('matchMedia', original)
}

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  setVisibility('visible')
})

describe('AssistantCapsule placeholder rotation', () => {
  it('rotates context-aware placeholders on a timer while keeping aria-label stable and resets on view change', () => {
    vi.useFakeTimers()
    const onOpen = vi.fn()
    const onAsk = vi.fn()
    const { rerender } = render(<AssistantCapsule view={EMAIL_VIEW} onOpen={onOpen} onAsk={onAsk} />)

    const button = screen.getByRole('button', { name: '问问这封邮件' })
    expect(button.className).toContain('w-56')
    expect(button.className).toContain('px-3.5')
    expect(button).toHaveTextContent('问问这封邮件')

    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveAttribute('aria-label', '问问这封邮件')
    expect(button).toHaveTextContent('提炼这封邮件的核心要点')

    // Clicking the capsule itself while rotated opens the island without auto-sending.
    fireEvent.click(button)
    expect(onOpen).toHaveBeenCalledOnce()
    expect(onAsk).not.toHaveBeenCalled()

    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveTextContent('看看有什么待办或截止日期')

    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveTextContent('让 AI 帮你起草一封回复')

    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveTextContent('问问这封邮件')

    // Switching context resets back to the new context's primary label immediately.
    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveTextContent('提炼这封邮件的核心要点')
    rerender(<AssistantCapsule view={DRAFT_VIEW} onOpen={onOpen} onAsk={onAsk} />)
    const draftButton = screen.getByRole('button', { name: '问问这份草稿' })
    expect(draftButton).toHaveTextContent('问问这份草稿')
  })

  it('expands to w-80 on hover and pauses rotation while suggestions are open', () => {
    vi.useFakeTimers()
    render(<AssistantCapsule view={EMAIL_VIEW} onOpen={vi.fn()} onAsk={vi.fn()} />)
    const area = document.querySelector<HTMLElement>('[data-slot="assistant-capsule-area"]')!
    const button = screen.getByRole('button', { name: '问问这封邮件' })

    fireEvent.pointerEnter(area)
    expect(button.className).toContain('w-80')
    expect(button).toHaveTextContent('问问这封邮件')

    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS * 3) })
    expect(button).toHaveTextContent('问问这封邮件')

    fireEvent.pointerLeave(area)
    act(() => { vi.advanceTimersByTime(300) })
    expect(button.className).toContain('w-56')

    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveTextContent('提炼这封邮件的核心要点')
  })

  it('pauses rotation while the document is hidden and disables it when reduced motion is preferred', () => {
    vi.useFakeTimers()
    render(<AssistantCapsule view={null} onOpen={vi.fn()} onAsk={vi.fn()} />)
    const button = screen.getByRole('button', { name: '问问你的邮件' })

    act(() => { setVisibility('hidden') })
    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS * 2) })
    expect(button).toHaveTextContent('问问你的邮件')

    act(() => { setVisibility('visible') })
    act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS) })
    expect(button).toHaveTextContent('看看今天收到了哪些重要信')

    const restore = mockReducedMotion(true)
    try {
      const { unmount } = render(<AssistantCapsule view={EMAIL_VIEW} onOpen={vi.fn()} onAsk={vi.fn()} />)
      const reducedButton = screen.getByRole('button', { name: '问问这封邮件' })
      act(() => { vi.advanceTimersByTime(CAPSULE_ROTATE_MS * 3) })
      expect(reducedButton).toHaveTextContent('问问这封邮件')
      unmount()
    } finally {
      restore()
    }
  })
})
