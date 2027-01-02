import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useImperativeHandle, useRef, useState, type ReactNode, type Ref } from 'react'
import type { Account, ConnectionInput, MicrosoftCloud, ResolvedOAuthMailProtocol } from '@/generated/accounts'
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
import {
  clearMicrosoftTokenSecrets,
  type MicrosoftTokenDraft,
} from './microsoft-token-draft'
import { MicrosoftTokenStep } from './microsoft-token-step'
import { MicrosoftBatchImportStep } from './microsoft-batch-import-step'
import {
  filterProviders,
  MICROSOFT_PERSONAL_PROVIDER,
  MICROSOFT_WORK_PROVIDER,
  type MailProvider,
} from './providers'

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
  /** Step 2 for Microsoft existing OAuth token login (`Client ID` + `Refresh Token`). */
  | { kind: 'microsoftToken'; method: MailProvider; resume?: MicrosoftTokenDraft; error?: ClientFailure }
  /** Inline 3-stage batch import for Microsoft OAuth token lists. */
  | { kind: 'microsoftBatch'; method: MailProvider; initialText?: string }
  | {
    kind: 'profile'
    method: MailProvider
    draft: AccountDraft
    /** A password provider's validated connection. */
    connection?: ConnectionInput
    /** A browser sign-in or imported-token session waiting to be named and saved. */
    signedIn?: {
      sessionId: string
      emailAddress: string
      origin: 'signIn' | 'microsoftToken'
      tokenDraft?: MicrosoftTokenDraft
      protocol?: ResolvedOAuthMailProtocol
      canWrite?: boolean
      canSend?: boolean
    }
  }

