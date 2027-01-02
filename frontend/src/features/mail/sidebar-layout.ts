import type { SidebarSettings } from '@/generated/accounts'
import type { Mailbox } from './mailbox'

export type SidebarItemId =
  | 'now'
  | 'inbox'
  | 'unread'
  | 'starred'
  | 'drafts'
  | 'sent'
  | 'contacts'
  | 'archived'
  | 'junk'
  | 'trash'

export type SidebarZone = 'header' | 'main' | 'more' | 'hidden'

export type SidebarSectionId = 'pinned' | 'tags' | 'mailboxes' | 'localFolders'

export const DEFAULT_SIDEBAR_SECTIONS: readonly SidebarSectionId[] = ['pinned', 'tags', 'mailboxes', 'localFolders']

const SIDEBAR_SECTION_IDS = new Set<string>(DEFAULT_SIDEBAR_SECTIONS)

export function isSidebarSectionId(value: string): value is SidebarSectionId {
  return SIDEBAR_SECTION_IDS.has(value)
}

export type ResolvedSidebarLayout = Record<SidebarZone, SidebarItemId[]>

export const SIDEBAR_ZONES: readonly SidebarZone[] = ['header', 'main', 'more', 'hidden']

type SidebarItemSpec = {
  id: SidebarItemId
  defaultZone: SidebarZone
  /** Inbox must remain directly visible in either the fixed header or the main list. */
  lockedToVisible?: boolean
}

export const SIDEBAR_ITEM_SPECS: readonly SidebarItemSpec[] = [
  { id: 'now', defaultZone: 'header' },
  { id: 'inbox', defaultZone: 'header', lockedToVisible: true },
  { id: 'unread', defaultZone: 'main' },
  { id: 'starred', defaultZone: 'main' },
  { id: 'drafts', defaultZone: 'main' },
  { id: 'sent', defaultZone: 'main' },
  { id: 'contacts', defaultZone: 'main' },
  { id: 'archived', defaultZone: 'more' },
  { id: 'junk', defaultZone: 'more' },
  { id: 'trash', defaultZone: 'more' },
]

const SIDEBAR_ITEM_IDS = new Set<string>(SIDEBAR_ITEM_SPECS.map((spec) => spec.id))

export const EMPTY_SIDEBAR_SETTINGS: SidebarSettings = {
  header: [],
  main: [],
  more: [],
  hidden: [],
}

export const DEFAULT_RESOLVED_SIDEBAR_LAYOUT: ResolvedSidebarLayout = {
  header: ['now', 'inbox'],
  main: ['unread', 'starred', 'drafts', 'sent', 'contacts'],
  more: ['archived', 'junk', 'trash'],
  hidden: [],
}

const MAX_IDS = 32
const MAX_ID_CHARS = 32
const MAX_PINNED_ORDER = 64
const MAX_ARCHIVED_PLACEMENTS = 256
const MAX_ARCHIVED_TOKEN_CHARS = 128
const VALID_ID_RE = /^[a-z][a-zA-Z]*$/
const VALID_UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

function takeUniqueValid(raw: unknown, maxLen: number, predicate: (entry: string) => boolean): string[] {
  if (!Array.isArray(raw)) return []
  const kept: string[] = []
  for (const entry of raw) {
    if (kept.length >= maxLen) break
    if (typeof entry !== 'string') continue
    if (predicate(entry) && !kept.includes(entry)) kept.push(entry)
  }
  return kept
}

function validPinnedToken(token: string): boolean {
  if (token.length > 80) return false
  if (token.startsWith('tag:')) return VALID_UUID_RE.test(token.slice(4))
  if (token.startsWith('folder:')) return token.length > 7
  return false
}

function hasControlChar(token: string): boolean {
  for (let i = 0; i < token.length; i += 1) {
    const code = token.charCodeAt(i)
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) return true
  }
  return false
}

function validArchivedToken(token: string): boolean {
  return token.length > 0 && token.length <= MAX_ARCHIVED_TOKEN_CHARS && !hasControlChar(token)
}

function normalizeArchivedPlacement(raw: unknown): Record<string, string> {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {}
  const deduped = new Map<string, string>()
  for (const [rawKey, rawValue] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof rawValue !== 'string') continue
    const key = rawKey.trim()
    const value = rawValue.trim()
    if (validArchivedToken(key) && validArchivedToken(value)) {
      deduped.set(key, value)
    }
  }
  const sortedKeys = [...deduped.keys()].sort().slice(0, MAX_ARCHIVED_PLACEMENTS)
  const result: Record<string, string> = {}
  for (const key of sortedKeys) {
    result[key] = deduped.get(key)!
  }
  return result
}

