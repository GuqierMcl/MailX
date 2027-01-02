import type { Account, AccountGroup } from '@/generated/accounts'
import { mergeAccountOrder } from '@/features/accounts/account-order'
import { providerOf } from '@/features/accounts/providers'
import { t } from '@/i18n'
import { randomUuid } from '@/lib/uuid'

export const MAX_ACCOUNT_GROUPS = 64
export const MAX_ACCOUNT_GROUP_NAME_CHARS = 40
export const MAX_ACCOUNT_TREE_ORDER = 320
export const MAX_ACCOUNT_GROUP_MEMBERS = 256

export function accountGroupStorageKey(groupId: string): string {
  return `account-group:${groupId}`
}

export function groupTreeToken(groupId: string): string {
  return `group:${groupId}`
}

export function accountTreeToken(accountId: string): string {
  return `account:${accountId}`
}

export function parseAccountTreeToken(
  token: string,
): { kind: 'group'; id: string } | { kind: 'account'; id: string } | null {
  if (token.startsWith('group:')) {
    const id = token.slice('group:'.length)
    return id ? { kind: 'group', id } : null
  }
  if (token.startsWith('account:')) {
    const id = token.slice('account:'.length)
    return id ? { kind: 'account', id } : null
  }
  return null
}

export type AccountGroupState = {
  accountGroups: AccountGroup[]
  accountTreeOrder: string[]
  accountOrder: string[]
}

export type ResolvedAccountTreeGroup = {
  kind: 'group'
  key: string
  group: AccountGroup
  allMembers: Account[]
  visibleMembers: Account[]
}

export type ResolvedAccountTreeAccount = {
  kind: 'account'
  key: string
  account: Account
}

export type ResolvedAccountTreeNode = ResolvedAccountTreeGroup | ResolvedAccountTreeAccount

export type ResolvedAccountTree = {
  fullNodes: ResolvedAccountTreeNode[]
  visibleNodes: ResolvedAccountTreeNode[]
  groupByAccountId: Map<string, AccountGroup>
  groupById: Map<string, AccountGroup>
}

export function newAccountGroupId(): string {
  return randomUuid()
}

function clampGroupName(raw: string): string {
  const chars = Array.from(raw.trim())
  return chars.slice(0, MAX_ACCOUNT_GROUP_NAME_CHARS).join('').trim()
}

function sanitizeGroupsForView(groups: readonly AccountGroup[]): AccountGroup[] {
  const seenGroups = new Set<string>()
  const seenMembers = new Set<string>()
  const out: AccountGroup[] = []
  for (const group of groups) {
    if (!group.id || seenGroups.has(group.id)) continue
    seenGroups.add(group.id)
    const accountIds: string[] = []
    for (const id of group.accountIds ?? []) {
      if (!seenMembers.has(id)) {
        seenMembers.add(id)
        accountIds.push(id)
      }
    }
    out.push({
      id: group.id,
      name: group.name,
      color: group.color ?? null,
      accountIds,
    })
  }
  return out
}

/**
 * Resolves the canonical top-level account tree combining custom groups and
 * ungrouped flat accounts, with optional MailProfile visibility filtering.
 *
 * - Accounts omitted from `accountTreeOrder` (including newly added accounts)
 *   are appended at the end in `allRemoteAccounts` order so none are ever lost.
 * - While a MailProfile is active (`visibleAccountIds !== null`), groups filter
 *   `visibleMembers` to that profile and 0-visible-member groups are hidden
 *   without touching persisted data. In "All Accounts" (`null`), empty groups
 *   remain visible so accounts can be dragged in or edited.
 */
