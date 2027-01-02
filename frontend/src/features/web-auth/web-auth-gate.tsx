import { useEffect, useRef, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { rememberPushInboxForOidc } from '@/features/notifications/web-push-notices'
import { setPendingWebPostSetupOnboarding } from '@/features/onboarding/onboarding-storage'
import { randomUuid } from '@/lib/uuid'
import { HistoryAlertContext, type HistoryAlertTarget, WebInstanceSecurityContext, WebSessionContext } from './web-instance-security-context'
import {
  loginLocalAccount,
  resolveWebBrandName,
  type AuthSessionResponse,
  type WebOwner,
  WebAuthApiError,
} from './auth-api'
import { authErrorKey, authRedirectErrorKey, type AuthErrorKey } from './auth-errors'
import { useWebSession } from './use-web-session'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandMark } from './web-branding-chrome'
import { WebServerSetupStage } from './web-server-setup-stage'
import { InsecureConnectionNotice } from './insecure-connection-notice'
import { isAccessConfirmation, leaveAccessConfirmation } from './access-confirmation'
import { consumeOidcReturn, oidcBindingReturn } from './oidc-binding'

export function HistoryAlertProvider({ children }: { children: ReactNode }) {
  const accountReview = useRef<HistoryAlertTarget['review'] | null>(null)
  const [target, setTarget] = useState<HistoryAlertTarget | null>(null)
  const [settings, setSettings] = useState<HistoryAlertTarget | null>(null)
  return <HistoryAlertContext.Provider value={{ accountReview, target, setTarget, settings, setSettings }}>{children}</HistoryAlertContext.Provider>
}

