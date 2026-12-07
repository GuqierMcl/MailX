import { useCallback, useMemo } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { toast } from '@/components/ui/toast'
import type { SenderRule, SenderRuleState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys, mailKeys, verificationCodeKeys } from '@/lib/query-client'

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
    void queryClient.invalidateQueries({ queryKey: contactKeys.senderRules() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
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
    { address: string; isPriority: boolean; isBlocked: boolean }
  >({
    mutationFn: ({ address, isPriority, isBlocked }) => client.setSenderRule(address, isPriority, isBlocked),
    onSuccess: () => {
      invalidateAll()
    },
  })

  const { mutateAsync, isPending } = setRuleMutation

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

  const setPriority = useCallback(async (address: string, priority: boolean) => {
    try {
      await mutateAsync({
        address,
        isPriority: priority,
        isBlocked: priority ? false : isBlocked(address),
      })
      return true
    } catch (error) {
      toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
      return false
    }
  }, [isBlocked, mutateAsync])

  const blockSender = useCallback(async (
    address: string,
    options?: { label?: string; onBlocked?: (normalized: string) => void; silentToast?: boolean },
  ) => {
    try {
      const previous = await mutateAsync({
        address,
        isPriority: false,
        isBlocked: true,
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
  }, [mutateAsync])

  const unblockSender = useCallback(async (address: string, options?: { silentToast?: boolean }) => {
    try {
      await mutateAsync({
        address,
        isPriority: false,
        isBlocked: false,
      })
      if (!options?.silentToast) {
        toast.success(t('mail:unblockedSenderToast', { sender: address }))
      }
      return true
    } catch (error) {
      toast.error(t('mail:unblockSenderFailed'), { description: errorText(error) })
      return false
    }
  }, [mutateAsync])

  const refetch = query.refetch

  return useMemo(() => ({
    rules,
    priorityRules,
    blockedRules,
    prioritySet,
    blockedSet,
    ownAddresses,
    ownAddressSet,
    priorityCount: priorityRules.length,
    blockedCount: blockedRules.length,
    isLoading: query.isLoading,
    isError: query.isError,
    error: query.error,
    refetch,
    isPending,
    isPriority,
    isBlocked,
    isOwnAddress,
    setPriority,
    blockSender,
    unblockSender,
    setRuleMutation,
  }), [
    blockedRules,
    blockedSet,
    isBlocked,
    isOwnAddress,
    isPending,
    isPriority,
    ownAddresses,
    ownAddressSet,
    priorityRules,
    prioritySet,
    query.error,
    query.isError,
    query.isLoading,
    refetch,
    rules,
    setPriority,
    setRuleMutation,
    blockSender,
    unblockSender,
  ])
}
