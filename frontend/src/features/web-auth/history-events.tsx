import { useTranslation } from 'react-i18next'
import { useLocalDate } from '@/features/mail/use-local-date'
import type { LoginEvent } from './auth-api'
import { CopyLoginIp } from './copy-login-ip'
import { deviceName } from './session-format'

const reasons = {
  owner_registered: 'webHistoryRegistered', local_login: 'webHistorySuccess', oidc_login: 'webHistorySuccess',
  credentials: 'webHistoryCredentials', factor: 'webHistoryFactor', oidc: 'webHistoryOidc',
  limited: 'webHistoryLimited', logout: 'webHistoryLogout', revoked: 'webHistoryRevoked',
  batch: 'webHistoryBatch', replaced: 'webHistoryReplaced', binding: 'webHistoryBinding',
  password_changed: 'webHistoryPassword', totp_enabled: 'webHistoryEnabled', totp_disabled: 'webHistoryDisabled',
  reset: 'webHistoryReset', expired: 'webHistoryExpired',
} as const

const eventColor = {
  success: 'text-foreground', failure: 'text-destructive',
  limited: 'text-amber-800 dark:text-amber-300', ended: 'text-muted-foreground',
}

function HistoryRow({ event, highlighted }: { event: LoginEvent; highlighted: boolean }) {
  const { t, i18n } = useTranslation('settings')
  const time = (at: number) => new Date(at * 1000).toLocaleTimeString(i18n.language)
  const reason = reasons[event.reason as keyof typeof reasons]
  const ip = event.loginIp === '*' ? t('webHistoryOther') : event.loginIp || t('webNotRecorded')
  return <li tabIndex={-1} className="px-2 py-2.5 text-sm wrap-anywhere select-text aria-current:bg-muted focus-visible:outline-offset-[-2px]"
    aria-current={highlighted ? 'true' : undefined}>
    <div className="flex flex-wrap items-center gap-x-2">
      <strong className={eventColor[event.kind]}>{t(reason ?? 'webNotRecorded')}
        {event.count > 1 && <>
          <span aria-hidden className="ml-1 inline-block tabular-nums">×{event.count}</span>
          <span className="sr-only"> {t('webHistoryCount', { total: event.count })}</span>
        </>}
      </strong>
      <span className="ml-auto text-xs tabular-nums">
        {event.firstAt !== event.at && <>{time(event.firstAt)} – </>}{time(event.at)}
      </span>
    </div>
    <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
      <span>{event.label && <>{event.label} · </>}{deviceName(event, t('webHistoryUnknownDevice'))}
        {' · '}{event.loginMethod === 'oidc' ? 'OIDC' : t('webLocalPassword')}</span>
      <span className="ml-auto flex min-h-5 min-w-0 items-center gap-1 tabular-nums">
        <span>{event.kind === 'ended' && event.loginIp && event.loginIp !== '*' && <>{t('webHistoryOriginalIp')} · </>}{ip}</span>
        <CopyLoginIp ip={event.loginIp} />
      </span>
    </div>
  </li>
}

export function HistoryEvents({ events, hasMore, highlight }: { events: LoginEvent[]; hasMore: boolean; highlight?: string }) {
  const { t, i18n } = useTranslation('settings')
  const today = useLocalDate()
  const yesterday = new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1)
  function heading(day: Date) {
    const date = day.toLocaleDateString(i18n.language, { month: 'long', day: 'numeric' })
    if (day.toDateString() === today.toDateString()) return t('webHistoryToday', { date })
    if (day.toDateString() === yesterday.toDateString()) return t('webHistoryYesterday', { date })
    return day.toLocaleDateString(i18n.language, { dateStyle: 'long' })
  }
  // Group after pagination so a day spanning two pages has only one sticky heading.
  const groups = new Map<string, LoginEvent[]>()
  for (const event of events) {
    const key = new Date(event.at * 1000).toDateString()
    const rows = groups.get(key)
    if (rows) rows.push(event)
    else groups.set(key, [event])
  }
  const onlyToday = !hasMore && groups.size === 1 && groups.has(today.toDateString())
  return Array.from(groups, ([key, rows]) => <section key={key} className="last-of-type:border-b">
    {!onlyToday && <h3 className="sticky top-0 z-10 flex min-h-8 items-center gap-3 bg-popover text-center text-xs font-semibold text-foreground/80
      before:h-px before:flex-1 before:bg-foreground/20 after:h-px after:flex-1 after:bg-foreground/20">
      {heading(new Date(rows[0].at * 1000))}
    </h3>}
    <ul className="divide-y">{rows.map(event => <HistoryRow key={event.id} event={event} highlighted={event.id === highlight} />)}</ul>
  </section>)
}
