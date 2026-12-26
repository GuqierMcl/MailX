import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { useDraggable } from '@dnd-kit/react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  ArrowRight01Icon,
  Cancel01Icon,
  Folder01Icon,
  Search01Icon,
  StarIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import type { CollectedContact, Contact, ContactGroup } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { IconButton } from '@/components/icon-button'
import { Skeleton } from '@/components/ui/skeleton'
import { ContactAvatar } from '@/features/contacts/contact-card-editor'
import { useContactDirectory } from '@/features/contacts/contact-directory'
import { compareContactNames, primaryAddressOf } from '@/features/contacts/contacts-grouping'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { matchesTextOrPinyinInitials } from '@/lib/pinyin-match'
import { contactKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { isValidAddress, type Recipient } from './address-parse'
import type { RecipientRow } from './recipient-field'

export const COMPOSER_CONTACTS_OPEN_KEY = 'mailx.composer.contactsOpen'
export const COMPOSER_CONTACTS_TAB_KEY = 'mailx.composer.contactsTab'
const COMPOSER_CONTACTS_OPEN_EVENT = 'mailx:composer-contacts-open'
const RECENT_CONTACTS_LIMIT = 30
let memoryOpenFallback: boolean | null = null
let memoryTabFallback: SidebarTab | null = null

type SidebarTab = 'recent' | 'all' | 'groups'

function isSidebarTab(value: string | null): value is SidebarTab {
  return value === 'recent' || value === 'all' || value === 'groups'
}

// eslint-disable-next-line react-refresh/only-export-components
export function readComposerContactsTab(): SidebarTab {
  try {
    const raw = globalThis.localStorage?.getItem(COMPOSER_CONTACTS_TAB_KEY)
    memoryTabFallback = null
    return isSidebarTab(raw) ? raw : 'recent'
  } catch {
    return memoryTabFallback ?? 'recent'
  }
}

// eslint-disable-next-line react-refresh/only-export-components
export function writeComposerContactsTab(tab: SidebarTab): void {
  try {
    globalThis.localStorage?.setItem(COMPOSER_CONTACTS_TAB_KEY, tab)
    memoryTabFallback = null
  } catch {
    memoryTabFallback = tab
  }
}

// eslint-disable-next-line react-refresh/only-export-components
export function readComposerContactsOpen(): boolean {
  try {
    const raw = globalThis.localStorage?.getItem(COMPOSER_CONTACTS_OPEN_KEY)
    memoryOpenFallback = null
    return raw === '1'
  } catch {
    return memoryOpenFallback ?? false
  }
}

// eslint-disable-next-line react-refresh/only-export-components
export function writeComposerContactsOpen(open: boolean): void {
  try {
    if (open) globalThis.localStorage?.setItem(COMPOSER_CONTACTS_OPEN_KEY, '1')
    else globalThis.localStorage?.removeItem(COMPOSER_CONTACTS_OPEN_KEY)
    memoryOpenFallback = null
  } catch {
    memoryOpenFallback = open
  }
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new Event(COMPOSER_CONTACTS_OPEN_EVENT))
  }
}

function subscribeComposerContactsOpen(onChange: () => void) {
  if (typeof window === 'undefined') return () => undefined
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === COMPOSER_CONTACTS_OPEN_KEY) onChange()
  }
  window.addEventListener('storage', onStorage)
  window.addEventListener(COMPOSER_CONTACTS_OPEN_EVENT, onChange)
  return () => {
    window.removeEventListener('storage', onStorage)
    window.removeEventListener(COMPOSER_CONTACTS_OPEN_EVENT, onChange)
  }
}

/**
 * Shared persisted open/closed preference for the composer contacts sidebar.
 * Syncs across composer instances and desktop windows via `localStorage`.
 */
// eslint-disable-next-line react-refresh/only-export-components
export function useComposerContactsOpen() {
  const open = useSyncExternalStore(subscribeComposerContactsOpen, readComposerContactsOpen, () => false)
  const setOpen = useCallback((next: boolean) => writeComposerContactsOpen(next), [])
  const toggle = useCallback(() => writeComposerContactsOpen(!readComposerContactsOpen()), [])
  return [open, setOpen, toggle] as const
}

/** Drag payload for contacts and contact groups dragged from the composer sidebar. */
export type SidebarContactDragData = {
  kind: 'sidebar-recipients'
  label: string
  recipients: Recipient[]
  isGroup?: boolean
}

type SidebarPersonItem = {
  key: string
  name: string | null
  address: string
  normalizedAddress: string
  emailLabel: string
  company: string
  title: string
  isStarred: boolean
  source: 'saved' | 'collected'
}

type SidebarGroupItem = {
  group: ContactGroup
  members: SidebarPersonItem[]
  recipients: Recipient[]
}

