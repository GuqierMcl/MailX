import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useImperativeHandle, useRef, useState, type ReactNode, type Ref } from 'react'
import type { Account, ConnectionInput } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { DialogTitle } from '@/components/ui/dialog'
import { FieldDescription } from '@/components/ui/field'
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group'
import { SETTINGS_CARD_CLASS, SettingsPage } from '@/features/settings/settings-layout'
import { supports } from '@/lib/host/capabilities'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { randomUuid } from '@/lib/uuid'
import { clearSecrets, type AccountDraft } from './account-draft'
import { nextAccountColor } from './account-color'
import { ConnectionForm } from './connection-form'
import { EwsConnectionForm } from './ews-connection-form'
import { Pop3ConnectionForm } from './pop3-connection-form'
import { useLeaveGuard } from './leave-guard'
import { ProfileFields } from './profile-fields'
import { ProviderPicker } from './provider-picker'
import { SignInStep } from './sign-in-step'
import { filterProviders, type MailProvider } from './providers'

const STEP_COUNT = 3
/** Fields a failed create can blame on the profile step; anything else is the connection's. */
const PROFILE_FIELDS = new Set(['displayName', 'color', 'senderName', 'useProviderIcon'])

type Step =
  | { kind: 'method'; selected: MailProvider | null }
  | { kind: 'ews'; method: MailProvider; resume?: AccountDraft; error?: ClientFailure }
  | { kind: 'pop3'; method: MailProvider; resume?: AccountDraft; error?: ClientFailure }
  | { kind: 'connection'; method: MailProvider; resume?: AccountDraft; error?: ClientFailure }
  /** Step 2 of a browser sign-in provider: sign in first, the address is learned from it. */
  | { kind: 'signIn'; method: MailProvider; resume?: AccountDraft; error?: ClientFailure }
  | {
    kind: 'profile'
    method: MailProvider
    draft: AccountDraft
    /** A password provider's validated connection. */
    connection?: ConnectionInput
    /** A browser sign-in's live session and the mailbox the mail server opened with it. */
    signedIn?: { sessionId: string; emailAddress: string }
  }

export type AddAccountPreviewState = {
  step: 'method' | 'connect' | 'profile'
  provider: MailProvider | null
  verified: boolean
  emailAddress: string
  displayName: string
  color: string | null
  useProviderIcon: boolean
}

export type AddAccountFlowHandle = {
  /** Runs the unsaved-change guard and resets any pending login verification before closing. */
  requestClose: (onClose: () => void) => void
}

export type AddAccountFlowProps = {
  client: MailxClient
  /** Whether this flow is active; toggling false -> true resets all fields. */
  active: boolean
  /** Bump to reset the wizard while keeping it mounted (e.g. adding another mailbox). */
  resetKey?: number
  /** Existing accounts, so the suggested color differs from theirs. */
  accounts: Account[]
  /** Called once with the saved account; the caller decides where to go next. */
  onCreated: (account: Account) => void
  /** Embedded inside the Welcome Island instead of a modal dialog. */
  embedded?: boolean
  /** Optional leading action rendered in the step-1 footer when embedded (e.g. back to welcome). */
  leadingAction?: ReactNode
  /** Emits live wizard progress so a sibling preview pane can react in real time. */
  onStateChange?: (state: AddAccountPreviewState) => void
  ref?: Ref<AddAccountFlowHandle>
}

/**
 * Shared 3-step guided account flow (pick provider -> connect -> name & look).
 * Mounted inside `AddAccountDialog` for modal use and directly inside the
 * Welcome Island for first-run onboarding.
 */
