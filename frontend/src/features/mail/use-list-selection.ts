import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import type { EmailSelection, EmailSummary, SelectedEmail } from '@/generated/accounts'

/** The most messages one batch action may name, as the host enforces. */
export const SELECTION_LIMIT = 500

/** The fields a batch action needs, from a listed row or from "select all". */
export function toSelected(row: SelectedEmail | EmailSummary): SelectedEmail {
  const { id, accountId, folderId, isRead, isStarred, archived, setAside, localOnly, tagIds } = row
  const rawSender = 'from' in row ? (localOnly ? '' : row.from.address) : (row.senderAddress ?? '')
  const senderAddress = rawSender.trim()
  const snoozed = 'snoozedUntil' in row ? Boolean(row.snoozedUntil) : ('snoozed' in row && Boolean(row.snoozed))
  return {
    id,
    accountId,
    folderId,
    isRead,
    isStarred,
    archived,
    localOnly,
    ...(snoozed ? { snoozed: true } : {}),
    ...(setAside ? { setAside: true } : {}),
    ...(tagIds ? { tagIds } : {}),
    ...(senderAddress ? { senderAddress } : {}),
  }
}

type State = {
  scope: string
  active: boolean
  /** True when entered explicitly via the header "Select" button rather than clicking a row/avatar. */
  enteredExplicitly: boolean
  /** Bumped on every entry and exit, so a late "select all" cannot land in another session. */
  session: number
  /** Suspended picks cannot be acted on while a failed page is replaced. */
  suspended?: Map<string, SelectedEmail>
  /** In the order the messages were picked; values may be stale for listed rows. */
  picked: Map<string, SelectedEmail>
  /** The row a Shift+click range starts from: the last one clicked. */
  anchor: string | null
  /** "Select all" picked everything in scope (until something is deselected). */
  all: boolean
  /** Tracks whether the current selection was populated by a preset filter like "Select unread". */
  subset: 'none' | 'unread'
  /** The 500 cap left messages out. */
  truncated: boolean
  /** The rows the previous render listed, to notice the ones that disappear. */
  listed: EmailSummary[]
}

const EMPTY = new Map<string, SelectedEmail>()

function initial(scope: string, listed: EmailSummary[], session = 0): State {
  return { scope, active: false, enteredExplicitly: false, session, picked: EMPTY, anchor: null, all: false, subset: 'none', truncated: false, listed }
}

/** Leaves an implicit (avatar / modifier-click) selection session once empty. */
function leaveIfImplicitEmpty(s: State, picked: Map<string, SelectedEmail>, patch?: Partial<State>): State {
  if (s.active && !s.enteredExplicitly && picked.size === 0) {
    return {
      ...s,
      ...patch,
      active: false,
      enteredExplicitly: false,
      session: s.session + 1,
      picked: EMPTY,
      anchor: null,
      all: false,
      subset: 'none',
      truncated: false,
    }
  }
  return { ...s, ...patch, picked }
}

/** All in-scope messages represented by a single list row (a collapsed conversation expands to its in-scope members). */
export function rowMembers(row: SelectedEmail | EmailSummary): SelectedEmail[] {
  if ('threadGroup' in row && row.threadGroup && row.threadGroup.members.length > 0) {
    return row.threadGroup.members
  }
  return [toSelected(row)]
}

/** Whether every in-scope member represented by a list row is currently selected. */
export function isRowPicked(isSelected: (id: string) => boolean, email: EmailSummary): boolean {
  if (email.senderGroup || email.categoryGroup) return false
  return rowMembers(email).every((member) => isSelected(member.id))
}

/** Adds rows up to the cap; reports whether anything was left out. */
function add(picked: Map<string, SelectedEmail>, rows: Array<SelectedEmail | EmailSummary>) {
  const next = new Map(picked)
  let truncated = false
  for (const row of rows) {
    // A sender's or category's group row stands for many messages and is never picked itself.
    if (('senderGroup' in row && row.senderGroup) || ('categoryGroup' in row && row.categoryGroup)) continue
    for (const member of rowMembers(row)) {
      if (next.has(member.id)) continue
      if (next.size >= SELECTION_LIMIT) {
        truncated = true
        break
      }
      next.set(member.id, member)
    }
    if (truncated) break
  }
  return { next, truncated }
}

function collectListedIds(rows: EmailSummary[]): Set<string> {
  const ids = new Set<string>()
  for (const email of rows) {
    if (email.senderGroup || email.categoryGroup) continue
    if (email.threadGroup?.members.length) {
      for (const member of email.threadGroup.members) ids.add(member.id)
    } else ids.add(email.id)
  }
  return ids
}

