import { QueryClient } from '@tanstack/react-query'
import { describe, expect, it, vi } from 'vitest'
import { mailKeys } from '@/lib/query-client'
import { MAX_CACHED_INACTIVE_LISTS, refreshEmailListFirstPage, trimInactiveEmailLists } from './mail-list-cache'

function seedLists(count: number) {
  const queryClient = new QueryClient()
  const query = { accountIds: null, limit: 100 } as never
  const keys = Array.from({ length: count }, (_, index) => mailKeys.emails(`s${index}`, query))
  keys.forEach((key, index) => {
    queryClient.setQueryData(key, { pages: [{ items: [], nextCursor: null }], pageParams: [null] })
    const entry = queryClient.getQueryCache().find({ queryKey: key, exact: true })!
    entry.state.dataUpdatedAt = 1_000 + index
  })
  return { queryClient, keys }
}

describe('trimInactiveEmailLists', () => {
  it('keeps the active list and the most recent inactive ones, dropping the rest', () => {
    const { queryClient, keys } = seedLists(MAX_CACHED_INACTIVE_LISTS + 4)
    trimInactiveEmailLists(queryClient, JSON.stringify(keys[0]))
    const remaining = queryClient.getQueryCache().findAll({ queryKey: mailKeys.emailLists() })
    const remainingKeys = remaining.map((entry) => JSON.stringify(entry.queryKey))
    expect(remaining).toHaveLength(MAX_CACHED_INACTIVE_LISTS + 1)
    expect(remainingKeys).toContain(JSON.stringify(keys[0]))
    expect(remainingKeys).not.toContain(JSON.stringify(keys[1]))
    expect(remainingKeys).not.toContain(JSON.stringify(keys[2]))
    expect(remainingKeys).toContain(JSON.stringify(keys.at(-1)))
  })

  it('leaves a short cache untouched and drops a list that still has an observer only when it is not active', () => {
    const { queryClient, keys } = seedLists(MAX_CACHED_INACTIVE_LISTS)
    trimInactiveEmailLists(queryClient, JSON.stringify(keys[0]))
    expect(queryClient.getQueryCache().findAll({ queryKey: mailKeys.emailLists() })).toHaveLength(MAX_CACHED_INACTIVE_LISTS)
  })
})

describe('refreshEmailListFirstPage', () => {
  const page = (index: number) => ({
    items: [{ id: `e${index}` } as never],
    nextCursor: `cursor-${index + 1}`,
    coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false },
  })
  const query = { accountIds: null, limit: 100 } as never

  function seedFivePages() {
    const queryClient = new QueryClient()
    const key = mailKeys.emails('s0', query)
    const pages = [0, 1, 2, 3, 4].map(page)
    queryClient.setQueryData(key, { pages, pageParams: [null, 'cursor-1', 'cursor-2', 'cursor-3', 'cursor-4'] })
    return { queryClient, key }
  }

  it('re-reads only the first page and keeps the loaded tail when the seam still lines up', async () => {
    const { queryClient, key } = seedFivePages()
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries')
    const fetchFirstPage = vi.fn(async () => ({ ...page(0), items: [{ id: 'fresh' } as never] }))
    const outcome = await refreshEmailListFirstPage(queryClient, key, fetchFirstPage)
    expect(outcome).toBe('first-page')
    expect(fetchFirstPage).toHaveBeenCalledTimes(1)
    expect(invalidate).not.toHaveBeenCalled()
    const data = queryClient.getQueryData<{ pages: { items: { id: string }[] }[]; pageParams: unknown[] }>(key)!
    expect(data.pages).toHaveLength(5)
    expect(data.pages[0].items[0].id).toBe('fresh')
    expect(data.pages[4].items[0].id).toBe('e4')
    expect(data.pageParams).toHaveLength(5)
  })

  it('falls back to a normal invalidation when the fresh page ends at a different cursor', async () => {
    const { queryClient, key } = seedFivePages()
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries').mockResolvedValue(undefined)
    const fetchFirstPage = vi.fn(async () => ({ ...page(0), nextCursor: 'cursor-1-shifted' }))
    const outcome = await refreshEmailListFirstPage(queryClient, key, fetchFirstPage)
    expect(outcome).toBe('invalidated')
    expect(invalidate).toHaveBeenCalledTimes(1)
  })

  it('keeps uncached and single-page lists on the existing refetch path', async () => {
    const queryClient = new QueryClient()
    const key = mailKeys.emails('s1', query)
    const fetchFirstPage = vi.fn()
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries').mockResolvedValue(undefined)
    // No cached page yet (or a first page still in flight): invalidate so the pending read is replaced.
    expect(await refreshEmailListFirstPage(queryClient, key, fetchFirstPage)).toBe('invalidated')
    expect(invalidate).toHaveBeenCalledTimes(1)
    queryClient.setQueryData(key, { pages: [page(0)], pageParams: [null] })
    expect(await refreshEmailListFirstPage(queryClient, key, fetchFirstPage)).toBe('invalidated')
    expect(invalidate).toHaveBeenCalledTimes(2)
    expect(fetchFirstPage).not.toHaveBeenCalled()
  })

  it('falls back to invalidation when reading the first page fails', async () => {
    const { queryClient, key } = seedFivePages()
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries').mockResolvedValue(undefined)
    const outcome = await refreshEmailListFirstPage(queryClient, key, async () => { throw new Error('offline') })
    expect(outcome).toBe('invalidated')
    expect(invalidate).toHaveBeenCalledTimes(1)
  })
})