export function resolveAccountTree({
  allRemoteAccounts,
  visibleAccountIds = null,
  accountGroups = [],
  accountTreeOrder = [],
}: {
  allRemoteAccounts: readonly Account[]
  visibleAccountIds?: ReadonlySet<string> | null
  accountGroups?: readonly AccountGroup[]
  accountTreeOrder?: readonly string[]
}): ResolvedAccountTree {
  const accountsById = new Map(allRemoteAccounts.map((account) => [account.id, account]))
  const groups = sanitizeGroupsForView(accountGroups)
  const groupById = new Map<string, AccountGroup>()
  const groupByAccountId = new Map<string, AccountGroup>()
  const memberIds = new Set<string>()

  const groupNodesById = new Map<string, ResolvedAccountTreeGroup>()
  for (const group of groups) {
    groupById.set(group.id, group)
    const allMembers: Account[] = []
    for (const id of group.accountIds) {
      const account = accountsById.get(id)
      if (!account) continue
      allMembers.push(account)
      memberIds.add(id)
      groupByAccountId.set(id, group)
    }
    const visibleMembers = visibleAccountIds
      ? allMembers.filter((account) => visibleAccountIds.has(account.id))
      : allMembers
    groupNodesById.set(group.id, {
      kind: 'group',
      key: groupTreeToken(group.id),
      group,
      allMembers,
      visibleMembers,
    })
  }

  const fullNodes: ResolvedAccountTreeNode[] = []
  const placed = new Set<string>()
  for (const rawToken of accountTreeOrder) {
    const parsed = parseAccountTreeToken(rawToken)
    if (!parsed) continue
    if (parsed.kind === 'group') {
      const node = groupNodesById.get(parsed.id)
      if (node && !placed.has(node.key)) {
        placed.add(node.key)
        fullNodes.push(node)
      }
    } else if (!memberIds.has(parsed.id)) {
      const account = accountsById.get(parsed.id)
      const key = accountTreeToken(parsed.id)
      if (account && !placed.has(key)) {
        placed.add(key)
        fullNodes.push({ kind: 'account', key, account })
      }
    }
  }

  // Append omitted groups first, then omitted ungrouped accounts in accountOrder.
  for (const group of groups) {
    const node = groupNodesById.get(group.id)
    if (node && !placed.has(node.key)) {
      placed.add(node.key)
      fullNodes.push(node)
    }
  }
  for (const account of allRemoteAccounts) {
    if (memberIds.has(account.id)) continue
    const key = accountTreeToken(account.id)
    if (!placed.has(key)) {
      placed.add(key)
      fullNodes.push({ kind: 'account', key, account })
    }
  }

  const visibleNodes: ResolvedAccountTreeNode[] = []
  for (const node of fullNodes) {
    if (node.kind === 'group') {
      if (visibleAccountIds === null || node.visibleMembers.length > 0) {
        visibleNodes.push(node)
      }
    } else if (visibleAccountIds === null || visibleAccountIds.has(node.account.id)) {
      visibleNodes.push(node)
    }
  }

  return { fullNodes, visibleNodes, groupByAccountId, groupById }
}

/**
 * Flattens the resolved full tree top-to-bottom into `layout.accountOrder`,
 * preserving any accounts absent from `fullNodes` at their existing positions.
 */
export function flattenAccountTreeOrder(
  fullNodes: readonly ResolvedAccountTreeNode[],
  allRemoteAccounts: readonly Account[],
): string[] {
  const flat: string[] = []
  for (const node of fullNodes) {
    if (node.kind === 'group') {
      for (const member of node.allMembers) flat.push(member.id)
    } else {
      flat.push(node.account.id)
    }
  }
  return mergeAccountOrder(
    allRemoteAccounts.map((account) => account.id),
    flat,
  )
}

