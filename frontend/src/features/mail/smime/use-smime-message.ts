import { useQuery } from '@tanstack/react-query'
import type { EmailDetail } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { smimeKeys } from '@/lib/query-client'

const SIGNATURE = 'application/pkcs7-signature'
const ENVELOPED = 'application/pkcs7-mime'

/** Cheap detection only; the core parses and validates the CMS payload. */
export function looksSmime(email: EmailDetail): boolean {
  if (email.smimeProtected === true) return true
  // Older hosts only exposed the protocol part in `attachments`.
  return email.attachments.some((attachment) => {
    const type = attachment.mimeType.toLowerCase()
    return type === SIGNATURE || type === ENVELOPED || type === 'application/x-pkcs7-mime'
  })
}

/** Plaintext stays in this transient query, never in the persistent query cache. */
export function useSmimeMessage(client: MailxClient, email: EmailDetail | null) {
  const emailId = email?.summary.id ?? ''
  return useQuery({
    queryKey: [...smimeKeys.all, 'message', emailId],
    queryFn: () => client.processSmimeMessage(emailId),
    enabled: email !== null && looksSmime(email),
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  })
}

export type SmimeMessageQuery = ReturnType<typeof useSmimeMessage>
