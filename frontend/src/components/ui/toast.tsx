"use client"

import { useEffect, useLayoutEffect, useRef, type RefObject } from "react"
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'

import { Toast as ToastPrimitive } from "@base-ui/react/toast"
import { HugeiconsIcon } from "@hugeicons/react"
import { Alert02Icon, CheckmarkCircle02Icon, InformationCircleIcon } from "@hugeicons/core-free-icons"
import { cn } from "cn"

/**
 * The one place toasts are configured. Everything that needs to tell the user
 * something short goes through `toast`, from React or not:
 *
 *   toast.info('…'); toast.success('…'); toast.error('…', { description: '…' })
 *
 * Position is a single constant below, default bottom right.
 */
const toastManager = ToastPrimitive.createToastManager()

/** Where toasts appear. Change here and every toast in the app follows. */
const VIEWPORT_POSITION = "bottom-4 right-4 items-end"

const TIMEOUT_MS = { info: 5000, success: 3000, error: 8000 } as const
const MAX_VISIBLE = 4

type DeadlineEntry = {
  expiresAt: number
  // Absolute deadlines keep running while ordinary toasts are paused.
  remainingMs: number | null
}

const deadlines = new Map<string, DeadlineEntry>()
const instantCloseIds = new Set<string>()
let sweepTimer: ReturnType<typeof setTimeout> | null = null
let viewportPaused = false
let viewportHovered = false
let viewportFocused = false

function isDocumentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden"
}

function clearSweepTimer() {
  if (sweepTimer !== null) {
    clearTimeout(sweepTimer)
    sweepTimer = null
  }
}

function scheduleNextSweep() {
  clearSweepTimer()
  let minExpiresAt = Number.POSITIVE_INFINITY
  for (const entry of deadlines.values()) {
    if (viewportPaused && entry.remainingMs !== null) continue
    if (entry.expiresAt < minExpiresAt) minExpiresAt = entry.expiresAt
  }
  if (!Number.isFinite(minExpiresAt)) return
  const delay = Math.min(Math.max(minExpiresAt - Date.now(), 0), 2_147_483_647)
  sweepTimer = setTimeout(() => {
    sweepTimer = null
    sweepExpiredToasts(false)
  }, delay)
}

function sweepExpiredToasts(instant = false) {
  const now = Date.now()
  const useInstant = instant || !isDocumentVisible()
  const expiredIds: string[] = []
  for (const [id, entry] of deadlines) {
    if (viewportPaused && entry.remainingMs !== null) continue
    if (entry.expiresAt <= now) expiredIds.push(id)
  }
  for (const id of expiredIds) {
    deadlines.delete(id)
    if (useInstant) instantCloseIds.add(id)
    toastManager.close(id)
  }
  scheduleNextSweep()
}

function syncViewportPause() {
  const shouldPause = (viewportHovered || viewportFocused) && isDocumentVisible()
  if (shouldPause && !viewportPaused) {
    viewportPaused = true
    const now = Date.now()
    for (const entry of deadlines.values()) {
      if (entry.remainingMs !== null) entry.remainingMs = Math.max(entry.expiresAt - now, 0)
    }
    scheduleNextSweep()
  } else if (!shouldPause && viewportPaused) {
    viewportPaused = false
    const now = Date.now()
    for (const entry of deadlines.values()) {
      if (entry.remainingMs !== null) entry.expiresAt = now + entry.remainingMs
    }
    sweepExpiredToasts(false)
  }
}

type Kind = keyof typeof TIMEOUT_MS
type ToastAction = { label: string; onClick: () => void }
type Options = {
  description?: string
  timeout?: number
  /** Absolute Unix milliseconds override timeout and cannot be paused. */
  expiresAt?: number
  /** One primary button on the toast; clicking runs it and dismisses the toast. */
  action?: ToastAction
  /** Optional secondary inline actions rendered below the toast message (e.g. escalate to sender/domain). */
  extraActions?: ToastAction[]
}

