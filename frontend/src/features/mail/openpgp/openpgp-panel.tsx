import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, SquareLock02Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Alert, AlertDescription } from '@/components/ui/alert'
import { Spinner } from '@/components/ui/spinner'
import type { AttachmentDisplay, AttachmentPosition, OpenPgpDecryptedMessage, OpenPgpSignatureStatus } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AttachmentList } from '../attachment-list'
import { PlainBodySurface } from '../body-context-menu'
import { BodySession, BodySkeleton } from '../body-document'
import { useBodyEnvironment } from '../use-body-environment'
import { toOpenPgpAttachmentSummaries, type OpenPgpMessageQuery } from './use-openpgp-message'

/**
 * Shown above the original body while a message decrypts, when it cannot, or
 * with the signature of signed-only mail: the original stays readable
 * underneath (reading-first).
 */
export function OpenPgpNotice({ query, kind, sender }: {
  query: OpenPgpMessageQuery
  /** What the message looked like before the core checked it. */
  kind: 'encrypted' | 'signed' | null
  sender: string
}) {
  useTranslation()
  if (kind === null) return null
  if (query.isPending && query.fetchStatus === 'fetching') {
    // Checking a signature is quick and the body is already shown: no spinner.
    if (kind === 'signed') return null
    return <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
      <Spinner className="size-3.5" />{t('mail:openpgpDecrypting')}
    </p>
  }
  if (query.isError) {
    const message = kind === 'signed' ? t('mail:openpgpCheckFailed') : t('mail:openpgpDecryptFailed')
    return <ErrorNotice message={message} detail={errorText(query.error)}
      actionLabel={t('mail:retry')} onAction={() => void query.refetch()} actionDisabled={query.isFetching} />
  }
  if (query.data?.status === 'signed') {
    return <section aria-label={t('mail:openpgpStatus')} className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg bg-foreground/[0.03] px-3 py-2 text-xs">
      <SignatureLine signature={query.data.signature} sender={sender} />
    </section>
  }
  if (query.data?.status !== 'noSecretKey') return null
  const ids = query.data.recipientKeyIds
  return (
    <Alert>
      <HugeiconsIcon icon={SquareLock02Icon} strokeWidth={2} />
      <AlertDescription className="flex flex-col gap-1">
        <span className="font-medium text-foreground">{t('mail:openpgpNoSecretKey')}</span>
        {ids.length > 0 && <span className="font-mono text-xs break-all">{t('mail:openpgpRecipients', { ids: ids.join(', ') })}</span>}
        <span>{t('mail:openpgpImportHint')}</span>
      </AlertDescription>
    </Alert>
  )
}

type Tone = 'good' | 'neutral' | 'warning' | 'bad'

function signatureLine(signature: OpenPgpSignatureStatus, sender: string): { tone: Tone; text: string } {
  switch (signature.kind) {
    case 'unsigned':
      return { tone: 'neutral', text: t('mail:openpgpUnsigned') }
    case 'verified': {
      const signer = signature.signer ?? signature.fingerprint
      if (signature.keyStatus !== 'valid') {
        return { tone: 'warning', text: t(`mail:openpgpSignedWith_${signature.keyStatus}`, { signer }) }
      }
      if (!signature.matchesSender) {
        return { tone: 'warning', text: t('mail:openpgpSignerNotSender', { signer, sender }) }
      }
      return { tone: 'good', text: t('mail:openpgpSignedBy', { signer }) }
    }
    case 'unknownKey':
      return { tone: 'neutral', text: signature.keyId ? t('mail:openpgpUnknownSignerId', { id: signature.keyId }) : t('mail:openpgpUnknownSigner') }
    case 'invalid':
      return { tone: 'bad', text: t('mail:openpgpBadSignature') }
  }
}

function SignatureLine({ signature, sender }: { signature: OpenPgpSignatureStatus; sender: string }) {
  const line = signatureLine(signature, sender)
  return (
    <span className={cn('inline-flex items-center gap-1.5 select-text', TONE_CLASS[line.tone])}>
      {line.tone === 'good' && <HugeiconsIcon icon={Tick02Icon} strokeWidth={2} className="size-3.5" />}
      {(line.tone === 'warning' || line.tone === 'bad') && <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="size-3.5" />}
      {line.text}
    </span>
  )
}

const TONE_CLASS: Record<Tone, string> = {
  good: 'text-emerald-700 dark:text-emerald-400',
  neutral: 'text-muted-foreground',
  warning: 'text-amber-700 dark:text-amber-400',
  bad: 'text-destructive',
}

