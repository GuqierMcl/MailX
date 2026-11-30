import type { Account, ConnectionInput } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { draftToConnection, initialDraft } from './account-draft'

export type MailProtocol = 'imap' | 'smtp'

/** The first characters of a fingerprint, enough to recognise it at a glance. */
export function shortFingerprint(sha256: string): string {
  return fullFingerprint(sha256.slice(0, 16))
}

export function fullFingerprint(sha256: string): string {
  return sha256.toUpperCase().replace(/(..)(?=.)/g, '$1:')
}

/**
 * Saves a trusted certificate on a saved account, keeping every credential and
 * the route as they are. Fails when a credential would have to be re-entered;
 * the caller then points to "Edit connection".
 */
export async function trustSavedCertificate(client: MailxClient, account: Account, protocol: MailProtocol, sha256: string): Promise<Account> {
  const connection: ConnectionInput = draftToConnection(initialDraft(account), account)
  if (!('imap' in connection)) throw new Error('not an IMAP/SMTP account')
  connection[protocol] = { ...connection[protocol], trustedCertificate: sha256 }
  return client.updateConnection({ accountId: account.id, expectedRevision: account.revision, connection })
}
