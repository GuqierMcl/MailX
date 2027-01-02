import { useCallback } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  OneClickUnsubscribeOutcome,
  OneClickUnsubscribeRequest,
  SetSubscriptionStateRequest,
  SubscriptionCleanupAction,
  SubscriptionCleanupOutcome,
  SubscriptionSenderTarget,
  SubscriptionSummary,
} from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, mailKeys } from '@/lib/query-client'
import { forgetUserRemovals, removeAsUser } from './own-removals'
import { undoTimeout } from './use-delete-email'

export type SubscriptionScope = {
  accountId?: string | null
  accountIds?: readonly string[] | null
}

/** Bounded concurrency for batch RFC 8058 One-Click requests. */
export const BATCH_ONE_CLICK_CONCURRENCY = 3

/** Backend RPC limit per `cleanupSubscriptions` call. */
export const MAX_CLEANUP_TARGETS_PER_BATCH = 200

export function subscriptionKey(item: Pick<SubscriptionSenderTarget, 'accountId' | 'senderAddress'>): string {
  return `${item.accountId}:${item.senderAddress.trim().toLowerCase()}`
}

/** Queries aggregated subscriptions with `placeholderData` to avoid flicker on scope switches. */
export function useSubscriptionsQuery(
  client: MailxClient,
  scope: SubscriptionScope,
  enabled = true,
) {
  const accountId = scope.accountId ?? undefined
  const accountIds = scope.accountIds ? [...scope.accountIds] : undefined
  return useQuery({
    queryKey: mailKeys.subscriptions(scope),
    enabled,
    placeholderData: (prev) => prev,
    queryFn: () => client.listSubscriptions({
      ...(accountId ? { accountId } : {}),
      ...(accountIds ? { accountIds } : {}),
    }),
  })
}

export function invalidateAfterSubscriptionChange(queryClient: ReturnType<typeof useQueryClient>, includeMailLists = false) {
  void queryClient.invalidateQueries({ queryKey: mailKeys.subscriptionsAll() })
  void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
  void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
  if (includeMailLists) {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
  }
}

