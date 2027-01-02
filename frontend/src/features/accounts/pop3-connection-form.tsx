import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Account, ConnectionInput, DraftConnectionVerification } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Field, FieldContent, FieldDescription, FieldLabel, FieldSet } from '@/components/ui/field'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { SETTINGS_CARD_CLASS, SettingsGroup, SettingsPage } from '@/features/settings/settings-layout'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { changeDraft, changeDraftServer, clearSecrets, draftToConnection, initialDraft, type AccountDraft, type ConnectionDraft, type SecretDraft } from './account-draft'
import { ConnectionFields, PasswordField, RouteFields, TextField } from './connection-form'
import { ReportRow } from './connection-verification'
import { failureText } from './use-connection-verification'
import type { MailProvider } from './providers'

type Props = {
  client: MailxClient
  account: Account | null
  /** The entry that led here, so a new account's connection keeps its provider id and POP3 shape. */
  provider?: MailProvider
  initialDraft?: AccountDraft
  initialError?: ClientFailure | null
  submitLabel: string
  submittingLabel: string
  /**
   * Receives the validated connection and the draft it came from. `options` asks
   * for confirmation to destroy mail that exists only on this device, when a
   * saved account's receive server moves to a new source.
   */
  onSubmit(connection: ConnectionInput, draft: AccountDraft, options?: UpdateOptions): Promise<void | false> | void
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
  onBack?(): void
  onReload?(): void
  onVerifiedChange?(verified: boolean): void
}

type UpdateOptions = { confirmAuthoritativeDestroy?: boolean }

/**
 * A POP3 mailbox: the receive server and its password, plus an optional
 * outgoing server. Without SMTP the account can read but never send, so the
 * switch is the one thing that decides whether it appears as a sender.
 */
