import { useCallback, useMemo, useState } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import type {
  ContactAggregation,
  ContactSenderPreview,
  EmailSummary,
  MailAddress,
  SavedContactAggregation,
} from '@/generated/accounts'
import { toast } from '@/components/ui/toast'
import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys, mailKeys } from '@/lib/query-client'
import type { ContactAggregationChoice } from './contact-aggregation-dialog'
import { displayName } from './format'

export type PendingAggregationPrompt = {
  address: string
  senderName: string | null
  preview: ContactSenderPreview
}

export type RenameAggregationTarget = {
  address: string
  senderName: string | null
  customName: string | null
  defaultName: string
}

function asciiLower(value: string): string {
  return value.replace(/[A-Z]/g, (ch) => ch.toLowerCase())
}

function normalizeSenderNameKey(raw: string | null | undefined): string {
  if (!raw) return ''
  return asciiLower(raw.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, ''))
}

function sanitizeIncomingSenderName(raw: string | null | undefined): string | null {
  if (!raw) return null
  const trimmed = raw.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '')
  // eslint-disable-next-line no-control-regex
  if (!trimmed || trimmed.length > 320 || /[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) return null
  return trimmed
}

export function ruleKey(address: string, senderName?: string | null): string {
  return `${address.trim().toLowerCase()}\t${normalizeSenderNameKey(senderName)}`
}

export function effectiveRuleName(rule: ContactAggregation): string {
  return rule.customName?.trim()
    || rule.displayName?.trim()
    || rule.senderName?.trim()
    || (rule.multiSenderAddress ? rule.address : rule.name?.trim())
    || rule.address
}

export function defaultRuleName(rule: Pick<ContactAggregation, 'address' | 'senderName' | 'name' | 'multiSenderAddress'>): string {
  if (rule.senderName?.trim()) return rule.senderName.trim()
  if (rule.multiSenderAddress) return rule.address
  return rule.name?.trim() || rule.address
}

/**
 * Which senders have their mail grouped, smart shared-address scope selection,
 * custom display name editing, and lossless single-step undo.
 */
