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
export function useContactAggregation(
  client: MailxClient,
  options?: { autoGroupSenders?: boolean },
) {
  const autoGroupSenders = Boolean(options?.autoGroupSenders)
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

  const addressesWithRules = useMemo(() => {
    const set = new Set<string>()
    for (const rule of rules.data ?? []) {
      const addr = rule.address.trim().toLowerCase()
      if (addr) set.add(addr)
    }
    return set
  }, [rules.data])

  const findMatchingRule = useCallback(
    (person: MailAddress): ContactAggregation | null => {
      const addr = person.address.trim().toLowerCase()
      if (!addr) return null
      const addressWide = rulesByKey.get(`${addr}\t`)
      if (addressWide) return addressWide.exempt ? null : addressWide
      const snKey = normalizeSenderNameKey(person.name)
      if (!snKey) return null
      const sub = rulesByKey.get(`${addr}\t${snKey}`) ?? null
      return sub && !sub.exempt ? sub : null
    },
    [rulesByKey],
  )

  const isAddressAggregated = useCallback(
    (target: string | MailAddress) => {
      if (typeof target === 'string') {
        const addr = target.trim().toLowerCase()
        if (!addr) return false
        const addressWide = rulesByKey.get(`${addr}\t`)
        if (addressWide) return !addressWide.exempt
        return autoGroupSenders && !addressesWithRules.has(addr)
      }
      if (findMatchingRule(target)) return true
      const addr = target.address.trim().toLowerCase()
      return Boolean(autoGroupSenders && addr && !addressesWithRules.has(addr))
    },
    [addressesWithRules, autoGroupSenders, findMatchingRule, rulesByKey],
  )

  const isAggregated = useCallback(
    (email: EmailSummary) => {
      if (email.senderGroup) return true
      if (findMatchingRule(email.from)) return true
      const addr = email.from.address.trim().toLowerCase()
      return Boolean(autoGroupSenders && addr && !addressesWithRules.has(addr))
    },
    [addressesWithRules, autoGroupSenders, findMatchingRule],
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
    appliedExempt: boolean,
    previous: SavedContactAggregation[],
    label: string,
  ) => {
    try {
      if (previous.length > 0) {
        for (const saved of previous) {
          if (saved.exempt) {
            await client.setContactAggregation(saved.address, false, {
              ...(saved.senderName ? { senderName: saved.senderName } : {}),
              exempt: true,
            })
          } else {
            await client.setContactAggregation(saved.address, true, {
              ...(saved.senderName ? { senderName: saved.senderName } : {}),
              ...(saved.customName ? { customName: saved.customName } : {}),
              groupBySubject: Boolean(saved.groupBySubject),
            })
            if (!saved.customName && appliedCustomName) {
              await client.renameContactAggregation(saved.address, null, saved.senderName ?? null)
            }
          }
        }
      } else if (appliedAggregated || appliedExempt) {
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
    const returnedToAutoGroup = appliedAggregated && previous.length === 0 && autoGroupSenders
    invalidate()
    toast.success(t(appliedAggregated && !returnedToAutoGroup ? 'mail:contactUngrouped' : 'mail:contactGrouped', { name: label }))
  }, [autoGroupSenders, client, invalidate])

  const applyRule = useCallback(async (
    address: string,
    aggregated: boolean,
    label: string,
    options?: { senderName?: string | null; customName?: string | null; groupBySubject?: boolean; exempt?: boolean },
  ) => {
    const senderName = options?.senderName?.trim() || null
    const customName = options?.customName?.trim() || null
    const exempt = Boolean(!aggregated && options?.exempt)
    const hasOptions = Boolean(senderName || customName || exempt) || options?.groupBySubject !== undefined
    const previous = await (hasOptions
      ? client.setContactAggregation(address, aggregated, {
          ...(senderName ? { senderName } : {}),
          ...(customName ? { customName } : {}),
          ...(options?.groupBySubject !== undefined ? { groupBySubject: options.groupBySubject } : {}),
          ...(exempt ? { exempt: true } : {}),
        })
      : client.setContactAggregation(address, aggregated))
    invalidate()
    const canUndo = aggregated || exempt || previous.length > 0
    toast.success(
      t(aggregated ? 'mail:contactGrouped' : 'mail:contactUngrouped', { name: label }),
      canUndo
        ? {
            action: {
              label: t('mail:undo'),
              onClick: () => void restoreRules(address, senderName, customName, aggregated, exempt, previous, label),
            },
          }
        : undefined,
    )
  }, [client, invalidate, restoreRules])

  const hasOtherActiveSubRules = useCallback(
    (address: string, excludingSenderName: string | null | undefined) => {
      const addr = address.trim().toLowerCase()
      const excludedKey = normalizeSenderNameKey(excludingSenderName)
      return (rules.data ?? []).some((rule) =>
        !rule.exempt
        && rule.address.trim().toLowerCase() === addr
        && normalizeSenderNameKey(rule.senderName) !== ''
        && normalizeSenderNameKey(rule.senderName) !== excludedKey,
      )
    },
    [rules.data],
  )

  const setAddressAggregated = useCallback((person: MailAddress, aggregate: boolean, chooseMode = false) => {
    const address = person.address.trim()
    if (!address) return
    const senderName = sanitizeIncomingSenderName(person.name)
    if (!aggregate) {
      const matched = findMatchingRule(person)
      const targetSenderName = matched?.senderName ?? null
      const label = matched ? effectiveRuleName(matched) : displayName(person)
      const exemptWholeAddress = autoGroupSenders && !(targetSenderName && hasOtherActiveSubRules(address, targetSenderName))
      void applyRule(address, false, label, {
        senderName: exemptWholeAddress ? null : targetSenderName,
        ...(exemptWholeAddress ? { exempt: true } : {}),
      }).catch((error) => {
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
  }, [applyRule, autoGroupSenders, client, findMatchingRule, hasOtherActiveSubRules])

  const setAggregated = useCallback((email: EmailSummary, aggregate: boolean) => {
    if (!aggregate && email.senderGroup) {
      const group = email.senderGroup
      const label = group.customName?.trim() || group.displayName?.trim() || displayName(email.from)
      const targetSenderName = group.senderName ?? null
      const exemptWholeAddress = autoGroupSenders && !(targetSenderName && hasOtherActiveSubRules(group.address, targetSenderName))
      void applyRule(group.address, false, label, {
        senderName: exemptWholeAddress ? null : targetSenderName,
        ...(exemptWholeAddress ? { exempt: true } : {}),
      }).catch((error) => {
        toast.error(t('mail:ungroupContactFailed'), { description: errorText(error) })
      })
      return
    }
    setAddressAggregated(email.from, aggregate, aggregate)
  }, [applyRule, autoGroupSenders, hasOtherActiveSubRules, setAddressAggregated])

  const setGroupBySubject = useCallback((target: EmailSummary | MailAddress, enabled: boolean) => {
    const group = 'from' in target ? target.senderGroup : null
    const person = 'from' in target ? target.from : target
    const rule = group
      ? rulesByKey.get(ruleKey(group.address, group.senderName))
      : findMatchingRule(person)
    const activeRule = rule && !rule.exempt ? rule : null
    const addr = person.address.trim().toLowerCase()
    const implicit = !activeRule && !group && autoGroupSenders && addr && !addressesWithRules.has(addr)
      ? { address: addr, senderName: null, customName: null }
      : null
    const current = activeRule ?? group ?? implicit
    if (!current) return
    const { address, senderName, customName } = current
    const label = activeRule ? effectiveRuleName(activeRule) : (group?.displayName || displayName(person))
    void applyRule(address, true, label, { senderName, customName, groupBySubject: enabled }).catch((error) => {
      toast.error(t('mail:groupContactFailed'), { description: errorText(error) })
    })
  }, [addressesWithRules, applyRule, autoGroupSenders, findMatchingRule, rulesByKey])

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
    const activeExisting = existing && !existing.exempt ? existing : undefined
    const fallbackDefault = activeExisting
      ? defaultRuleName(activeExisting)
      : (group.senderName?.trim() || (group.displayName && group.displayName !== group.customName ? group.displayName : null) || displayName(email.from))
    setRenameTarget({
      address: group.address,
      senderName: group.senderName ?? null,
      customName: group.customName ?? activeExisting?.customName ?? null,
      defaultName: fallbackDefault,
    })
  }, [rulesByKey])

  const submitRename = useCallback(async (customName: string | null) => {
    if (!renameTarget) return
    const existing = rulesByKey.get(ruleKey(renameTarget.address, renameTarget.senderName))
    if (autoGroupSenders && (!existing || existing.exempt)) {
      if (customName?.trim()) {
        await client.setContactAggregation(renameTarget.address, true, {
          ...(renameTarget.senderName ? { senderName: renameTarget.senderName } : {}),
          customName,
        })
      }
    } else {
      await client.renameContactAggregation(renameTarget.address, customName, renameTarget.senderName)
    }
    invalidate()
    toast.success(t(customName ? 'mail:contactRenamed' : 'mail:contactRenameReset'))
  }, [autoGroupSenders, client, invalidate, renameTarget, rulesByKey])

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
