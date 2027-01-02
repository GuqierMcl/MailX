import { QueryObserver } from '@tanstack/react-query'
import { describe, expect, it, vi } from 'vitest'
import { emailQuery } from '@/features/mail/format'
import { createQueryClient, invalidateSyncedCaches, MAIL_AFTER_SYNC, mailKeys, markMailStaleAfterSync, rereadMailAfterSync, settingsKeys, tagKeys } from './query-client'

const query = emailQuery({ folderRole: 'inbox', limit: 100 })
/** One key from every builder in `mailKeys`. A new builder does not compile until it is added here. */
const SAMPLES: { [Builder in Exclude<keyof typeof mailKeys, 'all' | 'emailIdFromDetailKey'>]: readonly unknown[] } = {
  tree: mailKeys.tree(),
  emailLists: mailKeys.emailLists(),
  emails: mailKeys.emails('sources', query),
  emailDetails: mailKeys.emailDetails(),
  email: mailKeys.email('mail-1'),
  emailHeaders: mailKeys.emailHeaders('mail-1', 'ready'),
  conversations: mailKeys.conversations(),
  conversation: mailKeys.conversation('mail-1'),
  overviews: mailKeys.overviews(),
  overview: mailKeys.overview(null),
  reminders: mailKeys.reminders(),
  remindersScoped: mailKeys.remindersScoped(null),
  subscriptionsAll: mailKeys.subscriptionsAll(),
  subscriptions: mailKeys.subscriptions(),
  paletteResults: mailKeys.paletteResults(),
  palette: mailKeys.palette('scope', 'all', query),
  correspondence: mailKeys.correspondence(null, 'contact-1', ['lin@example.com']),
  assistantEmail: mailKeys.assistantEmail('mail-1'),
}

/** Mounts every kind of mail data and counts how often each is read. */
function mounted() {
  const client = createQueryClient()
  const reads = new Map<string, number>()
  for (const [name, queryKey] of [...Object.entries(SAMPLES), ['tags', tagKeys.list()] as const]) {
    client.setQueryData(queryKey, name)
    new QueryObserver(client, { queryKey, queryFn: () => { reads.set(name, (reads.get(name) ?? 0) + 1); return name } }).subscribe(() => undefined)
  }
  const stale = () => Object.entries(SAMPLES).filter(([, key]) => client.getQueryState(key)?.isInvalidated).map(([name]) => name).sort()
  return { client, reads, stale }
}

const having = (effect: string) => Object.entries(SAMPLES)
  .filter(([, key]) => MAIL_AFTER_SYNC[key[1] as keyof typeof MAIL_AFTER_SYNC] === effect).map(([name]) => name).sort()

describe('what a sync does to cached mail data', () => {
  it('is decided for every kind of mail data', () => {
    // Left out, data keeps showing what the sync replaced, as the open message did in #852.
    const builders = Object.keys(mailKeys).filter((name) => name !== 'all' && name !== 'emailIdFromDetailKey').sort()
    expect(Object.keys(SAMPLES).sort()).toEqual(builders)
    for (const [name, key] of Object.entries(SAMPLES)) {
      expect(MAIL_AFTER_SYNC, `mailKeys.${name} is missing from MAIL_AFTER_SYNC`).toHaveProperty([String(key[1])])
    }
  })

  it('reads the open message, its conversation and the counts again once the burst has settled', async () => {
    const { client, reads } = mounted()
    rereadMailAfterSync(client)
    await vi.waitFor(() => expect(reads.size).toBeGreaterThan(0))
    expect([...reads.keys()].sort()).toEqual([...having('reread'), 'tags'].sort())
    expect(having('reread')).toEqual(expect.arrayContaining(['email', 'conversation', 'tree', 'overview', 'remindersScoped', 'assistantEmail']))
    expect(new Set(reads.values())).toEqual(new Set([1]))
  })

  it('marks lists for their next showing at once, without moving what is on screen', async () => {
    const { client, reads, stale } = mounted()
    markMailStaleAfterSync(client)
    expect(stale()).toEqual(having('markStale'))
    expect(having('markStale')).toEqual(expect.arrayContaining(['emails', 'palette', 'correspondence']))
    await Promise.resolve()
    expect(reads.size).toBe(0)
  })

  it('invalidates the accounts list alongside settings and mail tree after E2EE sync', () => {
    const client = createQueryClient()
    client.setQueryData(['accounts'], [])
    client.setQueryData(mailKeys.tree(), [])
    client.setQueryData(settingsKeys.all, {})

    invalidateSyncedCaches(client)

    expect(client.getQueryState(['accounts'])?.isInvalidated).toBe(true)
    expect(client.getQueryState(mailKeys.tree())?.isInvalidated).toBe(true)
    expect(client.getQueryState(settingsKeys.all)?.isInvalidated).toBe(true)
  })
})