export function buildCanonicalState(
  allRemoteAccounts: readonly Account[],
  accountGroups: readonly AccountGroup[],
  accountTreeOrder: readonly string[],
): AccountGroupState {
  const cleanedGroups = sanitizeGroupsForView(accountGroups)
  if (cleanedGroups.length === 0) {
    const flatTree = resolveAccountTree({
      allRemoteAccounts,
      accountGroups: [],
      accountTreeOrder,
    })
    return {
      accountGroups: [],
      accountTreeOrder: [],
      accountOrder: flattenAccountTreeOrder(flatTree.fullNodes, allRemoteAccounts),
    }
  }
  const validGroupIds = new Set(cleanedGroups.map((group) => group.id))
  const groupedMemberIds = new Set<string>()
  for (const group of cleanedGroups) {
    for (const id of group.accountIds) groupedMemberIds.add(id)
  }
  const maxAccounts = Math.min(
    MAX_ACCOUNT_GROUP_MEMBERS,
    Math.max(0, MAX_ACCOUNT_TREE_ORDER - cleanedGroups.length),
  )
  const normalizedTree: string[] = []
  const seenTokens = new Set<string>()
  let accountCount = 0
  for (const raw of accountTreeOrder) {
    if (normalizedTree.length >= MAX_ACCOUNT_TREE_ORDER) break
    const parsed = parseAccountTreeToken(raw)
    if (!parsed) continue
    const token = parsed.kind === 'group' ? groupTreeToken(parsed.id) : accountTreeToken(parsed.id)
    if (seenTokens.has(token)) continue
    if (parsed.kind === 'group') {
      if (!validGroupIds.has(parsed.id)) continue
    } else {
      if (groupedMemberIds.has(parsed.id) || accountCount >= maxAccounts) continue
      accountCount += 1
    }
    seenTokens.add(token)
    normalizedTree.push(token)
  }
  for (const group of cleanedGroups) {
    if (normalizedTree.length >= MAX_ACCOUNT_TREE_ORDER) break
    const token = groupTreeToken(group.id)
    if (!seenTokens.has(token)) {
      seenTokens.add(token)
      normalizedTree.push(token)
    }
  }
  for (const account of allRemoteAccounts) {
    if (normalizedTree.length >= MAX_ACCOUNT_TREE_ORDER || accountCount >= maxAccounts) break
    if (groupedMemberIds.has(account.id)) continue
    const token = accountTreeToken(account.id)
    if (!seenTokens.has(token)) {
      seenTokens.add(token)
      accountCount += 1
      normalizedTree.push(token)
    }
  }
  const tree = resolveAccountTree({
    allRemoteAccounts,
    accountGroups: cleanedGroups,
    accountTreeOrder: normalizedTree,
  })
  return {
    accountGroups: cleanedGroups,
    accountTreeOrder: normalizedTree,
    accountOrder: flattenAccountTreeOrder(tree.fullNodes, allRemoteAccounts),
  }
}

/** Ensures every current ungrouped account appears explicitly in `accountTreeOrder`. */
function materializeTreeOrder(
  allRemoteAccounts: readonly Account[],
  accountGroups: readonly AccountGroup[],
  accountTreeOrder: readonly string[],
): string[] {
  const tree = resolveAccountTree({
    allRemoteAccounts,
    accountGroups,
    accountTreeOrder,
  })
  return tree.fullNodes.map((node) => node.key)
}

/**
 * Creates or updates one account group.
 * - Migrates selected accounts out of any other group automatically.
 * - Preserves hidden (non-Profile / un-synced) member IDs when editing while a
 *   MailProfile is active so editing never wipes invisible memberships.
 */