function show(kind: Kind, title: string, options: Options = {}) {
  const expiresAt = options.expiresAt !== undefined && !Number.isFinite(options.expiresAt) ? 0 : options.expiresAt
  // A suspended tab may receive an input event before its overdue timer.
  const guard = (action: ToastAction) => expiresAt === undefined ? action : {
    ...action, onClick: () => { if (Date.now() < expiresAt) action.onClick() },
  }
  const action = options.action && guard(options.action)
  const extraActions = options.extraActions?.map(guard)
  const timeout = options.timeout ?? TIMEOUT_MS[kind]
  const id: string = toastManager.add({
    title,
    description: options.description,
    type: kind,
    data: extraActions && extraActions.length > 0 ? { extraActions } : undefined,
    // Disable Base UI's internal timer so our wall-clock tracker is the single source
    // of truth and does not freeze indefinitely on window blur / minimize to tray.
    timeout: 0,
    // An error interrupts a screen reader; the others wait their turn.
    priority: kind === "error" ? "high" : "low",
    onClose: () => {
      if (deadlines.delete(id)) scheduleNextSweep()
    },
    onRemove: () => {
      deadlines.delete(id)
      instantCloseIds.delete(id)
      scheduleNextSweep()
    },
    actionProps: action
      ? { children: action.label, onClick: () => { toast.close(id); action.onClick() } }
      : undefined,
  })
  if (expiresAt !== undefined || timeout > 0) {
    deadlines.set(id, expiresAt === undefined
      ? { expiresAt: Date.now() + timeout, remainingMs: timeout }
      : { expiresAt, remainingMs: null })
    scheduleNextSweep()
  }
  return id
}

const toast = {
  info: (title: string, options?: Options) => show("info", title, options),
  success: (title: string, options?: Options) => show("success", title, options),
  error: (title: string, options?: Options) => show("error", title, options),
  /** Replaces a live toast's title in place. Its action and dismissal deadline stay. */
  update: (id: string, title: string) => {
    toastManager.update(id, { title })
  },
  close: (id?: string) => {
    if (id === undefined) {
      deadlines.clear()
      clearSweepTimer()
    } else {
      deadlines.delete(id)
      scheduleNextSweep()
    }
    toastManager.close(id)
  },
}

const ICONS = { info: InformationCircleIcon, success: CheckmarkCircle02Icon, error: Alert02Icon }
const ICON_COLOR = { info: "text-muted-foreground", success: "text-emerald-600 dark:text-emerald-400", error: "text-destructive" }

