import { errorText, type ErrorContext } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import type { Account, AuthenticationMode, ConnectionInput, DraftConnectionVerification, TlsMode } from '@/generated/accounts'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { ErrorNotice } from '@/components/error-notice'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel, FieldSet } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { SettingsGroup, SettingsPage } from '@/features/settings/settings-layout'
import { providerCredentialText, providerEmailRequired, providerOf, type MailProvider } from './providers'
import { changeDraft, changeDraftServer, clearSecrets, draftServer, draftToConnection, initialDraft, type AccountDraft, type ConnectionDraft, type SecretDraft } from './account-draft'
import { ConnectionVerificationReport } from './connection-verification'
import { PlaintextConfirmDialog } from './connection-security'
import { shortFingerprint } from './connection-trust'

type FormProps = {
  /** The saved account whose connection is edited; `null` for a new one. */
  account: Account | null
  provider?: MailProvider
  onOpenHelp?(): Promise<void>
  /** Adds optional testing of the unsaved connection in the add-account wizard. */
  verificationClient?: MailxClient
  /** Invalidates reports when the containing wizard closes or asks to leave. */
  verificationResetKey?: string
  /** Where to resume, e.g. coming back to this step of the add-account wizard. */
  initialDraft?: AccountDraft
  /** A failure to show on arrival, e.g. a later step's save rejected this connection. */
  initialError?: ClientFailure | null
  /** Shown above the fields. */
  intro: { title: string; description: ReactNode }
  submitLabel: string
  submittingLabel: string
  /**
   * Receives the validated connection and the draft it came from (with its
   * secrets). Throw to report a failure; the form's secret inputs are cleared
   * once a submission begins either way.
   */
  onSubmit(connection: ConnectionInput, draft: AccountDraft): Promise<void> | void
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
  /** Offered after a conflict or an uncertain outcome. */
  onReload?(): void
  /** Disables submission, e.g. when no host backend is available. */
  unavailable?: boolean
  /** Adds a back button beside submit, e.g. in a wizard. */
  onBack?(): void
}

type InputFieldProps = {
  id: string
  label: string
  value: string
  onChange(value: string): void
  placeholder?: string
  description?: string
  inputMode?: 'numeric' | 'email' | 'text'
  error?: ClientFailure | null
  autoComplete?: string
  errorContext?: ErrorContext
  readOnly?: boolean
}

type LoginTestState = (
  | { kind: 'idle' | 'checking' | 'cancelled' }
  | { kind: 'ready'; report: DraftConnectionVerification }
) & { scopeKey: string }

export function TextField({ id, label, value, onChange, placeholder, description, inputMode, error, autoComplete = 'off', errorContext, readOnly }: InputFieldProps) {
  const invalid = error?.field === id
  const describedBy = [description && `${id}-description`, invalid && `${id}-error`].filter(Boolean).join(' ') || undefined
  return (
    <Field data-invalid={invalid}>
      <FieldLabel htmlFor={id}>{label}</FieldLabel>
      <Input id={id} value={value} onChange={(event) => onChange(event.target.value)} placeholder={placeholder}
        inputMode={inputMode} autoComplete={autoComplete} autoCapitalize="none" spellCheck={false}
        aria-invalid={invalid} aria-describedby={describedBy} readOnly={readOnly} />
      {description && <FieldDescription id={`${id}-description`}>{description}</FieldDescription>}
      {invalid && <FieldError id={`${id}-error`}>{errorText(error, errorContext)}</FieldError>}
    </Field>
  )
}

