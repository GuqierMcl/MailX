import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useAppMenuCommands } from '@/features/app-menu/commands'
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type Ref } from 'react'
import { Button } from '@/components/ui/button'
import { cn } from '@/lib/utils'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'

/** Anti-misclick guard aligned with the 200ms confirm-state transition: clicks this soon after entering confirm are ignored so a double click or accidental second press cannot skip confirmation. */
export const CONFIRM_GUARD_MS = 200
/** The confirm state falls back to "发送" after this long without a second press. */
export const CONFIRM_TIMEOUT_MS = 4000

type Stage = 'idle' | 'checking' | 'confirm' | 'sending'

export type SendButtonHandle = {
  /**
   * A first press with another check, e.g. one that skips a warning the user
   * has just dismissed ("仍要发送"). Ignored unless the button is at "发送". The
   * button takes focus, and the confirm stage keeps its guard and timeout, so a
   * second press is still needed.
   */
  prepare: (onPrepare: () => Promise<number | null>) => void
}

type SendButtonProps = {
  /** An empty subject changes the confirm label. */
  subjectEmpty: boolean
  /** True when the user chose a future scheduled send time. */
  scheduled?: boolean
  disabled?: boolean
  /**
   * First press. Validate, write unsaved edits, and return the saved revision to
   * send; `null` means it was refused (the caller shows why) and the button stays.
   */
  onPrepare: () => Promise<number | null>
  /** Second press. Queue the draft at the revision `onPrepare` returned. */
  onConfirm: (expectedRevision: number) => Promise<void>
  /** Any change to this value (an edit, a reload) takes the button back to "发送". */
  resetToken: unknown
  controlRef?: Ref<SendButtonHandle>
}

/**
 * The two-step send button (sending.md section 3): the first press checks and
 * saves, the button then widens and changes color to ask again, the second press
 * sends. It is a guard against slips, not a security boundary.
 */
export function SendButton({ subjectEmpty, scheduled = false, disabled, onPrepare, onConfirm, resetToken, controlRef }: SendButtonProps) {
  const { i18n } = useTranslation('composer')
  const [stage, setStage] = useState<Stage>('idle')
  const reducedMotion = usePrefersReducedMotion()
  const revision = useRef(0)
  const guardUntil = useRef(0)
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const stageRef = useRef<Stage>('idle')
  const alive = useRef(true)
  const button = useRef<HTMLButtonElement>(null)

  const move = useCallback((next: Stage) => {
    stageRef.current = next
    setStage(next)
  }, [])

  const revert = useCallback(() => {
    clearTimeout(timer.current)
    if (stageRef.current === 'confirm') move('idle')
  }, [move])

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
      clearTimeout(timer.current)
    }
  }, [])

  // Any edit or reload, Esc, or the window losing focus withdraws the confirmation.
  const firstToken = useRef(resetToken)
  useEffect(() => {
    if (firstToken.current === resetToken) return
    firstToken.current = resetToken
    revert()
  }, [resetToken, revert])
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => { if (event.key === 'Escape' && stageRef.current === 'confirm') revert() }
    window.addEventListener('keydown', onKeyDown)
    window.addEventListener('blur', revert)
    return () => {
      window.removeEventListener('keydown', onKeyDown)
      window.removeEventListener('blur', revert)
    }
  }, [revert])

  const press = useCallback(async (prepare = onPrepare) => {
    const current = stageRef.current
    if (disabled || current === 'checking' || current === 'sending') return
    if (current === 'idle') {
      move('checking')
      const saved = await prepare().catch(() => null)
      if (!alive.current) return
      if (saved === null) {
        move('idle')
        return
      }
      revision.current = saved
      guardUntil.current = Date.now() + CONFIRM_GUARD_MS
      move('confirm')
      clearTimeout(timer.current)
      timer.current = setTimeout(revert, CONFIRM_TIMEOUT_MS)
      return
    }
    if (Date.now() < guardUntil.current) return
    clearTimeout(timer.current)
    move('sending')
    try {
      await onConfirm(revision.current)
    } finally {
      if (alive.current) move('idle')
    }
  }, [disabled, move, onConfirm, onPrepare, revert])

  // Cmd/Ctrl+Enter is the same two presses.
  const pressRef = useRef(press)
  useLayoutEffect(() => { pressRef.current = press })
  useImperativeHandle(controlRef, () => ({
    prepare: (prepare) => {
      if (stageRef.current !== 'idle') return
      button.current?.focus()
      void pressRef.current(prepare)
    },
  }), [])
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && !event.isComposing) {
        event.preventDefault()
        void pressRef.current()
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  const confirming = stage === 'confirm' || stage === 'sending'
  const label = stage === 'sending'
    ? t(scheduled ? 'composer:send.scheduling' : 'composer:send.sending')
    : confirming
      ? t(
          scheduled
            ? (subjectEmpty ? 'composer:send.confirmScheduleEmptySubject' : 'composer:send.confirmSchedule')
            : (subjectEmpty ? 'composer:send.confirmEmptySubject' : 'composer:send.confirm'),
        )
      : t(scheduled ? 'composer:send.schedule' : 'composer:send.send')
  const lang = i18n.resolvedLanguage
  const isEn = lang === 'en'
  const isJa = lang === 'ja'
  const widthClass = confirming
    ? scheduled
      ? (isEn ? (subjectEmpty ? 'w-64' : 'w-44') : isJa ? (subjectEmpty ? 'w-48' : 'w-32') : (subjectEmpty ? 'w-44' : 'w-32'))
      : (isEn ? (subjectEmpty ? 'w-60' : 'w-36') : isJa ? (subjectEmpty ? 'w-48' : 'w-28') : (subjectEmpty ? 'w-36' : 'w-24'))
    : scheduled
      ? (isEn ? 'w-32' : 'w-24')
      : (isEn ? 'w-24' : 'w-16')
  useAppMenuCommands({
    send: {
      run: () => {
        if (document.querySelector('[aria-modal="true"]')) return
        button.current?.focus()
        return press()
      },
      enabled: !disabled && stage !== 'checking' && stage !== 'sending',
      label,
    },
  })
  return (
    <>
      <Button
        ref={button}
        type="button"
        data-stage={stage}
        aria-disabled={disabled || stage === 'checking' || stage === 'sending' || undefined}
        disabled={disabled}
        onClick={() => void press()}
        className={cn(
          'h-8 justify-center overflow-hidden px-3 text-sm whitespace-nowrap',
          !reducedMotion && 'transition-[width,background-color,color] duration-200 ease-out',
          widthClass,
          confirming && 'bg-emerald-700 text-white hover:bg-emerald-700/90 dark:bg-emerald-600 dark:hover:bg-emerald-600/90',
        )}
      >
        {label}
      </Button>
      <span role="status" aria-live="polite" className="sr-only">
        {stage === 'confirm' ? t(scheduled ? 'composer:send.confirmScheduleAnnouncement' : 'composer:send.confirmAnnouncement') : ''}
      </span>
    </>
  )
}
