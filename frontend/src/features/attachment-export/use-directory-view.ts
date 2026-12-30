import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { type Folder, isFolder, checkedRequest, request, useExportKey } from './api'

type Favorite = Folder & { problem: string | null }
type Listing = { items: Folder[]; trail: Folder[]; hasMore: boolean }
export function useDirectoryView(current: Folder | null, active: boolean, mounted: boolean, problem?: string | null) {
  const key = useExportKey()
  const cache = useQueryClient()
  const [parent, setParent] = useState('')
  const [offset, page] = useState(0)
  const [name, search] = useState('')
  const favorites = useQuery({ queryKey: [...key, 'favorites'], enabled: active, gcTime: 0, retry: false,
    queryFn: ({ signal }) => checkedRequest<Favorite[]>('directories/favorites', { signal }, data =>
      Array.isArray(data) && data.every(dir => isFolder(dir) && (dir.problem === null || typeof dir.problem === 'string'))) })
  const dirs = useQuery({ queryKey: [...key, 'folders', parent, name, offset], enabled: active && mounted, gcTime: 0, retry: false,
    queryFn: ({ signal }) => checkedRequest<Listing>('directories?' + new URLSearchParams({ id: parent, name, offset: String(offset) }), { signal },
      data => Array.isArray(data.items) && data.items.every(isFolder) && Array.isArray(data.trail) && data.trail.every(isFolder) && typeof data.hasMore === 'boolean') })
  const favorite = useMutation({ networkMode: 'always', retry: false,
    mutationFn: ({ id, add }: { id: string; add: boolean }) => request('directories/' + id + '/favorite', undefined, add ? 'PUT' : 'DELETE'),
    onSuccess: () => cache.invalidateQueries({ queryKey: [...key, 'favorites'] }),
  })
  const saved = favorites.data ?? []
  const common = current ? [{ ...current, problem }, ...saved.filter(d => d.id !== current.id)] : saved
  function enter(id: string) { setParent(id); page(0); search('') }
  return { key, parent, offset, page, name, search, favorites, favorite, dirs, common, saved, enter }
}
