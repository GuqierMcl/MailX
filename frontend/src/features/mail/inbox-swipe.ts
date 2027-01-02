import { useEffectEvent, useLayoutEffect, type RefObject } from 'react'
import type { IconSvgElement } from '@hugeicons/react'
import {
  AiMagicIcon,
  Archive03Icon,
  Bookmark02Icon,
  Clock01Icon,
  Delete02Icon,
  InboxIcon,
  LanguagesIcon,
  Mail01Icon,
  MailOpen01Icon,
  StarIcon,
  Unarchive03Icon,
} from '@hugeicons/core-free-icons'
import type { EmailSummary, MailSettings, SwipeAction } from '@/generated/accounts'
import type { EmailMenuAction, EmailMenuCallbacks } from './email-menu-actions'

export type SwipeReaderAction = Extract<SwipeAction, 'summary' | 'aiTranslate'>
export type InboxSwipe = Pick<MailSettings, 'swipeLeft' | 'swipeRight'> & {
  onReaderAction: (email: EmailSummary, action: SwipeReaderAction) => void
}

type ActionLabel = EmailMenuAction['label'] | `settings:swipeOption.${SwipeReaderAction}` | 'mail:snooze' | 'mail:unsnooze' | 'mail:setAside' | 'mail:unsetAside'
export type SwipeVisual = { readonly label: ActionLabel; readonly icon: IconSvgElement; readonly destructive?: boolean }
type Action = SwipeVisual & { run: () => void }
type Side = 'left' | 'right'
export type SwipeActions = Partial<Record<Side, SwipeVisual>>
type TrackpadPhase = { phase: 'begin' | 'hold' | 'resume' | 'end' | 'cancel'; dx?: number }

export type SwipeCallbacks = Omit<EmailMenuCallbacks, 'onSnooze'> & {
  onSnooze?: (email: EmailSummary) => void
}

export type SwipeVisualCapabilities = {
  hasFlag: boolean
  hasArchive: boolean
  canArchive: boolean
  isArchived?: boolean
  hasSnooze: boolean
  hasUnsnooze: boolean
  canSnooze: boolean
  hasSetAside: boolean
  hasUnsetAside: boolean
  canSetAside: boolean
  hasDelete: boolean
}

const SWIPE_VISUALS = {
  summary: Object.freeze<SwipeVisual>({ label: 'settings:swipeOption.summary', icon: AiMagicIcon }),
  aiTranslate: Object.freeze<SwipeVisual>({ label: 'settings:swipeOption.aiTranslate', icon: LanguagesIcon }),
  snooze: Object.freeze<SwipeVisual>({ label: 'mail:snooze', icon: Clock01Icon }),
  unsnooze: Object.freeze<SwipeVisual>({ label: 'mail:unsnooze', icon: Clock01Icon }),
  setAside: Object.freeze<SwipeVisual>({ label: 'mail:setAside', icon: Bookmark02Icon }),
  unsetAside: Object.freeze<SwipeVisual>({ label: 'mail:unsetAside', icon: InboxIcon }),
  read: Object.freeze<SwipeVisual>({ label: 'mail:markRead', icon: MailOpen01Icon }),
  unread: Object.freeze<SwipeVisual>({ label: 'mail:markUnread', icon: Mail01Icon }),
  star: Object.freeze<SwipeVisual>({ label: 'mail:star', icon: StarIcon }),
  unstar: Object.freeze<SwipeVisual>({ label: 'mail:unstar', icon: StarIcon }),
  archive: Object.freeze<SwipeVisual>({ label: 'mail:archive', icon: Archive03Icon }),
  unarchive: Object.freeze<SwipeVisual>({ label: 'mail:unarchive', icon: Unarchive03Icon }),
  delete: Object.freeze<SwipeVisual>({ label: 'mail:delete', icon: Delete02Icon, destructive: true }),
} as const

type SwipeDescriptorKey = keyof typeof SWIPE_VISUALS

function hasServerMemberOf(email: EmailSummary): boolean {
  return email.threadGroup && email.threadGroup.members.length > 0
    ? email.threadGroup.members.some((member) => !member.localOnly)
    : !email.localOnly
}

function isRowSetAside(email: EmailSummary): boolean {
  return email.threadGroup && email.threadGroup.members.length > 0
    ? email.threadGroup.members.some((member) => Boolean(member.setAside))
    : Boolean(email.setAside)
}

/**
 * Shared O(1) gate matching `emailMenuActions` for `read`/`star`/`archive`/`delete`
 * as well as swipe-specific `summary`/`aiTranslate`/`snooze`/`setAside`.
 * Both visual rendering and gesture commit use this exact predicate so
 * `action.label === row.dataset.swipeLabel` always stays in lockstep.
 */
