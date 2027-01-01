import { act, renderHook } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import type { AccountSyncState } from '@/generated/accounts'
import { publishSyncStates, useAccountSyncState, useSyncSelector, useSyncStates } from './mail-sync-store'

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

describe('useSyncSelector over a 30-folder sync round', () => {
  it('re-renders its subscriber only when the selected value changes', () => {
    const folder = (folderId: string, phase: 'idle' | 'syncing') =>
      ({ folderId, phase, lastSyncedAt: null, failure: null, failureSince: null, dataRevision: 0 })
    const state = (sequence: number, phases: Record<string, 'idle' | 'syncing'>) =>
      ({ accountId: 'acc-a', mailboxSourceId: 'src-a', generation: 1, sequence, folderRevision: 0, phase: 'syncing', lastSyncedAt: null, failure: null, failureSince: null,
        folders: Object.keys(phases).map((id) => folder(id, phases[id]!)) }) as unknown as AccountSyncState
    const phases: Record<string, 'idle' | 'syncing'> = {}
    for (let i = 0; i < 30; i += 1) phases[`f${i}`] = 'idle'
    publishSyncStates({ 'acc-a': state(1, phases) })

    let renders = 0
    renderHook(() => {
      renders += 1
      // What the workbench selects: is the one folder it watches still idle?
      return useSyncSelector((states) => states['acc-a']?.folders.find((row) => row.folderId === 'f0')?.phase ?? 'idle')
    })
    const base = renders

    // 29 other folders flip syncing -> idle: the selection never changes.
    let sequence = 1
    for (let i = 1; i < 30; i += 1) {
      phases[`f${i}`] = 'syncing'
      sequence += 1
      act(() => { publishSyncStates({ 'acc-a': state(sequence, phases) }) })
      phases[`f${i}`] = 'idle'
      sequence += 1
      act(() => { publishSyncStates({ 'acc-a': state(sequence, phases) }) })
    }
    expect(renders).toBe(base)

    // The watched folder changes once: exactly one re-render.
    phases.f0 = 'syncing'
    sequence += 1
    act(() => { publishSyncStates({ 'acc-a': state(sequence, phases) }) })
    expect(renders).toBe(base + 1)
  })
})