function ToastList({ viewportRef }: { viewportRef: RefObject<HTMLDivElement | null> }) {
  useTranslation()
  const { toasts } = ToastPrimitive.useToastManager()
  const waitingForRow = useRef(false)

  useLayoutEffect(() => {
    const viewport = viewportRef.current
    if (!viewport) return
    const active = viewport.ownerDocument.activeElement
    const visible = toasts.slice(0, MAX_VISIBLE)
    if (waitingForRow.current && active === viewport) {
      if (visible.some((item) => item.transitionStatus === "ending")) return
      waitingForRow.current = false
      visible.at(-1)?.ref?.current?.focus({ preventScroll: true })
      return
    }

    // Base UI tries to focus the queued row while it is still hidden. Hold
    // keyboard focus on the viewport only if the outgoing row still owns it.
    waitingForRow.current = toasts.length > MAX_VISIBLE && !!active?.matches(":focus-visible") &&
      visible.some((item) => item.transitionStatus === "ending" && item.ref?.current?.contains(active))
    if (waitingForRow.current) viewport.focus({ preventScroll: true })
  }, [toasts, viewportRef])

  useEffect(() => {
    // Removing or hiding the target can skip mouseleave and blur.
    const viewport = viewportRef.current
    if (!viewport || !viewportPaused) return
    const active = viewport.ownerDocument.activeElement
    viewportFocused = viewport.contains(active) && !active?.closest("[hidden]")
    viewportHovered = viewport.querySelector('[data-slot="toast"]:not([hidden]):hover') !== null
    syncViewportPause()
  }, [toasts, viewportRef])

  // Keep overflow mounted for Undo and expiry. Base UI promotes the next item
  // immediately, but an exiting toast still takes up a row until it unmounts.
  return toasts.map((item, index) => {
    const kind = (item.type && item.type in ICONS ? item.type : "info") as Kind
    return (
      <ToastPrimitive.Root
        key={item.id}
        toast={item}
        hidden={item.limited || index >= MAX_VISIBLE}
        data-slot="toast"
        className={cn(
          "pointer-events-auto flex w-80 max-w-[calc(100vw-2rem)] items-start gap-3 rounded-lg bg-popover p-3 text-popover-foreground shadow-lg ring-1 ring-foreground/10 outline-none focus-visible:ring-2 focus-visible:ring-ring",
          instantCloseIds.has(item.id) ? "transition-none" : "transition-all duration-200",
          "data-starting-style:translate-y-2 data-starting-style:opacity-0 data-ending-style:translate-x-4 data-ending-style:opacity-0",
        )}
      >
        <HugeiconsIcon icon={ICONS[kind]} className={cn("mt-0.5 size-4 shrink-0", ICON_COLOR[kind])} />
        <ToastPrimitive.Content className={cn("flex min-w-0 flex-1 flex-col gap-0.5", kind === "error" && "select-text")}>
          <ToastPrimitive.Title className="text-sm font-medium tabular-nums" />
          <ToastPrimitive.Description className="text-xs text-muted-foreground" />
          {(() => {
            const extras = (item.data as { extraActions?: ToastAction[] } | undefined)?.extraActions
            if (!extras || extras.length === 0) return null
            return (
              <div className="mt-1 flex flex-wrap gap-1.5">
                {extras.map((extra) => (
                  <button
                    key={extra.label}
                    type="button"
                    onClick={() => {
                      toast.close(item.id)
                      extra.onClick()
                    }}
                    className="cursor-pointer rounded-md bg-muted/80 px-2 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
                  >
                    {extra.label}
                  </button>
                ))}
              </div>
            )
          })()}
        </ToastPrimitive.Content>
        <ToastPrimitive.Action
          className="-my-0.5 shrink-0 rounded-md px-2 py-1 text-xs font-medium text-primary outline-hidden hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50"
        />
        <ToastPrimitive.Close
          aria-label={t('common:dismissToast')}
          className="-mt-1 -mr-1 flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          ×
        </ToastPrimitive.Close>
      </ToastPrimitive.Root>
    )
  })
}

/** Mount once, near the app root. */
function Toaster() {
  const { t } = useTranslation('common')
  const viewportRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    const handleBlur = () => {
      viewportHovered = false
      viewportFocused = false
      syncViewportPause()
      scheduleNextSweep()
    }
    const handleFocus = () => {
      sweepExpiredToasts(true)
      syncViewportPause()
    }
    const handleVisibilityChange = () => {
      if (document.visibilityState === "hidden") {
        viewportHovered = false
        viewportFocused = false
        syncViewportPause()
        sweepExpiredToasts(true)
      } else {
        sweepExpiredToasts(true)
        syncViewportPause()
      }
    }

    window.addEventListener("blur", handleBlur)
    window.addEventListener("focus", handleFocus)
    document.addEventListener("visibilitychange", handleVisibilityChange)

    return () => {
      window.removeEventListener("blur", handleBlur)
      window.removeEventListener("focus", handleFocus)
      document.removeEventListener("visibilitychange", handleVisibilityChange)
      viewportHovered = false
      viewportFocused = false
      viewportPaused = false
      clearSweepTimer()
    }
  }, [])

  return (
    <ToastPrimitive.Provider toastManager={toastManager} limit={MAX_VISIBLE}>
      <ToastPrimitive.Portal>
        <ToastPrimitive.Viewport
          ref={viewportRef}
          data-slot="toast-viewport"
          aria-label={t('notifications')}
          onMouseEnter={() => {
            viewportHovered = true
            syncViewportPause()
          }}
          onMouseLeave={() => {
            viewportHovered = false
            syncViewportPause()
          }}
          onFocusCapture={() => {
            viewportFocused = true
            syncViewportPause()
          }}
          onBlurCapture={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
              viewportFocused = false
              syncViewportPause()
            }
          }}
          className={cn("pointer-events-none fixed z-[100] flex flex-col gap-2", VIEWPORT_POSITION)}
        >
          <ToastList viewportRef={viewportRef} />
        </ToastPrimitive.Viewport>
      </ToastPrimitive.Portal>
    </ToastPrimitive.Provider>
  )
}

export { Toaster, toast }
