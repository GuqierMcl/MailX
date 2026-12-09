import { useCallback, useState } from 'react'
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query'
import { errorText } from '@/i18n/errors'
import type { AiConnectionState, AiModel, AiModelRef, AiState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys } from '@/lib/query-client'

/** Catalog from the local copy first; when it is out of date, a refresh swaps in quietly and a failed one is ignored. */
export function useAiCatalog(client: MailxClient, enabled = true) {
  const queryClient = useQueryClient()
  const catalog = useQuery({ queryKey: aiKeys.catalog(), queryFn: () => client.aiCatalog(false), enabled })
  const refresh = useQuery({
    queryKey: aiKeys.catalogRefresh(),
    queryFn: async () => {
      const fresh = await client.aiCatalog(true)
      queryClient.setQueryData(aiKeys.catalog(), fresh)
      return fresh
    },
    enabled: enabled && catalog.data?.stale === true,
    staleTime: 60_000,
  })
  return { data: catalog.data, isPending: catalog.isPending, refreshing: refresh.isFetching }
}

/** The model that translates mail: the chosen one, else the default, as long as its connection still exists. */
export function translationTarget(ai: AiState | undefined): { model: AiModelRef; connection: AiConnectionState } | null {
  const model = ai?.translationModel ?? ai?.defaultModel ?? null
  const connection = model ? ai?.connections.find((entry) => entry.id === model.connectionId) : undefined
  return model && connection ? { model, connection } : null
}

/** The AI settings, shared by the AI pane, the translation pane and the reader through one cache entry. */
export function useAiState(client: MailxClient, enabled = true) {
  return useQuery({ queryKey: aiKeys.state(), queryFn: () => client.aiState(), enabled })
}

export type ModelPickerConnection = Pick<AiConnectionState, 'id' | 'name' | 'providerId'> & {
  modelsUnsupported?: boolean
  // The first-connection wizard can reuse the result of its connection check.
  initialModels?: AiModel[] | null
}

export type PickerSource = 'local' | 'catalog'

/**
 * Instant local model list (`local`: custom models + cached `/models` + catalog fallback;
 * `catalog`: pure catalog presets) paired with an explicit, non-blocking live `/models` refresh.
 */
export function useModelGroups(client: MailxClient, connections: ModelPickerConnection[], source: PickerSource) {
  const queryClient = useQueryClient()
  const presets = source === 'catalog'
  const catalog = useAiCatalog(client, true)
  const [refreshingIds, setRefreshingIds] = useState<Record<string, boolean>>({})
  const [refreshErrors, setRefreshErrors] = useState<Record<string, string | null>>({})
  const [unsupportedIds, setUnsupportedIds] = useState<Record<string, boolean>>({})

  const catalogVersion = catalog.data?.updatedAt ?? null
  const lists = useQueries({
    queries: connections.map((connection) => ({
      queryKey: aiKeys.models(connection.id, source, catalogVersion),
      queryFn: () => client.aiListModels(connection.id, source),
      enabled: !presets || !catalog.isPending,
      initialData: !presets && connection.initialModels !== undefined ? connection.initialModels : undefined,
      staleTime: presets || connection.initialModels !== undefined ? Infinity : 0,
      gcTime: 0,
    })),
  })

  const refreshLive = useCallback(async (targetIds?: string[]) => {
    const targets = targetIds
      ? connections.filter((c) => targetIds.includes(c.id))
      : connections
    if (targets.length === 0) return
    setRefreshingIds((prev) => {
      const next = { ...prev }
      for (const c of targets) next[c.id] = true
      return next
    })
    setRefreshErrors((prev) => {
      const next = { ...prev }
      for (const c of targets) next[c.id] = null
      return next
    })
    await Promise.allSettled(
      targets.map(async (connection) => {
        try {
          const live = await client.aiListModels(connection.id, 'provider')
          if (live === null) {
            setUnsupportedIds((prev) => ({ ...prev, [connection.id]: true }))
          } else {
            setUnsupportedIds((prev) => ({ ...prev, [connection.id]: false }))
            queryClient.setQueryData(aiKeys.models(connection.id, 'local', catalogVersion), live)
          }
          void queryClient.invalidateQueries({ queryKey: aiKeys.state() })
        } catch (error: unknown) {
          setRefreshErrors((prev) => ({ ...prev, [connection.id]: errorText(error) }))
        } finally {
          setRefreshingIds((prev) => ({ ...prev, [connection.id]: false }))
        }
      }),
    )
  }, [catalogVersion, client, connections, queryClient])

  const refreshingAny = Object.values(refreshingIds).some(Boolean)

  const groups = connections.map((connection, index) => {
    const list = lists[index]
    const liveUnsupported = unsupportedIds[connection.id] ?? connection.modelsUnsupported ?? false
    return {
      connection,
      models: list.data,
      loading: list.isPending || (presets && catalog.refreshing && list.data?.length === 0),
      refreshing: Boolean(refreshingIds[connection.id]),
      failure: refreshErrors[connection.id] ?? (list.isError ? errorText(list.error) : null),
      unsupported: liveUnsupported,
    }
  })

  return { groups, refreshLive, refreshingAny }
}
