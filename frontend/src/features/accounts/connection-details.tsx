import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import type { Account, DefaultNetworkRoute } from '@/generated/accounts'
import type { MailProtocol } from './connection-trust'
import { t } from '@/i18n'
import { formatAccountRouteSummary } from '@/features/settings/route-summary'
import { SettingsDisclosure } from '@/features/settings/settings-layout'
import { canSend, isGraphAccount, needsTrust } from './account-status'
import { graphHostOfAccount, isMicrosoftChina21VianetAccount } from './microsoft-cloud'
import { ProtocolOutcome } from './connection-verification'
import type { VerificationState } from './use-connection-verification'

/** The folded server, credential and route summary; verification outcomes appear under their server. */
export function ConnectionDetails({ account, defaultNetworkRoute, verification, open, onOpenChange, onTrustCertificate }: {
  account: Account
  defaultNetworkRoute?: DefaultNetworkRoute
  verification: VerificationState
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Trusts a refused server certificate on the saved account. */
  onTrustCertificate?: (protocol: MailProtocol, sha256: string) => Promise<void>
}) {
  useTranslation()
  return (
    <SettingsDisclosure title={t('accounts:connectionDetails')} open={open} onOpenChange={onOpenChange}>
      <div className="flex flex-col gap-2.5">
        {'ews' in account ? <DetailRow label={t('accounts:ewsConnection')}
          value={`${account.ews.url}${account.ews.trustedCertificate ? ` (${t('accounts:trustedCertificateDetail')})` : ''} · ${account.ews.username}`}>
          {account.ews.url.startsWith('http:') && <p className="text-xs text-destructive">{t('accounts:plaintextWarning')}</p>}
          <ProtocolOutcome state={verification} protocol="ews" host={hostOf(account.ews.url)}
            onTrustCertificate={onTrustCertificate && ((sha256) => onTrustCertificate('ews', sha256))} />
        </DetailRow> : 'pop3' in account ? <>
        <DetailRow label={t('accounts:incomingServer')} value={server('POP3', account.pop3)}>
          {account.pop3.tls === 'none' && <p className="text-xs text-destructive">{t('accounts:plaintextWarning')}</p>}
          <ProtocolOutcome state={verification} protocol="imap" host={account.pop3.host}
            onTrustCertificate={onTrustCertificate && ((sha256) => onTrustCertificate('pop3', sha256))} />
        </DetailRow>
        {account.smtp ? <DetailRow label={t('accounts:outgoingServer')} value={server('SMTP', account.smtp)}>
          {account.smtp.tls === 'none' && <p className="text-xs text-destructive">{t('accounts:plaintextWarning')}</p>}
          <ProtocolOutcome state={verification} protocol="smtp" host={account.smtp.host}
            onTrustCertificate={onTrustCertificate && ((sha256) => onTrustCertificate('smtp', sha256))} />
        </DetailRow> : <DetailRow label={t('accounts:outgoingServer')} value={t('accounts:pop3ReceiveOnly')} />}
        </> : 'imap' in account ? <>
        <DetailRow label={t('accounts:incomingServer')} value={server('IMAP', account.imap)}>
          {account.imap.tls === 'none' && <p className="text-xs text-destructive">{t('accounts:plaintextWarning')}</p>}
          <ProtocolOutcome state={verification} protocol="imap" host={account.imap.host}
            onTrustCertificate={onTrustCertificate && ((sha256) => onTrustCertificate('imap', sha256))} />
        </DetailRow>
        {canSend(account) ? (
          <DetailRow label={t('accounts:outgoingServer')} value={server('SMTP', account.smtp)}>
            {account.smtp.tls === 'none' && <p className="text-xs text-destructive">{t('accounts:plaintextWarning')}</p>}
            <ProtocolOutcome state={verification} protocol="smtp" host={account.smtp.host}
              onTrustCertificate={onTrustCertificate && ((sha256) => onTrustCertificate('smtp', sha256))} />
          </DetailRow>
        ) : (
          <DetailRow label={t('accounts:outgoingServer')} value={t('accounts:msTokenNoSendNoticeShort')} />
        )}
        </> : isGraphAccount(account) ? (() => {
          const graphHost = graphHostOfAccount(account)
          return (
            <DetailRow label={t('accounts:graphConnection')} value={`HTTPS · ${graphHost} · ${account.emailAddress}`}>
              <ProtocolOutcome state={verification} protocol="graph" host={graphHost} />
            </DetailRow>
          )
        })() : (
          <DetailRow label={t('accounts:localContainer')} value={t('accounts:localContainerDetail')} />
        )}
        {'imap' in account || 'ews' in account || 'pop3' in account || isGraphAccount(account) ? <>
          {isMicrosoftChina21VianetAccount(account) && (
            <DetailRow label={t('accounts:msCloudLabel')} value={t('accounts:msCloudChina21Vianet')} />
          )}
          <DetailRow label={t('accounts:credentials')} value={credentials(account, needsTrust(account))} />
          {account.authentication.kind === 'oauth2' && account.authentication.configuration.customClientId && (
            <DetailRow label={t('accounts:oauthClientIdLabel')} value={account.authentication.configuration.customClientId} />
          )}
          {account.authentication.kind === 'oauth2'
            && (account.authentication.configuration.canWrite === false || account.authentication.configuration.canSend === false) && (
            <DetailRow
              label={t('accounts:msTokenPermissionsLabel')}
              value={t(
                account.authentication.configuration.canWrite === false && account.authentication.configuration.canSend !== false
                  ? 'accounts:msTokenReadSendNoticeShort'
                  : account.authentication.configuration.canWrite === false
                    ? 'accounts:msTokenReadOnlyNoticeShort'
                    : 'accounts:msTokenNoSendNoticeShort',
              )}
            />
          )}
          <DetailRow label={t('accounts:networkRoute')} value={formatAccountRouteSummary(account.route, defaultNetworkRoute)} />
        </> : null}
      </div>
    </SettingsDisclosure>
  )
}