export function WebAuthGate({
  children,
  onSessionExpired,
}: {
  children: (owner: WebOwner, onLoggedOut: () => void, session: AuthSessionResponse) => ReactNode
  /** Discards cached data on logout, expiry or instance replacement. */
  onSessionExpired?: () => void
}) {
  const { t } = useTranslation('settings')
  const {
    session, sessionGeneration, refresh, updateSession, notifyOtherTabs, onLoggedOut, readError,
    setupCodes, setSetupCodes, recoveryCodesInvalidation,
  } = useWebSession(onSessionExpired)
  const [confirmLogin, setConfirmLogin] = useState(isAccessConfirmation)
  const [error, setAuthError] = useState<AuthErrorKey | null>(() => {
    const code = new URLSearchParams(window.location.search).get('auth_error')
    return code ? authRedirectErrorKey(code) : null
  })
  useEffect(() => {
    consumeOidcReturn()
    const params = new URLSearchParams(window.location.search)
    if (params.has('auth_error')) {
      params.delete('auth_error')
      const url = window.location.pathname + (params.size ? '?' + params.toString() : '')
      window.history.replaceState(null, '', url + window.location.hash)
    }
  }, [])

  if (!session && !readError) {
    return (
      <div
        data-slot="web-auth-loading"
        role="status"
        aria-label="MailX"
        className="app-canvas flex h-svh items-center justify-center bg-sidebar text-foreground select-none"
      >
        <div className="relative flex items-center justify-center">
          <span
            aria-hidden="true"
            className="startup-logo-glow pointer-events-none absolute -inset-6 rounded-full bg-foreground/[0.07] blur-2xl dark:bg-white/[0.12]"
          />
          <img
            src={`${import.meta.env.BASE_URL}logo.svg`}
            alt=""
            width={56}
            height={56}
            draggable={false}
            className="startup-logo-breathe relative size-14 drop-shadow-md"
          />
        </div>
        <span className="sr-only">MailX…</span>
      </div>
    )
  }

  if (session?.authenticated && session.owner && session.instanceId && session.loginMethod && !setupCodes && !confirmLogin) {
    const { owner, instanceId, loginMethod, expiresAt, oidcProviderName } = session
    return (
      <WebInstanceSecurityContext.Provider key={instanceId} value={session}>
        <WebSessionContext.Provider value={{
          owner, instanceId, sessionGeneration, loginMethod, expiresAt, oidcProviderName,
          updateSession, notifyOtherTabs, onLoggedOut, recoveryCodesInvalidation,
        }}>
          <HistoryAlertProvider>{children(owner, onLoggedOut, session)}</HistoryAlertProvider>
        </WebSessionContext.Provider>
      </WebInstanceSecurityContext.Provider>
    )
  }

  if (!session || (session.setupRequired && error === 'webSetupUnavailable' && !setupCodes)) {
    return (
      <div className="app-canvas flex h-svh bg-sidebar p-4 text-foreground">
        <ErrorNotice
          layout="centered"
          message={t(session ? 'webSetupUnavailable' : readError ?? 'webRequestFailed')}
          actionLabel={t('retry')}
          onAction={() => void refresh()}
        />
      </div>
    )
  }

  const { oidcEnabled, oidcProviderName, setupRequired, branding } = session

  if (setupRequired || setupCodes) {
    return (
      <WebServerSetupStage
        branding={branding}
        initialError={error}
        setupCodes={setupCodes}
        recoveryCodesInvalidation={recoveryCodesInvalidation}
        onCodesInvalidated={() => setSetupCodes(null)}
        onSetupUnavailable={() => {
          setAuthError('webSetupUnavailable')
          void refresh()
        }}
        onCreated={({ session: next, recoveryCodes, recoveryCodesVersion }) => {
          setAuthError(null)
          if (recoveryCodes.length) setSetupCodes({ recoveryCodes, recoveryCodesVersion })
          else setPendingWebPostSetupOnboarding(next.instanceId)
          updateSession(next)
        }}
        onSaved={() => {
          setPendingWebPostSetupOnboarding(session.instanceId)
          setSetupCodes(null)
        }}
      />
    )
  }

  return (
    <div
      data-slot="web-auth-gate"
      className="app-canvas relative flex h-svh justify-center overflow-y-auto bg-sidebar p-4 text-foreground"
    >
      <WebAuthControls recordPreauth />
      <div
        data-slot="web-auth-card"
        className="my-auto flex w-full max-w-sm flex-col gap-5 rounded-2xl bg-card p-6 shadow-sm ring-1 ring-foreground/10 sm:p-7"
      >
        <div data-slot="web-auth-brand" className="flex flex-col items-center gap-2 text-center">
          <WebBrandMark
            branding={branding}
            width={44}
            height={44}
            className="size-11 rounded-[10px] select-none drop-shadow-xs"
          />
          <div className="flex flex-col gap-1">
            <h1 className="text-xl font-semibold tracking-tight">{resolveWebBrandName(branding)}</h1>
            <p className="text-xs text-muted-foreground wrap-anywhere">
              {confirmLogin ? t('webServer.confirmLogin', { origin: window.location.origin }) : t('webSignInSubtitle')}
            </p>
          </div>
        </div>

        <InsecureConnectionNotice />

        {error && <ErrorNotice message={t(error)} />}
        {!error && oidcBindingReturn() && <ErrorNotice message={t('webOidc.sessionLost')} />}

        <LocalLoginForm
          key={confirmLogin ? 'confirmation' : 'login'}
          onSubmit={() => {
            setAuthError(null)
            if (!confirmLogin) return
            const rotationId = randomUuid()
            notifyOtherTabs({ rotationId, event: 'rotation-started' })
            return rotationId
          }}
          onFailed={rotationId => notifyOtherTabs({ rotationId, event: 'refresh' })}
          onSignedIn={(next, rotationId) => {
            setConfirmLogin(false)
            updateSession(next, rotationId ? { rotationId, event: 'refresh' } : 'refresh')
          }}
          onCancel={confirmLogin && !session.confirmationOnly ? () => {
            leaveAccessConfirmation()
            setConfirmLogin(false)
            setAuthError(null)
          } : undefined}
        />

        {oidcEnabled && !confirmLogin && (
          <>
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <div className="h-px flex-1 bg-border" />
              <span>{t('webSignInSeparator')}</span>
              <div className="h-px flex-1 bg-border" />
            </div>
            <Button
              type="button"
              variant="outline"
              className="h-auto min-h-7 w-full whitespace-normal wrap-anywhere"
              onClick={() => {
                const currentPath = window.location.pathname + window.location.search
                const loginUrl = '/api/v1/auth/oidc/login'
                rememberPushInboxForOidc()
                window.location.assign(
                  currentPath === '/' ? loginUrl : `${loginUrl}?return_to=${encodeURIComponent(currentPath)}`,
                )
              }}
            >
              {t('webSignInOidc', { provider: oidcProviderName?.trim() || 'OIDC' })}
            </Button>
          </>
        )}
      </div>
    </div>
  )
}

