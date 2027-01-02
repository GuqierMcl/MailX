import { errorText, type ErrorContext } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import type { Account, AuthenticationMode, ConnectionInput, DraftConnectionVerification, TlsMode } from '@/generated/accounts'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel, FieldSet } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { SETTINGS_CARD_CLASS, SettingsGroup, SettingsPage } from '@/features/settings/settings-layout'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { providerCredentialText, providerEmailRequired, providerOf, type MailProvider } from './providers'
import { changeDraft, changeDraftServer, clearSecrets, draftServer, draftToConnection, initialDraft, needsPlaintextApproval, type AccountDraft, type ConnectionDraft, type SecretDraft } from './account-draft'
import { ConnectionVerificationReport } from './connection-verification'
import { PlaintextConfirmDialog } from './connection-security'
import { shortFingerprint } from './connection-trust'
import { failureText } from './use-connection-verification'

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
  /** Optional header element rendered above the intro card (e.g. sign-in method switch). */
  headerSlot?: ReactNode
  submitLabel: string
  submittingLabel: string
  /**
   * Receives the validated connection and the draft it came from (with its
   * secrets). Throw to report a failure; the form's secret inputs are cleared
   * once a submission begins either way.
   */
  onSubmit(connection: ConnectionInput, draft: AccountDraft): Promise<void | false> | void
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
  /** Offered after a conflict or an uncertain outcome. */
  onReload?(): void
  /** Disables submission, e.g. when no host backend is available. */
  unavailable?: boolean
  /** Adds a back button beside submit, e.g. in a wizard. */
  onBack?(): void
  /** Notifies parent when the current draft passes or invalidates login verification. */
  onVerifiedChange?(verified: boolean): void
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
  | { kind: 'idle' | 'checking' }
  | { kind: 'failed'; report: DraftConnectionVerification }
) & { scopeKey: string }

function reportDraftVerificationToast(report: DraftConnectionVerification) {
  if (report.ews) {
    if (report.ews.status === 'verified') {
      toast.success(t('accounts:verificationPassed'), { description: t('accounts:ewsVerificationSucceeded') })
      return true
    }
    toast.error(t('accounts:verificationNotPassed'), { description: failureText(report.ews.code) })
    return false
  }
  const incoming = report.imap.status === 'verified'
  const outgoing = report.smtp.status === 'verified'
  if (incoming && outgoing) {
    toast.success(t('accounts:verificationBothPassed'), { description: t('accounts:verificationSucceeded') })
    return true
  }
  const titleKey = incoming ? 'accounts:verificationOutgoingFailed' : outgoing ? 'accounts:verificationIncomingFailed' : 'accounts:verificationBothFailed'
  const reason = failureText(incoming ? report.smtp.code : report.imap.code)
  toast.error(t(titleKey), { description: reason })
  return false
}

export function TextField({ id, label, value, onChange, placeholder, description, inputMode, error, autoComplete = 'off', errorContext, readOnly }: InputFieldProps) {
  const invalid = error?.field === id
  const describedBy = [description && `${id}-description`, invalid && `${id}-error`].filter(Boolean).join(' ') || undefined
  return (
    <Field data-invalid={invalid}>
      <FieldLabel htmlFor={id} className="text-sm leading-snug font-medium">{label}</FieldLabel>
      <Input id={id} value={value} onChange={(event) => onChange(event.target.value)} placeholder={placeholder}
        inputMode={inputMode} autoComplete={autoComplete} autoCapitalize="none" spellCheck={false}
        aria-invalid={invalid} aria-describedby={describedBy} readOnly={readOnly} className="h-8" />
      {description && <FieldDescription id={`${id}-description`}>{description}</FieldDescription>}
      {invalid && <FieldError id={`${id}-error`}>{errorText(error, errorContext)}</FieldError>}
    </Field>
  )
}

