import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { WebInstanceSecurityContext } from './web-instance-security-context'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  fetchAuthSession,
  loginLocalAccount,
  resolveWebBrandName,
  setupLocalAdmin,
  subscribeWebSessionExpired,
  type AuthSessionResponse,
  type LocalSetupResult,
  type WebAuthUser,
  WebAuthApiError,
} from './auth-api'
import { WebBrandMark, WebPublicBrandBar } from './web-branding-chrome'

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
  const [setupCompleted, setSetupCompleted] = useState<LocalSetupResult | null>(null)

  // Local login form state
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [totpCode, setTotpCode] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [setupToken, setSetupToken] = useState('')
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
      setSetupCompleted(null)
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

  const handleLocalSetup = async (ev: FormEvent) => {
    ev.preventDefault()
    if (submitting) return
    setSubmitting(true)
    setError(null)
    try {
      const res = await setupLocalAdmin({
        setupToken: setupToken.trim(),
        email: email.trim(),
        displayName: displayName.trim(),
        password,
      })
      setPassword('')
      setSetupToken('')
      setSetupCompleted(res)
    } catch (err) {
      setError(err instanceof Error ? err.message : t('webAuthFailed'))
    } finally {
      setSubmitting(false)
    }
  }

  if (loading && !session) {
    const initialTitle = (typeof document !== 'undefined' && document.title.trim()) || 'MailX'
    return (
      <div className="flex h-svh items-center justify-center bg-sidebar text-sm text-muted-foreground">
        {initialTitle}…
      </div>
    )
  }

  if (setupCompleted) {
    return (
      <div className="flex min-h-svh items-center justify-center bg-sidebar p-4 text-foreground">
        <div className="flex w-full max-w-md flex-col gap-4 rounded-xl border border-border bg-card p-6 shadow-sm">
          <h1 className="text-lg font-semibold">{t('webSetupCompleteTitle')}</h1>
          <p className="text-xs text-muted-foreground">{t('webSetupCompleteHint')}</p>

          <div className="flex flex-col gap-1 text-xs">
            <span className="font-medium">{t('webTotpSecretLabel')}</span>
            <code className="break-all rounded bg-muted p-2 font-mono select-all">
              {setupCompleted.totpSecret}
            </code>
          </div>

          <div className="flex flex-col gap-1 text-xs">
            <span className="font-medium">OTPAuth URI</span>
            <code className="break-all rounded bg-muted p-2 font-mono text-[11px] select-all">
              {setupCompleted.otpauthUri}
            </code>
          </div>

          <div className="flex flex-col gap-1 text-xs">
            <span className="font-medium">{t('webRecoveryCodesLabel')}</span>
            <div className="grid grid-cols-2 gap-1.5 rounded bg-muted p-2.5 font-mono select-all">
              {setupCompleted.recoveryCodes.map((code) => (
                <span key={code}>{code}</span>
              ))}
            </div>
          </div>

          <Button
            onClick={() => {
              const nextSession = setupCompleted.session
              setSetupCompleted(null)
              setSession(nextSession)
            }}
          >
            {t('webEnterMailx')}
          </Button>
        </div>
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

  return (
    <div className="flex min-h-svh items-center justify-center bg-sidebar p-4 text-foreground">
      <WebPublicBrandBar branding={session?.branding} />
      <div className="flex w-full max-w-sm flex-col gap-5 rounded-xl border border-border bg-card p-6 shadow-sm">
        <div className="flex flex-col items-center gap-1.5 text-center">
          <WebBrandMark branding={session?.branding} size="lg" />
          <h1 className="text-xl font-semibold tracking-tight">{brandName}</h1>
          <p className="text-xs text-muted-foreground">{t('webSignInSubtitle')}</p>
        </div>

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

        {localEnabled && setupRequired && (
          <form className="flex flex-col gap-3" onSubmit={(ev) => void handleLocalSetup(ev)}>
            <span className="text-xs font-medium">{t('webSetupAdminTitle')}</span>
            <Input
              required
              placeholder={t('webSetupTokenPlaceholder')}
              value={setupToken}
              onChange={(e) => setSetupToken(e.target.value)}
              autoComplete="off"
            />
            <Input
              required
              type="email"
              placeholder={t('webEmailPlaceholder')}
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              autoComplete="username"
            />
            <Input
              placeholder={t('webDisplayNamePlaceholder')}
              value={displayName}
              onChange={(e) => setDisplayName(e.target.value)}
              autoComplete="name"
            />
            <Input
              required
              type="password"
              minLength={8}
              placeholder={t('webPasswordPlaceholder')}
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              autoComplete="new-password"
            />
            <Button type="submit" variant={oidcEnabled ? 'outline' : 'default'} disabled={submitting}>
              {submitting ? t('mcpAgentWorking') : t('webSetupSubmit')}
            </Button>
          </form>
        )}

        {localEnabled && !setupRequired && (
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
