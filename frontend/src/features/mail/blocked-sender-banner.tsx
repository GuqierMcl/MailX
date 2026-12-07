import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { FlashIcon, UnavailableIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { FailureBoundary } from '@/components/failure-boundary'
import type { EmailSummary, UiArea } from '@/generated/accounts'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import type { AddressActions } from './address-popover'

export function BlockedSenderBanner({
  onUnblock,
  pending = false,
  className,
}: {
  onUnblock?: () => void
  pending?: boolean
  className?: string
}) {
  useTranslation()
  return (
    <div
      role="status"
      data-slot="blocked-sender-banner"
      className={cn(
        'mx-4 mt-1 flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/60 px-3 py-2 text-xs text-muted-foreground',
        className,
      )}
    >
      <span className="flex items-center gap-1.5 text-foreground">
        <HugeiconsIcon icon={UnavailableIcon} className="size-3.5 shrink-0 text-destructive" aria-hidden="true" />
        <span>{t('mail:blockedSenderBanner')}</span>
      </span>
      {onUnblock && (
        <Button type="button" variant="ghost" size="xs" disabled={pending} onClick={onUnblock}>
          {t('mail:unblockSender')}
        </Button>
      )}
    </div>
  )
}

export function BlockedBannerSlot({
  summary,
  actions,
  report,
  className,
}: {
  summary: EmailSummary
  actions?: AddressActions
  report?: (area: UiArea) => void
  className?: string
}) {
  if (summary.localOnly) return null
  return (
    <FailureBoundary area="contactCard" onFailure={report} resetKey={summary.id}>
      <BlockedBannerInner summary={summary} actions={actions} className={className} />
    </FailureBoundary>
  )
}

function BlockedBannerInner({ summary, actions, className }: {
  summary: EmailSummary
  actions?: AddressActions
  className?: string
}) {
  const blocked = Boolean(summary.isBlocked) || Boolean(actions?.isBlocked?.(summary.from.address))
  if (!blocked) return null
  return (
    <BlockedSenderBanner
      className={className}
      onUnblock={actions?.onUnblock ? () => actions.onUnblock!(summary.from) : undefined}
    />
  )
}

export function PrioritySenderMarker({ className }: { className?: string }) {
  useTranslation()
  const label = t('mail:prioritySender')
  return (
    <span
      data-slot="priority-sender-marker"
      aria-label={label}
      title={label}
      className={cn('inline-flex shrink-0 items-center text-amber-600/80 dark:text-amber-400/80', className)}
    >
      <HugeiconsIcon icon={FlashIcon} className="size-3.5" aria-hidden="true" />
    </span>
  )
}

export function PriorityMarkerSlot({
  summary,
  actions,
  report,
  className,
}: {
  summary: EmailSummary
  actions?: AddressActions
  report?: (area: UiArea) => void
  className?: string
}) {
  if (summary.localOnly) return null
  return (
    <FailureBoundary area="contactCard" onFailure={report} resetKey={summary.id}>
      <PriorityMarkerInner summary={summary} actions={actions} className={className} />
    </FailureBoundary>
  )
}

function PriorityMarkerInner({ summary, actions, className }: {
  summary: EmailSummary
  actions?: AddressActions
  className?: string
}) {
  const blocked = Boolean(summary.isBlocked) || Boolean(actions?.isBlocked?.(summary.from.address))
  if (blocked) return null
  const priority = Boolean(summary.isPriority) || Boolean(actions?.isPriority?.(summary.from.address))
  if (!priority) return null
  return <PrioritySenderMarker className={className} />
}