function resolveSwipeKey(
  email: EmailSummary,
  choice: SwipeAction,
  caps: SwipeVisualCapabilities,
): SwipeDescriptorKey | undefined {
  if (email.senderGroup || email.categoryGroup || email.localOnly || choice === 'none') return undefined
  if (choice === 'summary' || choice === 'aiTranslate') return choice
  if (choice === 'snooze') {
    if (!caps.canSnooze) return undefined
    if (email.snoozedUntil && caps.hasUnsnooze) return 'unsnooze'
    if (caps.hasSnooze) return 'snooze'
    return undefined
  }
  if (choice === 'setAside') {
    if (!caps.canSetAside) return undefined
    if (isRowSetAside(email) && caps.hasUnsetAside) return 'unsetAside'
    if (caps.hasSetAside) return 'setAside'
    return undefined
  }
  const hasServerMember = hasServerMemberOf(email)
  if (!hasServerMember) return undefined
  if (choice === 'read') {
    if (!caps.hasFlag) return undefined
    return email.isRead ? 'unread' : 'read'
  }
  if (choice === 'star') {
    if (!caps.hasFlag) return undefined
    return email.isStarred ? 'unstar' : 'star'
  }
  if (choice === 'archive') {
    if (!caps.hasArchive || !caps.canArchive) return undefined
    return (caps.isArchived ?? email.archived) ? 'unarchive' : 'archive'
  }
  if (choice === 'delete') {
    if (!caps.hasDelete) return undefined
    return 'delete'
  }
  return undefined
}

export function resolveSwipeVisual(
  email: EmailSummary,
  choice: SwipeAction,
  caps: SwipeVisualCapabilities,
): SwipeVisual | undefined {
  const key = resolveSwipeKey(email, choice, caps)
  return key ? SWIPE_VISUALS[key] : undefined
}

export function resolveSwipeAction(email: EmailSummary, choice: SwipeAction, callbacks: SwipeCallbacks, onReaderAction: InboxSwipe['onReaderAction']): Action | undefined {
  const canArchive = callbacks.canArchive?.(email) ?? false
  const canSnooze = callbacks.canSnooze?.(email) ?? false
  const canSetAside = callbacks.canSetAside?.(email) ?? false
  const key = resolveSwipeKey(email, choice, {
    hasFlag: Boolean(callbacks.onFlag),
    hasArchive: Boolean(callbacks.onArchive),
    canArchive,
    isArchived: callbacks.isArchived ? callbacks.isArchived(email) : email.archived,
    hasSnooze: Boolean(callbacks.onSnooze),
    hasUnsnooze: Boolean(callbacks.onUnsnooze),
    canSnooze,
    hasSetAside: Boolean(callbacks.onSetAside),
    hasUnsetAside: Boolean(callbacks.onUnsetAside),
    canSetAside,
    hasDelete: Boolean(callbacks.onDelete),
  })
  if (!key) return undefined
  const visual = SWIPE_VISUALS[key]
  switch (key) {
    case 'summary':
      return { ...visual, run: () => onReaderAction(email, 'summary') }
    case 'aiTranslate':
      return { ...visual, run: () => onReaderAction(email, 'aiTranslate') }
    case 'snooze':
      return { ...visual, run: () => callbacks.onSnooze?.(email) }
    case 'unsnooze':
      return { ...visual, run: () => callbacks.onUnsnooze?.(email) }
    case 'setAside':
      return { ...visual, run: () => callbacks.onSetAside?.(email) }
    case 'unsetAside':
      return { ...visual, run: () => callbacks.onUnsetAside?.(email) }
    case 'read':
      return { ...visual, run: () => callbacks.onFlag?.(email, 'read', true) }
    case 'unread':
      return { ...visual, run: () => callbacks.onFlag?.(email, 'read', false) }
    case 'star':
      return { ...visual, run: () => callbacks.onFlag?.(email, 'starred', true) }
    case 'unstar':
      return { ...visual, run: () => callbacks.onFlag?.(email, 'starred', false) }
    case 'archive':
      return { ...visual, run: () => callbacks.onArchive?.(email, true) }
    case 'unarchive':
      return { ...visual, run: () => callbacks.onArchive?.(email, false) }
    case 'delete':
      return { ...visual, run: () => callbacks.onDelete?.(email) }
  }
}