export function ConnectionFields({ protocol, value, emailAddress, onChange, error, fixedEndpoint, fieldsOnly = false }: {
  protocol: 'imap' | 'smtp' | 'pop3'
  value: ConnectionDraft
  emailAddress: string
  onChange<K extends keyof ConnectionDraft>(field: K, value: ConnectionDraft[K]): void
  error: ClientFailure | null
  fixedEndpoint: boolean
  fieldsOnly?: boolean
}) {
  useTranslation()
  // Only SMTP is the outgoing side; IMAP and POP3 both receive.
  const incoming = protocol !== 'smtp'
  const name = protocol.toUpperCase()
  // Choosing no encryption waits for an explicit confirmation.
  const [confirmPlaintext, setConfirmPlaintext] = useState(false)
  const [dismissed, setDismissed] = useState<ClientFailure | null>(null)
  const awaitingApproval = needsPlaintextApproval(value)
  const securityItems = { implicit: 'TLS', startTls: 'STARTTLS', none: t('accounts:securityNone') }
  const fields = <>
        <TextField id={`${protocol}.host`} label={t('accounts:serverHost', { name })} value={value.host} error={error} readOnly={fixedEndpoint}
          placeholder={`${protocol}.example.com`} onChange={(host) => { if (!fixedEndpoint) onChange('host', host) }} />
        <div className="grid grid-cols-2 gap-4">
          <TextField id={`${protocol}.port`} label={t('accounts:serverPort', { name })} value={value.port} inputMode="numeric" error={error} readOnly={fixedEndpoint}
            onChange={(port) => { if (!fixedEndpoint) onChange('port', port) }} />
          <Field>
            <FieldLabel htmlFor={`${protocol}.tls`} className="text-sm leading-snug font-medium">{t('accounts:connectionSecurity')}</FieldLabel>
            <Select value={value.tls} disabled={fixedEndpoint} onValueChange={(tls: TlsMode | null) => {
              if (!tls || tls === value.tls) return
              if (tls === 'none') setConfirmPlaintext(true)
              else onChange('tls', tls)
            }}
              items={securityItems}>
              <SelectTrigger id={`${protocol}.tls`} className="w-full data-[size=default]:h-8" aria-label={t('accounts:serverSecurity', { name })}><SelectValue /></SelectTrigger>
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
        {awaitingApproval && <Button type="button" size="sm" variant="outline" onClick={() => setConfirmPlaintext(true)}>
          {t('accounts:plaintextConfirm')}
        </Button>}
        <PlaintextConfirmDialog name={name} endpoint={`${value.host}:${value.port}`}
          open={confirmPlaintext || (awaitingApproval && error?.field === `${protocol}.tls` && error !== dismissed)}
          onCancel={() => { setConfirmPlaintext(false); setDismissed(error) }}
          onConfirm={() => { setConfirmPlaintext(false); onChange('tls', 'none') }} />
        <TextField id={`${protocol}.username`} label={t('accounts:serverUsername', { name })} value={value.username}
          placeholder={emailAddress.trim() || t('accounts:usernameDefaultPlaceholder')} description={t('accounts:usernameDefaultHint')}
          error={error} onChange={(username) => onChange('username', username)} />
    </>
  return fieldsOnly ? fields : <SettingsGroup title={incoming ? t('accounts:incomingServer') : t('accounts:outgoingServer')} badge={<Badge variant="secondary">{name}</Badge>}
    description={incoming ? t('accounts:incomingParametersHint') : t('accounts:separateServersHint')}>{fields}</SettingsGroup>
}

