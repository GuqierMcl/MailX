import { useEffectEvent, useLayoutEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import type { MailCategory } from '@/generated/accounts'
import { isBrowserShortcut } from '@/lib/browser-defaults'
import * as host from '@/lib/host'
import { dismissAllBodyMenus, registerBodyInputHandler } from './body-height'
import { mailboxAccountId, type Mailbox } from './mailbox'
import { createGesturePreview, listenForMouseGestures, mouseGesture, type MouseGesture } from './mouse-gestures'
import {
  matchForwardedSingleKey,
  matchNavigationKey,
  navigationInputBlocked,
  type SingleKeyShortcutId,
} from './shortcuts'

export const MAX_NAVIGATION_HISTORY = 30

export type NavigationContact = {
  folderGroup?: boolean
  subject?: string | null
  address: string
  senderName: string | null
  name: string | null
  accountId: string | null
}

export type NavigationSnapshot = {
  mailbox: Mailbox
  categoryView: MailCategory | null
  contact: NavigationContact | null
  opened: { id: string; accountId: string; source: string | null; previewOnly?: boolean } | null
  thread: { sessionId: number; anchorId: string; entryId: string } | null
  draftChoice: string | null
  outboxChoice: string | null
  listScrollTop: number
}

export type NavigationDirection = 'back' | 'forward'

export function sameMailbox(a: Mailbox, b: Mailbox): boolean {
  if (a.kind !== b.kind) return false
  switch (a.kind) {
    case 'now':
    case 'contacts':
      return true
    case 'unified':
      return b.kind === 'unified' && a.role === b.role
    case 'folder':
      return b.kind === 'folder' && a.folder.id === b.folder.id
    case 'archived':
      return b.kind === 'archived'
        && (a.accountId ?? null) === (b.accountId ?? null)
        && (a.source ?? 'local') === (b.source ?? 'local')
    case 'unread':
    case 'starred':
    case 'snoozed':
    case 'setAside':
    case 'blocked':
    case 'drafts':
    case 'outbox':
      return (a.accountId ?? null) === (mailboxAccountId(b) ?? null)
    case 'tag':
      return b.kind === 'tag' && a.tagId === b.tagId
  }
}

export function sameContact(a: NavigationContact | null, b: NavigationContact | null): boolean {
  if (a === null && b === null) return true
  if (a === null || b === null) return false
  return (a.subject ?? null) === (b.subject ?? null)
    && Boolean(a.folderGroup) === Boolean(b.folderGroup)
    && a.address.toLowerCase() === b.address.toLowerCase()
    && (a.senderName ?? '').toLowerCase() === (b.senderName ?? '').toLowerCase()
    && (a.accountId ?? null) === (b.accountId ?? null)
}

export function sameContext(a: NavigationSnapshot, b: NavigationSnapshot): boolean {
  return sameMailbox(a.mailbox, b.mailbox)
    && a.categoryView === b.categoryView
    && sameContact(a.contact, b.contact)
}

export function samePlace(a: NavigationSnapshot, b: NavigationSnapshot): boolean {
  if (!sameContext(a, b)) return false
  if (a.mailbox.kind === 'drafts') return a.draftChoice === b.draftChoice
  if (a.mailbox.kind === 'outbox') return a.outboxChoice === b.outboxChoice
  if (a.thread !== null && b.thread !== null && a.thread.sessionId === b.thread.sessionId) {
    return true
  }
  return (a.opened?.id ?? null) === (b.opened?.id ?? null)
}

function dedupeAdjacent(entries: NavigationSnapshot[]): NavigationSnapshot[] {
  const result: NavigationSnapshot[] = []
  for (const entry of entries) {
    const previous = result[result.length - 1]
    if (!previous || !samePlace(previous, entry)) {
      result.push(entry)
    }
  }
  return result
}

function pushBounded(stack: NavigationSnapshot[], entry: NavigationSnapshot) {
  const previous = stack[stack.length - 1]
  if (previous && samePlace(previous, entry)) {
    stack[stack.length - 1] = entry
    return
  }
  stack.push(entry)
  if (stack.length > MAX_NAVIGATION_HISTORY) {
    stack.shift()
  }
}

function referencesAccount(entry: NavigationSnapshot, accountId: string): boolean {
  return mailboxAccountId(entry.mailbox) === accountId
    || entry.opened?.accountId === accountId
    || entry.contact?.accountId === accountId
}

export type NavigationHistoryController = {
  readonly current: NavigationSnapshot | null
  readonly back: readonly NavigationSnapshot[]
  readonly forward: readonly NavigationSnapshot[]
  noteScroll: (scrollTop: number) => void
  pruneEmail: (emailId: string) => void
  pruneAccount: (accountId: string) => void
  pruneWhere: (shouldRemove: (entry: NavigationSnapshot) => boolean) => void
  cancelApplying: (fallbackCurrent: NavigationSnapshot) => void
  reset: () => void
  commit: (next: NavigationSnapshot, options?: { isStartupRedirect?: boolean; groupReturn?: boolean }) => void
  canNavigate: (
    direction: NavigationDirection,
    fallback: { readerActive: boolean; inSubView: boolean },
    canRestore?: (entry: NavigationSnapshot) => boolean,
  ) => boolean
  step: (
    direction: NavigationDirection,
    fallbackSnapshot: NavigationSnapshot,
    fallback: { readerActive: boolean; inSubView: boolean },
    canRestore?: (entry: NavigationSnapshot) => boolean,
  ) =>
    | { kind: 'snapshot'; target: NavigationSnapshot; from: NavigationSnapshot }
    | { kind: 'closeReader'; from: NavigationSnapshot }
    | { kind: 'stepBack'; from: NavigationSnapshot }
    | null
}

export function createNavigationHistoryController(): NavigationHistoryController {
  let current: NavigationSnapshot | null = null
  let back: NavigationSnapshot[] = []
  let forward: NavigationSnapshot[] = []
  const suppressedEmailIds = new Set<string>()
  const suppressedAccountIds = new Set<string>()
  let applying = false

  const trimMatchingTop = () => {
    if (!current) return
    while (back.length > 0 && samePlace(back[back.length - 1], current)) {
      back.pop()
    }
    while (forward.length > 0 && samePlace(forward[forward.length - 1], current)) {
      forward.pop()
    }
  }

  return {
    get current() { return current },
    get back() { return back },
    get forward() { return forward },

    noteScroll(scrollTop: number) {
      if (current && (!current.contact || current.contact.subject)) {
        current = { ...current, listScrollTop: scrollTop }
      }
    },

    pruneEmail(emailId: string) {
      const keep = (entry: NavigationSnapshot) =>
        entry.opened?.id !== emailId && entry.thread?.anchorId !== emailId
      back = dedupeAdjacent(back.filter(keep))
      forward = dedupeAdjacent(forward.filter(keep))
      suppressedEmailIds.add(emailId)
      trimMatchingTop()
    },

    pruneAccount(accountId: string) {
      const keep = (entry: NavigationSnapshot) => !referencesAccount(entry, accountId)
      back = dedupeAdjacent(back.filter(keep))
      forward = dedupeAdjacent(forward.filter(keep))
      suppressedAccountIds.add(accountId)
      trimMatchingTop()
    },

    pruneWhere(shouldRemove: (entry: NavigationSnapshot) => boolean) {
      const keep = (entry: NavigationSnapshot) => !shouldRemove(entry)
      back = dedupeAdjacent(back.filter(keep))
      forward = dedupeAdjacent(forward.filter(keep))
      trimMatchingTop()
    },

    cancelApplying(fallbackCurrent: NavigationSnapshot) {
      applying = false
      current = fallbackCurrent
      trimMatchingTop()
    },

    reset() {
      current = null
      back = []
      forward = []
      suppressedEmailIds.clear()
      suppressedAccountIds.clear()
      applying = false
    },

    commit(next, options) {
      if (applying) {
        applying = false
        const preservedScroll = current && sameContext(current, next)
          ? current.listScrollTop
          : next.listScrollTop
        current = { ...next, listScrollTop: preservedScroll }
        suppressedEmailIds.clear()
        suppressedAccountIds.clear()
        trimMatchingTop()
        return
      }

      if (current === null || options?.isStartupRedirect) {
        current = next
        suppressedEmailIds.clear()
        suppressedAccountIds.clear()
        return
      }

      const previous = current
      if (samePlace(previous, next)) {
        current = {
          ...next,
          listScrollTop: !next.contact || next.contact.subject ? previous.listScrollTop : next.listScrollTop,
        }
        suppressedEmailIds.clear()
        suppressedAccountIds.clear()
        return
      }

      const previousSuppressed = (
        previous.opened !== null && suppressedEmailIds.has(previous.opened.id)
      ) || (
        previous.thread !== null && suppressedEmailIds.has(previous.thread.anchorId)
      ) || (
        [...suppressedAccountIds].some((id) => referencesAccount(previous, id))
      )

      suppressedEmailIds.clear()
      suppressedAccountIds.clear()

      if (previousSuppressed) {
        if (back.length > 0 && samePlace(back[back.length - 1], next)) {
          back.pop()
        }
        if (forward.length > 0 && samePlace(forward[forward.length - 1], next)) {
          forward.pop()
        }
        current = next
        trimMatchingTop()
        return
      }

      // The gesture follows the group header, skipping any messages opened
      // inside the group. Forward should restore the last one in a single step.
      if (options?.groupReturn && !sameContext(previous, next)) {
        while (back.length && sameContext(back[back.length - 1], previous)) back.pop()
        if (back.length && sameContext(back[back.length - 1], next)) back.pop()
        pushBounded(forward, previous)
        current = next
        return
      }

      // If the user returned to the previous place via UI controls or Esc, pop
      // instead of pushing a back-and-forth ping-pong entry.
      if (back.length > 0 && samePlace(back[back.length - 1], next)) {
        back.pop()
        pushBounded(forward, previous)
        current = next
        return
      }

      // If the user explicitly closed the reader (Esc or close button) after
      // browsing several messages in the same list context, collapse trailing
      // opened-message entries of that context so Back does not resurrect them,
      // while Forward restores the just-closed message.
      if (previous.opened !== null && next.opened === null && sameContext(previous, next)) {
        while (
          back.length > 0
          && sameContext(back[back.length - 1], next)
          && back[back.length - 1].opened !== null
        ) {
          back.pop()
        }
        if (back.length > 0 && samePlace(back[back.length - 1], next)) {
          back.pop()
        }
        pushBounded(forward, previous)
        current = next
        return
      }

      pushBounded(back, previous)
      forward = []
      current = next
    },

    canNavigate(direction, fallback, canRestore) {
      const usable = (entry: NavigationSnapshot) =>
        (!current || !samePlace(entry, current)) && (!canRestore || canRestore(entry))
      if (direction === 'forward') return forward.some(usable)
      return back.some(usable) || fallback.readerActive || fallback.inSubView
    },

    step(direction, fallbackSnapshot, fallback, canRestore) {
      applying = false
      const from = current ?? fallbackSnapshot
      if (direction === 'back') {
        while (back.length > 0) {
          const candidate = back.pop()!
          if (!samePlace(candidate, from) && (!canRestore || canRestore(candidate))) {
            pushBounded(forward, from)
            applying = true
            current = candidate
            return { kind: 'snapshot', target: candidate, from }
          }
        }
        if (fallback.readerActive) {
          pushBounded(forward, from)
          applying = true
          current = { ...from, opened: null, thread: null }
          return { kind: 'closeReader', from }
        }
        if (fallback.inSubView) {
          pushBounded(forward, from)
          applying = true
          current = from.contact !== null
            ? { ...from, contact: null }
            : { ...from, categoryView: null }
          return { kind: 'stepBack', from }
        }
        return null
      }

      while (forward.length > 0) {
        const candidate = forward.pop()!
        if (!samePlace(candidate, from) && (!canRestore || canRestore(candidate))) {
          pushBounded(back, from)
          applying = true
          current = candidate
          return { kind: 'snapshot', target: candidate, from }
        }
      }
      return null
    },
  }
}

export function subviewDepth(snapshot: Pick<NavigationSnapshot, 'categoryView' | 'contact'>): number {
  if (snapshot.contact !== null) return 2
  if (snapshot.categoryView !== null) return 1
  return 0
}

type UseWorkbenchNavigationOptions = {
  controller: NavigationHistoryController
  snapshot: Omit<NavigationSnapshot, 'listScrollTop'>
  getScrollTop: () => number
  canRestore?: (entry: NavigationSnapshot) => boolean
  startupApplied: boolean
  blocked: boolean
  escapeBlocked: boolean
  readerActive: boolean
  inSubView: boolean
  escapeGoesBack: boolean
  selecting: boolean
  singleKeys: boolean
  gestures: boolean
  gestureBrowse: boolean
  listHidden: boolean
  onApplySnapshot: (target: NavigationSnapshot, from: NavigationSnapshot, direction: NavigationDirection) => boolean | void
  onCloseReader: () => void
  onStepBack: () => void
  onExitSelection: () => void
  onRunShortcut: (id: SingleKeyShortcutId) => boolean
  onPrint?: () => void
}

export function useWorkbenchNavigation({
  controller,
  snapshot,
  getScrollTop,
  canRestore,
  startupApplied,
  blocked,
  escapeBlocked,
  readerActive,
  inSubView,
  escapeGoesBack,
  selecting,
  singleKeys,
  gestures,
  gestureBrowse,
  listHidden,
  onApplySnapshot,
  onCloseReader,
  onStepBack,
  onExitSelection,
  onRunShortcut,
  onPrint,
}: UseWorkbenchNavigationOptions) {
  const { t } = useTranslation('mail')
  const prevStartupApplied = useRef(startupApplied)
  const returningFromGroup = useRef(false)
  const lastConsumedNavButton = useRef<{ button: number; time: number } | null>(null)

  useLayoutEffect(() => {
    const justAppliedStartup = !prevStartupApplied.current && startupApplied
    prevStartupApplied.current = startupApplied
    const isStartupRedirect = justAppliedStartup
      && controller.back.length === 0
      && controller.current !== null
      && controller.current.mailbox.kind === 'unified'
      && controller.current.mailbox.role === 'inbox'
      && controller.current.opened === null
      && controller.current.contact === null
      && controller.current.categoryView === null
    controller.commit({ ...snapshot, listScrollTop: getScrollTop() }, { isStartupRedirect, groupReturn: returningFromGroup.current })
    returningFromGroup.current = false
  })

  const canNavigate = useEffectEvent((direction: NavigationDirection): boolean =>
    controller.canNavigate(direction, { readerActive, inSubView }, canRestore),
  )

  const navigate = useEffectEvent((direction: NavigationDirection): boolean => {
    const outcome = controller.step(
      direction,
      { ...snapshot, listScrollTop: getScrollTop() },
      { readerActive, inSubView },
      canRestore,
    )
    if (!outcome) return false
    if (outcome.kind === 'snapshot') {
      const applied = onApplySnapshot(outcome.target, outcome.from, direction)
      if (applied === false) {
        controller.cancelApplying(outcome.from)
        return false
      }
    } else if (outcome.kind === 'closeReader') {
      onCloseReader()
    } else {
      onStepBack()
    }
    return true
  })

  const previewLabel = useEffectEvent((direction: MouseGesture) => {
    if (direction === 'back') return (listHidden && readerActive) || inSubView ? '←  ' + t('gestureBack') : null
    if (direction === 'forward') return canNavigate('forward') ? '→  ' + t('shortcutForward') : null
    if (!gestureBrowse) return null
    return direction === 'previous' ? '↑  ' + t('shortcutPrevious') : '↓  ' + t('shortcutNext')
  })

  const onGesture = useEffectEvent((dx: number, dy: number) => {
    if (!gestures || blocked || document.visibilityState === 'hidden') return false
    const direction = mouseGesture(dx, dy)
    if (!direction) return false
    if (direction === 'back') {
      if (listHidden && readerActive) onCloseReader()
      else if (inSubView) {
        returningFromGroup.current = true
        onStepBack()
      } else return false
      return true
    }
    if (direction === 'forward') return canNavigate('forward') && navigate('forward')
    return gestureBrowse && onRunShortcut(direction)
  })

  const onMouseDown = useEffectEvent((event: MouseEvent) => {
    if (event.button !== 3 && event.button !== 4) return
    lastConsumedNavButton.current = null
    if (blocked || navigationInputBlocked(event)) return
    const direction: NavigationDirection = event.button === 3 ? 'back' : 'forward'
    if (canNavigate(direction)) event.preventDefault()
  })

  const onAuxClick = useEffectEvent((event: MouseEvent) => {
    if (event.button !== 3 && event.button !== 4) return
    if (blocked || navigationInputBlocked(event)) return
    const consumed = lastConsumedNavButton.current
    if (consumed && consumed.button === event.button && Date.now() - consumed.time < 500) {
      lastConsumedNavButton.current = null
      event.preventDefault()
      return
    }
    const direction: NavigationDirection = event.button === 3 ? 'back' : 'forward'
    if (canNavigate(direction)) event.preventDefault()
  })

  const onMouseUp = useEffectEvent((event: MouseEvent) => {
    if (event.button !== 3 && event.button !== 4) return
    if (blocked || navigationInputBlocked(event)) return
    const direction: NavigationDirection = event.button === 3 ? 'back' : 'forward'
    if (!canNavigate(direction)) return
    event.preventDefault()
    if (navigate(direction)) {
      lastConsumedNavButton.current = { button: event.button, time: Date.now() }
    }
  })

  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.repeat) return
    const direction = matchNavigationKey(event, host.isMac)
    if (!direction) return
    // `installBrowserDefaultGuards` prevents native WebView history shortcuts in
    // capture phase without stopping propagation so the app can still bind them.
    if (blocked || navigationInputBlocked(event, { ignoreDefaultPrevented: isBrowserShortcut(event) })) return
    if (!canNavigate(direction)) return
    event.preventDefault()
    navigate(direction)
  })

  const onBodyNavigate = useEffectEvent((direction: NavigationDirection) => {
    if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return
    if (blocked || navigationInputBlocked()) {
      dismissAllBodyMenus()
      return
    }
    dismissAllBodyMenus()
    if (canNavigate(direction)) navigate(direction)
  })

  const onBodyKey = useEffectEvent((payload: {
    key: string
    shiftKey: boolean
    altKey: boolean
    metaKey: boolean
    ctrlKey: boolean
  }) => {
    if (typeof document !== 'undefined' && document.visibilityState === 'hidden') return
    if (
      (payload.key === 'p' || payload.key === 'P')
      && !payload.shiftKey
      && !payload.altKey
      && payload.metaKey !== payload.ctrlKey
    ) {
      if (!escapeBlocked && !navigationInputBlocked() && onPrint) {
        dismissAllBodyMenus()
        onPrint()
      }
      return
    }
    const direction = matchNavigationKey(payload, host.isMac)
    if (direction) {
      if (blocked || navigationInputBlocked()) {
        dismissAllBodyMenus()
        return
      }
      dismissAllBodyMenus()
      if (canNavigate(direction)) navigate(direction)
      return
    }
    if (payload.key === 'Escape' && !payload.shiftKey && !payload.altKey && !payload.metaKey && !payload.ctrlKey) {
      if (escapeBlocked || navigationInputBlocked()) {
        dismissAllBodyMenus()
        return
      }
      dismissAllBodyMenus()
      if (selecting) {
        onExitSelection()
        return
      }
      if (readerActive) {
        onCloseReader()
        return
      }
      if (escapeGoesBack) {
        onStepBack()
      }
      return
    }
    if (singleKeys && !escapeBlocked && !navigationInputBlocked()) {
      const id = matchForwardedSingleKey(payload)
      if (id) onRunShortcut(id)
    }
  })

  useLayoutEffect(() => {
    if (!gestures || blocked) return
    const preview = createGesturePreview((direction) => previewLabel(direction))
    return listenForMouseGestures((dx, dy) => onGesture(dx, dy), preview)
  }, [gestures, blocked])

  useLayoutEffect(() => {
    const handleMouseDown = (event: MouseEvent) => onMouseDown(event)
    const handleAuxClick = (event: MouseEvent) => onAuxClick(event)
    const handleMouseUp = (event: MouseEvent) => onMouseUp(event)
    const handleKeyDown = (event: KeyboardEvent) => onKeyDown(event)
    window.addEventListener('mousedown', handleMouseDown)
    window.addEventListener('auxclick', handleAuxClick)
    window.addEventListener('mouseup', handleMouseUp)
    window.addEventListener('keydown', handleKeyDown)
    const stopBodyInput = registerBodyInputHandler({
      onNavigate: (direction) => onBodyNavigate(direction),
      onKey: (payload) => onBodyKey(payload),
    })
    return () => {
      window.removeEventListener('mousedown', handleMouseDown)
      window.removeEventListener('auxclick', handleAuxClick)
      window.removeEventListener('mouseup', handleMouseUp)
      window.removeEventListener('keydown', handleKeyDown)
      stopBodyInput()
    }
  }, [])
}
