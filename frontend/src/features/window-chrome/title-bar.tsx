import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { HugeiconsIcon } from '@hugeicons/react'
import { MoreHorizontalIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'
import { AppMenu } from '@/features/app-menu/app-menu'
import {
  TitleBarSlotsContext,
  type TitleBarOverflowItem,
  type TitleBarOverflowSeverity,
  type TitleBarSide,
  type TitleBarSlotElements,
} from './title-bar-slots'
import { useTranslucentCanvas, useWindowChrome } from './use-window-chrome'
import type { WindowAction, WindowButton, WindowHost, WindowPlatform } from './window-host'

/** Elements that keep their own pointer behaviour instead of moving the window. */
const NO_DRAG_SELECTOR = [
  'button',
  'a[href]',
  'input',
  'textarea',
  'select',
  '[role="button"]',
  '[role="link"]',
  '[role="menuitem"]',
  '[role="tab"]',
  '[contenteditable]:not([contenteditable="false"])',
  '[data-window-no-drag]',
].join(', ')

const MIN_CENTER_SEARCH = 280
const MIN_SYMMETRIC_SEARCH = 200
const BUTTON_SLOT_WIDTH = 32
const GUTTER_PAD = 8

const SEVERITY_RANK: Record<TitleBarOverflowSeverity, number> = {
  error: 4,
  warning: 3,
  info: 2,
  success: 1,
}
const EMPTY_OVERFLOW_ITEMS: readonly TitleBarOverflowItem[] = []

function isDragSurface(event: MouseEvent<HTMLElement>) {
  if (!(event.target instanceof Element)) return false
  const interactive = event.target.closest(NO_DRAG_SELECTOR)
  return interactive === null || !event.currentTarget.contains(interactive)
}

function sameOverflowList(a: readonly TitleBarOverflowItem[], b: readonly TitleBarOverflowItem[]) {
  if (a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    const left = a[i]
    const right = b[i]
    if (
      left.id !== right.id ||
      left.order !== right.order ||
      left.priority !== right.priority ||
      left.label !== right.label ||
      left.dot !== right.dot ||
      left.dotSeverity !== right.dotSeverity
    ) {
      return false
    }
  }
  return true
}

function sameIdSet(a: ReadonlySet<string>, b: ReadonlySet<string>) {
  if (a.size !== b.size) return false
  for (const id of a) {
    if (!b.has(id)) return false
  }
  return true
}

/** Lets pages place actions into the title bar with `TitleBarActions`, keeping their React context. */
export function TitleBarSlotsProvider({ children }: { children: ReactNode }) {
  const [slots, setSlots] = useState<TitleBarSlotElements>({ leading: null, center: null, trailing: null })
  const overflowMap = useRef<Map<string, TitleBarOverflowItem>>(new Map())
  const [overflowItems, setOverflowItems] = useState<readonly TitleBarOverflowItem[]>([])
  const [collapsedIds, setCollapsedIdsState] = useState<ReadonlySet<string>>(() => new Set())

  const register = useCallback((side: TitleBarSide, element: HTMLElement | null) => {
    setSlots((current) => (current[side] === element ? current : { ...current, [side]: element }))
  }, [])

  const registerOverflow = useCallback((item: TitleBarOverflowItem) => {
    overflowMap.current.set(item.id, item)
    const next = Array.from(overflowMap.current.values()).sort((a, b) => a.order - b.order || a.priority - b.priority)
    setOverflowItems((current) => (sameOverflowList(current, next) ? current : next))
    return () => {
      if (!overflowMap.current.has(item.id)) return
      overflowMap.current.delete(item.id)
      const remaining = Array.from(overflowMap.current.values()).sort((a, b) => a.order - b.order || a.priority - b.priority)
      setOverflowItems((current) => (sameOverflowList(current, remaining) ? current : remaining))
    }
  }, [])

  const setCollapsedIds = useCallback((ids: ReadonlySet<string>) => {
    setCollapsedIdsState((current) => (sameIdSet(current, ids) ? current : new Set(ids)))
  }, [])

  const getLatestOverflowItem = useCallback((id: string) => overflowMap.current.get(id), [])

  const value = useMemo(
    () => ({
      slots,
      register,
      overflowItems,
      collapsedIds,
      registerOverflow,
      setCollapsedIds,
      getLatestOverflowItem,
    }),
    [slots, register, overflowItems, collapsedIds, registerOverflow, setCollapsedIds, getLatestOverflowItem],
  )
  return <TitleBarSlotsContext.Provider value={value}>{children}</TitleBarSlotsContext.Provider>
}

/**
 * Renders actions into the title bar: `leading` sits right after the macOS
 * traffic lights (or the left edge), `center` sits at the window midpoint,
 * and `trailing` just before the window controls.
 */
type PresencePhase = 'hidden' | 'entering' | 'entered' | 'exiting'

const SLOT_EXIT_MS = 160
const SLOT_ENTER_SETTLE_MS = 190

function prefersReducedMotion(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof window.matchMedia === 'function' &&
    window.matchMedia('(prefers-reduced-motion: reduce)').matches
  )
}

