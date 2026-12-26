import { useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { setPendingWebPostSetupOnboarding } from '@/features/onboarding/onboarding-storage'
import { WebInstanceSecurityContext, WebUserSessionContext } from './web-instance-security-context'
import {
  loginLocalAccount,
  resolveWebBrandName,
  type AuthSessionResponse,
  type WebAuthUser,
  WebAuthApiError,
} from './auth-api'
import { authErrorKey, authRedirectErrorKey, type AuthErrorKey } from './auth-errors'
import { useWebSession } from './use-web-session'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandMark } from './web-branding-chrome'
import { WebServerSetupStage } from './web-server-setup-stage'
import { InsecureConnectionNotice } from './insecure-connection-notice'

export function WebAuthGate({
  children,
  onSessionExpired,
}: {
  children: (user: WebAuthUser, onLoggedOut: () => void, session: AuthSessionResponse) => ReactNode
  /** Discards data owned by the previous user on logout, expiry or an identity change. */
  onSessionExpired?: () => void
}) {
  const { t } = useTranslation('settings')
  const {
    session, refresh, updateSession, notifyOtherTabs, onLoggedOut, readFailed,
    setupCodes, setSetupCodes, recoveryCodesInvalidation,
  } = useWebSession(onSessionExpired)
  const [error, setAuthError] = useState<AuthErrorKey | null>(() => {
    const code = new URLSearchParams(window.location.search).get('auth_error')
    return code ? authRedirectErrorKey(code) : null
  })
  useEffect(() => {
    const params = new URLSearchParams(window.location.search)
    if (params.has('auth_error')) {
      params.delete('auth_error')
      const url = window.location.pathname + (params.size ? '?' + params.toString() : '')
      window.history.replaceState(null, '', url)
    }
  }, [])

  if (!session && !readFailed) {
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

  if (session?.authenticated && session.user && !setupCodes) {
    const { user, expiresAt, oidcProviderName } = session
    return (
      <WebInstanceSecurityContext.Provider key={user.provider + ':' + user.id} value={session}>
        <WebUserSessionContext.Provider value={{
          user, expiresAt, oidcProviderName, updateSession, notifyOtherTabs, onLoggedOut, recoveryCodesInvalidation,
        }}>
          {children(user, onLoggedOut, session)}
        </WebUserSessionContext.Provider>
      </WebInstanceSecurityContext.Provider>
    )
  }

  if (!session || (session.setupRequired && error === 'webSetupUnavailable' && !setupCodes)) {
    return (
      <div className="app-canvas flex h-svh bg-sidebar p-4 text-foreground">
        <ErrorNotice
          layout="centered"
          message={t(session ? 'webSetupUnavailable' : 'webRequestFailed')}
          actionLabel={t('retry')}
          onAction={() => void refresh()}
        />
      </div>
    )
  }

  const { oidcEnabled = false, localEnabled = true, setupRequired = false, branding } = session
  const oidcProviderName = session.oidcProviderName?.trim() || 'OIDC'

  if ((localEnabled && setupRequired) || setupCodes) {
    return (
      <WebServerSetupStage
        oidcEnabled={oidcEnabled}
        oidcProviderName={oidcProviderName}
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
          else setPendingWebPostSetupOnboarding()
          updateSession(next)
        }}
        onSaved={() => {
          setPendingWebPostSetupOnboarding()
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
            <p className="text-xs text-muted-foreground">{t('webSignInSubtitle')}</p>
          </div>
        </div>

        <InsecureConnectionNotice />

        {error && <ErrorNotice message={t(error)} />}

        {oidcEnabled && (
          <Button
            className="w-full"
            onClick={() => {
              const currentPath =
                window.location.pathname + window.location.search
              const loginUrl =
                currentPath && currentPath !== '/'
                  ? `/api/v1/auth/oidc/login?return_to=${encodeURIComponent(currentPath)}`
                  : '/api/v1/auth/oidc/login'
              window.location.assign(loginUrl)
            }}
          >
            {t('webSignInOidc', { provider: oidcProviderName })}
          </Button>
        )}

        {oidcEnabled && localEnabled && (
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <div className="h-px flex-1 bg-border" />
            <span>{t('webOrLocalAuth')}</span>
            <div className="h-px flex-1 bg-border" />
          </div>
        )}

        {localEnabled && (
          <LocalLoginForm
            oidcEnabled={oidcEnabled}
            onSubmit={() => setAuthError(null)}
            onSignedIn={updateSession}
          />
        )}
      </div>
    </div>
  )
}

function LocalLoginForm({ oidcEnabled, onSubmit, onSignedIn }: {
  oidcEnabled: boolean
  onSubmit: () => void
  onSignedIn: (next: AuthSessionResponse) => void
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
    onSubmit()
    setError(null)
    setSubmitting(true)
    try {
      const next = await loginLocalAccount({
        email: email.trim(),
        password,
        rememberMe,
        totpCode: verify ? totpCode.trim() : undefined,
      })
      onSignedIn(next)
    } catch (err) {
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
      <Button type="submit" variant={oidcEnabled ? 'outline' : 'default'} disabled={submitting}>
        {submitting ? t('mcpAgentWorking') : t(verify ? 'webVerifySignIn' : 'webLocalSignIn')}
      </Button>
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
