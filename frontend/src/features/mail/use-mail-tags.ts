import { useCallback, useMemo } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  CreateMailTagRequest,
  MailTag,
  SetEmailTagsRequest,
  UpdateMailTagRequest,
} from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys, tagKeys } from '@/lib/query-client'

/** Local user mail tags catalog and mutations shared by sidebar, list, reader and settings. */
export function useMailTags(client: MailxClient, enabled = true, accountIds: string[] | null = null) {
  const queryClient = useQueryClient()

  const query = useQuery({
    queryKey: accountIds === null ? tagKeys.list() : [...tagKeys.list(), accountIds],
    queryFn: () => accountIds === null ? client.listMailTags() : client.listMailTags(accountIds),
    enabled,
  })

  const invalidateMailAndTags = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: tagKeys.all })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({
      queryKey: mailKeys.all,
      predicate: (item) => item.queryKey[1] === 'email',
    })
  }, [queryClient])

  const createMutation = useMutation({
    mutationFn: (request: CreateMailTagRequest) => client.createMailTag(request),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
    },
  })

  const updateMutation = useMutation({
    mutationFn: (request: UpdateMailTagRequest) => client.updateMailTag(request),
    onSuccess: () => {
      invalidateMailAndTags()
    },
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => client.deleteMailTag(id),
    onSuccess: () => {
      invalidateMailAndTags()
    },
  })

  const reorderMutation = useMutation({
    mutationFn: (tagIds: string[]) => client.reorderMailTags(tagIds),
    onSuccess: (next) => {
      queryClient.setQueryData(tagKeys.list(), next)
    },
  })

  const setEmailTagsMutation = useMutation({
    mutationFn: ({ request, partial = false }: { request: SetEmailTagsRequest; partial?: boolean }) =>
      client.setEmailTags(request, partial),
    onSuccess: () => {
      invalidateMailAndTags()
    },
  })

  const tags = useMemo(() => query.data ?? [], [query.data])
  const tagsById = useMemo(() => {
    const map = new Map<string, MailTag>()
    for (const tag of tags) map.set(tag.id, tag)
    return map
  }, [tags])

  const createTag = useCallback(
    async (request: CreateMailTagRequest) => {
      try {
        return await createMutation.mutateAsync(request)
      } catch (error) {
        toast.error(t('mail:tagSaveFailed'), { description: errorText(error) })
        throw error
      }
    },
    [createMutation],
  )

  const updateTag = useCallback(
    async (request: UpdateMailTagRequest) => {
      try {
        return await updateMutation.mutateAsync(request)
      } catch (error) {
        toast.error(t('mail:tagSaveFailed'), { description: errorText(error) })
        throw error
      }
    },
    [updateMutation],
  )

  const deleteTag = useCallback(
    async (id: string) => {
      try {
        await deleteMutation.mutateAsync(id)
      } catch (error) {
        toast.error(t('mail:tagDeleteFailed'), { description: errorText(error) })
        throw error
      }
    },
    [deleteMutation],
  )

  const reorderTags = useCallback(
    async (tagIds: string[]) => {
      try {
        return await reorderMutation.mutateAsync(tagIds)
      } catch (error) {
        toast.error(t('mail:tagSaveFailed'), { description: errorText(error) })
        throw error
      }
    },
    [reorderMutation],
  )

  const setEmailTags = useCallback(
    async (request: SetEmailTagsRequest, partial = false) => {
      try {
        return await setEmailTagsMutation.mutateAsync({ request, partial })
      } catch (error) {
        toast.error(t('mail:tagApplyFailed'), { description: errorText(error) })
        throw error
      }
    },
    [setEmailTagsMutation],
  )

  return {
    tags,
    tagsById,
    isPending: query.isPending,
    isError: query.isError,
    error: query.error,
    refetch: query.refetch,
    busy:
      createMutation.isPending
      || updateMutation.isPending
      || deleteMutation.isPending
      || reorderMutation.isPending
      || setEmailTagsMutation.isPending,
    createTag,
    updateTag,
    deleteTag,
    reorderTags,
    setEmailTags,
  }
}

export type MailTagsController = ReturnType<typeof useMailTags>
