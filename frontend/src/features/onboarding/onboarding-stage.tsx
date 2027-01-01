import { useCallback, useContext, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowRight01Icon,
  CheckmarkCircle02Icon,
  CloudSyncIcon,
  FileImportIcon,
  LanguagesIcon,
  Loading03Icon,
  McpServerIcon,
  Settings01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Spinner } from '@/components/ui/spinner'
import type { Account, AccountSyncState, AiState, LanguagePreference } from '@/generated/accounts'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AddAccountFlow, type AddAccountPreviewState } from '@/features/accounts/add-account-flow'
import { AiMark } from '@/features/ai/ai-mark'
import { useAssistantUsable } from '@/features/ai/use-assistant-usable'
import { useAmbientContext } from '@/features/now/ambient/context'
import { NowAmbient } from '@/features/now/ambient/now-ambient'
import { useNowAmbientMode, useNowAmbientScene } from '@/features/now/ambient/preference'
import { resolveOnboardingScene } from '@/features/now/ambient/registry'
import { AiConnectFlow, type AiConnectCompleteInfo } from '@/features/settings/ai-connect-flow'
import { useAiState } from '@/features/settings/ai-queries'
import type { SettingsTarget } from '@/features/settings/settings-dialog'
import { useSettings, useUpdateGeneral } from '@/features/settings/settings-queries'
import { Island } from '@/features/shell/island'
import { resolveWebBrandName } from '@/features/web-auth/auth-api'
import { WebBrandMark } from '@/features/web-auth/web-branding-chrome'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys, mailKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { AccountStagePreview } from './account-stage-preview'
import { AiShowcaseStage } from './ai-showcase-stage'
import { OnboardingBackupImportDialog } from './onboarding-backup-import-dialog'
import { OnboardingFinale } from './onboarding-finale'
import { clearPendingWebPostSetupOnboarding, markOnboardingCompleted } from './onboarding-storage'
import { WelcomeStep } from './welcome-step'
import { filterSyncStates, useSyncStates } from '../mail/mail-sync-store'

export type OnboardingAct = 'welcome' | 'account' | 'ai'
export type OnboardingMode = 'firstRun' | 'readd' | 'replay'

const ACTS: OnboardingAct[] = ['welcome', 'account', 'ai']

const INITIAL_PREVIEW: AddAccountPreviewState = {
  step: 'method',
  provider: null,
  verified: false,
  emailAddress: '',
  displayName: '',
  color: null,
  useProviderIcon: true,
}

export type OnboardingStageProps = {
  client: MailxClient
  initialAct: OnboardingAct
  mode: OnboardingMode
  accounts: Account[]
  syncStates: Record<string, AccountSyncState>
  leaving?: boolean
  webInstanceId?: string | null
  onAccountCreated: (account: Account) => void
  onOpenSettings: (target?: SettingsTarget) => void
  onComplete: () => void
}

/**
 * Full-island three-act Welcome stage floating on the app canvas over the
 * 60fps time-of-day `NowAmbient` vector backdrop.
 */
