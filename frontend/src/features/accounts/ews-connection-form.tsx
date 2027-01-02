import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Account, ConnectionInput, DraftConnectionVerification, EwsSettingsDiscovery } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { FieldDescription, FieldSet } from '@/components/ui/field'
import { toast } from '@/components/ui/toast'
import { SETTINGS_CARD_CLASS, SettingsGroup, SettingsPage } from '@/features/settings/settings-layout'
import { clientFailure, MailxClientError, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { changeDraft, clearSecrets, draftToRoute, initialDraft, type AccountDraft } from './account-draft'
import { PasswordField, RouteFields, TextField } from './connection-form'
import { ConnectionVerificationReport } from './connection-verification'
import { PlaintextConfirmDialog } from './connection-security'
import { shortFingerprint } from './connection-trust'
import { failureText } from './use-connection-verification'

type Props = {
  client: MailxClient
  account: Account | null
  initialDraft?: AccountDraft
  initialError?: ClientFailure | null
  submitLabel: string
  submittingLabel: string
  onSubmit(connection: ConnectionInput, draft: AccountDraft): Promise<void | false> | void
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
  onBack?(): void
  onReload?(): void
  onVerifiedChange?(verified: boolean): void
}

type FormFailure = { operation: 'discover' | 'test' | 'save'; failure: ClientFailure }

function ewsDraft(account: Account | null): AccountDraft {
  const draft = initialDraft(account)
  const credential = account?.authentication.kind === 'ewsNtlm' ? account.authentication.credential : null
  return {
    ...draft,
    // A saved plain HTTP endpoint was confirmed when it was set up.
    ews: account && 'ews' in account
      ? { ...account.ews, manual: true, ...(account.ews.url.startsWith('http:') ? { plaintextUrl: account.ews.url } : {}) }
      : { url: '', username: '', manual: false },
    sharedPassword: { replace: !credential?.passwordConfigured, value: '' },
  }
}

function failure(field: string, message: string): never {
  throw new MailxClientError({ code: 'validation', field, message })
}

function ewsConnection(draft: AccountDraft, account: Account | null): ConnectionInput {
  const emailAddress = draft.emailAddress.trim()
  if (!/^[^\s@]+@[^\s@]+$/.test(emailAddress)) failure('emailAddress', t('accounts:invalidEmail'))
  const ews = draft.ews
  let url: URL
  try { url = new URL(ews?.url.trim() ?? '') } catch { failure('ews.url', t('accounts:ewsInvalidUrl')) }
  if (!['https:', 'http:'].includes(url.protocol) || !url.hostname || url.username || url.password || url.search || url.hash) failure('ews.url', t('accounts:ewsInvalidUrl'))
  const username = ews?.username.trim() ?? ''
  if (!username) failure('ews.username', t('accounts:ewsLoginRequired'))
  if (draft.sharedPassword.replace && !draft.sharedPassword.value) failure('sharedPassword', t('accounts:passwordRequired'))
  return {
    backend: 'ews', ews: { url: url.href, username, ...(url.protocol === 'https:' && ews?.trustedCertificate ? { trustedCertificate: ews.trustedCertificate } : {}) }, emailAddress,
    providerId: account?.providerId ?? 'exchange-self-hosted',
    authentication: { kind: 'password', mode: 'shared', password: draft.sharedPassword.replace ? { action: 'replace', value: draft.sharedPassword.value } : { action: 'keep' } },
    route: draftToRoute(draft),
  }
}

/** The plain `http` URL that still needs the user's confirmation, if any. */
function unconfirmedPlaintext(draft: AccountDraft): string | null {
  const value = draft.ews?.url.trim() ?? ''
  let url: URL
  try { url = new URL(value) } catch { return null }
  return url.protocol === 'http:' && draft.ews?.plaintextUrl !== url.href ? url.href : null
}

/** An independent EWS path. Address edits never reconfigure another protocol. */
export function EwsConnectionForm({ client, account, initialDraft: resume, initialError = null, submitLabel, submittingLabel, onSubmit, onBusyChange, onDirtyChange, onBack, onReload, onVerifiedChange }: Props) {
  useTranslation()
  const [draft, setDraft] = useState(() => resume ?? ewsDraft(account))
  const [problem, setProblem] = useState<FormFailure | null>(initialError && { operation: 'save', failure: initialError })
  const error = problem?.failure ?? null
  const [lookup, setLookup] = useState<EwsSettingsDiscovery | null>(null)
  const [finding, setFinding] = useState(false)
  const [saving, setSaving] = useState(false)
  const [report, setReport] = useState<DraftConnectionVerification | null>(null)
  const [testing, setTesting] = useState(false)
  // A test or save waiting for the user to confirm an unencrypted URL.
  const [pendingPlaintext, setPendingPlaintext] = useState<{ url: string; then: 'test' | 'save' } | null>(null)
  const seq = useRef(0)
  const alive = useRef(true)
  const test = useRef<AbortController | null>(null)
  const submission = useRef(false)
  const credential = account?.authentication.kind === 'ewsNtlm' ? account.authentication.credential : null
  const manual = draft.ews?.manual ?? false
  const oldProxyAuth = account?.route.kind === 'custom' ? account.route.authentication : null

  useEffect(() => {
    alive.current = true
    return () => { alive.current = false; seq.current += 1; test.current?.abort() }
  }, [])

  function invalidate(keepGrant = false) {
    seq.current += 1
    test.current?.abort()
    test.current = null
    setTesting(false)
    setFinding(false)
    setReport(null)
    if (!keepGrant) setLookup(null)
    setProblem(null)
    onBusyChange(false)
    onVerifiedChange?.(false)
  }
  function change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    invalidate(key === 'sharedPassword')
    setDraft((current) => changeDraft(current, key, value))
    onDirtyChange(true)
  }
  function server(key: 'url' | 'username', value: string) {
    if (!manual && key === 'username') {
      invalidate(true)
      setDraft((current) => ({ ...current, ews: { url: current.ews?.url ?? '', username: value, manual: false } }))
      onDirtyChange(true)
      return
    }
    const current = draft.ews
    const next = { url: current?.url ?? '', username: current?.username ?? '', manual, [key]: value }
    // A trusted certificate and a confirmation belong to one exact URL.
    const sameUrl = key !== 'url' || value === current?.url
    change('ews', {
      ...next,
      ...(sameUrl && current?.trustedCertificate ? { trustedCertificate: current.trustedCertificate } : {}),
      ...(current?.plaintextUrl ? { plaintextUrl: current.plaintextUrl } : {}),
    })
  }
  function untrust() {
    if (!draft.ews) return
    const rest = { ...draft.ews }
    delete rest.trustedCertificate
    change('ews', rest)
  }
  function setManual(value: boolean) {
    change('ews', { url: draft.ews?.url ?? '', username: draft.ews?.username || draft.emailAddress.trim(), manual: value })
  }
  function reportFailure(operation: FormFailure['operation'], cause: unknown) {
    setProblem({ operation, failure: clientFailure(cause) })
  }
  async function discover(grant?: EwsSettingsDiscovery) {
    if (submission.current) return
    let route
    const emailAddress = draft.emailAddress.trim()
    try {
      if (!/^[^\s@]+@[^\s@]+$/.test(emailAddress)) failure('emailAddress', t('accounts:invalidEmail'))
      route = draftToRoute(draft)
      if (grant && (!draft.sharedPassword.replace || !draft.sharedPassword.value)) failure('sharedPassword', t('accounts:passwordRequired'))
    } catch (cause) { reportFailure('discover', cause); return }
    const mine = ++seq.current
    setFinding(true)
    setProblem(null)
    onBusyChange(true)
    try {
      const result = await client.discoverEwsSettings({ emailAddress, route, targetGrant: grant?.targetGrant ?? null,
        username: grant ? draft.ews?.username.trim() || emailAddress : null,
        password: grant ? draft.sharedPassword.value : null })
      if (!alive.current || mine !== seq.current) return
      setLookup(result)
      if (result.status === 'found' && result.endpoint) {
        setDraft((current) => ({ ...current, ews: { ...result.endpoint!, manual: true } }))
      }
    } catch (cause) {
      if (alive.current && mine === seq.current) reportFailure('discover', cause)
    } finally {
      if (alive.current && mine === seq.current) { setFinding(false); onBusyChange(false) }
    }
  }
  async function testLogin(current: AccountDraft = draft) {
    if (testing || saving) return
    const plaintext = unconfirmedPlaintext(current)
    if (plaintext) { setPendingPlaintext({ url: plaintext, then: 'test' }); return }
    let connection
    try { connection = ewsConnection(current, account) } catch (cause) { reportFailure('test', cause); return }
    const controller = new AbortController()
    test.current = controller
    setTesting(true)
    setProblem(null)
    setReport(null)
    onVerifiedChange?.(false)
    try {
      const result = await client.verifyDraftConnection(connection, controller.signal)
      if (alive.current && test.current === controller && !controller.signal.aborted) {
        const passed = result.ews ? result.ews.status === 'verified' : result.imap.status === 'verified' && result.smtp.status === 'verified'
        onVerifiedChange?.(passed)
        if (passed) {
          toast.success(t('accounts:verificationPassed'), { description: t('accounts:ewsVerificationSucceeded') })
          setReport(null)
        } else {
          toast.error(t('accounts:verificationNotPassed'), { description: failureText(result.ews?.code ?? result.imap.code) })
          setReport(result)
        }
      }
    } catch (cause) {
      if (alive.current && test.current === controller && !controller.signal.aborted) {
        onVerifiedChange?.(false)
        toast.error(errorText(clientFailure(cause)))
        reportFailure('test', cause)
      }
    } finally {
      if (alive.current && test.current === controller) { test.current = null; setTesting(false) }
    }
  }
  async function save(current: AccountDraft = draft) {
    if (submission.current) return
    if (!manual) { await discover(); return }
    const plaintext = unconfirmedPlaintext(current)
    if (plaintext) { setPendingPlaintext({ url: plaintext, then: 'save' }); return }
    let connection
    try { connection = ewsConnection(current, account) } catch (cause) { reportFailure('save', cause); return }
    submission.current = true
    setProblem(null)
    setSaving(true)
    onBusyChange(true)
    test.current?.abort()
    const submitted = current
    setDraft(clearSecrets)
    try { if (await onSubmit(connection, submitted) !== false) onDirtyChange(false) }
    catch (cause) { if (alive.current) reportFailure('save', cause) }
    finally { submission.current = false; if (alive.current) { setSaving(false); onBusyChange(false) } }
  }

  const proxySecretSupplied = draft.routeKind !== 'custom' || !draft.proxyAuth || draft.proxyPassword.replace
  const canTestLogin = manual && (!account || (draft.sharedPassword.replace && proxySecretSupplied))
  const notice = error && <ErrorNotice message={errorText(error)} actionLabel={t('accounts:reloadSettings')}
    onAction={error.code === 'conflict' ? onReload : undefined} />
  return <SettingsPage footerNotice={(problem?.operation === 'save' || problem?.operation === 'test') && notice} footer={<>
    {canTestLogin ? (
      <div className="flex flex-wrap items-center gap-2">
        <Button variant="outline" disabled={testing || saving || !client.available} onClick={() => void testLogin()}>{t(testing ? 'accounts:testingLogin' : 'accounts:testLogin')}</Button>
        {testing && <Button variant="ghost" onClick={() => {
          test.current?.abort()
          test.current = null
          setTesting(false)
          toast.info(t('accounts:verificationCancelled'))
        }}>{t('accounts:cancelLoginTest')}</Button>}
      </div>
    ) : (
      <FieldDescription>{saving ? t('accounts:savingSecurely') : t('accounts:credentialsNotDisplayed')}</FieldDescription>
    )}
    <div className="flex shrink-0 gap-2">
      {onBack && <Button variant="outline" disabled={saving} onClick={onBack}>{t('accounts:back')}</Button>}
      <Button disabled={saving || finding || !client.available} onClick={() => void save()}>{saving ? submittingLabel : submitLabel}</Button>
    </div>
  </>}>
    <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1 px-4 py-3.5')}>
      <p className="text-sm font-medium">{t('accounts:ewsSetupTitle')}</p>
      <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:ewsSetupDescription')}</p>
    </div>
    <FieldSet disabled={saving} aria-label={t('accounts:emailAccountSettings')} className="gap-5">
      <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-5 p-4')}>
        <TextField id="emailAddress" label={t('accounts:emailAddress')} value={draft.emailAddress} onChange={(value) => change('emailAddress', value)} placeholder="you@company.com" inputMode="email" error={error} />
        <div className="border-t border-(--settings-divider) pt-5">
          {credential?.trust === 'needsConfirmation' && <FieldDescription role="status" className="mb-3">{t('accounts:ewsConnectionUntrusted')}</FieldDescription>}
          <PasswordField id="sharedPassword" label={t('accounts:ewsPasswordLabel')} value={draft.sharedPassword} onChange={(value) => change('sharedPassword', value)} canKeep={!!credential?.passwordConfigured} error={error} />
        </div>
      </div>
      {manual ? <SettingsGroup title={t('accounts:ewsSettingsTitle')} description={t('accounts:ewsNtlmHint')}>
        <TextField id="ews.url" label={t('accounts:ewsUrlLabel')} value={draft.ews?.url ?? ''} onChange={(value) => server('url', value)} placeholder="https://mail.example.com/EWS/Exchange.asmx" description={t('accounts:ewsUrlHint')} error={error} />
        {draft.ews?.url.trim().toLowerCase().startsWith('http:') && <p className="text-xs text-destructive">{t('accounts:ewsPlaintextWarning')}</p>}
        {draft.ews?.trustedCertificate && !draft.ews.url.trim().toLowerCase().startsWith('http:') && <div className="flex flex-wrap items-baseline gap-x-2 text-xs text-muted-foreground">
          <span>{t('accounts:trustedCertificateNote', { fingerprint: shortFingerprint(draft.ews.trustedCertificate) })}</span>
          <Button variant="link" size="sm" className="h-auto px-0 text-xs" onClick={untrust}>{t('accounts:untrustCertificate')}</Button>
        </div>}
        <TextField id="ews.username" label={t('accounts:ewsUsernameLabel')} value={draft.ews?.username ?? ''} onChange={(value) => server('username', value)} description={t('accounts:ewsUsernameHint')} error={error} />
        {!account && <div><Button variant="ghost" size="sm" className="-ml-2 w-fit" onClick={() => setManual(false)}>{t('accounts:ewsAutomaticSetup')}</Button></div>}
      </SettingsGroup> : <SettingsGroup title={t('accounts:ewsSettingsTitle')}>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" size="sm" disabled={finding || !client.available} onClick={() => void discover()}>{t(finding ? 'accounts:ewsFindingServer' : 'accounts:ewsFindServer')}</Button>
          <Button variant="ghost" size="sm" onClick={() => setManual(true)}>{t('accounts:ewsManualSetup')}</Button>
        </div>
        {problem?.operation === 'discover' && !lookup?.targetGrant && notice}
      </SettingsGroup>}
      {!manual && lookup?.targetGrant && <div className={cn(SETTINGS_CARD_CLASS, 'p-4')}>
        <TextField id="ews.username" label={t('accounts:ewsUsernameLabel')} value={draft.ews?.username || draft.emailAddress.trim()} onChange={(value) => server('username', value)} description={t('accounts:ewsUsernameHint')} error={error} />
      </div>}
      <RouteFields draft={draft} change={change} error={error} oldProxyAuth={oldProxyAuth} />
    </FieldSet>
    {finding && <p role="status" className="text-xs text-muted-foreground">{t('accounts:ewsFindingServer')}</p>}
    {lookup && <Alert role="status"><AlertTitle>{t(`accounts:ewsDiscoveryStatus${lookup.status}`)}</AlertTitle>
      {lookup.source && <AlertDescription>{t('accounts:ewsDiscoverySource', { source: lookup.source })}</AlertDescription>}
      {lookup.targetGrant && <>
        <AlertDescription>{t('accounts:ewsDiscoveryConsent', { target: lookup.source ?? '' })}</AlertDescription>
        <Button className="mt-3 w-fit" variant="outline" size="sm" disabled={finding || !client.available} onClick={() => void discover(lookup)}>{t('accounts:ewsContinueDiscovery')}</Button>
      </>}
    </Alert>}
    {problem?.operation === 'discover' && lookup?.targetGrant && notice}
    {canTestLogin && report && (
      <div role="status" aria-live="polite" className={cn(SETTINGS_CARD_CLASS, 'p-4 text-sm')}>
        <ConnectionVerificationReport report={report} client={client} providerId="exchange-self-hosted"
          hosts={{ ews: (() => { try { return new URL(draft.ews?.url.trim() ?? '').hostname } catch { return '' } })() }}
          onTrustCertificate={(_, sha256) => {
            if (!draft.ews) return
            const trusted = { ...draft, ews: { ...draft.ews, trustedCertificate: sha256 } }
            invalidate(true)
            setDraft(trusted)
            onDirtyChange(true)
            // Check again right away with the certificate trusted.
            void testLogin(trusted)
          }} />
      </div>
    )}
    <PlaintextConfirmDialog name="Exchange" open={pendingPlaintext !== null}
      onCancel={() => setPendingPlaintext(null)}
      onConfirm={() => {
        const pending = pendingPlaintext
        setPendingPlaintext(null)
        if (!pending || !draft.ews) return
        const confirmed = { ...draft, ews: { ...draft.ews, plaintextUrl: pending.url } }
        setDraft(confirmed)
        if (pending.then === 'test') void testLogin(confirmed)
        else void save(confirmed)
      }} />
  </SettingsPage>
}