export function isSidebarItemId(value: string): value is SidebarItemId {
  return SIDEBAR_ITEM_IDS.has(value)
}

export function allowedZonesForSidebarItem(id: SidebarItemId): readonly SidebarZone[] {
  return id === 'inbox' ? ['header', 'main'] : SIDEBAR_ZONES
}

export function isSidebarZoneAllowed(id: SidebarItemId, zone: SidebarZone): boolean {
  return allowedZonesForSidebarItem(id).includes(zone)
}

/** Mirrors core's `SidebarSettings::normalized`. */
export function normalizeSidebarSettings(raw?: Partial<SidebarSettings> | null): SidebarSettings {
  const seen = new Set<string>()
  const takeZone = (ids: unknown, forbidInbox: boolean): string[] => {
    if (!Array.isArray(ids)) return []
    const kept: string[] = []
    for (const entry of ids) {
      if (seen.size >= MAX_IDS) break
      if (typeof entry !== 'string') continue
      if (forbidInbox && entry === 'inbox') continue
      if (entry.length <= MAX_ID_CHARS && VALID_ID_RE.test(entry) && !seen.has(entry)) {
        seen.add(entry)
        kept.push(entry)
      }
    }
    return kept
  }
  const sections = takeUniqueValid(raw?.sections, MAX_IDS, (id) => id.length <= MAX_ID_CHARS && VALID_ID_RE.test(id))
  const collapsedSections = takeUniqueValid(raw?.collapsedSections, MAX_IDS, (id) => id.length <= MAX_ID_CHARS && VALID_ID_RE.test(id))
  const hideTagsSection = Boolean(raw?.hideTagsSection)
  const pinnedTagIds = takeUniqueValid(raw?.pinnedTagIds, MAX_IDS, (id) => VALID_UUID_RE.test(id))
  const pinnedOrder = takeUniqueValid(raw?.pinnedOrder, MAX_PINNED_ORDER, validPinnedToken)
  const archivedPlacement = normalizeArchivedPlacement(raw?.archivedPlacement)
  return {
    header: takeZone(raw?.header, false),
    main: takeZone(raw?.main, false),
    more: takeZone(raw?.more, true),
    hidden: takeZone(raw?.hidden, true),
    ...(sections.length > 0 ? { sections } : {}),
    ...(collapsedSections.length > 0 ? { collapsedSections } : {}),
    ...(hideTagsSection ? { hideTagsSection: true } : {}),
    ...(pinnedTagIds.length > 0 ? { pinnedTagIds } : {}),
    ...(pinnedOrder.length > 0 ? { pinnedOrder } : {}),
    ...(Object.keys(archivedPlacement).length > 0 ? { archivedPlacement } : {}),
  }
}

function extraSectionFields(
  previousRaw?: SidebarSettings | null,
): Pick<SidebarSettings, 'sections' | 'collapsedSections' | 'hideTagsSection' | 'pinnedTagIds' | 'pinnedOrder' | 'archivedPlacement'> {
  if (!previousRaw) return {}
  const normalized = normalizeSidebarSettings(previousRaw)
  return {
    ...(normalized.sections?.length ? { sections: normalized.sections } : {}),
    ...(normalized.collapsedSections?.length ? { collapsedSections: normalized.collapsedSections } : {}),
    ...(normalized.hideTagsSection ? { hideTagsSection: true } : {}),
    ...(normalized.pinnedTagIds?.length ? { pinnedTagIds: normalized.pinnedTagIds } : {}),
    ...(normalized.pinnedOrder?.length ? { pinnedOrder: normalized.pinnedOrder } : {}),
    ...(normalized.archivedPlacement && Object.keys(normalized.archivedPlacement).length > 0
      ? { archivedPlacement: normalized.archivedPlacement }
      : {}),
  }
}

/** Resolves lower sidebar section order, appending any omitted built-in sections in default order. */
export function resolveSidebarSections(settings?: SidebarSettings | null): SidebarSectionId[] {
  const result: SidebarSectionId[] = []
  for (const id of settings?.sections ?? []) {
    if (isSidebarSectionId(id) && !result.includes(id)) result.push(id)
  }
  for (const id of DEFAULT_SIDEBAR_SECTIONS) {
    if (!result.includes(id)) result.push(id)
  }
  return result
}

