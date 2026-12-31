import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useCallback, useEffect, useLayoutEffect, useRef } from 'react'
import { useQueryClient, type InfiniteData, type QueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import type { ConversationPage, EmailDetail, EmailPage, EmailSummary, SelectedEmail, SettingsSnapshot } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys, settingsKeys } from '@/lib/query-client'
import type { BatchSettle } from './use-delete-email'
import { SELECTION_LIMIT } from './use-list-selection'

type Flag = 'read' | 'starred'

/** What the user is told when a star can only be kept on this device. */
const LOCAL_STAR_TITLE = 'mail:localStarTitle'
const LOCAL_STAR_BODY = 'mail:localStarDescription'

// Read at delivery time: a write-back may arrive after the preference changes.
function showLocalStarNotice(client: QueryClient) {
  return client.getQueryData<SettingsSnapshot>(settingsKeys.all)?.settings.mail.showLocalStarNotice !== false
}

// Opening a sender starts the first page and the reader in parallel. A page
// without data cannot receive the optimistic patch and may return a stale dot.
function pendingFirstPages(client: QueryClient, flag: Flag) {
  if (flag !== 'read') return []
  return client.getQueryCache().findAll({
    queryKey: mailKeys.emailLists(),
    fetchStatus: 'fetching',
    predicate: ({ state }) => state.data === undefined,
  })
}

function refreshReadCounts(client: QueryClient, flag: Flag, initialPages: ReturnType<typeof pendingFirstPages>) {
  if (flag !== 'read') return
  void client.invalidateQueries({ queryKey: mailKeys.tree() })
  // Include pages that finished during the write. Invalidation alone would
  // reuse a still-pending first request, so cancel it before reading again.
  const pending = pendingFirstPages(client, flag)
  for (const query of pending) {
    void client.cancelQueries({ queryKey: query.queryKey, exact: true })
  }
  const raced = new Set([...initialPages, ...pending])
  // Sender and category rows only store totals, not member ids. Let the local
  // core recount in the original scope on return, even before server write-back.
  void client.invalidateQueries({
    queryKey: mailKeys.emailLists(),
    predicate: (query) => {
      if (raced.has(query)) return true
      const data = query.state.data as InfiniteData<EmailPage> | undefined
      return !!data?.pages.some((page) => page.items.some((row) => row.senderGroup || row.categoryGroup))
    },
  })
}

/** `EmailSummary` fields each flag drives. */
const FIELD = { read: 'isRead', starred: 'isStarred' } as const

type SummaryPatch = (summary: EmailSummary) => EmailSummary

/** Applies per-id patches to every cached list page in one pass, keeping untouched pages intact. */
function patchListsMany(
  client: ReturnType<typeof useQueryClient>,
  changes: ReadonlyMap<string, SummaryPatch>,
) {
  client.setQueriesData<InfiniteData<EmailPage>>({
    queryKey: mailKeys.emailLists(),
    // A cache write clears invalidation. Keep inactive lists due for a recount stale.
    predicate: (query) => query.isActive() || !query.state.isInvalidated,
  }, (data) => {
    if (!data) return data
    let changed = false
    const pages = data.pages.map((page) => {
      const pageAffected = page.items.some((item) =>
        changes.has(item.id) || Boolean(item.threadGroup?.members.some((member) => changes.has(member.id))),
      )
      if (!pageAffected) return page
      changed = true
      return {
        ...page,
        items: page.items.map((item) => {
          const direct = changes.get(item.id)
          const patched = direct ? direct(item) : item
          if (!patched.threadGroup) return patched
          const membersAffected = patched.threadGroup.members.some((member) => changes.has(member.id))
          if (!membersAffected) return patched
          const members = patched.threadGroup.members.map((member) => {
            const memberPatch = changes.get(member.id)
            if (!memberPatch) return member
            const probe = memberPatch({ ...patched, id: member.id, isRead: member.isRead, isStarred: member.isStarred })
            return { ...member, isRead: probe.isRead, isStarred: probe.isStarred }
          })
          const unread = members.filter((member) => !member.isRead).length
          const isStarred = members.some((member) => member.isStarred)
          const participants = (() => {
            if (unread === 0) {
              return patched.threadGroup.participants.map((participant) =>
                participant.hasUnread ? { ...participant, hasUnread: false } : participant,
              )
            }
            const unreadAddrs = new Set<string>()
            const knownMemberAddrs = new Set<string>()
            let hasUnreadWithoutAddr = false
            for (const member of members) {
              const addr = member.senderAddress?.trim().toLowerCase() ?? ''
              if (addr) {
                knownMemberAddrs.add(addr)
                if (!member.isRead) unreadAddrs.add(addr)
              } else if (!member.isRead) {
                hasUnreadWithoutAddr = true
              }
            }
            return patched.threadGroup.participants.map((participant) => {
              const addr = participant.address.trim().toLowerCase()
              const nextUnread = participant.isSelf
                ? (addr && unreadAddrs.has(addr)
                  ? true
                  : (addr && knownMemberAddrs.has(addr) ? false : participant.hasUnread))
                : (addr ? unreadAddrs.has(addr) : hasUnreadWithoutAddr)
              return nextUnread === participant.hasUnread ? participant : { ...participant, hasUnread: nextUnread }
            })
          })()
          return {
            ...patched,
            isRead: unread === 0,
            isStarred,
            threadGroup: { ...patched.threadGroup, unread, participants, members },
          }
        }),
      }
    })
    return changed ? { ...data, pages } : undefined
  })
}