const TARGET_ROWS: readonly { row: RecipientRow; labelKey: 'composer:field.to' | 'composer:field.cc' | 'composer:field.bcc' }[] = [
  { row: 'to', labelKey: 'composer:field.to' },
  { row: 'cc', labelKey: 'composer:field.cc' },
  { row: 'bcc', labelKey: 'composer:field.bcc' },
]

const ROW_BADGE_KEY: Record<RecipientRow, 'composer:contacts.badgeTo' | 'composer:contacts.badgeCc' | 'composer:contacts.badgeBcc'> = {
  to: 'composer:contacts.badgeTo',
  cc: 'composer:contacts.badgeCc',
  bcc: 'composer:contacts.badgeBcc',
}

export type ComposerContactsSidebarProps = {
  client: MailxClient
  mode: 'docked' | 'overlay'
  hiddenWhileDragging?: boolean
  readOnly?: boolean
  targetRow: RecipientRow
  onTargetRowChange: (row: RecipientRow) => void
  rowByAddress: ReadonlyMap<string, RecipientRow>
  ownAddresses: ReadonlySet<string>
  onToggleRecipient: (recipient: Recipient) => void
  onAddGroup: (members: Recipient[]) => void
  onClose: () => void
}

function buildSavedItems(contacts: readonly Contact[]): {
  items: SidebarPersonItem[]
  addressSet: Set<string>
  byAddress: Map<string, SidebarPersonItem>
} {
  const sorted = [...contacts].sort((a, b) => {
    if (a.isStarred !== b.isStarred) return a.isStarred ? -1 : 1
    const nameA = a.displayName.trim() || primaryAddressOf(a)
    const nameB = b.displayName.trim() || primaryAddressOf(b)
    return compareContactNames(nameA, nameB)
  })
  const items: SidebarPersonItem[] = []
  const addressSet = new Set<string>()
  const byAddress = new Map<string, SidebarPersonItem>()
  for (const contact of sorted) {
    const orderedEmails = [...contact.emails].sort((a, b) => (a.isPrimary === b.isPrimary ? 0 : a.isPrimary ? -1 : 1))
    const displayName = contact.displayName.trim() || null
    for (const email of orderedEmails) {
      const address = email.address.trim()
      const normalized = address.toLowerCase()
      if (!address || !isValidAddress(address) || addressSet.has(normalized)) continue
      addressSet.add(normalized)
      const item: SidebarPersonItem = {
        key: `saved:${contact.id}:${normalized}`,
        name: displayName,
        address,
        normalizedAddress: normalized,
        emailLabel: orderedEmails.length > 1 ? email.label.trim() : '',
        company: contact.company.trim(),
        title: contact.title.trim(),
        isStarred: contact.isStarred,
        source: 'saved',
      }
      items.push(item)
      byAddress.set(normalized, item)
    }
  }
  return { items, addressSet, byAddress }
}

function buildRecentItems(
  recent: readonly CollectedContact[],
  savedByAddress: ReadonlyMap<string, SidebarPersonItem>,
  ownAddresses: ReadonlySet<string>,
): SidebarPersonItem[] {
  const seen = new Set<string>()
  const filtered: CollectedContact[] = []
  for (const item of recent) {
    const address = item.address.trim()
    const normalized = address.toLowerCase()
    if (!address || !isValidAddress(address)) continue
    if (ownAddresses.has(normalized) || seen.has(normalized)) continue
    seen.add(normalized)
    filtered.push(item)
  }
  filtered.sort((a, b) => {
    const aSent = a.sentCount > 0 ? 0 : 1
    const bSent = b.sentCount > 0 ? 0 : 1
    if (aSent !== bSent) return aSent - bSent
    const aTime = a.sentCount > 0 ? (a.lastSentAt ?? a.lastInteractionAt) : (a.lastReceivedAt ?? a.lastInteractionAt)
    const bTime = b.sentCount > 0 ? (b.lastSentAt ?? b.lastInteractionAt) : (b.lastReceivedAt ?? b.lastInteractionAt)
    if (aTime !== bTime) return bTime.localeCompare(aTime)
    const aCount = a.sentCount > 0 ? a.sentCount : a.receivedCount
    const bCount = b.sentCount > 0 ? b.sentCount : b.receivedCount
    if (aCount !== bCount) return bCount - aCount
    return a.address.localeCompare(b.address)
  })
  return filtered.slice(0, RECENT_CONTACTS_LIMIT).map((item) => {
    const address = item.address.trim()
    const normalized = address.toLowerCase()
    const saved = savedByAddress.get(normalized)
    if (saved) {
      return {
        ...saved,
        key: `recent:${normalized}`,
      }
    }
    return {
      key: `recent:${normalized}`,
      name: item.name?.trim() || null,
      address,
      normalizedAddress: normalized,
      emailLabel: '',
      company: '',
      title: '',
      isStarred: false,
      source: 'collected',
    }
  })
}

