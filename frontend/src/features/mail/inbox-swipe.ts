import { useEffect, useEffectEvent, type RefObject } from 'react'
import type { IconSvgElement } from '@hugeicons/react'
import { AiMagicIcon, LanguagesIcon } from '@hugeicons/core-free-icons'
import type { EmailSummary, MailSettings, SwipeAction } from '@/generated/accounts'
import { emailMenuActions, type EmailMenuAction, type EmailMenuCallbacks } from './email-menu-actions'

export type SwipeReaderAction = Extract<SwipeAction, 'summary' | 'aiTranslate'>
export type InboxSwipe = Pick<MailSettings, 'swipeLeft' | 'swipeRight'> & {
  onReaderAction: (email: EmailSummary, action: SwipeReaderAction) => void
}

type ActionLabel = EmailMenuAction['label'] | `settings:swipeOption.${SwipeReaderAction}`
type Action = { label: ActionLabel; icon: IconSvgElement; destructive?: boolean; run: () => void }
type Side = 'left' | 'right'
export type SwipeActions = Partial<Record<Side, Action>>
type TrackpadPhase = { phase: 'begin' | 'hold' | 'resume' | 'end' | 'cancel'; dx?: number }

export function resolveSwipeAction(email: EmailSummary, choice: SwipeAction, callbacks: EmailMenuCallbacks, onReaderAction: InboxSwipe['onReaderAction']): Action | undefined {
  if (email.senderGroup || email.localOnly || choice === 'none') return
  if (choice === 'summary' || choice === 'aiTranslate') {
    return {
      label: choice === 'summary' ? 'settings:swipeOption.summary' : 'settings:swipeOption.aiTranslate',
      icon: choice === 'summary' ? AiMagicIcon : LanguagesIcon,
      run: () => onReaderAction(email, choice),
    }
  }
  const kind = {
    read: email.isRead ? 'unread' : 'read',
    archive: email.archived ? 'unarchive' : 'archive',
    star: email.isStarred ? 'unstar' : 'star',
    delete: 'delete',
  }[choice]
  return emailMenuActions(email, callbacks).flat().find((action) => action.kind === kind)
}

const COMMIT_DISTANCE = 88
// Only hosts that expose wheel deltas alone need an idle fallback.
const WHEEL_END_DELAY = 150

export function useInboxSwipe(viewportRef: RefObject<HTMLElement | null>, enabled: boolean,
  resolve: (id: string, side: Side) => Action | undefined) {
  const lookup = useEffectEvent(resolve)
  useEffect(() => {
    const viewport = viewportRef.current
    if (!enabled || !viewport) return
    const nativePhases = '__MAILX_TRACKPAD_PHASES__' in window
    let touching = false
    let held = false
    let timer = 0
    let row: HTMLElement | null = null
    let axis: 'horizontal' | 'vertical' | null = null
    let dx = 0
    let dy = 0

    function reset() {
      window.clearTimeout(timer)
      timer = 0
      touching = false
      held = false
      if (row) {
        // The release transition is enabled only after tracking has stopped.
        row.removeAttribute('data-swiping')
        row.removeAttribute('data-swipe-armed')
        row.style.removeProperty('--swipe-offset')
      }
      row = null
      axis = null
      dx = dy = 0
    }
    function finish(finalX: number) {
      const side = finalX > 0 ? 'left' : 'right'
      const id = row?.dataset.swipeId
      const action = id && row?.isConnected && axis === 'horizontal' && Math.abs(finalX) >= COMMIT_DISTANCE
        && row.dataset.swipeSide === side ? lookup(id, side) : undefined
      const run = action && action.label === row?.dataset.swipeLabel ? action.run : undefined
      reset()
      run?.()
    }
    function phase(event: Event) {
      const detail = (event as CustomEvent<TrackpadPhase>).detail
      if (detail.phase === 'hold' || detail.phase === 'resume') {
        if (touching) held = detail.phase === 'hold'
        return
      }
      if (detail.phase === 'end' && touching) finish(detail.dx ?? dx)
      else {
        reset()
        touching = detail.phase === 'begin'
      }
    }
    function wheel(event: WheelEvent) {
      if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey || event.defaultPrevented) {
        reset()
        return
      }
      if (nativePhases && (!touching || held)) return // Includes all post-lift momentum.
      if (!nativePhases) {
        window.clearTimeout(timer)
        timer = window.setTimeout(() => finish(dx), WHEEL_END_DELAY)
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
        if (!dx && !dy) return
        if (Math.abs(dx) <= dy * 1.5 && Math.max(Math.abs(dx), dy) < 4) return
        axis = Math.abs(dx) > dy * 1.5 ? 'horizontal' : 'vertical'
      }
      if (axis !== 'horizontal') return
      const side = dx > 0 ? 'left' : 'right'
      // The label belongs to the action actually rendered for this direction.
      const label = side === 'left' ? row.dataset.swipeLeft : row.dataset.swipeRight
      if (!label) {
        row.style.removeProperty('--swipe-offset')
        row.removeAttribute('data-swipe-label')
        row.removeAttribute('data-swipe-armed')
        row.removeAttribute('data-swipe-side')
        return
      }
      if (event.cancelable) event.preventDefault()
      const distance = Math.abs(dx)
      // One-to-one until armed, then a little resistance at the edge.
      const travel = distance <= COMMIT_DISTANCE ? distance
        : COMMIT_DISTANCE + 52 * (1 - Math.exp(-(distance - COMMIT_DISTANCE) / 52))
      row.dataset.swiping = ''
      row.dataset.swipeSide = side
      row.dataset.swipeLabel = label
      row.toggleAttribute('data-swipe-armed', distance >= COMMIT_DISTANCE)
      row.style.setProperty('--swipe-offset', `${dx > 0 ? -travel : travel}px`)
    }
    if (nativePhases) window.addEventListener('mailx:trackpad-phase', phase)
    viewport.addEventListener('wheel', wheel, { passive: false })
    window.addEventListener('pointerdown', reset, true)
    window.addEventListener('blur', reset)
    window.addEventListener('keydown', reset)
    return () => {
      window.removeEventListener('mailx:trackpad-phase', phase)
      viewport.removeEventListener('wheel', wheel)
      window.removeEventListener('pointerdown', reset, true)
      window.removeEventListener('blur', reset)
      window.removeEventListener('keydown', reset)
      reset()
    }
  }, [enabled, viewportRef])
}
