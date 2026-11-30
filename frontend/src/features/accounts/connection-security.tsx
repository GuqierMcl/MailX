import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { CertificateDetails } from '@/generated/accounts'
import { t } from '@/i18n'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { fullFingerprint } from './connection-trust'


/**
 * Choosing no encryption must be confirmed here; cancelling or dismissing the
 * dialog keeps the previous choice.
 */
export function PlaintextConfirmDialog({ name, open, onConfirm, onCancel }: {
  name: string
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
          <AlertDialogDescription>{t('accounts:plaintextConfirmDescription')}</AlertDialogDescription>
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
    default: return t('accounts:certificateOther')
  }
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
          <AlertDialogTitle>{t('accounts:certificateTitle')}</AlertDialogTitle>
          <AlertDialogDescription render={<div />} className="space-y-2">
            <p>{problemText(details, host)}</p>
            <p>{t('accounts:certificateTrustHint')}</p>
          </AlertDialogDescription>
        </AlertDialogHeader>
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-xs">
          {rows.map(([label, value]) => <div key={label} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="min-w-0 font-mono [overflow-wrap:anywhere]">{value}</dd>
          </div>)}
        </dl>
        {failed && <ErrorNotice message={t('accounts:certificateTrustFailed')} />}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={busy}>{t('accounts:securityCancel')}</AlertDialogCancel>
          <Button variant="destructive" disabled={busy} onClick={onTrust}>
            {busy ? t('accounts:trustingCertificate') : t('accounts:trustCertificate')}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

/** A "view certificate" button and its dialog, for one refused endpoint. */
export function CertificateAction({ host, details, onTrust }: {
  host: string
  details: CertificateDetails
  /** Resolves once trusted; rejects to keep the dialog open with a notice. */
  onTrust(sha256: string): Promise<void> | void
}) {
  useTranslation()
  const [open, setOpen] = useState(false)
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
    <Button variant="link" size="sm" className="h-auto w-fit px-0 text-xs" onClick={() => { setFailed(false); setOpen(true) }}>
      {t('accounts:viewCertificate')}
    </Button>
    <CertificateDialog host={host} details={details} open={open} onOpenChange={setOpen} onTrust={() => void trust()} busy={busy} failed={failed} />
  </>
}
