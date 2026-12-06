import type { Account, ConnectionInput } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { draftToConnection, draftToRoute, initialDraft } from './account-draft'

/** An endpoint that can hold one trusted certificate. */
export type MailProtocol = 'imap' | 'smtp' | 'pop3' | 'ews'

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
  let connection: ConnectionInput
  if (protocol === 'ews') {
    if (!('ews' in account) || account.authentication.kind !== 'ewsNtlm' || !account.authentication.credential.passwordConfigured) throw new Error('not a saved Exchange account')
    connection = {
      backend: 'ews', ews: { ...account.ews, trustedCertificate: sha256 }, emailAddress: account.emailAddress, providerId: account.providerId,
      authentication: { kind: 'password', mode: 'shared', password: { action: 'keep' } },
      route: draftToRoute(initialDraft(account)),
    }
  } else if ('pop3' in account) {
    // The connection rebuild keeps the saved server-copy policy; trusting a
    // certificate only pins the endpoint the check reached.
    const draft = initialDraft(account)
    if (protocol === 'pop3') draft.pop3 = { ...draft.pop3, trustedCertificate: sha256 }
    else if (protocol === 'smtp' && draft.pop3Smtp) draft.smtp = { ...draft.smtp, trustedCertificate: sha256 }
    else throw new Error('not a POP3 endpoint')
    connection = draftToConnection(draft, account)
  } else {
    connection = draftToConnection(initialDraft(account), account)
    if (!('imap' in connection)) throw new Error('not an IMAP/SMTP account')
    if (protocol === 'pop3') throw new Error('not an IMAP endpoint')
    connection[protocol] = { ...connection[protocol], trustedCertificate: sha256 }
  }
  return client.updateConnection({ accountId: account.id, expectedRevision: account.revision, connection })
}