function buildCollectedItems(
  collected: readonly CollectedContact[],
  savedAddressSet: ReadonlySet<string>,
  ownAddresses: ReadonlySet<string>,
): SidebarPersonItem[] {
  const seen = new Set<string>()
  const filtered: CollectedContact[] = []
  for (const item of collected) {
    const address = item.address.trim()
    const normalized = address.toLowerCase()
    if (!address || !isValidAddress(address)) continue
    if (savedAddressSet.has(normalized) || ownAddresses.has(normalized) || seen.has(normalized)) continue
    seen.add(normalized)
    filtered.push(item)
  }
  filtered.sort((a, b) => {
    const scoreA = a.sentCount * 2 + a.receivedCount
    const scoreB = b.sentCount * 2 + b.receivedCount
    if (scoreA !== scoreB) return scoreB - scoreA
    return b.lastInteractionAt.localeCompare(a.lastInteractionAt)
  })
  return filtered.map((item) => {
    const address = item.address.trim()
    const normalized = address.toLowerCase()
    return {
      key: `collected:${normalized}`,
      name: item.name?.trim() || null,
      address,
      normalizedAddress: normalized,
      emailLabel: '',
      company: '',
      title: '',
      isStarred: false,
      source: 'collected',
    }
  })
}

function buildGroupItems(groups: readonly ContactGroup[], contacts: readonly Contact[]): SidebarGroupItem[] {
  const byId = new Map(contacts.map((contact) => [contact.id, contact]))
  const sortedGroups = [...groups].sort((a, b) => {
    if (a.sortOrder !== b.sortOrder) return a.sortOrder - b.sortOrder
    return compareContactNames(a.name, b.name)
  })
  return sortedGroups.map((group) => {
    const members: SidebarPersonItem[] = []
    const seen = new Set<string>()
    for (const memberId of group.memberContactIds) {
      const contact = byId.get(memberId)
      if (!contact) continue
      const primary = primaryAddressOf(contact).trim()
      const address = (primary && isValidAddress(primary))
        ? primary
        : (contact.emails.find((email) => isValidAddress(email.address.trim()))?.address.trim() ?? '')
      const normalized = address.toLowerCase()
      if (!address || seen.has(normalized)) continue
      seen.add(normalized)
      const displayName = contact.displayName.trim() || null
      members.push({
        key: `group:${group.id}:${contact.id}:${normalized}`,
        name: displayName,
        address,
        normalizedAddress: normalized,
        emailLabel: '',
        company: contact.company.trim(),
        title: contact.title.trim(),
        isStarred: contact.isStarred,
        source: 'saved',
      })
    }
    members.sort((a, b) => compareContactNames(a.name ?? a.address, b.name ?? b.address))
    const recipients: Recipient[] = members.map((member) => ({
      name: member.name,
      address: member.address,
      valid: true,
    }))
    return { group, members, recipients }
  })
}

function matchesPerson(item: SidebarPersonItem, query: string): boolean {
  if (!query) return true
  return (
    (item.name ? matchesTextOrPinyinInitials(item.name, query) : false)
    || matchesTextOrPinyinInitials(item.address, query)
    || (item.company ? matchesTextOrPinyinInitials(item.company, query) : false)
    || (item.title ? matchesTextOrPinyinInitials(item.title, query) : false)
    || (item.emailLabel ? matchesTextOrPinyinInitials(item.emailLabel, query) : false)
  )
}

/**
 * In-island right-hand Contacts Sidebar for `Composer`. Supports searching saved
 * contacts, auto-collected correspondents, and contact groups (including Chinese
 * Pinyin initials), dragging individuals or whole groups into To / Cc / Bcc, and
 * rapid click-to-add into the active target recipient row. Heavy background
 * queries (`listCollectedContacts` and `listContactGroups`) are deferred by one
 * macrotask on mount so initial editor paint and core draft IPCs dispatch first.
 */