export function isDefaultSidebarSections(sections: readonly SidebarSectionId[]): boolean {
  return sections.length === DEFAULT_SIDEBAR_SECTIONS.length
    && sections.every((id, index) => id === DEFAULT_SIDEBAR_SECTIONS[index])
}

export function setSidebarSections(
  previousRaw: SidebarSettings | undefined,
  nextOrder: readonly SidebarSectionId[],
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  const deduped: SidebarSectionId[] = []
  for (const id of nextOrder) {
    if (isSidebarSectionId(id) && !deduped.includes(id)) deduped.push(id)
  }
  for (const id of DEFAULT_SIDEBAR_SECTIONS) {
    if (!deduped.includes(id)) deduped.push(id)
  }
  const unknown = (base.sections ?? []).filter((entry) => !isSidebarSectionId(entry))
  const nextSettings: SidebarSettings = { ...base }
  if (unknown.length === 0 && isDefaultSidebarSections(deduped)) delete nextSettings.sections
  else nextSettings.sections = [...deduped, ...unknown]
  return nextSettings
}

export function moveSidebarSection(
  previousRaw: SidebarSettings | undefined,
  id: SidebarSectionId,
  offset: -1 | 1,
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  const ordered = resolveSidebarSections(base)
  const from = ordered.indexOf(id)
  const to = from + offset
  if (from < 0 || to < 0 || to >= ordered.length) return base
  const next = [...ordered]
  next.splice(to, 0, next.splice(from, 1)[0])
  return setSidebarSections(base, next)
}

export function isSidebarSectionCollapsed(
  settings: SidebarSettings | undefined,
  id: SidebarSectionId,
): boolean {
  return Boolean(settings?.collapsedSections?.includes(id))
}

export function setSidebarSectionCollapsed(
  previousRaw: SidebarSettings | undefined,
  id: SidebarSectionId,
  collapsed: boolean,
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  const current = new Set(base.collapsedSections ?? [])
  if (collapsed) current.add(id)
  else current.delete(id)
  const nextSettings: SidebarSettings = { ...base }
  const arr = [...current]
  if (arr.length > 0) nextSettings.collapsedSections = arr
  else delete nextSettings.collapsedSections
  return nextSettings
}

export function setHideTagsSection(
  previousRaw: SidebarSettings | undefined,
  hidden: boolean,
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  const nextSettings: SidebarSettings = { ...base }
  if (hidden) nextSettings.hideTagsSection = true
  else delete nextSettings.hideTagsSection
  return nextSettings
}

export function togglePinnedTag(
  previousRaw: SidebarSettings | undefined,
  tagId: string,
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  const current = base.pinnedTagIds ?? []
  const token = `tag:${tagId}`
  const isPinned = current.includes(tagId)
  const nextPinned = isPinned ? current.filter((id) => id !== tagId) : [...current, tagId]
  const currentOrder = base.pinnedOrder ?? []
  const nextOrder = isPinned
    ? currentOrder.filter((entry) => entry !== token)
    : (currentOrder.includes(token) ? currentOrder : [...currentOrder, token])
  const nextSettings: SidebarSettings = { ...base }
  if (nextPinned.length > 0) nextSettings.pinnedTagIds = nextPinned
  else delete nextSettings.pinnedTagIds
  if (nextOrder.length > 0) nextSettings.pinnedOrder = nextOrder
  else delete nextSettings.pinnedOrder
  return nextSettings
}

