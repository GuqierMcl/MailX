import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { CertificateDetails } from '@/generated/accounts'
import { t } from '@/i18n'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { ErrorNotice } from '@/components/error-notice'
import { cn } from '@/lib/utils'
import { fullFingerprint } from './connection-trust'


/**
 * Choosing no encryption must be confirmed here; cancelling or dismissing the
 * dialog keeps the previous choice.
 */
export function PlaintextConfirmDialog({ name, endpoint, open, onConfirm, onCancel }: {
  name: string
  endpoint?: string
  open: boolean
  onConfirm(): void
  onCancel(): void
}) {
  useTranslation()
  return (
    <AlertDialog open={open} onOpenChange={(next) => { if (!next) onCancel() }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('accounts:plaintextConfirmTitle', { name })}</AlertDialogTitle>
          <AlertDialogDescription>{endpoint && <><bdi>{endpoint}</bdi><br /></>}{t('accounts:plaintextConfirmDescription')}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t('accounts:securityCancel')}</AlertDialogCancel>
          <AlertDialogAction variant="destructive" onClick={onConfirm}>{t('accounts:plaintextConfirm')}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

function problemText(details: CertificateDetails, host: string): string {
  switch (details.problem) {
    case 'nameMismatch': return t('accounts:certificateNameMismatch', { host })
    case 'expired': return t('accounts:certificateExpired')
    case 'notYetValid': return t('accounts:certificateNotYetValid')
    case 'untrustedIssuer': return t('accounts:certificateUntrustedIssuer')
    case 'revoked': return t('accounts:certificateRevoked')
    case 'badSignature': return t('accounts:certificateBadSignature')
    case 'wrongPurpose': return t('accounts:certificateWrongPurpose')
    default: return t('accounts:certificateOther')
  }
}

/** Problems that usually mean something is wrong beyond a misconfigured server. */
function serious(details: CertificateDetails): boolean {
  return details.problem === 'revoked' || details.problem === 'badSignature' || details.problem === 'wrongPurpose'
}

function day(value: string): string {
  const date = new Date(value)
  return value && !Number.isNaN(date.getTime()) ? date.toLocaleDateString() : '—'
}

/**
 * The certificate a server presented and why the system refused it. Every
 * value comes from the server and is shown as plain text. Trusting saves the
 * fingerprint for this one endpoint; any other certificate is refused again.
 */
export function CertificateDialog({ host, details, open, onOpenChange, onTrust, busy = false, failed = false }: {
  host: string
  details: CertificateDetails
  open: boolean
  onOpenChange(open: boolean): void
  onTrust(): void
  busy?: boolean
  failed?: boolean
}) {
  useTranslation()
  // A serious problem must be acknowledged before the certificate can be trusted.
  const [acknowledged, setAcknowledged] = useState(false)
  const severe = serious(details)
  const rows: [string, string][] = [
    [t('accounts:certificateSubject'), details.subject || '—'],
    [t('accounts:certificateIssuer'), details.selfSigned ? t('accounts:certificateSelfSigned') : details.issuer || '—'],
    [t('accounts:certificateNames'), details.names.join(', ') || '—'],
    [t('accounts:certificateValidity'), `${day(details.notBefore)} – ${day(details.notAfter)}`],
    [t('accounts:certificateFingerprint'), fullFingerprint(details.sha256)],
  ]
  return (
    <AlertDialog open={open} onOpenChange={(next) => { if (!busy) onOpenChange(next) }}>
      <AlertDialogContent className="data-[size=default]:sm:max-w-lg">
        <AlertDialogHeader>
          <AlertDialogTitle>{t(severe ? 'accounts:certificateSeriousTitle' : 'accounts:certificateTitle')}</AlertDialogTitle>
          <AlertDialogDescription render={<div />} className="space-y-2">
            <p className={severe ? 'font-medium text-destructive' : undefined}>{problemText(details, host)}</p>
            {!severe && details.problem === 'nameMismatch' && details.names.length > 0 && !details.selfSigned && (
              <p>{t('accounts:certificateNameMismatchHostedHint')}</p>
            )}
            {!severe && (details.problem === 'expired' || details.problem === 'notYetValid') && (
              <p>{t('accounts:certificateTemporalRetryHint')}</p>
            )}
            <p>{t(severe ? 'accounts:certificateSeriousHint' : 'accounts:certificateTrustHint')}</p>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
          {rows.map(([label, value]) => <div key={label} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="min-w-0 font-mono [overflow-wrap:anywhere] select-text">{value}</dd>
          </div>)}
        </dl>
        {severe && <label className="flex items-start gap-2 text-sm font-medium text-destructive">
          <Checkbox className="mt-0.5" checked={acknowledged} disabled={busy} onCheckedChange={(value) => setAcknowledged(value === true)} />
          {t('accounts:certificateSeriousAcknowledge')}
        </label>}
        {failed && <ErrorNotice message={t('accounts:certificateTrustFailed')} />}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t('accounts:securityCancel')}</AlertDialogCancel>
          <Button variant="destructive" disabled={busy || (severe && !acknowledged)} onClick={onTrust}>
            {busy ? t('accounts:trustingCertificate') : t('accounts:trustCertificate')}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

/** A "view certificate" button and its dialog, for one refused endpoint. */
export function CertificateAction({ host, details, onTrust, className }: {
  host: string
  details: CertificateDetails
  /** Resolves once trusted; rejects to keep the dialog open with a notice. */
  onTrust(sha256: string): Promise<void> | void
  className?: string
}) {
  useTranslation()
  const [open, setOpen] = useState(false)
  // Each opening starts unacknowledged.
  const [opened, setOpened] = useState(0)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState(false)
  async function trust() {
    setBusy(true)
    setFailed(false)
    try {
      await onTrust(details.sha256)
      setOpen(false)
    } catch {
      setFailed(true)
    } finally {
      setBusy(false)
    }
  }
  return <>
    <Button variant="outline" size="sm" className={cn('mt-1 h-7 w-fit text-xs', className)} onClick={() => { setFailed(false); setOpened((count) => count + 1); setOpen(true) }}>
      {t('accounts:viewCertificate')}
    </Button>
    <CertificateDialog key={opened} host={host} details={details} open={open} onOpenChange={setOpen} onTrust={() => void trust()} busy={busy} failed={failed} />
  </>
}
