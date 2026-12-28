import { useId, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import {
  WebAuthApiError, type InstanceSettings, type McpUpdate, type RemoteMcp, type RemoteMcpInput,
} from '@/features/web-auth/auth-api'
import { authErrorKey } from '@/features/web-auth/auth-errors'
import { SettingsGroup, SettingsRow, SettingsSegmentedControl } from './settings-layout'

function validationMessage(field: string | null) {
  switch (field) {
    case 'mcpOrigin': return 'webMcp.needOrigin'
    case 'mcpOidc': return 'webMcp.needOidc'
    case 'dcrAllowedHosts': return 'webMcp.invalidHosts'
    case 'introspectionClientId': return 'webMcp.invalidId'
    case 'introspectionSecret': return 'webMcp.invalidSecret'
    default: return 'webMcp.invalidMode'
  }
}

function exactHost(host: string) {
  if (/[\s*,/\\?#@]/.test(host)) return false
  // Allow IPv6 with or without brackets, but never a host and port.
  if (!host.includes(':')) return true
  const literal = host.startsWith('[') ? host : '[' + host + ']'
  return literal.endsWith(']') && URL.canParse('http://' + literal)
}

export function WebMcpSettings({ settings, draft, disabled, saving, save, onEdit, onSaved, onConflict, onNavigate }: {
  settings: InstanceSettings
  draft?: RemoteMcp
  disabled: boolean
  saving: boolean
  save: (input: McpUpdate['input']) => Promise<InstanceSettings>
  onEdit: (draft?: RemoteMcp) => void
  onSaved: (revision: number) => void
  onConflict: () => void
  onNavigate?: (section: 'mcp') => void
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  const { remoteMcp: current, access, oidc, revision } = settings
  const value = draft ?? current
  const [secret, setSecret] = useState('')
  const [needsReplacement, setNeedsReplacement] = useState(false)
  const [error, setError] = useState<ReturnType<typeof validationMessage | typeof authErrorKey> | null>(null)
  const [savedRevision, setSavedRevision] = useState<number | null>(null)
  const storedId = current.mode === 'external_oidc' ? current.introspectionClientId : null
  const canKeep = value.mode === 'external_oidc' && !!storedId && value.introspectionClientId === storedId && !needsReplacement
  const prerequisite = !access.publicOrigin ? 'webMcp.needOrigin'
    : value.mode === 'external_oidc' && !oidc?.verified ? 'webMcp.needOidc' : null

  function edit(next?: RemoteMcp) {
    setError(null)
    setSavedRevision(null)
    onEdit(next)
  }

  function changeMode(mode: RemoteMcp['mode']) {
    setSecret('')
    setNeedsReplacement(false)
    if (mode === current.mode) return edit()
    if (mode === 'builtin') return edit({ mode, dcrAllowedHosts: null })
    if (mode === 'external_oidc') return edit({ mode, introspectionClientId: null })
    edit({ mode })
  }

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (disabled || !draft || (prerequisite && draft.mode !== 'disabled')) return
    let remoteMcp: RemoteMcpInput
    if (draft.mode === 'builtin') {
      const hosts = draft.dcrAllowedHosts?.map(host => host.trim()).filter(Boolean) ?? null
      if (hosts && (!hosts.length || !hosts.every(exactHost))) return setError('webMcp.invalidHosts')
      remoteMcp = { mode: draft.mode, dcrAllowedHosts: hosts }
    } else if (draft.mode === 'external_oidc') {
      const clientId = draft.introspectionClientId?.trim() ?? null
      if (clientId === '' || clientId === oidc?.clientId) return setError('webMcp.invalidId')
      if (clientId && !secret && !canKeep) return setError('webMcp.invalidSecret')
      remoteMcp = {
        mode: draft.mode, introspectionClientId: clientId,
        introspectionSecret: secret ? { action: 'replace', value: secret } : { action: clientId ? 'keep' : 'clear' },
      }
    } else {
      remoteMcp = draft
    }
    // Retrying a new secret requires entering it again.
    setNeedsReplacement(!!secret)
    setSecret('')
    setError(null)
    try {
      const saved = await save({ revision, remoteMcp })
      setNeedsReplacement(false)
      setSavedRevision(saved.revision)
      onSaved(saved.revision)
    } catch (cause) {
      if (cause instanceof WebAuthApiError && cause.code === 'revision_conflict') return onConflict()
      setError(cause instanceof WebAuthApiError && cause.code === 'validation'
        ? validationMessage(cause.field) : authErrorKey(cause, 'security'))
    }
  }

  return (
    <form onSubmit={submit} autoComplete="off" className="min-w-0">
      <SettingsGroup title={t('webRemoteMcpCapability')} description={t('webMcp.hint')} anchor="server.remoteMcp">
        <SettingsRow wideControl label={t('webMcp.mode')}>
          <SettingsSegmentedControl ariaLabel={t('webMcp.mode')} value={value.mode}
            disabled={disabled} onChange={changeMode} options={[
              { value: 'disabled', label: t('webMcp.disabled') },
              { value: 'builtin', label: t('webMcp.builtin') },
              { value: 'external_oidc', label: t('webMcp.external_oidc') },
            ]} />
        </SettingsRow>
        {prerequisite && <p data-settings-notice="" className="text-xs/relaxed text-muted-foreground">{t(prerequisite)}</p>}
        {!prerequisite && value.mode === 'builtin' && (
          <>
            <SettingsRow label={t('webMcpDcrCapability')} htmlFor={id + '-dcr'}>
              <Switch id={id + '-dcr'} disabled={disabled} checked={value.dcrAllowedHosts !== null}
                onCheckedChange={enabled => {
                  const saved = current.mode === 'builtin' ? current.dcrAllowedHosts : null
                  edit({ mode: 'builtin', dcrAllowedHosts: enabled ? saved ?? [] : null })
                }} />
            </SettingsRow>
            {value.dcrAllowedHosts && (
              <SettingsRow stack label={t('webMcpDcrHosts')} htmlFor={id + '-hosts'} description={t('webMcp.hostsHint')}>
                <Textarea id={id + '-hosts'} rows={2} spellCheck={false} disabled={disabled} aria-invalid={error === 'webMcp.invalidHosts'}
                  value={value.dcrAllowedHosts.join('\n')}
                  onChange={event => edit({ mode: 'builtin', dcrAllowedHosts: event.target.value.split('\n') })} />
              </SettingsRow>
            )}
          </>
        )}
        {!prerequisite && value.mode === 'external_oidc' && (
          <>
            <p data-settings-notice="" className="text-xs/relaxed select-text wrap-anywhere text-muted-foreground">
              {t('webMcp.externalHint', { resource: access.publicOrigin + '/mcp' })}
            </p>
            <SettingsRow label={t('webMcp.introspection')} htmlFor={id + '-introspection'} description={t('webMcp.introspectionHint')}>
              <Switch id={id + '-introspection'} disabled={disabled} checked={value.introspectionClientId !== null}
                onCheckedChange={enabled => {
                  setSecret('')
                  edit({ mode: 'external_oidc', introspectionClientId: enabled ? storedId ?? '' : null })
                }} />
            </SettingsRow>
            {value.introspectionClientId !== null && (
              <>
                <SettingsRow stack label={t('webMcp.clientId')} htmlFor={id + '-client'}
                  description={<span id={id + '-client-hint'}>{t('webMcp.clientHint')}</span>}>
                  <Input id={id + '-client'} aria-describedby={id + '-client-hint'} disabled={disabled} autoComplete="off" spellCheck={false}
                    aria-invalid={error === 'webMcp.invalidId'} value={value.introspectionClientId}
                    onChange={event => {
                      setSecret('')
                      edit({ mode: 'external_oidc', introspectionClientId: event.target.value })
                    }} />
                </SettingsRow>
                <SettingsRow stack label={t('webMcp.introspectionLabel')} htmlFor={id + '-secret'}
                  description={t(canKeep ? 'webOidc.keepSecret' : 'webMcp.secretHint')}>
                  <Input id={id + '-secret'} type="password" autoComplete="new-password" value={secret}
                    disabled={disabled} aria-invalid={error === 'webMcp.invalidSecret'}
                    onChange={event => { setSecret(event.target.value); edit(value) }} />
                </SettingsRow>
              </>
            )}
          </>
        )}
        {current.mode === 'builtin' && value.mode !== current.mode && (
          <p role="note" className="text-xs/relaxed text-amber-700 dark:text-amber-400">{t('webMcp.reauthorize')}</p>
        )}
        {error && <ErrorNotice message={t(error)} />}
        <div className="flex flex-wrap items-center justify-between gap-2">
          {onNavigate && <Button type="button" size="sm" variant="outline" disabled={disabled || !!draft}
            onClick={() => onNavigate('mcp')}>{t('webManageRemoteMcp')}</Button>}
          {savedRevision === revision && <span role="status" className="text-xs text-muted-foreground">{t('webServer.saved')}</span>}
          <div className="ml-auto flex flex-wrap gap-2">
            {draft && <Button type="button" size="sm" variant="outline" disabled={disabled}
              onClick={() => changeMode(current.mode)}>{t('closeCancel')}</Button>}
            <Button type="submit" size="sm" disabled={disabled || !draft || (!!prerequisite && value.mode !== 'disabled')}>
              {t(saving ? 'webServer.saving' : 'webMcp.save')}
            </Button>
          </div>
        </div>
      </SettingsGroup>
    </form>
  )
}
