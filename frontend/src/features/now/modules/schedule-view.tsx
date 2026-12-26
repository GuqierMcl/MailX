import { HugeiconsIcon } from '@hugeicons/react'
import { Clock01Icon, MailReply01Icon, SentIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { reportFailureTo } from '@/lib/report-failure'
import { formatScheduledTime } from '@/features/mail/format'
import { canArchive } from '@/features/mail/use-archive-email'
import { canSnoozeEmail } from '@/features/mail/use-snooze-email'
import { MailRowCard, rowClass } from '../mail-row-card'
import type { NowRenderEnv } from './types'

function safeFormatTime(iso: string | null | undefined): string | null {
  if (!iso) return null
  const parsed = new Date(iso)
  if (Number.isNaN(parsed.getTime())) return null
  return formatScheduledTime(parsed)
}

export function ScheduleView({ env }: { env: NowRenderEnv }) {
  const { data, language, minute, folders, accountsById, tagsById, mailboxLabel, tagIndicator, weekStartsOn, client, mailActions, actions } = env
  const snoozes = data.snoozes
  const awakened = snoozes?.awakened ?? []
  const overdueWatches = snoozes?.overdueWatches ?? []
  const dueItems = [...awakened, ...overdueWatches]
  const activeCount = snoozes?.activeCount ?? 0
  const dueTodayCount = snoozes?.dueTodayCount ?? 0
  const nextDueLabel = safeFormatTime(snoozes?.nextDueAt)
  const activeWatchCount = snoozes?.activeWatchCount ?? 0
  const nextWatchDueLabel = safeFormatTime(snoozes?.nextWatchDueAt)
  const scheduled = data.scheduledOutbox ?? []
  const earliestScheduledLabel = safeFormatTime(scheduled[0]?.scheduledAt ?? scheduled[0]?.notBefore)
  const multiAccount = (accountsById?.size ?? 0) > 1

  return (
    <div data-slot="now-schedule" className="flex flex-col gap-1.5">
      {dueItems.length > 0 && (
        <ul data-slot="now-schedule-awakened" className="flex flex-col">
          {dueItems.map((email) => {
            const owner = multiAccount ? accountsById?.get(email.accountId) : undefined
            const canSnooze = Boolean(mailActions?.snooze) && canSnoozeEmail(email, folders)
            return (
              <li key={email.id}>
                <MailRowCard
                  email={email}
                  language={language}
                  now={minute}
                  account={owner}
                  accountColor={owner?.color ?? null}
                  accountName={owner?.displayName}
                  mailboxLabel={mailboxLabel}
                  tagIndicator={tagIndicator}
                  tagsById={tagsById}
                  weekStartsOn={weekStartsOn}
                  onReportFailure={reportFailureTo(client)}
                  unread={!email.isRead}
                  quickActions={mailActions ? {
                    onMarkRead: () => mailActions.markRead(email),
                    onToggleStar: () => mailActions.toggleStar(email),
                    onArchive: canArchive(email, folders) ? () => mailActions.archive(email) : undefined,
                    onSnooze: canSnooze ? (until) => mailActions.snooze?.(email, until) : undefined,
                    onAcknowledgeSnooze: actions.onAcknowledgeSnooze ? () => actions.onAcknowledgeSnooze?.(email.id) : undefined,
                    busy: mailActions.busy.has(email.id) || Boolean(mailActions.snoozeBusy),
                  } : undefined}
                  onOpen={actions.onOpenEmail}
                />
              </li>
            )
          })}
        </ul>
      )}
      {(activeCount > 0 || activeWatchCount > 0 || scheduled.length > 0) && (
        <ul className="flex flex-col rounded-2xl bg-muted/50 p-1.5">
          {activeCount > 0 && (
            <li>
              <button
                type="button"
                onClick={() => actions.onSelectMailbox({ kind: 'snoozed', accountId: null })}
                className={rowClass}
              >
                <HugeiconsIcon icon={Clock01Icon} className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                <span className="min-w-0 flex-1 truncate">
                  {dueTodayCount > 0
                    ? t('now:scheduleSnoozedToday', { count: dueTodayCount, total: activeCount })
                    : t('now:scheduleSnoozedCount', { count: activeCount })}
                </span>
                {nextDueLabel && (
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {t('now:scheduleNextAt', { time: nextDueLabel })}
                  </span>
                )}
              </button>
            </li>
          )}
          {activeWatchCount > 0 && (
            <li>
              <button
                type="button"
                onClick={() => actions.onSelectMailbox({ kind: 'snoozed', accountId: null })}
                className={rowClass}
              >
                <HugeiconsIcon icon={MailReply01Icon} className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                <span className="min-w-0 flex-1 truncate">
                  {t('now:scheduleWatchingCount', { count: activeWatchCount })}
                </span>
                {nextWatchDueLabel && (
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {t('now:scheduleNextAt', { time: nextWatchDueLabel })}
                  </span>
                )}
              </button>
            </li>
          )}
          {scheduled.length > 0 && (
            <li>
              <button
                type="button"
                onClick={() => actions.onSelectMailbox({ kind: 'outbox' })}
                className={rowClass}
              >
                <HugeiconsIcon icon={SentIcon} className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                <span className="min-w-0 flex-1 truncate">
                  {t('now:scheduleOutboxCount', { count: scheduled.length })}
                </span>
                {earliestScheduledLabel && (
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {t('now:scheduleNextAt', { time: earliestScheduledLabel })}
                  </span>
                )}
              </button>
            </li>
          )}
        </ul>
      )}
    </div>
  )
}
