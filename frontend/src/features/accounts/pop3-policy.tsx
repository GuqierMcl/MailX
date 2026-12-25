import { useState } from 'react'
import { Button } from '@/components/ui/button'
import { Field } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { SettingsGroup, SettingsRow, SETTINGS_CARD_CLASS } from '@/features/settings/settings-layout'
import type { Account, ConnectionConfig, ConnectionInput, LeaveOnServerPolicy, Pop3Connection, RouteConfig, RouteInput } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'

/** The route a saved account already uses, sent back unchanged so a policy save never moves its traffic. */
function routeInput(route: RouteConfig): RouteInput {
  if (route.kind !== 'custom') return { kind: route.kind }
  return {
    kind: 'custom',
    proxyKind: route.proxyKind,
    host: route.host,
    port: route.port,
    dns: route.dns,
    imageProxyDns: route.imageProxyDns,
    confirmImageProxyDns: false,
    authentication: route.authentication
      ? { username: route.authentication.username, password: { action: 'keep' } }
      : null,
  }
}

/**
 * What a POP3 account leaves on the server, and the one-time choice to settle
 * its history as read. The delete choice is the user's, so a server without
 * UIDL may still delete; when it does, the warning explains why that is a risk
 * rather than hiding the option.
 *
 * "Keep forever" and "delete on the server when I delete here" contradict each
 * other, so the second switch is off and unavailable while the first says the
 * server keeps everything, and that combination is never submitted.
 */
export function Pop3PolicyFields({ client, account, disabled, onSaved }: {
  client: MailxClient
  account: Account
  disabled: boolean
  onSaved: (account: Account) => void
}) {
  if (!('pop3' in account)) return null
  return (
    <Pop3PolicyEditor
      client={client}
      account={account}
      pop3={account.pop3}
      smtp={'smtp' in account ? account.smtp : undefined}
      disabled={disabled}
      onSaved={onSaved}
    />
  )
}

