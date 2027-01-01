import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { forgetLocalFlagEcho, noteLocalFlagEcho, resetLocalFlagEchoes, takeLocalFlagEcho } from './mail-change-echo'

beforeEach(() => vi.useFakeTimers())
afterEach(() => {
  resetLocalFlagEchoes()
  vi.useRealTimers()
})

describe('local flag echo registry', () => {
  it('consumes one recorded edit for exactly one matching change', () => {
    noteLocalFlagEcho(['mail-1'])
    expect(takeLocalFlagEcho(['mail-1'], 1)).toBe(true)
    expect(takeLocalFlagEcho(['mail-1'], 1)).toBe(false)
  })

  it('accepts a batch whose ids all match the recorded edit', () => {
    noteLocalFlagEcho(['mail-1', 'mail-2'])
    expect(takeLocalFlagEcho(['mail-2', 'mail-1'], 2)).toBe(true)
  })

  it('rejects a change that mentions an id the window did not edit', () => {
    noteLocalFlagEcho(['mail-1'])
    expect(takeLocalFlagEcho(['mail-1', 'mail-2'], 2)).toBe(false)
  })

  it('rejects an incomplete id sample instead of guessing', () => {
    noteLocalFlagEcho(['mail-1'])
    expect(takeLocalFlagEcho(['mail-1'], 3)).toBe(false)
    expect(takeLocalFlagEcho([], 1)).toBe(false)
  })

  it('forgets a refused edit so its later event is treated as an outside change', () => {
    noteLocalFlagEcho(['mail-1'])
    forgetLocalFlagEcho(['mail-1'])
    expect(takeLocalFlagEcho(['mail-1'], 1)).toBe(false)
  })

  it('expires stale records', () => {
    noteLocalFlagEcho(['mail-1'])
    vi.advanceTimersByTime(5_001)
    expect(takeLocalFlagEcho(['mail-1'], 1)).toBe(false)
  })
})
