import { useEffect, useEffectEvent, useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon, Download04Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { writeClipboardText } from '@/lib/clipboard'
import { fetchTotpStatus, type PreparedTotp } from './auth-api'
import { TotpQrCode } from './totp-qr-code'

export function CopyButton({ value, label }: { value: string; label: string }) {
  const { t } = useTranslation(['settings', 'common'])
  const [copied, setCopied] = useState<boolean | null>(null)
  useEffect(() => {
    if (!copied) return
    const timer = window.setTimeout(() => setCopied(null), 1800)
    return () => window.clearTimeout(timer)
  }, [copied])

  return (
    <>
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="gap-1.5"
        onClick={async () => setCopied(await writeClipboardText(value))}
      >
        <HugeiconsIcon icon={copied ? Tick02Icon : Copy01Icon} className="size-3.5" aria-hidden="true" />
        {copied ? t('settings:webCopiedShort') : label}
      </Button>
      {copied === false && <ErrorNotice message={t('common:copyFailed')} />}
    </>
  )
}

export function TotpEnrollment({ prepared, code, onChange, busy }: {
  prepared: PreparedTotp
  code: string
  onChange: (value: string) => void
  busy: boolean
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  return (
    <>
      <div className="flex flex-col items-center gap-3 rounded-xl bg-muted/40 p-4">
        <TotpQrCode uri={prepared.otpauthUri} label={t('webSetupQrAlt')} />
        <div className="flex w-full flex-col gap-1 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="font-medium text-muted-foreground">{t('webTotpSecretLabel')}</span>
            <CopyButton value={prepared.totpSecret} label={t('webCopySecret')} />
          </div>
          <code className="break-all rounded-md bg-background/80 px-2.5 py-1.5 font-mono text-[11px] select-all">
            {prepared.totpSecret}
          </code>
        </div>
      </div>
      <div className="flex flex-col gap-1.5">
        <label htmlFor={id} className="text-xs font-medium">{t('webSetupVerifyCodeLabel')}</label>
        <Input
          id={id}
          required
          inputMode="numeric"
          autoComplete="one-time-code"
          placeholder={t('webSetupVerifyCodePlaceholder')}
          value={code}
          onChange={(event) => onChange(event.target.value)}
          disabled={busy}
        />
      </div>
    </>
  )
}

export function RecoveryCodes({
  codes, version, invalidation, onInvalidated, brandName, email, continueLabel, onSaved,
}: {
  codes: readonly string[]
  version?: string | null
  invalidation?: number
  onInvalidated: () => void
  brandName: string
  email: string
  continueLabel: string
  onSaved: () => void
}) {
  const { t } = useTranslation(['settings', 'common'])
  const [saved, setSaved] = useState(false)
  const [downloadFailed, setDownloadFailed] = useState(false)
  const [attempt, setAttempt] = useState(0)
  const [verified, setVerified] = useState<{ version: string; invalidation?: number } | null>(null)
  const [checkFailed, setCheckFailed] = useState(false)
  const discard = useEffectEvent(onInvalidated)

  useEffect(() => {
    if (version === undefined) return
    if (version === null) {
      discard()
      return
    }
    let pending: AbortController | undefined
    const check = () => {
      pending?.abort()
      pending = new AbortController()
      const { signal } = pending
      void fetchTotpStatus(signal).then((status) => {
        if (signal.aborted) return
        if (!status.totpEnabled || status.recoveryCodesVersion !== version) {
          discard()
          return
        }
        setVerified({ version, invalidation })
        setCheckFailed(false)
      }).catch(() => {
        if (!signal.aborted) setCheckFailed(true)
      })
    }
    function recheck() {
      setVerified(null)
      check()
    }
    function whenVisible() {
      if (document.visibilityState === 'visible') recheck()
    }
    // A concurrent regeneration may already have superseded the response we just received.
    check()
    window.addEventListener('focus', recheck)
    document.addEventListener('visibilitychange', whenVisible)
    return () => {
      pending?.abort()
      window.removeEventListener('focus', recheck)
      document.removeEventListener('visibilitychange', whenVisible)
    }
  }, [version, invalidation, attempt])

  if (checkFailed) {
    return (
      <ErrorNotice
        message={t('webRequestFailed')}
        actionLabel={t('retry')}
        onAction={() => {
          setCheckFailed(false)
          setVerified(null)
          setAttempt((count) => count + 1)
        }}
      />
    )
  }
  if (version !== undefined && (verified?.version !== version || verified.invalidation !== invalidation)) {
    return <div role="status">{t('common:loading')}</div>
  }

  function download() {
    const lines = [
      brandName + ' — ' + t('webRecoveryCodesLabel'),
      email,
      new Date().toISOString(),
      '',
      t('webSetupCompleteHint'),
      '',
      ...codes,
      '',
    ]
    try {
      const blob = new Blob([lines.join('\n')], { type: 'text/plain;charset=utf-8' })
      const url = URL.createObjectURL(blob)
      const link = document.createElement('a')
      link.href = url
      link.download = 'mailx-totp-recovery-codes.txt'
      document.body.appendChild(link)
      try {
        link.click()
        setDownloadFailed(false)
      } finally {
        link.remove()
        window.setTimeout(URL.revokeObjectURL.bind(URL, url), 1000)
      }
    } catch {
      setDownloadFailed(true)
    }
  }

  return (
    <div className="flex min-w-0 flex-col gap-4 text-xs">
      <div className="flex flex-col gap-1.5">
        <span className="font-medium">{t('webRecoveryCodesLabel')}</span>
        <div className="grid grid-cols-2 gap-1.5 rounded-lg bg-muted p-3 font-mono select-all">
          {codes.map((code) => <span className="wrap-anywhere" key={code}>{code}</span>)}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" variant="outline" size="sm" className="gap-1.5" onClick={download}>
          <HugeiconsIcon icon={Download04Icon} className="size-3.5" aria-hidden="true" />
          {t('webDownloadRecoveryCodes')}
        </Button>
        <CopyButton value={codes.join('\n')} label={t('webCopyRecoveryCodes')} />
      </div>
      {downloadFailed && <ErrorNotice message={t('webCodesDownloadFailed')} />}
      <label className="flex cursor-pointer items-center gap-2 text-muted-foreground select-none">
        <Checkbox checked={saved} onCheckedChange={setSaved} />
        {t('webSetupSavedCodesConfirm')}
      </label>
      <Button type="button" disabled={!saved} onClick={onSaved}>{continueLabel}</Button>
    </div>
  )
}
