import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import type { IdentitySmtpSummary, IdentitySmtpTarget, ProtocolVerification } from '@/generated/accounts'
import type { ClientFailure, MailxClient } from '@/lib/mailx-client'
import { changeEndpoint } from './account-draft'
import { aliasSmtpDraft, type AliasSmtpDraft } from './alias-smtp-draft'
import { ConnectionFields, PasswordField } from './connection-form'
import { ReportRow } from './connection-verification'
import { shortFingerprint } from './connection-trust'
import { useSaveIdentitySmtp } from './identity-queries'

export function AliasSmtpFields({ saved, draft, onChange, address, error }: {
  saved?: IdentitySmtpSummary | null; draft: AliasSmtpDraft; onChange: (value: AliasSmtpDraft) => void
  address: string; error: ClientFailure | null
}) {
  useTranslation('accounts')
  const [confirmRemove, setConfirmRemove] = useState(false)
  const change = (patch: Partial<AliasSmtpDraft>) => onChange({ ...draft, ...patch, changed: true })
  const selectDefault = () => { onChange({ ...aliasSmtpDraft(saved), custom: false, changed: true }); setConfirmRemove(false) }
  return <fieldset className="flex min-w-0 flex-col gap-3">
    <legend className="mb-2 text-sm font-medium">{t('accounts:outgoingServer')}</legend>
    {draft.custom ? <>
      <ConnectionFields protocol="smtp" value={draft.endpoint} emailAddress={address} error={error} fixedEndpoint={false} fieldsOnly
        onChange={(key, value) => change({ endpoint: changeEndpoint(draft.endpoint, key, value) })} />
      <PasswordField label={t('accounts:outgoingPassword')} id="smtpPassword" error={error} value={draft.password}
        canKeep={!!saved?.passwordConfigured} onChange={(password) => change({ password })} />
      <Button type="button" variant="outline" size="sm" className="self-start" onClick={() => saved ? setConfirmRemove(true) : selectDefault()}>
        {saved ? t('accounts:aliasSmtpRemove') : t('accounts:aliasSmtpDefault')}
      </Button>
    </> : <div className="flex items-center justify-between gap-2">
      <span className="text-sm text-muted-foreground">{t('accounts:aliasSmtpDefault')}</span>
      <Button type="button" variant="outline" size="sm" onClick={() => change({ custom: true })}>{t('accounts:aliasSmtpCustom')}</Button>
    </div>}
    <AlertDialog open={confirmRemove} onOpenChange={setConfirmRemove}><AlertDialogContent>
      <AlertDialogHeader><AlertDialogTitle>{t('accounts:aliasSmtpRemove')}</AlertDialogTitle>
        <AlertDialogDescription>{t('accounts:aliasSmtpRemoveHint')}</AlertDialogDescription></AlertDialogHeader>
      <AlertDialogFooter><AlertDialogCancel>{t('accounts:senderCancel')}</AlertDialogCancel>
        <AlertDialogAction variant="destructive" onClick={selectDefault}>{t('accounts:aliasSmtpRemove')}</AlertDialogAction></AlertDialogFooter>
    </AlertDialogContent></AlertDialog>
  </fieldset>
}

/** Mounted for one saved endpoint. Editing or changing it discards any in-flight report. */
export function AliasSmtpSummary({ client, target, smtp }: { client: MailxClient; target: IdentitySmtpTarget; smtp: IdentitySmtpSummary }) {
  useTranslation('accounts')
  const save = useSaveIdentitySmtp(client)
  const pending = useRef<AbortController | null>(null)
  const [checking, setChecking] = useState(false)
  const [result, setResult] = useState<ProtocolVerification | null>(null)
  const [failure, setFailure] = useState<string | null>(null)
  useEffect(() => () => { pending.current?.abort() }, [])
  const verify = async () => {
    if (pending.current) return
    const controller = new AbortController()
    pending.current = controller
    setChecking(true)
    setResult(null)
    setFailure(null)
    try {
      const report = await client.verifyIdentitySmtp(target, controller.signal)
      if (!controller.signal.aborted) setResult(report)
    } catch (cause) {
      if (!controller.signal.aborted) setFailure(errorText(cause))
    } finally {
      if (pending.current === controller) { pending.current = null; setChecking(false) }
    }
  }
  const cancel = () => { pending.current?.abort(); pending.current = null; setChecking(false) }
  return <div className="flex min-w-0 flex-col gap-1">
    <div className="flex flex-wrap items-baseline gap-x-2 text-xs text-muted-foreground">
      <span className="break-all select-text">{smtp.host}:{smtp.port} · {t(smtp.passwordConfigured ? 'accounts:aliasSmtpConfigured' : 'accounts:missingPassword')}</span>
      {smtp.trust === 'needsConfirmation' && <span className="text-destructive">{t('accounts:needsConfirmation')}</span>}
      {smtp.tls === 'none' && <span className="text-destructive">{t('accounts:plaintextWarning')}</span>}
      {smtp.trustedCertificate && <span className="select-text">{t('accounts:trustedCertificateNote', { fingerprint: shortFingerprint(smtp.trustedCertificate) })}</span>}
      <Button type="button" variant="link" size="xs" className="px-0" disabled={!client.available}
        onClick={checking ? cancel : () => void verify()}>{t(checking ? 'accounts:cancelVerification' : 'accounts:aliasSmtpVerify')}</Button>
    </div>
    <div aria-live="polite" className="empty:hidden">
      {checking && <span className="text-xs text-muted-foreground">{t('accounts:verifyingConnection')}</span>}
      {result && <ReportRow label={t('accounts:outgoingServer')} result={result} host={smtp.host} onTrust={async (trustedCertificate) => {
        const { host, port, tls, username } = smtp
        await save({ ...target, smtp: { host, port, tls, username, trustedCertificate }, password: { action: 'keep' } })
      }} />}
      {failure && <ErrorNotice message={t('accounts:verificationNotPassed')} detail={failure} />}
    </div>
  </div>
}