/**
 * Multi-select state for the mail list. It never depends on which rows are
 * mounted (the list is virtualized) and can hold messages that are not loaded
 * yet, which "select all" returns from the host. A new scope (mailbox, search,
 * filter) clears it and leaves the mode; rows that drop out of the list
 * (synced away, deleted) silently leave the selection.
 */
export function useListSelection(emails: EmailSummary[], scope: string, suspended = false) {
  const [state, setState] = useState<State>(() => initial(scope, emails))
  // Adjusted while rendering (React's "information from previous renders"), so
  // the list and the selection never disagree for a frame.
  let current = state
  if (state.scope !== scope) {
    current = initial(scope, emails, state.session + 1)
    setState(current)
  } else if (suspended && !state.suspended) {
    current = { ...state, suspended: state.picked, picked: EMPTY, session: state.session + 1,
      anchor: null, all: false, subset: 'none', truncated: false }
    setState(current)
  } else if (!suspended && state.suspended) {
    const listed = collectListedIds(emails)
    const picked = new Map([...state.suspended].filter(([id]) => listed.has(id)))
    current = leaveIfImplicitEmpty(state, picked, { suspended: undefined, listed: emails, session: state.session + 1 })
    setState(current)
  } else if (!suspended && state.listed !== emails) {
    const listed = collectListedIds(emails)
    const previousListed = collectListedIds(state.listed)
    const gone: string[] = []
    let removed = false
    for (const id of previousListed) {
      if (listed.has(id)) continue
      removed = true
      if (state.picked.has(id)) gone.push(id)
    }
    let picked = state.picked
    if (gone.length > 0) {
      picked = new Map(picked)
      for (const id of gone) picked.delete(id)
    }
    current = leaveIfImplicitEmpty(state, picked, { listed: emails, session: removed ? state.session + 1 : state.session })
    setState(current)
  }

  const latestSessionRef = useRef({ scope: current.scope, session: current.session, active: current.active })
  useLayoutEffect(() => {
    latestSessionRef.current = { scope: current.scope, session: current.session, active: current.active }
  }, [current.scope, current.session, current.active])

  const items = useMemo(() => {
    const live = new Map<string, SelectedEmail>()
    for (const email of emails) {
      if (email.threadGroup && email.threadGroup.members.length > 0) {
        for (const member of email.threadGroup.members) live.set(member.id, member)
      } else {
        live.set(email.id, toSelected(email))
      }
    }
    return [...current.picked.values()].map((item) => live.get(item.id) ?? item)
  }, [current.picked, emails])

  /** Avatar click or Cmd/Ctrl/Shift+click outside the mode: only that row, never the opened message. */
  const start = useCallback((email: EmailSummary) => setState((s) => {
    if (s.suspended || email.senderGroup || email.categoryGroup) return s
    const { next, truncated } = add(EMPTY, [email])
    return {
      ...s, active: true, enteredExplicitly: false, session: s.session + 1, picked: next, anchor: email.id, all: false, subset: 'none', truncated,
    }
  }), [])
  const enter = useCallback(() => setState((s) => s.active || s.suspended ? s : ({
    ...s, active: true, enteredExplicitly: true, session: s.session + 1, picked: EMPTY, anchor: null, all: false, subset: 'none', truncated: false,
  })), [])
  const exit = useCallback(() => setState((s) => s.active ? ({
    ...s, suspended: s.suspended ? EMPTY : undefined, active: false, enteredExplicitly: false, session: s.session + 1, picked: EMPTY, anchor: null, all: false, subset: 'none', truncated: false,
  }) : s), [])
  const toggle = useCallback((email: EmailSummary) => setState((s) => {
    if (s.suspended || email.senderGroup || email.categoryGroup) return s
    const members = rowMembers(email)
    const allPicked = members.every((member) => s.picked.has(member.id))
    if (allPicked) {
      const picked = new Map(s.picked)
      for (const member of members) picked.delete(member.id)
      return leaveIfImplicitEmpty(s, picked, { anchor: email.id, all: false, subset: 'none' })
    }
    const { next, truncated } = add(s.picked, [email])
    return { ...s, picked: next, anchor: email.id, subset: 'none', truncated: s.truncated || truncated }
  }), [])
  /** Shift+click: every row from the anchor to this one, in list order. */
  const extend = useCallback((email: EmailSummary, rows: EmailSummary[]) => setState((s) => {
    if (s.suspended || email.senderGroup || email.categoryGroup) return s
    const from = s.anchor === null ? -1 : rows.findIndex((row) => row.id === s.anchor)
    const to = rows.findIndex((row) => row.id === email.id)
    if (to < 0) return s
    const range = from < 0 ? [email] : rows.slice(Math.min(from, to), Math.max(from, to) + 1)
    const { next, truncated } = add(s.picked, range)
    return { ...s, picked: next, anchor: from < 0 ? email.id : s.anchor, subset: 'none', truncated: s.truncated || truncated }
  }), [])
  const deselectAll = useCallback(() => setState((s) => ({ ...s, session: s.session + 1, enteredExplicitly: true, picked: EMPTY, all: false, subset: 'none', truncated: false })), [])
  /** Loads every message in scope (up to the cap) from the host; ignored if the scope or session changed meanwhile. */
  const { scope: currentScope, session } = current
  const selectAll = useCallback(async (load: () => Promise<EmailSelection>) => {
    const selection = await load()
    setState((s) => {
      if (s.suspended || s.scope !== currentScope || s.session !== session) return s
      const { next, truncated } = add(EMPTY, selection.items)
      if (!s.active) {
        if (next.size === 0) return s
        return {
          ...s,
          active: true,
          enteredExplicitly: false,
          session: s.session + 1,
          anchor: null,
          picked: next,
          all: true,
          subset: 'none',
          truncated: selection.truncated || truncated,
        }
      }
      return { ...s, picked: next, all: true, subset: 'none', truncated: selection.truncated || truncated }
    })
  }, [currentScope, session])
  /** Loads unread messages in scope (up to the cap); empty results keep the current selection intact. */
  const selectUnread = useCallback(async (load: () => Promise<EmailSelection>): Promise<number | null> => {
    const selection = await load()
    const { next, truncated } = add(EMPTY, selection.items)
    const latest = latestSessionRef.current
    if (latest.scope !== currentScope || latest.session !== session) return null
    if (next.size === 0) return latest.active ? 0 : null
    setState((s) => {
      if (s.suspended || s.scope !== currentScope || s.session !== session) return s
      if (!s.active) {
        return {
          ...s,
          active: true,
          enteredExplicitly: true,
          session: s.session + 1,
          anchor: null,
          picked: next,
          all: false,
          subset: 'unread',
          truncated: selection.truncated || truncated,
        }
      }
      return {
        ...s,
        enteredExplicitly: true,
        anchor: null,
        picked: next,
        all: false,
        subset: 'unread',
        truncated: selection.truncated || truncated,
      }
    })
    return next.size
  }, [currentScope, session])
  /** Takes messages out, e.g. the ones a batch action finished. */
  const drop = useCallback((ids: string[]) => setState((s) => {
    if (!ids.some((id) => s.picked.has(id))) return s
    const picked = new Map(s.picked)
    for (const id of ids) picked.delete(id)
    return leaveIfImplicitEmpty(s, picked, { subset: 'none' })
  }), [])
  /** Keeps only these messages selected (the ones an action could not finish). */
  const keep = useCallback((ids: string[]) => setState((s) => {
    const wanted = new Set(ids)
    const picked = new Map([...s.picked].filter(([id]) => wanted.has(id)))
    return leaveIfImplicitEmpty(s, picked, { session: s.session + 1, anchor: null, all: false, subset: 'none', truncated: false })
  }), [])
  /** Keeps unloaded picked items' `tagIds` in sync after batch tagging. */
  const updateTags = useCallback((ids: string[], tagId: string, attach: boolean) => setState((s) => {
    if (!ids.some((id) => s.picked.has(id))) return s
    const picked = new Map(s.picked)
    for (const id of ids) {
      const existing = picked.get(id)
      if (!existing) continue
      const currentTags = existing.tagIds ?? []
      const nextTags = attach
        ? (currentTags.includes(tagId) ? currentTags : [...currentTags, tagId])
        : currentTags.filter((item) => item !== tagId)
      picked.set(id, { ...existing, tagIds: nextTags })
    }
    return { ...s, picked }
  }), [])

  const picked = current.picked
  const isSelected = useCallback((id: string) => picked.has(id), [picked])
  // "Everything" stops being true once a listed row is outside the selection,
  // e.g. new mail that arrived after selecting all.
  const allSelected = current.active && current.all && picked.size > 0 && emails.every((email) => email.senderGroup || email.categoryGroup || rowMembers(email).every((member) => picked.has(member.id)))
  const unreadSelected = current.active && current.subset === 'unread' && picked.size > 0

  return {
    active: !suspended && current.active,
    count: picked.size,
    items,
    isSelected,
    allSelected,
    unreadSelected,
    truncated: current.active && current.truncated,
    start, enter, exit, toggle, extend, deselectAll, selectAll, selectUnread, drop, keep, updateTags,
  }
}

export type ListSelection = ReturnType<typeof useListSelection>
