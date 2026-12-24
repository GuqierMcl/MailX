import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Clock01Icon, MailReply01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import type { EmailSummary, WeekStartsOn } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { formatScheduledTime } from '@/features/mail/format'
import { SnoozePopover } from '@/features/mail/snooze-picker'
import { WatchReplyPopover } from '@/features/composer/watch-reply-menu'
import { t } from '@/i18n'

type ReaderReminderBannerProps = {
  summary: EmailSummary
  weekStartsOn?: WeekStartsOn
  busy?: boolean
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  onAcknowledgeSnooze?: (email: EmailSummary) => void
  onWatchReply?: (email: EmailSummary, until: Date) => void
  onUnwatchReply?: (email: EmailSummary) => void
  onFollowUp?: (email: EmailSummary) => void
}

function daysSince(iso: string): number {
  const ms = Date.parse(iso)
  if (Number.isNaN(ms)) return 0
  return Math.max(0, Math.floor((Date.now() - ms) / 86_400_000))
}

/**
 * Calm inline status strip shown inside the Reader message card for due or
 * upcoming reminders. Replaces silent auto-acknowledge on open so the user can
 * explicitly act, reschedule, or dismiss.
 */
export function ReaderReminderBanner({
  summary,
  weekStartsOn = 'monday',
  busy = false,
  onSnooze,
  onUnsnooze,
  onAcknowledgeSnooze,
  onWatchReply,
  onUnwatchReply,
  onFollowUp,
}: ReaderReminderBannerProps) {
  useTranslation()

  if (summary.snoozePending) {
    return (
      <div
        data-slot="reader-reminder-banner"
        data-kind="snooze-due"
        className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:bg-amber-400/12 dark:text-amber-200"
      >
        <span className="flex min-w-0 items-center gap-1.5 font-medium">
          <HugeiconsIcon icon={Clock01Icon} className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400" aria-hidden="true" />
          <span>{t('mail:readerSnoozeDueBanner')}</span>
        </span>
        <div className="flex shrink-0 items-center gap-1">
          {onSnooze && (
            <SnoozePopover
              weekStartsOn={weekStartsOn}
              disabled={busy}
              onPick={(until) => onSnooze(summary, until)}
              trigger={(
                <Button type="button" size="xs" variant="ghost" disabled={busy}>
                  {t('mail:reminderSnoozeAgain')}
                </Button>
              )}
            />
          )}
          {onAcknowledgeSnooze && (
            <Button
              type="button"
              size="xs"
              variant="secondary"
              disabled={busy}
              onClick={() => onAcknowledgeSnooze(summary)}
            >
              <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />
              <span>{t('mail:reminderAcknowledge')}</span>
            </Button>
          )}
        </div>
      </div>
    )
  }

  if (summary.watchReplyPending) {
    const days = daysSince(summary.receivedAt)
    const label = days >= 1
      ? t('mail:readerWatchReplyOverdueDays', { days })
      : t('mail:readerWatchReplyOverdue')
    return (
      <div
        data-slot="reader-reminder-banner"
        data-kind="watch-reply-due"
        className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:bg-amber-400/12 dark:text-amber-200"
      >
        <span className="flex min-w-0 items-center gap-1.5 font-medium">
          <HugeiconsIcon icon={MailReply01Icon} className="size-3.5 shrink-0 text-amber-600 dark:text-amber-400" aria-hidden="true" />
          <span>{label}</span>
        </span>
        <div className="flex shrink-0 items-center gap-1">
          {onFollowUp && (
            <Button
              type="button"
              size="xs"
              variant="secondary"
              disabled={busy}
              onClick={() => onFollowUp(summary)}
            >
              {t('mail:watchReplyFollowUpCompose')}
            </Button>
          )}
          {onWatchReply && (
            <WatchReplyPopover
              weekStartsOn={weekStartsOn}
              disabled={busy}
              onPick={(until) => onWatchReply(summary, until)}
            >
              <Button type="button" size="xs" variant="ghost" disabled={busy}>
                {t('mail:reminderSnoozeAgain')}
              </Button>
            </WatchReplyPopover>
          )}
          {onUnwatchReply && (
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={busy}
              onClick={() => onUnwatchReply(summary)}
            >
              <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />
              <span>{t('mail:watchReplyEnd')}</span>
            </Button>
          )}
        </div>
      </div>
    )
  }

  if (summary.watchReplyUntil) {
    const formatted = formatScheduledTime(new Date(summary.watchReplyUntil))
    return (
      <div
        data-slot="reader-reminder-banner"
        data-kind="watch-reply-active"
        className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted px-3 py-2 text-xs text-foreground"
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <HugeiconsIcon icon={MailReply01Icon} className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
          <span>{t('mail:readerWatchReplyActiveBanner', { time: formatted })}</span>
        </span>
        <div className="flex shrink-0 items-center gap-1">
          {onWatchReply && (
            <WatchReplyPopover
              currentUntil={summary.watchReplyUntil}
              weekStartsOn={weekStartsOn}
              disabled={busy}
              onPick={(until) => onWatchReply(summary, until)}
              onClear={onUnwatchReply ? () => onUnwatchReply(summary) : undefined}
            >
              <Button type="button" size="xs" variant="ghost" disabled={busy}>
                {t('mail:changeReminderTime')}
              </Button>
            </WatchReplyPopover>
          )}
          {onUnwatchReply && (
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={busy}
              onClick={() => onUnwatchReply(summary)}
            >
              {t('mail:watchReplyCancel')}
            </Button>
          )}
        </div>
      </div>
    )
  }

  if (summary.snoozedUntil) {
    const formatted = formatScheduledTime(new Date(summary.snoozedUntil))
    return (
      <div
        data-slot="reader-reminder-banner"
        data-kind="snooze-active"
        className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted px-3 py-2 text-xs text-foreground"
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <HugeiconsIcon icon={Clock01Icon} className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
          <span>{t('mail:snoozedUntil', { time: formatted })}</span>
        </span>
        <div className="flex shrink-0 items-center gap-1">
          {onSnooze && (
            <SnoozePopover
              currentUntil={summary.snoozedUntil}
              weekStartsOn={weekStartsOn}
              disabled={busy}
              onPick={(until) => onSnooze(summary, until)}
              onUnsnooze={onUnsnooze ? () => onUnsnooze(summary) : undefined}
              trigger={(
                <Button type="button" size="xs" variant="ghost" disabled={busy}>
                  {t('mail:changeReminderTime')}
                </Button>
              )}
            />
          )}
          {onUnsnooze && (
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={busy}
              onClick={() => onUnsnooze(summary)}
            >
              {t('mail:unsnooze')}
            </Button>
          )}
        </div>
      </div>
    )
  }

  return null
}