export function ComposerContactsSidebar({
  client,
  mode,
  hiddenWhileDragging = false,
  readOnly = false,
  targetRow,
  onTargetRowChange,
  rowByAddress,
  ownAddresses,
  onToggleRecipient,
  onAddGroup,
  onClose,
}: ComposerContactsSidebarProps) {
  useTranslation('composer')
  const [tab, setTabState] = useState<SidebarTab>(readComposerContactsTab)
  const setTab = useCallback((next: SidebarTab) => {
    setTabState(next)
    writeComposerContactsTab(next)
  }, [])
  const [query, setQuery] = useState('')
  const [expandedGroups, setExpandedGroups] = useState<ReadonlySet<string>>(() => new Set())
  const [backgroundQueriesEnabled, setBackgroundQueriesEnabled] = useState(false)
  const asideRef = useRef<HTMLElement>(null)
  const searchRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    const timer = globalThis.setTimeout(() => setBackgroundQueriesEnabled(true), 0)
    return () => globalThis.clearTimeout(timer)
  }, [])

  const directory = useContactDirectory()
  const contactsFallbackQuery = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => client.listContacts(),
    enabled: !directory.ready,
  })
  const recentQuery = useQuery({
    queryKey: contactKeys.recent(RECENT_CONTACTS_LIMIT),
    queryFn: () => client.listCollectedContacts({
      limit: RECENT_CONTACTS_LIMIT,
      includeSaved: true,
      sort: 'recent',
    }),
    staleTime: 0,
    enabled: backgroundQueriesEnabled && tab === 'recent',
  })
  const groupsQuery = useQuery({
    queryKey: contactKeys.groups(),
    queryFn: () => client.listContactGroups(),
    enabled: backgroundQueriesEnabled && tab === 'groups',
  })
  const collectedQuery = useQuery({
    queryKey: contactKeys.collected(null),
    queryFn: () => client.listCollectedContacts({ limit: 200 }),
    enabled: backgroundQueriesEnabled && tab === 'all',
  })

  useEffect(() => {
    if (mode !== 'overlay') return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing || event.keyCode === 229) return
      const composer = asideRef.current?.closest('[data-slot="composer"]')
      if (composer) {
        const active = document.activeElement
        if (active instanceof Element && active !== document.body && !composer.contains(active)) return
        if (composer.querySelector('[data-stage="confirm"]')) return
      }
      if (document.querySelector('[role="dialog"][data-open], [role="alertdialog"][data-open], [role="dialog"][open], [role="menu"], [role="listbox"], [data-slot="popover-content"][data-open]')) {
        return
      }
      event.preventDefault()
      event.stopPropagation()
      onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [mode, onClose])

  const savedContacts = useMemo(
    () => (directory.ready ? directory.contacts : (contactsFallbackQuery.data ?? [])),
    [directory.ready, directory.contacts, contactsFallbackQuery.data],
  )
  const recent = useMemo(() => recentQuery.data ?? [], [recentQuery.data])
  const groups = useMemo(() => groupsQuery.data ?? [], [groupsQuery.data])
  const collected = useMemo(() => collectedQuery.data ?? [], [collectedQuery.data])

  const { items: savedItems, addressSet: savedAddressSet, byAddress: savedByAddress } = useMemo(
    () => buildSavedItems(savedContacts),
    [savedContacts],
  )
  const recentItems = useMemo(
    () => buildRecentItems(recent, savedByAddress, ownAddresses),
    [recent, savedByAddress, ownAddresses],
  )
  const collectedItems = useMemo(
    () => buildCollectedItems(collected, savedAddressSet, ownAddresses),
    [collected, savedAddressSet, ownAddresses],
  )
  const groupItems = useMemo(
    () => buildGroupItems(groups, savedContacts),
    [groups, savedContacts],
  )

  const trimmedQuery = query.trim()
  const filteredRecent = useMemo(
    () => (trimmedQuery ? recentItems.filter((item) => matchesPerson(item, trimmedQuery)) : recentItems),
    [recentItems, trimmedQuery],
  )
  const filteredSaved = useMemo(
    () => (trimmedQuery ? savedItems.filter((item) => matchesPerson(item, trimmedQuery)) : savedItems),
    [savedItems, trimmedQuery],
  )
  const filteredCollected = useMemo(
    () => (trimmedQuery ? collectedItems.filter((item) => matchesPerson(item, trimmedQuery)) : collectedItems),
    [collectedItems, trimmedQuery],
  )
  const filteredGroups = useMemo(() => {
    if (!trimmedQuery) return groupItems
    return groupItems.filter((entry) => (
      matchesTextOrPinyinInitials(entry.group.name, trimmedQuery)
      || entry.members.some((member) => matchesPerson(member, trimmedQuery))
    ))
  }, [groupItems, trimmedQuery])

  const toggleGroupExpanded = useCallback((groupId: string) => {
    setExpandedGroups((prev) => {
      const next = new Set(prev)
      if (next.has(groupId)) next.delete(groupId)
      else next.add(groupId)
      return next
    })
  }, [])

  const targetRowLabel = t(TARGET_ROWS.find((item) => item.row === targetRow)?.labelKey ?? 'composer:field.to')

  const savedLoading = !directory.ready && contactsFallbackQuery.isPending
  const savedError = !directory.ready && contactsFallbackQuery.isError
  const isRecentLoading = recentQuery.isPending
  const recentFailed = recentQuery.isError
  const collectedPending = collectedQuery.isPending
  const isAllLoading = (savedLoading && collectedPending) || (filteredSaved.length === 0 && collectedPending)
  const isGroupsLoading = groupsQuery.isPending || savedLoading
  const allFailed = (savedError && collectedQuery.isError) || (savedItems.length === 0 && collectedQuery.isError)
  const groupsFailed = groupsQuery.isError || savedError
  const retryAll = () => {
    if (!directory.ready) void contactsFallbackQuery.refetch()
    if (backgroundQueriesEnabled) {
      if (tab === 'recent') void recentQuery.refetch()
      else if (tab === 'all') void collectedQuery.refetch()
      else void groupsQuery.refetch()
    } else {
      setBackgroundQueriesEnabled(true)
    }
  }

  return (
    <aside
      ref={asideRef}
      data-slot="composer-contacts-sidebar"
      data-mode={mode}
      aria-label={t('composer:contacts.title')}
      className={cn(
        'flex min-h-0 flex-col overflow-hidden select-none',
        mode === 'docked'
          ? 'w-60 shrink-0 bg-muted/30'
          : 'absolute inset-y-2 right-2 z-30 w-60 rounded-2xl bg-background/95 shadow-lg ring-1 ring-foreground/10 backdrop-blur-sm transition-opacity duration-150 motion-reduce:transition-none',
        mode === 'overlay' && hiddenWhileDragging && 'pointer-events-none opacity-0',
      )}
    >
      {/* Header */}
      <div className="flex h-10 shrink-0 items-center justify-between gap-2 px-3 pt-1">
        <span className="truncate text-xs font-semibold text-foreground">{t('composer:contacts.title')}</span>
        <IconButton label={t('composer:contacts.close')} className="size-6" onClick={onClose}>
          <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
        </IconButton>
      </div>

      {/* Active target recipient row selector */}
      <div className="flex shrink-0 items-center gap-1.5 px-3 pb-2">
        <span className="shrink-0 text-[11px] text-muted-foreground">{t('composer:contacts.targetLabel')}</span>
        <div
          role="radiogroup"
          aria-label={t('composer:contacts.targetLabel')}
          className="flex min-w-0 flex-1 items-center gap-0.5 rounded-lg bg-muted/60 p-0.5"
        >
          {TARGET_ROWS.map(({ row, labelKey }, index) => {
            const active = targetRow === row
            return (
              <button
                key={row}
                type="button"
                role="radio"
                aria-checked={active}
                tabIndex={active ? 0 : -1}
                disabled={readOnly}
                onClick={() => onTargetRowChange(row)}
                onKeyDown={(event) => {
                  if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
                  event.preventDefault()
                  const delta = event.key === 'ArrowRight' ? 1 : -1
                  const next = TARGET_ROWS[(index + delta + TARGET_ROWS.length) % TARGET_ROWS.length]
                  onTargetRowChange(next.row)
                  const buttons = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="radio"]')
                  buttons?.[(index + delta + TARGET_ROWS.length) % TARGET_ROWS.length]?.focus()
                }}
                className={cn(
                  'h-6 min-w-0 flex-1 truncate rounded-md px-1.5 text-[11px] font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50',
                  active
                    ? 'bg-background text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {t(labelKey)}
              </button>
            )
          })}
        </div>
      </div>

      {/* Compact search box */}
      <div className="shrink-0 px-3 pb-2">
        <div className="relative flex items-center">
          <HugeiconsIcon
            icon={Search01Icon}
            className="pointer-events-none absolute left-2 size-3.5 text-muted-foreground"
            aria-hidden="true"
          />
          <input
            ref={searchRef}
            type="text"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape' && query) {
                event.preventDefault()
                event.stopPropagation()
                setQuery('')
              }
            }}
            placeholder={t('composer:contacts.searchPlaceholder')}
            aria-label={t('composer:contacts.searchPlaceholder')}
            autoComplete="off"
            spellCheck={false}
            className="h-7 w-full rounded-lg bg-background/80 pr-6 pl-7 text-xs text-foreground ring-1 ring-foreground/10 outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
          />
          {query && (
            <button
              type="button"
              aria-label={t('composer:contacts.clearSearch')}
              onClick={() => { setQuery(''); searchRef.current?.focus() }}
              className="absolute right-1 flex size-5 items-center justify-center rounded text-muted-foreground hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
            </button>
          )}
        </div>
      </div>

      {/* Recent / People / Groups tabs */}
      <div className="shrink-0 px-3 pb-2">
        <div role="tablist" aria-label={t('composer:contacts.title')} className="flex items-center gap-0.5 rounded-lg bg-muted/60 p-0.5">
          {([
            ['recent', 'composer:contacts.tabRecent'],
            ['all', 'composer:contacts.tabAll'],
            ['groups', 'composer:contacts.tabGroups'],
          ] as const).map(([key, labelKey], index, allTabs) => {
            const active = tab === key
            return (
              <button
                key={key}
                type="button"
                role="tab"
                aria-selected={active}
                tabIndex={active ? 0 : -1}
                onClick={() => setTab(key)}
                onKeyDown={(event) => {
                  if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
                  event.preventDefault()
                  const nextIndex = (index + (event.key === 'ArrowRight' ? 1 : -1) + allTabs.length) % allTabs.length
                  setTab(allTabs[nextIndex][0])
                  const buttons = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]')
                  buttons?.[nextIndex]?.focus()
                }}
                className={cn(
                  'h-6 min-w-0 flex-1 truncate rounded-md px-1.5 text-[11px] font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                  active
                    ? 'bg-background text-foreground shadow-2xs'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {t(labelKey)}
              </button>
            )
          })}
        </div>
      </div>

      {/* Scrollable list */}
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {tab === 'recent' ? (
          isRecentLoading ? (
            <PersonListSkeleton rows={5} />
          ) : recentFailed ? (
            <div className="px-1 py-2">
              <ErrorNotice
                message={t('composer:contacts.loadFailed')}
                detail={errorText(recentQuery.error)}
                actionLabel={t('composer:action.retry')}
                onAction={retryAll}
              />
            </div>
          ) : filteredRecent.length === 0 ? (
            <p className="px-2 py-8 text-center text-xs text-muted-foreground">
              {trimmedQuery ? t('composer:contacts.emptySearch') : t('composer:contacts.emptyRecent')}
            </p>
          ) : (
            <ul className="flex flex-col gap-0.5">
              {filteredRecent.map((item) => (
                <DraggablePersonRow
                  key={item.key}
                  item={item}
                  assignedRow={rowByAddress.get(item.normalizedAddress) ?? null}
                  disabled={readOnly}
                  onSelect={() => onToggleRecipient({ name: item.name, address: item.address, valid: true })}
                />
              ))}
            </ul>
          )
        ) : tab === 'all' ? (
          isAllLoading ? (
            <PersonListSkeleton rows={5} />
          ) : allFailed ? (
            <div className="px-1 py-2">
              <ErrorNotice
                message={t('composer:contacts.loadFailed')}
                detail={errorText(contactsFallbackQuery.error ?? collectedQuery.error)}
                actionLabel={t('composer:action.retry')}
                onAction={retryAll}
              />
            </div>
          ) : filteredSaved.length === 0 && filteredCollected.length === 0 ? (
            <p className="px-2 py-8 text-center text-xs text-muted-foreground">
              {trimmedQuery ? t('composer:contacts.emptySearch') : t('composer:contacts.empty')}
            </p>
          ) : (
            <div className="flex flex-col gap-3">
              {filteredSaved.length > 0 && (
                <section aria-label={t('composer:contacts.sectionSaved')} className="flex flex-col gap-0.5">
                  {(filteredCollected.length > 0 || collectedPending) && (
                    <h3 className="px-2 pb-0.5 text-[11px] font-medium text-muted-foreground">
                      {t('composer:contacts.sectionSaved')}
                    </h3>
                  )}
                  <ul className="flex flex-col gap-0.5">
                    {filteredSaved.map((item) => (
                      <DraggablePersonRow
                        key={item.key}
                        item={item}
                        assignedRow={rowByAddress.get(item.normalizedAddress) ?? null}
                        disabled={readOnly}
                        onSelect={() => onToggleRecipient({ name: item.name, address: item.address, valid: true })}
                      />
                    ))}
                  </ul>
                </section>
              )}
              {collectedPending ? (
                <section aria-label={t('composer:contacts.sectionCollected')} className="flex flex-col gap-0.5">
                  <h3 className="px-2 pb-0.5 text-[11px] font-medium text-muted-foreground">
                    {t('composer:contacts.sectionCollected')}
                  </h3>
                  <PersonListSkeleton rows={3} />
                </section>
              ) : filteredCollected.length > 0 && (
                <section aria-label={t('composer:contacts.sectionCollected')} className="flex flex-col gap-0.5">
                  <h3 className="px-2 pb-0.5 text-[11px] font-medium text-muted-foreground">
                    {t('composer:contacts.sectionCollected')}
                  </h3>
                  <ul className="flex flex-col gap-0.5">
                    {filteredCollected.map((item) => (
                      <DraggablePersonRow
                        key={item.key}
                        item={item}
                        assignedRow={rowByAddress.get(item.normalizedAddress) ?? null}
                        disabled={readOnly}
                        onSelect={() => onToggleRecipient({ name: item.name, address: item.address, valid: true })}
                      />
                    ))}
                  </ul>
                </section>
              )}
            </div>
          )
        ) : isGroupsLoading ? (
          <GroupListSkeleton rows={4} />
        ) : groupsFailed ? (
          <div className="px-1 py-2">
            <ErrorNotice
              message={t('composer:contacts.loadFailed')}
              detail={errorText(groupsQuery.error ?? contactsFallbackQuery.error)}
              actionLabel={t('composer:action.retry')}
              onAction={retryAll}
            />
          </div>
        ) : filteredGroups.length === 0 ? (
          <p className="px-2 py-8 text-center text-xs text-muted-foreground">
            {trimmedQuery ? t('composer:contacts.emptySearch') : t('composer:contacts.emptyGroups')}
          </p>
        ) : (
          <ul className="flex flex-col gap-1">
            {filteredGroups.map((entry) => {
              const expanded = Boolean(trimmedQuery) || expandedGroups.has(entry.group.id)
              return (
                <DraggableGroupRow
                  key={entry.group.id}
                  entry={entry}
                  expanded={expanded}
                  disabled={readOnly}
                  targetRowLabel={targetRowLabel}
                  rowByAddress={rowByAddress}
                  onToggleExpand={() => toggleGroupExpanded(entry.group.id)}
                  onAddGroup={() => onAddGroup(entry.recipients)}
                  onToggleMember={onToggleRecipient}
                />
              )
            })}
          </ul>
        )}
      </div>
    </aside>
  )
}

