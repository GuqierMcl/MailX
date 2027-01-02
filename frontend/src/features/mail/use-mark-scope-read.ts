import { useCallback, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import type { MarkReadScope } from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, mailKeys, tagKeys } from '@/lib/query-client'

/** Known single-folder / single-account archived unread counts at or below this run immediately. */
export const MARK_SCOPE_READ_CONFIRM_THRESHOLD = 50

export type MarkReadTargetScope = MarkReadScope | { kind: 'accounts'; accountIds: string[] }

export type MarkScopeReadRequest = {
  scope: MarkReadTargetScope
  accountIds?: string[]
  /** Human-readable target label shown in the confirmation dialog. */
  label: string
  /** Known unread count for the target; ignored when `countsKnown` is false. */
  unreadCount: number
  countsKnown: boolean
  /** Always confirm for whole-account and cross-account unified scopes. */
  alwaysConfirm?: boolean
}

export function shouldConfirmMarkScopeRead(request: MarkScopeReadRequest): boolean {
  if (request.alwaysConfirm || request.scope.kind === 'accounts') return true
  if (!request.countsKnown) return true
  return request.unreadCount > MARK_SCOPE_READ_CONFIRM_THRESHOLD
}

export function useMarkScopeRead(client: MailxClient) {
  const queryClient = useQueryClient()
  const [pending, setPending] = useState<MarkScopeReadRequest | null>(null)
  const [busy, setBusy] = useState(false)
  const busyRef = useRef(false)

  const execute = useCallback(async (request: MarkScopeReadRequest) => {
    if (busyRef.current) return
    busyRef.current = true
    setBusy(true)
    let changedCount = 0
    let succeeded = false
    try {
      if (request.scope.kind === 'accounts') {
        const allowed = request.accountIds ? new Set(request.accountIds) : null
        const targets = request.scope.accountIds.filter((id) => !allowed || allowed.has(id))
        for (const accountId of targets) {
          const outcome = request.accountIds
            ? await client.markScopeRead({ kind: 'account', accountId }, request.accountIds)
            : await client.markScopeRead({ kind: 'account', accountId })
          changedCount += outcome.changedCount
        }
      } else {
        const outcome = request.accountIds
          ? await client.markScopeRead(request.scope, request.accountIds)
          : await client.markScopeRead(request.scope)
        changedCount = outcome.changedCount
      }
      succeeded = true
      if (changedCount > 0) {
        toast.success(t('mail:markedScopeRead', { count: changedCount }))
      } else {
        toast.info(t('mail:markedScopeReadNone'))
      }
    } catch (cause) {
      toast.error(t('mail:markScopeReadFailed'), { description: errorText(cause) })
    } finally {
      if (succeeded || changedCount > 0) {
        void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
        void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
        void queryClient.invalidateQueries({ queryKey: tagKeys.all })
      }
      busyRef.current = false
      setBusy(false)
      setPending(null)
    }
  }, [client, queryClient])

  const requestMarkScopeRead = useCallback((request: MarkScopeReadRequest) => {
    if (busyRef.current) return
    if (shouldConfirmMarkScopeRead(request)) {
      setPending(request)
      return
    }
    void execute(request)
  }, [execute])

  const cancel = useCallback(() => {
    if (!busyRef.current) setPending(null)
  }, [])

  const confirm = useCallback(() => {
    if (!pending) return
    void execute(pending)
  }, [execute, pending])

  return { requestMarkScopeRead, pending, busy, cancel, confirm }
}
