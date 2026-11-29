import { useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'

/**
 * Carries the value of an add-on's hook from the component that runs it to
 * the components that show it. The hook runs in its own component under a
 * `FailureBoundary`, so a failing add-on publishes `null` and goes away
 * instead of taking the parent (the whole workbench) down with it.
 */
export type AddonSlot<T> = {
  get: () => T | null
  set: (value: T | null) => void
  subscribe: (listener: () => void) => () => void
}

export function createAddonSlot<T>(): AddonSlot<T> {
  let value: T | null = null
  const listeners = new Set<() => void>()
  return {
    get: () => value,
    set: (next) => {
      if (Object.is(value, next)) return
      value = next
      listeners.forEach((listener) => listener())
    },
    subscribe: (listener) => {
      listeners.add(listener)
      return () => { listeners.delete(listener) }
    },
  }
}

/** One slot for the lifetime of the calling component. */
export function useAddonSlot<T>(): AddonSlot<T> {
  const [slot] = useState(createAddonSlot<T>)
  return slot
}

/** The add-on's current value; `null` while it has none or after it failed. */
export function useAddonValue<T>(slot: AddonSlot<T>): T | null {
  return useSyncExternalStore(slot.subscribe, slot.get, slot.get)
}

function sameFields(a: object | null, b: object | null): boolean {
  if (a === b) return true
  if (!a || !b) return false
  const keys = Object.keys(a)
  if (keys.length !== Object.keys(b).length) return false
  return keys.every((key) => Object.is((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key]))
}

/**
 * Publishes `value` to `slot` before paint, only when one of its fields
 * changed, so readers do not render again for nothing.
 *
 * With `stableActions`, function fields are replaced by fixed forwarders to
 * the latest value: for hooks whose functions only act (translate, dismiss,
 * ...) and whose state is all in plain fields. A hook whose functions read
 * state (`status(id)`) must keep its result stable itself, e.g. with `useMemo`.
 */
export function usePublishAddon<T extends object>(slot: AddonSlot<T>, value: T, stableActions: boolean) {
  const latest = useRef(value)
  const forwarders = useRef(new Map<string, (...args: unknown[]) => unknown>())
  useLayoutEffect(() => {
    latest.current = value
    let next = value
    if (stableActions) {
      const fields: Record<string, unknown> = {}
      for (const [key, field] of Object.entries(value)) {
        if (typeof field !== 'function') { fields[key] = field; continue }
        let forward = forwarders.current.get(key)
        if (!forward) {
          forward = (...args) => ((latest.current as Record<string, (...args: unknown[]) => unknown>)[key])(...args)
          forwarders.current.set(key, forward)
        }
        fields[key] = forward
      }
      next = fields as T
    }
    if (!sameFields(slot.get(), next)) slot.set(next)
  })
  useLayoutEffect(() => () => slot.set(null), [slot])
}

/** Rendered in place of a failed add-on: its readers see `null`. */
export function useClearAddon<T>(slot: AddonSlot<T>) {
  useLayoutEffect(() => slot.set(null), [slot])
}