const COMMIT_DISTANCE = 88
// Keep the preview armed until the row is clearly pulled back, so a finger
// resting near the commit distance does not flicker.
const DISARM_DISTANCE = 64
// A quiet wheel stream can reveal a button; only a click or native lift commits.
const WHEEL_QUIET_MS = 150
// A vertical scroll often carries a little sideways drift. Wait for one axis
// to clearly dominate before a row may move.
const AXIS_INTENT = 10
const AXIS_RATIO = 2
const AXIS_ESCAPE = 24
// Trackpad deltas are already accelerated by the system, so the first stretch
// follows the finger and the rest is damped. A short flick is not a full swipe.
const FOLLOW_START = 8
const FOLLOW_DISTANCE = 24
const INPUT_GAIN = 0.7

function swipeTravel(distance: number) {
  if (distance <= FOLLOW_START) return 0
  if (distance <= FOLLOW_DISTANCE) return distance - FOLLOW_START
  return FOLLOW_DISTANCE - FOLLOW_START + (distance - FOLLOW_DISTANCE) * INPUT_GAIN
}

// Somewhat longer than the 140ms release transition in index.css, whose end
// normally finishes the settle first.
const SETTLE_FALLBACK_MS = 250

/** Rows sliding home after a release, each with what stops its cleanup. */
const settling = new WeakMap<HTMLElement, () => void>()

function stopSettling(row: HTMLElement) {
  settling.get(row)?.()
}

/**
 * A released row slides home over its action hint, so it keeps its side until
 * the surface is back. Then the side and label go too: the row drops its
 * transform, and with it the GPU layer and the hidden dividers beside it.
 * Kept outside the hook, so a row swiped again can stop its cleanup even after
 * the hook was set up anew (an open context menu pauses swiping).
 */
function settle(row: HTMLElement) {
  stopSettling(row)
  if (!row.hasAttribute('data-swipe-side')) return
  const surface = row.querySelector<HTMLElement>('.mail-row-surface')
  const listening = new AbortController()
  let fallback = 0
  const stop = () => {
    listening.abort()
    window.clearTimeout(fallback)
    settling.delete(row)
  }
  const done = () => {
    stop()
    row.removeAttribute('data-swipe-side')
    row.removeAttribute('data-swipe-label')
  }
  surface?.addEventListener('transitionend', (event) => {
    if (event.target === surface && event.propertyName === 'transform') done()
  }, { signal: listening.signal })
  // Reduced motion, a row that never moved and a row the list has dropped send
  // no transitionend.
  fallback = window.setTimeout(done, SETTLE_FALLBACK_MS)
  settling.set(row, stop)
}