export function setPinnedOrder(
  previousRaw: SidebarSettings | undefined,
  orderedTokens: string[],
  pinnedTagIds?: string[],
  visibleScopeKeys?: ReadonlySet<string>,
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  let mergedOrder: string[]
  if (visibleScopeKeys && base.pinnedOrder && base.pinnedOrder.length > 0) {
    // Splice the reordered visible items back into their slots so pinned items
    // belonging to accounts outside the active Profile keep their saved positions.
    const nextQueue = [...orderedTokens]
    const seen = new Set<string>()
    mergedOrder = []
    let cursor = 0
    for (const token of base.pinnedOrder) {
      if (visibleScopeKeys.has(token)) {
        while (cursor < nextQueue.length && seen.has(nextQueue[cursor])) cursor += 1
        if (cursor < nextQueue.length) {
          const item = nextQueue[cursor++]
          mergedOrder.push(item)
          seen.add(item)
        }
      } else if (!seen.has(token)) {
        mergedOrder.push(token)
        seen.add(token)
      }
    }
    while (cursor < nextQueue.length) {
      const item = nextQueue[cursor++]
      if (!seen.has(item)) {
        mergedOrder.push(item)
        seen.add(item)
      }
    }
  } else {
    mergedOrder = orderedTokens
  }
  const nextSettings: SidebarSettings = { ...base }
  if (mergedOrder.length > 0) nextSettings.pinnedOrder = mergedOrder
  else delete nextSettings.pinnedOrder
  if (pinnedTagIds !== undefined) {
    if (pinnedTagIds.length > 0) nextSettings.pinnedTagIds = pinnedTagIds
    else delete nextSettings.pinnedTagIds
  }
  return nextSettings
}

export function setSidebarArchivedPlacement(
  previousRaw: SidebarSettings | undefined,
  accountId: string,
  anchor: string | undefined,
): SidebarSettings {
  const base = normalizeSidebarSettings(previousRaw)
  const nextMap: Record<string, string> = {}
  for (const [key, value] of Object.entries(base.archivedPlacement ?? {})) {
    if (typeof value === 'string') nextMap[key] = value
  }
  const trimmedAccount = accountId.trim()
  const trimmedAnchor = anchor?.trim()
  if (trimmedAccount) {
    if (trimmedAnchor && validArchivedToken(trimmedAccount) && validArchivedToken(trimmedAnchor)) {
      nextMap[trimmedAccount] = trimmedAnchor
    } else {
      delete nextMap[trimmedAccount]
    }
  }
  const normalizedMap = normalizeArchivedPlacement(nextMap)
  const nextSettings: SidebarSettings = { ...base }
  if (Object.keys(normalizedMap).length > 0) nextSettings.archivedPlacement = normalizedMap
  else delete nextSettings.archivedPlacement
  return nextSettings
}

/**
 * Resolves persisted zone lists into complete, deduplicated known items.
 * Unassigned items (including future built-in items absent from older settings)
 * automatically land in their built-in default zone.
 */
export function resolveSidebarLayout(settings?: SidebarSettings | null): ResolvedSidebarLayout {
  const result: ResolvedSidebarLayout = {
    header: [],
    main: [],
    more: [],
    hidden: [],
  }
  const seen = new Set<SidebarItemId>()
  for (const zone of SIDEBAR_ZONES) {
    const rawIds = settings?.[zone] ?? []
    for (const rawId of rawIds) {
      if (!isSidebarItemId(rawId) || seen.has(rawId)) continue
      if (!isSidebarZoneAllowed(rawId, zone)) continue
      result[zone].push(rawId)
      seen.add(rawId)
    }
  }
  for (const spec of SIDEBAR_ITEM_SPECS) {
    if (!seen.has(spec.id)) {
      result[spec.defaultZone].push(spec.id)
    }
  }
  return result
}

export function isDefaultSidebarLayout(resolved: ResolvedSidebarLayout): boolean {
  return SIDEBAR_ZONES.every((zone) => {
    const current = resolved[zone]
    const expected = DEFAULT_RESOLVED_SIDEBAR_LAYOUT[zone]
    return current.length === expected.length && current.every((id, index) => id === expected[index])
  })
}

export function equalSidebarLayouts(a: ResolvedSidebarLayout, b: ResolvedSidebarLayout): boolean {
  return SIDEBAR_ZONES.every((zone) => (
    a[zone].length === b[zone].length && a[zone].every((id, index) => id === b[zone][index])
  ))
}

/**
 * Converts a resolved layout back into persisted settings. Unknown valid ids
 * from a newer version are preserved in their previous zones; a clean default
 * layout without unknown ids serializes as empty arrays.
 */
