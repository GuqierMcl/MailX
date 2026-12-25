import { useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowLeft01Icon,
  ArrowRight01Icon,
  CheckmarkCircle02Icon,
  Copy01Icon,
  Download04Icon,
  Shield01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { writeClipboardText } from '@/lib/clipboard'
import { InsecureConnectionNotice } from './insecure-connection-notice'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { useAmbientContext } from '@/features/now/ambient/context'
import { NowAmbient } from '@/features/now/ambient/now-ambient'
import { useNowAmbientMode, useNowAmbientScene } from '@/features/now/ambient/preference'
import { resolveOnboardingScene } from '@/features/now/ambient/registry'
import { GreetingIcon } from '@/features/now/greeting-icon'
import { setPendingWebPostSetupOnboarding } from '@/features/onboarding/onboarding-storage'
import { Island } from '@/features/shell/island'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { cn } from '@/lib/utils'
import {
  completeLocalAdminSetup,
  prepareLocalAdminSetup,
  resolveWebBrandName,
  WebAuthApiError,
  type AuthSessionResponse,
  type LocalSetupResult,
  type PreparedLocalSetup,
  type WebBrandingMetadata,
} from './auth-api'
import { TotpQrCode } from './totp-qr-code'
import { WebAuthControls } from './web-auth-controls'
import { WebBrandMark } from './web-branding-chrome'

type SetupPhase = 'credentials' | 'verifyTotp' | 'recoveryCodes'

function downloadRecoveryCodesFile(brandName: string, email: string, codes: readonly string[]) {
  const lines = [
    `${brandName} Server — Two-Factor Recovery Codes`,
    `Account: ${email}`,
    `Generated: ${new Date().toISOString()}`,
    '',
    'Store these one-time recovery codes in a safe place. Each code can be used once.',
    '',
    ...codes,
    '',
  ]
  const blob = new Blob([lines.join('\n')], { type: 'text/plain;charset=utf-8' })
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = 'mailx-totp-recovery-codes.txt'
  document.body.appendChild(link)
  link.click()
  link.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

/**
 * Full-island first-run instance administrator onboarding stage for self-hosted
 * MailX Server. Shares the same `NowAmbient` backdrop and floating `Island` shell
 * as Desktop's `OnboardingStage`, seamlessly handing off into mailbox setup once
 * 2FA is verified and recovery codes are confirmed.
 */
export function WebServerSetupStage({
  oidcEnabled,
  oidcProviderName,
  branding,
  initialError,
  onCompleted,
}: {
  oidcEnabled: boolean
  oidcProviderName: string
  branding?: WebBrandingMetadata | null
  initialError?: string | null
  onCompleted: (session: AuthSessionResponse) => void
}) {
  const brandName = resolveWebBrandName(branding)
  const { t } = useTranslation(['settings', 'onboarding', 'now', 'common'])
  const ambientContext = useAmbientContext()
  const { segment } = ambientContext
  const [ambientScene] = useNowAmbientScene()
  const [ambientMode] = useNowAmbientMode()
  const onboardingScene = resolveOnboardingScene(ambientScene)
  const reducedMotion = usePrefersReducedMotion()

  const [phase, setPhase] = useState<SetupPhase>('credentials')
  const [setupToken, setSetupToken] = useState('')
  const [email, setEmail] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [password, setPassword] = useState('')
  const [totpCode, setTotpCode] = useState('')
  const [prepared, setPrepared] = useState<PreparedLocalSetup | null>(null)
  const [completed, setCompleted] = useState<LocalSetupResult | null>(null)
  const [savedConfirmed, setSavedConfirmed] = useState(false)
  const [copiedSecret, setCopiedSecret] = useState(false)
  const [copiedCodes, setCopiedCodes] = useState(false)
  const [copyFailed, setCopyFailed] = useState<SetupPhase | null>(null)
  const [submitting, setSubmitting] = useState(false)
  const [error, setError] = useState<string | null>(initialError ?? null)

  const handlePrepare = async (ev: FormEvent) => {
    ev.preventDefault()
    if (submitting) return
    setSubmitting(true)
    setError(null)
    try {
      const next = await prepareLocalAdminSetup({
        setupToken: setupToken.trim(),
        email: email.trim(),
        displayName: displayName.trim(),
        password,
      })
      setPrepared(next)
      setTotpCode('')
      setPhase('verifyTotp')
    } catch (err) {
      setError(err instanceof WebAuthApiError ? err.message : t('settings:webAuthFailed'))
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
      setSetupToken('')
      setTotpCode('')
      setCompleted(result)
      setSavedConfirmed(false)
      setPhase('recoveryCodes')
    } catch (err) {
      if (err instanceof WebAuthApiError && err.code === 'invalid_totp') {
        setError(t('settings:webSetupInvalidTotp'))
      } else {
        setError(err instanceof Error ? err.message : t('settings:webAuthFailed'))
      }
    } finally {
      setSubmitting(false)
    }
  }

  const copyText = async (value: string, kind: 'secret' | 'codes') => {
    const ok = await writeClipboardText(value)
    setCopyFailed(ok ? null : phase)
    if (!ok) return
    if (kind === 'secret') {
      setCopiedSecret(true)
      setTimeout(() => setCopiedSecret(false), 1800)
    } else {
      setCopiedCodes(true)
      setSavedConfirmed(true)
      setTimeout(() => setCopiedCodes(false), 1800)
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
              <div className="hidden flex-col gap-2.5 pt-2 lg:flex">
                <div className="flex items-start gap-2.5 rounded-xl bg-background/65 px-3.5 py-2.5 text-xs ring-1 ring-foreground/8">
                  <HugeiconsIcon
                    icon={Shield01Icon}
                    strokeWidth={1.9}
                    className="mt-0.5 size-4 shrink-0 text-emerald-600 dark:text-emerald-400"
                    aria-hidden="true"
                  />
                  <span className="leading-relaxed text-muted-foreground">
                    {t('settings:webSetupTokenLogHint')}
                  </span>
                </div>
              </div>
            </div>

            <div
              data-slot="web-auth-card"
              className="flex w-full flex-col gap-4 rounded-2xl bg-card/95 p-6 shadow-sm ring-1 ring-foreground/10 backdrop-blur-xs sm:p-7"
            >
              {copyFailed === phase && (
                <p role="alert" className="text-xs text-destructive">{t('common:copyFailed')}</p>
              )}
              {error && (
                <div
                  role="alert"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
                >
                  {error}
                </div>
              )}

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
                        <span>{t('settings:webOrLocalAuth')}</span>
                        <div className="h-px flex-1 bg-border" />
                      </div>
                    </>
                  )}

                  <form className="flex flex-col gap-3" onSubmit={(ev) => void handlePrepare(ev)}>
                    <span className="text-xs font-medium text-foreground">
                      {t('settings:webSetupAdminTitle')}
                    </span>
                    <Input
                      required
                      placeholder={t('settings:webSetupTokenPlaceholder')}
                      value={setupToken}
                      onChange={(e) => setSetupToken(e.target.value)}
                      autoComplete="off"
                    />
                    <Input
                      required
                      type="email"
                      placeholder={t('settings:webEmailPlaceholder')}
                      value={email}
                      onChange={(e) => setEmail(e.target.value)}
                      autoComplete="username"
                    />
                    <Input
                      placeholder={t('settings:webDisplayNamePlaceholder')}
                      value={displayName}
                      onChange={(e) => setDisplayName(e.target.value)}
                      autoComplete="name"
                    />
                    <Input
                      required
                      type="password"
                      minLength={8}
                      placeholder={t('settings:webPasswordPlaceholder')}
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      autoComplete="new-password"
                    />
                    <Button
                      type="submit"
                      variant={oidcEnabled ? 'outline' : 'default'}
                      disabled={submitting}
                      className="mt-1 gap-1.5"
                    >
                      <span>{submitting ? t('settings:mcpAgentWorking') : t('settings:webSetupNextTotp')}</span>
                      {!submitting && <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" aria-hidden="true" />}
                    </Button>
                  </form>
                </>
              )}

              {phase === 'verifyTotp' && prepared && (
                <form className="flex flex-col gap-4" onSubmit={(ev) => void handleVerifyTotp(ev)}>
                  <div className="flex flex-col items-center gap-3 rounded-xl bg-muted/40 p-4">
                    <TotpQrCode
                      uri={prepared.otpauthUri}
                      label={t('settings:webSetupQrAlt')}
                    />
                    <div className="flex w-full flex-col gap-1 text-xs">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-medium text-muted-foreground">
                          {t('settings:webTotpSecretLabel')}
                        </span>
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          className="h-6 gap-1 px-2 text-xs"
                          onClick={() => void copyText(prepared.totpSecret, 'secret')}
                        >
                          <HugeiconsIcon
                            icon={copiedSecret ? Tick02Icon : Copy01Icon}
                            className="size-3.5"
                            aria-hidden="true"
                          />
                          <span>{copiedSecret ? t('settings:webCopiedShort') : t('settings:webCopySecret')}</span>
                        </Button>
                      </div>
                      <code className="break-all rounded-md bg-background/80 px-2.5 py-1.5 font-mono text-[11px] select-all">
                        {prepared.totpSecret}
                      </code>
                    </div>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label htmlFor="setup-totp-code" className="text-xs font-medium">
                      {t('settings:webSetupVerifyCodeLabel')}
                    </label>
                    <Input
                      id="setup-totp-code"
                      required
                      inputMode="numeric"
                      autoComplete="one-time-code"
                      placeholder={t('settings:webSetupVerifyCodePlaceholder')}
                      value={totpCode}
                      onChange={(e) => setTotpCode(e.target.value)}
                    />
                  </div>

                  <div className="flex items-center justify-between gap-2 pt-1">
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={submitting}
                      onClick={() => {
                        setError(null)
                        setPhase('credentials')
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

              {phase === 'recoveryCodes' && completed && (
                <div className="flex flex-col gap-4">
                  <div className="flex items-center gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300">
                    <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-4 shrink-0" aria-hidden="true" />
                    <span>{t('settings:webSetupTotpVerifiedBadge')}</span>
                  </div>

                  <div className="flex flex-col gap-1.5 text-xs">
                    <span className="font-medium">{t('settings:webRecoveryCodesLabel')}</span>
                    <div className="grid grid-cols-2 gap-1.5 rounded-lg bg-muted p-3 font-mono select-all">
                      {completed.recoveryCodes.map((code) => (
                        <span key={code}>{code}</span>
                      ))}
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="flex-1 gap-1.5"
                      onClick={() => {
                        downloadRecoveryCodesFile(
                          brandName,
                          completed.session.user?.email ?? email,
                          completed.recoveryCodes,
                        )
                        setSavedConfirmed(true)
                      }}
                    >
                      <HugeiconsIcon icon={Download04Icon} className="size-3.5" aria-hidden="true" />
                      <span>{t('settings:webDownloadRecoveryCodes')}</span>
                    </Button>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="flex-1 gap-1.5"
                      onClick={() => void copyText(completed.recoveryCodes.join('\n'), 'codes')}
                    >
                      <HugeiconsIcon
                        icon={copiedCodes ? Tick02Icon : Copy01Icon}
                        className="size-3.5"
                        aria-hidden="true"
                      />
                      <span>
                        {copiedCodes ? t('settings:webCopiedShort') : t('settings:webCopyRecoveryCodes')}
                      </span>
                    </Button>
                  </div>

                  <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground select-none">
                    <Checkbox
                      checked={savedConfirmed}
                      onCheckedChange={(checked) => setSavedConfirmed(Boolean(checked))}
                    />
                    <span>{t('settings:webSetupSavedCodesConfirm')}</span>
                  </label>

                  <Button
                    type="button"
                    disabled={!savedConfirmed}
                    className="gap-1.5"
                    onClick={() => {
                      setPendingWebPostSetupOnboarding()
                      onCompleted(completed.session)
                    }}
                  >
                    <span>{t('settings:webSetupContinueToAccounts')}</span>
                    <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" aria-hidden="true" />
                  </Button>
                </div>
              )}
            </div>
          </div>
        </div>
      </Island>
    </div>
  )
}
