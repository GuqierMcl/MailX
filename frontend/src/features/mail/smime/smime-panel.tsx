import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, Copy01Icon, SquareLock02Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { ErrorNotice } from '@/components/error-notice'
import { Spinner } from '@/components/ui/spinner'
import { toast } from '@/components/ui/toast'
import type { SmimeSignatureInfo, SmimeSignatureStatus } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { writeClipboardText } from '@/lib/clipboard'
import { smimeKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { PlainBodySurface } from '../body-context-menu'
import type { SmimeMessageQuery } from './use-smime-message'

export function SmimeNotice({ query, client }: { query: SmimeMessageQuery; client: MailxClient }) {
  useTranslation()
  if (query.isPending && query.fetchStatus === 'fetching') {
    return <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground"><Spinner className="size-3.5" />{t('mail:smime.processing')}</p>
  }
  if (query.isError) {
    return <ErrorNotice message={t('mail:smime.processingFailed')} detail={errorText(query.error)} actionLabel={t('mail:retry')} onAction={() => void query.refetch()} actionDisabled={query.isFetching} />
  }
  if (query.data?.status === 'signed') {
    return <section aria-label={t('mail:smime.status')} className="text-xs"><SignatureStatus signature={query.data.signature} client={client} /></section>
  }
  return null
}

export function SmimeDecryptedBody({ client, emailId, text, html, attachments }: { client: MailxClient; emailId: string; text: string; html?: string | null; attachments: Array<{ fileName: string | null; mimeType: string; contentBase64: string }> }) {
  useTranslation()
  return (
    <div className="flex flex-col gap-2" data-testid="smime-decrypted">
      {html ? <iframe title={t('mail:smime.decrypted')} sandbox="" srcDoc={html} className="min-h-48 w-full border-0 bg-white" /> : <PlainBodySurface client={client} resetKey={emailId} className={cn('px-4 py-2 leading-relaxed whitespace-pre-wrap break-words', text && 'select-text')}>
        {text || t('mail:bodyEmpty')}
      </PlainBodySurface>}
      {attachments.length > 0 && (
        <ul className="mx-4 divide-y rounded-lg border text-xs">
          {attachments.map((attachment, index) => (
            <li key={index} className="flex items-center justify-between gap-3 px-3 py-2">
              <span className="min-w-0 truncate">{attachment.fileName || attachment.mimeType}</span>
              <Button type="button" variant="ghost" size="xs" onClick={() => saveAttachment(attachment)}>{t('mail:saveAttachment')}</Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

function saveAttachment(attachment: { fileName: string | null; mimeType: string; contentBase64: string }) {
  const bytes = Uint8Array.from(atob(attachment.contentBase64), (character) => character.charCodeAt(0))
  const url = URL.createObjectURL(new Blob([bytes], { type: attachment.mimeType || 'application/octet-stream' }))
  const anchor = document.createElement('a')
  anchor.href = url
  anchor.download = attachment.fileName || 'attachment'
  anchor.click()
  setTimeout(() => URL.revokeObjectURL(url), 0)
}

export function SignatureStatus({ signature, client, encrypted = false }: { signature: SmimeSignatureStatus; client: MailxClient; encrypted?: boolean }) {
  useTranslation()
  const lock = encrypted ? <HugeiconsIcon icon={SquareLock02Icon} strokeWidth={2} className="size-3.5 shrink-0 text-muted-foreground" aria-label={t('mail:smime.decrypted')} /> : null
  if (signature.status === 'unsigned') {
    return <p className="flex items-center gap-1.5 text-xs text-muted-foreground">{lock}{t(encrypted ? 'mail:smime.encryptedUnsigned' : 'mail:smime.unsigned')}</p>
  }
  if (signature.status === 'invalid') return <p className="flex items-center gap-1.5 text-xs">{lock}<Status tone="bad" text={t('mail:smime.invalid')} /></p>
  if (signature.status === 'unsupported') return <p className="flex items-center gap-1.5 text-xs">{lock}<Status tone="warning" text={t('mail:smime.unsupported')} /></p>
  const signer = signature.signer
  const text = signature.status === 'valid' ? t('mail:smime.valid')
    : signature.status === 'expired' ? t('mail:smime.expired')
      : signature.status === 'untrusted' ? t('mail:smime.untrusted') : t('mail:smime.invalidPurpose')
  const label = signer.emailAddresses[0] ?? signer.subject
  return (
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs select-text">
      {lock}
      <Status tone={signature.status === 'valid' ? 'good' : signature.status === 'invalidPurpose' ? 'bad' : 'warning'} text={text} />
      <span className="max-w-[18rem] truncate text-muted-foreground" title={signer.subject}>{label}</span>
      <CertificateActions client={client} signer={signer} />
    </div>
  )
}

function CertificateActions({ client, signer }: { client: MailxClient; signer: SmimeSignatureInfo }) {
  useTranslation()
  const queryClient = useQueryClient()
  const [open, setOpen] = useState(false)
  const state = useQuery({ queryKey: smimeKeys.state, queryFn: () => client.smimeState() })
  const trusted = (state.data ?? []).some((certificate) => certificate.fingerprintSha256.toLowerCase() === signer.fingerprintSha256.toLowerCase())
  const trust = useMutation({
    mutationFn: () => client.importSmimeCertificate({
      source: {
        name: signer.emailAddresses[0] ?? signer.subject,
        certificateBase64: btoa(signer.certificatePem),
        password: null,
        trustCa: false,
      },
    }),
    onSuccess: () => {
      toast.success(t('mail:smime.trusted'))
      void queryClient.invalidateQueries({ queryKey: smimeKeys.all })
    },
    onError: (error) => toast.error(errorText(error)),
  })
  const copy = async () => {
    if (await writeClipboardText(signer.certificatePem)) toast.success(t('mail:smime.copiedPem'))
    else toast.error(t('common:copyFailed'))
  }
  return (
    <>
      <Button type="button" variant="ghost" size="xs" onClick={() => setOpen(true)}>{t('mail:smime.viewCertificate')}</Button>
      {trusted ? (
        <span className="inline-flex items-center gap-1 text-muted-foreground"><HugeiconsIcon icon={Tick02Icon} strokeWidth={2} className="size-3.5" />{t('mail:smime.trustedCertificate')}</span>
      ) : (
        <Button type="button" variant="outline" size="xs" disabled={trust.isPending || !signer.certificatePem} onClick={() => trust.mutate()}>
          {trust.isPending ? t('mail:smime.trusting') : t('mail:smime.trustCertificate')}
        </Button>
      )}
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-xl">
          <DialogHeader>
            <DialogTitle>{t('mail:smime.certificateTitle')}</DialogTitle>
            <DialogDescription>{t('mail:smime.certificateHint')}</DialogDescription>
          </DialogHeader>
          <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
            <dt className="text-muted-foreground">{t('mail:smime.subject')}</dt><dd className="break-all select-text">{signer.subject}</dd>
            <dt className="text-muted-foreground">{t('mail:smime.issuer')}</dt><dd className="break-all select-text">{signer.issuer}</dd>
            <dt className="text-muted-foreground">{t('mail:smime.emailAddresses')}</dt><dd className="break-all select-text">{signer.emailAddresses.join(', ') || '—'}</dd>
            <dt className="text-muted-foreground">{t('mail:smime.validFrom')}</dt><dd>{new Date(signer.notBefore).toLocaleString()}</dd>
            <dt className="text-muted-foreground">{t('mail:smime.validUntil')}</dt><dd>{new Date(signer.notAfter).toLocaleString()}</dd>
            <dt className="text-muted-foreground">{t('mail:smime.digestAlgorithm')}</dt><dd>{signer.digestAlgorithm}</dd>
            {signer.signingTime && <><dt className="text-muted-foreground">{t('mail:smime.signingTime')}</dt><dd>{new Date(signer.signingTime).toLocaleString()}</dd></>}
            <dt className="text-muted-foreground">{t('mail:smime.fingerprint')}</dt><dd className="break-all font-mono text-[11px] select-text">{signer.fingerprintSha256}</dd>
          </dl>
          <div className="space-y-1.5">
            <div className="flex items-center justify-between">
              <span className="text-xs text-muted-foreground">{t('mail:smime.certificatePem')}</span>
              <Button type="button" variant="ghost" size="xs" disabled={!signer.certificatePem} onClick={() => void copy()}>
                <HugeiconsIcon icon={Copy01Icon} strokeWidth={2} className="size-3.5" />{t('mail:smime.copyPem')}
              </Button>
            </div>
            <pre className="max-h-48 overflow-auto rounded-lg border bg-muted/40 p-2 font-mono text-[10px] leading-relaxed break-all whitespace-pre-wrap select-text">{signer.certificatePem}</pre>
          </div>
        </DialogContent>
      </Dialog>
    </>
  )
}

function Status({ tone, text }: { tone: 'good' | 'warning' | 'bad'; text: string }) {
  return <span className={cn('inline-flex items-center gap-1.5 font-medium', tone === 'good' && 'text-emerald-700 dark:text-emerald-400', tone === 'warning' && 'text-amber-700 dark:text-amber-400', tone === 'bad' && 'text-destructive')}>
    <HugeiconsIcon icon={tone === 'good' ? Tick02Icon : Alert02Icon} strokeWidth={2} className="size-3.5" />{text}
  </span>
}
