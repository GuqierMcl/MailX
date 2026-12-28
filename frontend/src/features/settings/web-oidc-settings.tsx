import { useContext, useEffect, useId, useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button, buttonVariants } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import {
  oidcUrl, WebAuthApiError, type InstanceSettings, type SecretOp,
  type OidcIdentity, type OidcProvider, type OidcUpdate,
} from '@/features/web-auth/auth-api'
import { authErrorKey } from '@/features/web-auth/auth-errors'
import { LocalProofFields } from '@/features/web-auth/local-account-security'
import { dismissOidcReturn, type OidcBindingReturn } from '@/features/web-auth/oidc-binding'
import { CopyButton } from '@/features/web-auth/totp-enrollment'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { usePendingCountdown } from './instance-settings'
import { SettingsGroup, SettingsRow } from './settings-layout'

const providerFields = [
  ['issuer', 'webOidc.issuer'], ['clientId', 'webOidc.clientId'],
  ['providerName', 'webOidc.name'], ['scopes', 'webOidc.scopes'],
] as const

const defaultProvider: OidcProvider = { issuer: '', clientId: '', providerName: 'OIDC', scopes: 'openid profile email' }

type Edit = 'bind' | 'unbind'
type Submit = (update: OidcUpdate) => void

function oidcError(error: unknown) {
  if (error instanceof WebAuthApiError) {
    if (error.code === 'oidc_unavailable') return 'webOidc.unavailable'
    if (error.code === 'validation') {
      switch (error.field) {
        case 'issuer': return 'webOidc.invalidIssuer'
        case 'clientId': return 'webOidc.invalidId'
        case 'providerName': return 'webOidc.invalidName'
        case 'scopes': return 'webOidc.invalidScopes'
        case 'clientSecret': return 'webOidc.invalidSecret'
        case 'oidcOrigin': return 'webOidc.needPrimary'
        case 'oidcLocal': return 'webOidc.needLocal'
        case 'oidcBinding': return 'webOidc.expired'
      }
    }
  }
  return authErrorKey(error, 'security')
}

function Identity({ identity }: { identity: OidcIdentity }) {
  const { t } = useTranslation('settings')
  return (
    <dl className="grid min-w-0 gap-x-4 gap-y-1 text-xs/relaxed wrap-anywhere @md/field-group:grid-cols-[auto_1fr]">
      <dt className="text-muted-foreground">{t('webOidc.issuer')}</dt>
      <dd dir="ltr" className="font-mono select-text whitespace-pre-wrap">{identity.issuer}</dd>
      <dt className="text-muted-foreground">{t('webOidc.subject')}</dt>
      <dd dir="ltr" className="font-mono select-text whitespace-pre-wrap">{identity.subject}</dd>
      <dt className="text-muted-foreground">{t('webOidc.clientId')}</dt>
      <dd className="select-text">{identity.clientId}</dd>
      <dt className="text-muted-foreground">{t('webOidc.name')}</dt>
      <dd>{identity.providerName}</dd>
      <dt className="text-muted-foreground">{t('webOidc.scopes')}</dt>
      <dd>{identity.scopes}</dd>
      <dt className="text-muted-foreground">{t('webOidc.secret')}</dt>
      <dd>{t(identity.clientSecretSet ? 'webOidc.secretSet' : 'webOidc.publicClient')}</dd>
    </dl>
  )
}

function PendingIdentity({ pending, disabled, onExpire, onDecision }: {
  pending: NonNullable<InstanceSettings['pendingOidc']>
  disabled: boolean
  onExpire: () => void
  onDecision: (command: 'instance_confirm_oidc' | 'instance_cancel_oidc') => void
}) {
  const { t } = useTranslation('settings')
  const { countdown, expired } = usePendingCountdown(pending.remainingMs, onExpire)
  if (expired) return null
  return (
    <div className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-sm font-medium">{t('webOidc.pending')}</h3>
        <span role="timer" className="text-xs tabular-nums">{t('webServer.countdown', { time: countdown })}</span>
      </div>
      <Identity identity={pending} />
      <p className="text-xs/relaxed text-muted-foreground">{t('webOidc.review')}</p>
      <div className="flex flex-wrap gap-2">
        <Button disabled={disabled} onClick={() => onDecision('instance_confirm_oidc')}>{t('webOidc.confirm')}</Button>
        <Button variant="outline" disabled={disabled} onClick={() => onDecision('instance_cancel_oidc')}>{t('webOidc.cancel')}</Button>
      </div>
    </div>
  )
}