export function PasswordField({ id, label, value, onChange, canKeep, error, placeholder, description }: {
  id: string
  label: string
  value: SecretDraft
  onChange(value: SecretDraft): void
  canKeep: boolean
  placeholder?: string
  description?: ReactNode
  error: ClientFailure | null
}) {
  useTranslation()
  const invalid = error?.field === id
  return (
    <FieldGroup>
      {canKeep && (
        <Field orientation="horizontal" className="items-center gap-x-6">
          <FieldContent className="gap-1">
            <FieldLabel htmlFor={`${id}-replace`} className="text-sm leading-snug font-medium">{t('accounts:replaceCredential', { label })}</FieldLabel>
            <FieldDescription>{value.replace ? t('accounts:useNewCredentials') : t('accounts:keepSavedCredentials')}</FieldDescription>
          </FieldContent>
          <Switch id={`${id}-replace`} checked={value.replace} onCheckedChange={(replace) => onChange({ replace, value: '' })} />
        </Field>
      )}
      {value.replace && (
        <Field data-invalid={invalid}>
          <FieldLabel htmlFor={id} className="text-sm leading-snug font-medium">{label}</FieldLabel>
          <Input id={id} type="password" value={value.value} onChange={(event) => onChange({ ...value, value: event.target.value })}
            autoComplete="new-password" autoCapitalize="none" spellCheck={false} placeholder={placeholder ?? t('accounts:enterPassword')}
            aria-invalid={invalid} aria-describedby={invalid ? `${id}-error` : undefined} className="h-8" />
          {description && <FieldDescription>{description}</FieldDescription>}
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
export function RouteFields({ draft, change, error, oldProxyAuth, embedded = false }: {
  draft: AccountDraft
  change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]): void
  error: ClientFailure | null
  /** The saved proxy login when editing; `null` for a new account. */
  oldProxyAuth: { passwordConfigured: boolean } | null
  /** When inside a `SettingsDisclosure` card, omit the outer `SettingsGroup` card wrapper. */
  embedded?: boolean
}) {
  useTranslation()
  const fields = (<>
              <Field>
                <FieldLabel htmlFor="routeKind" className="text-sm leading-snug font-medium">{t('accounts:connectionMode')}</FieldLabel>
                <Select value={draft.routeKind} onValueChange={(value) => {
                  if (!value) return
                  change('routeKind', value)
                  if (value !== 'custom') change('proxyPassword', { ...draft.proxyPassword, value: '' })
                }}
                  items={{ direct: t('accounts:directConnection'), inherit: t('accounts:appDefault'), custom: t('accounts:customProxy') }}>
                  <SelectTrigger id="routeKind" className="w-full data-[size=default]:h-8"><SelectValue /></SelectTrigger>
                  <SelectContent><SelectItem value="direct">{t('accounts:directConnection')}</SelectItem><SelectItem value="inherit">{t('accounts:appDefault')}</SelectItem><SelectItem value="custom">{t('accounts:customProxy')}</SelectItem></SelectContent>
                </Select>
                <FieldDescription>{draft.routeKind === 'inherit' ? t('accounts:appDefaultHint') : draft.routeKind === 'direct' ? t('accounts:directConnectionHint') : t('accounts:proxyNoFallbackHint')}</FieldDescription>
              </Field>
              {draft.routeKind === 'custom' && <>
                <div className="grid grid-cols-[1fr_1.5fr_0.75fr] gap-4">
                  <Field>
                    <FieldLabel htmlFor="proxyKind" className="text-sm leading-snug font-medium">{t('accounts:proxyType')}</FieldLabel>
                    <Select value={draft.proxyKind} onValueChange={(value) => { if (value) change('proxyKind', value) }} items={{ socks5: 'SOCKS5', httpConnect: 'HTTP CONNECT' }}>
                      <SelectTrigger id="proxyKind" className="w-full data-[size=default]:h-8"><SelectValue /></SelectTrigger>
                      <SelectContent><SelectItem value="socks5">SOCKS5</SelectItem><SelectItem value="httpConnect">HTTP CONNECT</SelectItem></SelectContent>
                    </Select>
                  </Field>
                  <TextField id="proxyHost" label={t('accounts:proxyHost')} value={draft.proxyHost} onChange={(value) => change('proxyHost', value)} placeholder="127.0.0.1" error={error} />
                  <TextField id="proxyPort" label={t('accounts:proxyPort')} value={draft.proxyPort} onChange={(value) => change('proxyPort', value)} inputMode="numeric" error={error} />
                </div>
                <Field orientation="horizontal" className="items-center gap-x-6">
                  <FieldContent className="gap-1"><FieldLabel htmlFor="proxyAuth" className="text-sm leading-snug font-medium">{t('accounts:proxyAuthentication')}</FieldLabel><FieldDescription>{t('accounts:proxyAuthenticationHint')}</FieldDescription></FieldContent>
                  <Switch id="proxyAuth" checked={draft.proxyAuth} onCheckedChange={(value) => { change('proxyAuth', value); change('proxyPassword', { replace: !oldProxyAuth, value: '' }) }} />
                </Field>
                {draft.proxyAuth && <>
                  <TextField id="proxyUsername" label={t('accounts:proxyUsername')} value={draft.proxyUsername} onChange={(value) => change('proxyUsername', value)} error={error} />
                  <PasswordField id="proxyPassword" label={t('accounts:proxyPassword')} value={draft.proxyPassword} onChange={(value) => change('proxyPassword', value)} canKeep={!!oldProxyAuth?.passwordConfigured} error={error} placeholder={t('accounts:enterProxyPassword')} />
                </>}
                <Field orientation="horizontal" className="items-center gap-x-6">
                  <FieldContent className="gap-1">
                    <FieldLabel htmlFor="imageProxyDns" className="text-sm leading-snug font-medium">{t('accounts:proxyHttpsImages')}</FieldLabel>
                    <FieldDescription>{t('accounts:proxyHttpsImagesHint')}</FieldDescription>
                  </FieldContent>
                  <Switch id="imageProxyDns" checked={draft.imageProxyDns} onCheckedChange={(value) => change('imageProxyDns', value)} />
                </Field>
              </>}
  </>)
  if (embedded) return <FieldGroup>{fields}</FieldGroup>
  return <SettingsGroup title={t('accounts:networkRoute')} description={t('accounts:routeDescription')}>{fields}</SettingsGroup>
}

/**
 * How MailX reaches a mailbox: address, servers, credentials and route. Shared
 * by the add-account wizard and the "edit connection" dialog; the caller
 * decides what submitting means.
 */
export function ConnectionForm({
  account, provider: selectedProvider, onOpenHelp, initialDraft: resume, initialError = null, intro, headerSlot, submitLabel, submittingLabel,
  onSubmit, onBusyChange, onDirtyChange, onReload, unavailable, onBack, verificationClient, verificationResetKey = '', onVerifiedChange,
}: FormProps) {
  useTranslation()
  const selfHosted = useContext(WebInstanceSecurityContext) !== null
  const authDescription = t(selfHosted ? 'accounts:webAuthenticationDescription' : 'accounts:authenticationDescription')
  const provider = selectedProvider ?? providerOf(account?.providerId ?? null)
  const newProvider = account ? undefined : provider
  const setup = provider.setup
  const credentialText = providerCredentialText(setup)
  const [draft, setDraft] = useState(() => resume ?? initialDraft(account, provider))
  const errorContext = !account && provider.preset ? { emailAddress: providerEmailRequired(provider, draft.emailAddress) } : undefined
  const [advanced, setAdvanced] = useState(() => Boolean(resume) || (!setup && Boolean(account)))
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
  const needsTrust = account && (account.authentication.kind === 'pop3'
    ? account.authentication.pop3.trust === 'needsConfirmation'
      || account.authentication.smtp?.trust === 'needsConfirmation'
      || oldProxyAuth?.trust === 'needsConfirmation'
    : account.authentication.kind !== 'ewsNtlm' && account.authentication.kind !== 'local' && (account.authentication.imap.trust === 'needsConfirmation'
      || account.authentication.smtp.trust === 'needsConfirmation'
      || oldProxyAuth?.trust === 'needsConfirmation'))

  function resetTest() {
    testPending.current?.abort()
    testPending.current = null
    setLoginTest({ kind: 'idle', scopeKey: verificationResetKey })
    onVerifiedChange?.(false)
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
    onVerifiedChange?.(false)
    try {
      const report = await verificationClient.verifyDraftConnection(connection, controller.signal)
      if (testPending.current === controller && !controller.signal.aborted) {
        const passed = reportDraftVerificationToast(report)
        onVerifiedChange?.(passed)
        setLoginTest(passed ? { kind: 'idle', scopeKey: verificationResetKey } : { kind: 'failed', report, scopeKey: verificationResetKey })
      }
    } catch (cause) {
      if (testPending.current === controller && !controller.signal.aborted) {
        const failure = clientFailure(cause)
        onVerifiedChange?.(false)
        setLoginTest({ kind: 'idle', scopeKey: verificationResetKey })
        toast.error(errorText(failure, errorContext))
        showFailure(failure)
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
      if (await onSubmit(connection, submitted) !== false) onDirtyChange(false)
    } catch (cause) {
      showFailure(clientFailure(cause))
    } finally {
      pending.current = false
      setSaving(false)
      onBusyChange(false)
    }
  }

  const fixedEndpoint = Boolean(newProvider?.preset?.fixedEndpoint)
  const serverFields = <>
    <ConnectionFields protocol="imap" value={draftServer(draft, 'imap', newProvider)} emailAddress={draft.emailAddress}
      fixedEndpoint={fixedEndpoint} error={error} onChange={(field, value) => changeServer('imap', field, value)} />
    <ConnectionFields protocol="smtp" value={draftServer(draft, 'smtp', newProvider)} emailAddress={draft.emailAddress}
      fixedEndpoint={fixedEndpoint} error={error} onChange={(field, value) => changeServer('smtp', field, value)} />
  </>
  const modeFields = oauth ? <FieldDescription>{t('accounts:oauthManagedCredentials')}</FieldDescription> : (<><RadioGroup value={draft.mode} onValueChange={(value) => changeMode(value as AuthenticationMode)} aria-label={t('accounts:authenticationMode')}>
                <Field orientation="horizontal" className="items-center"><RadioGroupItem id="auth-shared" value="shared" /><FieldLabel htmlFor="auth-shared" className="text-sm leading-snug font-medium">{t('accounts:sharedPassword')}</FieldLabel></Field>
                <Field orientation="horizontal" className="items-center"><RadioGroupItem id="auth-separate" value="separate" /><FieldLabel htmlFor="auth-separate" className="text-sm leading-snug font-medium">{t('accounts:separatePasswords')}</FieldLabel></Field>
              </RadioGroup>
              {account && !sameMode && <FieldDescription>{t('accounts:authenticationChanged')}</FieldDescription>}</>)
  const passwordFields = oauth ? null : (<>{draft.mode === 'shared'
                ? <PasswordField id="sharedPassword" label={credentialText.shared} description={setup?.credentialHint} value={draft.sharedPassword} onChange={(value) => change('sharedPassword', value)} canKeep={sameMode && !!password?.imap.passwordConfigured} error={error} placeholder={credentialText.placeholder} />
                : <>
                    <PasswordField id="imapPassword" label={credentialText.incoming} value={draft.imapPassword} onChange={(value) => change('imapPassword', value)} canKeep={sameMode && !!password?.imap.passwordConfigured} error={error} placeholder={credentialText.placeholder} />
                    <PasswordField id="smtpPassword" label={credentialText.outgoing} value={draft.smtpPassword} onChange={(value) => change('smtpPassword', value)} canKeep={sameMode && !!password?.smtp.passwordConfigured} error={error} placeholder={credentialText.placeholder} />
                    {setup?.credentialHint && <FieldDescription>{setup.credentialHint}</FieldDescription>}
                  </>}</>)
  const routeFields = <RouteFields draft={draft} change={change} error={error} oldProxyAuth={oldProxyAuth} />

  if (oauth) return (
    <SettingsPage>
      <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1 px-4 py-3.5')}>
        <p className="text-sm font-medium">{t('accounts:signedInThroughBrowser')}</p>
        <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:oauthConnectionUnavailable')}</p>
      </div>
    </SettingsPage>
  )

  const reload = error && ['conflict', 'transport', 'idempotencyConflict'].includes(error.code) ? onReload : undefined
  const proxySecretSupplied = draft.routeKind !== 'custom' || !draft.proxyAuth || draft.proxyPassword.replace
  const mailSecretsSupplied = draft.mode === 'shared'
    ? draft.sharedPassword.replace
    : draft.imapPassword.replace && draft.smtpPassword.replace
  const canTestLogin = Boolean(verificationClient) && (!account || (!oauth && mailSecretsSupplied && proxySecretSupplied))
  const failureNotice = error && (
    <ErrorNotice message={errorText(error, errorContext)} detail={testError ? undefined : t('accounts:passwordsCleared')}
      actionLabel={reload && t('accounts:reloadSettings')} onAction={reload} />
  )
  return (
    <SettingsPage footerNotice={failureNotice} footer={<>
      {canTestLogin && verificationClient ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" disabled={saving || unavailable || !verificationClient.available || currentTest.kind === 'checking'} onClick={() => void testLogin()}>
            {t(currentTest.kind === 'checking' ? 'accounts:testingLogin' : 'accounts:testLogin')}
          </Button>
          {currentTest.kind === 'checking' && <Button variant="ghost" onClick={() => {
            testPending.current?.abort()
            testPending.current = null
            setLoginTest({ kind: 'idle', scopeKey: verificationResetKey })
            toast.info(t('accounts:verificationCancelled'))
          }}>{t('accounts:cancelLoginTest')}</Button>}
        </div>
      ) : (
        <FieldDescription>{saving ? t('accounts:savingSecurely') : t('accounts:credentialsNotDisplayed')}</FieldDescription>
      )}
      <div className="flex shrink-0 gap-2">
        {onBack && <Button variant="outline" onClick={() => { resetTest(); onBack() }} disabled={saving}>{t('accounts:back')}</Button>}
        <Button onClick={() => { void save() }} disabled={saving || unavailable}>{saving ? submittingLabel : submitLabel}</Button>
      </div>
    </>}>
        {headerSlot}
        <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1.5 px-4 py-3.5')}>
          <p className="text-sm font-medium">{intro.title}</p>
          <p className="text-xs leading-relaxed text-muted-foreground">{intro.description}</p>
          {setup && onOpenHelp && <Button variant="link" className="mt-0.5 h-auto w-fit px-0 text-xs" disabled={saving} onClick={() => {
            setHelpFailed(false)
            void onOpenHelp().catch(() => setHelpFailed(true))
          }}>{credentialText.help}</Button>}
          {helpFailed && <FieldDescription role="alert">{t('accounts:helpOpenFailed')}</FieldDescription>}
        </div>
        {needsTrust && <div role="status" className="flex flex-col gap-1 rounded-xl bg-destructive/8 px-4 py-3 text-xs">
          <p className="font-medium text-destructive">{t('accounts:credentialsNeedConfirmation')}</p>
          <p className="leading-relaxed text-muted-foreground">{t('accounts:confirmChangedCredentials')}</p>
        </div>}
        <FieldSet disabled={saving} aria-label={t('accounts:emailAccountSettings')} aria-busy={saving} className="gap-5">
          {setup ? (
            <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-5 p-4')}>
              <TextField
                id="emailAddress"
                label={t('accounts:emailAddress')}
                description={setup.emailHint}
                value={draft.emailAddress}
                onChange={(value) => change('emailAddress', value)}
                placeholder={setup.emailPlaceholder ?? 'you@example.com'}
                inputMode="email"
                error={error}
                errorContext={errorContext}
              />
              <div className="border-t border-(--settings-divider) pt-5">
                {passwordFields}
              </div>
              {setup.rangeHint && <FieldDescription className="-mt-2">{setup.rangeHint}</FieldDescription>}
            </div>
          ) : (
            <div className={cn(SETTINGS_CARD_CLASS, 'p-4')}>
              <TextField
                id="emailAddress"
                label={t('accounts:emailAddress')}
                description={t('accounts:emailAddressDescription')}
                value={draft.emailAddress}
                onChange={(value) => change('emailAddress', value)}
                placeholder="you@example.com"
                inputMode="email"
                error={error}
                errorContext={errorContext}
              />
            </div>
          )}
          {setup ? (
            <details open={advanced} onToggle={(event) => setAdvanced(event.currentTarget.open)} className="group/advanced">
              <summary className={cn(SETTINGS_CARD_CLASS, 'flex cursor-pointer list-none items-center gap-2 px-4 py-3.5 text-sm font-medium outline-none transition-colors hover:bg-foreground/[0.025] focus-visible:ring-2 focus-visible:ring-ring/30 [&::-webkit-details-marker]:hidden')}>
                <span>{t('accounts:advancedSettings')}</span>
                <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
                  className="ml-auto size-4 shrink-0 text-muted-foreground transition-transform group-open/advanced:rotate-90" />
              </summary>
              <div className="flex flex-col gap-5 pt-4">
                {serverFields}
                <SettingsGroup title={t('accounts:authentication')} description={authDescription}>{modeFields}</SettingsGroup>
                {routeFields}
              </div>
            </details>
          ) : (
            <>
              {serverFields}
              <SettingsGroup title={t('accounts:authentication')} description={authDescription}>
                {modeFields}
                {passwordFields}
              </SettingsGroup>
              {routeFields}
            </>
          )}
        </FieldSet>
        {canTestLogin && verificationClient && currentTest.kind === 'failed' && (
          <div role="status" aria-live="polite" className={cn(SETTINGS_CARD_CLASS, 'p-4 text-sm')}>
            <ConnectionVerificationReport report={currentTest.report} client={verificationClient} providerId={provider.id}
              hosts={{ imap: draftServer(draft, 'imap', newProvider).host.trim(), smtp: draftServer(draft, 'smtp', newProvider).host.trim() }}
              onTrustCertificate={(protocol, sha256) => {
                if (protocol === 'ews') return
                const trusted = changeDraftServer(draft, protocol, 'trustedCertificate', sha256)
                edit(() => trusted)
                // Check again right away with the certificate trusted.
                void testLogin(trusted)
              }} />
          </div>
        )}
    </SettingsPage>
  )
}
