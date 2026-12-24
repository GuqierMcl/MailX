import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { WebInstanceSecurityContext } from './web-instance-security-context'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  fetchAuthSession,
  loginLocalAccount,
  resolveWebBrandName,
  subscribeWebSessionExpired,
  type AuthSessionResponse,
  type WebAuthUser,
  WebAuthApiError,
} from './auth-api'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandMark } from './web-branding-chrome'
import { WebServerSetupStage } from './web-server-setup-stage'
import { InsecureConnectionNotice } from './insecure-connection-notice'

export function WebAuthGate({
  children,
  onSessionExpired,
}: {
  children: (user: WebAuthUser, onLoggedOut: () => void, session: AuthSessionResponse) => ReactNode
  /** Runs when a request reports an expired session, before the login form shows. */
  onSessionExpired?: () => void
}) {
  const { t } = useTranslation('settings')
  const [session, setSession] = useState<AuthSessionResponse | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(() => {
    const authErr = new URLSearchParams(window.location.search).get('auth_error')
    if (!authErr) return null
    return authErr === 'access_denied'
      ? t('webAuthAccessDenied')
      : `${t('webAuthFailed')}: ${authErr}`
  })
  // Local login form state
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [totpCode, setTotpCode] = useState('')
  const [submitting, setSubmitting] = useState(false)

  const refreshSession = useCallback(async () => {
    try {
      const current = await fetchAuthSession()
      setSession(current)
      setError((prev) => prev)
    } catch (err) {
      setError(err instanceof Error ? err.message : t('readFailed'))
    } finally {
      setLoading(false)
    }
  }, [t])

  useEffect(() => {
    const params = new URLSearchParams(window.location.search)
    if (params.has('auth_error')) {
      params.delete('auth_error')
      const nextUrl = params.toString()
        ? `${window.location.pathname}?${params.toString()}`
        : window.location.pathname
      window.history.replaceState(null, '', nextUrl)
    }
    let active = true
    void fetchAuthSession()
      .then((current) => {
        if (active) setSession(current)
      })
      .catch((err: unknown) => {
        if (active) setError(err instanceof Error ? err.message : t('readFailed'))
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [t])

  useEffect(() => {
    return subscribeWebSessionExpired(() => {
      // Cached mail and settings belong to the ended session; a later login in
      // this tab must start from a clean client.
      onSessionExpired?.()
      setSession((prev) => (prev ? { ...prev, authenticated: false, user: null, csrfToken: null } : null))
    })
  }, [onSessionExpired])

  const handleLocalLogin = async (ev: FormEvent) => {
    ev.preventDefault()
    if (submitting) return
    setSubmitting(true)
    setError(null)
    try {
      const next = await loginLocalAccount({
        email: email.trim(),
        password,
        totpCode: totpCode.trim() || undefined,
      })
      setPassword('')
      setTotpCode('')
      setSession(next)
    } catch (err) {
      if (err instanceof WebAuthApiError) {
        setError(err.message)
      } else {
        setError(t('webAuthFailed'))
      }
    } finally {
      setSubmitting(false)
    }
  }

  if (loading && !session) {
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

  if (session?.authenticated && session.user) {
    return (
      <WebInstanceSecurityContext.Provider value={session}>
        {children(session.user, () => {
          void refreshSession()
        }, session)}
      </WebInstanceSecurityContext.Provider>
    )
  }

  const oidcEnabled = session?.oidcEnabled ?? false
  const oidcProviderName = session?.oidcProviderName?.trim() || 'OIDC'
  const localEnabled = session?.localEnabled ?? true
  const setupRequired = session?.setupRequired ?? false

  const brandName = resolveWebBrandName(session?.branding)

  if (localEnabled && setupRequired) {
    return (
      <WebServerSetupStage
        oidcEnabled={oidcEnabled}
        oidcProviderName={oidcProviderName}
        branding={session?.branding}
        initialError={error}
        onCompleted={(nextSession) => setSession(nextSession)}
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
            branding={session?.branding}
            width={44}
            height={44}
            className="size-11 rounded-[10px] select-none drop-shadow-xs"
          />
          <div className="flex flex-col gap-1">
            <h1 className="text-xl font-semibold tracking-tight">{brandName}</h1>
            <p className="text-xs text-muted-foreground">{t('webSignInSubtitle')}</p>
          </div>
        </div>

        <InsecureConnectionNotice />

        {error && (
          <div
            role="alert"
            className="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
          >
            {error}
          </div>
        )}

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
          <form className="flex flex-col gap-3" onSubmit={(ev) => void handleLocalLogin(ev)}>
            <Input
              required
              type="email"
              placeholder={t('webEmailPlaceholder')}
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              autoComplete="username"
            />
            <Input
              required
              type="password"
              placeholder={t('webPasswordPlaceholder')}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="current-password"
            />
            <Input
              required
              placeholder={t('webTotpPlaceholder')}
              value={totpCode}
              onChange={(e) => setTotpCode(e.target.value)}
              autoComplete="one-time-code"
            />
            <Button type="submit" variant={oidcEnabled ? 'outline' : 'default'} disabled={submitting}>
              {submitting ? t('mcpAgentWorking') : t('webLocalSignIn')}
            </Button>
          </form>
        )}
      </div>
    </div>
  )
}
