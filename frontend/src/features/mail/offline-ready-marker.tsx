import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { CircleCheckIcon } from '@hugeicons/core-free-icons'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'

/** Marks a message whose complete original MIME (body and attachments) is stored on this device. */
export function OfflineReadyMarker({ className }: { className?: string }) {
  useTranslation()
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span role="img" aria-label={t('mail:offlineReady')} data-offline-ready className={cn('inline-flex shrink-0 text-emerald-600/70 dark:text-emerald-400/70', className)} />}
      >
        <HugeiconsIcon icon={CircleCheckIcon} className="size-3.5" />
      </TooltipTrigger>
      <TooltipContent>{t('mail:offlineReadyTip')}</TooltipContent>
    </Tooltip>
  )
}
