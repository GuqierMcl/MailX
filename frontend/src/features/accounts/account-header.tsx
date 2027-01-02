import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Account, AccountSyncState, CertificateDetails, DefaultNetworkRoute } from '@/generated/accounts'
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
import { CertificateAction } from './connection-security'
import { ProviderAuthHelp } from './provider-auth-help'
import { ProviderBadge } from './provider-badge'
import { isRouteFailure, isVerifiableFailure, syncFailureHint, syncFailureHintText } from './sync-guidance'

/** The profile as it is being edited, so the header follows it before it is saved. */
export type ProfilePreview = { displayName: string; color: string | null; useProviderIcon: boolean }

/** Who the account is and whether it is syncing. The repair actions live in the page's footer. */
export function AccountHeader({ client, account, profile, sync, issues, defaultNetworkRoute, disabled = false, checking, refusedCertificate, onCheckConnection, onOpenRouteSettings }: {
  client: MailxClient
  account: Account
  profile: ProfilePreview
  sync: AccountSyncState | undefined
  issues: ReturnType<typeof accountIssues>
  defaultNetworkRoute?: DefaultNetworkRoute
  disabled?: boolean
  checking?: boolean
  refusedCertificate?: { host: string; details: CertificateDetails; onTrust: (sha256: string) => Promise<void> } | null
  onCheckConnection?: () => void
  onOpenRouteSettings?: () => void
}) {
  useTranslation()
  const { needsTrust, stopped, oauth, stoppedForSignIn, signInFirst, retrying } = issues
  const stoppedHere = stopped && !stoppedForSignIn ? stopped : null
  const trouble = signInFirst || needsTrust || stoppedHere
  const stoppedHint = stoppedHere ? syncFailureHint(stoppedHere, account, defaultNetworkRoute) : null
  const retryingHint = retrying ? syncFailureHint(retrying, account, defaultNetworkRoute) : null
  const renderDiagnosticActions = (code: NonNullable<AccountSyncState['failure']>['code']) => {
    const canCheck = isVerifiableFailure(code) && Boolean(onCheckConnection)
    const canRoute = isRouteFailure(code) && Boolean(onOpenRouteSettings)
    const canViewCertificate = code === 'certificate' && Boolean(refusedCertificate)
    if (!canCheck && !canRoute && !canViewCertificate) return null
    return (
      <div className="mt-1 flex flex-wrap items-center gap-2">
        {canCheck && onCheckConnection && (
          <Button variant="outline" size="sm" className="h-7" disabled={disabled || !client.available || checking} onClick={onCheckConnection}>
            {t(checking ? 'accounts:verifyingConnection' : 'accounts:checkConnection')}
          </Button>
        )}
        {canViewCertificate && refusedCertificate && (
          <CertificateAction host={refusedCertificate.host} details={refusedCertificate.details} onTrust={refusedCertificate.onTrust} className="mt-0" />
        )}
        {canRoute && onOpenRouteSettings && (
          <Button variant="ghost" size="sm" className="h-7" disabled={disabled} onClick={onOpenRouteSettings}>
            {t('accounts:changeNetworkRoute')}
          </Button>
        )}
      </div>
    )
  }
  return (
    <header className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 p-4')}>
      <div className="flex items-center gap-3.5">
        {profile.color && <AccountBar color={profile.color} className="h-8 w-[3px]" />}
        <AccountAvatar accountId={account.id} displayName={profile.displayName} color={profile.color} providerId={account.providerId} useProviderIcon={profile.useProviderIcon} icon={account.icon} showColorRing={false} className="size-12 text-base" />
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-base font-semibold tracking-tight">{profile.displayName}</h2>
          <p className="truncate text-xs text-muted-foreground select-text">{account.emailAddress}</p>
        </div>
        <ProviderBadge providerId={account.providerId} className="shrink-0" />
      </div>
      {signInFirst && (
        <StatusLine tone="bad">
          <p className="font-medium text-destructive">
            {t(
              account.authentication.kind === 'oauth2' && account.authentication.configuration.reauthorization === 'importedToken'
                ? 'accounts:msTokenUpdateNeededTitle'
                : 'accounts:signInAgainNeededTitle',
            )}
          </p>
          <p className="text-muted-foreground">
            {t(
              account.authentication.kind === 'oauth2' && account.authentication.configuration.reauthorization === 'importedToken'
                ? 'accounts:msTokenUpdateNeededDescription'
                : 'accounts:signInAgainNeededDescription',
            )}
          </p>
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
          <p className="text-muted-foreground">{errorText(stoppedHere)}  {!oauth && stoppedHere.code !== 'providerPolicy' && stoppedHere.code !== 'certificate' && t(stoppedHere.code === 'authentication' ? 'accounts:retryAfterAuthOrRefresh' : 'accounts:retryAfterConnectionChange')}</p>
          {stoppedHint && <p className="mt-0.5 text-muted-foreground">{syncFailureHintText(stoppedHint)}</p>}
          {renderDiagnosticActions(stoppedHere.code)}
        </StatusLine>
      )}
      {!trouble && retrying && (
        <StatusLine tone="warn">
          <p className="text-amber-700 dark:text-amber-400">{t('accounts:syncRetrying', { reason: errorText(retrying) })}</p>
          {retryingHint && <p className="mt-0.5 text-muted-foreground">{syncFailureHintText(retryingHint)}</p>}
          {renderDiagnosticActions(retrying.code)}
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
