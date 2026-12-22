import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

type State = {
  scope: string
  active: boolean
  /** True when entered explicitly via the header "Select" button rather than modifier-clicking a row. */
  enteredExplicitly: boolean
  picked: ReadonlySet<string>
  /** Anchor row for Shift+click range selection. */
  anchor: string | null
}

const EMPTY: ReadonlySet<string> = new Set()

function initial(scope: string): State {
  return { scope, active: false, enteredExplicitly: false, picked: EMPTY, anchor: null }
}

function leaveIfImplicitEmpty(
  state: State,
  picked: ReadonlySet<string>,
  patch?: Partial<State>,
): State {
  if (state.active && !state.enteredExplicitly && picked.size === 0) {
    return {
      ...state,
      ...patch,
      active: false,
      enteredExplicitly: false,
      picked: EMPTY,
      anchor: null,
    }
  }
  return { ...state, ...patch, picked }
}

/**
 * Multi-select state for local in-memory lists (Drafts, Outbox, etc.).
 * Mirrors `useListSelection` semantics: resets automatically when `scope`
 * changes, drops items that disappear from `items`, distinguishes explicit
 * ("Select" button) vs implicit (`Cmd/Ctrl`/`Shift` click) entry, and supports
 * `Shift` range selection and `Cmd/Ctrl+A`.
 */
export function useItemSelection<T extends { id: string }>(items: readonly T[], scope: string) {
  const [state, setState] = useState<State>(() => initial(scope))
  const itemsRef = useRef(items)
  useEffect(() => {
    itemsRef.current = items
  })

  let current = state
  if (state.scope !== scope) {
    current = initial(scope)
    setState(current)
  } else if (state.picked.size > 0 || state.anchor !== null) {
    const listedIds = new Set(items.map((item) => item.id))
    let pickedChanged = false
    for (const id of state.picked) {
      if (!listedIds.has(id)) {
        pickedChanged = true
        break
      }
    }
    const nextAnchor = state.anchor && listedIds.has(state.anchor) ? state.anchor : null
    const anchorChanged = nextAnchor !== state.anchor
    if (pickedChanged || anchorChanged) {
      const nextPicked = pickedChanged
        ? new Set([...state.picked].filter((id) => listedIds.has(id)))
        : state.picked
      current = leaveIfImplicitEmpty(state, nextPicked, { anchor: nextAnchor })
      setState(current)
    }
  }

  const enter = useCallback(() => {
    setState((s) => (s.active
      ? s
      : { ...s, active: true, enteredExplicitly: true, picked: EMPTY, anchor: null }))
  }, [])

  const start = useCallback((id: string) => {
    setState((s) => ({
      ...s,
      active: true,
      enteredExplicitly: false,
      picked: new Set([id]),
      anchor: id,
    }))
  }, [])

  const exit = useCallback(() => {
    setState((s) => (s.active
      ? { ...s, active: false, enteredExplicitly: false, picked: EMPTY, anchor: null }
      : s))
  }, [])

  const toggle = useCallback((id: string) => {
    setState((s) => {
      const next = new Set(s.picked)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return leaveIfImplicitEmpty(s, next, { anchor: id })
    })
  }, [])

  const extend = useCallback((id: string) => {
    setState((s) => {
      const ids = itemsRef.current.map((item) => item.id)
      const to = ids.indexOf(id)
      if (to < 0) return s
      const from = s.anchor === null ? -1 : ids.indexOf(s.anchor)
      const range = from < 0 ? [id] : ids.slice(Math.min(from, to), Math.max(from, to) + 1)
      const next = new Set(s.picked)
      for (const itemId of range) next.add(itemId)
      return { ...s, picked: next, anchor: from < 0 ? id : s.anchor }
    })
  }, [])

  const selectAll = useCallback(() => {
    setState((s) => {
      const ids = itemsRef.current.map((item) => item.id)
      if (!s.active) {
        if (ids.length === 0) return s
        return { ...s, active: true, enteredExplicitly: false, picked: new Set(ids), anchor: null }
      }
      return { ...s, picked: new Set(ids) }
    })
  }, [])

  const deselectAll = useCallback(() => {
    setState((s) => ({ ...s, enteredExplicitly: true, picked: EMPTY, anchor: null }))
  }, [])

  const drop = useCallback((ids: readonly string[]) => {
    setState((s) => {
      if (!ids.some((id) => s.picked.has(id))) return s
      const next = new Set(s.picked)
      for (const id of ids) next.delete(id)
      const nextAnchor = s.anchor && next.has(s.anchor) ? s.anchor : null
      return leaveIfImplicitEmpty(s, next, { anchor: nextAnchor })
    })
  }, [])

  const keep = useCallback((ids: readonly string[]) => {
    setState((s) => {
      const wanted = new Set(ids)
      const next = new Set([...s.picked].filter((id) => wanted.has(id)))
      const nextAnchor = s.anchor && next.has(s.anchor) ? s.anchor : null
      return leaveIfImplicitEmpty(s, next, { anchor: nextAnchor })
    })
  }, [])

  const picked = current.picked
  const isSelected = useCallback((id: string) => picked.has(id), [picked])
  const selectedItems = useMemo(
    () => items.filter((item) => picked.has(item.id)),
    [items, picked],
  )
  const allSelected = current.active && items.length > 0 && items.every((item) => picked.has(item.id))

  return {
    active: current.active,
    count: picked.size,
    selectedIds: picked,
    selectedItems,
    isSelected,
    allSelected,
    enter,
    start,
    exit,
    toggle,
    extend,
    selectAll,
    deselectAll,
    drop,
    keep,
  }
}

export type ItemSelection<T extends { id: string }> = ReturnType<typeof useItemSelection<T>>
