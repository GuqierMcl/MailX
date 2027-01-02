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
  submitMcpOAuthAuthorizeDecision,
  WebAuthApiError,
  type McpOAuthAuthorizeContext,
  type WebOwner,
} from './auth-api'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandLabel, WebBrandMark } from './web-branding-chrome'
import { WebInstanceSecurityContext } from './web-instance-security-context'

interface ConsentProps {
  owner: WebOwner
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

function ConsentForm({ owner, client, csrfToken, search }: ConsentProps & {
  csrfToken: string | null
  search: string
}) {
  const { t } = useTranslation(['settings', 'common', 'errors'])
  const branding = useContext(WebInstanceSecurityContext)?.branding
  const [ctx, setCtx] = useState<McpOAuthAuthorizeContext | null>(null)
  const [attempt, setAttempt] = useState(0)
  const [loadError, setLoadError] = useState<Error | null>(null)
  const [submitError, setSubmitError] = useState<Error | null>(null)
  const [enableMcp, setEnableMcp] = useState(false)
  const [submitting, setSubmitting] = useState(false)
  const active = useRef(false)

  useEffect(() => {
    let cancelled = false
    active.current = true
    void fetchMcpOAuthAuthorizeContext(search)
      .then((res) => {
        if (cancelled) return
        setCtx(res)
        setEnableMcp(!res.mcpEnabled && res.scopes.includes('mcp:tools'))
      })
      .catch((err) => {
        if (!cancelled) setLoadError(err instanceof Error ? err : new Error())
      })
    return () => {
      cancelled = true
      active.current = false
    }
  }, [search, attempt])

  const requestsTools = ctx?.scopes.includes('mcp:tools')
  const conflict = loadError instanceof WebAuthApiError && loadError.code === 'revision_conflict'
  const canReload = conflict || isSessionError(loadError)
  const isCurrent = () => active.current && getActiveCsrfToken() === csrfToken && window.location.search === search

  const handleDecision = async (approve: boolean) => {
    if (!ctx || submitting || !isCurrent()) return
    setSubmitting(true)
    setSubmitError(null)
    const params = new URLSearchParams(search)
    const responseType = params.get('response_type') || 'code'
    try {
      const res = await submitMcpOAuthAuthorizeDecision({
        consentRevision: ctx.consentRevision,
        approve,
        enableMcp: approve && requestsTools && !ctx.mcpEnabled ? enableMcp : undefined,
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
      if (err instanceof WebAuthApiError && err.code === 'revision_conflict') {
        setCtx(null)
        setLoadError(err)
      } else {
        setSubmitError(err instanceof Error ? err : new Error())
      }
      setSubmitting(false)
    }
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
            <WebBrandLabel
              branding={branding}
              className="text-xs font-semibold tracking-tight text-muted-foreground"
              wordmarkSvgClassName="h-3"
            />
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

        {canReload && (
          <ErrorNotice
            message={conflict ? t('errors:conflict') : t('webSessionChanged')}
            actionLabel={conflict ? t('common:reload') : t('retry')}
            onAction={() => {
              setLoadError(null)
              setAttempt((value) => value + 1)
            }}
          />
        )}

        {loadError && !canReload && (
          <div className="flex flex-col gap-4">
            <Alert variant="destructive">
              <AlertTitle>{t('webMcpOAuthInvalidTitle')}</AlertTitle>
              <AlertDescription>{t('webMcpOAuthRequestFailed')}</AlertDescription>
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
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="flex min-w-0 flex-col gap-0.5 wrap-anywhere">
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
                <span className="font-medium wrap-anywhere text-foreground">{ctx.redirectHost}</span>
                <code className="font-mono text-[11px] break-all text-muted-foreground">
                  {ctx.redirectUri}
                </code>
              </div>

              <div className="flex flex-col gap-0.5 border-t border-border/50 pt-2">
                <span className="text-muted-foreground">{t('webMcpOAuthAccountLabel')}</span>
                <span className="font-medium wrap-anywhere text-foreground">
                  {owner.displayName ? `${owner.displayName} (${owner.email})` : owner.email}
                </span>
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
                {requestsTools && <p className="text-[11px] text-muted-foreground">{t('webMcpOAuthScopeMailDesc')}</p>}
              </div>
            </div>

            {requestsTools && !ctx.mcpEnabled && (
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
                  {t(isSessionError(submitError) ? 'webSessionChanged' : 'webMcpOAuthRequestFailed')}
                </AlertDescription>
              </Alert>
            )}

            <div className="grid grid-cols-2 gap-2.5 pt-1">
              <Button
                type="button"
                variant="outline"
                disabled={submitting}
                onClick={() => void handleDecision(false)}
              >
                {t('webMcpOAuthDeny')}
              </Button>
              <Button
                type="button"
                disabled={submitting}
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
