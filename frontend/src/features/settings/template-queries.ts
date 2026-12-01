import { useEffect } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import type { TemplatesState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { templateKeys } from '@/lib/query-client'

/** Reads templates and their defaults, staying synced across windows. */
export function useTemplates(client: MailxClient) {
  const queryClient = useQueryClient()
  useEffect(() => client.onTemplatesChanged((next) => {
    queryClient.setQueryData(templateKeys.state(), next)
  }), [client, queryClient])
  return useQuery({
    queryKey: templateKeys.state(),
    queryFn: () => client.listTemplates(),
  })
}

/** A template command that answers with the whole new state. */
export function useTemplateMutation<T>(command: (request: T) => Promise<TemplatesState>) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: command,
    onSuccess: (next: TemplatesState) => {
      queryClient.setQueryData(templateKeys.state(), next)
    },
  })
}
