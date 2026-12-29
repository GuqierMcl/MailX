import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import type { SmimeComposeStatus, SmimeCipher, SmimeDigest, SmimeSendMode, SmimeSendOptions } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { smimeKeys } from '@/lib/query-client'

export type ComposeSmime = {
  status: SmimeComposeStatus | undefined
  mode: SmimeSendMode | 'off'
  setMode: (mode: SmimeSendMode | 'off') => void
  digest: SmimeDigest
  setDigest: (digest: SmimeDigest) => void
  cipher: SmimeCipher
  setCipher: (cipher: SmimeCipher) => void
  missing: string[]
  check: () => Promise<{ options: SmimeSendOptions | undefined; error: 'status' | 'identity' | 'recipients' | null }>
}

export function useComposeSmime(client: MailxClient, accountId: string, senderAddress: string | null, recipients: string[]): ComposeSmime {
  const sorted = [...new Set(recipients.map((address) => address.trim().toLowerCase()).filter(Boolean))].sort()
  const query = useQuery({
    queryKey: smimeKeys.compose(accountId, senderAddress, sorted),
    queryFn: () => client.smimeComposeStatus({ accountId, senderAddress, recipients: sorted }),
    enabled: Boolean(accountId),
    placeholderData: (previous) => previous,
    staleTime: 30_000,
    retry: false,
  })
  const [mode, setMode] = useState<SmimeSendMode | 'off'>('off')
  const [digest, setDigest] = useState<SmimeDigest>('sha256')
  const [cipher, setCipher] = useState<SmimeCipher>('aes256Cbc')
  const status = query.data
  return {
    status,
    mode,
    setMode,
    digest,
    setDigest,
    cipher,
    setCipher,
    missing: (status?.recipients ?? []).filter((recipient) => !recipient.canEncrypt).map((recipient) => recipient.address),
    check: async () => {
      if (mode === 'off') return { options: undefined, error: null }
      const fresh = await query.refetch()
      if (!fresh.data || fresh.isError) return { options: undefined, error: 'status' }
      if (!fresh.data.senderIdentityId) return { options: undefined, error: 'identity' }
      if (mode !== 'sign' && fresh.data.recipients.some((recipient) => !recipient.canEncrypt)) {
        return { options: undefined, error: 'recipients' }
      }
      return {
        options: { mode, identityId: fresh.data.senderIdentityId, digest, cipher },
        error: null,
      }
    },
  }
}