function Pop3PolicyEditor({ client, account, pop3, smtp, disabled, onSaved }: {
  client: MailxClient
  account: Account
  pop3: Pop3Connection
  smtp: ConnectionConfig | undefined
  disabled: boolean
  onSaved: (account: Account) => void
}) {
  const [policy, setPolicy] = useState<LeaveOnServerPolicy>(pop3.leaveOnServer)
  const [days, setDays] = useState(String(pop3.leaveOnServerDays ?? 30))
  const [deleteLocally, setDeleteLocally] = useState(pop3.deleteOnServerWhenDeletedLocally)
  const [markHistoryRead, setMarkHistoryRead] = useState(pop3.markHistoryReadOnFirstSync)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(null)

  const dayCount = Number(days)
  const validDays = Number.isInteger(dayCount) && dayCount >= 1 && dayCount <= 3650
  // Keeping every copy means a local delete has no server copy to remove, so
  // the two switches cannot both be on. `mirror` is what would be submitted;
  // `deletes` is what makes the warnings apply, and a deleting policy alone is
  // enough for that.
  const keepsEveryCopy = policy === 'keepForever'
  const mirror = !keepsEveryCopy && deleteLocally
  // The stored combination may still say "delete with the local copy" beside a
  // keep-forever policy from before this rule; it is normalized to `false`
  // here, so comparing against the effective value keeps the row clean.
  const savedMirror = !keepsEveryCopy && pop3.deleteOnServerWhenDeletedLocally
  const deletes = !keepsEveryCopy
  const dirty = policy !== pop3.leaveOnServer
    || mirror !== savedMirror
    || (policy === 'deleteAfterDays' && dayCount !== (pop3.leaveOnServerDays ?? 30))
    || markHistoryRead !== pop3.markHistoryReadOnFirstSync
  // A server that never reported UIDL support cannot name a message reliably
  // between sessions; say so before the choice takes effect.
  const fingerprint = pop3.supportsUidl === false
  // The first-sync option has one chance; once a round has finished, turning
  // it on cannot do anything and the row says so instead of pretending.
  const firstSyncDone = pop3.initialSyncCompletedAt != null

  async function save() {
    if (saving || !dirty || (policy === 'deleteAfterDays' && !validDays)) return
    setSaving(true)
    setError(null)
    const endpoint = {
      host: pop3.host,
      port: pop3.port,
      tls: pop3.tls,
      username: pop3.username,
      ...(pop3.trustedCertificate ? { trustedCertificate: pop3.trustedCertificate } : {}),
    }
    const connection: ConnectionInput = {
      emailAddress: account.emailAddress,
      providerId: account.providerId,
      backend: 'pop3',
      pop3: {
        ...endpoint,
        leaveOnServer: policy,
        ...(policy === 'deleteAfterDays' ? { leaveOnServerDays: dayCount } : {}),
        deleteOnServerWhenDeletedLocally: mirror,
        markHistoryReadOnFirstSync: markHistoryRead,
      },
      ...(smtp ? { smtp } : {}),
      authentication: { kind: 'password', mode: 'pop3', password: { action: 'keep' }, smtpPassword: smtp ? { action: 'keep' } : null },
      route: routeInput(account.route),
    }
    try {
      const saved = await client.updateConnection({ accountId: account.id, expectedRevision: account.revision, connection })
      onSaved(saved)
      toast.success(t('accounts:pop3PolicySaved'))
    } catch (cause) {
      setError(clientFailure(cause))
    } finally {
      setSaving(false)
    }
  }

  return (
    <>
      <SettingsGroup title={t('accounts:pop3LeaveOnServer')}>
        <SettingsRow
          label={t('accounts:pop3LeaveOnServerLabel')}
          description={t('accounts:pop3LeaveOnServerHint')}
          htmlFor="pop3.leaveOnServer"
          wideControl
        >
          <div className="flex min-w-0 gap-2">
            <Select items={POLICY_LABELS(dayCount)} value={policy} onValueChange={(value) => value && setPolicy(value as LeaveOnServerPolicy)}>
              <SelectTrigger id="pop3.leaveOnServer" className="w-full min-w-0"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="keepForever">{t('accounts:pop3KeepForever')}</SelectItem>
                <SelectItem value="deleteAfterFetch">{t('accounts:pop3DeleteAfterFetch')}</SelectItem>
                <SelectItem value="deleteAfterDays">{t('accounts:pop3DeleteInDays', { days: dayCount })}</SelectItem>
              </SelectContent>
            </Select>
            {policy === 'deleteAfterDays' && (
              <Input
                aria-label={t('accounts:pop3LeaveOnServerDays')}
                inputMode="numeric"
                value={days}
                onChange={(event) => setDays(event.target.value)}
                className="h-7 w-20 shrink-0"
              />
            )}
          </div>
        </SettingsRow>
        <SettingsRow
          label={t('accounts:pop3DeleteLocalMirror')}
          description={t(keepsEveryCopy ? 'accounts:pop3DeleteLocalMirrorKeepForeverHint' : 'accounts:pop3DeleteLocalMirrorHint')}
          htmlFor="pop3.deleteLocally"
        >
          <Switch id="pop3.deleteLocally" checked={mirror} disabled={keepsEveryCopy} onCheckedChange={setDeleteLocally} />
        </SettingsRow>
        {fingerprint && deletes && (
          <Field data-settings-row="">
            <p className="text-xs leading-relaxed text-destructive">{t('accounts:pop3DeleteWithoutUidlWarning')}</p>
          </Field>
        )}
        {!fingerprint && deletes && (
          <Field data-settings-row="">
            <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:pop3DeleteRisk')}</p>
          </Field>
        )}
      </SettingsGroup>
      <SettingsGroup title={t('accounts:pop3FirstSyncTitle')} description={t('accounts:pop3FirstSyncHint')}>
        <SettingsRow
          label={t('accounts:pop3MarkHistoryRead')}
          description={t(firstSyncDone ? 'accounts:pop3MarkHistoryReadSpent' : 'accounts:pop3MarkHistoryReadHint')}
          htmlFor="pop3.markHistoryRead"
        >
          <Switch id="pop3.markHistoryRead" checked={markHistoryRead} disabled={firstSyncDone} onCheckedChange={setMarkHistoryRead} />
        </SettingsRow>
      </SettingsGroup>
      {/* One save covers both groups above, so it sits after them rather than
          inside either one. */}
      <section className={cn(SETTINGS_CARD_CLASS, 'px-4')}>
        <div className="settings-group-body">
          {error && <Field data-settings-row=""><p className="text-xs text-destructive">{errorText(error)}</p></Field>}
          <SettingsRow label={t('accounts:saveSettings')} description={policy === 'deleteAfterDays' && !validDays ? t('accounts:pop3LeaveOnServerDaysInvalid') : undefined}>
            <Button variant="outline" size="sm" disabled={disabled || saving || !dirty || (policy === 'deleteAfterDays' && !validDays)} onClick={() => void save()}>
              {t(saving ? 'accounts:savingEllipsis' : 'accounts:saveSettings')}
            </Button>
          </SettingsRow>
        </div>
      </section>
    </>
  )
}

function POLICY_LABELS(days: number): Record<string, string> {
  return {
    keepForever: t('accounts:pop3KeepForever'),
    deleteAfterFetch: t('accounts:pop3DeleteAfterFetch'),
    deleteAfterDays: t('accounts:pop3DeleteInDays', { days }),
  }
}