/** One compact line: muted label, value on the right (wrapping, never cut: these are the details); `children` sit under the label. */
function DetailRow({ label, value, children }: { label: string; value: string; children?: ReactNode }) {
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex items-baseline justify-between gap-4 text-xs">
        <span className="shrink-0 text-muted-foreground">{label}</span>
        <span className="min-w-0 text-right [overflow-wrap:anywhere] select-text">{value}</span>
      </div>
      {children}
    </div>
  )
}

function hostOf(url: string): string {
  try { return new URL(url).hostname } catch { return '' }
}

function server(protocol: string, connection: import('@/generated/accounts').ConnectionConfig) {
  const security = connection.tls === 'implicit' ? 'TLS' : connection.tls === 'startTls' ? 'STARTTLS' : t('accounts:securityNone')
  const trusted = connection.tls !== 'none' && connection.trustedCertificate ? ` (${t('accounts:trustedCertificateDetail')})` : ''
  return `${protocol} · ${connection.host}:${connection.port} · ${security}${trusted} · ${connection.username}`
}

function credentials(account: Account, trustNeeded: boolean) {
  if (account.authentication.kind === 'local') return t('accounts:localContainerDetail')
  if (account.authentication.kind === 'oauth2') {
    const isImportedToken = account.authentication.configuration.reauthorization === 'importedToken'
    const label = t(isImportedToken ? 'accounts:msTokenSignedInLabel' : 'accounts:signedInThroughBrowser')
    const state = t(
      account.authentication.state === 'connected'
        ? 'accounts:oauthConnected'
        : isImportedToken
          ? 'accounts:msTokenUpdateAction'
          : 'accounts:oauthNeedsReauthorization',
    )
    return `${label} · ${state}`
  }
  if (account.authentication.kind === 'ewsNtlm') return `${t('accounts:ewsPasswordLabel')} · ${trustNeeded ? t('accounts:needsConfirmation') : account.authentication.credential.passwordConfigured ? t('accounts:storedInCredentialStore') : t('accounts:missingPassword')}`
  if (account.authentication.kind === 'pop3') {
    const smtp = account.authentication.smtp
    const configured = account.authentication.pop3.credentialConfigured && (smtp?.credentialConfigured ?? true)
    return `${t(smtp ? 'accounts:separatePasswords' : 'accounts:pop3ReceiveOnly')} · ${trustNeeded ? t('accounts:needsConfirmation') : configured ? t('accounts:storedInCredentialStore') : t('accounts:missingPassword')}`
  }
  const mode = account.authentication.mode === 'shared' ? t('accounts:sharedPassword') : t('accounts:separatePasswords')
  const configured = account.authentication.imap.passwordConfigured && account.authentication.smtp.passwordConfigured
  return `${mode} · ${trustNeeded ? t('accounts:needsConfirmation') : configured ? t('accounts:storedInCredentialStore') : t('accounts:missingPassword')}`
}