function ConnectionFields({ protocol, value, emailAddress, onChange, error, fixedEndpoint }: {
  protocol: 'imap' | 'smtp'
  value: ConnectionDraft
  emailAddress: string
  onChange<K extends keyof ConnectionDraft>(field: K, value: ConnectionDraft[K]): void
  error: ClientFailure | null
  fixedEndpoint: boolean
}) {
  useTranslation()
  const isImap = protocol === 'imap'
  const name = protocol.toUpperCase()
  // Choosing no encryption waits for an explicit confirmation.
  const [confirmPlaintext, setConfirmPlaintext] = useState(false)
  const securityItems = { implicit: 'TLS', startTls: 'STARTTLS', none: t('accounts:securityNone') }
  return (
    <SettingsGroup title={isImap ? t('accounts:incomingServer') : t('accounts:outgoingServer')} badge={<Badge variant="secondary">{name}</Badge>}
      description={isImap ? t('accounts:incomingParametersHint') : t('accounts:separateServersHint')}>
        <TextField id={`${protocol}.host`} label={t('accounts:serverHost', { name })} value={value.host} error={error} readOnly={fixedEndpoint}
          placeholder={isImap ? 'imap.example.com' : 'smtp.example.com'} onChange={(host) => { if (!fixedEndpoint) onChange('host', host) }} />
        <div className="grid grid-cols-2 gap-4">
          <TextField id={`${protocol}.port`} label={t('accounts:serverPort', { name })} value={value.port} inputMode="numeric" error={error} readOnly={fixedEndpoint}
            onChange={(port) => { if (!fixedEndpoint) onChange('port', port) }} />
          <Field>
            <FieldLabel htmlFor={`${protocol}.tls`}>{t('accounts:connectionSecurity')}</FieldLabel>
            <Select value={value.tls} disabled={fixedEndpoint} onValueChange={(tls: TlsMode | null) => {
              if (!tls || tls === value.tls) return
              if (tls === 'none') setConfirmPlaintext(true)
              else onChange('tls', tls)
            }}
              items={securityItems}>
              <SelectTrigger id={`${protocol}.tls`} className="w-full" aria-label={t('accounts:serverSecurity', { name })}><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem value="implicit">TLS</SelectItem>
                <SelectItem value="startTls">STARTTLS</SelectItem>
                <SelectItem value="none">{securityItems.none}</SelectItem>
              </SelectContent>
            </Select>
          </Field>
        </div>
        {value.tls === 'none' && <p className="text-xs text-destructive">{t('accounts:plaintextWarning')}</p>}
        {value.tls !== 'none' && value.trustedCertificate && <div className="flex flex-wrap items-baseline gap-x-2 text-xs text-muted-foreground">
          <span>{t('accounts:trustedCertificateNote', { fingerprint: shortFingerprint(value.trustedCertificate) })}</span>
          <Button variant="link" size="sm" className="h-auto px-0 text-xs" onClick={() => onChange('trustedCertificate', undefined)}>{t('accounts:untrustCertificate')}</Button>
        </div>}
        <PlaintextConfirmDialog name={name} open={confirmPlaintext}
          onCancel={() => setConfirmPlaintext(false)}
          onConfirm={() => { setConfirmPlaintext(false); onChange('tls', 'none') }} />
        <TextField id={`${protocol}.username`} label={t('accounts:serverUsername', { name })} value={value.username}
          placeholder={emailAddress.trim() || t('accounts:usernameDefaultPlaceholder')} description={t('accounts:usernameDefaultHint')}
          error={error} onChange={(username) => onChange('username', username)} />
    </SettingsGroup>
  )
}

export function PasswordField({ id, label, value, onChange, canKeep, error, placeholder }: {
  id: string
  label: string
  value: SecretDraft
  onChange(value: SecretDraft): void
  canKeep: boolean
  placeholder?: string
  error: ClientFailure | null
}) {
  useTranslation()
  const invalid = error?.field === id
  return (
    <FieldGroup>
      {canKeep && (
        <Field orientation="horizontal">
          <FieldContent>
            <FieldLabel htmlFor={`${id}-replace`}>{t('accounts:replaceCredential', { label })}</FieldLabel>
            <FieldDescription>{value.replace ? t('accounts:useNewCredentials') : t('accounts:keepSavedCredentials')}</FieldDescription>
          </FieldContent>
          <Switch id={`${id}-replace`} checked={value.replace} onCheckedChange={(replace) => onChange({ replace, value: '' })} />
        </Field>
      )}
      {value.replace && (
        <Field data-invalid={invalid}>
          <FieldLabel htmlFor={id}>{label}</FieldLabel>
          <Input id={id} type="password" value={value.value} onChange={(event) => onChange({ ...value, value: event.target.value })}
            autoComplete="new-password" autoCapitalize="none" spellCheck={false} placeholder={placeholder ?? t('accounts:enterPassword')}
            aria-invalid={invalid} aria-describedby={invalid ? `${id}-error` : undefined} />
          {invalid && <FieldError id={`${id}-error`}>{errorText(error)}</FieldError>}
        </Field>
      )}
    </FieldGroup>
  )
}

