import type { ReactNode } from 'react'
import { useAddonValue, useClearAddon, type AddonSlot } from '@/lib/addon-slot'

/** The fallback of a failed add-on source: its readers see `null`. */
export function ClearedAddon<T>({ slot }: { slot: AddonSlot<T> }) {
  useClearAddon(slot)
  return null
}

/**
 * Reads an add-on where it is shown. Only this wrapper renders again when the
 * add-on changes; the component holding the slot must not read it itself,
 * which would re-run the source and publish again.
 */
export function AddonValue<T>({ slot, children }: { slot: AddonSlot<T>; children: (value: T | null) => ReactNode }) {
  return children(useAddonValue(slot))
}
