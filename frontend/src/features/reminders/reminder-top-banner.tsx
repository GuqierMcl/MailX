import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Cancel01Icon,
  Clock01Icon,
  MailReply01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type { ReminderItem, WeekStartsOn } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { SnoozePopover } from '@/features/mail/snooze-picker'
import { t } from '@/i18n'

type ReminderTopBannerProps = {
  items: readonly ReminderItem[]
  weekStartsOn?: WeekStartsOn
  busy?: boolean
  onOpen: (item: ReminderItem) => void
  onFollowUp: (item: ReminderItem) => void
  onSnooze: (item: ReminderItem, until: Date) => void
  onDismiss: (items: readonly ReminderItem[]) => void
  onCollapse: (items: readonly ReminderItem[]) => void
  onViewAll: () => void
}

function counterpartLabel(item: ReminderItem): string {
  const base = item.counterpart.name?.trim() || item.counterpart.address.trim()
  if (!base) return ''
  return item.additionalRecipients && item.additionalRecipients > 0
    ? `${base} +${item.additionalRecipients}`
    : base
}

/**
 * Persistent top-center reminder toast floating over the main Island.
 * Never steals focus, never auto-dismisses, and never closes on outside clicks.
 * Clicking `×` collapses the banner while keeping the reminders alive in the
 * Titlebar reminder capsule until handled.
 */
export function ReminderTopBanner({
  items,
  weekStartsOn = 'monday',
  busy = false,
  onOpen,
  onFollowUp,
  onSnooze,
  onDismiss,
  onCollapse,
  onViewAll,
}: ReminderTopBannerProps) {
  useTranslation()
  if (items.length === 0) return null

  const first = items[0]
  const multi = items.length > 1
  const subject = first.subject.trim() || t('mail:noSubject')
  const person = counterpartLabel(first)
  const isWatch = first.kind === 'watchReply'

  return (
    <div
      data-slot="reminder-top-banner-viewport"
      className="pointer-events-none absolute inset-x-0 top-3 z-40 flex justify-center px-4"
    >
      <div
        role="region"
        aria-label={t('mail:remindersBannerLabel')}
        data-slot="reminder-top-banner"
        className="pointer-events-auto flex w-full max-w-xl items-center gap-3 rounded-xl bg-popover px-3.5 py-2.5 text-popover-foreground shadow-lg ring-1 ring-amber-500/30 dark:ring-amber-400/30 animate-in fade-in-0 slide-in-from-top-2 duration-200 motion-reduce:animate-none"
      >
        <span className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-amber-500/12 text-amber-700 dark:bg-amber-400/15 dark:text-amber-300">
          <HugeiconsIcon
            icon={isWatch ? MailReply01Icon : Clock01Icon}
            className="size-4"
            aria-hidden="true"
          />
        </span>

        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-amber-700 dark:text-amber-300">
            <span className="truncate">
              {multi
                ? t('mail:remindersBannerMultiTitle', { count: items.length })
                : isWatch
                  ? t('mail:watchReplyBannerTitle')
                  : t('mail:snoozeBannerTitle')}
            </span>
          </div>
          <p className="truncate text-xs text-foreground">
            {person
              ? (isWatch
                  ? t('mail:watchReplySummaryLine', { recipient: person, subject })
                  : `${person} · ${subject}`)
              : subject}
            {multi && (
              <span className="text-muted-foreground">
                {' '}
                {t('mail:remindersBannerMoreSuffix', { count: items.length - 1 })}
              </span>
            )}
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {multi ? (
            <>
              <Button
                type="button"
                size="xs"
                variant="secondary"
                disabled={busy}
                onClick={() => {
                  onCollapse(items)
                  onViewAll()
                }}
              >
                {t('mail:remindersViewAll', { count: items.length })}
              </Button>
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={busy}
                onClick={() => onDismiss(items)}
              >
                {t('mail:remindersDismissAll')}
              </Button>
            </>
          ) : (
            <>
              <Button
                type="button"
                size="xs"
                variant="secondary"
                disabled={busy}
                onClick={() => {
                  onCollapse(items)
                  if (isWatch) onFollowUp(first)
                  else onOpen(first)
                }}
              >
                {isWatch ? t('mail:watchReplyFollowUp') : t('mail:openMessage')}
              </Button>
              <SnoozePopover
                weekStartsOn={weekStartsOn}
                disabled={busy}
                onPick={(until) => onSnooze(first, until)}
                trigger={(
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    disabled={busy}
                  >
                    {t('mail:reminderSnoozeAgain')}
                  </Button>
                )}
              />
              <Button
                type="button"
                size="xs"
                variant="ghost"
                disabled={busy}
                onClick={() => onDismiss([first])}
                aria-label={isWatch ? t('mail:watchReplyEnd') : t('mail:reminderAcknowledge')}
              >
                <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />
                <span>{isWatch ? t('mail:watchReplyEnd') : t('mail:reminderAcknowledge')}</span>
              </Button>
            </>
          )}

          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  size="icon-xs"
                  variant="ghost"
                  aria-label={t('mail:remindersBannerCollapse')}
                  className="text-muted-foreground hover:text-foreground"
                  onClick={() => onCollapse(items)}
                />
              }
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" aria-hidden="true" />
            </TooltipTrigger>
            <TooltipContent side="bottom">{t('mail:remindersBannerCollapseHint')}</TooltipContent>
          </Tooltip>
        </div>
      </div>
    </div>
  )
}
