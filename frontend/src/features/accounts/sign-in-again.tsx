import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useEffect, useRef, useState, type ClipboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, ViewIcon, ViewOffSlashIcon } from '@hugeicons/core-free-icons'
import type { Account, OAuthClientSecretUpdate } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Field, FieldDescription, FieldError, FieldLabel, FieldSet } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { writeClipboardText } from '@/lib/clipboard'
import { supports } from '@/lib/host/capabilities'
import { clientFailure, type ClientFailure, type MailxClient, type OAuthDeviceCodePrompt } from '@/lib/mailx-client'
import { isValidGoogleClientId, isValidGoogleClientSecret, MAX_GOOGLE_CLIENT_JSON_BYTES, parseGoogleOAuthClientJson } from './google-oauth-client-json'
import {
  CHINA_21VIANET_GRAPH_HOST,
  CHINA_21VIANET_IMAP_HOST,
  CHINA_21VIANET_LOGIN_HOST,
  isConfidentialOAuthRegistration,
  isMicrosoftChina21VianetAccount,
  isMicrosoftChinaByoRegistration,
  isValidChina21VianetTenantInput,
  savedMicrosoftCustomTenant,
} from './microsoft-cloud'
import { isValidMicrosoftClientId, parseSingleMicrosoftTokenLine } from './microsoft-oauth-token-parser'
import { signInNeeded } from './sign-in-state'

type SignInAgainProps = {
  client: MailxClient
  /** An account that signs in through the browser. */
  account: Account
  disabled?: boolean
  /** Makes this the primary action even when the account itself still reads as connected, e.g. after a stopped sync. */
  required?: boolean
  onSignedIn: (account: Account) => void
}

/**
 * The button that renews the browser sign-in of an existing account, for the
 * page's action bar. It is the primary action when the account needs it and a
 * quiet one otherwise, so a working sign-in can still be refreshed on purpose.
 * Waiting, success and failure are events, reported as toasts; what the
 * account needs stays in the page header.
 */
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