export function upsertAccountGroup({
  allRemoteAccounts,
  visibleAccountIds = null,
  accountGroups,
  accountTreeOrder,
  editingGroupId,
  name,
  color,
  selectedAccountIds,
  newId,
}: {
  allRemoteAccounts: readonly Account[]
  visibleAccountIds?: ReadonlySet<string> | null
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
  editingGroupId?: string | null
  name: string
  color: string | null
  selectedAccountIds: readonly string[]
  newId?: string
}): { group: AccountGroup; nextState: AccountGroupState } {
  const cleanName = clampGroupName(name)
  const cleanColor = color && color.trim() ? color.trim().toLowerCase() : null
  const uniqueSelected: string[] = []
  const selectedSet = new Set<string>()
  for (const id of selectedAccountIds) {
    if (!selectedSet.has(id)) {
      selectedSet.add(id)
      uniqueSelected.push(id)
    }
  }

  const baseOrder = materializeTreeOrder(allRemoteAccounts, accountGroups, accountTreeOrder)
  const currentGroup = editingGroupId
    ? accountGroups.find((group) => group.id === editingGroupId) ?? null
    : null
  const preservedHidden = currentGroup && visibleAccountIds
    ? currentGroup.accountIds.filter((id) => !visibleAccountIds.has(id) && !selectedSet.has(id))
    : []
  const nextMembers = [...uniqueSelected, ...preservedHidden]
  const nextMemberSet = new Set(nextMembers)

  const targetId = currentGroup?.id ?? newId ?? newAccountGroupId()
  const savedGroup: AccountGroup = {
    id: targetId,
    name: cleanName,
    color: cleanColor,
    accountIds: nextMembers,
  }

  const nextGroups: AccountGroup[] = currentGroup
    ? accountGroups.map((group) => {
        if (group.id === currentGroup.id) return savedGroup
        return {
          ...group,
          accountIds: group.accountIds.filter((id) => !nextMemberSet.has(id)),
        }
      })
    : [
        ...accountGroups.map((group) => ({
          ...group,
          accountIds: group.accountIds.filter((id) => !nextMemberSet.has(id)),
        })),
        savedGroup,
      ]

  const nextTreeOrder = [...baseOrder]
  if (!currentGroup) {
    const firstSelected = uniqueSelected[0]
    const anchorIndex = firstSelected
      ? nextTreeOrder.indexOf(accountTreeToken(firstSelected))
      : -1
    const groupToken = groupTreeToken(targetId)
    if (anchorIndex >= 0) nextTreeOrder.splice(anchorIndex, 0, groupToken)
    else nextTreeOrder.push(groupToken)
  }

  // Filter out newly grouped accounts from the top-level order.
  const filteredTree = nextTreeOrder.filter((token) => {
    const parsed = parseAccountTreeToken(token)
    return !(parsed?.kind === 'account' && nextMemberSet.has(parsed.id))
  })

  return {
    group: savedGroup,
    nextState: buildCanonicalState(allRemoteAccounts, nextGroups, filteredTree),
  }
}

/**
 * Updates just a group's color (keeping order and members intact).
 */
export function setAccountGroupColor({
  allRemoteAccounts,
  accountGroups,
  accountTreeOrder,
  groupId,
  color,
}: {
  allRemoteAccounts: readonly Account[]
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
  groupId: string
  color: string | null
}): AccountGroupState {
  const cleanColor = color && color.trim() ? color.trim().toLowerCase() : null
  const nextGroups = accountGroups.map((group) => (
    group.id === groupId ? { ...group, color: cleanColor } : group
  ))
  return buildCanonicalState(allRemoteAccounts, nextGroups, accountTreeOrder)
}

/**
 * Moves a single account into `targetGroupId` (at optional `insertIndex` within
 * that group's full or visible member list) or out to top-level flat display
 * (`targetGroupId === null`).
 */
export function moveAccountToGroup({
  allRemoteAccounts,
  accountGroups,
  accountTreeOrder,
  accountId,
  targetGroupId,
  insertIndex,
  topLevelInsertToken,
  topLevelPosition = 'after',
}: {
  allRemoteAccounts: readonly Account[]
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
  accountId: string
  targetGroupId: string | null
  insertIndex?: number
  topLevelInsertToken?: string
  topLevelPosition?: 'before' | 'after'
}): AccountGroupState {
  const baseOrder = materializeTreeOrder(allRemoteAccounts, accountGroups, accountTreeOrder)
  const sourceGroup = accountGroups.find((group) => group.accountIds.includes(accountId)) ?? null
  const nextGroups = accountGroups.map((group) => {
    if (group.id === targetGroupId) {
      const without = group.accountIds.filter((id) => id !== accountId)
      if (insertIndex === undefined) {
        return { ...group, accountIds: [...without, accountId] }
      }
      const bounded = Math.max(0, Math.min(without.length, insertIndex))
      const nextIds = [...without]
      nextIds.splice(bounded, 0, accountId)
      return { ...group, accountIds: nextIds }
    }
    return { ...group, accountIds: group.accountIds.filter((id) => id !== accountId) }
  })

  const nextTree = baseOrder.filter((token) => token !== accountTreeToken(accountId))
  if (targetGroupId === null) {
    const accountToken = accountTreeToken(accountId)
    if (topLevelInsertToken) {
      const anchorIdx = nextTree.indexOf(topLevelInsertToken)
      if (anchorIdx >= 0) {
        nextTree.splice(topLevelPosition === 'before' ? anchorIdx : anchorIdx + 1, 0, accountToken)
      } else {
        nextTree.push(accountToken)
      }
    } else if (sourceGroup) {
      const sourceIdx = nextTree.indexOf(groupTreeToken(sourceGroup.id))
      if (sourceIdx >= 0) nextTree.splice(sourceIdx + 1, 0, accountToken)
      else nextTree.push(accountToken)
    } else {
      nextTree.push(accountToken)
    }
  }
  return buildCanonicalState(allRemoteAccounts, nextGroups, nextTree)
}

