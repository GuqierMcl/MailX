import type { EmailSummary } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'

/** Whether a removal takes this message. */
type Covers = (email: Pick<EmailSummary, 'id' | 'folderId'> & Partial<Pick<EmailSummary, 'accountId' | 'from'>>) => boolean

/**
 * What the user is taking away in MailX itself. The core reports a message the
 * user just deleted and one a sync removed in the same way (`notFound`), and may
 * do so before it has answered the delete. The reader looks here to tell them
 * apart: only the second is news to the user.
 */
const removals = new WeakMap<MailxClient, Set<Covers>>()

/**
 * Runs something the user asked for that can take messages away, on record from
 * before the core hears of it. It comes off again if it fails, or if `removed`
 * says that nothing was taken this time.
 */
export async function removeAsUser<T>(
  client: MailxClient,
  covers: Covers,
  run: () => Promise<T>,
  removed: (result: T) => boolean = () => true,
): Promise<T> {
  const own = removals.get(client) ?? new Set()
  removals.set(client, own)
  own.add(covers)
  try {
    const result = await run()
    if (!removed(result)) own.delete(covers)
    return result
  } catch (error) {
    own.delete(covers)
    throw error
  }
}

export function removedByUser(client: MailxClient, email: Pick<EmailSummary, 'id' | 'folderId'> & Partial<Pick<EmailSummary, 'accountId' | 'from'>>) {
  return [...removals.get(client) ?? []].some((covers) => covers(email))
}

/** Starts over: the user opened another message, or got back what was removed. */
export function forgetUserRemovals(client: MailxClient) {
  removals.delete(client)
}