/**
 * The decrypted content, shown in place of the encrypted body. HTML goes
 * through the same isolated body view as other mail (the host keeps the
 * decrypted document in memory; no remote images, no translation). Plain-text
 * messages, inline PGP, and any failure to prepare the HTML show the text,
 * rendered by React as a text node.
 */
export function DecryptedBody({ client, emailId, sender, message, attachmentDisplay, attachmentPosition = 'bottom', forceLight = false }: {
  client: MailxClient
  emailId: string
  /** The message's From address, to say when a signature belongs to someone else. */
  sender: string
  message: OpenPgpDecryptedMessage
  attachmentDisplay?: AttachmentDisplay
  attachmentPosition?: AttachmentPosition
  /** Render the decrypted HTML in its light palette even in dark mode, as for other mail. */
  forceLight?: boolean
}) {
  useTranslation()
  const attachments = toOpenPgpAttachmentSummaries(message)
  const attachmentSection = attachments.length > 0 ? (
    <AttachmentList
      key={emailId}
      client={client}
      emailId={emailId}
      attachments={attachments}
      mode={attachmentDisplay}
      position={attachmentPosition}
      saveOne={(attachment, options) => client.saveOpenPgpAttachment(emailId, Number(attachment.id), options)}
      openOne={client.openOpenPgpAttachment
        ? (attachment, options) => client.openOpenPgpAttachment!(emailId, Number(attachment.id), options)
        : undefined}
      copyOne={client.copyOpenPgpAttachment
        ? (attachment, options) => client.copyOpenPgpAttachment!(emailId, Number(attachment.id), options)
        : undefined}
    />
  ) : null
  return (
    <div className="flex flex-col gap-2" data-testid="openpgp-decrypted">
      <div className="flex flex-col gap-2 px-4">
        <section aria-label={t('mail:openpgpStatus')} className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg bg-foreground/[0.03] px-3 py-2 text-xs">
          <span className="inline-flex items-center gap-1.5 font-medium">
            <HugeiconsIcon icon={SquareLock02Icon} strokeWidth={2} className="size-3.5" />
            {t('mail:openpgpDecrypted')}
          </span>
          <SignatureLine signature={message.signature} sender={sender} />
        </section>
        {message.truncated && <Alert><AlertDescription>{t('mail:bodyTruncated')}</AlertDescription></Alert>}
        {message.hasUnencryptedText && <Alert><AlertDescription>{t('mail:openpgpUnencryptedText')}</AlertDescription></Alert>}
      </div>
      {attachmentPosition === 'top' && attachmentSection}
      {message.hasHtml ? <DecryptedHtml client={client} emailId={emailId} text={message.text} forceLight={forceLight} /> : <DecryptedText client={client} emailId={emailId} text={message.text} />}
      {attachmentPosition !== 'top' && attachmentSection}
    </div>
  )
}

function DecryptedText({ client, emailId, text }: { client: MailxClient; emailId: string; text: string }) {
  useTranslation()
  return (
    <PlainBodySurface client={client} resetKey={emailId} className={cn('px-4 py-2 leading-relaxed whitespace-pre-wrap break-words', text && 'select-text')}>
      {text || t('mail:bodyEmpty')}
    </PlainBodySurface>
  )
}

/** The decrypted HTML in the isolated body view, falling back to text if it cannot be prepared. */
function DecryptedHtml({ client, emailId, text, forceLight }: { client: MailxClient; emailId: string; text: string; forceLight: boolean }) {
  const { visible, settings, dark } = useBodyEnvironment(client)
  const [version, setVersion] = useState(0)
  const [failed, setFailed] = useState(false)
  const effectiveDark = dark && !forceLight
  const [painted, setPainted] = useState(false)
  const [paintedDark, setPaintedDark] = useState(effectiveDark)
  if (!painted && paintedDark !== effectiveDark) setPaintedDark(effectiveDark)
  if (failed) return <DecryptedText client={client} emailId={emailId} text={text} />
  if (!visible) return null
  if (settings.isPending) return <BodySkeleton />
  // Sized to its content inside the reading card's single scroll, like other mail.
  // Omit `dark` from `key` so theme / light-preview switches update in place without blanking.
  return (
    <div className={cn('flex flex-col', dark && !paintedDark && 'mx-3 overflow-hidden rounded-lg bg-white')} data-testid="openpgp-decrypted-html">
      <BodySession
        key={`${emailId}:${version}`}
        client={client}
        emailId={emailId}
        openpgp
        dark={effectiveDark}
        autoHeight
        onReadyChange={setPainted}
        onThemePainted={setPaintedDark}
        onPrepareFailed={() => setFailed(true)}
        onReload={() => setVersion((value) => value + 1)}
      />
    </div>
  )
}
