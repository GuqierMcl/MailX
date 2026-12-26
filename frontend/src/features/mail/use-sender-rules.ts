import { useCallback, useMemo } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { toast } from '@/components/ui/toast'
import type { MailCategory, SenderRule, SenderRuleState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { categoryKeys, contactKeys, mailKeys, verificationCodeKeys } from '@/lib/query-client'

export function normalizeSenderAddress(address: string) {
  return address.trim().toLowerCase()
}

export function isSenderBlockedSafe(
  summary: { localOnly?: boolean; isBlocked?: boolean; from: { address: string } },
  actions?: { isBlocked?: (address: string) => boolean },
) {
  if (summary.localOnly) return false
  if (summary.isBlocked) return true
  try {
    return Boolean(actions?.isBlocked?.(summary.from.address))
  } catch {
    return false
  }
}

export function isExactSenderAddress(value: string) {
  const address = normalizeSenderAddress(value)
  // eslint-disable-next-line no-control-regex
  if (!address || address.length > 320 || /[\u0000-\u001f\u007f-\u009f\s*]/.test(address)) return false
  const parts = address.split('@')
  if (parts.length !== 2 || parts[0].length === 0) return false
  const domain = parts[1]
  return domain.includes('.') && !domain.startsWith('.') && !domain.endsWith('.') && !domain.includes('..')
}

export function useSenderRules(client: MailxClient) {
  const queryClient = useQueryClient()
  const query = useQuery({
    queryKey: contactKeys.senderRules(),
    queryFn: () => client.listSenderRules(),
  })

  const invalidateAll = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
    void queryClient.invalidateQueries({ queryKey: contactKeys.senderRules() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
    void queryClient.invalidateQueries({ queryKey: verificationCodeKeys.all })
  }, [queryClient])

  const rules = useMemo(() => query.data?.rules ?? [], [query.data?.rules])
  const ownAddresses = useMemo(() => query.data?.ownAddresses ?? [], [query.data?.ownAddresses])

  const priorityRules = useMemo<SenderRule[]>(
    () => rules.filter((rule) => rule.isPriority),
    [rules],
  )
  const blockedRules = useMemo<SenderRule[]>(
    () => rules.filter((rule) => rule.isBlocked),
    [rules],
  )
  const categorizedRules = useMemo<SenderRule[]>(
    () => rules.filter((rule) => !rule.isBlocked && (rule.categoryOverride != null || Boolean(rule.showInMainList))),
    [rules],
  )
  const ruleByAddress = useMemo(
    () => new Map(rules.map((rule) => [normalizeSenderAddress(rule.address), rule])),
    [rules],
  )
  const prioritySet = useMemo(
    () => new Set(priorityRules.map((rule) => normalizeSenderAddress(rule.address))),
    [priorityRules],
  )
  const blockedSet = useMemo(
    () => new Set(blockedRules.map((rule) => normalizeSenderAddress(rule.address))),
    [blockedRules],
  )
  const ownAddressSet = useMemo(
    () => new Set(ownAddresses.map(normalizeSenderAddress)),
    [ownAddresses],
  )

  const setRuleMutation = useMutation<
    SenderRuleState,
    unknown,
    {
      address: string
      isPriority: boolean
      isBlocked: boolean
      categoryOverride?: MailCategory | null
      showInMainList?: boolean
      clearMessageOverrides?: boolean
    }
  >({
    mutationFn: ({ address, isPriority, isBlocked, categoryOverride, showInMainList, clearMessageOverrides }) => {
      if (categoryOverride == null && !showInMainList && !clearMessageOverrides) {
        return client.setSenderRule(address, isPriority, isBlocked)
      }
      return client.setSenderRule(address, isPriority, isBlocked, {
        categoryOverride: categoryOverride ?? null,
        showInMainList: Boolean(showInMainList),
        ...(clearMessageOverrides ? { clearMessageOverrides: true } : {}),
      })
    },
    onSuccess: () => {
      invalidateAll()
    },
  })

  const { mutateAsync, isPending } = setRuleMutation

  const ruleOf = useCallback(
    (address: string | null | undefined) => (address ? ruleByAddress.get(normalizeSenderAddress(address)) : undefined),
    [ruleByAddress],
  )
  const isPriority = useCallback(
    (address: string | null | undefined) => Boolean(address && prioritySet.has(normalizeSenderAddress(address))),
    [prioritySet],
  )
  const isBlocked = useCallback(
    (address: string | null | undefined) => Boolean(address && blockedSet.has(normalizeSenderAddress(address))),
    [blockedSet],
  )
  const isOwnAddress = useCallback(
    (address: string | null | undefined) => Boolean(address && ownAddressSet.has(normalizeSenderAddress(address))),
    [ownAddressSet],
  )
  const categoryOverrideOf = useCallback(
    (address: string | null | undefined): MailCategory | null => ruleOf(address)?.categoryOverride ?? null,
    [ruleOf],
  )
  const effectiveCategoryOf = useCallback(
    (address: string | null | undefined, fallback: MailCategory = 'personal'): MailCategory => {
      const rule = ruleOf(address)
      return rule?.categoryOverride ?? rule?.detectedCategory ?? fallback
    },
    [ruleOf],
  )
  const isShownInMainList = useCallback(
    (address: string | null | undefined) => Boolean(ruleOf(address)?.showInMainList),
    [ruleOf],
  )

  const setPriority = useCallback(async (address: string, priority: boolean) => {
    const existing = ruleOf(address)
    try {
      await mutateAsync({
        address,
        isPriority: priority,
        isBlocked: priority ? false : isBlocked(address),
        categoryOverride: existing?.categoryOverride ?? null,
        showInMainList: Boolean(existing?.showInMainList),
      })
      return true
    } catch (error) {
      toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
      return false
    }
  }, [isBlocked, mutateAsync, ruleOf])

  const setCategoryOverride = useCallback(async (
    address: string,
    category: MailCategory | null,
    options?: { clearMessageOverrides?: boolean },
  ) => {
    const existing = ruleOf(address)
    try {
      await mutateAsync({
        address,
        isPriority: Boolean(existing?.isPriority),
        isBlocked: Boolean(existing?.isBlocked),
        categoryOverride: category,
        showInMainList: category === null || category === 'personal' ? false : Boolean(existing?.showInMainList),
        clearMessageOverrides: options?.clearMessageOverrides,
      })
      return true
    } catch (error) {
      toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
      return false
    }
  }, [mutateAsync, ruleOf])

  const setShowInMainList = useCallback(async (address: string, showInMainList: boolean) => {
    const existing = ruleOf(address)
    try {
      await mutateAsync({
        address,
        isPriority: Boolean(existing?.isPriority),
        isBlocked: Boolean(existing?.isBlocked),
        categoryOverride: existing?.categoryOverride ?? null,
        showInMainList,
      })
      return true
    } catch (error) {
      toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
      return false
    }
  }, [mutateAsync, ruleOf])

  const resetCategoryRule = useCallback(async (address: string) => {
    const existing = ruleOf(address)
    try {
      await mutateAsync({
        address,
        isPriority: Boolean(existing?.isPriority),
        isBlocked: Boolean(existing?.isBlocked),
        categoryOverride: null,
        showInMainList: false,
      })
      return true
    } catch (error) {
      toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
      return false
    }
  }, [mutateAsync, ruleOf])

  const blockSender = useCallback(async (
    address: string,
    options?: { label?: string; onBlocked?: (normalized: string) => void; silentToast?: boolean },
  ) => {
    const existing = ruleOf(address)
    try {
      const previous = await mutateAsync({
        address,
        isPriority: false,
        isBlocked: true,
        categoryOverride: existing?.categoryOverride ?? null,
        showInMainList: false,
      })
      const normalized = normalizeSenderAddress(address)
      options?.onBlocked?.(normalized)
      if (!options?.silentToast) {
        toast.info(t('mail:blockedSenderToast', { sender: options?.label?.trim() || address }), {
          action: {
            label: t('mail:undo'),
            onClick: () => {
              void mutateAsync({
                address,
                isPriority: previous.isPriority,
                isBlocked: previous.isBlocked,
                categoryOverride: previous.categoryOverride ?? null,
                showInMainList: Boolean(previous.showInMainList),
              }).catch((error) => {
                toast.error(t('mail:undoBlockFailed'), { description: errorText(error) })
              })
            },
          },
        })
      }
      return true
    } catch (error) {
      toast.error(t('mail:blockSenderFailed'), { description: errorText(error) })
      return false
    }
  }, [mutateAsync, ruleOf])

  const unblockSender = useCallback(async (address: string, options?: { silentToast?: boolean }) => {
    const existing = ruleOf(address)
    try {
      await mutateAsync({
        address,
        isPriority: false,
        isBlocked: false,
        categoryOverride: existing?.categoryOverride ?? null,
        showInMainList: Boolean(existing?.showInMainList),
      })
      if (!options?.silentToast) {
        toast.success(t('mail:unblockedSenderToast', { sender: address }))
      }
      return true
    } catch (error) {
      toast.error(t('mail:unblockSenderFailed'), { description: errorText(error) })
      return false
    }
  }, [mutateAsync, ruleOf])

  const unblockSenders = useCallback(async (addresses: readonly string[]) => {
    const unique = [...new Set(addresses.map(normalizeSenderAddress).filter(Boolean))]
    const unblocked = new Set<string>()
    const failed = new Set<string>()
    let firstError: unknown = null
    for (const address of unique) {
      const existing = ruleOf(address)
      const categoryOverride = existing?.categoryOverride ?? null
      const showInMainList = Boolean(existing?.showInMainList)
      try {
        if (categoryOverride == null && !showInMainList) {
          await client.setSenderRule(address, false, false)
        } else {
          await client.setSenderRule(address, false, false, { categoryOverride, showInMainList })
        }
        unblocked.add(address)
      } catch (error) {
        failed.add(address)
        firstError ??= error
      }
    }
    if (unblocked.size > 0) invalidateAll()
    if (failed.size === 0 && unblocked.size > 0) {
      toast.success(t('mail:unblockedSendersToast', { count: unblocked.size }))
    } else if (unblocked.size > 0 && failed.size > 0) {
      toast.info(t('mail:unblockSendersPartial', { count: unblocked.size, failed: failed.size }))
    } else if (failed.size > 0) {
      toast.error(t('mail:unblockSenderFailed'), { description: errorText(firstError) })
    }
    return { unblocked, failed }
  }, [client, invalidateAll, ruleOf])

  const refetch = query.refetch

  return useMemo(() => ({
    rules,
    priorityRules,
    blockedRules,
    categorizedRules,
    prioritySet,
    blockedSet,
    ownAddresses,
    ownAddressSet,
    priorityCount: priorityRules.length,
    blockedCount: blockedRules.length,
    categorizedCount: categorizedRules.length,
    isLoading: query.isLoading,
    isError: query.isError,
    error: query.error,
    refetch,
    isPending,
    ruleOf,
    isPriority,
    isBlocked,
    isOwnAddress,
    categoryOverrideOf,
    effectiveCategoryOf,
    isShownInMainList,
    setPriority,
    setCategoryOverride,
    setShowInMainList,
    resetCategoryRule,
    blockSender,
    unblockSender,
    unblockSenders,
    setRuleMutation,
  }), [
    blockedRules,
    blockedSet,
    categorizedRules,
    categoryOverrideOf,
    effectiveCategoryOf,
    isBlocked,
    isOwnAddress,
    isPending,
    isPriority,
    isShownInMainList,
    ownAddresses,
    ownAddressSet,
    priorityRules,
    prioritySet,
    query.error,
    query.isError,
    query.isLoading,
    refetch,
    resetCategoryRule,
    ruleOf,
    rules,
    setCategoryOverride,
    setPriority,
    setRuleMutation,
    setShowInMainList,
    blockSender,
    unblockSender,
    unblockSenders,
  ])
}
