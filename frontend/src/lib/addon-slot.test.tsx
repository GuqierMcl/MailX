import { act, render } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import { createAddonSlot, useAddonValue, usePublishAddon, type AddonSlot } from './addon-slot'

type Value = { count: number; bump: () => number }

function Source({ slot, count, stableActions }: { slot: AddonSlot<Value>; count: number; stableActions: boolean }) {
  usePublishAddon(slot, { count, bump: () => count + 1 }, stableActions)
  return null
}

function Reader({ slot, onRender }: { slot: AddonSlot<Value>; onRender: (value: Value | null) => void }) {
  onRender(useAddonValue(slot))
  return null
}

describe('add-on slots', () => {
  it('publish before paint, only on changes, and clear when the source goes away', () => {
    const slot = createAddonSlot<Value>()
    const seen = vi.fn()
    const { rerender, unmount } = render(<><Source slot={slot} count={1} stableActions /><Reader slot={slot} onRender={seen} /></>)
    expect(slot.get()?.count).toBe(1)
    const first = slot.get()
    seen.mockClear()

    // Same fields, new function: forwarders keep the published value as is.
    rerender(<><Source slot={slot} count={1} stableActions /><Reader slot={slot} onRender={seen} /></>)
    expect(slot.get()).toBe(first)

    rerender(<><Source slot={slot} count={2} stableActions /><Reader slot={slot} onRender={seen} /></>)
    expect(slot.get()?.count).toBe(2)
    // The forwarder kept its identity and calls the latest function.
    expect(slot.get()?.bump).toBe(first?.bump)
    expect(slot.get()?.bump()).toBe(3)
    expect(seen).toHaveBeenLastCalledWith(expect.objectContaining({ count: 2 }))

    unmount()
    expect(slot.get()).toBeNull()
  })

  it('without stable actions, compare every field as given', () => {
    const slot = createAddonSlot<Value>()
    const { rerender } = render(<Source slot={slot} count={1} stableActions={false} />)
    const first = slot.get()
    rerender(<Source slot={slot} count={1} stableActions={false} />)
    expect(slot.get()).not.toBe(first)
    act(() => slot.set(null))
    expect(slot.get()).toBeNull()
  })
})