function AnimatedTitleBarSlot({
  order,
  visible,
  overflowId,
  children,
}: {
  order?: number
  visible: boolean
  overflowId?: string
  children: ReactNode
}) {
  const [phase, setPhase] = useState<PresencePhase>(() => (
    visible ? (prefersReducedMotion() ? 'entered' : 'entering') : 'hidden'
  ))
  const [settled, setSettled] = useState(() => visible && prefersReducedMotion())
  const [prevVisible, setPrevVisible] = useState(visible)

  if (visible !== prevVisible) {
    setPrevVisible(visible)
    if (visible) {
      if (prefersReducedMotion()) {
        setPhase('entered')
        setSettled(true)
      } else {
        setPhase('entering')
        setSettled(false)
      }
    } else if (phase !== 'hidden') {
      if (prefersReducedMotion()) {
        setPhase('hidden')
        setSettled(false)
      } else {
        setPhase('exiting')
        setSettled(false)
      }
    }
  }

  useEffect(() => {
    if (phase === 'entering') {
      let settleTimer: number | null = null
      const raf = window.requestAnimationFrame(() => {
        setPhase('entered')
        settleTimer = window.setTimeout(() => setSettled(true), SLOT_ENTER_SETTLE_MS)
      })
      return () => {
        window.cancelAnimationFrame(raf)
        if (settleTimer !== null) window.clearTimeout(settleTimer)
      }
    }
    if (phase === 'exiting') {
      const timer = window.setTimeout(() => {
        setPhase('hidden')
        setSettled(false)
      }, SLOT_EXIT_MS)
      return () => window.clearTimeout(timer)
    }
    return undefined
  }, [phase])

  if (phase === 'hidden') return null

  const open = phase === 'entered'
  const exiting = phase === 'exiting'
  return (
    <div
      data-slot="title-bar-action"
      data-presence={phase}
      data-overflow-id={overflowId}
      aria-hidden={exiting || undefined}
      inert={exiting || undefined}
      style={order === undefined ? undefined : { order }}
      className={cn(
        'grid items-center transition-[grid-template-columns,opacity,transform] motion-reduce:transition-none',
        open
          ? 'grid-cols-[1fr] scale-100 opacity-100 duration-180 ease-out'
          : 'grid-cols-[0fr] scale-90 opacity-0 duration-150 ease-in',
        exiting && 'pointer-events-none',
      )}
    >
      <div className={cn('flex min-w-0 items-center', (!settled || exiting) && 'overflow-hidden')}>
        <div className="flex shrink-0 items-center gap-1 px-0.5">{children}</div>
      </div>
    </div>
  )
}

/**
 * Puts `children` into a title-bar slot. Several features share a slot and mount
 * in whatever order their data arrives, so a feature that must sit before or
 * after the others passes an `order`: actions line up by it (default 0), not by
 * who rendered first.
 *
 * Pass `visible` for transient status indicators to animate both opacity/scale
 * and horizontal slot width smoothly on enter and exit without neighbor jumps.
 *
 * Pass `overflow` on trailing click actions so narrow windows can move them
 * gracefully into the title bar's `···` menu without wrapping onto two rows.
 */