export function toSidebarSettings(
  resolved: ResolvedSidebarLayout,
  previousRaw?: SidebarSettings | null,
): SidebarSettings {
  const unknownByZone: Record<SidebarZone, string[]> = {
    header: [],
    main: [],
    more: [],
    hidden: [],
  }
  let hasUnknown = false
  if (previousRaw) {
    const normalizedPrev = normalizeSidebarSettings(previousRaw)
    for (const zone of SIDEBAR_ZONES) {
      for (const id of normalizedPrev[zone]) {
        if (!isSidebarItemId(id)) {
          unknownByZone[zone].push(id)
          hasUnknown = true
        }
      }
    }
  }
  const extra = extraSectionFields(previousRaw)
  if (!hasUnknown && isDefaultSidebarLayout(resolved)) {
    return { header: [], main: [], more: [], hidden: [], ...extra }
  }
  return {
    header: [...resolved.header, ...unknownByZone.header],
    main: [...resolved.main, ...unknownByZone.main],
    more: [...resolved.more, ...unknownByZone.more],
    hidden: [...resolved.hidden, ...unknownByZone.hidden],
    ...extra,
  }
}

export function findSidebarItemZone(resolved: ResolvedSidebarLayout, id: SidebarItemId): SidebarZone {
  for (const zone of SIDEBAR_ZONES) {
    if (resolved[zone].includes(id)) return zone
  }
  return SIDEBAR_ITEM_SPECS.find((spec) => spec.id === id)?.defaultZone ?? 'main'
}

export function moveSidebarItemToZone(
  resolved: ResolvedSidebarLayout,
  id: SidebarItemId,
  targetZone: SidebarZone,
  targetIndex?: number,
): ResolvedSidebarLayout {
  if (!isSidebarZoneAllowed(id, targetZone)) return resolved
  const next: ResolvedSidebarLayout = {
    header: resolved.header.filter((item) => item !== id),
    main: resolved.main.filter((item) => item !== id),
    more: resolved.more.filter((item) => item !== id),
    hidden: resolved.hidden.filter((item) => item !== id),
  }
  const dest = next[targetZone]
  const index = targetIndex === undefined
    ? dest.length
    : Math.max(0, Math.min(dest.length, targetIndex))
  dest.splice(index, 0, id)
  return next
}

export function canMoveSidebarItemByOffset(
  resolved: ResolvedSidebarLayout,
  id: SidebarItemId,
  offset: -1 | 1,
): boolean {
  const allowed = allowedZonesForSidebarItem(id)
  const zone = findSidebarItemZone(resolved, id)
  const zoneIndex = allowed.indexOf(zone)
  const items = resolved[zone]
  const itemIndex = items.indexOf(id)
  if (zoneIndex < 0 || itemIndex < 0) return false
  if (offset === -1) return itemIndex > 0 || zoneIndex > 0
  return itemIndex < items.length - 1 || zoneIndex < allowed.length - 1
}

/**
 * Moves an item one slot up or down, crossing smoothly into the previous or
 * next allowed zone when stepping past the edge of its current zone.
 */
export function moveSidebarItemByOffset(
  resolved: ResolvedSidebarLayout,
  id: SidebarItemId,
  offset: -1 | 1,
): ResolvedSidebarLayout {
  const allowed = allowedZonesForSidebarItem(id)
  const zone = findSidebarItemZone(resolved, id)
  const zoneIndex = allowed.indexOf(zone)
  const items = resolved[zone]
  const itemIndex = items.indexOf(id)
  if (zoneIndex < 0 || itemIndex < 0) return resolved

  const nextIndex = itemIndex + offset
  if (nextIndex >= 0 && nextIndex < items.length) {
    const reordered = [...items]
    reordered.splice(nextIndex, 0, reordered.splice(itemIndex, 1)[0])
    return { ...resolved, [zone]: reordered }
  }
  const nextZone = allowed[zoneIndex + offset]
  if (!nextZone) return resolved
  const insertAt = offset === -1 ? resolved[nextZone].length : 0
  return moveSidebarItemToZone(resolved, id, nextZone, insertAt)
}

/** Maps a mailbox selection to its top-level customizable sidebar item id, if any. */
export function mailboxToSidebarItemId(mailbox: Mailbox): SidebarItemId | null {
  switch (mailbox.kind) {
    case 'now':
      return 'now'
    case 'contacts':
      return 'contacts'
    case 'unread':
      return 'unread'
    case 'starred':
      return 'starred'
    case 'drafts':
      return 'drafts'
    case 'archived':
      return 'archived'
    case 'unified':
      if (mailbox.role === 'inbox' || mailbox.role === 'sent' || mailbox.role === 'junk' || mailbox.role === 'trash') {
        return mailbox.role
      }
      return null
    case 'folder':
    case 'snoozed':
    case 'setAside':
    case 'outbox':
    case 'blocked':
    case 'tag':
      return null
  }
}