export function OnboardingStage({
  client,
  initialAct,
  mode,
  accounts,
  syncStates: syncStatesProp,
  leaving = false,
  webInstanceId = null,
  onAccountCreated,
  onOpenSettings,
  onComplete,
}: OnboardingStageProps) {
  // Live sync snapshots from the store; the prop (a live view in production)
  // only covers callers that render this stage without the store populated.
  const subscribedSyncStates = useSyncStates()
  const syncStates = Object.keys(subscribedSyncStates).length > 0 ? filterSyncStates(subscribedSyncStates, accounts) : syncStatesProp
  const { i18n } = useTranslation()
  const webSecurity = useContext(WebInstanceSecurityContext)
  const selfHosted = webSecurity !== null
  const webBranding = webSecurity?.branding
  const brandName = resolveWebBrandName(webBranding)
  const queryClient = useQueryClient()
  const ambientContext = useAmbientContext()
  const { segment } = ambientContext
  const [ambientScene] = useNowAmbientScene()
  const [ambientMode] = useNowAmbientMode()
  const onboardingScene = resolveOnboardingScene(ambientScene)
  const settings = useSettings(client)
  const updateGeneral = useUpdateGeneral(client)
  const aiState = useAiState(client)
  const assistant = useAssistantUsable(client)
  const reducedMotion = usePrefersReducedMotion()

  const [act, setAct] = useState<OnboardingAct>(initialAct)
  const [finale, setFinale] = useState<{ aiReady: boolean; aiLabel: string | null } | null>(null)
  const [accountResetKey, setAccountResetKey] = useState(0)
  const [addingAnotherAccount, setAddingAnotherAccount] = useState(false)
  const [addingAnotherAi, setAddingAnotherAi] = useState(false)
  const [backupImportOpen, setBackupImportOpen] = useState(false)
  const [preview, setPreview] = useState<AddAccountPreviewState>(INITIAL_PREVIEW)
  const [langOpen, setLangOpen] = useState(false)

  const handlePreviewChange = useCallback((next: AddAccountPreviewState) => {
    setPreview(next)
  }, [])

  const remoteAccounts = useMemo(
    () => accounts.filter((account) => account.authentication.kind !== 'local'),
    [accounts],
  )
  const actIndex = ACTS.indexOf(act)
  const canExitNow = mode === 'replay' && remoteAccounts.length > 0
  const showAccountSummary = act === 'account' && remoteAccounts.length > 0 && !addingAnotherAccount
  const showAiAlreadyReady = act === 'ai' && assistant.usable && !addingAnotherAi

  const latestAccount = remoteAccounts.at(-1) ?? null
  const isAnySyncing = useMemo(() => (
    remoteAccounts.some((account) => {
      const state = syncStates[account.id]
      if (!state) return true
      return state.phase === 'syncing'
    })
  ), [remoteAccounts, syncStates])

  const switchLanguage = (language: LanguagePreference) => {
    setLangOpen(false)
    if (!settings.data?.settings.general) return
    updateGeneral.mutate({ language })
  }

  const handleCreated = (account: Account) => {
    onAccountCreated(account)
    setAddingAnotherAccount(false)
    // Returning user who removed their last account and already has AI ready goes straight back to work.
    if (mode === 'readd' && assistant.usable) {
      onComplete()
      return
    }
    setAct('ai')
  }

  const publishAiState = (next: AiState) => {
    queryClient.setQueryData(aiKeys.state(), next)
  }

  const startFinale = useCallback((override?: { aiReady: boolean; aiLabel: string | null }) => {
    clearPendingWebPostSetupOnboarding(webInstanceId)
    markOnboardingCompleted(webInstanceId)
    if (reducedMotion) {
      onComplete()
      return
    }
    const fallbackLabel = assistant.service || aiState.data?.defaultModel?.name || null
    setFinale(override ?? {
      aiReady: assistant.usable,
      aiLabel: assistant.usable ? fallbackLabel : null,
    })
  }, [aiState.data?.defaultModel?.name, assistant.service, assistant.usable, onComplete, reducedMotion, webInstanceId])

  return (
    <div
      data-slot="onboarding-stage"
      data-act={finale ? 'finale' : act}
      className={cn(
        'flex h-full min-h-0 flex-col px-2 pb-2',
        leaving && 'onboarding-stage-leave motion-reduce:animate-none',
      )}
    >
      <Island className="relative flex min-h-0 flex-1 flex-col">
        <div className="pointer-events-none absolute inset-0 overflow-hidden onboarding-ambient-enter motion-reduce:animate-none">
          <NowAmbient context={ambientContext} scene={onboardingScene} mode={ambientMode} />
        </div>

        {/* Top bar: brand (acts 2–3), 3-act pill indicator, language + settings (+ exit in replay) */}
        <header
          aria-hidden={finale ? true : undefined}
          inert={finale ? true : undefined}
          style={initialAct === 'welcome' && !finale ? { animationDelay: '360ms' } : undefined}
          className={cn(
            'relative z-10 flex shrink-0 items-center justify-between gap-3 px-4 pt-3.5 pb-2 sm:px-6',
            initialAct === 'welcome' && !finale && 'onboarding-header-in motion-reduce:animate-none',
            finale && 'pointer-events-none -translate-y-1.5 opacity-0 transition-[opacity,transform] duration-300 ease-out motion-reduce:transition-none',
          )}
        >
          <div className="flex min-w-0 flex-1 items-center gap-2">
            {act !== 'welcome' && (
              <div className="flex items-center gap-2 animate-in fade-in-0 duration-200 motion-reduce:animate-none">
                <WebBrandMark branding={webBranding} width={22} height={22} className="size-[22px] rounded-[5px]" />
                <span className="text-sm font-semibold tracking-tight">{brandName}</span>
              </div>
            )}
          </div>

          <nav aria-label={t('onboarding:progressLabel')} className="flex items-center gap-2">
            {ACTS.map((item, index) => {
              const active = item === act
              const done = index < actIndex
              const isAi = item === 'ai'
              const clickable = done || (mode === 'replay' && remoteAccounts.length > 0)
              return (
                <button
                  key={item}
                  type="button"
                  disabled={!clickable}
                  aria-current={active ? 'step' : undefined}
                  onClick={() => {
                    if (!clickable) return
                    setAddingAnotherAccount(false)
                    setAddingAnotherAi(false)
                    setAct(item)
                  }}
                  className={cn(
                    'flex items-center gap-1.5 rounded-full px-2 py-1 text-xs transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring',
                    active ? 'font-medium text-foreground' : 'text-muted-foreground',
                    clickable ? 'cursor-pointer hover:text-foreground' : 'cursor-default',
                  )}
                >
                  <span
                    className={cn(
                      'flex h-2 items-center justify-center rounded-full transition-all duration-200',
                      active
                        ? isAi
                          ? 'w-7 bg-[image:var(--ai-gradient)]'
                          : 'w-7 bg-foreground'
                        : done
                        ? 'w-2 bg-foreground/60'
                        : 'w-2 bg-foreground/20',
                    )}
                  />
                  <span className="hidden sm:inline">{t(`onboarding:steps.${item}`)}</span>
                </button>
              )
            })}
          </nav>

          <div className="flex min-w-0 flex-1 items-center justify-end gap-1">
            <Popover open={langOpen} onOpenChange={setLangOpen}>
              <PopoverTrigger
                render={
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    aria-label={t('onboarding:language')}
                    className="h-8 gap-1.5 px-2.5 text-xs text-muted-foreground hover:text-foreground"
                  />
                }
              >
                <HugeiconsIcon icon={LanguagesIcon} strokeWidth={1.9} className="size-3.5" aria-hidden="true" />
                <span>{i18n.language.startsWith('zh') ? '中文' : 'EN'}</span>
              </PopoverTrigger>
              <PopoverContent align="end" className="w-36 p-1">
                {(['zh-CN', 'en'] as const).map((code) => {
                  const active = i18n.language === code
                  return (
                    <button
                      key={code}
                      type="button"
                      onClick={() => switchLanguage(code)}
                      className={cn(
                        'flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-xs transition-colors hover:bg-muted',
                        active && 'font-medium text-foreground',
                      )}
                    >
                      <span>{code === 'zh-CN' ? '简体中文' : 'English'}</span>
                      {active && <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden="true" />}
                    </button>
                  )
                })}
              </PopoverContent>
            </Popover>

            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t('settings:title')}
              onClick={() => onOpenSettings()}
            >
              <HugeiconsIcon icon={Settings01Icon} strokeWidth={1.9} className="size-4" aria-hidden="true" />
            </Button>

            {canExitNow && (
              <Button type="button" variant="ghost" size="sm" onClick={onComplete} className="h-8 px-2.5 text-xs">
                {t('onboarding:exitReplay')}
              </Button>
            )}
          </div>
        </header>

        {/* Main stage content: outer container clips entrance translateY so scrollbars never flash during transitions. */}
        <div className="relative z-10 flex min-h-0 flex-1 flex-col overflow-hidden">
          {finale ? (
            <OnboardingFinale
              key="act-finale"
              segment={segment}
              accounts={remoteAccounts}
              aiReady={finale.aiReady}
              aiServiceLabel={finale.aiLabel}
              onFinish={onComplete}
            />
          ) : (
            <>
          {act === 'welcome' && (
            <div key="act-welcome" className="size-full overflow-x-hidden overflow-y-auto">
              <WelcomeStep
                selfHosted={selfHosted}
                segment={segment}
                onStart={() => setAct('account')}
                onOpenSettings={() => onOpenSettings({ section: 'general' })}
              />
            </div>
          )}

          {act === 'account' && (
            <div
              key="act-account"
              className="size-full overflow-x-hidden overflow-y-auto onboarding-stage-in motion-reduce:animate-none"
            >
              <div className="mx-auto grid min-h-full w-full max-w-5xl grid-cols-1 items-center gap-6 px-5 py-4 sm:px-8 lg:grid-cols-[minmax(280px,0.86fr)_minmax(380px,1.14fr)] lg:gap-10">
              <div className="hidden lg:flex lg:flex-col lg:gap-5">
                <AccountStagePreview preview={preview} selfHosted={selfHosted} />
              </div>

              <div className="flex flex-col gap-2.5">
              <div className="flex h-[min(600px,calc(100dvh-11.5rem))] min-h-[420px] flex-col overflow-hidden rounded-2xl bg-background/88 shadow-xs ring-1 ring-foreground/8">
                {showAccountSummary ? (
                  <div className="flex flex-1 flex-col justify-between p-6">
                    <div className="flex flex-col gap-4">
                      <div>
                        <h2 className="text-lg font-semibold tracking-tight">
                          {t('onboarding:account.connectedTitle', { count: remoteAccounts.length })}
                        </h2>
                        <p className="mt-1 text-sm text-muted-foreground">{t('onboarding:account.connectedDescription')}</p>
                      </div>
                      <ul className="flex flex-col gap-2">
                        {remoteAccounts.map((account) => (
                          <li key={account.id} className="flex items-center gap-3 rounded-xl bg-muted/45 px-3.5 py-2.5">
                            <AccountAvatar
                              accountId={account.id}
                              displayName={account.displayName}
                              color={account.color}
                              providerId={account.providerId}
                              useProviderIcon={account.useProviderIcon}
                              icon={account.icon}
                              className="size-7 shrink-0"
                            />
                            <div className="min-w-0 flex-1">
                              <p className="truncate text-sm font-medium">{account.displayName}</p>
                              <p className="truncate text-xs text-muted-foreground select-text">{account.emailAddress}</p>
                            </div>
                            <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-4 shrink-0 text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
                          </li>
                        ))}
                      </ul>
                    </div>

                    <div className="flex flex-wrap items-center justify-between gap-3 pt-4">
                      <Button
                        type="button"
                        variant="outline"
                        onClick={() => {
                          setAddingAnotherAccount(true)
                          setAccountResetKey((key) => key + 1)
                        }}
                      >
                        <HugeiconsIcon icon={Add01Icon} className="size-4" aria-hidden="true" />
                        {t('onboarding:account.addAnotherMailbox')}
                      </Button>
                      <Button type="button" onClick={() => setAct('ai')}>
                        <span>{t('onboarding:account.continueToAi')}</span>
                        <HugeiconsIcon icon={ArrowRight01Icon} className="size-4" aria-hidden="true" />
                      </Button>
                    </div>
                  </div>
                ) : (
                  <AddAccountFlow
                    client={client}
                    active
                    resetKey={accountResetKey}
                    accounts={accounts}
                    embedded
                    onCreated={handleCreated}
                    onStateChange={handlePreviewChange}
                    leadingAction={
                      addingAnotherAccount && remoteAccounts.length > 0 ? (
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          onClick={() => {
                            setAddingAnotherAccount(false)
                            setAct('ai')
                          }}
                        >
                          {t('onboarding:account.backToAi')}
                        </Button>
                      ) : mode !== 'readd' ? (
                        <Button type="button" variant="ghost" size="sm" onClick={() => setAct('welcome')}>
                          {t('onboarding:account.backToWelcome')}
                        </Button>
                      ) : null
                    }
                  />
                )}
              </div>

              {!showAccountSummary && (
                <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-1">
                  <button
                    type="button"
                    data-testid="onboarding-connect-sync-trigger"
                    onClick={() => onOpenSettings({ section: 'syncBackup' })}
                    className="inline-flex items-center gap-1.5 text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  >
                    <HugeiconsIcon icon={CloudSyncIcon} className="size-3.5 shrink-0" aria-hidden="true" />
                    <span>{t('onboarding:account.cloudSyncHint')}</span>
                    <span className="font-medium text-foreground underline-offset-4 hover:underline">
                      {t('onboarding:account.cloudSyncAction')}
                    </span>
                  </button>
                  <button
                    type="button"
                    data-testid="onboarding-import-backup-trigger"
                    onClick={() => setBackupImportOpen(true)}
                    className="inline-flex items-center gap-1.5 text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  >
                    <HugeiconsIcon icon={FileImportIcon} className="size-3.5 shrink-0" aria-hidden="true" />
                    <span>{t('onboarding:account.importBackupHint')}</span>
                    <span className="font-medium text-foreground underline-offset-4 hover:underline">
                      {t('onboarding:account.importBackupAction')}
                    </span>
                  </button>
                </div>
              )}
              </div>
              </div>
            </div>
          )}

          {act === 'ai' && (
            <div
              key="act-ai"
              className="size-full overflow-x-hidden overflow-y-auto onboarding-stage-in motion-reduce:animate-none"
            >
              <div className="mx-auto flex min-h-full w-full max-w-5xl flex-col justify-center gap-5 px-5 py-4 sm:px-8">
              <div className="grid grid-cols-1 items-center gap-6 lg:grid-cols-[minmax(280px,0.9fr)_minmax(380px,1.1fr)] lg:gap-10">
                <AiShowcaseStage selfHosted={selfHosted} />

                <div className="flex flex-col gap-3">
                  <div className="flex h-[min(520px,calc(100dvh-13rem))] min-h-[380px] flex-col overflow-hidden rounded-2xl bg-background/88 p-4 shadow-xs ring-1 ring-foreground/8">
                    {showAiAlreadyReady ? (
                      <div className="flex flex-1 flex-col justify-between p-2">
                        <div className="flex flex-col gap-3">
                          <div className="flex size-10 items-center justify-center rounded-2xl bg-muted/60">
                            <AiMark className="size-5" />
                          </div>
                          <h3 className="text-base font-semibold tracking-tight">{t('onboarding:ai.alreadyConfiguredTitle')}</h3>
                          <p className="text-sm leading-relaxed text-muted-foreground">
                            {t('onboarding:ai.alreadyConfiguredDescription', {
                              model: aiState.data?.defaultModel?.name ?? assistant.service,
                            })}
                          </p>
                        </div>
                        <div className="flex flex-wrap items-center justify-between gap-2 pt-4">
                          <Button type="button" variant="outline" onClick={() => setAddingAnotherAi(true)}>
                            <HugeiconsIcon icon={Add01Icon} className="size-4" aria-hidden="true" />
                            {t('onboarding:ai.addAnotherProvider')}
                          </Button>
                          <Button
                            type="button"
                            onClick={() => startFinale({
                              aiReady: true,
                              aiLabel: assistant.service || aiState.data?.defaultModel?.name || null,
                            })}
                          >
                            {t('onboarding:ai.finishReady')}
                          </Button>
                        </div>
                      </div>
                    ) : aiState.isPending ? (
                      <div className="flex flex-1 items-center justify-center"><Spinner className="size-5" /></div>
                    ) : aiState.data ? (
                      <AiConnectFlow
                        client={client}
                        state={aiState.data}
                        editing={null}
                        mode="onboarding"
                        onState={publishAiState}
                        onClose={() => {
                          if (addingAnotherAi) setAddingAnotherAi(false)
                          else startFinale()
                        }}
                        onComplete={(info: AiConnectCompleteInfo) => {
                          startFinale({
                            aiReady: true,
                            aiLabel: info.serviceName || info.modelName || null,
                          })
                        }}
                      />
                    ) : null}
                  </div>

                  {/* Subtle MCP hint + guilt-free skip */}
                  <div className="flex flex-wrap items-center justify-between gap-2 px-1">
                    <button
                      type="button"
                      onClick={() => onOpenSettings({ section: 'mcp' })}
                      className="inline-flex items-center gap-1.5 text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:rounded-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                    >
                      <HugeiconsIcon icon={McpServerIcon} className="size-3.5 shrink-0" aria-hidden="true" />
                      <span>{t('onboarding:ai.mcpHint')}</span>
                      <span className="font-medium text-foreground underline-offset-4 hover:underline">
                        {t(selfHosted ? 'onboarding:web.mcpAction' : 'onboarding:ai.mcpAction')}
                      </span>
                    </button>

                    {!showAiAlreadyReady && (
                      <Button type="button" variant="ghost" size="sm" onClick={() => startFinale()} className="text-xs text-muted-foreground hover:text-foreground">
                        {t('onboarding:ai.skip')}
                      </Button>
                    )}
                  </div>
                </div>
              </div>

              {/* Floating live background sync status pill */}
              {latestAccount && (
                <div
                  role="status"
                  data-slot="onboarding-sync-pill"
                  className="mx-auto flex flex-wrap items-center gap-2.5 rounded-full bg-muted/65 px-3.5 py-1.5 text-xs text-muted-foreground shadow-2xs lg:mx-0 lg:self-start"
                >
                  <AccountAvatar
                    accountId={latestAccount.id}
                    displayName={latestAccount.displayName}
                    color={latestAccount.color}
                    providerId={latestAccount.providerId}
                    useProviderIcon={latestAccount.useProviderIcon}
                    icon={latestAccount.icon}
                    className="size-4 shrink-0 text-[9px]"
                  />
                  <span className="font-medium text-foreground">
                    {remoteAccounts.length > 1
                      ? t('onboarding:syncPill.connectedMany', { account: latestAccount.emailAddress, count: remoteAccounts.length })
                      : t('onboarding:syncPill.connected', { account: latestAccount.emailAddress })}
                  </span>
                  <span className="inline-flex items-center gap-1">
                    {isAnySyncing ? (
                      <HugeiconsIcon icon={Loading03Icon} className="size-3 animate-spin motion-reduce:animate-none" aria-hidden="true" />
                    ) : (
                      <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-3 text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
                    )}
                    <span>{t(isAnySyncing ? 'onboarding:syncPill.syncing' : 'onboarding:syncPill.synced')}</span>
                  </span>
                  <button
                    type="button"
                    onClick={() => {
                      setAddingAnotherAccount(true)
                      setAccountResetKey((key) => key + 1)
                      setAct('account')
                    }}
                    className="inline-flex items-center gap-0.5 rounded-full bg-background/80 px-2 py-0.5 font-medium text-foreground transition-colors hover:bg-background focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
                  >
                    <HugeiconsIcon icon={Add01Icon} className="size-3" aria-hidden="true" />
                    <span>{t('onboarding:syncPill.addAnother')}</span>
                  </button>
                </div>
              )}
              </div>
            </div>
          )}
            </>
          )}
        </div>
      </Island>
      <OnboardingBackupImportDialog
        client={client}
        open={backupImportOpen}
        onOpenChange={setBackupImportOpen}
        onImported={() => {
          setAddingAnotherAccount(false)
          void queryClient.invalidateQueries({ queryKey: mailKeys.all })
        }}
      />
    </div>
  )
}