export function TitleBarActions({
  side,
  order,
  visible,
  overflow,
  children,
}: {
  side: TitleBarSide
  order?: number
  visible?: boolean
  overflow?: Omit<TitleBarOverflowItem, 'order'>
  children: ReactNode
}) {
  const ctx = useContext(TitleBarSlotsContext)
  const registerOverflow = ctx?.registerOverflow
  const latestOverflow = useRef(overflow)
  useLayoutEffect(() => {
    latestOverflow.current = overflow
  })
  const activeOverflow = side === 'trailing' && overflow && visible !== false
  const overflowId = overflow?.id
  const overflowPriority = overflow?.priority ?? 0
  const overflowLabel = overflow?.label ?? ''
  const overflowDot = overflow?.dot ?? null
  const overflowDotSeverity = overflow?.dotSeverity
  const overflowOrder = order ?? 0

  useLayoutEffect(() => {
    if (!registerOverflow || !activeOverflow || !overflowId) return
    return registerOverflow({
      id: overflowId,
      order: overflowOrder,
      priority: overflowPriority,
      label: overflowLabel,
      icon: latestOverflow.current?.icon ?? null,
      dot: overflowDot,
      dotSeverity: overflowDotSeverity,
      onSelect: () => latestOverflow.current?.onSelect(),
    })
  }, [registerOverflow, activeOverflow, overflowId, overflowOrder, overflowPriority, overflowLabel, overflowDot, overflowDotSeverity])

  const target = ctx?.slots[side]
  if (!target) return null
  if (side === 'trailing' && overflowId && ctx?.collapsedIds.has(overflowId)) {
    return null
  }
  if (visible !== undefined) {
    return createPortal(
      <AnimatedTitleBarSlot order={order} visible={visible} overflowId={overflowId}>
        {children}
      </AnimatedTitleBarSlot>,
      target,
    )
  }
  if (side === 'center') {
    return createPortal(
      order === undefined ? children : <div className="flex items-center gap-1" style={{ order }}>{children}</div>,
      target,
    )
  }
  return createPortal(
    <div
      data-overflow-id={overflowId}
      className="flex shrink-0 items-center gap-1 px-0.5"
      style={order === undefined ? undefined : { order }}
    >
      {children}
    </div>,
    target,
  )
}

function TitleBarOverflowMenu({
  items,
  getLatest,
}: {
  items: readonly TitleBarOverflowItem[]
  getLatest: (id: string) => TitleBarOverflowItem | undefined
}) {
  useTranslation('common')
  if (items.length === 0) return null

  let strongestDot: string | null = null
  let strongestRank = 0
  for (const item of items) {
    if (!item.dot) continue
    const rank = item.dotSeverity ? SEVERITY_RANK[item.dotSeverity] : 1
    if (rank > strongestRank) {
      strongestRank = rank
      strongestDot = item.dot
    }
  }

  return (
    <div data-title-bar-overflow-trigger="" className="flex shrink-0 items-center px-0.5" style={{ order: 0 }}>
      <DropdownMenu>
        <Tooltip>
          <TooltipTrigger
            render={
              <DropdownMenuTrigger
                render={
                  <Button variant="ghost" size="icon-sm" aria-label={t('common:moreActions')} />
                }
              />
            }
          >
            <span className="relative flex">
              <HugeiconsIcon icon={MoreHorizontalIcon} strokeWidth={2} />
              {strongestDot && (
                <span
                  aria-hidden
                  data-testid="title-bar-overflow-dot"
                  className={cn('absolute -top-0.5 -right-0.5 size-1.5 rounded-full ring-2 ring-background', strongestDot)}
                />
              )}
            </span>
          </TooltipTrigger>
          <TooltipContent side="bottom">{t('common:moreActions')}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent side="bottom" align="end" className="min-w-52">
          {items.map((item) => {
            const live = getLatest(item.id) ?? item
            return (
              <DropdownMenuItem key={item.id} onClick={() => live.onSelect()}>
                <span className="relative flex shrink-0 items-center">
                  {live.icon}
                  {live.dot && (
                    <span
                      aria-hidden
                      className={cn('absolute -top-0.5 -right-0.5 size-1.5 rounded-full ring-1 ring-popover', live.dot)}
                    />
                  )}
                </span>
                <span className="min-w-0 flex-1 truncate">{live.label}</span>
              </DropdownMenuItem>
            )
          })}
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  )
}

