import { useQuery } from '@tanstack/react-query'
import type { AttachmentSummary, EmailDetail, OpenPgpDecryptedMessage } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { openPgpKeys } from '@/lib/query-client'

const ARMORED_MESSAGE = '-----BEGIN PGP MESSAGE-----'
const CLEARTEXT_SIGNED = '-----BEGIN PGP SIGNED MESSAGE-----'

/**
 * A cheap first look, so ordinary mail never asks the core: a PGP/MIME
 * message lists its `application/pgp-encrypted` version part or its
 * `application/pgp-signature` part, and inline PGP carries an armored block in
 * its text. The core decides for real.
 */
export function looksOpenPgp(email: EmailDetail): 'encrypted' | 'signed' | null {
  if (!email.body) return null
  const types = email.attachments.map((attachment) => attachment.mimeType.toLowerCase())
  if (email.body.text?.includes(ARMORED_MESSAGE) || types.includes('application/pgp-encrypted')) return 'encrypted'
  if (email.body.text?.includes(CLEARTEXT_SIGNED) || types.includes('application/pgp-signature')) return 'signed'
  return null
}

/**
 * Decrypts the opened message when it looks encrypted, or checks its signature
 * when it looks signed; nothing runs before the message detail loads. The plaintext lives only
 * in this query while the message is open (`gcTime: 0`); importing or deleting
 * keys refetches it (see `openpgp-queries.ts`).
 */
export function useOpenPgpMessage(client: MailxClient, email: EmailDetail | null) {
  const emailId = email?.summary.id ?? ''
  return useQuery({
    queryKey: openPgpKeys.message(emailId),
    queryFn: () => client.decryptOpenPgpMessage(emailId),
    enabled: email !== null && looksOpenPgp(email) !== null,
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  })
}

export type OpenPgpMessageQuery = ReturnType<typeof useOpenPgpMessage>

export function toOpenPgpAttachmentSummaries(message: OpenPgpDecryptedMessage): AttachmentSummary[] {
  return message.attachments.map((attachment) => ({
    id: String(attachment.index),
    filename: attachment.fileName,
    mimeType: attachment.mimeType,
    size: attachment.size,
    isInline: false,
  }))
}
