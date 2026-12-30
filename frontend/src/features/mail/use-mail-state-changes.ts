import { useEffect } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, contactKeys, mailKeys, ruleKeys, tagKeys, verificationCodeKeys } from '@/lib/query-client'

/** Agent writes and UI writes share the same committed local state events. */
export function useMailStateChanges(client: MailxClient) {
  const queryClient = useQueryClient()

  useEffect(() => client.onMailStateChanged((change) => {
    if (change.kind === 'rules' && change.changedCount === 0) {
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
      return
    }
    if (change.kind === 'actionItems') {
      void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
      void queryClient.invalidateQueries({
        queryKey: mailKeys.all,
        predicate: (query) => query.queryKey[1] === 'email',
      })
      return
    }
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
    // The browser has no verification-code event of its own, so a changed
    // message drops the code recognized for it. A sampled ID list cannot say
    // which rows changed, so an incomplete sample refreshes them all.
    const sampled = change.emailIds.length >= change.changedCount
    void queryClient.invalidateQueries({
      queryKey: verificationCodeKeys.all,
      predicate: (query) => !sampled || change.emailIds.includes(String(query.queryKey[1])),
    })
    if (change.kind === 'senderRule') {
      void queryClient.invalidateQueries({ queryKey: contactKeys.senderRules() })
    }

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
  }), [client, queryClient])
}