function DraggablePersonRow({
  item,
  assignedRow,
  disabled,
  indent = false,
  onSelect,
}: {
  item: SidebarPersonItem
  assignedRow: RecipientRow | null
  disabled: boolean
  indent?: boolean
  onSelect: () => void
}) {
  const draggedAt = useRef(0)
  const dragData = useMemo<SidebarContactDragData>(() => ({
    kind: 'sidebar-recipients',
    label: item.name || item.address,
    recipients: [{ name: item.name, address: item.address, valid: true }],
  }), [item.name, item.address])

  const { ref, isDragging } = useDraggable<SidebarContactDragData>({
    id: `composer-sidebar:${item.key}`,
    data: dragData,
    disabled,
  })

  useEffect(() => {
    if (!isDragging) return
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])

  const primaryLine = item.name || item.address
  const secondaryLine = item.name
    ? (item.emailLabel ? `${item.address} · ${item.emailLabel}` : item.address)
    : (item.emailLabel || '')

  return (
    <li className={cn(indent && 'pl-3')}>
      <button
        ref={ref}
        type="button"
        disabled={disabled}
        data-slot="sidebar-contact-row"
        data-dragging={isDragging || undefined}
        data-assigned-row={assignedRow ?? undefined}
        onClick={() => {
          if (Date.now() - draggedAt.current > 300) onSelect()
        }}
        className={cn(
          'flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors outline-none',
          'hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50',
          assignedRow && 'bg-primary/6 hover:bg-primary/10',
          isDragging && 'opacity-50',
        )}
      >
        <ContactAvatar name={item.name ?? ''} address={item.address} size="sm" />
        <span className="min-w-0 flex-1">
          <span className="flex items-center gap-1">
            <span className="truncate text-xs font-medium text-foreground">{primaryLine}</span>
            {item.isStarred && (
              <HugeiconsIcon icon={StarIcon} className="size-3 shrink-0 text-amber-500" fill="currentColor" aria-hidden="true" />
            )}
          </span>
          {secondaryLine && (
            <span className="block truncate text-[11px] text-muted-foreground">{secondaryLine}</span>
          )}
        </span>
        {assignedRow && (
          <span className="shrink-0 rounded bg-primary/12 px-1.5 py-0.5 text-[10px] font-medium text-primary">
            {t(ROW_BADGE_KEY[assignedRow])}
          </span>
        )}
      </button>
    </li>
  )
}

