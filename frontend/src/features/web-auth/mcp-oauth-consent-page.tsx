import { useContext, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import type { MailxClient } from '@/lib/mailx-client'
import {
  fetchMcpOAuthAuthorizeContext,
  getActiveCsrfToken,
  logoutWebSession,
  resolveWebBrandName,
  submitMcpOAuthAuthorizeDecision,
  WebAuthApiError,
  type McpOAuthAuthorizeContext,
  type WebAuthUser,
} from './auth-api'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandMark } from './web-branding-chrome'
import { WebInstanceSecurityContext } from './web-instance-security-context'

interface ConsentProps {
  user: WebAuthUser
  onLoggedOut: () => void
  client?: MailxClient
}

export function McpOAuthConsentPage(props: ConsentProps) {
  const csrfToken = useContext(WebInstanceSecurityContext)?.csrfToken ?? getActiveCsrfToken()
  // A decision belongs to the session and request that supplied its consent details.
  const search = window.location.search
  return <ConsentForm key={JSON.stringify([csrfToken, search])} {...props} csrfToken={csrfToken} search={search} />
}

function isSessionError(error: unknown) {
  return error instanceof WebAuthApiError && (error.code === 'unauthenticated' || error.code === 'csrf_invalid')
}

function ConsentForm({ user, onLoggedOut, client, csrfToken, search }: ConsentProps & {
  csrfToken: string | null
  search: string
}) {
  const { t } = useTranslation('settings')
  const branding = useContext(WebInstanceSecurityContext)?.branding
  const brandName = resolveWebBrandName(branding)
  const [ctx, setCtx] = useState<McpOAuthAuthorizeContext | null>(null)
  const [attempt, setAttempt] = useState(0)
  const [loadError, setLoadError] = useState<Error | null>(null)
  const [submitError, setSubmitError] = useState<Error | null>(null)
  const [enableMcp, setEnableMcp] = useState(false)
  const [submitting, setSubmitting] = useState(false)
  const [switchingAccount, setSwitchingAccount] = useState(false)
  const active = useRef(false)

  useEffect(() => {
    let cancelled = false
    active.current = true
    void fetchMcpOAuthAuthorizeContext(search)
      .then((res) => {
        if (cancelled) return
        setCtx(res)
        setEnableMcp(!res.mcpEnabled)
      })
      .catch((err) => {
        if (!cancelled) setLoadError(err instanceof Error ? err : new Error())
      })
    return () => {
      cancelled = true
      active.current = false
    }
  }, [search, attempt])

  const isCurrent = () => active.current && getActiveCsrfToken() === csrfToken && window.location.search === search

  const handleDecision = async (approve: boolean) => {
    if (!ctx || submitting || switchingAccount || !isCurrent()) return
    setSubmitting(true)
    setSubmitError(null)
    const params = new URLSearchParams(search)
    const responseType = params.get('response_type') || 'code'
    try {
      const res = await submitMcpOAuthAuthorizeDecision({
        approve,
        enableMcp: approve && !ctx.mcpEnabled ? enableMcp : undefined,
        clientId: ctx.clientId,
        redirectUri: ctx.redirectUri,
        responseType,
        scope: ctx.scope,
        state: ctx.state,
        codeChallenge: ctx.codeChallenge,
        codeChallengeMethod: ctx.codeChallengeMethod,
        resource: ctx.resource,
      })
      if (isCurrent()) window.location.assign(res.redirectTo)
    } catch (err) {
      if (!isCurrent()) return
      setSubmitError(err instanceof Error ? err : new Error())
      setSubmitting(false)
    }
  }

  const handleSwitchAccount = async () => {
    setSwitchingAccount(true)
    try {
      await logoutWebSession()
    } catch {
      // Proceed to clear local session state regardless of logout transport result.
    }
    onLoggedOut()
  }

  return (
    <div
      data-slot="mcp-oauth-consent"
      className="app-canvas relative flex min-h-svh items-center justify-center bg-sidebar p-4 text-foreground"
    >
      <WebAuthControls client={client} />
      <div
        data-slot="mcp-oauth-card"
        className="flex w-full max-w-md flex-col gap-5 rounded-2xl bg-card p-6 shadow-sm ring-1 ring-foreground/10 sm:p-7"
      >
        <div data-slot="mcp-oauth-brand" className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <WebBrandMark
              branding={branding}
              width={22}
              height={22}
              className="size-5.5 rounded-[5px] select-none"
            />
            <span className="text-xs font-semibold tracking-tight text-muted-foreground">
              {brandName}
            </span>
          </div>
          <h1 className="text-lg font-semibold tracking-tight">{t('webMcpOAuthTitle')}</h1>
          {ctx && (
            <p className="text-xs text-muted-foreground">
              {t('webMcpOAuthSubtitle', { clientName: ctx.clientName })}
            </p>
          )}
        </div>

        {!ctx && !loadError && (
          <div className="py-6 text-center text-xs text-muted-foreground">
            {t('webMcpOAuthLoading')}
          </div>
        )}

        {isSessionError(loadError) && (
          <ErrorNotice
            message={t('webSessionChanged')}
            actionLabel={t('retry')}
            onAction={() => {
              setLoadError(null)
              setAttempt((value) => value + 1)
            }}
          />
        )}

        {loadError && !isSessionError(loadError) && (
          <div className="flex flex-col gap-4">
            <Alert variant="destructive">
              <AlertTitle>{t('webMcpOAuthInvalidTitle')}</AlertTitle>
              <AlertDescription>{loadError.message || t('mcpActionFailed')}</AlertDescription>
            </Alert>
            <Button
              variant="outline"
              onClick={() => {
                window.location.assign('/')
              }}
            >
              {t('webMcpOAuthBackHome')}
            </Button>
          </div>
        )}

        {ctx && (
          <>
            <div className="flex flex-col gap-3 rounded-lg border border-border/70 bg-muted/30 p-3.5 text-xs">
              <div className="flex items-start justify-between gap-2">
                <div className="flex flex-col gap-0.5">
                  <span className="text-muted-foreground">{t('webMcpOAuthClientLabel')}</span>
                  <span className="font-medium text-foreground">{ctx.clientName}</span>
                </div>
                <Badge variant="secondary">
                  {ctx.registrationSource === 'dcr'
                    ? t('webMcpOAuthSourceDcr')
                    : t('webMcpOAuthSourceManual')}
                </Badge>
              </div>

              <div className="flex flex-col gap-0.5 border-t border-border/50 pt-2">
                <span className="text-muted-foreground">{t('webMcpOAuthRedirectHostLabel')}</span>
                <span className="font-medium text-foreground">{ctx.redirectHost}</span>
                <code className="font-mono text-[11px] break-all text-muted-foreground">
                  {ctx.redirectUri}
                </code>
              </div>

              <div className="flex items-center justify-between gap-2 border-t border-border/50 pt-2">
                <div className="flex min-w-0 flex-col gap-0.5">
                  <span className="text-muted-foreground">{t('webMcpOAuthAccountLabel')}</span>
                  <span className="truncate font-medium text-foreground">
                    {ctx.userDisplayName || user.displayName} ({ctx.userEmail || user.email})
                  </span>
                </div>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={switchingAccount || submitting}
                  onClick={() => void handleSwitchAccount()}
                >
                  {t('webMcpOAuthSwitchAccount')}
                </Button>
              </div>

              <div className="flex flex-col gap-1.5 border-t border-border/50 pt-2">
                <span className="text-muted-foreground">{t('webMcpOAuthScopesLabel')}</span>
                <div className="flex flex-wrap gap-1.5">
                  {ctx.scopes.map((sc) => (
                    <Badge key={sc} variant="outline" className="font-mono text-[11px]">
                      {sc}
                    </Badge>
                  ))}
                </div>
                <p className="text-[11px] text-muted-foreground">{t('webMcpOAuthScopeMailDesc')}</p>
              </div>
            </div>

            {!ctx.mcpEnabled && (
              <div className="flex items-start gap-2.5 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs">
                <Checkbox
                  id="enable-remote-mcp"
                  checked={enableMcp}
                  onCheckedChange={(checked) => setEnableMcp(Boolean(checked))}
                  className="mt-0.5"
                />
                <label htmlFor="enable-remote-mcp" className="flex cursor-pointer flex-col gap-1">
                  <span className="font-medium text-foreground">
                    {t('webMcpOAuthAutoEnableLabel')}
                  </span>
                  <span className="text-[11px] text-muted-foreground">
                    {t('webMcpOAuthAutoEnableHint')}
                  </span>
                </label>
              </div>
            )}

            {submitError && (
              <Alert variant="destructive">
                <AlertDescription>
                  {isSessionError(submitError) ? t('webSessionChanged') : submitError.message || t('mcpActionFailed')}
                </AlertDescription>
              </Alert>
            )}

            <div className="grid grid-cols-2 gap-2.5 pt-1">
              <Button
                type="button"
                variant="outline"
                disabled={submitting || switchingAccount}
                onClick={() => void handleDecision(false)}
              >
                {t('webMcpOAuthDeny')}
              </Button>
              <Button
                type="button"
                disabled={submitting || switchingAccount}
                onClick={() => void handleDecision(true)}
              >
                {submitting ? t('webMcpOAuthSubmitting') : t('webMcpOAuthApprove')}
              </Button>
            </div>
          </>
        )}
      </div>
    </div>
  )
}
