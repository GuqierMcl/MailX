import { t } from '@/i18n'
import { AiMark } from '@/features/ai/ai-mark'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { displayName } from '@/features/mail/format'
import { SenderAvatar } from '@/features/mail/sender-avatar'
import { compareWeeks } from '../activity'
import type { NowRenderEnv } from './types'

export function WeeklyView({ env }: { env: NowRenderEnv }) {
  const { data, language, contactAccountId, accountsById, excludedAiAccounts, actions } = env
  const contactDirectory = useContactDirectory()
  const activity = data.activity
  if (!activity) return null

  const last7Days = activity.days.slice(-7)
  const busiest = last7Days.reduce<(typeof last7Days)[number] | null>(
    (best, day) => (!best || day.received > best.received ? day : best),
    null,
  )
  const busiestLabel = busiest && busiest.received > 0
    ? new Intl.DateTimeFormat(language, { weekday: 'short', month: 'short', day: 'numeric' }).format(new Date(busiest.start))
    : null

  const receivedDelta = compareWeeks(activity.receivedLastWeek, activity.receivedPreviousWeek, activity.previousWeekComplete)
  const sentDelta = compareWeeks(activity.sentLastWeek, activity.sentPreviousWeek, activity.previousWeekComplete)

  const anyAiVisibleAccount = !accountsById || accountsById.size === 0
    || Array.from(accountsById.keys()).some((id) => !excludedAiAccounts?.has(id))
  const canAskAi = Boolean(actions.onAskAi && anyAiVisibleAccount)

  return (
    <div data-slot="now-weekly" className="flex flex-col gap-3 rounded-2xl bg-muted/45 px-4 py-3.5 text-sm">
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
        <div>
          <p className="text-xs text-muted-foreground">{t('now:weeklyReceived')}</p>
          <p className="mt-0.5 text-xl font-semibold tabular-nums">{activity.receivedLastWeek}</p>
          {receivedDelta.kind !== 'only' && (
            <p className="text-xs text-muted-foreground">
              {receivedDelta.kind === 'same'
                ? t('now:weeklyDeltaSame')
                : receivedDelta.kind === 'more'
                  ? t('now:weeklyDeltaMore', { diff: receivedDelta.diff })
                  : t('now:weeklyDeltaFewer', { diff: receivedDelta.diff })}
            </p>
          )}
        </div>
        <div>
          <p className="text-xs text-muted-foreground">{t('now:weeklySent')}</p>
          <p className="mt-0.5 text-xl font-semibold tabular-nums">{activity.sentLastWeek}</p>
          {sentDelta.kind !== 'only' && (
            <p className="text-xs text-muted-foreground">
              {sentDelta.kind === 'same'
                ? t('now:weeklyDeltaSame')
                : sentDelta.kind === 'more'
                  ? t('now:weeklyDeltaMore', { diff: sentDelta.diff })
                  : t('now:weeklyDeltaFewer', { diff: sentDelta.diff })}
            </p>
          )}
        </div>
        {busiestLabel && busiest && (
          <div className="col-span-2 sm:col-span-1">
            <p className="text-xs text-muted-foreground">{t('now:weeklyBusiestDay')}</p>
            <p className="mt-0.5 font-medium">{busiestLabel}</p>
            <p className="text-xs text-muted-foreground">{t('now:senderCount', { count: busiest.received })}</p>
          </div>
        )}
      </div>

      {activity.topContacts.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 text-xs">
          <span className="text-muted-foreground">{t('now:topContacts')}</span>
          {activity.topContacts.map((contact) => {
            const resolved = withContactName(contactDirectory, contact)
            return (
              <button
                key={contact.address}
                type="button"
                onClick={() => actions.onOpenContact({ address: contact.address, name: contact.name })}
                className="inline-flex items-center gap-1.5 rounded-full bg-background/70 py-0.5 pr-2.5 pl-1 text-foreground outline-none transition-colors hover:bg-background focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none"
              >
                <SenderAvatar sender={resolved} accountId={contactAccountId} size="sm" />
                <span className="max-w-32 truncate font-medium">{displayName(resolved)}</span>
                <span className="text-muted-foreground tabular-nums">{contact.count}</span>
              </button>
            )
          })}
        </div>
      )}

      {canAskAi && (
        <div>
          <button
            type="button"
            onClick={() => actions.onAskAi?.(t('now:weeklyAskAiPrompt'))}
            className="inline-flex items-center gap-1.5 rounded-full bg-background/75 px-3 py-1 text-xs font-medium text-muted-foreground outline-none transition-colors hover:bg-background hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transition-none"
          >
            <AiMark className="size-3 shrink-0" />
            <span>{t('now:weeklyAskAi')}</span>
          </button>
        </div>
      )}
    </div>
  )
}