function OidcForm({ action, settings, totpEnabled, disabled, otherEdits, onSubmit, onCancel }: {
  action: Edit
  settings: InstanceSettings
  totpEnabled: boolean
  disabled: boolean
  otherEdits: boolean
  onSubmit: Submit
  onCancel: () => void
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  const { oidc, revision } = settings
  const [provider, setProvider] = useState<OidcProvider>(oidc ?? defaultProvider)
  const [secret, setSecret] = useState('')
  const [clearSecret, setClearSecret] = useState(false)
  const [needsReplacement, setNeedsReplacement] = useState(false)
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  const [invalid, setInvalid] = useState<'invalidIssuer' | 'invalidId' | 'invalidScopes' | 'invalidName' | 'invalidSecret' | null>(null)
  const binding = action === 'bind'
  const canKeep = oidc?.clientSecretSet && oidc.issuer === provider.issuer && oidc.clientId === provider.clientId
  const requireSecret = needsReplacement || (oidc?.clientSecretSet && !canKeep)

  function submit(event: FormEvent) {
    event.preventDefault()
    if (disabled || (binding && otherEdits)) return
    const proof = { password, totpCode: totpEnabled ? code.trim() : undefined }
    setInvalid(null)
    if (!binding) {
      setPassword('')
      setCode('')
      onSubmit({ command: 'instance_unbind_oidc', input: { revision, proof } })
      return
    }
    const issuer = provider.issuer.trim()
    const clientId = provider.clientId.trim()
    const providerName = provider.providerName.trim()
    const scopes = provider.scopes.trim()
    if (!oidcUrl(issuer) || issuer.includes('?')) return setInvalid('invalidIssuer')
    if (!clientId) return setInvalid('invalidId')
    if (!providerName) return setInvalid('invalidName')
    if (!scopes.split(/\s+/).includes('openid')) return setInvalid('invalidScopes')
    if (!clearSecret && requireSecret && !secret) return setInvalid('invalidSecret')
    const clientSecret: SecretOp = secret ? { action: 'replace', value: secret }
      : { action: canKeep && !clearSecret ? 'keep' : 'clear' }
    // Require an explicit choice after clearing a submitted secret.
    setNeedsReplacement(!!secret)
    setSecret('')
    setPassword('')
    setCode('')
    const config = { issuer, clientId, providerName, scopes, clientSecret }
    onSubmit({ command: 'instance_begin_oidc', input: { revision, config, proof } })
  }

  return (
    <form onSubmit={submit} className="flex min-w-0 flex-col gap-3" autoComplete="off">
      {binding && (
        <>
          {providerFields.map(([field, label]) => (
            <div key={field} className="flex flex-col gap-1.5">
              <label htmlFor={id + field} className="text-xs font-medium">{t(label)}</label>
              <Input id={id + field} required disabled={disabled} autoComplete="off" spellCheck={false}
                autoFocus={field === 'issuer'} value={provider[field]}
                onChange={event => {
                  if (field === 'issuer' || field === 'clientId') {
                    setSecret('')
                    setClearSecret(false)
                  }
                  setProvider({ ...provider, [field]: event.target.value })
                }} />
            </div>
          ))}
          <div className="flex flex-col gap-1.5">
            <label htmlFor={id} className="text-xs font-medium">{t('webOidc.secret')}</label>
            <Input id={id} type="password" autoComplete="new-password" value={secret} disabled={disabled || clearSecret}
              onChange={event => setSecret(event.target.value)} />
            {!clearSecret && (
              <p className="text-xs/relaxed text-muted-foreground">
                {t(needsReplacement ? 'webOidc.reenterSecret' : requireSecret ? 'webOidc.changeSecret' : canKeep ? 'webOidc.keepSecret' : 'webOidc.optionalSecret')}
              </p>
            )}
            {(oidc?.clientSecretSet || needsReplacement) && (
              <label className="flex items-center gap-2 text-xs">
                <Checkbox checked={clearSecret} disabled={disabled} onCheckedChange={checked => {
                  setClearSecret(checked)
                  setSecret('')
                }} />
                {t('webOidc.clearSecret')}
              </label>
            )}
          </div>
        </>
      )}
      <p className="text-xs/relaxed text-muted-foreground">{t(binding ? 'webOidc.proofHint' : 'webOidc.unbindHint')}</p>
      <LocalProofFields password={password} setPassword={setPassword} code={code} setCode={setCode}
        totpEnabled={totpEnabled} busy={disabled} />
      {invalid && <ErrorNotice message={t(`webOidc.${invalid}`)} />}
      {binding && otherEdits && <p className="text-xs/relaxed">{t('webOidc.otherEdits')}</p>}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={disabled || (binding && otherEdits)} variant={binding ? 'default' : 'destructive'}>
          {t(binding ? 'webOidc.begin' : 'webOidc.confirmUnbind')}
        </Button>
        <Button type="button" variant="outline" onClick={onCancel} disabled={disabled}>{t('closeCancel')}</Button>
      </div>
    </form>
  )
}

export function WebOidcSettings({ settings, disabled, otherEdits, action, onEdit, save, onSaved, onConflict, refresh, returned }: {
  settings: InstanceSettings
  disabled: boolean
  otherEdits: boolean
  action?: Edit
  onEdit: (action?: Edit) => void
  save: (update: OidcUpdate, signal: AbortSignal) => Promise<InstanceSettings | undefined>
  onSaved: (revision: number) => void
  onConflict: () => void
  refresh: () => void
  returned: OidcBindingReturn | null
}) {
  const { t } = useTranslation(['settings', 'common'])
  const session = useContext(WebSessionContext)
  const { oidc, pendingOidc, oidcCallbackUrl, revision } = settings
  const origin = oidcCallbackUrl && oidcUrl(oidcCallbackUrl)?.origin
  const local = session?.loginMethod === 'local'
  const primary = origin === window.location.origin
  const [error, setError] = useState<ReturnType<typeof oidcError> | null>(null)
  const [notice, setNotice] = useState<'bound' | 'removed' | 'cancelled' | null>(null)
  const [expiredId, setExpiredId] = useState<string | null>(null)
  const request = useRef<AbortController | null>(null)
  const pending = pendingOidc?.id === expiredId ? null : pendingOidc
  const section = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (returned) section.current?.focus()
  }, [returned])
  useEffect(() => () => request.current?.abort(), [])

  function edit(next?: Edit) {
    dismissOidcReturn()
    setNotice(null)
    setError(null)
    setExpiredId(null)
    onEdit(next)
  }

  async function submit(update: OidcUpdate) {
    if (disabled || !local || request.current || (update.command !== 'instance_unbind_oidc' && !primary)) return
    const controller = new AbortController()
    request.current = controller
    setError(null)
    setNotice(null)
    try {
      const saved = await save(update, controller.signal)
      if (!saved || controller.signal.aborted) return
      dismissOidcReturn()
      setExpiredId(null)
      onSaved(saved.revision)
      if (update.command === 'instance_unbind_oidc') setNotice('removed')
      else setNotice(update.command === 'instance_confirm_oidc' ? 'bound' : 'cancelled')
    } catch (cause) {
      if (controller.signal.aborted) return
      if (cause instanceof WebAuthApiError && cause.code === 'revision_conflict') {
        onConflict()
        return
      }
      const message = oidcError(cause)
      setError(message)
      if (message === 'webOidc.expired' || (message === 'webRequestFailed' && update.command !== 'instance_begin_oidc')) refresh()
    } finally {
      request.current = null
    }
  }

  if (!session) return null
  const warning = returned === 'failed' ? 'webOidc.failed' : (returned || expiredId) && !pending && !action ? 'webOidc.expired' : null
  return (
    <div ref={section} tabIndex={-1} className="min-w-0 scroll-mt-3 outline-none">
      <SettingsGroup title={t('webOidc.title')} anchor="server.oidc">
        {warning && !error && <ErrorNotice message={t(warning)} />}
        {notice && <p role="status" className="text-xs">{t(`webOidc.${notice}`)}</p>}
        {pending && primary && local && (
          <PendingIdentity key={pending.id + '/' + pending.remainingMs} pending={pending} disabled={disabled}
            onExpire={() => { setExpiredId(pending.id); refresh() }}
            onDecision={command => void submit({ command, input: { revision, id: pending.id } })} />
        )}
        {oidc ? (
          <div className="flex min-w-0 flex-col gap-2">
            <h3 className="text-sm font-medium">{t('webOidc.current')}</h3>
            {settings.remoteMcp.mode === 'external_oidc' && (
              <p className="text-xs/relaxed text-amber-700 dark:text-amber-400">{t('webMcp.identityChange')}</p>
            )}
            {!oidc.verified && <p className="text-xs/relaxed text-muted-foreground">{t('webOidc.suspended')}</p>}
            <Identity identity={oidc} />
          </div>
        ) : !pending && <p className="text-xs/relaxed text-muted-foreground">{t('webOidc.unbound')}</p>}
        {origin && oidcCallbackUrl ? (
          <SettingsRow stack label={t('webOidc.callback')} description={t('webOidc.callbackHint')}>
            <span className="min-w-0 text-xs select-text wrap-anywhere">{oidcCallbackUrl}</span>
            <CopyButton key={oidcCallbackUrl} value={oidcCallbackUrl} label={t('webOidc.copyCallback')} />
          </SettingsRow>
        ) : <p className="text-xs/relaxed text-muted-foreground">{t('webOidc.needOrigin')}</p>}
        {origin && !primary && (
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span>{t('webOidc.needPrimary')}</span>
            <a href={origin + '/'} target="_blank" rel="noopener noreferrer" className={buttonVariants({ variant: 'outline', size: 'sm' })}>
              {t('webOidc.goPrimary')}
            </a>
          </div>
        )}
        {!local ? <p className="text-xs/relaxed text-muted-foreground">{t('webOidc.needLocal')}</p> : pending && primary ? null : action ? (
          <OidcForm action={action} settings={settings} totpEnabled={session.owner.totpEnabled}
            disabled={disabled} otherEdits={otherEdits} onSubmit={submit} onCancel={() => edit()} />
        ) : (primary || oidc) && (
          <div className="flex flex-wrap gap-2">
            {primary && (
              <Button size="sm" variant="outline" disabled={disabled} onClick={() => edit('bind')}>
                {t(oidc ? 'webOidc.rebind' : 'webOidc.bind')}
              </Button>
            )}
            {oidc && (
              <Button size="sm" variant="destructive" disabled={disabled} onClick={() => edit('unbind')}>
                {t('webOidc.unbind')}
              </Button>
            )}
          </div>
        )}
        {error && <ErrorNotice message={t(error)} />}
      </SettingsGroup>
    </div>
  )
}
