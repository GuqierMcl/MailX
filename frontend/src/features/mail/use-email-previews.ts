import { useEffect } from 'react'
import { useQueryClient, type InfiniteData } from '@tanstack/react-query'
import type { EmailPage, EmailPreviewItem } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { giveUpPreview } from './preview-gave-up'

/**
 * Previews the core produced for rows near the viewport. `ready` and `failed`
 * are written into every cached list page, so no list is re-read; `missing`
 * means an attempt ended without a result and only makes the row stop
 * claiming to load, until it may be requested again.
 */
export function useEmailPreviews(client: MailxClient) {
  const queryClient = useQueryClient()
  useEffect(() => client.onEmailPreviews(({ items }) => {
    const resolved = new Map<string, EmailPreviewItem>()
    for (const item of items) {
      if (item.previewState === 'missing') giveUpPreview(item.emailId)
      else resolved.set(item.emailId, item)
    }
    if (resolved.size === 0) return
    // Record already-invalidated list queries so patching a preview never resets
    // their stale marker (e.g. an inactive category sub-view invalidated by sync).
    const invalidatedBefore = queryClient
      .getQueryCache()
      .findAll({ queryKey: mailKeys.emailLists() })
      .filter((query) => query.state.isInvalidated)
      .map((query) => query.queryKey)
    // Preview patches only touch lists that are on screen: patching every
    // cached list would clone pages nobody is looking at.
    queryClient.setQueriesData<InfiniteData<EmailPage>>({ queryKey: mailKeys.emailLists(), type: 'active' }, (data) => {
      if (!data) return data
      let changed = false
      const pages = data.pages.map((page) => {
        if (!page.items.some((row) => resolved.has(row.id))) return page
        changed = true
        return {
          ...page,
          items: page.items.map((row) => {
            const item = resolved.get(row.id)
            return item ? { ...row, preview: item.preview, previewState: item.previewState } : row
          }),
        }
      })
      return changed ? { ...data, pages } : data
    })
    for (const queryKey of invalidatedBefore) {
      if (queryClient.getQueryState(queryKey)?.isInvalidated === false) {
        void queryClient.invalidateQueries({ queryKey, exact: true, refetchType: 'none' })
      }
    }
  }), [client, queryClient])
  useEffect(() => client.onInboxBodiesCached?.((emailIds) => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    const cached = new Set(emailIds)
    void queryClient.invalidateQueries({
      queryKey: mailKeys.emailDetails(),
      predicate: ({ queryKey }) => {
        const id = mailKeys.emailIdFromDetailKey(queryKey)
        return id !== null && cached.has(id)
      },
    })
  }), [client, queryClient])
  useEffect(() => client.onOfflineDownload?.((progress) => {
    if (!progress.cachedEmailIds?.length) return
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    const cached = new Set(progress.cachedEmailIds)
    void queryClient.invalidateQueries({
      queryKey: mailKeys.emailDetails(),
      predicate: ({ queryKey }) => {
        const id = mailKeys.emailIdFromDetailKey(queryKey)
        return id !== null && cached.has(id)
      },
    })
  }), [client, queryClient])
  useEffect(() => client.onBodyDownloadProgress?.((event) => {
    if (!event.done || event.downloadedBytes === 0) return
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({
      queryKey: mailKeys.emailDetails(),
      predicate: ({ queryKey }) => mailKeys.emailIdFromDetailKey(queryKey) === event.emailId,
    })
  }), [client, queryClient])
}