export function Pop3ConnectionForm({ client, account, provider, initialDraft: resume, initialError = null, submitLabel, submittingLabel, onSubmit, onBusyChange, onDirtyChange, onBack, onReload, onVerifiedChange }: Props) {
  useTranslation()
  const [draft, setDraft] = useState(() => resume ?? initialDraft(account))
  const [error, setError] = useState<ClientFailure | null>(initialError)
  const [saving, setSaving] = useState(false)
  const [testing, setTesting] = useState(false)
  const [report, setReport] = useState<DraftConnectionVerification | null>(null)
  // A save the core refused because it would delete mail that exists only here.
  const [confirmDestroy, setConfirmDestroy] = useState<number | null>(null)
  const retryable = useRef<{ connection: ConnectionInput; draft: AccountDraft } | null>(null)
  const pending = useRef(false)
  const alive = useRef(true)
  const test = useRef<AbortController | null>(null)
  const oldProxyAuth = account?.route.kind === 'custom' ? account.route.authentication : null

  useEffect(() => {
    alive.current = true
    return () => { alive.current = false; test.current?.abort(); test.current = null }
  }, [])

  // A saved POP3 account's two credentials; a new one has none yet.
  const savedPop3 = account?.authentication.kind === 'pop3' ? account.authentication.pop3 : null
  const savedSmtp = account?.authentication.kind === 'pop3' ? account.authentication.smtp : null
  const hasSmtp = draft.pop3Smtp
  // The first-sync option is spent once a complete round has finished; a new
  // account has not synced yet, so it is always open there.
  const firstSyncDone = Boolean(account && 'pop3' in account && account.pop3.initialSyncCompletedAt)

  function edit(update: (current: AccountDraft) => AccountDraft) {
    test.current?.abort()
    test.current = null
    setTesting(false)
    setReport(null)
    setError(null)
    onVerifiedChange?.(false)
    setDraft(update)
    onDirtyChange(true)
  }

  function change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    edit((current) => changeDraft(current, key, value))
  }

  function changeServer<K extends keyof ConnectionDraft>(protocol: 'pop3' | 'smtp', field: K, value: ConnectionDraft[K]) {
    edit((current) => changeDraftServer(current, protocol, field, value))
  }

  function setSmtp(enabled: boolean) {
    edit((current) => ({
      ...current,
      pop3Smtp: enabled,
      // Turning the server off behind a saved credential drops the field; turning
      // it on asks for one unless the account already had a working login.
      smtpPassword: { replace: enabled ? !savedSmtp?.credentialConfigured : true, value: '' },
    }))
  }

  function showFailure(failure: ClientFailure) {
    setError(failure)
    if (failure.field) requestAnimationFrame(() => document.getElementById(failure.field ?? '')?.focus())
  }

  async function testLogin(current: AccountDraft = draft) {
    if (testing || saving || pending.current) return
    setError(null)
    let connection: ConnectionInput
    try {
      connection = draftToConnection(current, account, provider)
    } catch (cause) {
      showFailure(clientFailure(cause))
      return
    }
    const controller = new AbortController()
    test.current = controller
    setTesting(true)
    setReport(null)
    onVerifiedChange?.(false)
    try {
      const result = await client.verifyDraftConnection(connection, controller.signal)
      if (!alive.current || test.current !== controller || controller.signal.aborted) return
      const passed = result.imap.status === 'verified' && (!current.pop3Smtp || result.smtp.status === 'verified')
      onVerifiedChange?.(passed)
      if (passed) {
        toast.success(t('accounts:verificationPassed'), { description: t(current.pop3Smtp ? 'accounts:verificationSucceeded' : 'accounts:pop3VerificationReceiveOnlySucceeded') })
        setReport(null)
      } else {
        toast.error(t('accounts:verificationNotPassed'), {
          description: failureText(result.imap.status === 'verified' ? result.smtp.code : result.imap.code),
        })
        setReport(result)
      }
    } catch (cause) {
      if (alive.current && test.current === controller && !controller.signal.aborted) {
        onVerifiedChange?.(false)
        toast.error(errorText(clientFailure(cause)))
        showFailure(clientFailure(cause))
      }
    } finally {
      if (alive.current && test.current === controller) { test.current = null; setTesting(false) }
    }
  }

  async function save() {
    if (pending.current) return
    test.current?.abort()
    test.current = null
    setTesting(false)
    setError(null)
    let connection: ConnectionInput
    try {
      connection = draftToConnection(draft, account, provider)
    } catch (cause) {
      setDraft(clearSecrets)
      showFailure(clientFailure(cause))
      return
    }
    await submit(connection, draft, false)
  }

  /**
   * Sends the connection. Changing the receive server of a saved account moves
   * it to a new source, which deletes mail that exists only here, so the core
   * asks first; the submitted draft is kept until that answer is settled.
   */
  async function submit(connection: ConnectionInput, submitted: AccountDraft, confirmed: boolean) {
    pending.current = true
    setSaving(true)
    onBusyChange(true)
    if (!confirmed) setDraft(clearSecrets)
    try {
      if (await onSubmit(connection, submitted, confirmed ? { confirmAuthoritativeDestroy: true } : undefined) === false) return
      retryable.current = null
      setConfirmDestroy(null)
      onDirtyChange(false)
    } catch (cause) {
      const failure = clientFailure(cause)
      if (account && failure.code === 'authoritativeDestroyConfirmationRequired') {
        // Keep exactly what was sent so confirming does not ask for the passwords again.
        retryable.current = { connection, draft: submitted }
        setConfirmDestroy(failure.affectedCount ?? 0)
      } else {
        retryable.current = null
        showFailure(failure)
      }
    } finally {
      pending.current = false
      if (alive.current) { setSaving(false); onBusyChange(false) }
    }
  }

  const proxySecretSupplied = draft.routeKind !== 'custom' || !draft.proxyAuth || draft.proxyPassword.replace
  const canTestLogin = !account || (draft.pop3Password.replace && (!hasSmtp || draft.smtpPassword.replace) && proxySecretSupplied)
  const failureNotice = error && (
    <ErrorNotice message={errorText(error)} detail={t('accounts:passwordsCleared')}
      actionLabel={error.code === 'conflict' && onReload ? t('accounts:reloadSettings') : undefined}
      onAction={error.code === 'conflict' ? onReload : undefined} />
  )

  return (
    <SettingsPage footerNotice={failureNotice} footer={<>
      {canTestLogin ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" disabled={saving || testing || !client.available} onClick={() => void testLogin()}>
            {t(testing ? 'accounts:testingLogin' : 'accounts:testLogin')}
          </Button>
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
        <Button onClick={() => void save()} disabled={saving || !client.available}>{saving ? submittingLabel : submitLabel}</Button>
      </div>
    </>}>
      <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1.5 px-4 py-3.5')}>
        <p className="text-sm font-medium">{t('accounts:pop3SetupTitle')}</p>
        <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:pop3SetupDescription')}</p>
      </div>
      <FieldSet disabled={saving} aria-label={t('accounts:emailAccountSettings')} aria-busy={saving} className="gap-5">
        <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-5 p-4')}>
          <TextField id="emailAddress" label={t('accounts:emailAddress')} description={t('accounts:emailAddressDescription')}
            value={draft.emailAddress} onChange={(value) => change('emailAddress', value)}
            placeholder="you@example.com" inputMode="email" error={error} />
          <div className="border-t border-(--settings-divider) pt-5">
            <PasswordField id="pop3Password" label={t('accounts:pop3IncomingPassword')} value={draft.pop3Password}
              onChange={(value: SecretDraft) => change('pop3Password', value)}
              canKeep={!!savedPop3?.credentialConfigured} error={error} />
          </div>
        </div>
        <ConnectionFields protocol="pop3" value={draft.pop3} emailAddress={draft.emailAddress} error={error} fixedEndpoint={false}
          onChange={(field, value) => changeServer('pop3', field, value)} />
        {/* The first complete round is the only moment this can apply, and it
            starts as soon as the account exists, so the choice belongs here.
            Once that round has finished, the option can change nothing. */}
        <SettingsGroup title={t('accounts:pop3FirstSyncTitle')} description={t('accounts:pop3FirstSyncHint')}>
          <Field orientation="horizontal" className="items-center gap-x-6">
            <FieldContent className="gap-1">
              <FieldLabel htmlFor="pop3.markHistoryRead" className="text-sm leading-snug font-medium">{t('accounts:pop3MarkHistoryRead')}</FieldLabel>
              <FieldDescription>{t(firstSyncDone ? 'accounts:pop3MarkHistoryReadSpent' : 'accounts:pop3MarkHistoryReadHint')}</FieldDescription>
            </FieldContent>
            <Switch id="pop3.markHistoryRead" checked={draft.pop3MarkHistoryRead} disabled={firstSyncDone}
              onCheckedChange={(value) => change('pop3MarkHistoryRead', value)} />
          </Field>
        </SettingsGroup>
        <SettingsGroup title={t('accounts:pop3OutgoingTitle')} description={t('accounts:pop3OutgoingDescription')}>
          <Field orientation="horizontal" className="items-center gap-x-6">
            <FieldContent className="gap-1">
              <FieldLabel htmlFor="pop3.smtp" className="text-sm leading-snug font-medium">{t('accounts:pop3SmtpToggle')}</FieldLabel>
              <FieldDescription>{t(hasSmtp ? 'accounts:pop3SmtpOnHint' : 'accounts:pop3SmtpOffHint')}</FieldDescription>
            </FieldContent>
            <Switch id="pop3.smtp" checked={hasSmtp} onCheckedChange={setSmtp} />
          </Field>
          {!hasSmtp && <p role="status" className="text-xs leading-relaxed text-muted-foreground">{t('accounts:pop3ReceiveOnlyHint')}</p>}
        </SettingsGroup>
        {hasSmtp && <>
          <ConnectionFields protocol="smtp" value={draft.smtp} emailAddress={draft.emailAddress} error={error} fixedEndpoint={false}
            onChange={(field, value) => changeServer('smtp', field, value)} />
          <div className={cn(SETTINGS_CARD_CLASS, 'p-4')}>
            <PasswordField id="smtpPassword" label={t('accounts:outgoingPassword')} value={draft.smtpPassword}
              onChange={(value) => change('smtpPassword', value)} canKeep={!!savedSmtp?.credentialConfigured} error={error} />
          </div>
        </>}
        <RouteFields draft={draft} change={change} error={error} oldProxyAuth={oldProxyAuth} />
      </FieldSet>
      {canTestLogin && report && (
        <div role="status" aria-live="polite" className={cn(SETTINGS_CARD_CLASS, 'p-4 text-sm')}>
          <div className="flex flex-col gap-2">
            <ReportRow label={t('accounts:verificationIncoming')} result={report.imap} host={draft.pop3.host.trim()}
              onTrust={(sha256) => {
                const trusted = changeDraftServer(draft, 'pop3', 'trustedCertificate', sha256)
                edit(() => trusted)
                void testLogin(trusted)
              }} />
            {hasSmtp && <ReportRow label={t('accounts:verificationOutgoing')} result={report.smtp} host={draft.smtp.host.trim()}
              onTrust={(sha256) => {
                const trusted = changeDraftServer(draft, 'smtp', 'trustedCertificate', sha256)
                edit(() => trusted)
                void testLogin(trusted)
              }} />}
          </div>
        </div>
      )}
      <AlertDialog open={confirmDestroy !== null} onOpenChange={(open) => {
        if (!open) { retryable.current = null; setConfirmDestroy(null) }
      }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('accounts:pop3SourceChangeTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('accounts:pop3SourceChangeDescription', { count: confirmDestroy ?? 0 })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('accounts:securityCancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => {
              const pendingSave = retryable.current
              retryable.current = null
              setConfirmDestroy(null)
              if (pendingSave) void submit(pendingSave.connection, pendingSave.draft, true)
            }}>{t('accounts:pop3SourceChangeConfirm')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}