type TitleBarProps = {
  host: WindowHost | null
  title?: string
  children?: ReactNode
}

/**
 * Replaces the system title bar. Empty areas drag the window; a double click
 * does what the OS title bar would (zoom, minimize or nothing) because the host
 * reads the system preference. Interactive children never start a drag.
 */
export function TitleBar({ host, title, children }: TitleBarProps) {
  const chrome = useWindowChrome(host)
  useTranslucentCanvas(chrome)
  const ctx = useContext(TitleBarSlotsContext)
  const register = ctx?.register
  const headerRef = useRef<HTMLElement>(null)
  const leadingRef = useRef<HTMLDivElement | null>(null)
  const trailingRef = useRef<HTMLDivElement | null>(null)

  const leadingSlot = useCallback((element: HTMLElement | null) => {
    leadingRef.current = element as HTMLDivElement | null
    register?.('leading', element)
  }, [register])
  const centerSlot = useCallback((element: HTMLElement | null) => register?.('center', element), [register])
  const trailingSlot = useCallback((element: HTMLElement | null) => {
    trailingRef.current = element as HTMLDivElement | null
    register?.('trailing', element)
  }, [register])

  const pendingDoubleClick = useRef<{ x: number; y: number } | null>(null)
  const platform = chrome?.platform
  const state = chrome?.state
  const perform = (action: WindowAction) => host?.perform(action)

  const overflowItems = ctx?.overflowItems ?? EMPTY_OVERFLOW_ITEMS
  const collapsedIds = ctx?.collapsedIds
  const setCollapsedIds = ctx?.setCollapsedIds

  const measureLayout = useCallback(() => {
    const header = headerRef.current
    if (!header) return
    const headerWidth = header.clientWidth
    if (headerWidth <= 0) {
      header.style.removeProperty('--title-bar-center-start')
      header.style.removeProperty('--title-bar-center-end')
      if (setCollapsedIds && collapsedIds && collapsedIds.size > 0) {
        setCollapsedIds(new Set())
      }
      return
    }

    const leadingEl = leadingRef.current
    const trailingEl = trailingRef.current

    const trafficLightsWidth = (header.querySelector('[data-slot="title-bar-traffic-lights"]') as HTMLElement | null)?.offsetWidth ?? 0
    let leadingControlsWidth = 0
    let trailingControlsWidth = 0
    for (const control of header.querySelectorAll<HTMLElement>('[data-slot="window-controls"]')) {
      if (leadingEl && (control.compareDocumentPosition(leadingEl) & Node.DOCUMENT_POSITION_FOLLOWING)) {
        leadingControlsWidth += control.offsetWidth
      } else {
        trailingControlsWidth += control.offsetWidth
      }
    }
    const appMenuWidth = (header.querySelector('[data-app-menu-trigger]') as HTMLElement | null)?.offsetWidth ?? 0
    const rightChromeWidth = appMenuWidth + trailingControlsWidth
    const leftOccupied = trafficLightsWidth + leadingControlsWidth + (leadingEl?.offsetWidth ?? 0)

    if (setCollapsedIds && trailingEl) {
      let fixedTrailingCount = 0
      for (const child of trailingEl.children) {
        if (
          !child.hasAttribute('data-title-bar-overflow-trigger') &&
          !child.hasAttribute('data-overflow-id') &&
          child.getAttribute('data-presence') !== 'exiting'
        ) {
          fixedTrailingCount += 1
        }
      }

      const trailingBudget = Math.floor((headerWidth - MIN_CENTER_SEARCH) / 2 - rightChromeWidth - 16)
      const byPriority = [...overflowItems].sort((a, b) => a.priority - b.priority || a.order - b.order)
      const nextCollapsed = new Set<string>()
      if (byPriority.length > 0 && (fixedTrailingCount + byPriority.length) * BUTTON_SLOT_WIDTH > trailingBudget) {
        let remaining = byPriority.length
        for (const item of byPriority) {
          nextCollapsed.add(item.id)
          remaining -= 1
          if ((fixedTrailingCount + remaining + 1) * BUTTON_SLOT_WIDTH <= trailingBudget) break
        }
      }
      if (!collapsedIds || !sameIdSet(collapsedIds, nextCollapsed)) {
        setCollapsedIds(nextCollapsed)
      }
    }

    const rightOccupied = (trailingEl?.offsetWidth ?? 0) + rightChromeWidth
    const symmetric = Math.max(leftOccupied, rightOccupied) + GUTTER_PAD
    if (headerWidth - 2 * symmetric >= MIN_SYMMETRIC_SEARCH) {
      header.style.setProperty('--title-bar-center-start', `${symmetric}px`)
      header.style.setProperty('--title-bar-center-end', `${symmetric}px`)
    } else {
      header.style.setProperty('--title-bar-center-start', `${leftOccupied + GUTTER_PAD}px`)
      header.style.setProperty('--title-bar-center-end', `${rightOccupied + GUTTER_PAD}px`)
    }
  }, [overflowItems, collapsedIds, setCollapsedIds])

  useLayoutEffect(() => {
    measureLayout()
  }, [measureLayout, platform, state?.fullscreen])

  useEffect(() => {
    const header = headerRef.current
    if (!header || typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(() => measureLayout())
    observer.observe(header)
    if (leadingRef.current) observer.observe(leadingRef.current)
    if (trailingRef.current) observer.observe(trailingRef.current)
    return () => observer.disconnect()
  }, [measureLayout])

  const collapsedOverflowItems = useMemo(
    () => (collapsedIds ? overflowItems.filter((item) => collapsedIds.has(item.id)) : []),
    [overflowItems, collapsedIds],
  )

  // Same timing as Tauri's drag region: macOS acts when the second click is
  // released in place, Windows and Linux on the second press.
  const handleMouseDown = (event: MouseEvent<HTMLElement>) => {
    if (!chrome || event.button !== 0 || !isDragSurface(event)) return
    event.preventDefault()
    if (event.detail === 2) {
      if (platform === 'macos') pendingDoubleClick.current = { x: event.clientX, y: event.clientY }
      else perform('titleBarDoubleClick')
      return
    }
    perform('startDragging')
  }

  const handleMouseUp = (event: MouseEvent<HTMLElement>) => {
    const pending = pendingDoubleClick.current
    pendingDoubleClick.current = null
    if (pending && event.detail === 2 && pending.x === event.clientX && pending.y === event.clientY) {
      perform('titleBarDoubleClick')
    }
  }

  const centeredTitle = platform !== 'windows'

  return (
    <header
      ref={headerRef}
      data-slot="title-bar"
      data-platform={platform}
      data-focused={state?.focused ?? true}
      className="group/title-bar relative flex shrink-0 items-stretch text-sidebar-foreground select-none"
      onMouseDown={handleMouseDown}
      onMouseUp={handleMouseUp}
      onContextMenu={(event) => isDragSurface(event) && event.preventDefault()}
    >
      {platform === 'macos' && !state?.fullscreen && (
        <div data-slot="title-bar-traffic-lights" aria-hidden className="w-[84px] shrink-0" />
      )}
      {platform && chrome.leading.length > 0 && (
        <WindowControls platform={platform} buttons={chrome.leading} maximized={state?.maximized} onAction={perform} />
      )}
      <div ref={leadingSlot} data-slot="title-bar-leading" className="flex shrink-0 items-center px-1.5 empty:px-0" />
      <div className="flex min-w-0 flex-1 items-center gap-2 px-3">
        {title && (
          <span
            data-slot="title-bar-title"
            className={cn(
              'pointer-events-none truncate text-xs font-medium text-muted-foreground group-data-[focused=false]/title-bar:opacity-60',
              centeredTitle && 'absolute left-1/2 -translate-x-1/2',
            )}
          >
            {title}
          </span>
        )}
        {children}
      </div>
      <div ref={centerSlot} data-slot="title-bar-center" className="absolute top-0 flex h-(--titlebar-height) items-center justify-center empty:hidden" />
      <div ref={trailingSlot} data-slot="title-bar-trailing" className="flex shrink-0 items-center px-1.5 empty:px-0">
        {ctx && <TitleBarOverflowMenu items={collapsedOverflowItems} getLatest={ctx.getLatestOverflowItem} />}
      </div>
      <AppMenu host={host} chrome={chrome ?? null} />
      {platform && chrome.trailing.length > 0 && (
        <WindowControls platform={platform} buttons={chrome.trailing} maximized={state?.maximized} onAction={perform} />
      )}
    </header>
  )
}

type WindowControlsProps = {
  platform: WindowPlatform
  buttons: WindowButton[]
  maximized?: boolean
  onAction: (action: WindowAction) => void
}

const BUTTON_ACTIONS: Record<WindowButton, WindowAction> = {
  minimize: 'minimize',
  maximize: 'toggleMaximize',
  close: 'close',
}

function buttonLabel(button: WindowButton, maximized?: boolean) {
  if (button === 'minimize') return t('common:minimize')
  if (button === 'close') return t('common:close')
  return maximized ? t('common:restore') : t('common:maximize')
}

function WindowControls({ platform, buttons, maximized, onAction }: WindowControlsProps) {
  useTranslation('common')
  const windows = platform === 'windows'
  return (
    <div
      data-slot="window-controls"
      className={cn('flex shrink-0', windows ? 'items-stretch' : 'items-center gap-3 px-3')}
    >
      {buttons.map((button) => {
        const label = buttonLabel(button, maximized)
        return (
          <button
            key={button}
            type="button"
            tabIndex={-1}
            aria-label={label}
            title={label}
            data-window-button={button}
            className={windows ? windowsButtonClass(button) : linuxButtonClass}
            onClick={() => onAction(BUTTON_ACTIONS[button])}
          >
            {windows ? <WindowsGlyph button={button} maximized={maximized} /> : <AdwaitaIcon button={button} maximized={maximized} />}
          </button>
        )
      })}
    </div>
  )
}

// Windows 11 caption buttons: 46px wide, Segoe Fluent Icons glyphs, system red for close.
function windowsButtonClass(button: WindowButton) {
  return cn(
    "inline-flex w-[46px] items-center justify-center font-['Segoe_Fluent_Icons','Segoe_MDL2_Assets'] text-[10px] leading-none text-foreground transition-colors duration-100 group-data-[focused=false]/title-bar:text-muted-foreground",
    button === 'close'
      ? 'hover:bg-[#c42b1c] hover:text-white active:bg-[#c42b1c]/90 active:text-white/80 group-data-[focused=false]/title-bar:hover:text-white'
      : 'hover:bg-foreground/6 active:bg-foreground/4',
  )
}

const WINDOWS_GLYPHS = { minimize: '\uE921', maximize: '\uE922', restore: '\uE923', close: '\uE8BB' }

function WindowsGlyph({ button, maximized }: { button: WindowButton; maximized?: boolean }) {
  const glyph = button === 'maximize' && maximized ? WINDOWS_GLYPHS.restore : WINDOWS_GLYPHS[button]
  return <span aria-hidden>{glyph}</span>
}

// libadwaita window controls: round 24px buttons with 16px symbolic icons.
const linuxButtonClass =
  'inline-flex size-6 items-center justify-center rounded-full bg-foreground/10 text-foreground transition-colors hover:bg-foreground/15 active:bg-foreground/25 group-data-[focused=false]/title-bar:opacity-60'

function AdwaitaIcon({ button, maximized }: { button: WindowButton; maximized?: boolean }) {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth={1.5} strokeLinecap="round">
      {button === 'minimize' && <path d="M4.5 11h7" />}
      {button === 'maximize' && !maximized && <rect x="4.25" y="4.25" width="7.5" height="7.5" rx="1" />}
      {button === 'maximize' && maximized && (
        <>
          <rect x="4.25" y="6.25" width="5.5" height="5.5" rx="1" />
          <path d="M6.5 4.25h4.25a1 1 0 0 1 1 1V9.5" />
        </>
      )}
      {button === 'close' && <path d="M5 5l6 6M11 5l-6 6" />}
    </svg>
  )
}