export function useContactAggregation(client: MailxClient) {
  const queryClient = useQueryClient()
  const [scopePrompt, setScopePrompt] = useState<PendingAggregationPrompt | null>(null)
  const [renameTarget, setRenameTarget] = useState<RenameAggregationTarget | null>(null)

  const rules = useQuery({
    queryKey: contactKeys.aggregations(),
    queryFn: () => client.listContactAggregations(),
  })

  const rulesByKey = useMemo(() => {
    const map = new Map<string, ContactAggregation>()
    for (const rule of rules.data ?? []) {
      map.set(ruleKey(rule.address, rule.senderName), rule)
    }
    return map
  }, [rules.data])

  const findMatchingRule = useCallback(
    (person: MailAddress): ContactAggregation | null => {
      const addr = person.address.trim().toLowerCase()
      if (!addr) return null
      const addressWide = rulesByKey.get(`${addr}\t`)
      if (addressWide) return addressWide
      const snKey = normalizeSenderNameKey(person.name)
      if (!snKey) return null
      return rulesByKey.get(`${addr}\t${snKey}`) ?? null
    },
    [rulesByKey],
  )

  const isAddressAggregated = useCallback(
    (target: string | MailAddress) => {
      if (typeof target === 'string') {
        const addr = target.trim().toLowerCase()
        return Boolean(addr && rulesByKey.has(`${addr}\t`))
      }
      return Boolean(findMatchingRule(target))
    },
    [findMatchingRule, rulesByKey],
  )

  const isAggregated = useCallback(
    (email: EmailSummary) => Boolean(email.senderGroup || findMatchingRule(email.from)),
    [findMatchingRule],
  )

  const invalidate = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: contactKeys.aggregations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
  }, [queryClient])

  const restoreRules = useCallback(async (
    address: string,
    appliedSenderName: string | null,
    appliedCustomName: string | null,
    appliedAggregated: boolean,
    previous: SavedContactAggregation[],
    label: string,
  ) => {
    try {
      if (previous.length > 0) {
        for (const saved of previous) {
          await client.setContactAggregation(saved.address, true, {
            ...(saved.senderName ? { senderName: saved.senderName } : {}),
            ...(saved.customName ? { customName: saved.customName } : {}),
            groupBySubject: Boolean(saved.groupBySubject),
          })
          if (!saved.customName && appliedCustomName) {
            await client.renameContactAggregation(saved.address, null, saved.senderName ?? null)
          }
        }
      } else if (appliedAggregated) {
        await (appliedSenderName
          ? client.setContactAggregation(address, false, { senderName: appliedSenderName })
          : client.setContactAggregation(address, false))
      }
    } catch (error) {
      toast.error(
        t(appliedAggregated ? 'mail:ungroupContactFailed' : 'mail:groupContactFailed'),
        { description: errorText(error) },
      )
      return
    }
    invalidate()
    toast.success(t(appliedAggregated ? 'mail:contactUngrouped' : 'mail:contactGrouped', { name: label }))
  }, [client, invalidate])

  const applyRule = useCallback(async (
    address: string,
    aggregated: boolean,
    label: string,
    options?: { senderName?: string | null; customName?: string | null; groupBySubject?: boolean },
  ) => {
    const senderName = options?.senderName?.trim() || null
    const customName = options?.customName?.trim() || null
    const hasOptions = Boolean(senderName || customName) || options?.groupBySubject !== undefined
    const previous = await (hasOptions
      ? client.setContactAggregation(address, aggregated, {
          ...(senderName ? { senderName } : {}),
          ...(customName ? { customName } : {}),
          ...(options?.groupBySubject !== undefined ? { groupBySubject: options.groupBySubject } : {}),
        })
      : client.setContactAggregation(address, aggregated))
    invalidate()
    const canUndo = aggregated || previous.length > 0
    toast.success(
      t(aggregated ? 'mail:contactGrouped' : 'mail:contactUngrouped', { name: label }),
      canUndo
        ? {
            action: {
              label: t('mail:undo'),
              onClick: () => void restoreRules(address, senderName, customName, aggregated, previous, label),
            },
          }
        : undefined,
    )
  }, [client, invalidate, restoreRules])

  const setAddressAggregated = useCallback((person: MailAddress, aggregate: boolean, chooseMode = false) => {
    const address = person.address.trim()
    if (!address) return
    const senderName = sanitizeIncomingSenderName(person.name)
    if (!aggregate) {
      const matched = findMatchingRule(person)
      const targetSenderName = matched?.senderName ?? null
      const label = matched ? effectiveRuleName(matched) : displayName(person)
      void applyRule(address, false, label, { senderName: targetSenderName }).catch((error) => {
        toast.error(t('mail:ungroupContactFailed'), { description: errorText(error) })
      })
      return
    }
    void (async () => {
      try {
        const preview = await client.inspectContactAggregation(address, senderName)
        if (chooseMode || preview.isSharedAddress || preview.existingSubRuleCount > 0) {
          setScopePrompt({ address: preview.address, senderName, preview })
          return
        }
        await applyRule(address, true, displayName(person))
      } catch (error) {
        toast.error(t('mail:groupContactFailed'), { description: errorText(error) })
      }
    })()
  }, [applyRule, client, findMatchingRule])

  const setAggregated = useCallback((email: EmailSummary, aggregate: boolean) => {
    if (!aggregate && email.senderGroup) {
      const group = email.senderGroup
      const label = group.customName?.trim() || group.displayName?.trim() || displayName(email.from)
      void applyRule(group.address, false, label, { senderName: group.senderName ?? null }).catch((error) => {
        toast.error(t('mail:ungroupContactFailed'), { description: errorText(error) })
      })
      return
    }
    setAddressAggregated(email.from, aggregate, aggregate)
  }, [applyRule, setAddressAggregated])

  const setGroupBySubject = useCallback((target: EmailSummary | MailAddress, enabled: boolean) => {
    const group = 'from' in target ? target.senderGroup : null
    const person = 'from' in target ? target.from : target
    const rule = group
      ? rulesByKey.get(ruleKey(group.address, group.senderName))
      : findMatchingRule(person)
    const current = rule ?? group
    if (!current) return
    const { address, senderName, customName } = current
    const label = rule ? effectiveRuleName(rule) : (group?.displayName || displayName(person))
    void applyRule(address, true, label, { senderName, customName, groupBySubject: enabled }).catch((error) => {
      toast.error(t('mail:groupContactFailed'), { description: errorText(error) })
    })
  }, [applyRule, findMatchingRule, rulesByKey])

  const confirmScopePrompt = useCallback(async (choice: ContactAggregationChoice) => {
    if (!scopePrompt) return
    const { address, senderName, preview } = scopePrompt
    if (choice.scope === 'sender' && senderName) {
      await applyRule(address, true, senderName, { senderName, groupBySubject: choice.groupBySubject })
    } else {
      const defaultLabel = preview.distinctSenderCount >= 2 ? address : (senderName ?? address)
      const label = choice.customName?.trim() || defaultLabel
      await applyRule(address, true, label, { customName: choice.customName, groupBySubject: choice.groupBySubject })
    }
  }, [applyRule, scopePrompt])

  const openRenameForEmail = useCallback((email: EmailSummary) => {
    const group = email.senderGroup
    if (!group) return
    const existing = rulesByKey.get(ruleKey(group.address, group.senderName))
    const fallbackDefault = existing
      ? defaultRuleName(existing)
      : (group.senderName?.trim() || (group.displayName && group.displayName !== group.customName ? group.displayName : null) || displayName(email.from))
    setRenameTarget({
      address: group.address,
      senderName: group.senderName ?? null,
      customName: group.customName ?? existing?.customName ?? null,
      defaultName: fallbackDefault,
    })
  }, [rulesByKey])

  const submitRename = useCallback(async (customName: string | null) => {
    if (!renameTarget) return
    await client.renameContactAggregation(renameTarget.address, customName, renameTarget.senderName)
    invalidate()
    toast.success(t(customName ? 'mail:contactRenamed' : 'mail:contactRenameReset'))
  }, [client, invalidate, renameTarget])

  return {
    isAggregated,
    setAggregated,
    setGroupBySubject,
    isAddressAggregated,
    setAddressAggregated,
    findMatchingRule,
    scopePrompt,
    closeScopePrompt: () => setScopePrompt(null),
    confirmScopePrompt,
    renameTarget,
    closeRenameTarget: () => setRenameTarget(null),
    openRenameForEmail,
    submitRename,
  }
}
