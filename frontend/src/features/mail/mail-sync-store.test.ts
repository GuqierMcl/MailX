import { act, renderHook } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState } from '@/generated/accounts'
import { publishSyncStates, useAccountSyncState, useSyncStates } from './mail-sync-store'

const state = (id: string, sequence: number) => ({ accountId: id, sequence, folders: [] }) as unknown as AccountSyncState

describe('mail-sync-store', () => {
  it('wakes only the subscribers of the account whose snapshot changed', () => {
    publishSyncStates({})
    let aRenders = 0
    let bRenders = 0
    const a = renderHook(() => { aRenders += 1; return useAccountSyncState('a') })
    const b = renderHook(() => { bRenders += 1; return useAccountSyncState('b') })
    const baseA = aRenders
    const baseB = bRenders
    act(() => { publishSyncStates({ a: state('a', 1) }) })
    expect(a.result.current?.sequence).toBe(1)
    expect(aRenders).toBeGreaterThan(baseA)
    expect(bRenders).toBe(baseB)
    expect(b.result.current).toBeUndefined()
  })

  it('keeps the whole map available for map-wide subscribers', () => {
    publishSyncStates({ a: state('a', 2) })
    const all = renderHook(() => useSyncStates())
    expect(all.result.current.a?.sequence).toBe(2)
    act(() => { publishSyncStates({}) })
    expect(all.result.current).toEqual({})
  })
})
