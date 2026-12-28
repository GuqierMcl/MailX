import { useEffect, useId, useRef, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Button, buttonVariants } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { accessConfirmationUrl } from '@/features/web-auth/access-confirmation'
import type { InstanceAccess, PendingAccess } from '@/features/web-auth/auth-api'
import { usePendingCountdown } from './instance-settings'
import { SettingsGroup, SettingsRow } from './settings-layout'

function AccessSummary({ access }: { access: InstanceAccess }) {
  const { t } = useTranslation('settings')
  return (
    <dl className="grid min-w-0 gap-x-4 gap-y-1 text-xs/relaxed wrap-anywhere @md/field-group:grid-cols-[auto_1fr]">
      <dt className="text-muted-foreground">{t('webServer.publicOrigin')}</dt>
      <dd className="select-text">{access.publicOrigin || t('webServer.automatic')}</dd>
      <dt className="text-muted-foreground">{t('webServer.additionalOrigins')}</dt>
      <dd className="select-text">{access.additionalOrigins.join(', ') || t('webNoAllowedHosts')}</dd>
      <dt className="text-muted-foreground">{t('webServer.trustedProxies')}</dt>
      <dd className="select-text">{access.trustedProxies.join(', ') || t('webNoAllowedHosts')}</dd>
    </dl>
  )
}

export function AccessSettings({ confirmed, draft, pending, disabled, invalidField, onChange, children }: {
  confirmed: InstanceAccess
  draft?: InstanceAccess
  pending: boolean
  disabled: boolean
  invalidField?: string | null
  onChange: (next: InstanceAccess) => void
  children: ReactNode
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  const value = draft ?? confirmed
  return (
    <SettingsGroup title={t('webServer.origins')}>
      {(pending || draft) && (
        <div className="flex flex-col gap-2">
          <h3 className="text-sm font-medium">{t('webServer.confirmed')}</h3>
          <AccessSummary access={confirmed} />
        </div>
      )}
      {(!pending || draft) && (
        <>
          <SettingsRow stack label={t('webServer.publicOrigin')} htmlFor={id} description={t('webServer.publicHint')} anchor="server.publicOrigin">
            <Input id={id} disabled={disabled} value={value.publicOrigin} type="url" autoComplete="off"
              placeholder={t('webServer.automatic')} aria-invalid={invalidField === 'publicOrigin'}
              onChange={event => onChange({ ...value, publicOrigin: event.target.value })} />
          </SettingsRow>
          <SettingsRow stack label={t('webServer.additionalOrigins')} htmlFor={id + '-origins'} description={t('webServer.additionalHint')}>
            <Textarea id={id + '-origins'} rows={2} spellCheck={false} disabled={disabled}
              aria-invalid={invalidField === 'additionalOrigins'} value={value.additionalOrigins.join('\n')}
              onChange={event => onChange({ ...value, additionalOrigins: event.target.value.split('\n') })} />
          </SettingsRow>
          <SettingsRow stack label={t('webServer.trustedProxies')} htmlFor={id + '-proxies'} description={t('webServer.proxyHint')} anchor="server.trustedProxies">
            <Textarea id={id + '-proxies'} rows={2} spellCheck={false} disabled={disabled}
              aria-invalid={invalidField === 'trustedProxies'} value={value.trustedProxies.join('\n')}
              onChange={event => onChange({ ...value, trustedProxies: event.target.value.split('\n') })} />
          </SettingsRow>
          <p data-settings-notice="" className="text-xs/relaxed text-muted-foreground">{t('webServer.beginHint')}</p>
          {value.publicOrigin.trim() !== confirmed.publicOrigin && (
            <p data-settings-notice="" className="text-xs/relaxed font-medium">{t('webServer.originChange')}</p>
          )}
          {children}
        </>
      )}
    </SettingsGroup>
  )
}

export function PendingAccessSettings({ pending, originChanged, disabled, needsLogin, focusLink, onExpire, onConfirm, onCancel, children }: {
  pending: PendingAccess
  originChanged: boolean
  disabled: boolean
  needsLogin: boolean
  focusLink: boolean
  onExpire: () => void
  onConfirm: () => void
  onCancel: () => void
  children: ReactNode
}) {
  const { t } = useTranslation('settings')
  const target = accessConfirmationUrl(pending.confirmationOrigin)
  const canConfirm = pending.canConfirm && target?.origin === window.location.origin && !needsLogin
  const link = useRef<HTMLAnchorElement>(null)
  useEffect(() => {
    if (focusLink) link.current?.focus()
  }, [focusLink])

  const { expired, countdown } = usePendingCountdown(pending.remainingMs, onExpire)

  return (
    <SettingsGroup title={t('webServer.pending')} badge={
      <span role="timer" className="text-xs font-medium tabular-nums">{t('webServer.countdown', { time: countdown })}</span>
    }>
      <div className="flex min-w-0 flex-col gap-3">
        <AccessSummary access={pending.access} />
        <div className="flex flex-wrap gap-x-3 text-sm font-medium wrap-anywhere">
          <span>{t('webServer.confirmAt')}</span>
          <span className="select-text">{pending.confirmationOrigin}</span>
        </div>
        {originChanged && <p className="text-xs/relaxed">{t('webServer.originChange')}</p>}
        {expired ? <p role="status" className="text-sm">{t('webServer.expired')}</p> : (
          <>
            {!canConfirm && <p className="text-xs/relaxed text-muted-foreground">{t('webServer.beginHint')}</p>}
            <div className="flex flex-wrap items-center gap-2">
              {canConfirm ? (
                <Button disabled={disabled} onClick={onConfirm}>{t('webServer.confirm')}</Button>
              ) : target && (
                <a ref={link} className={buttonVariants({ className: 'h-auto min-h-7 max-w-full whitespace-normal wrap-anywhere' })}
                  href={target.href} target="_blank" rel="noopener noreferrer">{t('webServer.openConfirmation')}</a>
              )}
              <Button variant="outline" disabled={disabled} onClick={onCancel}>{t('webServer.cancel')}</Button>
            </div>
          </>
        )}
        {children}
      </div>
    </SettingsGroup>
  )
}