export function AddAccountFlow({
  client,
  active,
  resetKey = 0,
  accounts,
  onCreated,
  embedded = false,
  leadingAction,
  onStateChange,
  ref,
}: AddAccountFlowProps) {
  useTranslation()
  const guard = useLeaveGuard()
  const [step, setStep] = useState<Step>({ kind: 'method', selected: null })
  const [providerQuery, setProviderQuery] = useState('')
  const [formVersion, setFormVersion] = useState(0)
  const [verificationResetVersion, setVerificationResetVersion] = useState(0)
  const [verified, setVerified] = useState(false)
  // Which way the last step change went, so the new step slides in from that side.
  const [direction, setDirection] = useState<'forward' | 'back'>('forward')
  const [displayName, setDisplayName] = useState('')
  const [nameTouched, setNameTouched] = useState(false)
  // Undefined follows the selected method's default; null is an explicit opt-out.
  const [colorChoice, setColorChoice] = useState<string | null | undefined>(undefined)
  const [senderName, setSenderName] = useState('')
  const [useProviderIcon, setUseProviderIcon] = useState(true)
  const [senderNameError, setSenderNameError] = useState<ClientFailure | null>(null)
  const [nameError, setNameError] = useState<ClientFailure | null>(null)
  const [saveError, setSaveError] = useState<ClientFailure | null>(null)
  const [saving, setSaving] = useState(false)
  // The signed-in host session waiting for its account to be named and created.
  const signedInSession = useRef<string | null>(null)
  // One request id per opening, so retrying a create that may have landed is safe.
  const [pendingRequestId, setPendingRequestId] = useState<string | null>(null)

  // Every fresh activation or resetKey bump starts over.
  const sessionToken = active ? `${resetKey}` : null
  const [lastSession, setLastSession] = useState<string | null>(sessionToken)
  if (sessionToken !== lastSession) {
    setLastSession(sessionToken)
    if (sessionToken !== null) {
      setStep({ kind: 'method', selected: null })
      setProviderQuery('')
      setDirection('forward')
      setVerified(false)
      setDisplayName('')
      setNameTouched(false)
      setColorChoice(undefined)
      setNameError(null)
      setSenderName('')
      setUseProviderIcon(true)
      setSenderNameError(null)
      setSaveError(null)
      guard.setDirty(false)
      setPendingRequestId(null)
    }
  }

  function dropSignedIn() {
    const id = signedInSession.current
    signedInSession.current = null
    if (id) void client.cancelOAuthAccount(id).catch(() => undefined)
  }

  // Deactivating or unmounting drops a signed-in session that never became an account.
  useEffect(() => {
    if (!active) dropSignedIn()
    return () => {
      dropSignedIn()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only activation and reset lifecycle matter
  }, [active, resetKey])

  // Anything typed past the provider list counts as unsaved.
  const unsaved = step.kind === 'profile' || guard.dirty
  useImperativeHandle(ref, () => ({
    requestClose: (onClose: () => void) => {
      setVerificationResetVersion((version) => version + 1)
      guard.leave(onClose, unsaved)
    },
  }), [guard, unsaved])

  const stepNumber = step.kind === 'method' ? 1 : step.kind === 'profile' ? 3 : 2
  const selectedMethod = step.kind === 'method' && step.selected && filterProviders([step.selected], providerQuery).length > 0
    ? step.selected : null
  const autoColor = step.kind !== 'method' && (
    accounts.length > 0 || step.method.id === null || step.method.connectionKind === 'ews'
  )
  const color = colorChoice !== undefined ? colorChoice : autoColor ? nextAccountColor(accounts) : null

  const previewStep: AddAccountPreviewState['step'] = step.kind === 'method' ? 'method' : step.kind === 'profile' ? 'profile' : 'connect'
  const previewProvider = step.kind === 'method' ? selectedMethod : step.method
  const previewEmail = step.kind === 'profile' ? (step.signedIn?.emailAddress ?? step.connection?.emailAddress ?? '') : ''

  useEffect(() => {
    onStateChange?.({
      step: previewStep,
      provider: previewProvider,
      verified,
      emailAddress: previewEmail,
      displayName,
      color,
      useProviderIcon,
    })
  }, [onStateChange, previewStep, previewProvider, verified, previewEmail, displayName, color, useProviderIcon])

  const showConnection = (
    method: MailProvider,
    resume?: AccountDraft,
    error?: ClientFailure,
    way: 'forward' | 'back' = 'forward',
    preferCustomOAuth = false,
  ) => {
    setDirection(way)
    setVerified(false)
    setStep(method.connectionKind === 'ews'
      ? { kind: 'ews', method, resume, error }
      : method.connectionKind === 'pop3'
      ? { kind: 'pop3', method, resume, error }
      : method.signIn || (preferCustomOAuth && Boolean(method.customOAuth) && supports('customOAuthClient'))
      ? { kind: 'signIn', method, resume, error }
      : { kind: 'connection', method, resume, error })
    setFormVersion((version) => version + 1)
  }

  const switchGmailMethod = (method: MailProvider, mode: 'appPassword' | 'customOAuth') => {
    setVerificationResetVersion((version) => version + 1)
    setDirection('forward')
    setVerified(false)
    guard.setDirty(false)
    setStep(mode === 'customOAuth'
      ? { kind: 'signIn', method }
      : { kind: 'connection', method })
    setFormVersion((version) => version + 1)
  }

  const renderMethodSwitcher = (method: MailProvider, current: 'appPassword' | 'customOAuth') => {
    if (!method.customOAuth || !supports('customOAuthClient')) return null
    return (
      <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 px-4 py-3.5')}>
        <p className="text-sm font-medium">{t('accounts:signInMethodLabel')}</p>
        <RadioGroup
          value={current}
          disabled={guard.busy}
          onValueChange={(value) => {
            if (value === 'appPassword' || value === 'customOAuth') {
              if (value !== current) switchGmailMethod(method, value)
            }
          }}
          aria-label={t('accounts:signInMethodLabel')}
          className="grid gap-2.5 sm:grid-cols-2"
        >
          <label
            htmlFor="gmail-method-app-password"
            className={cn(
              'flex cursor-pointer items-start gap-2.5 rounded-lg p-2.5 transition-colors hover:bg-foreground/[0.03]',
              current === 'appPassword' ? 'bg-foreground/[0.05]' : 'bg-foreground/[0.015]',
            )}
          >
            <RadioGroupItem id="gmail-method-app-password" value="appPassword" className="mt-0.5" />
            <span className="flex flex-col gap-0.5">
              <span className="text-sm leading-snug font-medium">{t('accounts:signInMethodAppPassword')}</span>
              <span className="text-xs leading-relaxed text-muted-foreground">{t('accounts:signInMethodAppPasswordHint')}</span>
            </span>
          </label>
          <label
            htmlFor="gmail-method-custom-oauth"
            className={cn(
              'flex cursor-pointer items-start gap-2.5 rounded-lg p-2.5 transition-colors hover:bg-foreground/[0.03]',
              current === 'customOAuth' ? 'bg-foreground/[0.05]' : 'bg-foreground/[0.015]',
            )}
          >
            <RadioGroupItem id="gmail-method-custom-oauth" value="customOAuth" className="mt-0.5" />
            <span className="flex flex-col gap-0.5">
              <span className="text-sm leading-snug font-medium">{t('accounts:signInMethodCustomOAuth')}</span>
              <span className="text-xs leading-relaxed text-muted-foreground">{t('accounts:signInMethodCustomOAuthHint')}</span>
            </span>
          </label>
        </RadioGroup>
      </div>
    )
  }

  const back = () => {
    // The chosen method stays selected, so going back and forth is one click.
    if (step.kind === 'connection' || step.kind === 'signIn' || step.kind === 'ews' || step.kind === 'pop3') {
      guard.leave(() => {
        setDirection('back')
        setVerified(false)
        setStep({ kind: 'method', selected: step.method })
      })
    }
    // Going back from the last step keeps everything, passwords included.
    else if (step.kind === 'profile') {
      // Going back from a browser sign-in ends that session; signing in again is a new one.
      dropSignedIn()
      showConnection(step.method, step.draft, undefined, 'back', Boolean(step.signedIn))
    }
  }

  const finish = async () => {
    if (step.kind !== 'profile' || saving) return
    const name = displayName.trim()
    if (!name) {
      setNameError({ code: 'validation', field: 'displayName', message: '' })
      document.getElementById('displayName')?.focus()
      return
    }
    setSaving(true)
    guard.setBusy(true)
    setSaveError(null)
    try {
      const requestId = pendingRequestId ?? randomUuid()
      if (!pendingRequestId) setPendingRequestId(requestId)
      const profile = { displayName: name, color, senderName: senderName.trim() || null, useProviderIcon, syncWindow: null, syncInterval: null, offlineWindow: null }
      let saved: Account
      if (step.signedIn) {
        // The address, servers and route come from the host's session, not from this page.
        saved = await client.createOAuthAccount({ sessionId: step.signedIn.sessionId, requestId, profile })
        signedInSession.current = null
      } else if (step.connection) {
        saved = await client.createAccount({ requestId, config: { ...step.connection, providerId: step.method.id, ...profile } })
      } else return
      guard.setDirty(false)
      onCreated(saved)
    } catch (cause) {
      const failure = clientFailure(cause)
      if (failure.code === 'oauthSessionExpired') {
        // The signed-in session ran out (or ended): sign in again from the step before.
        signedInSession.current = null
        showConnection(step.method, clearSecrets(step.draft), failure, 'back', Boolean(step.signedIn))
      } else if (failure.field === 'displayName') setNameError(failure)
      else if (failure.field === 'senderName') setSenderNameError(failure)
      else if (step.connection && failure.field && !PROFILE_FIELDS.has(failure.field)) {
        // The connection was rejected: go back to it with the error. The
        // passwords were in the failed request and must be entered again.
        showConnection(step.method, clearSecrets(step.draft), failure, 'back')
      } else setSaveError(failure)
    } finally {
      setSaving(false)
      guard.setBusy(false)
    }
  }

  return (
    <>
      <header className={cn('flex shrink-0 items-baseline gap-2', embedded ? 'px-5 pt-4 pb-2.5' : 'px-6 pt-5 pb-3 pr-12')}>
        {embedded ? (
          <h3 className="shrink-0 text-base font-semibold tracking-tight">{t('accounts:addAccount')}</h3>
        ) : (
          <DialogTitle className="shrink-0 text-lg font-semibold tracking-tight">{t('accounts:addAccount')}</DialogTitle>
        )}
        {step.kind !== 'method' && <span className="min-w-0 truncate text-sm text-muted-foreground">{step.method.name}</span>}
        <span className="ml-auto shrink-0 whitespace-nowrap text-xs text-muted-foreground tabular-nums">{t('accounts:stepProgress', { step: stepNumber, total: STEP_COUNT })}</span>
      </header>
      {/* Keyed by step so each change replays the slide; skipped when reduced motion is preferred. */}
      <div key={step.kind} className={cn(
        'flex min-h-0 flex-1 flex-col overflow-hidden duration-200 ease-out animate-in fade-in-0 motion-reduce:animate-none',
        direction === 'forward' ? 'slide-in-from-right-6' : 'slide-in-from-left-6',
      )}>
        {step.kind === 'method' && (
          <>
            <ProviderPicker selected={step.selected} query={providerQuery} onQueryChange={setProviderQuery}
              onSelect={(selected) => setStep({ kind: 'method', selected })} onAdvance={showConnection} />
            <footer className={cn(
              'flex shrink-0 items-center justify-between gap-4 px-6 py-3.5',
              embedded ? 'bg-transparent' : 'border-t border-(--settings-divider) bg-(--settings-canvas)/95 backdrop-blur-xs',
            )}>
              <div>{leadingAction}</div>
              <Button disabled={!selectedMethod} onClick={() => selectedMethod && showConnection(selectedMethod)}>{t('accounts:next')}</Button>
            </footer>
          </>
        )}
        {step.kind === 'ews' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <EwsConnectionForm key={formVersion} client={client} account={null}
              initialDraft={step.resume} initialError={step.error}
              submitLabel={t('accounts:next')} submittingLabel={t('accounts:next')}
              onBack={back} onBusyChange={guard.setBusy} onDirtyChange={(dirty) => dirty && guard.setDirty(true)}
              onVerifiedChange={setVerified}
              onSubmit={(connection, draft) => {
                setDirection('forward')
                setStep({ kind: 'profile', method: step.method, connection, draft })
                if (!nameTouched) setDisplayName(connection.emailAddress)
                setNameError(null)
                setSaveError(null)
                guard.setDirty(true)
              }} />
          </div>
        )}
        {step.kind === 'pop3' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <Pop3ConnectionForm key={formVersion} client={client} account={null} provider={step.method}
              initialDraft={step.resume} initialError={step.error}
              submitLabel={t('accounts:next')} submittingLabel={t('accounts:next')}
              onBack={back} onBusyChange={guard.setBusy} onDirtyChange={(dirty) => dirty && guard.setDirty(true)}
              onVerifiedChange={setVerified}
              onSubmit={(connection, draft) => {
                setDirection('forward')
                setStep({ kind: 'profile', method: step.method, connection, draft })
                if (!nameTouched) setDisplayName(connection.emailAddress)
                setNameError(null)
                setSaveError(null)
                guard.setDirty(true)
              }} />
          </div>
        )}
        {step.kind === 'connection' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <ConnectionForm
              key={formVersion}
              account={null}
              provider={step.method}
              verificationClient={client}
              verificationResetKey={`${active}:${resetKey}:${verificationResetVersion}`}
              onOpenHelp={() => client.openProviderHelp(step.method.id ?? '')}
              initialDraft={step.resume}
              initialError={step.error}
              headerSlot={renderMethodSwitcher(step.method, 'appPassword')}
              intro={step.method.signIn
                ? { title: step.method.signIn.title, description: step.method.signIn.description }
                : step.method.setup
                ? { title: step.method.setup.title, description: step.method.setup.description }
                : { title: t('accounts:manualSetup'), description: t('accounts:serverParametersHint') }}
              submitLabel={t('accounts:next')}
              submittingLabel={t('accounts:next')}
              onBack={back}
              onBusyChange={guard.setBusy}
              onDirtyChange={(dirty) => dirty && guard.setDirty(true)}
              onVerifiedChange={setVerified}
              onSubmit={(connection, draft) => {
                if (!nameTouched) setDisplayName(connection.emailAddress)
                setNameError(null)
                setSaveError(null)
                setDirection('forward')
                setStep({ kind: 'profile', method: step.method, connection, draft })
              }}
            />
          </div>
        )}
        {step.kind === 'signIn' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <SignInStep
              key={formVersion}
              client={client}
              provider={step.method}
              headerSlot={renderMethodSwitcher(step.method, 'customOAuth')}
              initialDraft={step.resume}
              initialError={step.error}
              onBack={back}
              onBusyChange={guard.setBusy}
              onDirtyChange={(dirty) => dirty && guard.setDirty(true)}
              onSignedIn={({ sessionId, emailAddress, draft }) => {
                signedInSession.current = sessionId
                setVerified(true)
                if (!nameTouched) setDisplayName(emailAddress)
                setNameError(null)
                setSaveError(null)
                setDirection('forward')
                setStep({ kind: 'profile', method: step.method, draft, signedIn: { sessionId, emailAddress } })
              }}
            />
          </div>
        )}
        {step.kind === 'profile' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <SettingsPage footerNotice={saveError && <ErrorNotice message={errorText(saveError)} />} footer={<>
              <FieldDescription className={!saving ? 'select-text' : undefined}>{saving ? t('accounts:savingSecurely') : t('accounts:mailboxAddress', { address: step.signedIn?.emailAddress ?? step.connection?.emailAddress ?? '' })}</FieldDescription>
              <div className="flex shrink-0 gap-2">
                <Button variant="outline" onClick={back} disabled={saving}>{t('accounts:back')}</Button>
                <Button onClick={() => void finish()} disabled={saving || !client.available}>{saving ? t('accounts:savingEllipsis') : t('accounts:finish')}</Button>
              </div>
            </>}>
              <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1 px-4 py-3.5')}>
                <p className="text-sm font-medium">{t('accounts:nameMailbox')}</p>
                <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:nameMailboxDescription')}</p>
              </div>
              <div className={cn(SETTINGS_CARD_CLASS, 'p-4')}>
                <ProfileFields
                  displayName={displayName}
                  color={color}
                  providerId={step.method.id}
                  useProviderIcon={useProviderIcon}
                  onUseProviderIconChange={setUseProviderIcon}
                  nameError={nameError}
                  senderName={senderName}
                  senderNameError={senderNameError}
                  onSenderNameChange={(value) => {
                    setSenderName(value)
                    setSenderNameError(null)
                  }}
                  disabled={saving}
                  onDisplayNameChange={(value) => {
                    setDisplayName(value)
                    setNameTouched(true)
                    setNameError(null)
                  }}
                  onColorChange={setColorChoice}
                />
              </div>
            </SettingsPage>
          </div>
        )}
      </div>
      {guard.confirm}
    </>
  )
}
