import { useId, useLayoutEffect, useRef, useState, type FormEvent, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, ComputerIcon, SmartPhone01Icon, Tablet01Icon, HelpCircleIcon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { FieldGroup } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { SETTINGS_CARD_CLASS, SettingsRow } from '@/features/settings/settings-layout'
import { cn } from '@/lib/utils'
import { renameSession, type BrowserSession } from './auth-api'
import { deviceName } from './session-format'
import { CopyLoginIp } from './copy-login-ip'
import type { useActiveSessions } from './use-active-sessions'
import { useSessionWrite } from './use-session-write'
import type { WebSession } from './web-instance-security-context'

const INITIAL_SESSION_COUNT = 5

export function SessionTarget({ item }: { item: BrowserSession }) {
  const { t, i18n } = useTranslation('settings')
  return <span className="block break-words select-text [overflow-wrap:anywhere]">
    {item.label && <strong className="block">{item.label}</strong>}
    {deviceName(item, t('webNotRecorded'))} · {item.loginIp || t('webNotRecorded')}
    <span className="block">{t('webLastSeen')} · {new Date(item.lastSeenAt * 1000).toLocaleString(i18n.language)}</span>
  </span>
}

function Rename({ item, ended, close, refresh }: {
  item: BrowserSession; ended: boolean; close: () => void; refresh: () => void
}) {
  const { t } = useTranslation(['settings', 'common'])
  const [label, setLabel] = useState(item.label ?? '')
  const { run, busy, error } = useSessionWrite(refresh)
  const unavailable = !busy && (ended || error === 'webSessionUnavailable')
  const tooLong = [...label.trim()].length > 32
  function save(event: FormEvent) {
    event.preventDefault()
    if (unavailable || tooLong) return
    void run(signal => renameSession(item.id, label.trim(), signal), close)
  }
  return <Dialog open onOpenChange={open => { if (!open && !busy) close() }}>
    <DialogContent className="sm:max-w-md" showCloseButton={!busy && !unavailable}>
      <DialogHeader>
        <DialogTitle>{t('webEditSession')}</DialogTitle>
        <DialogDescription><SessionTarget item={item} /></DialogDescription>
      </DialogHeader>
      <form className="flex flex-col gap-3" onSubmit={save}>
        <Input aria-label={t('webSessionLabel')} value={label} disabled={busy} readOnly={unavailable} aria-invalid={tooLong}
          onChange={event => setLabel(event.target.value)} />
        {unavailable ? <p role="status" className="text-xs">{t('webRenameEnded')}</p>
          : <p className={tooLong ? 'text-xs text-destructive' : 'text-xs text-muted-foreground'}>{t('webLabelHint')}</p>}
        {!unavailable && error && <ErrorNotice message={t(error)} />}
        <div className="flex justify-end gap-2">
          <Button type="button" disabled={busy} variant="outline" onClick={close}>{unavailable ? t('common:close') : t('webSessionCancel')}</Button>
          <Button type="submit" disabled={busy || tooLong || unavailable}>{t('webSessionSave')}</Button>
        </div>
      </form>
    </DialogContent>
  </Dialog>
}

function BrowserRow({ item, session, edit, revoke, now, ref }: {
  now: number; item: BrowserSession; session: WebSession; edit: () => void; revoke?: () => void
  ref?: Ref<HTMLDivElement>
}) {
  const { t, i18n } = useTranslation('settings')
  const [expanded, setExpanded] = useState(false)
  const detailsId = useId()
  const icon = item.deviceType === 'phone' ? SmartPhone01Icon : item.deviceType === 'tablet' ? Tablet01Icon
    : item.deviceType === 'desktop' ? ComputerIcon : HelpCircleIcon
  const device = deviceName(item, t('webNotRecorded'))
  const format = (seconds: number) => new Date(seconds * 1000).toLocaleString(i18n.language)
  const minutes = Math.max(0, Math.floor((now / 1000 - item.lastSeenAt) / 60))
  const recent = new Intl.RelativeTimeFormat(i18n.language, { numeric: 'auto' })
  const deadline = item.current ? session.expiresAt : item.expiresAt
  const lastSeen = minutes < 60 ? recent.format(-minutes, 'minute')
    : minutes < 1440 ? recent.format(-Math.floor(minutes / 60), 'hour') : format(item.lastSeenAt)
  return <div data-settings-row="" role="group" aria-label={item.label || device}
    ref={ref} tabIndex={ref ? -1 : undefined}
    className="grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2 gap-y-0.5 wrap-anywhere @md/field-group:gap-y-1">
    <div className="flex min-w-0 items-center gap-1.5 text-sm font-medium @md/field-group:gap-2">
      <HugeiconsIcon icon={icon} className="size-4 shrink-0" aria-hidden />
      <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
        <span className="select-text">{item.label || device}</span>
        {item.current && <Badge variant="secondary">{t('webCurrentSession')}</Badge>}
      </div>
    </div>
    <Button type="button" variant="ghost" size="sm" className="-my-1 h-8 @md/field-group:hidden"
      aria-expanded={expanded} aria-controls={detailsId} onClick={() => setExpanded(!expanded)}>
      {expanded ? t('webSessionCollapse') : t('webSessionDetails')}
      <HugeiconsIcon icon={ArrowDown01Icon} className={expanded ? 'rotate-180' : ''} aria-hidden />
    </Button>
    <div className="col-span-full grid min-w-0 gap-y-0.5 text-xs/normal text-muted-foreground select-text @md/field-group:leading-relaxed">
      <div>{item.label && <>{device} · </>}{item.loginMethod === 'oidc' ? session.oidcProviderName || 'OIDC' : t('webLocalPassword')}</div>
      <div className="grid items-start gap-x-3 @md/field-group:grid-cols-2">
        <div className="flex items-center gap-1">
          <span>{t('webSessionIP')} · {item.loginIp || t('webNotRecorded')}</span>
          <CopyLoginIp ip={item.loginIp} />
        </div>
        <span title={format(item.lastSeenAt)}>{t('webLastSeen')} · {lastSeen}</span>
      </div>
      <div id={detailsId} className={cn('gap-x-3 @md/field-group:grid @md/field-group:grid-cols-2', expanded ? 'grid' : 'hidden')}>
        <span>{t('webSignedInAt')} · <time dateTime={new Date(item.loginAt * 1000).toISOString()}>{format(item.loginAt)}</time></span>
        {deadline != null && <span>{t('webSessionExpires')} · <time dateTime={new Date(deadline * 1000).toISOString()}>{format(deadline)}</time></span>}
      </div>
    </div>
    <div className="col-span-full mt-1 flex flex-wrap gap-2 @md/field-group:col-start-2 @md/field-group:row-start-1 @md/field-group:mt-0">
      <Button size="sm" className="h-7 @md/field-group:h-6" variant="outline" onClick={edit}>{t('webEditSession')}</Button>
      {revoke && <Button size="sm" className="h-7 @md/field-group:h-6" variant="outline" onClick={revoke}>{t('webRevokeOne')}</Button>}
    </div>
  </div>
}

export function ActiveSessions({ session, onRevoke, revoked, list, onRefresh }: {
  session: WebSession; onRevoke: (item?: BrowserSession) => void; revoked: number | null
  list: ReturnType<typeof useActiveSessions>; onRefresh: () => void
}) {
  const { t, i18n } = useTranslation('settings')
  const titleId = useId()
  const listId = useId()
  const firstExtra = useRef<HTMLDivElement>(null)
  const toggle = useRef<HTMLButtonElement>(null)
  const [showAll, setShowAll] = useState(false)
  const { now, items, others, error } = list
  // Keep expiry, the header count and bulk sign-out scoped to the full list.
  const remaining = items.length - INITIAL_SESSION_COUNT
  const visibleItems = showAll ? items : items.slice(0, INITIAL_SESSION_COUNT)
  const current = visibleItems.find(item => item.current)
  if (showAll && remaining <= 0) setShowAll(false)
  useLayoutEffect(() => {
    // The toggle moves below the extra rows. Keep keyboard navigation at the first new row.
    const target = showAll ? firstExtra.current : toggle.current
    target?.focus({ preventScroll: true })
    target?.scrollIntoView?.({ block: 'nearest' })
  }, [showAll])
  const [editing, setEditing] = useState<BrowserSession | null>(null)
  const deadline = session.expiresAt == null ? null : new Date(session.expiresAt * 1000)
  return <section aria-labelledby={titleId} className="@container/sessions">
    <header data-settings-anchor="webAccount.otherSessions" className="mb-2.5 space-y-1 px-1">
      <div className="flex flex-col items-start gap-2 @md/sessions:flex-row @md/sessions:items-center @md/sessions:justify-between">
        <div className="flex items-center gap-2">
          <h3 id={titleId} className="text-sm font-medium text-muted-foreground">{t('webActiveSessions')}</h3>
          {items.length > 0 && <Badge variant="secondary">{items.length}</Badge>}
        </div>
        <div className="flex flex-wrap gap-2">
          <Button type="button" size="sm" variant="ghost" onClick={onRefresh}>{t('webRefreshList')}</Button>
          {(others > 0 || error) && <Button type="button" size="sm" variant="outline" onClick={() => onRevoke()}>{t('webRevokeOthers')}</Button>}
        </div>
      </div>
      <p className="text-xs leading-relaxed text-muted-foreground">{t('webSessionHelp')}</p>
      {revoked != null && <p className="text-xs" role="status">{t('webSessionsRevoked', { count: revoked })}</p>}
    </header>
    <div className={cn(SETTINGS_CARD_CLASS, 'px-4')}>
      <FieldGroup id={listId} className="settings-group-body gap-0">
        {error && <ErrorNotice message={t('webSessionLoadError')} />}
        <div data-settings-row="" data-settings-anchor="webAccount.currentSession">
          {current ? <BrowserRow key={current.id} now={now} session={session} item={current} edit={() => setEditing(current)} />
            : deadline ? <SettingsRow label={t('webSessionExpires')}>
              <time dateTime={deadline.toISOString()}>{deadline.toLocaleString(i18n.language)}</time>
            </SettingsRow> : <SettingsRow label={t('webCurrentSession')} />}
        </div>
        {visibleItems.map((item, index) => !item.current && <BrowserRow key={item.id} now={now} session={session} item={item}
          ref={index === INITIAL_SESSION_COUNT ? firstExtra : undefined}
          edit={() => setEditing(item)} revoke={() => onRevoke(item)} />)}
      </FieldGroup>
      {remaining > 0 && <Button ref={toggle} type="button" variant="link"
        className="h-11 w-full gap-1.5 border-0 text-muted-foreground hover:text-foreground focus-visible:text-foreground focus-visible:underline focus-visible:ring-0"
        aria-expanded={showAll} aria-controls={listId} onClick={() => setShowAll(!showAll)}>
        <HugeiconsIcon icon={ArrowDown01Icon} className={showAll ? 'rotate-180' : ''} aria-hidden />
        {showAll ? t('webCollapseSessions') : t('webShowMoreSessions', { count: remaining })}
      </Button>}
    </div>
    {editing && <Rename item={editing} ended={!items.some(item => item.id === editing.id)}
      close={() => setEditing(null)} refresh={onRefresh} />}
  </section>
}
