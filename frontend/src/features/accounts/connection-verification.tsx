import { useTranslation } from 'react-i18next'
import type { AccountConnectionVerification } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import type { MailxClient } from '@/lib/mailx-client'
import { ProviderAuthHelp } from './provider-auth-help'
import { CertificateAction } from './connection-security'
import type { MailProtocol } from './connection-trust'
import { GLOBAL_GRAPH_HOST } from './microsoft-cloud'
import { failureText, verificationReport, type ConnectionVerificationHandle, type VerificationState } from './use-connection-verification'

type Protocol = 'imap' | 'smtp' | 'ews' | 'graph'
type ProtocolResult = AccountConnectionVerification['imap']

/** The check and cancel buttons; `onStart` runs before a new check begins. */
export function ConnectionVerificationActions({ verification, client, onStart, isEws = false }: {
  verification: ConnectionVerificationHandle
  client: MailxClient
  onStart?: () => void
  isEws?: boolean
}) {
  useTranslation()
  return (
    <>
      {verification.checking && <Button variant="ghost" size="sm" onClick={verification.cancel}>{t('accounts:cancelVerification')}</Button>}
      <Button variant="outline" size="sm" disabled={!client.available || verification.checking} onClick={() => {
        onStart?.()
        void verification.verify()
      }}>
        {t(isEws ? (verification.checking ? 'accounts:ewsVerifyingConnection' : 'accounts:ewsVerifyConnection') : (verification.checking ? 'accounts:verifyingConnection' : 'accounts:verifyConnection'))}
      </Button>
    </>
  )
}

/** A short result to append to the connection method: passed, or which side did not. */
export function VerificationSummary({ state, receiveOnly = false }: { state: VerificationState; receiveOnly?: boolean }) {
  useTranslation()
  const report = verificationReport(state)
  if (!report) return null
  const single = report.ews ?? report.graph ?? (receiveOnly ? report.imap : null)
  if (single) return <span className={single.status === 'verified' ? 'text-xs text-muted-foreground' : 'text-xs text-destructive'}>· {t(single.status === 'verified' ? 'accounts:verificationPassed' : 'accounts:verificationNotPassed')}</span>
  const incoming = report.imap.status === 'verified'
  const outgoing = report.smtp.status === 'verified'
  if (incoming && outgoing) return <span className="text-xs text-muted-foreground">· {t('accounts:verificationBothPassed')}</span>
  const key = incoming ? 'accounts:verificationOutgoingFailed' : outgoing ? 'accounts:verificationIncomingFailed' : 'accounts:verificationBothFailed'
  return <span className="text-xs text-destructive">· {t(key)}</span>
}

/** A request that gave no report at all: cancelled, or failed as a whole. Empty when there is nothing to say. */
export function VerificationNotice({ state }: { state: VerificationState }) {
  useTranslation()
  return (
    <div role="status" aria-live="polite" className="text-xs empty:hidden">
      {state.kind === 'cancelled' && <p className="text-muted-foreground">{t('accounts:verificationCancelled')}</p>}
      {state.kind === 'failed' && <p className="text-destructive select-text">{state.failure.code === 'conflict' ? t('accounts:verificationStale') : errorText(state.failure)}</p>}
    </div>
  )
}

/** One protocol's outcome under its server row: a quiet pass, or the reason it failed. */
export function ProtocolOutcome({ state, protocol, host, onTrustCertificate }: {
  state: VerificationState
  protocol: Protocol
  host?: string
  onTrustCertificate?: (sha256: string) => Promise<void>
}) {
  useTranslation()
  const report = verificationReport(state)
  if (!report) return null
  const result = report[protocol]
  if (!result) return null
  return result.status === 'verified'
    ? <p className="text-xs text-muted-foreground">{t('accounts:verificationPassed')}</p>
    : <>
        <p className="text-xs text-destructive select-text">{failureText(result.code)}</p>
        {result.certificate && onTrustCertificate && <CertificateAction host={host ?? ''} details={result.certificate} onTrust={onTrustCertificate} />}
      </>
}

/** Reviewed provider guidance for a rejected login or a provider refusal; nothing otherwise. */
export function VerificationHelp({ report, client, providerId }: {
  report: Pick<AccountConnectionVerification, 'imap' | 'smtp' | 'ews' | 'graph'> | null
  client: MailxClient
  providerId: string | null
}) {
  if (!report) return null
  if (report.ews || report.graph) return null
  const authenticationFailed = report.imap.code === 'authentication' || report.smtp.code === 'authentication'
  const policyFailed = report.imap.code === 'providerPolicy' || report.smtp.code === 'providerPolicy'
  if (!authenticationFailed && !policyFailed) return null
  return <ProviderAuthHelp client={client} providerId={providerId} reason={policyFailed ? 'providerPolicy' : 'authentication'} />
}

/** Saved and unsaved connections share the same protocol results and reviewed help. */
export function ConnectionVerificationReport({ report, client, providerId, hosts, onTrustCertificate }: {
  report: Pick<AccountConnectionVerification, 'imap' | 'smtp' | 'ews' | 'graph'>
  client: MailxClient
  providerId: string | null
  /** The servers checked, to explain a certificate issued for another name. */
  hosts?: Partial<Record<MailProtocol | 'graph', string>>
  /** Offers to trust a refused certificate; omitted where that is not possible. */
  onTrustCertificate?: (protocol: MailProtocol, sha256: string) => void
}) {
  useTranslation()
  const single = report.ews ?? report.graph
  const passed = single ? single.status === 'verified' : report.imap.status === 'verified' && report.smtp.status === 'verified'
  return <div className="flex w-full flex-col gap-3">
    {passed && <p className="text-xs text-muted-foreground">{t(single ? 'accounts:ewsVerificationSucceeded' : 'accounts:verificationSucceeded')}</p>}
    <div className="flex flex-col gap-2">
      {report.ews ? <ReportRow result={report.ews} label={t('accounts:ewsConnection')}
        host={hosts?.ews} onTrust={onTrustCertificate && ((sha256) => onTrustCertificate('ews', sha256))} /> : report.graph ? <ReportRow result={report.graph} label={t('accounts:graphConnection')} host={hosts?.graph ?? GLOBAL_GRAPH_HOST} /> : (['imap', 'smtp'] as const).map((protocol) => <ReportRow key={protocol} result={report[protocol]}
        label={t(protocol === 'imap' ? 'accounts:verificationIncoming' : 'accounts:verificationOutgoing')}
        host={hosts?.[protocol]} onTrust={onTrustCertificate && ((sha256) => onTrustCertificate(protocol, sha256))} />)}
    </div>
    <VerificationHelp report={report} client={client} providerId={providerId} />
  </div>
}

export function ReportRow({ label, result, host, onTrust }: { label: string; result: ProtocolResult; host?: string; onTrust?: (sha256: string) => Promise<void> | void }) {
  const ok = result.status === 'verified'
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex items-baseline justify-between gap-4 text-sm">
        <span>{label}</span>
        <span className={ok ? 'text-xs text-muted-foreground' : 'text-xs text-destructive'}>{t(ok ? 'accounts:verificationPassed' : 'accounts:verificationNotPassed')}</span>
      </div>
      {!ok && <p className="text-xs text-destructive select-text">{failureText(result.code)}</p>}
      {!ok && result.certificate && onTrust && <CertificateAction host={host ?? ''} details={result.certificate} onTrust={onTrust} />}
    </div>
  )
}
