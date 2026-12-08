import type { CSSProperties } from 'react'
import { ACCOUNT_COLORS } from '@/features/accounts/account-color'
import type { MailTag } from '@/generated/accounts'
import { t } from '@/i18n'

/** Starter workflow tag suggestions offered when the user has not created any tags yet. */
export const TAG_STARTER_PRESETS = [
  { key: 'toReply', color: '#d97706', get name() { return t('mail:tagStarterToReply') } },
  { key: 'toDo', color: '#2563eb', get name() { return t('mail:tagStarterToDo') } },
  { key: 'followUp', color: '#7c3aed', get name() { return t('mail:tagStarterFollowUp') } },
] as const

export const TAG_COLORS = ACCOUNT_COLORS

/** Picks the first unused preset color; cycles once all 8 are taken. */
export function nextTagColor(tags: Pick<MailTag, 'color'>[]): string {
  const used = new Set(tags.map((tag) => tag.color.toLowerCase()))
  return (TAG_COLORS.find((preset) => !used.has(preset.value)) ?? TAG_COLORS[tags.length % TAG_COLORS.length]).value
}

export function tagColorStyle(color: string): CSSProperties {
  return { '--tag-color': color } as CSSProperties
}

export function resolveOrderedTags(tagIds: readonly string[] | undefined, tagsById?: ReadonlyMap<string, MailTag>): MailTag[] {
  if (!tagIds || tagIds.length === 0 || !tagsById || tagsById.size === 0) return []
  const resolved: MailTag[] = []
  for (const id of tagIds) {
    const tag = tagsById.get(id)
    if (tag) resolved.push(tag)
  }
  return resolved
}

export type TagTarget = {
  id: string
  tagIds?: readonly string[]
}

export type TagCheckState = 'checked' | 'indeterminate' | 'unchecked'

export function tagCheckState(tagId: string, targets: readonly TagTarget[]): TagCheckState {
  if (targets.length === 0) return 'unchecked'
  let hits = 0
  for (const target of targets) {
    if (target.tagIds?.includes(tagId)) hits += 1
  }
  if (hits === 0) return 'unchecked'
  if (hits === targets.length) return 'checked'
  return 'indeterminate'
}
