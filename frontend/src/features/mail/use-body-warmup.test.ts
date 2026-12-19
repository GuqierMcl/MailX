import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { EmailSummary } from '@/generated/accounts'
import { BODY_WARMUP_HOVER_MS, needsBodyDownload, useBodyWarmup } from './use-body-warmup'

function row(id: string, bodyState: EmailSummary['bodyState'] = 'missing', localOnly = false): EmailSummary {
  return {
    id, accountId: 'account', folderId: 'inbox', subject: id, from: { name: null, address: 'test@example.com' },
    receivedAt: '2026-10-20T00:00:00Z', isRead: false, isStarred: false, pendingChanges: false, matchSnippet: null, senderGroup: null,
    to: { addresses: [], total: 0 }, localOnly, archived: false, hasAttachment: false,
    bodyState, previewState: 'missing', offlineState: 'headersOnly', preview: '',
  }
}

describe('body connection warm-up on hover', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('hints only rows whose body still has to be downloaded', () => {
    expect(needsBodyDownload(row('missing'))).toBe(true)
    expect(needsBodyDownload(row('ready', 'ready'))).toBe(false)
    expect(needsBodyDownload(row('failed', 'failed'))).toBe(false)
    expect(needsBodyDownload(row('local', 'missing', true))).toBe(false)
  })

  it('waits for the pointer to rest on a row before hinting it', () => {
    const warm = vi.fn()
    const { result } = renderHook(() => useBodyWarmup(warm))
    act(() => { result.current.hover(row('one')) })
    act(() => { vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS - 1) })
    expect(warm).not.toHaveBeenCalled()
    act(() => { vi.advanceTimersByTime(1) })
    expect(warm).toHaveBeenCalledExactlyOnceWith('one')
  })

  it('sends nothing for rows passed over, left early or already downloaded', () => {
    const warm = vi.fn()
    const { result } = renderHook(() => useBodyWarmup(warm))
    act(() => {
      result.current.hover(row('one'))
      vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS / 2)
      result.current.hover(row('two'))
    })
    act(() => { vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS) })
    expect(warm).toHaveBeenCalledExactlyOnceWith('two')

    warm.mockClear()
    act(() => {
      result.current.hover(row('three'))
      result.current.leave()
      result.current.hover(row('ready', 'ready'))
      result.current.hover(undefined)
    })
    act(() => { vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS * 2) })
    expect(warm).not.toHaveBeenCalled()
  })

  it('prefetches any rested row but warms a connection only for a missing body', () => {
    const warm = vi.fn()
    const prefetch = vi.fn()
    const { result } = renderHook(() => useBodyWarmup(warm, prefetch))
    const ready = row('ready', 'ready')
    act(() => { result.current.hover(ready) })
    act(() => { vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS) })
    expect(prefetch).toHaveBeenCalledExactlyOnceWith(ready)
    expect(warm).not.toHaveBeenCalled()

    const missing = row('missing')
    act(() => { result.current.hover(missing) })
    act(() => { vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS) })
    expect(prefetch).toHaveBeenLastCalledWith(missing)
    expect(warm).toHaveBeenCalledExactlyOnceWith('missing')
  })

  it('keeps stable handlers across renders and stops on unmount', () => {
    const warm = vi.fn()
    const { result, rerender, unmount } = renderHook(({ handler }) => useBodyWarmup(handler), { initialProps: { handler: warm } })
    const first = result.current
    rerender({ handler: warm })
    expect(result.current).toBe(first)
    act(() => { result.current.hover(row('one')) })
    unmount()
    act(() => { vi.advanceTimersByTime(BODY_WARMUP_HOVER_MS * 2) })
    expect(warm).not.toHaveBeenCalled()
  })
})
