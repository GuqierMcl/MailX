import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { readyVerificationCode, type ReadyVerificationCode, type VerificationCodes } from './use-verification-codes'

const CHIP_BASE_CLASS =
  'inline-flex h-4 shrink-0 items-center gap-1 rounded-sm px-1.5 font-mono text-[0.6875rem] font-medium leading-none tracking-wide tabular-nums'

/**
 * Guards against misclicks when a verification code finishes recognizing
 * asynchronously under a moving pointer: codes already present on mount arm
 * immediately, while newly arriving or changed codes ignore pointer hits for
 * `armDelayMs` so clicks aimed at opening the row still fall through.
 */
function useArmedVerificationCode(
  emailId: string,
  code: ReadyVerificationCode | null,
  armDelayMs: number,
): boolean {
  const key = code ? `${emailId}:${code.recognitionId}` : null
  const [state, setState] = useState<{ emailId: string; armedKey: string | null }>(() => ({
    emailId,
    armedKey: key,
  }))
  if (state.emailId !== emailId || (key === null && state.armedKey !== null)) {
    setState({ emailId, armedKey: key })
  }
  const armed = key !== null && (state.emailId !== emailId ? true : state.armedKey === key)

  useEffect(() => {
    if (!key || armed) return
    const timer = window.setTimeout(() => {
      setState((current) => (current.emailId === emailId ? { emailId, armedKey: key } : current))
    }, armDelayMs)
    return () => window.clearTimeout(timer)
  }, [armDelayMs, armed, emailId, key])

  return armed
}

/**
 * Inert invisible sizing clone placed inside the subject row when
 * `previewLines === 'none'` so long subjects truncate cleanly ahead of the
 * sibling `VerificationCodeChip` without nesting interactive `<button>`s.
 */
export function VerificationCodeChipSpacer({
  emailId,
  verification,
}: {
  emailId: string
  verification: VerificationCodes
}) {
  const code = readyVerificationCode(verification.status(emailId))
  if (!code) return null
  return (
    <span
      aria-hidden="true"
      data-slot="email-verification-chip-spacer"
      className={cn(CHIP_BASE_CLASS, 'peer pointer-events-none invisible ml-auto')}
    >
      <span className="size-3 shrink-0" />
      <span>{code.code}</span>
    </span>
  )
}

export function VerificationCodeChip({
  emailId,
  isRead,
  selected = false,
  armDelayMs,
  verification,
  className,
}: {
  emailId: string
  isRead: boolean
  selected?: boolean
  armDelayMs: number
  verification: VerificationCodes
  className?: string
}) {
  useTranslation()
  const code = readyVerificationCode(verification.status(emailId))
  const armed = useArmedVerificationCode(emailId, code, armDelayMs)
  if (!code) return null

  const busy = verification.busy(emailId)
  const copied = verification.copied(emailId, code.recognitionId)
  const tone = copied ? 'copied' : isRead ? 'muted' : 'unread'
  const toneClass = copied
    ? 'bg-emerald-500/14 text-emerald-700 hover:bg-emerald-500/20 dark:bg-emerald-400/20 dark:text-emerald-300 dark:hover:bg-emerald-400/28'
    : !isRead
      ? selected
        ? 'bg-blue-500/18 text-blue-700 hover:bg-blue-500/25 dark:bg-blue-400/22 dark:text-blue-200 dark:hover:bg-blue-400/30'
        : 'bg-blue-500/12 text-blue-700 hover:bg-blue-500/20 dark:bg-blue-400/20 dark:text-blue-300 dark:hover:bg-blue-400/28'
      : 'bg-foreground/7 text-foreground/80 hover:bg-foreground/13 hover:text-foreground dark:bg-white/10 dark:text-foreground/80 dark:hover:bg-white/16 dark:hover:text-foreground'

  const label = busy
    ? t('mail:verificationCopying')
    : copied
      ? `${t('mail:verificationCopiedShort')} ${code.code}`
      : t('mail:verificationCopyCode', { code: code.code })
  const tip = copied ? t('mail:verificationCopiedShort') : t('mail:verificationCopy')

  const button = (
    <button
      type="button"
      data-row-action
      data-slot="email-verification-chip"
      data-armed={armed ? '' : undefined}
      data-copied={copied ? '' : undefined}
      data-tone={tone}
      aria-label={label}
      aria-disabled={busy || undefined}
      onMouseDown={(event) => {
        // Keep pointer clicks from leaving sticky :focus-within on an unopened row.
        event.preventDefault()
      }}
      onClick={(event) => {
        event.stopPropagation()
        if (busy) return
        void verification.copy(emailId, code.recognitionId)
      }}
      className={cn(
        CHIP_BASE_CLASS,
        'cursor-pointer transition-colors outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring aria-disabled:cursor-default aria-disabled:opacity-60',
        !armed && 'pointer-events-none',
        toneClass,
        className,
      )}
    >
      <HugeiconsIcon icon={copied ? Tick02Icon : Copy01Icon} aria-hidden="true" className="size-3 shrink-0" />
      <span>{code.code}</span>
    </button>
  )

  return (
    <Tooltip>
      <TooltipTrigger render={button} />
      <TooltipContent>{tip}</TooltipContent>
    </Tooltip>
  )
}
