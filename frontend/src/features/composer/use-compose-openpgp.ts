import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import type { OpenPgpComposeStatus, OpenPgpSendOptions } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { openPgpKeys } from '@/lib/query-client'

export type ComposeOpenPgp = {
  status: OpenPgpComposeStatus | undefined
  encrypt: boolean
  sign: boolean
  setEncrypt: (value: boolean) => void
  setSign: (value: boolean) => void
  /** Recipients without a usable public key; only matters when encrypting. */
  missing: string[]
  /**
   * Reads the status again and returns it with the protection it implies, for
   * the send check; `null` when it cannot be read.
   */
  check: () => Promise<{ status: OpenPgpComposeStatus; options: OpenPgpSendOptions | undefined } | null>
}

function protection(encrypt: boolean, sign: boolean): OpenPgpSendOptions | undefined {
  return encrypt || sign ? { encrypt, sign } : undefined
}

/**
 * The OpenPGP choice for one message (docs/architecture/openpgp.md): starts
 * from the sending address's defaults and can be changed per message. The
 * choice does not depend on the status having loaded, so a slow or failed
 * check can never quietly turn encryption off; the send check decides.
 */
export function useComposeOpenPgp(client: MailxClient, accountId: string, senderAddress: string | null, recipients: string[]): ComposeOpenPgp {
  const sorted = [...new Set(recipients.map((address) => address.trim().toLowerCase()).filter(Boolean))].sort()
  const query = useQuery({
    queryKey: openPgpKeys.compose(accountId, senderAddress, sorted),
    queryFn: () => client.openPgpComposeStatus({ accountId, senderAddress, recipients: sorted }),
    enabled: Boolean(accountId),
    placeholderData: (previous) => previous,
    staleTime: 30_000,
    retry: false,
  })
  const [encryptChoice, setEncrypt] = useState<boolean | null>(null)
  const [signChoice, setSign] = useState<boolean | null>(null)
  const resolve = (status: OpenPgpComposeStatus | undefined) => ({
    encrypt: encryptChoice ?? status?.encryptByDefault ?? false,
    sign: signChoice ?? status?.signByDefault ?? false,
  })
  const status = query.data
  const { encrypt, sign } = resolve(status)
  return {
    status,
    encrypt,
    sign,
    setEncrypt,
    setSign,
    missing: (status?.recipients ?? []).filter((recipient) => recipient.fingerprint === null).map((recipient) => recipient.address),
    check: async () => {
      const fresh = await query.refetch()
      if (!fresh.data || fresh.isError) return null
      const chosen = resolve(fresh.data)
      return { status: fresh.data, options: protection(chosen.encrypt, chosen.sign) }
    },
  }
}
