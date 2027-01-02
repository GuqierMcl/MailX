import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useRef, useState, type ClipboardEvent, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, ViewIcon, ViewOffSlashIcon } from '@hugeicons/core-free-icons'
import type { MicrosoftCloud, OAuthTokenProtocolPreference, OAuthTokenVerificationResult } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Field, FieldDescription, FieldError, FieldLabel, FieldSet } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { toast } from '@/components/ui/toast'
import { SETTINGS_CARD_CLASS, SettingsPage } from '@/features/settings/settings-layout'
import { clientFailure, MailxClientError, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { changeDraft, draftToRoute, type AccountDraft } from './account-draft'
import { RouteFields, TextField } from './connection-form'
import { isValidChina21VianetTenantInput } from './microsoft-cloud'
import {
  clearMicrosoftTokenSecrets,
  initialMicrosoftTokenDraft,
  type MicrosoftTokenDraft,
} from './microsoft-token-draft'
import {
  countMultiLineCredentialPaste,
  isValidMicrosoftClientId,
  isValidMicrosoftEmail,
  parseSingleMicrosoftTokenLine,
  sanitizeBatchText,
} from './microsoft-oauth-token-parser'
import type { MailProvider } from './providers'

type MicrosoftTokenStepProps = {
  client: MailxClient
  provider: MailProvider
  microsoftCloud?: MicrosoftCloud
  headerSlot?: ReactNode
  initialTokenDraft?: MicrosoftTokenDraft
  initialError?: ClientFailure | null
  onVerified(result: {
    verification: OAuthTokenVerificationResult
    sanitizedDraft: MicrosoftTokenDraft
  }): void
  onOpenBatch(initialText?: string): void
  onBack(): void
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
}

const ROUTE_OR_ADVANCED_FIELDS = new Set([
  'clientSecret',
  'tenant',
  'route',
  'route.host',
  'route.port',
  'route.authentication',
  'proxyHost',
  'proxyPort',
  'proxyPassword',
])

const ROUTE_ERROR_CODES = new Set<string>([
  'oauthMailboxNetwork',
  'oauthMailboxProxy',
  'oauthMailboxTls',
  'oauthMailboxTimeout',
  'oauthProxy',
])

export function MicrosoftTokenStep({
  client,
  provider,
  microsoftCloud = 'global',
  headerSlot,
  initialTokenDraft,
  initialError = null,
  onVerified,
  onOpenBatch,
  onBack,
  onBusyChange,
  onDirtyChange,
}: MicrosoftTokenStepProps) {
  useTranslation()
  const isChina21Vianet = provider.id === 'microsoft-work' && microsoftCloud === 'china21Vianet'
  const errorContext = { providerId: provider.id, cloud: isChina21Vianet ? ('china21Vianet' as const) : ('global' as const) }
  const [tokenDraft, setTokenDraft] = useState<MicrosoftTokenDraft>(
    () => initialTokenDraft ?? initialMicrosoftTokenDraft(provider),
  )
  const [showRefreshToken, setShowRefreshToken] = useState(false)
  const [verifying, setVerifying] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(initialError)
  const [lastCloud, setLastCloud] = useState(microsoftCloud)
  if (lastCloud !== microsoftCloud) {
    setLastCloud(microsoftCloud)
    setError(null)
  }
  const [advanced, setAdvanced] = useState(
    () => Boolean(initialTokenDraft && (initialTokenDraft.protocol !== 'auto' || initialTokenDraft.tenant || initialTokenDraft.routeDraft.routeKind !== 'inherit')),
  )
  const [detectedBatch, setDetectedBatch] = useState<{ text: string; count: number } | null>(null)
  const alive = useRef(true)

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
      onBusyChange(false)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- unmount cleanup only
  }, [])

  function updateField<K extends keyof MicrosoftTokenDraft>(key: K, value: MicrosoftTokenDraft[K]) {
    setTokenDraft((current) => ({ ...current, [key]: value }))
    onDirtyChange(true)
    setError(null)
    setDetectedBatch(null)
  }

  function updateRouteDraft<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    setTokenDraft((current) => ({
      ...current,
      routeDraft: changeDraft(current.routeDraft, key, value),
    }))
    onDirtyChange(true)
    setError(null)
  }

  function handleSmartPaste(event: ClipboardEvent<HTMLInputElement>) {
    const pasted = event.clipboardData?.getData('text') ?? ''
    if (!pasted) return

    const multiCount = countMultiLineCredentialPaste(pasted)
    if (multiCount >= 2) {
      event.preventDefault()
      const sanitized = sanitizeBatchText(pasted)
      setDetectedBatch({ text: sanitized.text, count: multiCount })
      setError(null)
      return
    }

    const single = parseSingleMicrosoftTokenLine(pasted)
    if (single) {
      event.preventDefault()
      setTokenDraft((current) => ({
        ...current,
        emailAddress: single.emailAddress,
        clientId: single.clientId,
        refreshToken: single.refreshToken,
      }))
      onDirtyChange(true)
      setError(null)
      setDetectedBatch(null)
      toast.success(t(single.strippedPassword ? 'accounts:msTokenSmartPasteStripped' : 'accounts:msTokenSmartPasteApplied'))
    }
  }

  function fail(cause: unknown) {
    const failure = clientFailure(cause)
    setError(failure)
    if (
      (failure.field && ROUTE_OR_ADVANCED_FIELDS.has(failure.field))
      || ROUTE_ERROR_CODES.has(failure.code)
    ) {
      setAdvanced(true)
    }
    if (failure.field) {
      requestAnimationFrame(() => document.getElementById(failure.field!)?.focus())
    }
  }

  async function submit() {
    if (verifying) return
    setError(null)
    const emailAddress = tokenDraft.emailAddress.trim()
    const clientId = tokenDraft.clientId.trim()
    const refreshToken = tokenDraft.refreshToken.trim()
    const clientSecret = tokenDraft.clientSecret.trim()
    const tenant = tokenDraft.tenant.trim()

    if (!isValidMicrosoftEmail(emailAddress)) {
      fail(new MailxClientError({ code: 'validation', field: 'emailAddress', message: '' }))
      return
    }
    if (!isValidMicrosoftClientId(clientId)) {
      fail(new MailxClientError({ code: 'validation', field: 'clientId', message: '' }))
      return
    }
    if (!refreshToken) {
      fail(new MailxClientError({ code: 'validation', field: 'refreshToken', message: '' }))
      return
    }
    if (isChina21Vianet && !isValidChina21VianetTenantInput(tenant)) {
      fail(new MailxClientError({ code: 'validation', field: 'tenant', message: '' }))
      return
    }

    let route
    try {
      route = draftToRoute(tokenDraft.routeDraft)
    } catch (cause) {
      setAdvanced(true)
      fail(cause)
      return
    }

    setVerifying(true)
    onBusyChange(true)
    try {
      const verification = await client.verifyOAuthTokenAccount({
        providerId: provider.id ?? 'microsoft-personal',
        ...(isChina21Vianet ? { cloud: 'china21Vianet' as const } : {}),
        emailAddress,
        clientId,
        refreshToken,
        ...(clientSecret ? { clientSecret } : {}),
        protocol: tokenDraft.protocol,
        ...(tenant ? { tenant } : {}),
        route,
      })
      if (!alive.current) return
      const sanitizedDraft = clearMicrosoftTokenSecrets({
        ...tokenDraft,
        emailAddress: verification.emailAddress,
        clientId: clientId.toLowerCase(),
      })
      setTokenDraft(sanitizedDraft)
      onBusyChange(false)
      setVerifying(false)
      onVerified({ verification, sanitizedDraft })
    } catch (cause) {
      if (!alive.current) return
      onBusyChange(false)
      setVerifying(false)
      fail(cause)
    }
  }

  const clientIdInvalid = error?.field === 'clientId'
  const refreshTokenInvalid = error?.field === 'refreshToken'
  const clientSecretInvalid = error?.field === 'clientSecret'
  const tenantInvalid = error?.field === 'tenant'
  const fieldSpecificError = Boolean(
    error?.field && ['emailAddress', 'clientId', 'refreshToken', 'clientSecret', 'tenant'].includes(error.field),
  )
  const protocolItems: Record<OAuthTokenProtocolPreference, string> = {
    auto: t('accounts:msTokenProtocolAuto'),
    graph: t('accounts:msTokenProtocolGraph'),
    imapSmtp: t('accounts:msTokenProtocolImap'),
  }

  return (
    <SettingsPage
      footerNotice={error && !fieldSpecificError && <ErrorNotice message={errorText(error, errorContext)} />}
      footer={<>
        <FieldDescription>
          {t(isChina21Vianet ? 'accounts:msTokenChina21VianetPrivacyFootnote' : 'accounts:msTokenPrivacyFootnote')}
        </FieldDescription>
        <div className="flex shrink-0 gap-2">
          <Button variant="outline" onClick={onBack} disabled={verifying}>{t('accounts:back')}</Button>
          <Button onClick={() => void submit()} disabled={verifying || !client.available}>
            {verifying ? t('accounts:msTokenVerifying') : t('accounts:msTokenVerifyAndNext')}
          </Button>
        </div>
      </>}
    >
      {headerSlot}
      <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-4 p-4')}>
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            <p className="text-sm font-medium">{t('accounts:msTokenCardTitle')}</p>
            <p className="text-xs leading-relaxed text-muted-foreground">{t('accounts:msTokenCardDescription')}</p>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={verifying}
            onClick={() => onOpenBatch(detectedBatch?.text)}
          >
            {t('accounts:msTokenBatchImportAction')}
          </Button>
        </div>

        {detectedBatch && (
          <div role="status" className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-primary/8 px-3 py-2 text-xs">
            <span className="text-foreground">
              {t('accounts:msTokenMultiLineDetected', { count: detectedBatch.count })}
            </span>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-7 px-2 text-xs font-medium text-primary"
              onClick={() => onOpenBatch(detectedBatch.text)}
            >
              {t('accounts:msTokenSwitchToBatch')}
            </Button>
          </div>
        )}

        <FieldSet disabled={verifying} aria-busy={verifying} className="gap-4">
          <Field data-invalid={error?.field === 'emailAddress'}>
            <FieldLabel htmlFor="emailAddress" className="text-sm leading-snug font-medium">
              {t('accounts:emailAddress')}
            </FieldLabel>
            <Input
              id="emailAddress"
              type="email"
              inputMode="email"
              value={tokenDraft.emailAddress}
              onChange={(event) => updateField('emailAddress', event.target.value)}
              onPaste={handleSmartPaste}
              placeholder={provider.signIn?.emailPlaceholder ?? 'you@outlook.com'}
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="none"
              spellCheck={false}
              data-gramm="false"
              aria-invalid={error?.field === 'emailAddress'}
              aria-describedby={error?.field === 'emailAddress' ? 'emailAddress-error' : undefined}
              className="h-8"
            />
            {error?.field === 'emailAddress' && (
              <FieldError id="emailAddress-error">{errorText(error, errorContext)}</FieldError>
            )}
          </Field>

          <Field data-invalid={clientIdInvalid}>
            <FieldLabel htmlFor="clientId" className="text-sm leading-snug font-medium">
              {t('accounts:oauthClientIdLabel')}
            </FieldLabel>
            <Input
              id="clientId"
              value={tokenDraft.clientId}
              onChange={(event) => updateField('clientId', event.target.value)}
              onPaste={handleSmartPaste}
              placeholder="00000000-0000-0000-0000-000000000000"
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="none"
              spellCheck={false}
              data-gramm="false"
              aria-invalid={clientIdInvalid}
              aria-describedby={clientIdInvalid ? 'clientId-error' : undefined}
              className="h-8 font-mono text-xs"
            />
            {clientIdInvalid && (
              <FieldError id="clientId-error">{errorText(error, errorContext)}</FieldError>
            )}
          </Field>

          <Field data-invalid={refreshTokenInvalid}>
            <FieldLabel htmlFor="refreshToken" className="text-sm leading-snug font-medium">
              {t('accounts:msTokenRefreshTokenLabel')}
            </FieldLabel>
            <div className="relative">
              <Input
                id="refreshToken"
                type={showRefreshToken ? 'text' : 'password'}
                value={tokenDraft.refreshToken}
                onChange={(event) => updateField('refreshToken', event.target.value)}
                onPaste={handleSmartPaste}
                placeholder={t('accounts:msTokenRefreshTokenPlaceholder')}
                autoComplete="new-password"
                autoCorrect="off"
                autoCapitalize="none"
                spellCheck={false}
                data-gramm="false"
                aria-invalid={refreshTokenInvalid}
                aria-describedby={refreshTokenInvalid ? 'refreshToken-error' : undefined}
                className="h-8 pr-9 font-mono text-xs"
              />
              <button
                type="button"
                aria-label={t(showRefreshToken ? 'accounts:msTokenHideSecret' : 'accounts:msTokenShowSecret')}
                onClick={() => setShowRefreshToken((shown) => !shown)}
                className="absolute top-1/2 right-2 -translate-y-1/2 rounded p-1 text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
              >
                <HugeiconsIcon icon={showRefreshToken ? ViewOffSlashIcon : ViewIcon} className="size-3.5" aria-hidden />
              </button>
            </div>
            {refreshTokenInvalid && (
              <FieldError id="refreshToken-error">{errorText(error, errorContext)}</FieldError>
            )}
          </Field>
        </FieldSet>
      </div>

      <FieldSet disabled={verifying} className="gap-5">
        <details open={advanced} onToggle={(event) => setAdvanced(event.currentTarget.open)} className="group/advanced">
          <summary className={cn(SETTINGS_CARD_CLASS, 'flex cursor-pointer list-none items-center gap-2 px-4 py-3.5 text-sm font-medium outline-none transition-colors hover:bg-foreground/[0.025] focus-visible:ring-2 focus-visible:ring-ring/30 [&::-webkit-details-marker]:hidden')}>
            <span>{t('accounts:advancedSettings')}</span>
            <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
              className="ml-auto size-4 shrink-0 text-muted-foreground transition-transform group-open/advanced:rotate-90" />
          </summary>
          <div className="flex flex-col gap-4 pt-4">
            <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-4 p-4')}>
              <Field>
                <FieldLabel htmlFor="ms-token-protocol" className="text-sm leading-snug font-medium">
                  {t('accounts:msTokenProtocolLabel')}
                </FieldLabel>
                <Select
                  value={tokenDraft.protocol}
                  items={protocolItems}
                  onValueChange={(value) => {
                    if (value === 'auto' || value === 'graph' || value === 'imapSmtp') {
                      updateField('protocol', value)
                    }
                  }}
                >
                  <SelectTrigger id="ms-token-protocol" className="h-8 w-full">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="auto">{protocolItems.auto}</SelectItem>
                    <SelectItem value="graph">{protocolItems.graph}</SelectItem>
                    <SelectItem value="imapSmtp">{protocolItems.imapSmtp}</SelectItem>
                  </SelectContent>
                </Select>
                <FieldDescription>{t('accounts:msTokenProtocolHint')}</FieldDescription>
              </Field>

              <Field data-invalid={clientSecretInvalid}>
                <FieldLabel htmlFor="clientSecret" className="text-sm leading-snug font-medium">
                  {t('accounts:msTokenClientSecretOptionalLabel')}
                </FieldLabel>
                <Input
                  id="clientSecret"
                  type="password"
                  value={tokenDraft.clientSecret}
                  onChange={(event) => updateField('clientSecret', event.target.value)}
                  placeholder={t('accounts:msTokenClientSecretOptionalPlaceholder')}
                  autoComplete="new-password"
                  autoCorrect="off"
                  autoCapitalize="none"
                  spellCheck={false}
                  data-gramm="false"
                  aria-invalid={clientSecretInvalid}
                  aria-describedby={clientSecretInvalid ? 'clientSecret-error' : undefined}
                  className="h-8"
                />
                {clientSecretInvalid && (
                  <FieldError id="clientSecret-error">{errorText(error, errorContext)}</FieldError>
                )}
              </Field>

              <TextField
                id="tenant"
                label={t('accounts:msTokenTenantOptionalLabel')}
                description={t(isChina21Vianet ? 'accounts:msChina21VianetTenantHint' : 'accounts:msTokenTenantOptionalHint')}
                value={tokenDraft.tenant}
                onChange={(value) => updateField('tenant', value)}
                placeholder={isChina21Vianet ? 'contoso.partner.onmschina.cn' : 'contoso.com'}
                error={tenantInvalid ? error : null}
                errorContext={errorContext}
              />
            </div>
            <RouteFields draft={tokenDraft.routeDraft} change={updateRouteDraft} error={error} oldProxyAuth={null} />
          </div>
        </details>
      </FieldSet>
    </SettingsPage>
  )
}