export function useSubscriptionActions(client: MailxClient) {
  const queryClient = useQueryClient()

  const refreshSubscriptions = useCallback((includeMailLists = false) => {
    invalidateAfterSubscriptionChange(queryClient, includeMailLists)
  }, [queryClient])

  const setSubscriptionState = useCallback(async (request: SetSubscriptionStateRequest) => {
    await client.setSubscriptionState(request)
    refreshSubscriptions(false)
  }, [client, refreshSubscriptions])

  const unsubscribeOneClick = useCallback(async (
    request: OneClickUnsubscribeRequest,
  ): Promise<OneClickUnsubscribeOutcome> => {
    const outcome = await client.unsubscribeOneClick(request)
    if (outcome.status === 'completed') {
      refreshSubscriptions(false)
    }
    return outcome
  }, [client, refreshSubscriptions])

  const cleanupSubscriptions = useCallback(async (
    targets: SubscriptionSenderTarget[],
    action: SubscriptionCleanupAction,
    options?: { silent?: boolean },
  ): Promise<SubscriptionCleanupOutcome | null> => {
    if (targets.length === 0) return null
    const seen = new Set<string>()
    const normalizedTargets: SubscriptionSenderTarget[] = []
    for (const target of targets) {
      const normalized = {
        accountId: target.accountId,
        senderAddress: target.senderAddress.trim().toLowerCase(),
      }
      const key = subscriptionKey(normalized)
      if (!seen.has(key)) {
        seen.add(key)
        normalizedTargets.push(normalized)
      }
    }
    const chunks: SubscriptionSenderTarget[][] = []
    for (let i = 0; i < normalizedTargets.length; i += MAX_CLEANUP_TARGETS_PER_BATCH) {
      chunks.push(normalizedTargets.slice(i, i + MAX_CLEANUP_TARGETS_PER_BATCH))
    }

    const archiveUndoTokens: string[] = []
    const deleteBatches: Array<{ batchId: string; undoUntil: string }> = []
    let outcome: SubscriptionCleanupOutcome
    let partialSucceeded = false

    const makeArchiveUndoAction = (tokens: string[]) => (
      tokens.length > 0
        ? {
            label: t('mail:undo'),
            onClick: () => {
              void Promise.allSettled(tokens.map((token) => client.undoArchive(token))).then((settled) => {
                refreshSubscriptions(true)
                const failed = settled.find((entry): entry is PromiseRejectedResult => entry.status === 'rejected')
                if (failed) {
                  toast.error(t('mail:undoArchiveFailed'), { description: errorText(failed.reason) })
                }
              })
            },
          }
        : undefined
    )

    const makeTrashUndoAction = (batchIds: string[]) => (
      batchIds.length > 0
        ? {
            label: t('mail:undo'),
            onClick: () => {
              void Promise.allSettled(batchIds.map((id) => client.undoDelete(id))).then((settled) => {
                if (settled.some((entry) => entry.status === 'fulfilled')) {
                  forgetUserRemovals(client)
                }
                refreshSubscriptions(true)
                const failed = settled.find((entry): entry is PromiseRejectedResult => entry.status === 'rejected')
                if (failed) {
                  toast.error(t('mail:undoDeleteFailed'), { description: errorText(failed.reason) })
                }
              })
            },
          }
        : undefined
    )

    try {
      const executeChunks = async (): Promise<SubscriptionCleanupOutcome> => {
        let totalChanged = 0
        let totalSkippedNoTrash = 0
        let lastArchiveToken: string | null = null
        let lastDeletion: SubscriptionCleanupOutcome['deletion'] = null
        for (const chunk of chunks) {
          const result = await client.cleanupSubscriptions({ targets: chunk, action })
          totalChanged += result.changedCount
          totalSkippedNoTrash += result.skippedNoTrashCount
          if (result.changedCount > 0) partialSucceeded = true
          if (result.archiveUndoToken) {
            archiveUndoTokens.push(result.archiveUndoToken)
            lastArchiveToken = result.archiveUndoToken
          }
          if (result.deletion?.batchId) {
            deleteBatches.push({ batchId: result.deletion.batchId, undoUntil: result.deletion.undoUntil })
            lastDeletion = result.deletion
          }
        }
        return {
          action,
          changedCount: totalChanged,
          skippedNoTrashCount: totalSkippedNoTrash,
          archiveUndoToken: lastArchiveToken,
          deletion: lastDeletion,
        }
      }

      if (action === 'trash') {
        const covers = (email: { id: string; folderId: string; accountId?: string; from?: { address: string } }) => {
          const sender = email.from?.address.trim().toLowerCase()
          if (!sender) return false
          return normalizedTargets.some((target) =>
            (!email.accountId || email.accountId === target.accountId) && sender === target.senderAddress,
          )
        }
        outcome = await removeAsUser(
          client,
          covers,
          executeChunks,
          (result) => result.changedCount > 0,
        )
      } else {
        outcome = await executeChunks()
      }
    } catch (error) {
      if (partialSucceeded) refreshSubscriptions(true)
      const partialUndoAction = action === 'archive'
        ? makeArchiveUndoAction([...archiveUndoTokens])
        : makeTrashUndoAction(deleteBatches.map((batch) => batch.batchId))
      toast.error(
        t(action === 'archive' ? 'mail:archiveFailed' : 'mail:deleteFailed'),
        {
          description: errorText(error),
          ...(partialUndoAction ? { action: partialUndoAction } : {}),
        },
      )
      return null
    }

    refreshSubscriptions(true)

    if (!options?.silent) {
      if (outcome.changedCount === 0) {
        if (outcome.skippedNoTrashCount > 0) {
          toast.info(t('mail:subscriptionCleanupSkippedNoTrash', { count: outcome.skippedNoTrashCount }))
        } else {
          toast.info(t('mail:subscriptionCleanupEmpty'))
        }
      } else if (action === 'archive') {
        toast.info(t('mail:batchArchived', { count: outcome.changedCount }), {
          action: makeArchiveUndoAction([...archiveUndoTokens]),
        })
      } else {
        const now = Date.now()
        const liveBatches = deleteBatches.filter((batch) => {
          const parsed = Date.parse(batch.undoUntil)
          return Number.isFinite(parsed) && parsed > now
        })
        const batchesForUndo = chunks.length > 1 && liveBatches.length > 0 ? liveBatches : deleteBatches
        const timeoutCandidates = (liveBatches.length > 0 ? liveBatches : deleteBatches)
          .map((batch) => undoTimeout(batch.undoUntil))
          .filter((ms) => ms > 0)
        const earliestTimeout = timeoutCandidates.length > 0 ? Math.min(...timeoutCandidates) : undefined
        const message = outcome.skippedNoTrashCount > 0
          ? t('mail:subscriptionCleanupTrashedWithSkipped', {
              count: outcome.changedCount,
              skipped: outcome.skippedNoTrashCount,
            })
          : t('mail:subscriptionCleanupTrashed', { count: outcome.changedCount })
        toast.info(message, {
          ...(earliestTimeout !== undefined ? { timeout: earliestTimeout } : {}),
          action: makeTrashUndoAction(batchesForUndo.map((batch) => batch.batchId)),
        })
      }
    }
    return outcome
  }, [client, refreshSubscriptions])

  return {
    setSubscriptionState,
    unsubscribeOneClick,
    cleanupSubscriptions,
    refreshSubscriptions,
  }
}

export type BatchOneClickResult = {
  item: SubscriptionSummary
  outcome: OneClickUnsubscribeOutcome | null
  error?: unknown
}

/**
 * Runs RFC 8058 One-Click requests for `items` with bounded concurrency (`<= 3`).
 * Never silently sends `mailto:` drafts or opens multiple browser tabs.
 */
export async function runBatchOneClick(
  items: SubscriptionSummary[],
  execute: (request: OneClickUnsubscribeRequest) => Promise<OneClickUnsubscribeOutcome>,
  onResult?: (result: BatchOneClickResult, completedCount: number, totalCount: number) => void,
  concurrency = BATCH_ONE_CLICK_CONCURRENCY,
  shouldStop?: () => boolean,
): Promise<BatchOneClickResult[]> {
  const results: BatchOneClickResult[] = []
  let nextIndex = 0
  let completed = 0
  const workers = Math.min(Math.max(1, concurrency), BATCH_ONE_CLICK_CONCURRENCY, items.length)

  async function worker() {
    while (nextIndex < items.length) {
      if (shouldStop?.()) break
      const index = nextIndex
      nextIndex += 1
      const item = items[index]!
      let entry: BatchOneClickResult
      try {
        const outcome = await execute({
          accountId: item.accountId,
          senderAddress: item.senderAddress,
          ...(item.unsubscribeEmailId ?? item.sampleEmailId
            ? { emailId: item.unsubscribeEmailId ?? item.sampleEmailId ?? undefined }
            : {}),
        })
        entry = { item, outcome }
      } catch (error) {
        entry = { item, outcome: null, error }
      }
      if (shouldStop?.()) break
      results[index] = entry
      completed += 1
      onResult?.(entry, completed, items.length)
    }
  }

  await Promise.all(Array.from({ length: workers }, () => worker()))
  return results.filter((entry): entry is BatchOneClickResult => Boolean(entry))
}
