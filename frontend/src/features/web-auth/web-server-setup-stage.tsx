import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowRight01Icon,
  CheckmarkCircle02Icon,
} from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { InsecureConnectionNotice } from './insecure-connection-notice'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { useAmbientContext } from '@/features/now/ambient/context'
import { NowAmbient } from '@/features/now/ambient/now-ambient'
import { useNowAmbientMode, useNowAmbientScene } from '@/features/now/ambient/preference'
import { resolveOnboardingScene } from '@/features/now/ambient/registry'
import { GreetingIcon } from '@/features/now/greeting-icon'
import { Island } from '@/features/shell/island'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { cn } from '@/lib/utils'
import {
  completeLocalAdminSetup,
  prepareLocalAdminSetup,
  resolveWebBrandName,
  setupLocalAdmin,
  WebAuthApiError,
  type LocalSetupResult,
  type PreparedLocalSetup,
  type RecoveryCodesResult,
  type WebBrandingMetadata,
} from './auth-api'
import { RecoveryCodes, TotpEnrollment } from './totp-enrollment'
import { authErrorKey, type AuthErrorKey } from './auth-errors'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandMark } from './web-branding-chrome'

export function WebServerSetupStage({
  oidcEnabled,
  oidcProviderName,
  branding,
  initialError,
  setupCodes,
  recoveryCodesInvalidation,
  onCodesInvalidated,
  onSetupUnavailable,
  onCreated,
  onSaved,
}: {
  oidcEnabled: boolean
  oidcProviderName: string
  branding?: WebBrandingMetadata | null
  initialError?: AuthErrorKey | null
  setupCodes: RecoveryCodesResult | null
  recoveryCodesInvalidation: number
  onCodesInvalidated: () => void
  onSetupUnavailable: () => void
  onCreated: (result: LocalSetupResult) => void
  onSaved: () => void
}) {
  const brandName = resolveWebBrandName(branding)
  const { t } = useTranslation(['settings', 'onboarding', 'now', 'common'])
  const ambientContext = useAmbientContext()
  const { segment } = ambientContext
  const [ambientScene] = useNowAmbientScene()
  const [ambientMode] = useNowAmbientMode()
  const onboardingScene = resolveOnboardingScene(ambientScene)
  const reducedMotion = usePrefersReducedMotion()

  const [enableTotp, setEnableTotp] = useState(true)
  const [email, setEmail] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [password, setPassword] = useState('')
  const [totpCode, setTotpCode] = useState('')
  const [prepared, setPrepared] = useState<PreparedLocalSetup | null>(null)
  const phase = setupCodes ? 'recoveryCodes' : prepared ? 'verifyTotp' : 'credentials'
  const [submitting, setSubmitting] = useState(false)
  const [error, setError] = useState<AuthErrorKey | null>(initialError ?? null)

  function handleSetupError(err: unknown) {
    if (err instanceof WebAuthApiError) {
      if (err.code === 'setup_unavailable') {
        onSetupUnavailable()
        return
      }
      if (err.code === 'invalid_prepare_token') setPrepared(null)
    }
    setError(authErrorKey(err, 'enrollment'))
  }

  const handlePrepare = async (ev: FormEvent) => {
    ev.preventDefault()
    if (submitting) return
    setSubmitting(true)
    setError(null)
    try {
      const credentials = {
        email: email.trim(),
        displayName: displayName.trim(),
        password,
      }
      if (enableTotp) {
        setPrepared(await prepareLocalAdminSetup(credentials))
      } else {
        onCreated(await setupLocalAdmin({ ...credentials, enableTotp: false }))
      }
    } catch (err) {
      handleSetupError(err)
    } finally {
      setSubmitting(false)
    }
  }

  const handleVerifyTotp = async (ev: FormEvent) => {
    ev.preventDefault()
    if (submitting || !prepared) return
    setSubmitting(true)
    setError(null)
    try {
      const result = await completeLocalAdminSetup({
        prepareToken: prepared.prepareToken,
        totpCode: totpCode.trim(),
      })
      setPassword('')
      setTotpCode('')
      setPrepared(null)
      onCreated(result)
    } catch (err) {
      setTotpCode('')
      handleSetupError(err)
    } finally {
      setSubmitting(false)
    }
  }

  const steps = [
    { key: 'admin', label: t('settings:webSetupStepAdmin'), active: true },
    { key: 'account', label: t('onboarding:steps.account'), active: false },
    { key: 'ai', label: t('onboarding:steps.ai'), active: false },
  ]

  return (
    <div
      data-slot={phase === 'recoveryCodes' ? 'web-auth-setup-complete' : 'web-auth-gate'}
      className="app-canvas flex h-svh flex-col overflow-hidden bg-sidebar p-2 text-foreground"
    >
      <Island className="relative overflow-hidden">
        <div className="pointer-events-none absolute inset-0 overflow-hidden onboarding-ambient-enter motion-reduce:animate-none">
          <NowAmbient context={ambientContext} scene={onboardingScene} mode={ambientMode} />
        </div>

        <header className="relative z-20 flex h-14 shrink-0 items-center justify-between gap-3 px-4 sm:px-6 select-none">
          <div data-slot="web-auth-brand" className="flex items-center gap-2.5">
            <WebBrandMark
              branding={branding}
              width={24}
              height={24}
              className="size-6 rounded-[6px]"
            />
            <span className="text-sm font-semibold tracking-tight">{brandName}</span>
          </div>

          <nav
            aria-label={t('onboarding:progressLabel')}
            className="hidden items-center gap-1.5 rounded-full bg-background/70 px-2.5 py-1 text-xs ring-1 ring-foreground/8 backdrop-blur-xs md:flex"
          >
            {steps.map((step, index) => (
              <div key={step.key} className="flex items-center gap-1.5">
                {index > 0 && <span aria-hidden className="h-px w-4 bg-foreground/15" />}
                <span
                  className={cn(
                    'inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 transition-colors',
                    step.active
                      ? 'bg-primary/12 font-medium text-foreground'
                      : 'text-muted-foreground',
                  )}
                >
                  <span
                    className={cn(
                      'flex size-4 items-center justify-center rounded-full text-[10px] font-semibold',
                      step.active
                        ? 'bg-primary text-primary-foreground'
                        : 'bg-muted text-muted-foreground',
                    )}
                  >
                    {index + 1}
                  </span>
                  <span>{step.label}</span>
                </span>
              </div>
            ))}
          </nav>

          <WebAuthControls recordPreauth inline />
        </header>

        <div className="relative z-10 flex min-h-0 flex-1 flex-col overflow-y-auto px-4 py-4 sm:px-8 sm:py-6">
          <InsecureConnectionNotice className="mx-auto mb-4 w-full max-w-4xl" />
          <div className="mx-auto my-auto grid w-full max-w-4xl grid-cols-1 items-center gap-8 lg:grid-cols-[minmax(260px,0.9fr)_minmax(340px,1.1fr)]">
            <div className="flex flex-col items-start gap-4 text-left">
              <p className="inline-flex items-center gap-1.5 rounded-full bg-background/70 px-3 py-1 text-xs font-medium text-muted-foreground ring-1 ring-foreground/8">
                <GreetingIcon segment={segment} mode={reducedMotion ? 'none' : 'first'} />
                <span>{t(`now:greeting.${segment}`)}</span>
              </p>
              <h1 className="text-2xl font-semibold tracking-tight text-balance sm:text-3xl">
                {phase === 'credentials' && t('settings:webSetupStageTitle')}
                {phase === 'verifyTotp' && t('settings:webSetupTotpTitle')}
                {phase === 'recoveryCodes' && t('settings:webSetupCompleteTitle')}
              </h1>
              <p className="max-w-md text-sm leading-relaxed text-muted-foreground">
                {phase === 'credentials' && t('settings:webSetupStageSubtitle')}
                {phase === 'verifyTotp' && t('settings:webSetupTotpSubtitle')}
                {phase === 'recoveryCodes' && t('settings:webSetupCompleteHint')}
              </p>
            </div>

            <div
              data-slot="web-auth-card"
              className="flex w-full flex-col gap-4 rounded-2xl bg-card/95 p-6 shadow-sm ring-1 ring-foreground/10 backdrop-blur-xs sm:p-7"
            >
              {error && <ErrorNotice message={t(error)} />}

              {phase === 'credentials' && (
                <>
                  {oidcEnabled && (
                    <>
                      <Button
                        type="button"
                        className="w-full"
                        onClick={() => {
                          const currentPath = window.location.pathname + window.location.search
                          const loginUrl =
                            currentPath && currentPath !== '/'
                              ? `/api/v1/auth/oidc/login?return_to=${encodeURIComponent(currentPath)}`
                              : '/api/v1/auth/oidc/login'
                          window.location.assign(loginUrl)
                        }}
                      >
                        {t('settings:webSignInOidc', { provider: oidcProviderName })}
                      </Button>
                      <div className="flex items-center gap-2 text-xs text-muted-foreground">
                        <div className="h-px flex-1 bg-border" />
                        <span>{t('settings:webOrCreateAdmin')}</span>
                        <div className="h-px flex-1 bg-border" />
                      </div>
                    </>
                  )}

                  <form className="flex flex-col gap-3" onSubmit={(ev) => void handlePrepare(ev)}>
                    <Input
                      required
                      type="email"
                      disabled={submitting}
                      aria-label={t('settings:webEmailPlaceholder')}
                      placeholder={t('settings:webEmailPlaceholder')}
                      value={email}
                      onChange={(e) => setEmail(e.target.value)}
                      autoComplete="username"
                    />
                    <Input
                      disabled={submitting}
                      aria-label={t('settings:webDisplayNamePlaceholder')}
                      placeholder={t('settings:webDisplayNamePlaceholder')}
                      value={displayName}
                      onChange={(e) => setDisplayName(e.target.value)}
                      autoComplete="name"
                    />
                    <Input
                      required
                      type="password"
                      minLength={8}
                      disabled={submitting}
                      aria-label={t('settings:webPasswordPlaceholder')}
                      placeholder={t('settings:webPasswordPlaceholder')}
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      autoComplete="new-password"
                    />
                    <label className="flex cursor-pointer items-center gap-2 text-xs select-none">
                      <Checkbox checked={enableTotp} disabled={submitting} onCheckedChange={setEnableTotp} />
                      {t('settings:webSetupEnableTotp')}
                    </label>
                    {!enableTotp && (
                      <p role="alert" className="text-xs leading-relaxed text-destructive">
                        {t('settings:webSetupSkipWarning')}
                      </p>
                    )}
                    <Button
                      type="submit"
                      variant={oidcEnabled ? 'outline' : 'default'}
                      disabled={submitting}
                      className="mt-1 gap-1.5"
                    >
                      <span>
                        {submitting
                          ? t('settings:mcpAgentWorking')
                          : t(enableTotp ? 'settings:webSetupNextTotp' : 'settings:webSetupSubmit')}
                      </span>
                      {!submitting && <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" aria-hidden="true" />}
                    </Button>
                  </form>
                </>
              )}

              {phase === 'verifyTotp' && prepared && (
                <form className="flex flex-col gap-4" onSubmit={(ev) => void handleVerifyTotp(ev)}>
                  <TotpEnrollment prepared={prepared} code={totpCode} onChange={setTotpCode} busy={submitting} />
                  <div className="flex items-center justify-between gap-2 pt-1">
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={submitting}
                      onClick={() => {
                        setError(null)
                        setPrepared(null)
                        setTotpCode('')
                      }}
                    >
                      <HugeiconsIcon icon={ArrowLeft01Icon} className="size-4" aria-hidden="true" />
                      <span>{t('settings:webSetupBack')}</span>
                    </Button>
                    <Button type="submit" disabled={submitting} className="gap-1.5">
                      <span>{submitting ? t('settings:mcpAgentWorking') : t('settings:webSetupVerifyAndCreate')}</span>
                      {!submitting && <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" aria-hidden="true" />}
                    </Button>
                  </div>
                </form>
              )}

              {setupCodes && (
                <div className="flex flex-col gap-4">
                  <div className="flex items-center gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300">
                    <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-4 shrink-0" aria-hidden="true" />
                    <span>{t('settings:webSetupTotpVerifiedBadge')}</span>
                  </div>

                  <RecoveryCodes
                    codes={setupCodes.recoveryCodes}
                    version={setupCodes.recoveryCodesVersion}
                    invalidation={recoveryCodesInvalidation}
                    onInvalidated={onCodesInvalidated}
                    email={email.trim()}
                    brandName={brandName}
                    continueLabel={t('settings:webSetupContinueToAccounts')}
                    onSaved={onSaved}
                  />
                </div>
              )}
            </div>
          </div>
        </div>
      </Island>
    </div>
  )
}
