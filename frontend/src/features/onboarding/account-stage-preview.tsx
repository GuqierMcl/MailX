import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { CheckmarkCircle02Icon, Copy01Icon, InboxIcon, Shield01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar } from '@/features/accounts/account-mark'
import type { AddAccountPreviewState } from '@/features/accounts/add-account-flow'
import { ProviderIcon } from '@/features/accounts/provider-badge'
import { cn } from '@/lib/utils'

/**
 * Reactive left-pane stage for Act 2 ("Connect mail"). Morphs smoothly as the
 * user progresses through provider pick -> credentials/OAuth -> naming & color.
 */
export function AccountStagePreview({ preview, selfHosted }: { preview: AddAccountPreviewState; selfHosted: boolean }) {
  useTranslation()

  if (preview.step === 'profile') {
    const label = preview.displayName.trim() || preview.emailAddress || t('onboarding:account.preview.profile.fallbackName')
    return (
      <div key="profile" className="flex flex-col gap-4 animate-view-in-up motion-reduce:animate-none">
        <div>
          <p className="text-xs font-medium text-muted-foreground">{t('onboarding:account.preview.profile.eyebrow')}</p>
          <h2 className="mt-1 text-xl font-semibold tracking-tight">{t('onboarding:account.preview.profile.title')}</h2>
          <p className="mt-1.5 text-sm leading-relaxed text-muted-foreground">{t('onboarding:account.preview.profile.description')}</p>
        </div>

        {/* Live miniature sidebar row */}
        <div className="flex flex-col gap-2 rounded-2xl bg-muted/45 p-4">
          <span className="text-[11px] font-medium text-muted-foreground">{t('onboarding:account.preview.profile.sidebarLabel')}</span>
          <div className="flex items-center gap-2.5 rounded-xl bg-background/85 px-3 py-2.5 shadow-2xs">
            {preview.color && <AccountBar color={preview.color} className="h-4 w-[3px]" />}
            <AccountAvatar
              displayName={label}
              color={preview.color}
              providerId={preview.provider?.id ?? null}
              useProviderIcon={preview.useProviderIcon}
              className="size-6 shrink-0"
            />
            <div className="min-w-0 flex-1">
              <p className="truncate text-sm font-medium">{label}</p>
              {preview.emailAddress && <p className="truncate text-[11px] text-muted-foreground">{preview.emailAddress}</p>}
            </div>
            <span className="rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground tabular-nums">12</span>
          </div>
        </div>

        {/* Live miniature unified inbox row */}
        <div className="flex flex-col gap-2 rounded-2xl bg-muted/45 p-4">
          <span className="text-[11px] font-medium text-muted-foreground">{t('onboarding:account.preview.profile.listLabel')}</span>
          <div className="flex items-center gap-3 rounded-xl bg-background/85 px-3.5 py-3 shadow-2xs">
            <span className="size-2 shrink-0 rounded-full bg-blue-500 dark:bg-blue-400" aria-hidden="true" />
            <div className="flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-medium text-muted-foreground">
              {t('onboarding:account.preview.profile.sampleSender').slice(0, 1)}
            </div>
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5">
                <span className="truncate text-sm font-medium">{t('onboarding:account.preview.profile.sampleSender')}</span>
                <span className="inline-flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
                  <AccountBar color={preview.color} fallback className="h-3" />
                  <span className="truncate">{label}</span>
                </span>
                <span className="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums">{t('onboarding:account.preview.profile.sampleTime')}</span>
              </div>
              <p className="mt-0.5 truncate text-xs text-muted-foreground">{t('onboarding:account.preview.profile.sampleSubject')}</p>
            </div>
          </div>
        </div>
      </div>
    )
  }

  if (preview.step === 'connect' && preview.provider) {
    const provider = preview.provider
    const tip = provider.signIn
      ? t('onboarding:account.preview.connect.oauthTip')
      : provider.connectionKind === 'ews'
      ? t('onboarding:account.preview.connect.ewsTip')
      : provider.setup
      ? t('onboarding:account.preview.connect.secretTip')
      : t('onboarding:account.preview.connect.manualTip')

    return (
      <div key={`connect:${provider.id ?? 'manual'}`} className="flex flex-col gap-4 animate-view-in-up motion-reduce:animate-none">
        <div>
          <p className="text-xs font-medium text-muted-foreground">{t('onboarding:account.preview.connect.eyebrow')}</p>
          <div className="mt-2.5 flex items-center gap-3">
            <div className="flex size-11 shrink-0 items-center justify-center rounded-2xl bg-muted/60">
              <ProviderIcon provider={provider} className="size-7" />
            </div>
            <div className="min-w-0">
              <h2 className="truncate text-xl font-semibold tracking-tight">{provider.name}</h2>
              <p className="truncate text-xs text-muted-foreground">{provider.domain}</p>
            </div>
          </div>
        </div>

        <div className="flex flex-col gap-3 rounded-2xl bg-muted/45 p-4">
          <p className="text-sm leading-relaxed text-foreground/90">{tip}</p>
          <div
            data-verified={preview.verified ? 'true' : undefined}
            className={cn(
              'flex items-center gap-2 rounded-xl px-3 py-2 text-xs transition-colors duration-200',
              preview.verified
                ? 'bg-emerald-500/12 font-medium text-emerald-700 dark:bg-emerald-400/15 dark:text-emerald-300'
                : 'bg-background/70 text-muted-foreground',
            )}
          >
            <HugeiconsIcon
              icon={preview.verified ? CheckmarkCircle02Icon : Shield01Icon}
              strokeWidth={2}
              className="size-4 shrink-0"
              aria-hidden="true"
            />
            <span>{preview.verified ? t('onboarding:account.preview.connect.verified') : t('onboarding:account.preview.connect.waiting')}</span>
          </div>
        </div>
      </div>
    )
  }

  return (
    <div key="method" className="flex flex-col gap-4 animate-view-in-up motion-reduce:animate-none">
      <div>
        <p className="inline-flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
          <HugeiconsIcon icon={InboxIcon} className="size-3.5" aria-hidden="true" />
          <span>{t('onboarding:account.preview.method.eyebrow')}</span>
        </p>
        <h2 className="mt-1.5 text-xl font-semibold tracking-tight text-balance">
          {t(selfHosted ? 'onboarding:web.accountTitle' : 'onboarding:account.preview.method.title')}
        </h2>
        <p className="mt-1.5 text-sm leading-relaxed text-muted-foreground">
          {t(selfHosted ? 'onboarding:web.accountDescription' : 'onboarding:account.preview.method.description')}
        </p>
      </div>

      {/* Miniature unified inbox preview */}
      <div className="flex flex-col gap-2 rounded-2xl bg-muted/45 p-3.5">
        <div className="flex items-center gap-2.5 rounded-xl bg-background/85 px-3 py-2.5 shadow-2xs">
          <span className="size-2 shrink-0 rounded-full bg-blue-500 dark:bg-blue-400" aria-hidden="true" />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-xs font-medium">{t('onboarding:account.preview.method.sampleSender1')}</span>
              <AccountBar color="#2563eb" className="h-3" />
              <span className="truncate text-[11px] text-muted-foreground">{t('onboarding:account.preview.method.sampleTag1')}</span>
            </div>
            <p className="mt-0.5 truncate text-xs text-muted-foreground">{t('onboarding:account.preview.method.sampleSubject1')}</p>
          </div>
        </div>
        <div className="flex items-center gap-2.5 rounded-xl bg-background/75 px-3 py-2.5">
          <span className="size-2 shrink-0 rounded-full bg-blue-500 dark:bg-blue-400" aria-hidden="true" />
          <div className="min-w-0 flex-1">
            <p className="truncate text-xs font-medium">{t('onboarding:account.preview.method.sampleSender2')}</p>
            <p className="mt-0.5 truncate text-xs text-muted-foreground">{t('onboarding:account.preview.method.sampleSubject2')}</p>
          </div>
          <span className="inline-flex shrink-0 items-center gap-1 rounded-md bg-primary/10 px-2 py-1 text-[11px] font-medium text-primary">
            <HugeiconsIcon icon={Copy01Icon} className="size-3" aria-hidden="true" />
            <span>{t('onboarding:account.preview.method.sampleCode')}</span>
          </span>
        </div>
      </div>

      <p className="text-xs leading-relaxed text-muted-foreground">{t('onboarding:account.preview.method.authTip')}</p>
    </div>
  )
}