/**
 * Reorders visible top-level tree tokens (`group:<id>` / `account:<id>`) while
 * preserving the saved slots of hidden Profile accounts and hidden empty groups.
 */
export function reorderTopLevelAccountTree({
  allRemoteAccounts,
  accountGroups,
  accountTreeOrder,
  reorderedVisibleKeys,
}: {
  allRemoteAccounts: readonly Account[]
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
  reorderedVisibleKeys: readonly string[]
}): AccountGroupState {
  const baseOrder = materializeTreeOrder(allRemoteAccounts, accountGroups, accountTreeOrder)
  const baseSet = new Set(baseOrder)
  const queue: string[] = []
  const seen = new Set<string>()
  for (const key of reorderedVisibleKeys) {
    if (baseSet.has(key) && !seen.has(key)) {
      seen.add(key)
      queue.push(key)
    }
  }
  if (queue.length < 2) {
    return buildCanonicalState(allRemoteAccounts, accountGroups, baseOrder)
  }
  let cursor = 0
  const spliced = baseOrder.map((token) => (seen.has(token) && cursor < queue.length ? queue[cursor++] : token))
  return buildCanonicalState(allRemoteAccounts, accountGroups, spliced)
}

/**
 * Reorders visible members within one group while preserving hidden Profile members.
 */
export function reorderGroupMembers({
  allRemoteAccounts,
  accountGroups,
  accountTreeOrder,
  groupId,
  reorderedVisibleAccountIds,
}: {
  allRemoteAccounts: readonly Account[]
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
  groupId: string
  reorderedVisibleAccountIds: readonly string[]
}): AccountGroupState {
  const nextGroups = accountGroups.map((group) => (
    group.id === groupId
      ? { ...group, accountIds: mergeAccountOrder(group.accountIds, reorderedVisibleAccountIds) }
      : group
  ))
  return buildCanonicalState(allRemoteAccounts, nextGroups, accountTreeOrder)
}

/**
 * Dissolves one group in place: replaces `group:<id>` in `accountTreeOrder`
 * with its member `account:<id>` tokens in their original order.
 */
export function dissolveAccountGroup({
  allRemoteAccounts,
  accountGroups,
  accountTreeOrder,
  groupId,
}: {
  allRemoteAccounts: readonly Account[]
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
  groupId: string
}): { dissolved: AccountGroup | null; nextState: AccountGroupState } {
  const target = accountGroups.find((group) => group.id === groupId) ?? null
  if (!target) {
    return {
      dissolved: null,
      nextState: buildCanonicalState(allRemoteAccounts, accountGroups, accountTreeOrder),
    }
  }
  const baseOrder = materializeTreeOrder(allRemoteAccounts, accountGroups, accountTreeOrder)
  const groupToken = groupTreeToken(groupId)
  const replacementTokens = target.accountIds.map(accountTreeToken)
  const nextTree: string[] = []
  let replaced = false
  for (const token of baseOrder) {
    if (token === groupToken) {
      nextTree.push(...replacementTokens)
      replaced = true
    } else {
      nextTree.push(token)
    }
  }
  if (!replaced) nextTree.push(...replacementTokens)
  const nextGroups = accountGroups.filter((group) => group.id !== groupId)
  return {
    dissolved: target,
    nextState: buildCanonicalState(allRemoteAccounts, nextGroups, nextTree),
  }
}

/**
 * Dissolves all groups in scope in place, preserving top-to-bottom flattened order.
 * When `visibleAccountIds` is provided (an active MailProfile), only visible members
 * are released from groups; groups with zero visible members stay completely untouched.
 */