export function SignInAgain({ client, account, disabled = false, required = false, onSignedIn }: SignInAgainProps) {
  useTranslation()
  const needed = signInNeeded(account, required)
  const [waiting, setWaiting] = useState(false)
  const [deviceCode, setDeviceCode] = useState<OAuthDeviceCodePrompt | null>(null)
  const [copiedCode, setCopiedCode] = useState(false)
  const [clientDialogOpen, setClientDialogOpen] = useState(false)
  const [clientId, setClientId] = useState('')
  const [clientSecret, setClientSecret] = useState('')
  const [refreshToken, setRefreshToken] = useState('')
  const [showRefreshToken, setShowRefreshToken] = useState(false)
  const [clearSecret, setClearSecret] = useState(false)
  const [tenant, setTenant] = useState('')
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const [updatingToken, setUpdatingToken] = useState(false)
  const [dialogError, setDialogError] = useState<ClientFailure | null>(null)
  const [jsonError, setJsonError] = useState<string | null>(null)
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const session = useRef<{ id: string | null; canceled: boolean } | null>(null)
  const alive = useRef(true)
  const waitingToast = useRef<string | null>(null)
  const closeWaiting = () => {
    if (waitingToast.current) toast.close(waitingToast.current)
    waitingToast.current = null
  }

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
      if (waitingToast.current) toast.close(waitingToast.current)
      // Leaving the account abandons a sign-in that is still waiting.
      const current = session.current
      if (current) {
        current.canceled = true
        if (current.id) void client.cancelOAuthAccount(current.id).catch(() => undefined)
      }
    }
  }, [client])

  if (account.authentication.kind !== 'oauth2' || account.providerId === null) return null
  const providerId = account.providerId
  const registrationId = account.authentication.configuration.clientRegistrationId
  const isImportedToken = account.authentication.configuration.reauthorization === 'importedToken'
  const isCustomOAuth = providerId === 'gmail'
  const isChina21Vianet = isMicrosoftChina21VianetAccount(account)
  const isChinaByo = isMicrosoftChinaByoRegistration(registrationId)
  const desktopSupported = isImportedToken || !isCustomOAuth || supports('customOAuthClient')
  const hasStoredClientSecret = account.authentication.imap.credentialConfigured
  const savedCustomClientId = account.authentication.configuration.customClientId ?? ''
  const savedCustomTenant = savedMicrosoftCustomTenant(registrationId)
  const isConfidentialRegistration = isConfidentialOAuthRegistration(registrationId)
  const isConfidentialImportedToken = isImportedToken && isConfidentialRegistration
  const chinaByoNeedsSecretDialog = isChinaByo && isConfidentialRegistration && !hasStoredClientSecret
  const errorContext = { providerId, cloud: isChina21Vianet ? ('china21Vianet' as const) : ('global' as const) }

  function openClientDialog() {
    setClientId(savedCustomClientId)
    setClientSecret('')
    setRefreshToken('')
    setShowRefreshToken(false)
    setClearSecret(false)
    setTenant(savedCustomTenant)
    setAdvancedOpen((isConfidentialImportedToken || (isChinaByo && isConfidentialRegistration)) && !hasStoredClientSecret)
    setDialogError(null)
    setJsonError(null)
    setClientDialogOpen(true)
  }

  function closeClientDialog() {
    if (updatingToken) return
    setClientDialogOpen(false)
    setClientSecret('')
    setRefreshToken('')
    setDialogError(null)
    setJsonError(null)
  }

  function handleTokenDialogPaste(event: ClipboardEvent<HTMLInputElement>) {
    const pasted = event.clipboardData?.getData('text') ?? ''
    if (!pasted) return
    const single = parseSingleMicrosoftTokenLine(pasted)
    if (!single) return
    event.preventDefault()
    if (single.emailAddress.toLowerCase() !== account.emailAddress.trim().toLowerCase()) {
      setDialogError(null)
      setJsonError(t('accounts:msTokenReauthEmailMismatch', {
        expected: account.emailAddress,
        actual: single.emailAddress,
      }))
      return
    }
    setClientId(single.clientId)
    setRefreshToken(single.refreshToken)
    setDialogError(null)
    setJsonError(null)
    toast.success(t(single.strippedPassword ? 'accounts:msTokenSmartPasteStripped' : 'accounts:msTokenSmartPasteApplied'))
  }

  async function submitImportedTokenUpdate() {
    if (updatingToken) return
    const trimmedId = clientId.trim()
    const trimmedRefresh = refreshToken.trim()
    const trimmedSecret = clientSecret.trim()
    const trimmedTenant = tenant.trim()
    setJsonError(null)
    if (!isValidMicrosoftClientId(trimmedId)) {
      setDialogError({ code: 'validation', field: 'clientId', message: '' })
      return
    }
    if (!trimmedRefresh) {
      setDialogError({ code: 'validation', field: 'refreshToken', message: '' })
      return
    }
    if (isChina21Vianet && !isValidChina21VianetTenantInput(trimmedTenant)) {
      setDialogError({ code: 'validation', field: 'tenant', message: '' })
      setAdvancedOpen(true)
      return
    }
    const secretUpdate: OAuthClientSecretUpdate = clearSecret
      ? { action: 'clear' }
      : trimmedSecret
        ? { action: 'replace', value: trimmedSecret }
        : { action: 'keep' }
    setDialogError(null)
    setUpdatingToken(true)
    try {
      const outcome = await client.reauthorizeOAuthTokenAccount({
        accountId: account.id,
        expectedRevision: account.revision,
        clientId: trimmedId,
        refreshToken: trimmedRefresh,
        clientSecret: secretUpdate,
        ...(trimmedTenant ? { tenant: trimmedTenant } : {}),
      })
      if (!alive.current) return
      setRefreshToken('')
      setClientSecret('')
      setClientDialogOpen(false)
      onSignedIn(outcome.account)
      toast.success(t('accounts:msTokenUpdated'), outcome.canSend === false || outcome.canWrite === false
        ? {
            description: t(
              outcome.canWrite === false && outcome.canSend !== false
                ? 'accounts:msTokenReadSendNoticeShort'
                : outcome.canWrite === false
                  ? 'accounts:msTokenReadOnlyNoticeShort'
                  : 'accounts:msTokenNoSendNoticeShort',
            ),
          }
        : undefined)
    } catch (cause) {
      if (!alive.current) return
      const failure = clientFailure(cause)
      setDialogError(failure)
      if (failure.field === 'clientSecret' || failure.field === 'tenant') {
        setAdvancedOpen(true)
      }
    } finally {
      if (alive.current) setUpdatingToken(false)
    }
  }

  function applyClientJson(raw: string) {
    const parsed = parseGoogleOAuthClientJson(raw)
    if (parsed.ok) {
      setClientId(parsed.clientId)
      setClientSecret(parsed.clientSecret)
      setDialogError(null)
      setJsonError(null)
      toast.success(t('accounts:oauthClientJsonImported'))
      return
    }
    setDialogError(null)
    setJsonError(t(parsed.reason === 'webClient' ? 'accounts:oauthClientJsonWebUnsupported' : 'accounts:oauthClientJsonInvalid'))
  }

  async function handleFileSelected(file: File | undefined) {
    if (!file) return
    if (file.size > MAX_GOOGLE_CLIENT_JSON_BYTES) {
      setDialogError(null)
      setJsonError(t('accounts:oauthClientJsonInvalid'))
      return
    }
    try {
      const text = await file.text()
      if (alive.current) applyClientJson(text)
    } catch {
      if (alive.current) setJsonError(t('accounts:oauthClientJsonInvalid'))
    }
  }

  async function start(
    customClient?: { clientId: string; clientSecret: string },
    chinaByoOverride?: { clientId: string; tenant: string; clientSecret: OAuthClientSecretUpdate },
  ) {
    if (waiting) return
    const mine = { id: null as string | null, canceled: false }
    session.current = mine
    setCopiedCode(false)
    setDeviceCode(null)
    setWaiting(true)
    const toastId = toast.info(t('accounts:signInWaitingTitle'), { description: t('accounts:signInWaitingDescription'), timeout: 0 })
    waitingToast.current = toastId
    try {
      const handle = await client.reauthorizeOAuthAccount({
        providerId,
        accountId: account.id,
        expectedRevision: account.revision,
        ...(customClient ? { customClient } : {}),
        ...(chinaByoOverride ?? {}),
      })
      mine.id = handle.sessionId
      if (mine.canceled) await client.cancelOAuthAccount(handle.sessionId).catch(() => undefined)
      if (!mine.canceled && alive.current && handle.deviceCode) {
        setDeviceCode(handle.deviceCode)
      }
      const renewed = await client.finishOAuthReauthorization(handle.sessionId)
      if (alive.current && !mine.canceled) {
        onSignedIn(renewed)
        toast.success(t('accounts:signedInAgain'))
      }
    } catch (cause) {
      if (alive.current && !mine.canceled) {
        const failure = clientFailure(cause)
        if ((isCustomOAuth || isChinaByo) && !customClient && !chinaByoOverride && failure.code === 'secretMissing') {
          openClientDialog()
        } else {
          toast.error(t('accounts:signInAgainFailed'), { description: errorText(failure, errorContext) })
        }
      }
    } finally {
      if (session.current === mine) session.current = null
      toast.close(toastId)
      if (waitingToast.current === toastId) waitingToast.current = null
      if (alive.current) {
        setDeviceCode(null)
        setWaiting(false)
      }
    }
  }

  function submitChinaByoClient() {
    const trimmedId = clientId.trim()
    const trimmedTenant = tenant.trim()
    const trimmedSecret = clientSecret.trim()
    setJsonError(null)
    if (!isValidMicrosoftClientId(trimmedId)) {
      setDialogError({ code: 'validation', field: 'clientId', message: '' })
      return
    }
    if (!isValidChina21VianetTenantInput(trimmedTenant)) {
      setDialogError({ code: 'validation', field: 'tenant', message: '' })
      return
    }
    const secretUpdate: OAuthClientSecretUpdate = clearSecret
      ? { action: 'clear' }
      : trimmedSecret
        ? { action: 'replace', value: trimmedSecret }
        : { action: 'keep' }
    if (isConfidentialRegistration && !hasStoredClientSecret && secretUpdate.action === 'keep') {
      setDialogError({ code: 'validation', field: 'clientSecret', message: '' })
      setAdvancedOpen(true)
      return
    }
    setDialogError(null)
    setClientSecret('')
    setClientDialogOpen(false)
    void start(undefined, {
      clientId: trimmedId,
      tenant: trimmedTenant,
      clientSecret: secretUpdate,
    })
  }

  function submitCustomClient() {
    const trimmedId = clientId.trim()
    const trimmedSecret = clientSecret.trim()
    setJsonError(null)
    if (!isValidGoogleClientId(trimmedId)) {
      setDialogError({ code: 'validation', field: 'customClient.clientId', message: '' })
      return
    }
    if (!isValidGoogleClientSecret(trimmedSecret)) {
      setDialogError({ code: 'validation', field: 'customClient.clientSecret', message: '' })
      return
    }
    setDialogError(null)
    setClientSecret('')
    setClientDialogOpen(false)
    void start({ clientId: trimmedId, clientSecret: trimmedSecret })
  }

  function cancel() {
    const current = session.current
    if (!current) return
    current.canceled = true
    if (current.id) void client.cancelOAuthAccount(current.id).catch(() => undefined)
    closeWaiting()
    setDeviceCode(null)
    setWaiting(false)
  }

  async function copyCode(code: string) {
    const copied = await writeClipboardText(code)
    if (!alive.current) return
    setCopiedCode(copied)
    if (!copied) {
      toast.error(t('common:copyFailed'))
      return
    }
    window.setTimeout(() => {
      if (alive.current) setCopiedCode(false)
    }, 2000)
  }

  if (isImportedToken) {
    const tokenClientIdInvalid = dialogError?.field === 'clientId'
    const tokenRefreshInvalid = dialogError?.field === 'refreshToken'
    const tokenSecretInvalid = dialogError?.field === 'clientSecret'
    const tokenTenantInvalid = dialogError?.field === 'tenant'
    const tokenFieldError = tokenClientIdInvalid || tokenRefreshInvalid || tokenSecretInvalid || tokenTenantInvalid
    const isGraph = 'backend' in account && account.backend === 'graph'

    return (
      <>
        <Button
          variant={needed ? 'default' : 'outline'}
          size="sm"
          disabled={disabled || !client.available}
          onClick={openClientDialog}
        >
          {t('accounts:msTokenUpdateAction')}
        </Button>
        <Dialog open={clientDialogOpen} onOpenChange={(open) => {
          if (open) setClientDialogOpen(true)
          else closeClientDialog()
        }}>
          <DialogContent className="sm:max-w-md">
            <DialogHeader>
              <DialogTitle>{t('accounts:msTokenUpdateTitle')}</DialogTitle>
              <DialogDescription>
                {t('accounts:msTokenUpdateDescription', {
                  address: account.emailAddress,
                  protocol: isGraph ? 'Microsoft Graph' : 'IMAP / SMTP',
                })}
              </DialogDescription>
            </DialogHeader>
            <div className="flex flex-col gap-4 py-1">
              {isChina21Vianet && (
                <div role="status" className="rounded-lg bg-foreground/[0.04] px-3 py-2 text-xs text-muted-foreground">
                  {t('accounts:msChina21VianetEndpointBadge', {
                    loginHost: CHINA_21VIANET_LOGIN_HOST,
                    mailHost: isGraph ? CHINA_21VIANET_GRAPH_HOST : CHINA_21VIANET_IMAP_HOST,
                  })}
                </div>
              )}
              <FieldSet disabled={updatingToken} aria-busy={updatingToken} className="gap-3.5">
                <Field data-invalid={tokenClientIdInvalid}>
                  <FieldLabel htmlFor="reauth-ms-client-id" className="text-sm leading-snug font-medium">
                    {t('accounts:oauthClientIdLabel')}
                  </FieldLabel>
                  <Input
                    id="reauth-ms-client-id"
                    value={clientId}
                    onChange={(event) => {
                      setClientId(event.target.value)
                      setDialogError(null)
                      setJsonError(null)
                    }}
                    onPaste={handleTokenDialogPaste}
                    placeholder="00000000-0000-0000-0000-000000000000"
                    autoComplete="off"
                    autoCorrect="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    data-gramm="false"
                    aria-invalid={tokenClientIdInvalid}
                    aria-describedby={tokenClientIdInvalid ? 'reauth-ms-client-id-error' : undefined}
                    className="h-8 font-mono text-xs"
                  />
                  {tokenClientIdInvalid && (
                    <FieldError id="reauth-ms-client-id-error">{errorText(dialogError, errorContext)}</FieldError>
                  )}
                </Field>
                <Field data-invalid={tokenRefreshInvalid}>
                  <FieldLabel htmlFor="reauth-ms-refresh-token" className="text-sm leading-snug font-medium">
                    {t('accounts:msTokenRefreshTokenLabel')}
                  </FieldLabel>
                  <div className="relative">
                    <Input
                      id="reauth-ms-refresh-token"
                      type={showRefreshToken ? 'text' : 'password'}
                      value={refreshToken}
                      onChange={(event) => {
                        setRefreshToken(event.target.value)
                        setDialogError(null)
                        setJsonError(null)
                      }}
                      onPaste={handleTokenDialogPaste}
                      placeholder={t('accounts:msTokenRefreshTokenPlaceholder')}
                      autoComplete="new-password"
                      autoCorrect="off"
                      autoCapitalize="none"
                      spellCheck={false}
                      data-gramm="false"
                      aria-invalid={tokenRefreshInvalid}
                      aria-describedby={tokenRefreshInvalid ? 'reauth-ms-refresh-token-error' : undefined}
                      className="h-8 pr-9 font-mono text-xs"
                    />
                    <button
                      type="button"
                      aria-label={t(showRefreshToken ? 'accounts:msTokenHideSecret' : 'accounts:msTokenShowSecret')}
                      onClick={() => setShowRefreshToken((shown) => !shown)}
                      className="absolute top-1/2 right-2 -translate-y-1/2 rounded p-1 text-muted-foreground transition-colors hover:text-foreground"
                    >
                      <HugeiconsIcon icon={showRefreshToken ? ViewOffSlashIcon : ViewIcon} className="size-3.5" aria-hidden />
                    </button>
                  </div>
                  {tokenRefreshInvalid && (
                    <FieldError id="reauth-ms-refresh-token-error">{errorText(dialogError, errorContext)}</FieldError>
                  )}
                </Field>
                <details
                  open={advancedOpen}
                  onToggle={(event) => setAdvancedOpen(event.currentTarget.open)}
                  className="group/ms-reauth-adv rounded-lg bg-foreground/[0.025] px-3 py-2.5 text-xs"
                >
                  <summary className="flex cursor-pointer list-none items-center gap-2 font-medium text-foreground outline-none [&::-webkit-details-marker]:hidden">
                    <span>{t('accounts:advancedSettings')}</span>
                    <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
                      className="ml-auto size-3.5 shrink-0 text-muted-foreground transition-transform group-open/ms-reauth-adv:rotate-90" />
                  </summary>
                  <div className="mt-3 flex flex-col gap-3">
                    {isConfidentialImportedToken && (
                      <div className="flex items-center justify-between gap-3">
                        <span className="text-xs text-muted-foreground">{t('accounts:msTokenClearClientSecret')}</span>
                        <Switch checked={clearSecret} onCheckedChange={(checked) => {
                          setClearSecret(checked)
                          if (checked) setClientSecret('')
                        }} />
                      </div>
                    )}
                    {!clearSecret && (
                      <Field data-invalid={tokenSecretInvalid}>
                        <FieldLabel htmlFor="reauth-ms-client-secret" className="text-xs font-medium">
                          {t('accounts:msTokenClientSecretOptionalLabel')}
                        </FieldLabel>
                        <Input
                          id="reauth-ms-client-secret"
                          type="password"
                          value={clientSecret}
                          onChange={(event) => {
                            setClientSecret(event.target.value)
                            setDialogError(null)
                          }}
                          placeholder={isConfidentialImportedToken && hasStoredClientSecret
                            ? t('accounts:msTokenKeepStoredSecretPlaceholder')
                            : t('accounts:msTokenClientSecretOptionalPlaceholder')}
                          autoComplete="new-password"
                          autoCorrect="off"
                          autoCapitalize="none"
                          spellCheck={false}
                          data-gramm="false"
                          aria-invalid={tokenSecretInvalid}
                          className="h-8 text-xs"
                        />
                        {tokenSecretInvalid && (
                          <FieldError>{errorText(dialogError, errorContext)}</FieldError>
                        )}
                      </Field>
                    )}
                    <Field data-invalid={tokenTenantInvalid}>
                      <FieldLabel htmlFor="reauth-ms-tenant" className="text-xs font-medium">
                        {t('accounts:msTokenTenantOptionalLabel')}
                      </FieldLabel>
                      <Input
                        id="reauth-ms-tenant"
                        value={tenant}
                        onChange={(event) => {
                          setTenant(event.target.value)
                          setDialogError(null)
                        }}
                        placeholder={isChina21Vianet ? 'contoso.partner.onmschina.cn' : 'contoso.com'}
                        autoComplete="off"
                        autoCapitalize="none"
                        spellCheck={false}
                        aria-invalid={tokenTenantInvalid}
                        className="h-8 text-xs"
                      />
                      <FieldDescription>
                        {t(isChina21Vianet ? 'accounts:msChina21VianetTenantHint' : 'accounts:msTokenTenantOptionalHint')}
                      </FieldDescription>
                      {tokenTenantInvalid && (
                        <FieldError>{errorText(dialogError, errorContext)}</FieldError>
                      )}
                    </Field>
                  </div>
                </details>
              </FieldSet>
              {jsonError && <ErrorNotice message={jsonError} />}
              {dialogError && !tokenFieldError && <ErrorNotice message={errorText(dialogError, errorContext)} />}
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" disabled={updatingToken} onClick={closeClientDialog}>
                {t('accounts:cancelSignIn')}
              </Button>
              <Button type="button" disabled={updatingToken} onClick={() => void submitImportedTokenUpdate()}>
                {updatingToken ? t('accounts:msTokenVerifying') : t('accounts:msTokenUpdateSubmit')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </>
    )
  }

  if (waiting && deviceCode) {
    return (
      <div className="flex max-w-80 flex-wrap items-center justify-end gap-2">
        <code className="select-all rounded border border-border/70 bg-muted/50 px-2 py-1 font-mono text-xs font-semibold tracking-wider">
          {deviceCode.userCode}
        </code>
        <Button type="button" variant="outline" size="sm" onClick={() => void copyCode(deviceCode.userCode)}>
          {copiedCode ? t('accounts:deviceCodeCopied') : t('accounts:deviceCodeCopy')}
        </Button>
        <Button type="button" size="sm" onClick={() => openVerificationUrl(deviceCode.verificationUriComplete ?? deviceCode.verificationUri)}>
          {t('accounts:deviceCodeOpenPage')}
        </Button>
        <Button variant="outline" size="sm" onClick={cancel}>{t('accounts:cancelSignIn')}</Button>
      </div>
    )
  }

  if (waiting) {
    return <Button variant="outline" size="sm" onClick={cancel}>{t('accounts:cancelSignIn')}</Button>
  }

  if (!desktopSupported) {
    return (
      <Button variant="outline" size="sm" disabled title={t('accounts:oauthCustomDesktopOnly')}>
        {t('accounts:oauthCustomDesktopOnly')}
      </Button>
    )
  }

  const idInvalid = dialogError?.field === 'customClient.clientId' || dialogError?.field === 'clientId'
  const secretInvalid = dialogError?.field === 'customClient.clientSecret' || dialogError?.field === 'clientSecret'
  const chinaTenantInvalid = dialogError?.field === 'tenant'

  return (
    <>
      <div className="flex flex-wrap items-center gap-2">
        {((isCustomOAuth && hasStoredClientSecret) || (isChinaByo && !chinaByoNeedsSecretDialog)) && (
          <Button variant="outline" size="sm" disabled={disabled || !client.available} onClick={openClientDialog}>
            {t('accounts:oauthChangeClient')}
          </Button>
        )}
        <Button
          variant={needed ? 'default' : 'outline'}
          size="sm"
          disabled={disabled || !client.available}
          onClick={() => {
            if ((isCustomOAuth && !hasStoredClientSecret) || chinaByoNeedsSecretDialog) openClientDialog()
            else void start()
          }}
        >
          {t('accounts:signInAgain')}
        </Button>
      </div>
      {isChinaByo && (
        <Dialog open={clientDialogOpen} onOpenChange={(open) => {
          if (open) setClientDialogOpen(true)
          else closeClientDialog()
        }}>
          <DialogContent className="sm:max-w-md">
            <DialogHeader>
              <DialogTitle>{t('accounts:msChina21VianetChangeClientTitle')}</DialogTitle>
              <DialogDescription>
                {t('accounts:msChina21VianetChangeClientDescription', { address: account.emailAddress })}
              </DialogDescription>
            </DialogHeader>
            <div className="flex flex-col gap-4 py-1">
              <div role="status" className="rounded-lg bg-foreground/[0.04] px-3 py-2 text-xs text-muted-foreground">
                {t('accounts:msChina21VianetEndpointBadge', {
                  loginHost: CHINA_21VIANET_LOGIN_HOST,
                  mailHost: CHINA_21VIANET_GRAPH_HOST,
                })}
              </div>
              <FieldSet className="gap-3.5">
                <Field data-invalid={idInvalid}>
                  <FieldLabel htmlFor="reauth-cn-client-id" className="text-sm leading-snug font-medium">
                    {t('accounts:msChina21VianetClientIdLabel')}
                  </FieldLabel>
                  <Input
                    id="reauth-cn-client-id"
                    value={clientId}
                    onChange={(event) => {
                      setClientId(event.target.value)
                      setDialogError(null)
                    }}
                    placeholder="00000000-0000-0000-0000-000000000000"
                    autoComplete="off"
                    autoCorrect="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    data-gramm="false"
                    aria-invalid={idInvalid}
                    aria-describedby={idInvalid ? 'reauth-cn-client-id-error' : undefined}
                    className="h-8 font-mono text-xs"
                  />
                  {idInvalid && <FieldError id="reauth-cn-client-id-error">{errorText(dialogError, errorContext)}</FieldError>}
                </Field>
                <Field data-invalid={chinaTenantInvalid}>
                  <FieldLabel htmlFor="reauth-cn-tenant" className="text-sm leading-snug font-medium">
                    {t('accounts:msChina21VianetTenantLabel')}
                  </FieldLabel>
                  <Input
                    id="reauth-cn-tenant"
                    value={tenant}
                    onChange={(event) => {
                      setTenant(event.target.value)
                      setDialogError(null)
                    }}
                    placeholder="contoso.partner.onmschina.cn"
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    aria-invalid={chinaTenantInvalid}
                    aria-describedby={chinaTenantInvalid ? 'reauth-cn-tenant-error' : undefined}
                    className="h-8 text-xs"
                  />
                  <FieldDescription>{t('accounts:msChina21VianetTenantHint')}</FieldDescription>
                  {chinaTenantInvalid && <FieldError id="reauth-cn-tenant-error">{errorText(dialogError, errorContext)}</FieldError>}
                </Field>
                <details
                  open={advancedOpen}
                  onToggle={(event) => setAdvancedOpen(event.currentTarget.open)}
                  className="group/ms-cn-reauth-adv rounded-lg bg-foreground/[0.025] px-3 py-2.5 text-xs"
                >
                  <summary className="flex cursor-pointer list-none items-center gap-2 font-medium text-foreground outline-none [&::-webkit-details-marker]:hidden">
                    <span>{t('accounts:advancedSettings')}</span>
                    <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
                      className="ml-auto size-3.5 shrink-0 text-muted-foreground transition-transform group-open/ms-cn-reauth-adv:rotate-90" />
                  </summary>
                  <div className="mt-3 flex flex-col gap-3">
                    {isConfidentialRegistration && (
                      <div className="flex items-center justify-between gap-3">
                        <span className="text-xs text-muted-foreground">{t('accounts:msTokenClearClientSecret')}</span>
                        <Switch checked={clearSecret} onCheckedChange={(checked) => {
                          setClearSecret(checked)
                          if (checked) setClientSecret('')
                        }} />
                      </div>
                    )}
                    {!clearSecret && (
                      <Field data-invalid={secretInvalid}>
                        <FieldLabel htmlFor="reauth-cn-client-secret" className="text-xs font-medium">
                          {t('accounts:msTokenClientSecretOptionalLabel')}
                        </FieldLabel>
                        <Input
                          id="reauth-cn-client-secret"
                          type="password"
                          value={clientSecret}
                          onChange={(event) => {
                            setClientSecret(event.target.value)
                            setDialogError(null)
                          }}
                          placeholder={isConfidentialRegistration && hasStoredClientSecret
                            ? t('accounts:msTokenKeepStoredSecretPlaceholder')
                            : t('accounts:msTokenClientSecretOptionalPlaceholder')}
                          autoComplete="new-password"
                          autoCorrect="off"
                          autoCapitalize="none"
                          spellCheck={false}
                          data-gramm="false"
                          aria-invalid={secretInvalid}
                          className="h-8 text-xs"
                        />
                        {secretInvalid && <FieldError>{errorText(dialogError, errorContext)}</FieldError>}
                      </Field>
                    )}
                  </div>
                </details>
              </FieldSet>
              {dialogError && !idInvalid && !secretInvalid && !chinaTenantInvalid && (
                <ErrorNotice message={errorText(dialogError, errorContext)} />
              )}
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={closeClientDialog}>
                {t('accounts:cancelSignIn')}
              </Button>
              <Button type="button" onClick={submitChinaByoClient}>
                {t('accounts:oauthChangeClientSubmit')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
      {isCustomOAuth && (
        <Dialog open={clientDialogOpen} onOpenChange={(open) => {
          if (open) setClientDialogOpen(true)
          else closeClientDialog()
        }}>
          <DialogContent className="sm:max-w-md">
            <DialogHeader>
              <DialogTitle>{t('accounts:oauthChangeClientTitle')}</DialogTitle>
              <DialogDescription>{t('accounts:oauthChangeClientDescription')}</DialogDescription>
            </DialogHeader>
            <div className="flex flex-col gap-4 py-1">
              <div className="flex justify-end">
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".json,application/json"
                  className="sr-only"
                  aria-label={t('accounts:oauthImportClientJson')}
                  onChange={(event) => {
                    const file = event.currentTarget.files?.[0]
                    event.currentTarget.value = ''
                    void handleFileSelected(file)
                  }}
                />
                <Button type="button" variant="outline" size="sm" onClick={() => fileInputRef.current?.click()}>
                  {t('accounts:oauthImportClientJson')}
                </Button>
              </div>
              <FieldSet className="gap-4">
                <Field data-invalid={idInvalid}>
                  <FieldLabel htmlFor="reauth-custom-client-id" className="text-sm leading-snug font-medium">
                    {t('accounts:oauthClientIdLabel')}
                  </FieldLabel>
                  <Input
                    id="reauth-custom-client-id"
                    value={clientId}
                    onChange={(event) => {
                      const value = event.target.value
                      if (value.trim().startsWith('{')) {
                        applyClientJson(value)
                      } else {
                        setClientId(value)
                        setDialogError(null)
                        setJsonError(null)
                      }
                    }}
                    placeholder={t('accounts:oauthClientIdPlaceholder')}
                    autoComplete="off"
                    autoCapitalize="none"
                    spellCheck={false}
                    aria-invalid={idInvalid}
                    aria-describedby={idInvalid ? 'reauth-custom-client-id-error' : undefined}
                    className="h-8"
                  />
                  {idInvalid && <FieldError id="reauth-custom-client-id-error">{errorText(dialogError, errorContext)}</FieldError>}
                </Field>
                <Field data-invalid={secretInvalid}>
                  <FieldLabel htmlFor="reauth-custom-client-secret" className="text-sm leading-snug font-medium">
                    {t('accounts:oauthClientSecretLabel')}
                  </FieldLabel>
                  <Input
                    id="reauth-custom-client-secret"
                    type="password"
                    value={clientSecret}
                    onChange={(event) => {
                      setClientSecret(event.target.value)
                      setDialogError(null)
                      setJsonError(null)
                    }}
                    placeholder={t('accounts:oauthClientSecretPlaceholder')}
                    autoComplete="new-password"
                    autoCapitalize="none"
                    spellCheck={false}
                    aria-invalid={secretInvalid}
                    aria-describedby={secretInvalid ? 'reauth-custom-client-secret-error' : undefined}
                    className="h-8"
                  />
                  {secretInvalid && <FieldError id="reauth-custom-client-secret-error">{errorText(dialogError, errorContext)}</FieldError>}
                </Field>
              </FieldSet>
              {jsonError && <ErrorNotice message={jsonError} />}
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={closeClientDialog}>
                {t('accounts:cancelSignIn')}
              </Button>
              <Button type="button" onClick={submitCustomClient}>
                {t('accounts:oauthChangeClientSubmit')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </>
  )
}