export type AddAccountPreviewState = {
  step: 'method' | 'connect' | 'profile'
  provider: MailProvider | null
  verified: boolean
  emailAddress: string
  displayName: string
  color: string | null
  useProviderIcon: boolean
  /** True while the inline Microsoft batch importer is mounted so Onboarding never swaps it out mid-run. */
  batchActive?: boolean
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
  /** Called when inline batch import completes (or closes after creating >= 1 account). */
  onBatchFinished?: (accounts: Account[]) => void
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
  onBatchFinished,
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
  // Accounts created inside the inline batch importer before the user clicks Finish/Close.
  const batchCreatedRef = useRef<Account[]>([])
  // One request id per opening, so retrying a create that may have landed is safe.
  const [pendingRequestId, setPendingRequestId] = useState<string | null>(null)
  const [microsoftCloud, setMicrosoftCloud] = useState<MicrosoftCloud>('global')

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
      setMicrosoftCloud('global')
    }
  }

  function dropSignedIn() {
    const id = signedInSession.current
    signedInSession.current = null
    if (id) void client.cancelOAuthAccount(id).catch(() => undefined)
  }

  // Deactivating or unmounting drops a signed-in session that never became an account.
  useEffect(() => {
    batchCreatedRef.current = []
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
      guard.leave(() => {
        const created = batchCreatedRef.current
        if (created.length > 0) {
          batchCreatedRef.current = []
          if (onBatchFinished) {
            onBatchFinished(created)
            return
          }
          onCreated(created[created.length - 1])
          return
        }
        onClose()
      }, unsaved)
    },
  }), [guard, unsaved, onBatchFinished, onCreated])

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
  const batchActive = step.kind === 'microsoftBatch'

  useEffect(() => {
    onStateChange?.({
      step: previewStep,
      provider: previewProvider,
      verified,
      emailAddress: previewEmail,
      displayName,
      color,
      useProviderIcon,
      batchActive,
    })
  }, [onStateChange, previewStep, previewProvider, verified, previewEmail, displayName, color, useProviderIcon, batchActive])

  const isMicrosoftProvider = (method: MailProvider) =>
    method.id === 'microsoft-personal' || method.id === 'microsoft-work'

  const showConnection = (
    method: MailProvider,
    resume?: AccountDraft,
    error?: ClientFailure,
    way: 'forward' | 'back' = 'forward',
    preferCustomOAuth = false,
  ) => {
    setDirection(way)
    setVerified(false)
    setPendingRequestId(null)
    setStep(method.connectionKind === 'ews'
      ? { kind: 'ews', method, resume, error }
      : method.connectionKind === 'pop3'
      ? { kind: 'pop3', method, resume, error }
      : method.signIn || (preferCustomOAuth && Boolean(method.customOAuth) && supports('customOAuthClient'))
      ? { kind: 'signIn', method, resume, error }
      : { kind: 'connection', method, resume, error })
    setFormVersion((version) => version + 1)
  }

  const showMicrosoftToken = (
    method: MailProvider,
    resume?: MicrosoftTokenDraft,
    error?: ClientFailure,
    way: 'forward' | 'back' = 'forward',
  ) => {
    setDirection(way)
    setVerified(false)
    setPendingRequestId(null)
    setStep({ kind: 'microsoftToken', method, resume, error })
    setFormVersion((version) => version + 1)
  }

  const switchGmailMethod = (method: MailProvider, mode: 'appPassword' | 'customOAuth') => {
    setVerificationResetVersion((version) => version + 1)
    setDirection('forward')
    setVerified(false)
    guard.setDirty(false)
    setPendingRequestId(null)
    setStep(mode === 'customOAuth'
      ? { kind: 'signIn', method }
      : { kind: 'connection', method })
    setFormVersion((version) => version + 1)
  }

  const switchMicrosoftMethod = (method: MailProvider, mode: 'browser' | 'token') => {
    setVerificationResetVersion((version) => version + 1)
    setDirection('forward')
    setVerified(false)
    guard.setDirty(false)
    setPendingRequestId(null)
    setStep(mode === 'token'
      ? { kind: 'microsoftToken', method }
      : { kind: 'signIn', method })
    setFormVersion((version) => version + 1)
  }

  const switchMicrosoftCloud = (cloud: MicrosoftCloud) => {
    setVerificationResetVersion((version) => version + 1)
    setVerified(false)
    guard.setDirty(false)
    setPendingRequestId(null)
    setMicrosoftCloud(cloud)
    setStep((current) => {
      if (current.kind === 'signIn' || current.kind === 'microsoftToken') {
        return { kind: current.kind, method: current.method }
      }
      if (current.kind === 'microsoftBatch') {
        return { kind: 'microsoftBatch', method: current.method }
      }
      return current
    })
  }

  const renderMicrosoftCloudSwitcher = (method: MailProvider) => {
    if (method.id !== 'microsoft-work') return null
    return (
      <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 px-4 py-3.5')}>
        <p className="text-sm font-medium">{t('accounts:msCloudLabel')}</p>
        <RadioGroup
          value={microsoftCloud}
          disabled={guard.busy}
          onValueChange={(value) => {
            if ((value === 'global' || value === 'china21Vianet') && value !== microsoftCloud) {
              switchMicrosoftCloud(value)
            }
          }}
          aria-label={t('accounts:msCloudLabel')}
          className="grid gap-2.5 sm:grid-cols-2"
        >
          <label
            htmlFor="ms-cloud-global"
            className={cn(
              'flex cursor-pointer items-start gap-2.5 rounded-lg p-2.5 transition-colors hover:bg-foreground/[0.03]',
              microsoftCloud === 'global' ? 'bg-foreground/[0.05]' : 'bg-foreground/[0.015]',
            )}
          >
            <RadioGroupItem id="ms-cloud-global" value="global" className="mt-0.5" />
            <span className="flex flex-col gap-0.5">
              <span className="text-sm leading-snug font-medium">{t('accounts:msCloudGlobal')}</span>
              <span className="text-xs leading-relaxed text-muted-foreground">{t('accounts:msCloudGlobalHint')}</span>
            </span>
          </label>
          <label
            htmlFor="ms-cloud-china"
            className={cn(
              'flex cursor-pointer items-start gap-2.5 rounded-lg p-2.5 transition-colors hover:bg-foreground/[0.03]',
              microsoftCloud === 'china21Vianet' ? 'bg-foreground/[0.05]' : 'bg-foreground/[0.015]',
            )}
          >
            <RadioGroupItem id="ms-cloud-china" value="china21Vianet" className="mt-0.5" />
            <span className="flex flex-col gap-0.5">
              <span className="text-sm leading-snug font-medium">{t('accounts:msCloudChina21Vianet')}</span>
              <span className="text-xs leading-relaxed text-muted-foreground">{t('accounts:msCloudChina21VianetHint')}</span>
            </span>
          </label>
        </RadioGroup>
      </div>
    )
  }

  const renderMicrosoftMethodSwitcher = (method: MailProvider, current: 'browser' | 'token') => {
    if (!isMicrosoftProvider(method)) return null
    return (
      <>
        {renderMicrosoftCloudSwitcher(method)}
        <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 px-4 py-3.5')}>
          <p className="text-sm font-medium">{t('accounts:signInMethodLabel')}</p>
          <RadioGroup
            value={current}
            disabled={guard.busy}
            onValueChange={(value) => {
              if (value === 'browser' || value === 'token') {
                if (value !== current) switchMicrosoftMethod(method, value)
              }
            }}
            aria-label={t('accounts:signInMethodLabel')}
            className="grid gap-2.5 sm:grid-cols-2"
          >
            <label
              htmlFor="ms-method-browser"
              className={cn(
                'flex cursor-pointer items-start gap-2.5 rounded-lg p-2.5 transition-colors hover:bg-foreground/[0.03]',
                current === 'browser' ? 'bg-foreground/[0.05]' : 'bg-foreground/[0.015]',
              )}
            >
              <RadioGroupItem id="ms-method-browser" value="browser" className="mt-0.5" />
              <span className="flex flex-col gap-0.5">
                <span className="text-sm leading-snug font-medium">{t('accounts:msSignInMethodBrowser')}</span>
                <span className="text-xs leading-relaxed text-muted-foreground">{t('accounts:msSignInMethodBrowserHint')}</span>
              </span>
            </label>
            <label
              htmlFor="ms-method-token"
              className={cn(
                'flex cursor-pointer items-start gap-2.5 rounded-lg p-2.5 transition-colors hover:bg-foreground/[0.03]',
                current === 'token' ? 'bg-foreground/[0.05]' : 'bg-foreground/[0.015]',
              )}
            >
              <RadioGroupItem id="ms-method-token" value="token" className="mt-0.5" />
              <span className="flex flex-col gap-0.5">
                <span className="text-sm leading-snug font-medium">{t('accounts:msSignInMethodToken')}</span>
                <span className="text-xs leading-relaxed text-muted-foreground">{t('accounts:msSignInMethodTokenHint')}</span>
              </span>
            </label>
          </RadioGroup>
        </div>
      </>
    )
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
    if (step.kind === 'connection' || step.kind === 'signIn' || step.kind === 'ews' || step.kind === 'pop3' || step.kind === 'microsoftToken') {
      guard.leave(() => {
        setDirection('back')
        setVerified(false)
        setPendingRequestId(null)
        setMicrosoftCloud('global')
        setStep({ kind: 'method', selected: step.method })
      })
    } else if (step.kind === 'microsoftBatch') {
      guard.leave(() => {
        batchCreatedRef.current = []
        showMicrosoftToken(step.method, undefined, undefined, 'back')
      })
    }
    // Going back from the last step keeps everything, passwords included.
    else if (step.kind === 'profile') {
      // Going back from a browser sign-in or token verification ends that session.
      dropSignedIn()
      if (step.signedIn?.origin === 'microsoftToken') {
        showMicrosoftToken(
          step.method,
          step.signedIn.tokenDraft ? clearMicrosoftTokenSecrets(step.signedIn.tokenDraft) : undefined,
          undefined,
          'back',
        )
      } else {
        showConnection(step.method, step.draft, undefined, 'back', Boolean(step.signedIn))
      }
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
        if (step.signedIn?.origin === 'microsoftToken') {
          showMicrosoftToken(
            step.method,
            step.signedIn.tokenDraft ? clearMicrosoftTokenSecrets(step.signedIn.tokenDraft) : undefined,
            failure,
            'back',
          )
        } else {
          showConnection(step.method, clearSecrets(step.draft), failure, 'back', Boolean(step.signedIn))
        }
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
              key={`${formVersion}:${step.method.id === 'microsoft-work' ? microsoftCloud : 'global'}`}
              client={client}
              provider={step.method}
              microsoftCloud={step.method.id === 'microsoft-work' ? microsoftCloud : 'global'}
              headerSlot={isMicrosoftProvider(step.method)
                ? renderMicrosoftMethodSwitcher(step.method, 'browser')
                : renderMethodSwitcher(step.method, 'customOAuth')}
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
                setStep({
                  kind: 'profile',
                  method: step.method,
                  draft,
                  signedIn: { sessionId, emailAddress, origin: 'signIn' },
                })
              }}
            />
          </div>
        )}
        {step.kind === 'microsoftToken' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <MicrosoftTokenStep
              key={`${formVersion}:${step.method.id === 'microsoft-work' ? microsoftCloud : 'global'}`}
              client={client}
              provider={step.method}
              microsoftCloud={step.method.id === 'microsoft-work' ? microsoftCloud : 'global'}
              headerSlot={renderMicrosoftMethodSwitcher(step.method, 'token')}
              initialTokenDraft={step.resume}
              initialError={step.error}
              onBack={back}
              onBusyChange={guard.setBusy}
              onDirtyChange={(dirty) => dirty && guard.setDirty(true)}
              onOpenBatch={(initialText) => {
                batchCreatedRef.current = []
                guard.setDirty(Boolean(initialText?.trim()))
                setDirection('forward')
                setStep({ kind: 'microsoftBatch', method: step.method, initialText })
                setFormVersion((version) => version + 1)
              }}
              onVerified={({ verification, sanitizedDraft }) => {
                signedInSession.current = verification.sessionId
                setVerified(true)
                if (!nameTouched) setDisplayName(verification.emailAddress)
                setNameError(null)
                setSaveError(null)
                setDirection('forward')
                const resolvedMethod = verification.providerId === 'microsoft-work'
                  ? MICROSOFT_WORK_PROVIDER
                  : verification.providerId === 'microsoft-personal'
                    ? MICROSOFT_PERSONAL_PROVIDER
                    : step.method
                setStep({
                  kind: 'profile',
                  method: resolvedMethod,
                  draft: clearSecrets(sanitizedDraft.routeDraft),
                  signedIn: {
                    sessionId: verification.sessionId,
                    emailAddress: verification.emailAddress,
                    origin: 'microsoftToken',
                    tokenDraft: sanitizedDraft,
                    protocol: verification.protocol,
                    canWrite: verification.canWrite,
                    canSend: verification.canSend,
                  },
                })
              }}
            />
          </div>
        )}
        {step.kind === 'microsoftBatch' && (
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            <MicrosoftBatchImportStep
              key={`${formVersion}:${step.method.id === 'microsoft-work' ? microsoftCloud : 'global'}`}
              client={client}
              provider={step.method}
              microsoftCloud={step.method.id === 'microsoft-work' ? microsoftCloud : 'global'}
              headerSlot={renderMicrosoftCloudSwitcher(step.method)}
              accounts={accounts}
              initialText={step.initialText}
              onBack={back}
              onBusyChange={guard.setBusy}
              onDirtyChange={(dirty) => guard.setDirty(dirty)}
              onCreatedAccountsChange={(created) => {
                batchCreatedRef.current = created
              }}
              onFinished={(created) => {
                batchCreatedRef.current = []
                guard.setDirty(false)
                if (created.length === 0 && embedded) {
                  showMicrosoftToken(step.method, undefined, undefined, 'back')
                  return
                }
                if (onBatchFinished) {
                  onBatchFinished(created)
                } else if (created.length > 0) {
                  onCreated(created[created.length - 1])
                } else {
                  showMicrosoftToken(step.method, undefined, undefined, 'back')
                }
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
              {step.signedIn?.origin === 'microsoftToken' && (step.signedIn.canSend === false || step.signedIn.canWrite === false) && (
                <div role="status" className="rounded-xl bg-amber-500/10 px-4 py-3 text-xs leading-relaxed text-foreground">
                  {step.signedIn.canWrite === false && step.signedIn.canSend !== false
                    ? t('accounts:msTokenReadSendNotice')
                    : step.signedIn.canWrite === false
                      ? t('accounts:msTokenReadOnlyNotice')
                      : t('accounts:msTokenNoSendNotice')}
                </div>
              )}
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
