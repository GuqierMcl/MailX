import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowExpand01Icon,
  ArrowShrink02Icon,
  ArrowUp01Icon,
  Cancel01Icon,
  MinusSignIcon,
  SquareArrowUpRightIcon,
} from '@hugeicons/core-free-icons'
import type { Account } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { Composer } from '@/features/composer/composer'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import {
  clampFloatingBounds,
  defaultFloatingBounds,
  floatingViewportSize,
  resizeFloatingBounds,
  safeFloatingTopMargin,
  type FloatingBounds,
  type ResizeEdge,
} from './floating-composer-geometry'
import type { InlineComposer, InlineDraft } from './use-inline-composer'

const RESIZE_HANDLES: { edge: ResizeEdge; className: string }[] = [
  { edge: 'n', className: 'top-0 right-2 left-2 h-1.5 cursor-ns-resize' },
  { edge: 's', className: 'right-2 bottom-0 left-2 h-1.5 cursor-ns-resize' },
  { edge: 'w', className: 'top-2 bottom-2 left-0 w-1.5 cursor-ew-resize' },
  { edge: 'e', className: 'top-2 right-0 bottom-2 w-1.5 cursor-ew-resize' },
  { edge: 'nw', className: 'top-0 left-0 size-3 cursor-nwse-resize' },
  { edge: 'ne', className: 'top-0 right-0 size-3 cursor-nesw-resize' },
  { edge: 'sw', className: 'bottom-0 left-0 size-3 cursor-nesw-resize' },
  { edge: 'se', className: 'right-0 bottom-0 size-3 cursor-nwse-resize' },
]

/**
 * Non-modal draggable, resizable and minimizable in-app floating composer
 * shared by Desktop and Self-Hosted Web (sending.md section 17.7).
 */
export function FloatingComposer({ client, accounts, inline, onAskAi }: {
  client: MailxClient
  /** In display order (`layout.accountOrder`), as the sender picker lists them. */
  accounts: Account[]
  inline: InlineComposer
  /** Opens the assistant's island about this draft. */
  onAskAi?: () => void
}) {
  const draft = inline.current
  if (!draft || draft.surface !== 'floating') return null
  return (
    <FloatingComposerSurface
      key={draft.key}
      draft={draft}
      client={client}
      accounts={accounts}
      inline={inline}
      onAskAi={onAskAi}
    />
  )
}

