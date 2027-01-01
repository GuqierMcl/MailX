import type { InfiniteData, QueryClient } from '@tanstack/react-query'
import type { EmailPage } from '@/generated/accounts'
import { mailKeys } from '@/lib/query-client'

/** Inactive mailbox lists kept in cache on top of the one on screen. */
export const MAX_CACHED_INACTIVE_LISTS = 4

/**
 * Bounds the mailbox-list cache: every visit to a folder, filter or search
 * leaves its own infinite-query entry behind, each holding every page that was
 * scrolled. Keep the list on screen plus the few most recently updated ones and
 * drop the rest, so memory cannot grow without limit over a long session.
 */
export function trimInactiveEmailLists(
  queryClient: QueryClient,
  activeHash: string | null,
  keep = MAX_CACHED_INACTIVE_LISTS,
) {
  const stale = queryClient
    .getQueryCache()
    .findAll({ queryKey: mailKeys.emailLists() })
    .filter((query) => query.queryHash !== activeHash && query.getObserversCount() === 0)
    .sort((a, b) => (b.state.dataUpdatedAt ?? 0) - (a.state.dataUpdatedAt ?? 0))
  for (const query of stale.slice(keep)) {
    queryClient.removeQueries({ queryKey: query.queryKey, exact: true })
  }
}

export type FirstPageRefreshOutcome = 'skipped' | 'first-page' | 'invalidated'

/**
 * Refreshes a loaded mailbox list by re-reading its first page only.
 *
 * TanStack's own refetch of an infinite query re-reads every loaded page in a
 * row (five pages loaded = five listEmails calls per sync round). This asks
 * for page one instead and keeps the already-loaded tail pages:
 *
 * - Same seam: the fresh page ends where the cached second page starts
 *   (`nextCursor` equals the cached `pageParams[1]`), so the tail still lines
 *   up and is kept untouched — no extra calls, no scroll jump.
 * - Moved seam (new mail at the top, rows removed, re-sort): keeping the old
 *   tail would leave a gap between the fresh head and the old second page, so
 *   the list falls back to a normal invalidation and refetches all loaded pages.
 * - Read failure: also falls back to invalidation so the existing refetch-error
 *   toast keeps reporting it.
 *
 * Returns 'skipped' when there is no cached list to refresh, 'first-page' when
 * only page one was fetched and merged, 'invalidated' when the caller's normal
 * refetch path was triggered instead.
 */
export async function refreshEmailListFirstPage(
  queryClient: QueryClient,
  queryKey: readonly unknown[],
  fetchFirstPage: () => Promise<EmailPage>,
): Promise<FirstPageRefreshOutcome> {
  const query = queryClient.getQueryCache().find({ queryKey, exact: true })
  const cached = query?.state.data as InfiniteData<EmailPage> | undefined
  if (!cached || cached.pages.length === 0) {
    // Nothing cached yet, or a first page is still in flight: keep the old
    // refetch path so the pending read is replaced instead of left stale.
    await queryClient.invalidateQueries({ queryKey, exact: true })
    return 'invalidated'
  }
  if (cached.pages.length <= 1) {
    await queryClient.invalidateQueries({ queryKey, exact: true })
    return 'invalidated'
  }
  await queryClient.cancelQueries({ queryKey, exact: true })
  let first: EmailPage
  try {
    first = await fetchFirstPage()
  } catch {
    void queryClient.invalidateQueries({ queryKey, exact: true })
    return 'invalidated'
  }
  const current = queryClient.getQueryData<InfiniteData<EmailPage>>(queryKey)
  if (!current || current.pages.length === 0) return 'skipped'
  if (current.pages.length <= 1) {
    queryClient.setQueryData<InfiniteData<EmailPage>>(queryKey, { pages: [first], pageParams: [current.pageParams[0] ?? null] })
    return 'first-page'
  }
  if (first.nextCursor !== current.pageParams[1]) {
    // The top moved: keeping the cached tail would leave a gap under the fresh
    // head, so let the normal refetch rebuild every loaded page from scratch.
    void queryClient.invalidateQueries({ queryKey, exact: true })
    return 'invalidated'
  }
  queryClient.setQueryData<InfiniteData<EmailPage>>(queryKey, {
    pages: [first, ...current.pages.slice(1)],
    pageParams: current.pageParams,
  })
  return 'first-page'
}
