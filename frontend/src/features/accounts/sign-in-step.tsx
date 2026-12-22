import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useRef, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { FieldDescription, FieldSet } from '@/components/ui/field'
import { SETTINGS_CARD_CLASS, SettingsPage } from '@/features/settings/settings-layout'
import { clientFailure, type ClientFailure, type MailxClient, type OAuthDeviceCodePrompt } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { changeDraft, draftToRoute, initialDraft, type AccountDraft } from './account-draft'
import { RouteFields, TextField } from './connection-form'
import type { MailProvider } from './providers'

type SignInStepProps = {
  client: MailxClient
  /** A provider that signs in in the browser (`signIn` is set). */
  provider: MailProvider
  /** Network settings to come back to, e.g. after the last step sent the user back here. */
  initialDraft?: AccountDraft
  /** Why the user is back here, e.g. the signed-in session ran out. */
  initialError?: ClientFailure | null
  /** The browser returned and the mail server opened the mailbox; the session stays alive for naming. */
  onSignedIn(result: { sessionId: string; emailAddress: string; draft: AccountDraft }): void
  onBack(): void
  /** Busy only while a quick check runs, so the dialog can still be closed while the browser is open. */
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
}

type Phase =
  | { kind: 'idle' }
  | { kind: 'waiting'; deviceCode?: OAuthDeviceCodePrompt }
  /** Signed in, but no mailbox yet: ask for the address. */
  | { kind: 'needsMailbox'; sessionId: string; refusedSuggestion: boolean }
  | { kind: 'checking'; sessionId: string; refusedSuggestion: boolean }

const OAUTH_ROUTE_ERROR_CODES = new Set<string>([
  'oauthMailboxNetwork',
  'oauthMailboxProxy',
  'oauthMailboxTls',
  'oauthMailboxTimeout',
  'oauthProxy',
])

function openVerificationUrl(rawUrl: string): void {
  try {
    const parsed = new URL(rawUrl)
    if (parsed.protocol === 'https:' || parsed.protocol === 'http:') {
      window.open(parsed.toString(), '_blank', 'noopener,noreferrer')
    }
  } catch {
    // Ignore malformed verification URLs cleanly.
  }
}

/**
 * Step 2 for browser sign-in providers. There is no address to type first: the
 * user signs in, and MailX learns the address from the sign-in. Only when the
 * provider's mail server won't open that mailbox does it ask for the address,
 * and then it reuses the sign-in it already has instead of opening the browser
 * again.
 */