export function dissolveAllAccountGroups({
  allRemoteAccounts,
  visibleAccountIds = null,
  accountGroups,
  accountTreeOrder,
}: {
  allRemoteAccounts: readonly Account[]
  visibleAccountIds?: ReadonlySet<string> | null
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
}): AccountGroupState {
  if (!visibleAccountIds) {
    const tree = resolveAccountTree({ allRemoteAccounts, accountGroups, accountTreeOrder })
    const flatOrder = flattenAccountTreeOrder(tree.fullNodes, allRemoteAccounts)
    return {
      accountGroups: [],
      accountTreeOrder: [],
      accountOrder: flatOrder,
    }
  }
  const baseOrder = materializeTreeOrder(allRemoteAccounts, accountGroups, accountTreeOrder)
  const nextGroups: AccountGroup[] = []
  const releasedByGroup = new Map<string, { removeGroup: boolean; tokens: string[] }>()
  for (const group of accountGroups) {
    const visibleMembers = group.accountIds.filter((id) => visibleAccountIds.has(id))
    if (visibleMembers.length === 0) {
      nextGroups.push(group)
      continue
    }
    const remainingHidden = group.accountIds.filter((id) => !visibleAccountIds.has(id))
    if (remainingHidden.length === 0) {
      releasedByGroup.set(group.id, {
        removeGroup: true,
        tokens: visibleMembers.map(accountTreeToken),
      })
    } else {
      nextGroups.push({ ...group, accountIds: remainingHidden })
      releasedByGroup.set(group.id, {
        removeGroup: false,
        tokens: visibleMembers.map(accountTreeToken),
      })
    }
  }
  const nextTree: string[] = []
  const handled = new Set<string>()
  for (const token of baseOrder) {
    const parsed = parseAccountTreeToken(token)
    if (parsed?.kind === 'group') {
      const release = releasedByGroup.get(parsed.id)
      if (release) {
        handled.add(parsed.id)
        if (!release.removeGroup) nextTree.push(token)
        nextTree.push(...release.tokens)
        continue
      }
    }
    nextTree.push(token)
  }
  for (const [groupId, release] of releasedByGroup) {
    if (handled.has(groupId)) continue
    if (!release.removeGroup) nextTree.push(groupTreeToken(groupId))
    nextTree.push(...release.tokens)
  }
  return buildCanonicalState(allRemoteAccounts, nextGroups, nextTree)
}

/**
 * Reconciles a captured 5-second Undo snapshot against currently live remote
 * accounts so undoing never resurrects deleted accounts or drops newly added ones.
 */
export function reconcileUndoAccountGroupState({
  snapshot,
  liveRemoteAccounts,
}: {
  snapshot: AccountGroupState
  liveRemoteAccounts: readonly Account[]
}): AccountGroupState {
  const liveById = new Map(liveRemoteAccounts.map((account) => [account.id, account]))
  const orderedLiveAccounts: Account[] = []
  const placed = new Set<string>()
  for (const id of snapshot.accountOrder) {
    const account = liveById.get(id)
    if (account && !placed.has(id)) {
      placed.add(id)
      orderedLiveAccounts.push(account)
    }
  }
  for (const account of liveRemoteAccounts) {
    if (!placed.has(account.id)) {
      placed.add(account.id)
      orderedLiveAccounts.push(account)
    }
  }
  const filteredGroups = snapshot.accountGroups
    .slice(0, MAX_ACCOUNT_GROUPS)
    .map((group) => ({
      ...group,
      accountIds: group.accountIds.filter((id) => liveById.has(id)),
    }))
  const filteredTree = snapshot.accountTreeOrder.filter((token) => {
    const parsed = parseAccountTreeToken(token)
    if (!parsed) return false
    return parsed.kind === 'group' || liveById.has(parsed.id)
  })
  return buildCanonicalState(orderedLiveAccounts, filteredGroups, filteredTree)
}

/**
 * Synchronizes `accountGroups` member order and top-level `accountTreeOrder`
 * when the user reorders accounts from a flat list (such as `AccountsDialog`).
 */
