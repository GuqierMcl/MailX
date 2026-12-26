import { useCallback, useMemo } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  CreateMailCategoryRequest,
  ListMailCategoriesRequest,
  MailCategory,
  MailCategoryDef,
  RestoreEmailsCategoryRequest,
  SetEmailsCategoryRequest,
  UpdateMailCategoryRequest,
} from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, contactKeys, mailKeys } from '@/lib/query-client'
import { categoryDisplayName, defaultBuiltinCategories } from './category-utils'

const FALLBACK_CATEGORIES = defaultBuiltinCategories()

/** Built-in and custom mail categories catalog + mutations shared across workbench, Now page, search, and settings. */
export function useMailCategories(
  client: MailxClient,
  enabled = true,
  scope?: ListMailCategoriesRequest,
) {
  const queryClient = useQueryClient()
  const accountId = scope?.accountId ?? undefined
  const accountIds = scope?.accountIds ?? undefined

  const query = useQuery({
    queryKey: categoryKeys.list({ accountId, accountIds }),
    queryFn: () => client.listMailCategories(
      accountId !== undefined || accountIds !== undefined
        ? { ...(accountId !== undefined ? { accountId } : {}), ...(accountIds !== undefined ? { accountIds } : {}) }
        : undefined,
    ),
    enabled,
  })

  const invalidateMailAndCategories = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: contactKeys.senderRules() })
    void queryClient.invalidateQueries({
      queryKey: mailKeys.all,
      predicate: (item) => item.queryKey[1] === 'email',
    })
  }, [queryClient])

  const createMutation = useMutation({
    mutationFn: (request: CreateMailCategoryRequest) => client.createMailCategory(request),
    onSuccess: () => {
      invalidateMailAndCategories()
    },
  })

  const updateMutation = useMutation({
    mutationFn: (request: UpdateMailCategoryRequest) => client.updateMailCategory(request),
    onSuccess: () => {
      invalidateMailAndCategories()
    },
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => client.deleteMailCategory(id),
    onSuccess: () => {
      invalidateMailAndCategories()
    },
  })

  const reorderMutation = useMutation({
    mutationFn: (categoryIds: MailCategory[]) => client.reorderMailCategories(categoryIds),
    onSuccess: () => {
      invalidateMailAndCategories()
    },
  })

  const setEmailsCategoryMutation = useMutation({
    mutationFn: (request: SetEmailsCategoryRequest) => client.setEmailsCategory(request),
    onSuccess: () => {
      invalidateMailAndCategories()
    },
  })

  const restoreEmailsCategoryMutation = useMutation({
    mutationFn: (request: RestoreEmailsCategoryRequest) => client.restoreEmailsCategory(request),
    onSuccess: () => {
      invalidateMailAndCategories()
    },
  })

  const categories = useMemo(
    () => (query.data && query.data.length > 0 ? query.data : FALLBACK_CATEGORIES),
    [query.data],
  )
  const enabledCategories = useMemo(
    () => categories.filter((c) => c.enabled),
    [categories],
  )
  const foldedCategories = useMemo(
    () => categories.filter((c) => c.enabled && c.foldInFocused),
    [categories],
  )
  const categoriesById = useMemo(() => {
    const map = new Map<string, MailCategoryDef>()
    for (const cat of categories) map.set(cat.id, cat)
    return map
  }, [categories])

  const categoryLabel = useCallback(
    (cat: MailCategory | MailCategoryDef) => categoryDisplayName(cat, categoriesById),
    [categoriesById],
  )

  const createCategory = useCallback(
    async (request: CreateMailCategoryRequest) => {
      try {
        return await createMutation.mutateAsync(request)
      } catch (error) {
        toast.error(t('mail:categorySaveFailed'), { description: errorText(error) })
        throw error
      }
    },
    [createMutation],
  )

  const updateCategory = useCallback(
    async (request: UpdateMailCategoryRequest) => {
      try {
        return await updateMutation.mutateAsync(request)
      } catch (error) {
        toast.error(t('mail:categorySaveFailed'), { description: errorText(error) })
        throw error
      }
    },
    [updateMutation],
  )

  const deleteCategory = useCallback(
    async (id: string) => {
      try {
        await deleteMutation.mutateAsync(id)
      } catch (error) {
        toast.error(t('mail:categoryDeleteFailed'), { description: errorText(error) })
        throw error
      }
    },
    [deleteMutation],
  )

  const reorderCategories = useCallback(
    async (categoryIds: MailCategory[]) => {
      try {
        return await reorderMutation.mutateAsync(categoryIds)
      } catch (error) {
        toast.error(t('mail:categorySaveFailed'), { description: errorText(error) })
        throw error
      }
    },
    [reorderMutation],
  )

  const setEmailsCategory = useCallback(
    async (request: SetEmailsCategoryRequest) => {
      try {
        return await setEmailsCategoryMutation.mutateAsync(request)
      } catch (error) {
        toast.error(t('mail:categoryApplyFailed'), { description: errorText(error) })
        throw error
      }
    },
    [setEmailsCategoryMutation],
  )

  const restoreEmailsCategory = useCallback(
    async (request: RestoreEmailsCategoryRequest) => {
      try {
        await restoreEmailsCategoryMutation.mutateAsync(request)
      } catch (error) {
        toast.error(t('mail:categoryApplyFailed'), { description: errorText(error) })
        throw error
      }
    },
    [restoreEmailsCategoryMutation],
  )

  return {
    categories,
    enabledCategories,
    foldedCategories,
    categoriesById,
    categoryLabel,
    isPending: query.isPending,
    isError: query.isError,
    error: query.error,
    refetch: query.refetch,
    busy:
      createMutation.isPending
      || updateMutation.isPending
      || deleteMutation.isPending
      || reorderMutation.isPending
      || setEmailsCategoryMutation.isPending
      || restoreEmailsCategoryMutation.isPending,
    createCategory,
    updateCategory,
    deleteCategory,
    reorderCategories,
    setEmailsCategory,
    restoreEmailsCategory,
  }
}

export type MailCategoriesController = ReturnType<typeof useMailCategories>
