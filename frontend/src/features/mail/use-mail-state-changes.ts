import { useEffect } from 'react'
import { useQueryClient, type QueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailStateChanged } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, contactKeys, mailKeys, ruleKeys, tagKeys, verificationCodeKeys } from '@/lib/query-client'
import { takeLocalFlagEcho } from './mail-change-echo'

/** Quiet window that folds a burst of committed changes into one invalidation round. */
export const MAIL_STATE_CHANGE_BATCH_MS = 80

/**
 * Invalidates every cache family the given committed changes can touch.
 *
 * A flag change this window made itself is already written into every cached list,
 * opened detail and conversation by `useMessageFlags`; its echo only refreshes the
 * small count-style caches (tree, overviews, reminders, categories, tags, rules and
 * recognized codes) instead of re-reading every loaded list page.
 */
export function invalidateMailStateChanges(queryClient: QueryClient, changes: readonly MailStateChanged[]): void {
  let full = false
  let senderRule = false
  const verification: MailStateChanged[] = []
  const echoed: MailStateChanged[] = []

  for (const change of changes) {
    if (change.kind === 'rules' && change.changedCount === 0) {
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
      continue
    }
    if (change.kind === 'actionItems') {
      void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
      void queryClient.invalidateQueries({
        queryKey: mailKeys.all,
        predicate: (query) => query.queryKey[1] === 'email',
      })
      continue
    }
    verification.push(change)
    if (change.kind === 'flags' && change.source === 'user'
      && takeLocalFlagEcho(change.emailIds, change.changedCount)) {
      echoed.push(change)
      continue
    }
    full = true
    if (change.kind === 'senderRule') senderRule = true
  }

  if (full) {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
    void queryClient.invalidateQueries({ queryKey: tagKeys.all })
    void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
    // A shared Message-ID can affect more rows than fit in the event's ID
    // sample; always refresh cached details as well as lists and counts.
    void queryClient.invalidateQueries({
      queryKey: mailKeys.all,
      predicate: (query) => query.queryKey[1] === 'email',
    })
  } else if (echoed.length > 0) {
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
    void queryClient.invalidateQueries({ queryKey: tagKeys.all })
    void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
  }

  // The browser has no verification-code event of its own, so a changed
  // message drops the code recognized for it. A sampled ID list cannot say
  // which rows changed, so an incomplete sample refreshes them all.
  for (const change of verification) {
    const sampled = change.emailIds.length >= change.changedCount
    void queryClient.invalidateQueries({
      queryKey: verificationCodeKeys.all,
      predicate: (query) => !sampled || change.emailIds.includes(String(query.queryKey[1])),
    })
  }
  if (senderRule) {
    void queryClient.invalidateQueries({ queryKey: contactKeys.senderRules() })
  }
}

/** Agent writes and UI writes share the same committed local state events. */
export function useMailStateChanges(client: MailxClient) {
  const queryClient = useQueryClient()

  useEffect(() => {
    let pending: MailStateChanged[] = []
    let timer: ReturnType<typeof setTimeout> | undefined
    const flush = () => {
      timer = undefined
      const batch = pending
      pending = []
      if (batch.length > 0) invalidateMailStateChanges(queryClient, batch)
    }
    const stop = client.onMailStateChanged((change) => {
      // A sync round or a batch action can commit several changes back to back;
      // their invalidations run together once, after the burst settles.
      pending.push(change)
      if (timer === undefined) timer = setTimeout(flush, MAIL_STATE_CHANGE_BATCH_MS)

      // UI actions already show their own notice. Only actual agent archive / set-aside
      // changes need another explanation for messages leaving the current list.
      if (change.source === 'user' || change.changedCount === 0) return
      const undoToken = change.undoToken
      if (change.kind === 'archive' || change.kind === 'unarchive') {
        toast.info(t(change.kind === 'archive' ? 'mail:agentArchived' : 'mail:agentUnarchived', {
          source: change.source === 'mcp' ? 'MCP' : 'AI',
          count: change.changedCount,
        }), {
          timeout: 9000,
          action: undoToken ? {
            label: t('mail:undo'),
            onClick: () => void client.undoArchive(undoToken).catch((error: unknown) => {
              toast.error(t('mail:undoArchiveFailed'), { description: errorText(error) })
            }),
          } : undefined,
        })
        return
      }
      if (change.kind === 'setAside' || change.kind === 'unsetAside') {
        toast.info(t(change.kind === 'setAside' ? 'mail:agentSetAside' : 'mail:agentUnsetAside', {
          source: change.source === 'mcp' ? 'MCP' : 'AI',
          count: change.changedCount,
        }), {
          timeout: 9000,
          action: undoToken ? {
            label: t('mail:undo'),
            onClick: () => void client.undoSetAside(undoToken).catch((error: unknown) => {
              toast.error(t('mail:undoSetAsideFailed'), { description: errorText(error) })
            }),
          } : undefined,
        })
      }
    })
    return () => {
      stop()
      if (timer !== undefined) clearTimeout(timer)
    }
  }, [client, queryClient])
}
