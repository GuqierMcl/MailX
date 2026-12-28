import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'
import { displayName } from '@/features/mail/format'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import type { VerificationCodes } from '@/features/mail/use-verification-codes'
import { relativeTime } from '../relative-time'
import type { NowRenderEnv, ShownCode } from './types'

/**
 * One code the shared recognizer confirmed. Clicking the code itself goes
 * through the shared copy flow: the host writes the clipboard, the
 * move-to-Trash setting applies and the notices match the list and reader.
 */
export function CodeRow({ code, language, now, verification, onOpenEmail }: { code: ShownCode; language: string; now: number; verification: VerificationCodes; onOpenEmail: NowRenderEnv['actions']['onOpenEmail'] }) {
  const contactDirectory = useContactDirectory()
  const resolvedFrom = withContactName(contactDirectory, code.from)
  const { ready } = code
  const shown = ready.code
  const busy = verification.busy(code.emailId)
  const copied = verification.copied(code.emailId, ready.recognitionId)
  const label = busy ? t('mail:verificationCopying') : copied ? t('mail:verificationCopiedShort') : t('now:copyCode', { code: shown })
  const tip = busy ? t('mail:verificationCopying') : copied ? t('mail:verificationCopiedShort') : t('mail:verificationCopy')
  const copyButton = (
    <button
      type="button"
      data-slot="now-verification-code"
      data-copied={copied ? '' : undefined}
      aria-label={label}
      aria-disabled={busy || undefined}
      onClick={() => {
        if (busy) return
        void verification.copy(code.emailId, ready.recognitionId)
      }}
      className={cn(
        'group inline-flex shrink-0 cursor-pointer select-none items-center gap-2.5 rounded-xl px-3 py-1.5 transition-[background-color,color,scale] duration-150 ease-out outline-none focus-visible:ring-2 focus-visible:ring-ring active:scale-[0.98] aria-disabled:cursor-default aria-disabled:opacity-60 motion-reduce:transition-none motion-reduce:active:scale-100',
        copied
          ? 'bg-emerald-500/14 text-emerald-700 hover:bg-emerald-500/20 dark:bg-emerald-400/20 dark:text-emerald-300 dark:hover:bg-emerald-400/28'
          : 'bg-background/75 text-foreground hover:bg-background dark:bg-white/8 dark:hover:bg-white/14',
      )}
    >
      <span className="-mr-[0.18em] font-mono text-2xl font-semibold tracking-[0.18em] tabular-nums">
        {shown}
      </span>
      <HugeiconsIcon
        icon={copied ? Tick02Icon : Copy01Icon}
        aria-hidden="true"
        className={cn(
          'size-4 shrink-0 transition-colors',
          copied ? 'text-current' : 'text-muted-foreground group-hover:text-foreground',
        )}
      />
    </button>
  )
  return (
    <li className="flex items-center gap-3 rounded-lg px-1.5 py-1.5">
      <Tooltip>
        <TooltipTrigger render={copyButton} />
        <TooltipContent>{tip}</TooltipContent>
      </Tooltip>
      <div className="min-w-0 flex-1 text-sm">
        <button
          type="button"
          className="max-w-full truncate rounded-sm text-left font-medium outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          onClick={() => onOpenEmail({ id: code.emailId, accountId: code.accountId })}
        >
          {displayName(resolvedFrom)}
        </button>
        <p className="text-xs text-muted-foreground">{relativeTime(code.receivedAt, language, now)}</p>
      </div>
    </li>
  )
}
