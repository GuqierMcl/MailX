import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, SquareLock02Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { Spinner } from '@/components/ui/spinner'
import type { SmimeSignatureStatus } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { PlainBodySurface } from '../body-context-menu'
import type { SmimeMessageQuery } from './use-smime-message'

export function SmimeNotice({ query }: { query: SmimeMessageQuery }) {
  useTranslation()
  if (query.isPending && query.fetchStatus === 'fetching') {
    return <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground"><Spinner className="size-3.5" />{t('mail:smime.processing')}</p>
  }
  if (query.isError) {
    return <ErrorNotice message={t('mail:smime.processingFailed')} detail={errorText(query.error)} actionLabel={t('mail:retry')} onAction={() => void query.refetch()} actionDisabled={query.isFetching} />
  }
  if (query.data?.status === 'signed') {
    return <section aria-label={t('mail:smime.status')} className="rounded-lg bg-foreground/[0.03] px-3 py-2 text-xs"><SignatureStatus signature={query.data.signature} /></section>
  }
  return null
}

export function SmimeDecryptedBody({ client, emailId, text, html, subject, attachments }: { client: MailxClient; emailId: string; text: string; html?: string | null; subject?: string | null; attachments: Array<{ fileName: string | null; mimeType: string; contentBase64: string }> }) {
  useTranslation()
  return (
    <div className="flex flex-col gap-2" data-testid="smime-decrypted">
      <div className="flex items-center gap-1.5 px-4 text-xs text-muted-foreground">
        <HugeiconsIcon icon={SquareLock02Icon} strokeWidth={2} className="size-3.5" />{t('mail:smime.decrypted')}
      </div>
      {subject && <p className="px-4 font-medium select-text">{subject}</p>}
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

export function SignatureStatus({ signature }: { signature: SmimeSignatureStatus }) {
  if (signature.status === 'unsigned') return <span className="text-muted-foreground">{t('mail:smime.unsigned')}</span>
  if (signature.status === 'invalid') return <Status tone="bad" text={t('mail:smime.invalid')} />
  if (signature.status === 'unsupported') return <Status tone="warning" text={t('mail:smime.unsupported')} />
  const signer = signature.signer
  const text = signature.status === 'valid' ? t('mail:smime.valid')
    : signature.status === 'expired' ? t('mail:smime.expired')
      : signature.status === 'untrusted' ? t('mail:smime.untrusted') : t('mail:smime.invalidPurpose')
  return (
    <div className="flex flex-col gap-1 select-text">
      <Status tone={signature.status === 'valid' ? 'good' : signature.status === 'invalidPurpose' ? 'bad' : 'warning'} text={text} />
      <span className="break-all font-mono text-[11px] text-muted-foreground">{signer.subject}</span>
      {signer.emailAddresses.length > 0 && <span className="break-all">{signer.emailAddresses.join(', ')}</span>}
      <span className="break-all font-mono text-[11px] text-muted-foreground">SHA-256: {signer.fingerprintSha256}</span>
      {signer.signingTime && <span className="text-muted-foreground">{t('mail:smime.signingTime')}: {new Date(signer.signingTime).toLocaleString()}</span>}
    </div>
  )
}

function Status({ tone, text }: { tone: 'good' | 'warning' | 'bad'; text: string }) {
  return <span className={cn('inline-flex items-center gap-1.5 font-medium', tone === 'good' && 'text-emerald-700 dark:text-emerald-400', tone === 'warning' && 'text-amber-700 dark:text-amber-400', tone === 'bad' && 'text-destructive')}>
    <HugeiconsIcon icon={tone === 'good' ? Tick02Icon : Alert02Icon} strokeWidth={2} className="size-3.5" />{text}
  </span>
}