export function useInboxSwipe(viewportRef: RefObject<HTMLElement | null>, enabled: boolean,
  resolve: (id: string, side: Side) => Action | undefined) {
  const lookup = useEffectEvent(resolve)
  useLayoutEffect(() => {
    const viewport = viewportRef.current
    if (!enabled || !viewport) return
    let touching = false
    let held = false
    let draining = false
    let confirmButton: HTMLButtonElement | null = null
    let timer = 0
    let row: HTMLElement | null = null
    let axis: 'horizontal' | 'vertical' | null = null
    let dx = 0
    let dy = 0
    let armed = false

    function reset() {
      window.clearTimeout(timer)
      timer = 0
      touching = false
      held = false
      draining = false
      armed = false
      confirmButton?.setAttribute('inert', '')
      confirmButton = null
      if (row) {
        // The release transition is enabled only after tracking has stopped.
        row.removeAttribute('data-swiping')
        row.removeAttribute('data-swipe-armed')
        row.style.removeProperty('--swipe-offset')
        settle(row)
      }
      row = null
      axis = null
      dx = dy = 0
    }
    function finish(finalX: number) {
      const side = finalX > 0 ? 'left' : 'right'
      const id = row?.dataset.swipeId
      const action = id && row?.isConnected && row.hasAttribute('data-swipe-armed')
        && swipeTravel(Math.abs(finalX)) >= DISARM_DISTANCE && row.dataset.swipeSide === side
        ? lookup(id, side) : undefined
      const run = action && action.label === row?.dataset.swipeLabel ? action.run : undefined
      reset()
      run?.()
    }
    function ignoreMomentum() {
      draining = true
      window.clearTimeout(timer)
      timer = window.setTimeout(() => { draining = false }, WHEEL_QUIET_MS)
    }
    function phase(event: Event) {
      const detail = (event as CustomEvent<TrackpadPhase>).detail
      if (detail.phase === 'hold' || detail.phase === 'resume') {
        if (touching) held = detail.phase === 'hold'
        return
      }
      if (detail.phase === 'end' && touching) finish(detail.dx ?? dx)
      else reset()
      touching = detail.phase === 'begin'
      if (!touching) ignoreMomentum()
    }
    function revealOrClose() {
      if (!row?.isConnected || !row.hasAttribute('data-swipe-armed')) return reset()
      const side = row.dataset.swipeSide
      confirmButton = row.querySelector<HTMLButtonElement>(`[data-swipe-hint="${side}"]`)
      if (!confirmButton) return reset()
      row.removeAttribute('data-swiping')
      row.style.setProperty('--swipe-offset', `${side === 'left' ? -COMMIT_DISTANCE : COMMIT_DISTANCE}px`)
      confirmButton.removeAttribute('inert')
    }
    function confirm(event: MouseEvent) {
      if (confirmButton && event.target instanceof Node && confirmButton.contains(event.target)) {
        event.stopPropagation()
        finish(dx)
      }
    }
    function dismiss(event: Event) {
      if (confirmButton && event.target instanceof Node && confirmButton.contains(event.target)
          && (!(event instanceof KeyboardEvent) || event.key === 'Enter' || event.key === ' ')) return
      if (confirmButton && event instanceof KeyboardEvent && event.key === 'Tab') return
      reset()
    }
    function wheel(event: WheelEvent) {
      if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.defaultPrevented) {
        reset()
        return
      }
      if (draining) { ignoreMomentum(); return }
      if (held) return
      if (confirmButton) reset()
      if (!touching) {
        window.clearTimeout(timer)
        timer = window.setTimeout(revealOrClose, WHEEL_QUIET_MS)
      }
      if (axis === 'vertical') return
      if (!row) {
        row = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-swipe-id]') : null
        if (!row) { axis = 'vertical'; return }
      }
      const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? row.clientWidth : 1
      dx += event.deltaX * scale
      dy += Math.abs(event.deltaY) * scale
      if (!axis) {
        const horizontal = Math.abs(dx)
        if (horizontal >= AXIS_INTENT && horizontal >= dy * AXIS_RATIO) axis = 'horizontal'
        else if (dy >= AXIS_INTENT && dy >= horizontal * AXIS_RATIO) axis = 'vertical'
        else if (Math.max(horizontal, dy) >= AXIS_ESCAPE) axis = horizontal > dy ? 'horizontal' : 'vertical'
        else return
      }
      if (axis !== 'horizontal') return
      // A gesture that turns into a scroll before it arms is not a swipe.
      if (!armed && dy >= AXIS_ESCAPE && dy > Math.abs(dx) * AXIS_RATIO) {
        axis = 'vertical'
        row.removeAttribute('data-swiping')
        row.removeAttribute('data-swipe-armed')
        row.style.removeProperty('--swipe-offset')
        settle(row)
        return
      }
      const side = dx > 0 ? 'left' : 'right'
      // The label belongs to the action actually rendered for this direction.
      const label = side === 'left' ? row.dataset.swipeLeft : row.dataset.swipeRight
      if (!label) {
        armed = false
        row.style.removeProperty('--swipe-offset')
        row.removeAttribute('data-swipe-label')
        row.removeAttribute('data-swipe-armed')
        row.removeAttribute('data-swipe-side')
        return
      }
      if (event.cancelable) event.preventDefault()
      const travel = swipeTravel(Math.abs(dx))
      if (travel >= COMMIT_DISTANCE) armed = true
      else if (travel < DISARM_DISTANCE) armed = false
      // A little resistance past the commit distance keeps the row from
      // sliding far beyond the action it already shows.
      const offset = travel <= COMMIT_DISTANCE ? travel
        : COMMIT_DISTANCE + 52 * (1 - Math.exp(-(travel - COMMIT_DISTANCE) / 52))
      // A row swiped again before it is home keeps the side it was about to drop.
      stopSettling(row)
      row.dataset.swiping = ''
      row.dataset.swipeSide = side
      row.dataset.swipeLabel = label
      row.toggleAttribute('data-swipe-armed', armed)
      row.style.setProperty('--swipe-offset', `${dx > 0 ? -offset : offset}px`)
    }
    window.addEventListener('mailx:trackpad-phase', phase)
    viewport.addEventListener('click', confirm)
    viewport.addEventListener('wheel', wheel, { passive: false })
    window.addEventListener('pointerdown', dismiss, true)
    window.addEventListener('blur', reset)
    window.addEventListener('keydown', dismiss)
    return () => {
      window.removeEventListener('mailx:trackpad-phase', phase)
      viewport.removeEventListener('click', confirm)
      viewport.removeEventListener('wheel', wheel)
      window.removeEventListener('pointerdown', dismiss, true)
      window.removeEventListener('blur', reset)
      window.removeEventListener('keydown', dismiss)
      reset()
    }
  }, [enabled, viewportRef])
}