/**
 * How MailX reaches the provider: direct, the app default or a proxy. Shared by
 * the connection form and the browser sign-in step, which has no servers or
 * passwords to ask for.
 */
export function RouteFields({ draft, change, error, oldProxyAuth }: {
  draft: AccountDraft
  change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]): void
  error: ClientFailure | null
  /** The saved proxy login when editing; `null` for a new account. */
  oldProxyAuth: { passwordConfigured: boolean } | null
}) {
  useTranslation()
  return (<SettingsGroup title={t('accounts:networkRoute')} description={t('accounts:routeDescription')}>
              <Field>
                <FieldLabel htmlFor="routeKind">{t('accounts:connectionMode')}</FieldLabel>
                <Select value={draft.routeKind} onValueChange={(value) => {
                  if (!value) return
                  change('routeKind', value)
                  if (value !== 'custom') change('proxyPassword', { ...draft.proxyPassword, value: '' })
                }}
                  items={{ direct: t('accounts:directConnection'), inherit: t('accounts:appDefault'), custom: t('accounts:customProxy') }}>
                  <SelectTrigger id="routeKind" className="w-full"><SelectValue /></SelectTrigger>
                  <SelectContent><SelectItem value="direct">{t('accounts:directConnection')}</SelectItem><SelectItem value="inherit">{t('accounts:appDefault')}</SelectItem><SelectItem value="custom">{t('accounts:customProxy')}</SelectItem></SelectContent>
                </Select>
                <FieldDescription>{draft.routeKind === 'inherit' ? t('accounts:appDefaultHint') : draft.routeKind === 'direct' ? t('accounts:directConnectionHint') : t('accounts:proxyNoFallbackHint')}</FieldDescription>
              </Field>
              {draft.routeKind === 'custom' && <>
                <div className="grid grid-cols-[1fr_1.5fr_0.75fr] gap-4">
                  <Field>
                    <FieldLabel htmlFor="proxyKind">{t('accounts:proxyType')}</FieldLabel>
                    <Select value={draft.proxyKind} onValueChange={(value) => { if (value) change('proxyKind', value) }} items={{ socks5: 'SOCKS5', httpConnect: 'HTTP CONNECT' }}>
                      <SelectTrigger id="proxyKind" className="w-full"><SelectValue /></SelectTrigger>
                      <SelectContent><SelectItem value="socks5">SOCKS5</SelectItem><SelectItem value="httpConnect">HTTP CONNECT</SelectItem></SelectContent>
                    </Select>
                  </Field>
                  <TextField id="proxyHost" label={t('accounts:proxyHost')} value={draft.proxyHost} onChange={(value) => change('proxyHost', value)} placeholder="127.0.0.1" error={error} />
                  <TextField id="proxyPort" label={t('accounts:proxyPort')} value={draft.proxyPort} onChange={(value) => change('proxyPort', value)} inputMode="numeric" error={error} />
                </div>
                <Field orientation="horizontal">
                  <FieldContent><FieldLabel htmlFor="proxyAuth">{t('accounts:proxyAuthentication')}</FieldLabel><FieldDescription>{t('accounts:proxyAuthenticationHint')}</FieldDescription></FieldContent>
                  <Switch id="proxyAuth" checked={draft.proxyAuth} onCheckedChange={(value) => { change('proxyAuth', value); change('proxyPassword', { replace: !oldProxyAuth, value: '' }) }} />
                </Field>
                {draft.proxyAuth && <>
                  <TextField id="proxyUsername" label={t('accounts:proxyUsername')} value={draft.proxyUsername} onChange={(value) => change('proxyUsername', value)} error={error} />
                  <PasswordField id="proxyPassword" label={t('accounts:proxyPassword')} value={draft.proxyPassword} onChange={(value) => change('proxyPassword', value)} canKeep={!!oldProxyAuth?.passwordConfigured} error={error} placeholder={t('accounts:enterProxyPassword')} />
                </>}
                <Field orientation="horizontal">
                  <FieldContent>
                    <FieldLabel htmlFor="imageProxyDns">{t('accounts:proxyHttpsImages')}</FieldLabel>
                    <FieldDescription>{t('accounts:proxyHttpsImagesHint')}</FieldDescription>
                  </FieldContent>
                  <Switch id="imageProxyDns" checked={draft.imageProxyDns} onCheckedChange={(value) => change('imageProxyDns', value)} />
                </Field>
              </>}
          </SettingsGroup>)
}