export function SignInStep({ client, provider, initialDraft: resume, initialError = null, onSignedIn, onBack, onBusyChange, onDirtyChange }: SignInStepProps) {
  useTranslation()
  const setup = provider.signIn
  const [draft, setDraft] = useState(() => resume ?? initialDraft(null, provider))
  const [phase, setPhase] = useState<Phase>({ kind: 'idle' })
  const [address, setAddress] = useState('')
  const [copiedCode, setCopiedCode] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(initialError)
  const [advanced, setAdvanced] = useState(!!resume)
  // The live host session, and whether the user already gave up on it.
  const session = useRef<{ id: string | null; canceled: boolean } | null>(null)
  const alive = useRef(true)
  // A session handed to the next step must outlive this component.
  const handedOff = useRef(false)

  function abandon() {
    const current = session.current
    session.current = null
    if (!current) return
    current.canceled = true
    if (current.id) void client.cancelOAuthAccount(current.id).catch(() => undefined)
  }

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
      onBusyChange(false)
      if (!handedOff.current) abandon()
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- only the unmount matters
  }, [])

  function change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    setDraft((current) => changeDraft(current, key, value))
    onDirtyChange(true)
    setError(null)
  }

  function finished(sessionId: string, emailAddress: string) {
    handedOff.current = true
    session.current = null
    onBusyChange(false)
    onSignedIn({ sessionId, emailAddress, draft })
  }

  function fail(cause: unknown) {
    const failure = clientFailure(cause)
    session.current = null
    onBusyChange(false)
    setPhase({ kind: 'idle' })
    setError(failure)
    if (OAUTH_ROUTE_ERROR_CODES.has(failure.code)) setAdvanced(true)
    if (failure.field) requestAnimationFrame(() => document.getElementById(failure.field!)?.focus())
  }

  async function start() {
    if (phase.kind !== 'idle') return
    setError(null)
    let route
    try {
      route = draftToRoute(draft)
    } catch (cause) {
      setAdvanced(true)
      fail(cause)
      return
    }
    const mine = { id: null as string | null, canceled: false }
    session.current = mine
    setCopiedCode(false)
    setPhase({ kind: 'waiting' })
    try {
      const handle = await client.beginOAuthAccount({ providerId: provider.id ?? '', route })
      mine.id = handle.sessionId
      // Canceled while the page was still opening.
      if (mine.canceled) {
        await client.cancelOAuthAccount(handle.sessionId).catch(() => undefined)
        return
      }
      if (alive.current && handle.deviceCode) {
        setPhase({ kind: 'waiting', deviceCode: handle.deviceCode })
      }
      const result = await client.finishOAuthAccount(handle.sessionId)
      if (!alive.current || mine.canceled) return
      if (result.kind === 'verified') finished(handle.sessionId, result.emailAddress)
      else {
        setAddress(result.suggestion ?? '')
        setPhase({ kind: 'needsMailbox', sessionId: handle.sessionId, refusedSuggestion: result.suggestion !== null })
      }
    } catch (cause) {
      // The user canceled: stay here without an error.
      if (alive.current && !mine.canceled) fail(cause)
    }
  }

  async function confirm() {
    if (phase.kind !== 'needsMailbox') return
    const { sessionId, refusedSuggestion } = phase
    setError(null)
    setPhase({ kind: 'checking', sessionId, refusedSuggestion })
    onBusyChange(true)
    try {
      const result = await client.confirmOAuthMailbox({ sessionId, emailAddress: address.trim() })
      if (!alive.current) return
      if (result.kind === 'verified') finished(sessionId, result.emailAddress)
      else {
        setAddress(result.suggestion ?? address)
        onBusyChange(false)
        setPhase({ kind: 'needsMailbox', sessionId, refusedSuggestion: result.suggestion !== null || refusedSuggestion })
      }
    } catch (cause) {
      if (!alive.current) return
      const failure = clientFailure(cause)
      onBusyChange(false)
      // A refused address can be fixed and tried again; anything else leaves
      // `needsMailbox`, so drop the live backend session before returning to idle.
      if (failure.code === 'oauthMailboxRefused') {
        setError(failure)
        setPhase({ kind: 'needsMailbox', sessionId, refusedSuggestion })
        requestAnimationFrame(() => document.getElementById('emailAddress')?.focus())
      } else {
        abandon()
        fail(cause)
      }
    }
  }

  function cancel() {
    abandon()
    setPhase({ kind: 'idle' })
  }

  const waiting = phase.kind === 'waiting'
  const deviceCode = phase.kind === 'waiting' ? phase.deviceCode : undefined
  const askingAddress = phase.kind === 'needsMailbox' || phase.kind === 'checking'
  const checking = phase.kind === 'checking'
  const addressError = askingAddress && error?.code === 'oauthMailboxRefused' ? { ...error, field: 'emailAddress' } as ClientFailure : null

  async function copyDeviceCode(code: string) {
    try {
      await navigator.clipboard.writeText(code)
      if (alive.current) {
        setCopiedCode(true)
        window.setTimeout(() => {
          if (alive.current) setCopiedCode(false)
        }, 2000)
      }
    } catch {
      // Clipboard may be unavailable; user can still select the monospace code directly.
    }
  }

  return (
    <SettingsPage footerNotice={error && !addressError && <ErrorNotice message={errorText(error)} />} footer={waiting ? <>
      <FieldDescription>{t('accounts:browserSignInNote')}</FieldDescription>
      <Button variant="outline" onClick={cancel}>{t('accounts:cancelSignIn')}</Button>
    </> : askingAddress ? <>
      <FieldDescription>{t('accounts:browserSignInNote')}</FieldDescription>
      <div className="flex shrink-0 gap-2">
        <Button variant="outline" onClick={() => { abandon(); onBack() }} disabled={checking}>{t('accounts:back')}</Button>
        <Button onClick={() => void confirm()} disabled={checking || !address.trim()}>{checking ? t('accounts:checkingAddress') : t('accounts:next')}</Button>
      </div>
    </> : <>
      <FieldDescription>{t('accounts:browserSignInNote')}</FieldDescription>
      <div className="flex shrink-0 gap-2">
        <Button variant="outline" onClick={onBack}>{t('accounts:back')}</Button>
        <Button onClick={() => void start()} disabled={!client.available}>{t('accounts:signInInBrowser')}</Button>
      </div>
    </>}>
      <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1 px-4 py-3.5')}>
        <p className="text-sm font-medium">{setup?.title}</p>
        <p className="text-xs leading-relaxed text-muted-foreground">{setup?.description}</p>
      </div>
      {waiting && deviceCode ? (
        <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 px-4 py-3.5')}>
          <div className="flex flex-col gap-1">
            <p className="text-sm font-medium">{t('accounts:deviceCodeTitle')}</p>
            <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:deviceCodeDescription')}</p>
          </div>
          <div className="flex flex-wrap items-center gap-2 rounded-lg border border-border/70 bg-muted/40 px-3 py-2.5">
            <code className="select-all font-mono text-lg font-semibold tracking-widest text-foreground">
              {deviceCode.userCode}
            </code>
            <Button type="button" variant="outline" size="sm" className="ml-auto" onClick={() => void copyDeviceCode(deviceCode.userCode)}>
              {copiedCode ? t('accounts:deviceCodeCopied') : t('accounts:deviceCodeCopy')}
            </Button>
          </div>
          <div className="flex flex-wrap items-center gap-2.5">
            <Button type="button" size="sm" onClick={() => openVerificationUrl(deviceCode.verificationUriComplete ?? deviceCode.verificationUri)}>
              {t('accounts:deviceCodeOpenPage')}
            </Button>
            <span className="truncate text-xs text-muted-foreground">{deviceCode.verificationUri}</span>
          </div>
        </div>
      ) : waiting && (
        <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1 px-4 py-3.5')}>
          <p className="text-sm font-medium">{t('accounts:signInWaitingTitle')}</p>
          <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:signInWaitingDescription')}</p>
        </div>
      )}
      {askingAddress && (
        <FieldSet disabled={checking} aria-busy={checking} className="gap-5">
          <div role="status" className="rounded-xl bg-amber-500/10 px-4 py-3 text-xs leading-relaxed text-foreground">
            {t(phase.refusedSuggestion ? 'accounts:signInNeedsAddress' : 'accounts:signInEnterAddress')}
          </div>
          <div className={cn(SETTINGS_CARD_CLASS, 'p-4')}>
            <TextField id="emailAddress" label={t('accounts:emailAddress')} description={setup?.emailHint} value={address}
              onChange={(value) => { setAddress(value); setError(null) }}
              placeholder={setup?.emailPlaceholder} inputMode="email" error={addressError} />
          </div>
        </FieldSet>
      )}
      {phase.kind === 'idle' && (
        <FieldSet aria-label={t('accounts:networkRoute')} className="gap-5">
          <details open={advanced} onToggle={(event) => setAdvanced(event.currentTarget.open)} className="group/advanced">
            <summary className={cn(SETTINGS_CARD_CLASS, 'flex cursor-pointer list-none items-center gap-2 px-4 py-3.5 text-sm font-medium outline-none transition-colors hover:bg-foreground/[0.025] focus-visible:ring-2 focus-visible:ring-ring/30 [&::-webkit-details-marker]:hidden')}>
              <span>{t('accounts:advancedSettings')}</span>
              <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
                className="ml-auto size-4 shrink-0 text-muted-foreground transition-transform group-open/advanced:rotate-90" />
            </summary>
            <div className="flex flex-col gap-5 pt-4">
              <RouteFields draft={draft} change={change} error={error} oldProxyAuth={null} />
            </div>
          </details>
        </FieldSet>
      )}
    </SettingsPage>
  )
}
