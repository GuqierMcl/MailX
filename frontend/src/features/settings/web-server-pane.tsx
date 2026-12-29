import { useEffect, useId, useState, type ComponentProps, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { useTranslation } from 'react-i18next'
import { FailureBoundary } from '@/components/failure-boundary'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { ExportSettingsSummary } from '@/features/attachment-export/export-summary'
import type { ExportNavigation } from './use-export-navigation'
import { useExportControls } from '@/features/attachment-export/save-settings'
import { webTransport } from '@/lib/host/env'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { leaveAccessConfirmation, parseAccessOrigin } from '@/features/web-auth/access-confirmation'
import { oidcBindingReturn } from '@/features/web-auth/oidc-binding'
import { AccessSettings, PendingAccessSettings } from './web-access-settings'
import { WebMcpSettings } from './web-mcp-settings'
import { WebOidcSettings } from './web-oidc-settings'
import { startupReason } from '@/features/startup/web-startup-reason'
import { WebAuthApiError, type InstanceAccess, type InstanceNetwork, type InstanceSettings, type InstanceUpdate, type RemoteMcp } from '@/features/web-auth/auth-api'
import { authErrorKey } from '@/features/web-auth/auth-errors'
import { useInstanceSettings, useSaveInstanceSettings } from './instance-settings'
import { SettingsGroup, SettingsPage, SettingsRow } from './settings-layout'

type ServerProps = { onNavigate?: (section: 'mcp') => void; onEnter?: () => void }

type ExportProps = { exportsNav: ExportNavigation; client: MailxClient } | { exportsNav?: never; client?: never }

export function WebServerPane({ exportsNav, client, ...props }: ServerProps & ExportProps) {
  if (!webTransport || !exportsNav || props.onEnter) return <ServerOverview {...props} />
  return <ServerWithExports navigation={exportsNav} client={client} {...props} />
}

function ServerWithExports({ navigation, client, ...props }: ServerProps & { navigation: ExportNavigation; client: MailxClient }) {
  const { t } = useTranslation('settings')
  const [slot, setSlot] = useState<HTMLDivElement | null>(null)
  const detail = !!navigation.page
  return <>
    {/* Keep the server form outside the export boundary so a retry never resets its drafts. */}
    <div hidden={detail} className="min-h-full">
      <ServerOverview {...props} summary={<div className="contents" ref={setSlot} />} />
    </div>
    <FailureBoundary key={navigation.session} area="app" onFailure={reportFailureTo(client)} resetKey={detail} fallback={retry => {
      const notice = <ErrorNotice layout={detail ? 'centered' : 'inline'} message={t('exports.viewFailed')}
        detail={detail && t('exports.refreshHint')} actionLabel={t('retry')} onAction={retry} />
      return detail ? <div className="flex h-full min-h-0 flex-col p-6">{notice}</div> : slot && createPortal(notice, slot)
    }}>
      <ExportViews slot={slot} navigation={navigation} />
    </FailureBoundary>
  </>
}

function ExportViews({ slot, navigation }: { slot: HTMLDivElement | null; navigation: ExportNavigation }) {
  const controls = useExportControls()
  return <>
    {slot && createPortal(<ExportSettingsSummary controls={controls} open={navigation.open} />, slot)}
    {navigation.page && <ExportDetail controls={controls} page={navigation.page} navigate={navigation.setPage} contentRef={navigation.contentRef} />}
  </>
}

type ExportPageComponent = typeof import('@/features/attachment-export/export-settings')['ExportSettingsPage']

// Import only on entry. The browser reuses a successful module and the existing
// failure boundary can retry a failed download without discarding the server form.
function ExportDetail(props: ComponentProps<ExportPageComponent>) {
  const { t } = useTranslation('settings')
  const [view, setView] = useState<{ Page: ExportPageComponent } | { error: unknown }>()
  useEffect(() => {
    let active = true
    void import('@/features/attachment-export/export-settings').then(
      module => { if (active) setView({ Page: module.ExportSettingsPage }) },
      error => { if (active) setView({ error }) },
    )
    return () => { active = false }
  }, [])
  if (!view) return <Delayed><p role="status" className="p-6 text-sm text-muted-foreground">{t('exports.loading')}</p></Delayed>
  if ('error' in view) throw view.error
  return <view.Page {...props} />
}

function ServerDetails({ settings }: { settings: InstanceSettings }) {
  const { t } = useTranslation(['settings', 'common'])
  const { startup } = settings
  const status = startup.state === 'ready' ? t('webServer.ready')
    : startup.state === 'failed' ? t('common:webStartupFailed') : t('common:webStartupLoading')
  return (
    <SettingsGroup title={t('webServer.runtime')} anchor="server.runtime">
      <SettingsRow label={t('webServer.mail')} description={startup.state === 'failed' && startupReason(startup)}>
        <span className="text-sm" role="status">{status}</span>
      </SettingsRow>
      <SettingsRow label={t('version')}><span className="text-sm select-text">{settings.version}</span></SettingsRow>
      <SettingsRow label={t('webServer.key')}>
        <span className="text-sm">{t(settings.externalMasterKey ? 'webServer.externalKey' : 'webServer.managedKey')}</span>
      </SettingsRow>
      <SettingsRow label={t('webServer.body')} description={settings.bodyOrigin && (
        <span className="select-text wrap-anywhere">{settings.bodyOrigin}</span>
      )}>
        <span className="text-sm">{t(settings.bodyOrigin ? 'webServer.separate' : 'webServer.sandbox')}</span>
      </SettingsRow>
    </SettingsGroup>
  )
}

function NetworkSettings({ value, disabled, invalid, onChange, children }: {
  value: InstanceNetwork
  disabled: boolean
  invalid: boolean
  onChange: (next: InstanceNetwork) => void
  children: ReactNode
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  return (
    <SettingsGroup title={t('webServer.network')} description={t('webServer.networkHint')}>
      <SettingsRow stack label={t('webPrivateOutboundHosts')} htmlFor={id} description={t('webServer.privateHostsHint')}>
        <Textarea id={id} disabled={disabled} spellCheck={false} rows={2} aria-invalid={invalid}
          value={value.allowedPrivateHosts.join('\n')}
          onChange={event => onChange({ ...value, allowedPrivateHosts: event.target.value.split('\n') })} />
      </SettingsRow>
      <SettingsRow label={t('webPrivateOutboundCapability')} htmlFor={id + '-private'} description={t('webServer.privateHint')} anchor="server.privateOutbound">
        <Switch id={id + '-private'} disabled={disabled} checked={value.allowPrivateOutbound}
          onCheckedChange={allowPrivateOutbound => onChange({ ...value, allowPrivateOutbound })} />
      </SettingsRow>
      <SettingsRow label={t('webCustomProxiesCapability')} htmlFor={id + '-custom'} description={t('webServer.customHint')} anchor="server.customProxies">
        <Switch id={id + '-custom'} disabled={disabled} checked={value.allowCustomProxies}
          onCheckedChange={allowCustomProxies => onChange({ ...value, allowCustomProxies })} />
      </SettingsRow>
      {children}
    </SettingsGroup>
  )
}

type Drafts = {
  revision?: number
  oidc?: 'bind' | 'unbind'
  mcp?: RemoteMcp
  access?: InstanceAccess
  network?: InstanceNetwork
  updates?: boolean
}

function lines(values: string[]) {
  return values.map(value => value.trim()).filter(Boolean)
}

function validationMessage(field: string | null) {
  switch (field) {
    case 'publicOrigin': return 'webServer.invalidOrigin'
    case 'additionalOrigins': return 'webServer.invalidAdditional'
    case 'trustedProxies': return 'webServer.invalidProxies'
    case 'allowedPrivateHosts': return 'webServer.invalidHosts'
    case 'confirmationOrigin': return 'webServer.loginRequired'
    case 'access': return 'webServer.invalidAccess'
    default: return 'webValidationFailed'
  }
}

function ServerOverview({ onNavigate, onEnter, summary }: ServerProps & { summary?: ReactNode }) {
  const { t } = useTranslation(['settings', 'common'])
  const id = useId()
  const query = useInstanceSettings()
  const { save, saveOidc, saveMcp, savingMcp, saving } = useSaveInstanceSettings()
  const [directConflict, setDirectConflict] = useState(false)
  const [reloadKey, setReloadKey] = useState(0)
  const [draft, setDraft] = useState<Drafts>({})
  const [invalidOrigin, setInvalidOrigin] = useState<string | null>(null)
  const [expired, setExpired] = useState(false)
  const settings = query.data
  const reload = async () => {
    const result = await query.refetch()
    if (result.isSuccess) {
      setDraft({})
      setDirectConflict(false)
      setReloadKey(value => value + 1)
      setInvalidOrigin(null)
      save.reset()
    }
  }
  if (!settings) {
    if (query.isError) return (
      <ErrorNotice layout="centered" message={t('webServer.readFailed')} actionLabel={t('retry')}
        onAction={() => void reload()} actionDisabled={query.isFetching} />
    )
    return <p role="status" className="m-auto p-6 text-sm text-muted-foreground">{t('common:loading')}</p>
  }

  const { revision, pendingAccess, access, bodyOrigin, allowPrivateOutbound, allowedPrivateHosts, allowCustomProxies } = settings
  const network = { allowPrivateOutbound, allowedPrivateHosts, allowCustomProxies }
  const error = save.error instanceof WebAuthApiError ? save.error : null
  const field = error?.code === 'validation' ? error.field : null
  const dirty = !!draft.access || !!draft.network || draft.updates !== undefined
  const conflict = ((dirty || !!draft.oidc || !!draft.mcp) && draft.revision !== revision) || directConflict || error?.code === 'revision_conflict'
  const editingMcp = draft.mcp && (draft.mcp.mode !== 'external_oidc' || settings.oidc?.verified)
  const disabled = saving || conflict || query.isError
  const busy = disabled || query.isFetching
  const command = save.variables?.command
  const saved = save.isSuccess && save.data.revision === revision
  const reloadNotice = query.isError || conflict || field === 'access' ? (
    <ErrorNotice message={t(query.isError ? 'webServer.readFailed' : conflict ? 'webServer.conflict' : 'webServer.invalidAccess')}
      actionLabel={t('common:reload')} onAction={() => void reload()} actionDisabled={saving || query.isFetching} />
  ) : null
  const saveError = field ? t(validationMessage(field)) : error && error.code !== 'internal'
    ? t(authErrorKey(error)) : t('webServer.saveFailed')
  const failure = !reloadNotice && save.isError && <ErrorNotice message={saveError} />

  function edit(changes: Drafts) {
    save.reset()
    setDraft({ ...draft, ...changes, revision })
  }

  function submit(update: InstanceUpdate) {
    if (busy) return
    save.mutate(update, {
      onError: (failure) => {
        if (update.command === 'instance_confirm_access' && failure instanceof WebAuthApiError &&
          (failure.code === 'transport' || failure.code === 'request_failed')) {
          void query.refetch()
        }
      },
      onSuccess: (next) => {
        // Only this tab's successful write can advance the baseline of its other drafts.
        const remaining = { ...draft, revision: next.revision }
        if (update.command === 'instance_update_network') delete remaining.network
        else if (update.command === 'instance_update_settings') delete remaining.updates
        else {
          delete remaining.access
          if (update.command !== 'instance_begin_access') leaveAccessConfirmation()
          setExpired(false)
        }
        setDraft(remaining)
      },
    })
  }

  function beginAccess() {
    if (!draft.access || pendingAccess) return
    const publicOrigin = draft.access.publicOrigin.trim()
    const additionalOrigins = lines(draft.access.additionalOrigins)
    const valid = (origin: string) => {
      const parsed = parseAccessOrigin(origin)
      return parsed && parsed.origin !== bodyOrigin
    }
    if (publicOrigin && !valid(publicOrigin)) return setInvalidOrigin('publicOrigin')
    if (additionalOrigins.some(origin => !publicOrigin || !valid(origin))) return setInvalidOrigin('additionalOrigins')
    const trustedProxies = lines(draft.access.trustedProxies)
    submit({ command: 'instance_begin_access', input: { revision, access: { publicOrigin, additionalOrigins, trustedProxies } } })
  }

  function actions(target: InstanceUpdate['command'], label: string, changed: boolean, onClick: () => void) {
    const active = command === target
    return (
      <div className="flex flex-col gap-3 pb-4">
        {active && failure}
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span role="status" className="text-xs text-muted-foreground">
            {active && saved && t('webServer.saved')}
          </span>
          <Button size="sm" focusableWhenDisabled={active && (save.isPending || save.isSuccess)}
            disabled={!changed || busy} onClick={onClick}>
            {active && save.isPending ? t('webServer.saving') : label}
          </Button>
        </div>
      </div>
    )
  }

  const pendingResult = saved && (command === 'instance_confirm_access' || command === 'instance_cancel_access')
  const pendingAction = (action: 'instance_confirm_access' | 'instance_cancel_access') => {
    if (pendingAccess) submit({ command: action, input: { revision, id: pendingAccess.id } })
  }
  const verification = pendingAccess ? (
    <PendingAccessSettings key={pendingAccess.id + '/' + pendingAccess.remainingMs} pending={pendingAccess} disabled={busy}
      originChanged={pendingAccess.access.publicOrigin !== access.publicOrigin}
      focusLink={saved && command === 'instance_begin_access'}
      needsLogin={field === 'confirmationOrigin'}
      onExpire={() => { setExpired(true); void query.refetch() }}
      onConfirm={() => pendingAction('instance_confirm_access')}
      onCancel={() => pendingAction('instance_cancel_access')}>
      {(command === 'instance_confirm_access' || command === 'instance_cancel_access') && failure}
    </PendingAccessSettings>
  ) : pendingResult || expired || onEnter ? (
    <p role="status" className="text-sm font-medium">
      {pendingResult ? t(command === 'instance_confirm_access' ? 'webServer.confirmedNotice' : 'webServer.cancelled')
        : t(expired ? 'webServer.expired' : 'webServer.noPending')}
    </p>
  ) : null
  // Recover the entry point even when the confirmation response was lost
  // or another tab has already saved a later revision.
  const canEnter = !pendingAccess && !query.isError && !query.isFetching
    && (!access.publicOrigin || [access.publicOrigin, ...access.additionalOrigins].includes(window.location.origin))
  if (onEnter) return (
    <section className="flex flex-col gap-4">
      <h1 className="text-lg font-semibold">{t('webServer.origins')}</h1>
      {verification}
      {reloadNotice}
      {canEnter && (
        <Button className="self-start" onClick={() => { leaveAccessConfirmation(); onEnter() }}>{t('webServer.openWorkbench')}</Button>
      )}
    </section>
  )
  return (
    <SettingsPage footer={reloadNotice}>
      {verification}
      <ServerDetails settings={settings} />
      {summary}
      <AccessSettings confirmed={access} draft={draft.access} pending={!!pendingAccess} disabled={disabled}
        invalidField={invalidOrigin ?? field} onChange={next => {
          setInvalidOrigin(null)
          const changed = next.publicOrigin !== access.publicOrigin
            || next.additionalOrigins.join('\n') !== access.additionalOrigins.join('\n')
            || next.trustedProxies.join('\n') !== access.trustedProxies.join('\n')
          edit({ access: changed ? next : undefined })
        }}>
        {invalidOrigin && <ErrorNotice message={t(validationMessage(invalidOrigin))} />}
        {actions('instance_begin_access', t('webServer.begin'), !!draft.access && !pendingAccess, beginAccess)}
      </AccessSettings>
      <WebOidcSettings key={'oidc-' + reloadKey} settings={settings} disabled={busy} otherEdits={dirty || !!editingMcp}
        action={draft.oidc} onEdit={oidc => edit({ oidc })} save={saveOidc} returned={oidcBindingReturn()}
        onSaved={nextRevision => {
          save.reset()
          // An external draft belongs to the identity that was verified when editing began.
          const resetMcp = nextRevision !== revision && draft.mcp?.mode === 'external_oidc'
          setDraft({ ...draft, oidc: undefined, mcp: resetMcp ? undefined : draft.mcp, revision: nextRevision })
        }}
        onConflict={() => setDirectConflict(true)} refresh={() => void query.refetch()} />
      <WebMcpSettings key={JSON.stringify(['mcp', reloadKey, access.publicOrigin, settings.oidc?.issuer, settings.oidc?.subject])}
        settings={settings} draft={draft.mcp} disabled={busy}
        saving={savingMcp} save={saveMcp} onEdit={mcp => edit({ mcp })} onNavigate={onNavigate}
        onSaved={nextRevision => {
          save.reset()
          setDraft({ ...draft, mcp: undefined, revision: nextRevision })
        }}
        onConflict={() => setDirectConflict(true)} />
      <NetworkSettings value={draft.network ?? network} disabled={disabled} invalid={field === 'allowedPrivateHosts'}
        onChange={next => {
          const changed = next.allowPrivateOutbound !== allowPrivateOutbound || next.allowCustomProxies !== allowCustomProxies
            || next.allowedPrivateHosts.join('\n') !== allowedPrivateHosts.join('\n')
          edit({ network: changed ? next : undefined })
        }}>
        {actions('instance_update_network', t('webServer.saveNetwork'), !!draft.network, () => {
          if (draft.network) submit({ command: 'instance_update_network', input: {
            ...draft.network, revision, allowedPrivateHosts: lines(draft.network.allowedPrivateHosts),
          } })
        })}
      </NetworkSettings>
      <SettingsGroup title={t('webServer.updates')}>
        <SettingsRow label={t('webServer.check')} htmlFor={id} description={t('webServer.checkHint')} anchor="server.updates">
          <Switch id={id} checked={draft.updates ?? settings.updateCheckEnabled} disabled={disabled}
            onCheckedChange={enabled => edit({ updates: enabled === settings.updateCheckEnabled ? undefined : enabled })} />
        </SettingsRow>
        {actions('instance_update_settings', t('webServer.save'), draft.updates !== undefined, () => {
          if (draft.updates !== undefined) submit({ command: 'instance_update_settings', input: { revision, updateCheckEnabled: draft.updates } })
        })}
      </SettingsGroup>
    </SettingsPage>
  )
}