function FloatingComposerSurface({ draft, client, accounts, inline, onAskAi }: {
  draft: InlineDraft
  client: MailxClient
  accounts: Account[]
  inline: InlineComposer
  onAskAi?: () => void
}) {
  useTranslation(['mail', 'composer'])
  const hasWindowChrome = supports('windowChrome')
  const [subject, setSubject] = useState('')
  const [expanded, setExpanded] = useState(false)
  const [bounds, setBounds] = useState<FloatingBounds>(() => defaultFloatingBounds(floatingViewportSize(), hasWindowChrome))
  const boundsRef = useRef(bounds)
  const activeInteraction = useRef<(() => void) | null>(null)
  const minimized = inline.minimized
  const title = subject.trim() || t('composer:window.newMail')

  useEffect(() => {
    boundsRef.current = bounds
  }, [bounds])

  useEffect(() => {
    const onResize = () => {
      setBounds((current) => clampFloatingBounds(current, floatingViewportSize(), hasWindowChrome))
    }
    window.addEventListener('resize', onResize)
    return () => window.removeEventListener('resize', onResize)
  }, [hasWindowChrome])

  useEffect(() => () => {
    activeInteraction.current?.()
    activeInteraction.current = null
  }, [])

  const startPointerTracking = useCallback((
    target: HTMLElement,
    pointerId: number,
    onMove: (clientX: number, clientY: number) => void,
  ) => {
    activeInteraction.current?.()
    try {
      target.setPointerCapture?.(pointerId)
    } catch {
      // Ignore synthetic events in tests without an active pointer.
    }
    const handleMove = (moveEvent: PointerEvent) => {
      if (moveEvent.pointerId !== pointerId) return
      onMove(moveEvent.clientX, moveEvent.clientY)
    }
    const stop = () => {
      window.removeEventListener('pointermove', handleMove)
      window.removeEventListener('pointerup', handleUp)
      window.removeEventListener('pointercancel', handleUp)
      try {
        target.releasePointerCapture?.(pointerId)
      } catch {
        // Ignore if capture was already released.
      }
      if (activeInteraction.current === stop) activeInteraction.current = null
    }
    const handleUp = (upEvent: PointerEvent) => {
      if (upEvent.pointerId !== pointerId) return
      stop()
    }
    activeInteraction.current = stop
    window.addEventListener('pointermove', handleMove)
    window.addEventListener('pointerup', handleUp)
    window.addEventListener('pointercancel', handleUp)
  }, [])

  const onHeaderPointerDown = useCallback((event: ReactPointerEvent<HTMLDivElement>) => {
    if (minimized || expanded || event.button !== 0) return
    const element = event.target instanceof Element ? event.target : null
    if (element?.closest('button, a, input, [role="button"]')) return
    event.preventDefault()
    const startX = event.clientX
    const startY = event.clientY
    const origin = boundsRef.current
    startPointerTracking(event.currentTarget, event.pointerId, (clientX, clientY) => {
      setBounds(clampFloatingBounds(
        { ...origin, x: origin.x + (clientX - startX), y: origin.y + (clientY - startY) },
        floatingViewportSize(),
        hasWindowChrome,
      ))
    })
  }, [expanded, hasWindowChrome, minimized, startPointerTracking])

  const onResizePointerDown = useCallback((edge: ResizeEdge, event: ReactPointerEvent<HTMLDivElement>) => {
    if (minimized || expanded || event.button !== 0) return
    event.preventDefault()
    event.stopPropagation()
    const startX = event.clientX
    const startY = event.clientY
    const origin = boundsRef.current
    startPointerTracking(event.currentTarget, event.pointerId, (clientX, clientY) => {
      setBounds(resizeFloatingBounds(
        origin,
        edge,
        clientX - startX,
        clientY - startY,
        floatingViewportSize(),
        hasWindowChrome,
      ))
    })
  }, [expanded, hasWindowChrome, minimized, startPointerTracking])

  const toggleMinimize = useCallback(() => {
    inline.setMinimized(!minimized)
  }, [inline, minimized])

  const expandedTop = safeFloatingTopMargin(hasWindowChrome)
  const containerStyle = minimized
    ? undefined
    : expanded
      ? {
          top: `${expandedTop}px`,
          left: '50%',
          transform: 'translateX(-50%)',
          width: 'min(calc(100vw - 2rem), 60rem)',
          height: `min(calc(100dvh - ${expandedTop + 16}px), 48rem)`,
        }
      : {
          left: `${bounds.x}px`,
          top: `${bounds.y}px`,
          width: `${bounds.width}px`,
          height: `${bounds.height}px`,
        }

  return (
    <div
      data-slot="floating-composer"
      data-minimized={minimized || undefined}
      data-expanded={expanded && !minimized ? true : undefined}
      style={containerStyle}
      inert={inline.busy}
      className={cn(
        'fixed z-40 flex flex-col overflow-hidden bg-card text-card-foreground ring-1 ring-foreground/10',
        minimized
          ? 'right-5 bottom-4 h-10 w-72 max-w-[calc(100vw-2.5rem)] rounded-xl shadow-xl'
          : 'rounded-2xl shadow-2xl',
      )}
    >
      <div
        data-slot="floating-composer-header"
        onPointerDown={onHeaderPointerDown}
        onDoubleClick={(event) => {
          const element = event.target instanceof Element ? event.target : null
          if (element?.closest('button, a, input, [role="button"]')) return
          toggleMinimize()
        }}
        className={cn(
          'flex h-10 shrink-0 items-center justify-between gap-2 bg-muted/35 pr-1.5 pl-3 select-none',
          !minimized && !expanded && 'cursor-grab active:cursor-grabbing',
        )}
      >
        {minimized ? (
          <button
            type="button"
            onClick={() => inline.setMinimized(false)}
            className="min-w-0 flex-1 truncate text-left text-xs font-medium text-foreground hover:text-primary"
          >
            {title}
          </button>
        ) : (
          <span className="min-w-0 flex-1 truncate text-xs font-medium text-foreground">
            {title}
          </span>
        )}
        <div className="flex shrink-0 items-center gap-0.5">
          <IconButton
            label={minimized ? t('mail:floatingComposeRestore') : t('mail:floatingComposeMinimize')}
            onClick={toggleMinimize}
          >
            <HugeiconsIcon icon={minimized ? ArrowUp01Icon : MinusSignIcon} />
          </IconButton>
          {!minimized && (
            <IconButton
              label={expanded ? t('mail:floatingComposeShrink') : t('mail:floatingComposeExpand')}
              onClick={() => setExpanded((current) => !current)}
            >
              <HugeiconsIcon icon={expanded ? ArrowShrink02Icon : ArrowExpand01Icon} />
            </IconButton>
          )}
          {hasWindowChrome && (
            <IconButton
              label={t('mail:inlineComposePopOut')}
              onClick={() => void inline.popOut()}
            >
              <HugeiconsIcon icon={SquareArrowUpRightIcon} />
            </IconButton>
          )}
          <IconButton
            label={t('mail:inlineComposeClose')}
            onClick={() => void inline.leave('close')}
          >
            <HugeiconsIcon icon={Cancel01Icon} />
          </IconButton>
        </div>
      </div>

      <div
        className={cn('flex min-h-0 flex-1 flex-col overflow-hidden', minimized && 'hidden')}
        inert={minimized || inline.busy}
      >
        <Composer
          client={client}
          draftId={draft.draftId}
          accounts={accounts}
          controllerRef={inline.controllerRef}
          initialScheduledAt={draft.initialScheduledAt ?? null}
          onSubjectChange={setSubject}
          onSent={inline.close}
          onDiscarded={inline.close}
          onAskAi={onAskAi}
        />
      </div>

      {!minimized && !expanded && RESIZE_HANDLES.map(({ edge, className }) => (
        <div
          key={edge}
          data-resize-edge={edge}
          onPointerDown={(event) => onResizePointerDown(edge, event)}
          className={cn('absolute z-10 touch-none', className)}
        />
      ))}
    </div>
  )
}