/**
 * Applies per-id patches to the reader's own copy of any cached message.
 * The reader no longer borrows its flags from the list, and the list may not even
 * contain the message (a filter, another mailbox), so it is updated directly.
 */
function patchOpenedMany(
  client: ReturnType<typeof useQueryClient>,
  changes: ReadonlyMap<string, SummaryPatch>,
) {
  client.setQueriesData<EmailDetail>({
    queryKey: mailKeys.emailDetails(),
    predicate: (query) => typeof query.queryKey[2] === 'string' && changes.has(query.queryKey[2]),
  }, (detail) => {
    if (!detail) return detail
    const patch = changes.get(detail.summary.id)
    return patch ? { ...detail, summary: patch(detail.summary) } : detail
  })
}

/** The conversation rows are copies of the summaries too; keep their dots and stars in step. */
function patchConversationsMany(
  client: ReturnType<typeof useQueryClient>,
  changes: ReadonlyMap<string, SummaryPatch>,
) {
  client.setQueriesData<ConversationPage>({ queryKey: mailKeys.conversations() }, (data) => {
    if (!data || !data.messages.some((item) => changes.has(item.id))) return data
    return {
      ...data,
      messages: data.messages.map((item) => {
        const patch = changes.get(item.id)
        return patch ? patch(item) : item
      }),
    }
  })
}

/** `mailKeys.email(id)` entries, as opposed to lists and the folder tree. */
const isEmailDetail = (query: { queryKey: readonly unknown[] }) => query.queryKey[1] === 'email'

/** Updates list rows, open readers and conversations for a batch of messages in a single pass. */
function patchManyEverywhere(
  client: ReturnType<typeof useQueryClient>,
  changes: ReadonlyMap<string, SummaryPatch>,
) {
  if (changes.size === 0) return
  patchListsMany(client, changes)
  patchOpenedMany(client, changes)
  patchConversationsMany(client, changes)
}

/** Both places a message's flags are shown: the list rows and the open reader. */
function patchEverywhere(
  client: ReturnType<typeof useQueryClient>,
  emailId: string,
  change: SummaryPatch,
) {
  patchManyEverywhere(client, new Map([[emailId, change]]))
}

/**
 * Read and starred changes. The list shows the new value at once (that is where
 * the reader gets these flags from) and the server is written in the background.
 * A rejected change puts the old value back and says so.
 *
 * By default, warn when a star cannot sync to other devices.
 */