export function syncAccountTreeWithAccountOrder({
  allRemoteAccounts,
  accountOrder,
  accountGroups,
  accountTreeOrder,
}: {
  allRemoteAccounts: readonly Account[]
  accountOrder: readonly string[]
  accountGroups: readonly AccountGroup[]
  accountTreeOrder: readonly string[]
}): AccountGroupState {
  const uniqueOrder = [...new Set(accountOrder)]
  if (accountGroups.length === 0) {
    return {
      accountGroups: [],
      accountTreeOrder: [],
      accountOrder: uniqueOrder,
    }
  }
  const rank = new Map(uniqueOrder.map((id, index) => [id, index]))
  const nextGroups = accountGroups.map((group) => {
    const rankedMembers = uniqueOrder.filter((id) => group.accountIds.includes(id))
    return {
      ...group,
      accountIds: mergeAccountOrder(group.accountIds, rankedMembers),
    }
  })
  const groupsById = new Map(nextGroups.map((group) => [group.id, group]))
  const baseOrder = materializeTreeOrder(allRemoteAccounts, nextGroups, accountTreeOrder)
  const rankedEntries: Array<{ token: string; rank: number; baseIndex: number }> = []
  const rankedPositions: number[] = []
  baseOrder.forEach((token, baseIndex) => {
    const parsed = parseAccountTreeToken(token)
    let anchor: number | undefined
    if (parsed?.kind === 'account') {
      anchor = rank.get(parsed.id)
    } else if (parsed?.kind === 'group') {
      const group = groupsById.get(parsed.id)
      if (group) {
        for (const memberId of group.accountIds) {
          const r = rank.get(memberId)
          if (r !== undefined && (anchor === undefined || r < anchor)) {
            anchor = r
          }
        }
      }
    }
    if (anchor !== undefined) {
      rankedPositions.push(baseIndex)
      rankedEntries.push({ token, rank: anchor, baseIndex })
    }
  })
  rankedEntries.sort((a, b) => a.rank - b.rank || a.baseIndex - b.baseIndex)
  const reorderedTree = [...baseOrder]
  rankedPositions.forEach((pos, idx) => {
    reorderedTree[pos] = rankedEntries[idx].token
  })
  const accountById = new Map(allRemoteAccounts.map((account) => [account.id, account]))
  const orderedAccounts: Account[] = []
  const seenAccounts = new Set<string>()
  for (const id of uniqueOrder) {
    const account = accountById.get(id)
    if (account && !seenAccounts.has(id)) {
      seenAccounts.add(id)
      orderedAccounts.push(account)
    }
  }
  for (const account of allRemoteAccounts) {
    if (!seenAccounts.has(account.id)) {
      seenAccounts.add(account.id)
      orderedAccounts.push(account)
    }
  }
  return buildCanonicalState(orderedAccounts, nextGroups, reorderedTree)
}

/**
 * Classifies one account into its provider-family / domain cluster for one-shot
 * auto-grouping. Manual/POP3/self-hosted Exchange cluster by lowercase email domain.
 */
export function providerClusterForAccount(account: Pick<Account, 'providerId' | 'emailAddress'>): {
  key: string
  name: string
} | null {
  const pid = account.providerId
  if (pid === 'netease163' || pid === 'netease126' || pid === 'neteaseYeah') {
    return { key: 'family:netease', name: t('mail:accountGroupFamilyNetease') }
  }
  if (pid === 'microsoft-personal' || pid === 'microsoft-work') {
    return { key: 'family:microsoft', name: t('mail:accountGroupFamilyMicrosoft') }
  }
  if (pid === 'aliyun' || pid === 'aliyun-qiye') {
    return { key: 'family:aliyun', name: t('mail:accountGroupFamilyAliyun') }
  }
  if (pid === 'feishu' || pid === 'lark') {
    return { key: 'family:feishu', name: t('mail:accountGroupFamilyFeishu') }
  }
  if (pid === null || pid === 'pop3' || pid === 'exchange-self-hosted') {
    const at = account.emailAddress.lastIndexOf('@')
    const domain = at >= 0 ? account.emailAddress.slice(at + 1).trim().toLowerCase() : ''
    if (!domain || !domain.includes('.')) return null
    return { key: `domain:${domain}`, name: domain }
  }
  const provider = providerOf(pid)
  const label = provider.name.trim()
  if (!label) return null
  return { key: `provider:${pid}`, name: label }
}

