import type { EmailListQuery, SelectedEmail } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { toSelected } from './use-list-selection'

/** Snapshot one sender + subject before mutations can change the next page.
 * The common case uses the lightweight selection query. Only an explicitly
 * requested oversized group needs paging, never the entire inbox. */
export async function subjectMembers(client: MailxClient, query: EmailListQuery): Promise<SelectedEmail[]> {
  if (!query.fromAddress || !query.exactSubject || query.groupSenders) return []
  const selection = await client.selectEmails({ ...query, cursor: null, limit: null })
  if (!selection.truncated) return selection.items
  const members = new Map<string, SelectedEmail>()
  let cursor: string | null = null
  do {
    const page = await client.listEmails({ ...query, cursor, limit: 200 })
    for (const row of page.items) members.set(row.id, toSelected(row))
    cursor = page.nextCursor
  } while (cursor)
  return Array.from(members.values())
}
