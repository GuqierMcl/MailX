import type { EmailSummary, ThreadExpand, ThreadOrder } from '@/generated/accounts'

export type ThreadMode = 'thread' | 'single'

/** Hard cap on simultaneously expanded cards to keep WebView memory & document tokens bounded. */
export const MAX_EXPANDED_CARDS = 16

/** Conversations with up to this many messages open with every card expanded by default. */
export const DEFAULT_EXPAND_ALL_LIMIT = 10

/** Maximum unread messages expanded automatically in `unreadAndLatest` mode or very long (>10) threads. */
export const DEFAULT_UNREAD_EXPAND_LIMIT = 5

/** Minimum contiguous hidden collapsed rows before folding them into a single pill. */
const MIN_FOLDED_RUN = 3

/** Ephemeral UI state preserved across multi-select entry/exit for one conversation session. */
export type SavedThreadUiState = {
  expandedIds: string[]
  showAllMiddle: boolean
  scrollTop: number
  recentlyRemovedExpanded: string[]
}

export function initialExpandedIds(
  messages: EmailSummary[],
  entryId: string,
  threadExpand: ThreadExpand = 'all',
  preferEntry = true,
): string[] {
  if (messages.length === 0) return []
  const hasEntry = messages.some((message) => message.id === entryId)
  const anchorId = preferEntry && hasEntry ? entryId : messages[messages.length - 1].id
  if (threadExpand === 'unreadAndLatest') {
    const unread = messages.filter((message) => !message.isRead)
    if (unread.length > 0) {
      const ids = new Set<string>()
      ids.add(anchorId)
      for (const message of unread.slice(-DEFAULT_UNREAD_EXPAND_LIMIT)) {
        ids.add(message.id)
      }
      return [...ids]
    }
    return [anchorId]
  }
  // Normal conversations (<= 10 messages) expand completely on open so the full
  // thread reads continuously without extra clicks.
  if (messages.length <= DEFAULT_EXPAND_ALL_LIMIT) {
    return messages.map((message) => message.id)
  }
  const ids = new Set<string>()
  // Keep the active/entry card expanded alongside the latest 5 messages.
  ids.add(hasEntry ? entryId : messages[messages.length - 1].id)
  // For long (>10) threads, expand latest 5 messages plus up to 5 latest unread messages.
  for (const message of messages.slice(-5)) {
    if (ids.size >= MAX_EXPANDED_CARDS) break
    ids.add(message.id)
  }
  const unread = messages.filter((message) => !message.isRead)
  for (const message of unread.slice(-DEFAULT_UNREAD_EXPAND_LIMIT)) {
    if (ids.size >= MAX_EXPANDED_CARDS) break
    ids.add(message.id)
  }
  return [...ids]
}

export type StreamItem =
  | { kind: 'message'; message: EmailSummary; index: number }
  | { kind: 'hidden'; messages: EmailSummary[]; startIndex: number }

/** The cards in the order the reader shows them. */
export function displayOrder(messages: EmailSummary[], order: ThreadOrder): EmailSummary[] {
  return order === 'newestFirst' ? [...messages].reverse() : messages
}

/**
 * The message that should take focus when one card goes away: the next card in
 * the reading order, otherwise the last one still shown.
 */
export function neighborAfterRemoval(
  messages: EmailSummary[],
  removedId: string,
  isLost: (id: string) => boolean,
  order: ThreadOrder,
): EmailSummary | null {
  const ordered = displayOrder(messages, order)
  const index = ordered.findIndex((message) => message.id === removedId)
  if (index < 0) {
    return ordered.filter((message) => !isLost(message.id)).at(-1) ?? null
  }
  const after = ordered
    .slice(index + 1)
    .find((message) => message.id !== removedId && !isLost(message.id))
  if (after) return after
  return ordered
    .slice(0, index)
    .filter((message) => !isLost(message.id))
    .at(-1) ?? null
}

/**
 * The card a conversation opens on: the first unread message, otherwise the
 * message the user opened, otherwise the newest expanded one. Short threads used
 * to stay at the oldest message, leaving the latest content below the fold.
 */
export function initialScrollTarget(
  messages: EmailSummary[],
  expandedIds: ReadonlySet<string>,
  entryId: string,
  preferEntry = true,
): string | null {
  const expanded = messages.filter((message) => expandedIds.has(message.id))
  const unread = expanded.find((message) => !message.isRead)
  if (unread) return unread.id
  if (preferEntry && expanded.some((message) => message.id === entryId)) return entryId
  return expanded.at(-1)?.id ?? null
}

export function buildVisibleItems(
  messages: EmailSummary[],
  expandedIds: ReadonlySet<string>,
  showAllMiddle: boolean,
): StreamItem[] {
  if (messages.length === 0) return []
  if (showAllMiddle || messages.length <= 4) {
    return messages.map((message, index) => ({ kind: 'message', message, index }))
  }
  const keep = new Array<boolean>(messages.length).fill(false)
  keep[0] = true
  keep[messages.length - 1] = true
  for (let i = 0; i < messages.length; i += 1) {
    if (expandedIds.has(messages[i].id)) {
      keep[i] = true
      if (i > 0) keep[i - 1] = true
      if (i + 1 < messages.length) keep[i + 1] = true
    }
  }
  const items: StreamItem[] = []
  let i = 0
  while (i < messages.length) {
    if (keep[i]) {
      items.push({ kind: 'message', message: messages[i], index: i })
      i += 1
      continue
    }
    const start = i
    while (i < messages.length && !keep[i]) i += 1
    const run = messages.slice(start, i)
    if (run.length >= MIN_FOLDED_RUN) {
      items.push({ kind: 'hidden', messages: run, startIndex: start })
    } else {
      for (let offset = 0; offset < run.length; offset += 1) {
        items.push({ kind: 'message', message: run[offset], index: start + offset })
      }
    }
  }
  return items
}
