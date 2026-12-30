import { useIsMutating, useMutation, useQueryClient } from '@tanstack/react-query'
import { useOperation } from './use-operations'
import { request, settingsSnapshot, useExportKey, useExportSettings, type Config, type Folder, type Snapshot } from './api'

type Edit = { settings: Config } & (
  | { field: 'enabled' | 'independent'; value: boolean }
  | { field: 'folder'; value: Folder }
)

// The API accepts a complete revision. Only the field confirmed by this action can change.
export function useSaveSettings() {
  const cache = useQueryClient()
  const track = useOperation()
  const key = [...useExportKey(), 'settings']
  const busy = useIsMutating({ mutationKey: key }) > 0
  const save = useMutation({
    // Never queue a user confirmation for automatic replay after reconnect.
    mutationKey: key, networkMode: 'always', retry: false,
    mutationFn: (edit: Edit) => {
      const current = edit.settings
      const send = () => request<unknown>('settings', {
        revision: current.revision,
        enabled: edit.field === 'folder' || (edit.field === 'enabled' ? edit.value : current.enabled),
        independent: edit.field === 'independent' ? edit.value : current.independent,
        folder: edit.field === 'folder' ? edit.value.id : current.folder?.id ?? null,
      }, 'PATCH').then(settingsSnapshot)
      return edit.field === 'folder' ? track('changeDefault', send) : send()
    },
    onSuccess: async next => {
      await cache.cancelQueries({ queryKey: key })
      cache.setQueryData<Snapshot | null>(key, old =>
        old && old.settings.revision > next.settings.revision ? old : next)
    },
    onSettled: () => { void cache.invalidateQueries({ queryKey: key }) },
  })
  return { ...save, busy: busy || save.isPending }
}

// Keep the same mutation observer when navigating between overview and detail.
export function useExportControls() {
  return { query: useExportSettings(), save: useSaveSettings() }
}

export type ExportControls = ReturnType<typeof useExportControls>