/**
 * How MailX reaches a mailbox: address, servers, credentials and route. Shared
 * by the add-account wizard and the "edit connection" dialog; the caller
 * decides what submitting means.
 */
export function ConnectionForm({
  account, provider: selectedProvider, onOpenHelp, initialDraft: resume, initialError = null, intro, submitLabel, submittingLabel,
  onSubmit, onBusyChange, onDirtyChange, onReload, unavailable, onBack, verificationClient, verificationResetKey = '',
}: FormProps) {
  useTranslation()
  const provider = selectedProvider ?? providerOf(account?.providerId ?? null)
  const newProvider = account ? undefined : provider
  const setup = provider.setup
  const credentialText = providerCredentialText(setup)
  const errorContext = !account && provider.preset ? { emailAddress: providerEmailRequired(provider) } : undefined
  const [draft, setDraft] = useState(() => resume ?? initialDraft(account, provider))
  const [advanced, setAdvanced] = useState(!!account || !!resume)
  const [helpFailed, setHelpFailed] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(initialError)
  const [testError, setTestError] = useState(false)
  const [saving, setSaving] = useState(false)
  const pending = useRef(false)
  const testPending = useRef<AbortController | null>(null)
  const [loginTest, setLoginTest] = useState<LoginTestState>({ kind: 'idle', scopeKey: verificationResetKey })
  const currentTest = loginTest.scopeKey === verificationResetKey ? loginTest : { kind: 'idle' as const }
  useEffect(() => () => {
    testPending.current?.abort()
    testPending.current = null
  }, [verificationResetKey])
  const password = account?.authentication.kind === 'password' ? account.authentication : null
  const oauth = account?.authentication.kind === 'oauth2'
  const sameMode = password?.mode === draft.mode
  const oldProxyAuth = account?.route.kind === 'custom' ? account.route.authentication : null
  const needsTrust = account && account.authentication.kind !== 'ewsNtlm' && (account.authentication.imap.trust === 'needsConfirmation'
    || account.authentication.smtp.trust === 'needsConfirmation'
    || oldProxyAuth?.trust === 'needsConfirmation')

  function resetTest() {
    testPending.current?.abort()
    testPending.current = null
    setLoginTest({ kind: 'idle', scopeKey: verificationResetKey })
  }

  function edit(update: (current: AccountDraft) => AccountDraft) {
    resetTest()
    setDraft(update)
    onDirtyChange(true)
    setError(null)
  }

  function change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    edit((current) => changeDraft(current, key, value))
  }

  function changeServer<K extends keyof ConnectionDraft>(protocol: 'imap' | 'smtp', field: K, value: ConnectionDraft[K]) {
    edit((current) => changeDraftServer(current, protocol, field, value))
  }

  function changeMode(mode: AuthenticationMode) {
    resetTest()
    setDraft((current) => ({
      ...current, mode,
      sharedPassword: { replace: true, value: '' },
      imapPassword: { replace: true, value: '' },
      smtpPassword: { replace: true, value: '' },
    }))
    onDirtyChange(true)
    setError(null)
  }

  function showFailure(failure: ClientFailure) {
    setError(failure)
    const field = failure.field
    if (field && !['emailAddress', 'sharedPassword', 'imapPassword', 'smtpPassword'].includes(field)) setAdvanced(true)
    if (field) requestAnimationFrame(() => document.getElementById(field)?.focus())
  }

  async function testLogin(current: AccountDraft = draft) {
    if (!verificationClient || testPending.current || pending.current) return
    setError(null)
    setTestError(true)
    let connection: ConnectionInput
    try {
      connection = draftToConnection(current, account, provider)
    } catch (cause) {
      resetTest()
      showFailure(clientFailure(cause))
      return
    }
    const controller = new AbortController()
    testPending.current = controller
    setLoginTest({ kind: 'checking', scopeKey: verificationResetKey })
    try {
      const report = await verificationClient.verifyDraftConnection(connection, controller.signal)
      if (testPending.current === controller && !controller.signal.aborted) {
        setLoginTest({ kind: 'ready', report, scopeKey: verificationResetKey })
      }
    } catch (cause) {
      if (testPending.current === controller && !controller.signal.aborted) {
        setLoginTest({ kind: 'idle', scopeKey: verificationResetKey })
        showFailure(clientFailure(cause))
      }
    } finally {
      if (testPending.current === controller) testPending.current = null
    }
  }

  async function save() {
    if (pending.current) return
    resetTest()
    setError(null)
    setTestError(false)
    let connection
    try {
      connection = draftToConnection(draft, account, provider)
    } catch (cause) {
      const failure = clientFailure(cause)
      setDraft(clearSecrets)
      showFailure(failure)
      return
    }
    const submitted = draft
    pending.current = true
    setSaving(true)
    onBusyChange(true)
    // Secrets exist only in this in-flight submission after it begins.
    setDraft(clearSecrets)
    try {
      await onSubmit(connection, submitted)
      onDirtyChange(false)
    } catch (cause) {
      showFailure(clientFailure(cause))
    } finally {
      pending.current = false
      setSaving(false)
      onBusyChange(false)
    }
  }

  const fixedEndpoint = newProvider?.preset?.domains === 'organization'
  const serverFields = <>
    <ConnectionFields protocol="imap" value={draftServer(draft, 'imap', newProvider)} emailAddress={draft.emailAddress}
      fixedEndpoint={fixedEndpoint} error={error} onChange={(field, value) => changeServer('imap', field, value)} />
    <ConnectionFields protocol="smtp" value={draftServer(draft, 'smtp', newProvider)} emailAddress={draft.emailAddress}
      fixedEndpoint={fixedEndpoint} error={error} onChange={(field, value) => changeServer('smtp', field, value)} />
  </>
  const modeFields = oauth ? <FieldDescription>{t('accounts:oauthManagedCredentials')}</FieldDescription> : (<><RadioGroup value={draft.mode} onValueChange={(value) => changeMode(value as AuthenticationMode)} aria-label={t('accounts:authenticationMode')}>
                <Field orientation="horizontal"><RadioGroupItem id="auth-shared" value="shared" /><FieldLabel htmlFor="auth-shared">{t('accounts:sharedPassword')}</FieldLabel></Field>
                <Field orientation="horizontal"><RadioGroupItem id="auth-separate" value="separate" /><FieldLabel htmlFor="auth-separate">{t('accounts:separatePasswords')}</FieldLabel></Field>
              </RadioGroup>
              {account && !sameMode && <FieldDescription>{t('accounts:authenticationChanged')}</FieldDescription>}</>)
  const passwordFields = oauth ? null : (<>{draft.mode === 'shared'
                ? <PasswordField id="sharedPassword" label={credentialText.shared} value={draft.sharedPassword} onChange={(value) => change('sharedPassword', value)} canKeep={sameMode && !!password?.imap.passwordConfigured} error={error} placeholder={credentialText.placeholder} />
                : <>
                    <PasswordField id="imapPassword" label={credentialText.incoming} value={draft.imapPassword} onChange={(value) => change('imapPassword', value)} canKeep={sameMode && !!password?.imap.passwordConfigured} error={error} placeholder={credentialText.placeholder} />
                    <PasswordField id="smtpPassword" label={credentialText.outgoing} value={draft.smtpPassword} onChange={(value) => change('smtpPassword', value)} canKeep={sameMode && !!password?.smtp.passwordConfigured} error={error} placeholder={credentialText.placeholder} />
                  </>}</>)
  const routeFields = <RouteFields draft={draft} change={change} error={error} oldProxyAuth={oldProxyAuth} />

  if (oauth) return <SettingsPage><Alert role="status"><AlertTitle>{t('accounts:signedInThroughBrowser')}</AlertTitle><AlertDescription>{t('accounts:oauthConnectionUnavailable')}</AlertDescription></Alert></SettingsPage>

  const reload = error && ['conflict', 'transport', 'idempotencyConflict'].includes(error.code) ? onReload : undefined
  const failureNotice = error && (
    <ErrorNotice message={errorText(error, errorContext)} detail={testError ? undefined : t('accounts:passwordsCleared')}
      actionLabel={reload && t('accounts:reloadSettings')} onAction={reload} />
  )
  return (
    <SettingsPage footerNotice={!testError && failureNotice} footer={<>
      <FieldDescription>{saving ? t('accounts:savingSecurely') : t('accounts:credentialsNotDisplayed')}</FieldDescription>
      <div className="flex shrink-0 gap-2">
        {onBack && <Button variant="outline" onClick={() => { resetTest(); onBack() }} disabled={saving}>{t('accounts:back')}</Button>}
        <Button onClick={() => { void save() }} disabled={saving || unavailable}>{saving ? submittingLabel : submitLabel}</Button>
      </div>
    </>}>
        <Alert role="status">
          <AlertTitle>{intro.title}</AlertTitle>
          <AlertDescription>{intro.description}</AlertDescription>
          {setup && onOpenHelp && <Button variant="link" className="mt-1 h-auto w-fit px-0" disabled={saving} onClick={() => {
            setHelpFailed(false)
            void onOpenHelp().catch(() => setHelpFailed(true))
          }}>{credentialText.help}</Button>}
          {helpFailed && <FieldDescription role="alert">{t('accounts:helpOpenFailed')}</FieldDescription>}
        </Alert>
        {needsTrust && <div role="status" className="space-y-1">
          <p className="text-sm font-medium">{t('accounts:credentialsNeedConfirmation')}</p>
          <p className="text-sm text-muted-foreground">{t('accounts:confirmChangedCredentials')}</p>
        </div>}
        <FieldSet disabled={saving} aria-label={t('accounts:emailAccountSettings')} aria-busy={saving} className="gap-6">
          <SettingsGroup title={t('accounts:emailAddress')} description={setup?.emailHint ?? t('accounts:emailAddressDescription')}>
            <TextField id="emailAddress" label={t('accounts:emailAddress')} value={draft.emailAddress} onChange={(value) => change('emailAddress', value)} placeholder={setup?.emailPlaceholder ?? "you@example.com"} inputMode="email" error={error} errorContext={errorContext} />
          </SettingsGroup>
          {setup && (
            <SettingsGroup title={credentialText.shared} description={setup.credentialHint}>
              {passwordFields}
              {setup.rangeHint && <FieldDescription>{setup.rangeHint}</FieldDescription>}
            </SettingsGroup>
          )}
          {setup ? (
            <details open={advanced} onToggle={(event) => setAdvanced(event.currentTarget.open)}>
              <summary className="cursor-pointer rounded-md py-2 text-sm font-medium focus-visible:outline-2 focus-visible:outline-ring">{t('accounts:advancedSettings')}</summary>
              <div className="flex flex-col gap-6 pt-4">
                {serverFields}
                <SettingsGroup title={t('accounts:authentication')} description={t('accounts:authenticationDescription')}>{modeFields}</SettingsGroup>
                {routeFields}
              </div>
            </details>
          ) : (
            <>
              {serverFields}
              <SettingsGroup title={t('accounts:authentication')} description={t('accounts:authenticationDescription')}>
                {modeFields}
                {passwordFields}
              </SettingsGroup>
              {routeFields}
            </>
          )}
        </FieldSet>
        {verificationClient && <SettingsGroup title={t('accounts:testLogin')} description={t('accounts:draftVerificationHint')}>
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" disabled={saving || unavailable || !verificationClient.available || currentTest.kind === 'checking'} onClick={() => void testLogin()}>
              {t(currentTest.kind === 'checking' ? 'accounts:testingLogin' : 'accounts:testLogin')}
            </Button>
            {currentTest.kind === 'checking' && <Button variant="ghost" onClick={() => {
              testPending.current?.abort()
              testPending.current = null
              setLoginTest({ kind: 'cancelled', scopeKey: verificationResetKey })
            }}>{t('accounts:cancelLoginTest')}</Button>}
          </div>
          {testError && failureNotice}
          <div role="status" aria-live="polite" className="text-sm">
            {currentTest.kind === 'cancelled' && <p className="text-muted-foreground">{t('accounts:verificationCancelled')}</p>}
            {currentTest.kind === 'ready' && <ConnectionVerificationReport report={currentTest.report} client={verificationClient} providerId={provider.id}
              hosts={{ imap: draftServer(draft, 'imap', newProvider).host.trim(), smtp: draftServer(draft, 'smtp', newProvider).host.trim() }}
              onTrustCertificate={(protocol, sha256) => {
                if (protocol === 'ews') return
                const trusted = changeDraftServer(draft, protocol, 'trustedCertificate', sha256)
                edit(() => trusted)
                // Check again right away with the certificate trusted.
                void testLogin(trusted)
              }} />}
          </div>
        </SettingsGroup>}
    </SettingsPage>
  )
}