function DraggableGroupRow({
  entry,
  expanded,
  disabled,
  targetRowLabel,
  rowByAddress,
  onToggleExpand,
  onAddGroup,
  onToggleMember,
}: {
  entry: SidebarGroupItem
  expanded: boolean
  disabled: boolean
  targetRowLabel: string
  rowByAddress: ReadonlyMap<string, RecipientRow>
  onToggleExpand: () => void
  onAddGroup: () => void
  onToggleMember: (recipient: Recipient) => void
}) {
  useTranslation('composer')
  const draggedAt = useRef(0)
  const count = entry.recipients.length
  const dragLabel = t('composer:contacts.dragGroupCount', { name: entry.group.name, count })
  const dragData = useMemo<SidebarContactDragData>(() => ({
    kind: 'sidebar-recipients',
    label: dragLabel,
    recipients: entry.recipients,
    isGroup: true,
  }), [dragLabel, entry.recipients])

  const { ref, isDragging } = useDraggable<SidebarContactDragData>({
    id: `composer-sidebar:group:${entry.group.id}`,
    data: dragData,
    disabled: disabled || count === 0,
  })

  useEffect(() => {
    if (!isDragging) return
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])

  return (
    <li className="flex flex-col gap-0.5">
      <div className="flex items-center gap-0.5">
        <button
          type="button"
          aria-label={expanded
            ? t('composer:contacts.collapseGroup', { name: entry.group.name })
            : t('composer:contacts.expandGroup', { name: entry.group.name })}
          aria-expanded={expanded}
          disabled={count === 0}
          onClick={onToggleExpand}
          className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/5 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none disabled:opacity-40"
        >
          <HugeiconsIcon icon={expanded ? ArrowDown01Icon : ArrowRight01Icon} className="size-3.5" />
        </button>
        <button
          ref={ref}
          type="button"
          disabled={disabled || count === 0}
          data-slot="sidebar-group-row"
          data-dragging={isDragging || undefined}
          aria-label={t('composer:contacts.addGroup', { name: entry.group.name, row: targetRowLabel })}
          onClick={() => {
            if (Date.now() - draggedAt.current > 300) onAddGroup()
          }}
          className={cn(
            'flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors outline-none',
            'hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50',
            isDragging && 'opacity-50',
          )}
        >
          <span className="flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground">
            <HugeiconsIcon icon={Folder01Icon} className="size-3.5" aria-hidden="true" />
          </span>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-xs font-medium text-foreground">{entry.group.name}</span>
            <span className="block truncate text-[11px] text-muted-foreground">
              {t('composer:contacts.groupMembers', { count })}
            </span>
          </span>
        </button>
      </div>
      {expanded && entry.members.length > 0 && (
        <ul className="flex flex-col gap-0.5">
          {entry.members.map((member) => (
            <DraggablePersonRow
              key={member.key}
              item={member}
              assignedRow={rowByAddress.get(member.normalizedAddress) ?? null}
              disabled={disabled}
              indent
              onSelect={() => onToggleMember({ name: member.name, address: member.address, valid: true })}
            />
          ))}
        </ul>
      )}
    </li>
  )
}