export function useMessageFlags(client: MailxClient) {
  const queryClient = useQueryClient()

  const setFlag = useCallback(async (email: EmailSummary, flag: Flag, wanted: boolean) => {
    const field = FIELD[flag]
    const before = email[field]
    if (before === wanted) return
    const initialPages = pendingFirstPages(queryClient, flag)
    patchEverywhere(queryClient, email.id, (item) => ({ ...item, [field]: wanted, pendingChanges: true }))
    try {
      const outcome = await client.setFlag(email.id, flag, wanted)
      if (outcome === 'localOnly') {
        patchEverywhere(queryClient, email.id, (item) => ({ ...item, pendingChanges: false }))
        if (flag === 'starred' && wanted && showLocalStarNotice(queryClient)) {
          toast.info(t(LOCAL_STAR_TITLE), { description: t(LOCAL_STAR_BODY), timeout: 9000 })
        }
      }
    } catch (error) {
      patchEverywhere(queryClient, email.id, (item) => ({ ...item, [field]: before, pendingChanges: false }))
      toast.error(flag === 'read' ? t('mail:changeReadFailed') : t('mail:changeStarFailed'), { description: errorText(error) })
    } finally {
      refreshReadCounts(queryClient, flag, initialPages)
    }
  }, [client, queryClient])

  /**
   * The same change for the list selection, in one call. Every row shows the new
   * value at once; a message the host could not change gets its old value back
   * and stays selected. One toast reports the batch (no undo), carrying the
   * local-star notice when some stars stay on this device.
   */
  const setFlags = useCallback(async (items: SelectedEmail[], flag: Flag, wanted: boolean, settle: BatchSettle) => {
    const field = FIELD[flag]
    const local = items.filter((item) => item.localOnly).map((item) => item.id)
    const targets = items.filter((item) => !item.localOnly).slice(0, SELECTION_LIMIT)
    const left = items.filter((item) => !item.localOnly).slice(SELECTION_LIMIT).map((item) => item.id)
    const changing = targets.filter((item) => item[field] !== wanted)
    const initialPages = pendingFirstPages(queryClient, flag)
    const applyPatch: SummaryPatch = (row) => ({ ...row, [field]: wanted, pendingChanges: true })
    patchManyEverywhere(queryClient, new Map(changing.map((item) => [item.id, applyPatch])))
    const before = new Map(changing.map((item) => [item.id, item[field]]))
    const restore = (ids: string[]) => {
      const patches = new Map<string, SummaryPatch>()
      for (const id of ids) {
        if (before.has(id)) {
          const previous = before.get(id)!
          patches.set(id, (row) => ({ ...row, [field]: previous, pendingChanges: false }))
        }
      }
      patchManyEverywhere(queryClient, patches)
    }
    const failedTitle = flag === 'read' ? t('mail:changeReadFailed') : t('mail:changeStarFailed')
    if (targets.length === 0) {
      toast.error(failedTitle)
      settle({ done: [], failed: items.map((item) => item.id) })
      return
    }
    let outcome
    try {
      outcome = await client.setFlags(targets.map((item) => item.id), flag, wanted)
    } catch (error) {
      restore(changing.map((item) => item.id))
      refreshReadCounts(queryClient, flag, initialPages)
      toast.error(failedTitle, { description: errorText(error) })
      settle({ done: [], failed: items.map((item) => item.id) })
      return
    }
    const failedIds = outcome.results.filter((result) => result.outcome === 'failed').map((result) => result.emailId)
    restore(failedIds)
    const localStars = outcome.results.filter((result) => result.outcome === 'localOnly')
    // Not pending: a local-only star is final.
    if (localStars.length > 0) {
      const clearPending: SummaryPatch = (row) => ({ ...row, pendingChanges: false })
      patchManyEverywhere(queryClient, new Map(localStars.map((result) => [result.emailId, clearPending])))
    }
    refreshReadCounts(queryClient, flag, initialPages)
    const failedSet = new Set(failedIds)
    const failed = [...failedIds, ...local, ...left]
    const done = targets.map((item) => item.id).filter((id) => !failedSet.has(id))
    const title = failed.length > 0
      ? t('mail:batchFlagPartial', { count: done.length, failed: failed.length })
      : t(flag === 'read' ? (wanted ? 'mail:batchMarkedRead' : 'mail:batchMarkedUnread') : (wanted ? 'mail:batchStarred' : 'mail:batchUnstarred'), { count: done.length })
    const localNotice = flag === 'starred' && wanted && localStars.length > 0 && showLocalStarNotice(queryClient)
    toast.info(title, localNotice ? { description: t(LOCAL_STAR_BODY), timeout: 9000 } : undefined)
    settle({ done, failed })
  }, [client, queryClient])

  // A write-back round that confirmed something clears the "waiting" markers and
  // may carry stars that turned out to be local-only.
  useEffect(() => client.onFlagWriteBack((written) => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    // The open message holds its own copy of "waiting"; re-read it as well.
    void queryClient.invalidateQueries({ queryKey: mailKeys.all, predicate: isEmailDetail })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    if (written.localOnlyStars > 0 && showLocalStarNotice(queryClient)) {
      toast.info(t(LOCAL_STAR_TITLE), { description: t(LOCAL_STAR_BODY), timeout: 9000 })
    }
  }), [client, queryClient])

  return { setFlag, setFlags }
}

/**
 * Marks the open message read, once per opening. It waits until the message is
 * actually shown (detail loaded, tab visible) and the preference has loaded so
 * a quick pass through the list with the arrow keys or an in-flight settings
 * read does not mark messages unexpectedly, and it never touches a message that
 * is already read, whose change is still waiting, or that was already decided
 * for this opening.
 */
export function useMarkOpenedAsRead(
  email: EmailSummary | null | undefined,
  shown: boolean,
  onFlag: (email: EmailSummary, flag: 'read', wanted: boolean) => void,
  delayMs = 0,
  enabled: boolean | null = true,
) {
  const id = email?.id
  const unread = email ? !email.isRead : false
  const waiting = email?.pendingChanges ?? false
  const latestEmailRef = useRef(email)
  const onFlagRef = useRef(onFlag)
  useLayoutEffect(() => {
    latestEmailRef.current = email
    onFlagRef.current = onFlag
  })
  const decidedIdRef = useRef<string | undefined>(undefined)
  useEffect(() => {
    if (!id) {
      decidedIdRef.current = undefined
      return
    }
    if (decidedIdRef.current !== id) decidedIdRef.current = undefined
    if (!shown || enabled === null) return
    if (decidedIdRef.current === id) return
    if (!enabled || !unread || waiting) {
      decidedIdRef.current = id
      return
    }
    const timer = setTimeout(() => {
      decidedIdRef.current = id
      const current = latestEmailRef.current
      if (current && current.id === id && !current.isRead) {
        onFlagRef.current(current, 'read', true)
      }
    }, Math.max(0, delayMs))
    return () => clearTimeout(timer)
    // Intentionally omit `waiting` so starring during a delayed countdown does not cancel auto-read.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id, shown, enabled, delayMs, unread])
}
