import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Account, AccountSyncState, DefaultNetworkRoute } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { formatFullTime } from '@/features/mail/format'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { SETTINGS_CARD_CLASS } from '@/features/settings/settings-layout'
import { AccountAvatar } from './account-avatar'
import { AccountBar } from './account-mark'
import type { accountIssues } from './account-status'
import { ProviderAuthHelp } from './provider-auth-help'
import { ProviderBadge } from './provider-badge'
import { isRouteFailure, syncFailureHint, syncFailureHintText } from './sync-guidance'

/** The profile as it is being edited, so the header follows it before it is saved. */
export type ProfilePreview = { displayName: string; color: string | null; useProviderIcon: boolean }

/** Who the account is and whether it is syncing. The repair actions live in the page's footer. */
export function AccountHeader({ client, account, profile, sync, issues, defaultNetworkRoute, checking, onCheckConnection, onOpenRouteSettings }: {
  client: MailxClient
  account: Account
  profile: ProfilePreview
  sync: AccountSyncState | undefined
  issues: ReturnType<typeof accountIssues>
  defaultNetworkRoute?: DefaultNetworkRoute
  checking?: boolean
  onCheckConnection?: () => void
  onOpenRouteSettings?: () => void
}) {
  useTranslation()
  const { needsTrust, stopped, oauth, stoppedForSignIn, signInFirst, retrying } = issues
  const stoppedHere = stopped && !stoppedForSignIn ? stopped : null
  const trouble = signInFirst || needsTrust || stoppedHere
  const hint = retrying ? syncFailureHint(retrying, account, defaultNetworkRoute) : null
  const routeFailure = retrying ? isRouteFailure(retrying.code) : false
  return (
    <header className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 p-4')}>
      <div className="flex items-center gap-3.5">
        {profile.color && <AccountBar color={profile.color} className="h-8 w-[3px]" />}
        <AccountAvatar displayName={profile.displayName} color={profile.color} providerId={account.providerId} useProviderIcon={profile.useProviderIcon} showColorRing={false} className="size-12 text-base" />
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-base font-semibold tracking-tight">{profile.displayName}</h2>
          <p className="truncate text-xs text-muted-foreground select-text">{account.emailAddress}</p>
        </div>
        <ProviderBadge providerId={account.providerId} className="shrink-0" />
      </div>
      {signInFirst && (
        <StatusLine tone="bad">
          <p className="font-medium text-destructive">{t('accounts:signInAgainNeededTitle')}</p>
          <p className="text-muted-foreground">{t('accounts:signInAgainNeededDescription')}</p>
        </StatusLine>
      )}
      {needsTrust && (
        <StatusLine tone="bad">
          <p className="font-medium text-destructive">{t('accounts:credentialsNeedConfirmation')}</p>
          <p className="text-muted-foreground">{oauth ? t('accounts:changedIdentityOAuthHint') : t('accounts:changedIdentityHint')}</p>
        </StatusLine>
      )}
      {!needsTrust && stoppedHere && (
        <StatusLine tone="bad">
          <p className="font-medium text-destructive">{t('accounts:syncStopped')}</p>
          <p className="text-muted-foreground">{errorText(stoppedHere)}  {!oauth && stoppedHere.code !== 'providerPolicy' && t('accounts:retryAfterConnectionChange')}</p>
        </StatusLine>
      )}
      {!trouble && retrying && (
        <StatusLine tone="warn">
          <p className="text-amber-700 dark:text-amber-400">{t('accounts:syncRetrying', { reason: errorText(retrying) })}</p>
          {hint && <p className="text-muted-foreground select-text">{syncFailureHintText(hint)}</p>}
          {onCheckConnection && (
            <div className="mt-1 flex flex-wrap gap-2">
              <Button variant="outline" size="sm" className="h-7" disabled={!client.available || checking} onClick={onCheckConnection}>
                {t(checking ? 'accounts:verifyingConnection' : 'accounts:checkConnection')}
              </Button>
              {routeFailure && onOpenRouteSettings && (
                <Button variant="ghost" size="sm" className="h-7" onClick={onOpenRouteSettings}>
                  {t('accounts:changeNetworkRoute')}
                </Button>
              )}
            </div>
          )}
        </StatusLine>
      )}
      {!trouble && !retrying && sync?.lastSyncedAt && (
        <div className="flex items-center gap-2 border-t border-(--settings-divider) pt-3">
          <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-emerald-500" />
          <p className="text-xs text-muted-foreground">{t('accounts:lastSynced', { time: formatFullTime(sync.lastSyncedAt) })}</p>
        </div>
      )}
      {!needsTrust && stoppedHere && (stoppedHere.code === 'authentication' || stoppedHere.code === 'providerPolicy') &&
        <ProviderAuthHelp client={client} providerId={account.providerId} reason={stoppedHere.code} />}
    </header>
  )
}

function StatusLine({ tone, children }: { tone: 'bad' | 'warn'; children: ReactNode }) {
  return (
    <div className={cn(
      'flex items-start gap-2.5 rounded-lg px-3 py-2.5 text-xs',
      tone === 'bad' ? 'bg-destructive/8' : 'bg-amber-500/10',
    )}>
      <span aria-hidden className={cn('mt-1 size-1.5 shrink-0 rounded-full', tone === 'bad' ? 'bg-destructive' : 'bg-amber-500')} />
      <div className="flex min-w-0 flex-1 flex-col gap-0.5 select-text">{children}</div>
    </div>
  )
}