function LocalLoginForm({ onSubmit, onSignedIn, onFailed, onCancel }: {
  onSubmit: () => string | undefined
  onFailed: (rotationId: string) => void
  onSignedIn: (next: AuthSessionResponse, rotationId?: string) => void
  onCancel?: () => void
}) {
  const { t } = useTranslation('settings')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [rememberMe, setRememberMe] = useState(false)
  const [verify, setVerify] = useState(false)
  const [totpCode, setTotpCode] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const [error, setError] = useState<ReturnType<typeof authErrorKey> | null>(null)

  async function signIn(event: FormEvent) {
    event.preventDefault()
    if (submitting) return
    const rotationId = onSubmit()
    setError(null)
    setSubmitting(true)
    try {
      const next = await loginLocalAccount({
        email: email.trim(),
        password,
        rememberMe,
        totpCode: verify ? totpCode.trim() : undefined,
      })
      onSignedIn(next, rotationId)
    } catch (err) {
      if (rotationId) onFailed(rotationId)
      setTotpCode('')
      if (err instanceof WebAuthApiError && err.code === 'totp_required' && !verify) {
        setVerify(true)
      } else {
        if (err instanceof WebAuthApiError && err.code === 'invalid_credentials') setVerify(false)
        setError(authErrorKey(err))
      }
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <form className="flex flex-col gap-3" onSubmit={signIn}>
      {verify ? (
        <>
          <p className="text-xs text-muted-foreground wrap-anywhere">{t('webVerifyAccount', { email: email.trim() })}</p>
          <Input
            key="challenge"
            autoFocus
            required
            disabled={submitting}
            aria-label={t('webTotpPlaceholder')}
            placeholder={t('webTotpPlaceholder')}
            value={totpCode}
            onChange={(event) => setTotpCode(event.target.value)}
            autoComplete="one-time-code"
          />
        </>
      ) : (
        <>
          <Input
            required
            type="email"
            disabled={submitting}
            aria-label={t('webEmailPlaceholder')}
            placeholder={t('webEmailPlaceholder')}
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            autoComplete="username"
          />
          <Input
            required
            type="password"
            disabled={submitting}
            aria-label={t('webPasswordPlaceholder')}
            placeholder={t('webPasswordPlaceholder')}
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            autoComplete="current-password"
          />
        </>
      )}
      <label className="flex cursor-pointer items-center gap-2 text-xs select-none">
        <Checkbox checked={rememberMe} disabled={submitting} onCheckedChange={setRememberMe} />
        {t('webRememberMe')}
      </label>
      {!rememberMe && <p className="text-xs text-muted-foreground">{t('webDefaultSession')}</p>}
      {rememberMe && window.location.protocol === 'http:' && (
        <p role="alert" className="text-xs leading-relaxed text-destructive">{t('webRememberHttpWarning')}</p>
      )}
      {error && <ErrorNotice message={t(error)} />}
      <Button type="submit" disabled={submitting}>
        {submitting ? t('mcpAgentWorking') : t(verify ? 'webVerifySignIn' : 'webLocalSignIn')}
      </Button>
      {onCancel && (
        <Button type="button" variant="outline" disabled={submitting} onClick={onCancel}>
          {t('webServer.leaveConfirmation')}
        </Button>
      )}
      {verify && (
        <Button type="button" variant="ghost" disabled={submitting} onClick={() => {
          setTotpCode('')
          setError(null)
          setVerify(false)
        }}>
          {t('webSetupBack')}
        </Button>
      )}
    </form>
  )
}
