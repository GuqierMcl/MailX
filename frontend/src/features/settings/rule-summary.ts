import type { MailCategoryDef, MailRule, MailRuleCondition, MailRuleTextOp, MailTag } from '@/generated/accounts'
import { categoryDisplayName } from '@/features/mail/category-utils'
import { t } from '@/i18n'

/** Concise localized summary of one header-based rule condition. */
export function summarizeRuleCondition(cond: MailRuleCondition): string {
  if (cond.field === 'attachment') {
    return cond.hasAttachment
      ? t('settings:mailRulesSummaryHasAttachment')
      : t('settings:mailRulesSummaryNoAttachment')
  }
  const fieldLabel: Record<'from' | 'recipient' | 'subject', string> = {
    from: t('settings:mailRulesFieldFrom'),
    recipient: t('settings:mailRulesFieldRecipient'),
    subject: t('settings:mailRulesFieldSubject'),
  }
  const opLabel: Record<MailRuleTextOp, string> = {
    contains: t('settings:mailRulesOpContains'),
    notContains: t('settings:mailRulesOpNotContains'),
    equals: t('settings:mailRulesOpEquals'),
    domainEquals: t('settings:mailRulesOpDomainEquals'),
    startsWith: t('settings:mailRulesOpStartsWith'),
    endsWith: t('settings:mailRulesOpEndsWith'),
  }
  return `${fieldLabel[cond.field]} ${opLabel[cond.op]} ${cond.values.join(' / ')}`
}

/** Joins all conditions of a rule according to its `all` / `any` match mode. */
export function summarizeRuleConditions(
  conditions: readonly MailRuleCondition[],
  matchMode: MailRule['matchMode'] = 'all',
): string {
  const glue = matchMode === 'all' ? ' · ' : ` ${t('settings:mailRulesOrWord')} `
  return conditions.map(summarizeRuleCondition).join(glue)
}

/** Concise localized summary list of all actions configured on a saved rule. */
export function summarizeRuleActions(
  rule: MailRule,
  tagsById: ReadonlyMap<string, MailTag>,
  categoriesById: ReadonlyMap<string, MailCategoryDef>,
): string[] {
  const parts: string[] = []
  const tagNames = rule.actions.tagIds
    .map((id) => tagsById.get(id)?.name)
    .filter((name): name is string => Boolean(name))
  if (tagNames.length > 0) {
    parts.push(t('settings:mailRulesSummaryTags', { names: tagNames.join(', ') }))
  }
  if (rule.actions.skipInbox) parts.push(t('settings:mailRulesActionSkipInbox'))
  if (rule.actions.moveToTrash) {
    parts.push(t('settings:mailRulesDispositionTrash'))
  } else if (rule.actions.moveToFolderId) {
    parts.push(t('settings:mailRulesSummaryMoveFolder'))
  }
  if (rule.actions.setCategory) {
    parts.push(t('settings:mailRulesSummaryCategory', {
      category: categoryDisplayName(rule.actions.setCategory, categoriesById),
    }))
  }
  if (rule.actions.markRead) parts.push(t('settings:mailRulesActionMarkRead'))
  if (rule.actions.markStarred) parts.push(t('settings:mailRulesActionMarkStarred'))
  if (rule.actions.muteNotification) parts.push(t('settings:mailRulesActionMuteNotification'))
  if (rule.stopProcessing) parts.push(t('settings:mailRulesSummaryStop'))
  return parts
}