function uniqueGroupName(base: string, taken: Set<string>): string {
  const trimmed = clampGroupName(base) || 'Group'
  const lower = trimmed.toLowerCase()
  if (!taken.has(lower)) {
    taken.add(lower)
    return trimmed
  }
  for (let i = 2; i < 1000; i += 1) {
    const suffix = ` (${i})`
    const stemChars = Array.from(trimmed)
    const maxStem = Math.max(1, MAX_ACCOUNT_GROUP_NAME_CHARS - suffix.length)
    const candidate = `${stemChars.slice(0, maxStem).join('').trim()}${suffix}`
    if (!taken.has(candidate.toLowerCase())) {
      taken.add(candidate.toLowerCase())
      return candidate
    }
  }
  return trimmed
}

/**
 * Computes a one-shot "Group by Provider" plan over currently ungrouped accounts.
 * - Only clusters with `>= 2` ungrouped accounts create ordinary custom groups.
 * - Singletons stay flat at top-level.
 * - Respects active MailProfile visibility when `visibleAccountIds` is provided.
 */
export function planProviderAutoGroups({
  allRemoteAccounts,
  visibleAccountIds = null,
  accountGroups = [],
  accountTreeOrder = [],
  createId = newAccountGroupId,
}: {
  allRemoteAccounts: readonly Account[]
  visibleAccountIds?: ReadonlySet<string> | null
  accountGroups?: readonly AccountGroup[]
  accountTreeOrder?: readonly string[]
  createId?: () => string
}): { newGroups: AccountGroup[]; nextState: AccountGroupState } {
  const tree = resolveAccountTree({
    allRemoteAccounts,
    visibleAccountIds,
    accountGroups,
    accountTreeOrder,
  })
  const clusters = new Map<string, { name: string; accountIds: string[] }>()
  for (const node of tree.visibleNodes) {
    if (node.kind !== 'account') continue
    const cluster = providerClusterForAccount(node.account)
    if (!cluster) continue
    const existing = clusters.get(cluster.key)
    if (existing) existing.accountIds.push(node.account.id)
    else clusters.set(cluster.key, { name: cluster.name, accountIds: [node.account.id] })
  }

  const remainingSlots = Math.max(0, MAX_ACCOUNT_GROUPS - accountGroups.length)
  const qualifying = [...clusters.values()]
    .filter((entry) => entry.accountIds.length >= 2)
    .slice(0, remainingSlots)
  if (qualifying.length === 0) {
    return {
      newGroups: [],
      nextState: buildCanonicalState(allRemoteAccounts, accountGroups, accountTreeOrder),
    }
  }

  const takenNames = new Set(accountGroups.map((group) => group.name.trim().toLowerCase()))
  const newGroups: AccountGroup[] = []
  const newMemberToGroup = new Map<string, string>()
  const nextTreeOrder = tree.fullNodes.map((node) => node.key)
  for (const cluster of qualifying) {
    const id = createId()
    const group: AccountGroup = {
      id,
      name: uniqueGroupName(cluster.name, takenNames),
      color: null,
      accountIds: cluster.accountIds,
    }
    newGroups.push(group)
    const firstToken = accountTreeToken(cluster.accountIds[0])
    const anchorIndex = nextTreeOrder.indexOf(firstToken)
    const token = groupTreeToken(id)
    if (anchorIndex >= 0) nextTreeOrder.splice(anchorIndex, 0, token)
    else nextTreeOrder.push(token)
    for (const memberId of cluster.accountIds) newMemberToGroup.set(memberId, id)
  }

  const filteredTree = nextTreeOrder.filter((token) => {
    const parsed = parseAccountTreeToken(token)
    return !(parsed?.kind === 'account' && newMemberToGroup.has(parsed.id))
  })
  return {
    newGroups,
    nextState: buildCanonicalState(
      allRemoteAccounts,
      [...accountGroups, ...newGroups],
      filteredTree,
    ),
  }
}
