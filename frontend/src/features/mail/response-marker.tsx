import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { MailForwardIcon, ReplyIcon } from './mail-action-icons'

/**
 * Low-saturation replied / forwarded indicator used at the start of list
 * subject rows, in collapsed conversation rows, and in compact reader headers.
 * - Replied (including replied + forwarded): muted violet `↩`
 * - Forwarded only: muted warm orange `↪`
 */
export function ResponseMarker({
  isReplied = false,
  isForwarded = false,
  className,
}: {
  isReplied?: boolean
  isForwarded?: boolean
  className?: string
}) {
  useTranslation()
  if (!isReplied && !isForwarded) return null

  const both = isReplied && isForwarded
  const state = both ? 'replied-forwarded' : isReplied ? 'replied' : 'forwarded'
  const label = both
    ? t('mail:repliedAndForwarded')
    : isReplied
      ? t('mail:replied')
      : t('mail:forwarded')
  const tip = both
    ? t('mail:repliedAndForwardedTip')
    : isReplied
      ? t('mail:repliedTip')
      : t('mail:forwardedTip')
  const icon = isReplied ? ReplyIcon : MailForwardIcon
  const colorClass = isReplied
    ? 'text-violet-600/75 dark:text-violet-400/75'
    : 'text-orange-600/75 dark:text-orange-400/75'

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            role="img"
            aria-label={label}
            data-response-state={state}
            className={cn('inline-flex shrink-0 items-center justify-center', colorClass, className)}
          />
        }
      >
        <HugeiconsIcon
          icon={icon}
          aria-hidden="true"
          className="size-3.5"
        />
      </TooltipTrigger>
      <TooltipContent>{tip}</TooltipContent>
    </Tooltip>
  )
}