const PERSON_SKELETON_WIDTHS = [
  ['w-20', 'w-32'],
  ['w-24', 'w-28'],
  ['w-16', 'w-36'],
  ['w-22', 'w-30'],
  ['w-18', 'w-34'],
] as const

function PersonListSkeleton({ rows }: { rows: number }) {
  return (
    <div
      data-slot="sidebar-contacts-skeleton"
      role="status"
      aria-label={t('composer:contacts.loading')}
      className="flex flex-col gap-1 py-0.5"
    >
      {Array.from({ length: rows }, (_, index) => {
        const [nameWidth, addressWidth] = PERSON_SKELETON_WIDTHS[index % PERSON_SKELETON_WIDTHS.length]
        return (
          <div key={index} className="flex items-center gap-2 rounded-lg px-2 py-1.5">
            <Skeleton className="size-6 shrink-0 rounded-full" />
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <Skeleton className={cn('h-2.5 rounded', nameWidth)} />
              <Skeleton className={cn('h-2 rounded', addressWidth)} />
            </div>
          </div>
        )
      })}
    </div>
  )
}

function GroupListSkeleton({ rows }: { rows: number }) {
  return (
    <div
      data-slot="sidebar-contacts-skeleton"
      role="status"
      aria-label={t('composer:contacts.loading')}
      className="flex flex-col gap-1 py-0.5"
    >
      {Array.from({ length: rows }, (_, index) => {
        const [nameWidth] = PERSON_SKELETON_WIDTHS[index % PERSON_SKELETON_WIDTHS.length]
        return (
          <div key={index} className="flex items-center gap-1.5 px-1 py-1.5">
            <Skeleton className="size-4 shrink-0 rounded" />
            <Skeleton className="size-6 shrink-0 rounded-full" />
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <Skeleton className={cn('h-2.5 rounded', nameWidth)} />
              <Skeleton className="h-2 w-12 rounded" />
            </div>
          </div>
        )
      })}
    </div>
  )
}

/** Floating drag preview pill rendered in Composer's `DragOverlay`. */
export function SidebarContactDragPreview({ data }: { data: SidebarContactDragData }) {
  return (
    <div className="pointer-events-none flex max-w-60 items-center gap-2 rounded-lg bg-popover px-2.5 py-1.5 text-xs font-medium text-popover-foreground shadow-lg ring-1 ring-border">
      {data.isGroup ? (
        <HugeiconsIcon
          icon={UserMultiple02Icon}
          className="size-3.5 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
      ) : data.recipients[0] ? (
        <ContactAvatar name={data.recipients[0].name ?? ''} address={data.recipients[0].address} size="sm" />
      ) : null}
      <span className="min-w-0 truncate">{data.label}</span>
    </div>
  )
}
