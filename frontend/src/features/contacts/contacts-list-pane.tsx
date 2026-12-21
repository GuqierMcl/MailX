import { useEffect, useMemo, useRef, useState, type FormEvent, type MouseEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useVirtualizer } from '@tanstack/react-virtual'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowDown01Icon,
  Cancel01Icon,
  Delete02Icon,
  Download04Icon,
  FlashIcon,
  Folder01Icon,
  Mail01Icon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  RefreshIcon,
  Search01Icon,
  SortByDown02Icon,
  StarIcon,
  Tick02Icon,
  UserIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import type { CollectedContact, Contact, ContactGroup } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Spinner } from '@/components/ui/spinner'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'
import { ContactAvatar } from './contact-card-editor'
import {
  primaryAddressOf,
  type ContactSortMode,
  type ContactVirtualRow,
} from './contacts-grouping'

export type ContactTab = 'all' | 'starred' | 'collected'

const HEADING_ROW_PX = 28
const CONTACT_ROW_PX = 60
const ACTION_ARM_MS = 200

export type ContactsListPaneProps = {
  contacts: readonly Contact[]
  contactsPending: boolean
  contactsError: unknown
  onRetryContacts: () => void
  groups: readonly ContactGroup[]
  groupsError: unknown
  onRetryGroups: () => void
  collected: readonly CollectedContact[]
  collectedPending: boolean
  collectedError: unknown
  onRetryCollected: () => void
  suppressions: readonly string[]
  suppressionsError: unknown
  onRetrySuppressions: () => void
  virtualRows: readonly ContactVirtualRow[]
  selectableIds: readonly string[]
  revealRequest?: { key: string; seq: number } | null
  priorityAddresses: ReadonlySet<string>
  tab: ContactTab
  onTabChange: (tab: ContactTab) => void
  activeGroupId: string | null
  onGroupFilterChange: (groupId: string | null) => void
  sort: ContactSortMode
  onSortChange: (sort: ContactSortMode) => void
  query: string
  onQueryChange: (query: string) => void
  searchInputRef: React.RefObject<HTMLInputElement | null>
  selectedContactId: string | null
  selectedCollectedAddress: string | null
  onSelectContact: (contact: Contact) => void
  onSelectCollected: (item: CollectedContact) => void
  selecting: boolean
  selectedIds: ReadonlySet<string>
  onEnterSelection: (initialId?: string) => void
  onExitSelection: () => void
  onToggleSelect: (id: string, range?: boolean) => void
  onSelectAll: (ids: readonly string[]) => void
  onDeselectAll: () => void
  busy: boolean
  onNewContact: () => void
  onImportVcard: () => void
  onExportVcard: (contactIds?: string[]) => void
  onImportCsv: () => void
  onExportCsv: (contactIds?: string[]) => void
  onCreateGroup: (name: string) => Promise<ContactGroup | null>
  onRenameGroup: (group: ContactGroup, name: string) => Promise<void>
  onDeleteGroupRequest: (group: ContactGroup) => void
  onComposeToGroup: (group: ContactGroup) => void
  onComposeTo: (contact: Contact) => void
  onToggleStar: (contact: Contact) => void
  onSaveCollected: (item: CollectedContact) => void
  onSuppressCollected: (item: CollectedContact) => void
  onRestoreSuppression: (address: string) => void
  onBatchAddToGroup: (groupId: string) => void
  onBatchRemoveFromGroup?: () => void
  onBatchCompose?: () => void
  batchComposeDisabled?: boolean
  onBatchMerge: () => void
  onBatchDelete: () => void
  onBatchSaveCollected: () => void
  onBatchSuppressCollected: () => void
}

export function ContactsListPane({
  contacts,
  contactsPending,
  contactsError,
  onRetryContacts,
  groups,
  groupsError,
  onRetryGroups,
  collected,
  collectedPending,
  collectedError,
  onRetryCollected,
  suppressions,
  suppressionsError,
  onRetrySuppressions,
  virtualRows,
  selectableIds,
  revealRequest,
  priorityAddresses,
  tab,
  onTabChange,
  activeGroupId,
  onGroupFilterChange,
  sort,
  onSortChange,
  query,
  onQueryChange,
  searchInputRef,
  selectedContactId,
  selectedCollectedAddress,
  onSelectContact,
  onSelectCollected,
  selecting,
  selectedIds,
  onEnterSelection,
  onExitSelection,
  onToggleSelect,
  onSelectAll,
  onDeselectAll,
  busy,
  onNewContact,
  onImportVcard,
  onExportVcard,
  onImportCsv,
  onExportCsv,
  onCreateGroup,
  onRenameGroup,
  onDeleteGroupRequest,
  onComposeToGroup,
  onComposeTo,
  onToggleStar,
  onSaveCollected,
  onSuppressCollected,
  onRestoreSuppression,
  onBatchAddToGroup,
  onBatchRemoveFromGroup,
  onBatchCompose,
  batchComposeDisabled = false,
  onBatchMerge,
  onBatchDelete,
  onBatchSaveCollected,
  onBatchSuppressCollected,
}: ContactsListPaneProps) {
  useTranslation('contacts')
  const viewportRef = useRef<HTMLDivElement>(null)
  const [groupMenuOpen, setGroupMenuOpen] = useState(false)
  const [newGroupName, setNewGroupName] = useState('')
  const [renamingGroupId, setRenamingGroupId] = useState<string | null>(null)
  const [renamingGroupName, setRenamingGroupName] = useState('')
  const [suppressionsOpen, setSuppressionsOpen] = useState(false)
  const [hoveredRowKey, setHoveredRowKey] = useState<string | null>(null)
  const [armedRowKey, setArmedRowKey] = useState<string | null>(null)
  const armTimerRef = useRef<number | null>(null)

  useEffect(() => () => {
    if (armTimerRef.current !== null) window.clearTimeout(armTimerRef.current)
  }, [])

  const armRow = (key: string) => {
    setHoveredRowKey(key)
    setArmedRowKey(null)
    if (armTimerRef.current !== null) window.clearTimeout(armTimerRef.current)
    armTimerRef.current = window.setTimeout(() => {
      armTimerRef.current = null
      setArmedRowKey(key)
    }, ACTION_ARM_MS)
  }

  const leaveRow = (key: string) => {
    setHoveredRowKey((cur) => (cur === key ? null : cur))
    setArmedRowKey((cur) => (cur === key ? null : cur))
    if (armTimerRef.current !== null) {
      window.clearTimeout(armTimerRef.current)
      armTimerRef.current = null
    }
  }

  const groupNameById = useMemo(() => new Map(groups.map((g) => [g.id, g.name])), [groups])
  const activeGroup = activeGroupId ? groups.find((g) => g.id === activeGroupId) ?? null : null
  const allSelected = selectableIds.length > 0 && selectableIds.every((id) => selectedIds.has(id))

  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: virtualRows.length,
    getScrollElement: () => viewportRef.current,
    getItemKey: (index) => virtualRows[index].key,
    estimateSize: (index) => (virtualRows[index]?.kind === 'heading' ? HEADING_ROW_PX : CONTACT_ROW_PX),
    measureElement: (el) => el.getBoundingClientRect().height || (virtualRows[Number(el.dataset.index)]?.kind === 'heading' ? HEADING_ROW_PX : CONTACT_ROW_PX),
    overscan: 8,
    initialRect: { width: 320, height: 640 },
    paddingStart: 4,
    paddingEnd: 12,
    gap: 2,
  })

  useEffect(() => {
    if (!revealRequest) return
    const idx = virtualRows.findIndex((row) => row.key === revealRequest.key)
    if (idx >= 0) virtualizer.scrollToIndex(idx, { align: 'auto' })
  }, [revealRequest, virtualRows, virtualizer])

  const submitNewGroup = async (event: FormEvent) => {
    event.preventDefault()
    const name = newGroupName.trim()
    if (!name) return
    const created = await onCreateGroup(name)
    if (created) setNewGroupName('')
  }

  const submitRenameGroup = async (event: FormEvent, group: ContactGroup) => {
    event.preventDefault()
    const name = renamingGroupName.trim()
    if (!name || name === group.name) {
      setRenamingGroupId(null)
      return
    }
    await onRenameGroup(group, name)
    setRenamingGroupId(null)
  }

  const handleRowClick = (id: string, event: MouseEvent, onNormalSelect: () => void) => {
    if (selecting) {
      onToggleSelect(id, event.shiftKey)
      return
    }
    if (event.metaKey || event.ctrlKey || event.shiftKey) {
      onEnterSelection(id)
      return
    }
    onNormalSelect()
  }

  const starredCount = useMemo(() => contacts.filter((c) => c.isStarred).length, [contacts])
  const selectedSavedCount = tab === 'collected' ? 0 : selectedIds.size

  return (
    <section className="flex h-full min-h-0 flex-col overflow-hidden bg-mail-list">
      {/* Row 1: h-12 compact header (or in-place batch selection bar) */}
      <div className="flex h-12 shrink-0 items-center gap-1.5 px-3">
        {selecting ? (
          <div role="toolbar" aria-label={t('contacts:selectHintBatch')} className="flex min-w-0 flex-1 items-center gap-1">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="-ml-1.5 h-7 shrink-0 px-2 text-xs"
              disabled={busy || selectableIds.length === 0}
              onClick={() => (allSelected ? onDeselectAll() : onSelectAll(selectableIds))}
            >
              {allSelected ? t('contacts:deselectAll') : t('contacts:selectAll')}
            </Button>
            <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground tabular-nums">
              {selectedIds.size > 0 ? t('contacts:selectedCount', { count: selectedIds.size }) : t('contacts:selectHintBatch')}
            </span>
            {tab === 'collected' ? (
              <>
                {onBatchCompose && (
                  <IconButton
                    label={t('contacts:batchCompose')}
                    disabled={busy || batchComposeDisabled}
                    onClick={onBatchCompose}
                  >
                    <HugeiconsIcon icon={Mail01Icon} className="size-4" />
                  </IconButton>
                )}
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="h-7 px-2 text-xs"
                  disabled={busy || selectedIds.size === 0}
                  onClick={onBatchSaveCollected}
                >
                  {t('contacts:batchSaveCollected')}
                </Button>
                <IconButton
                  label={t('contacts:batchSuppressCollected')}
                  disabled={busy || selectedIds.size === 0}
                  onClick={onBatchSuppressCollected}
                >
                  <HugeiconsIcon icon={Cancel01Icon} className="size-4" />
                </IconButton>
              </>
            ) : (
              <>
                {onBatchCompose && (
                  <IconButton
                    label={t('contacts:batchCompose')}
                    disabled={busy || batchComposeDisabled}
                    onClick={onBatchCompose}
                  >
                    <HugeiconsIcon icon={Mail01Icon} className="size-4" />
                  </IconButton>
                )}
                {(groups.length > 0 || (activeGroup && onBatchRemoveFromGroup)) && (
                  <DropdownMenu>
                    <DropdownMenuTrigger
                      disabled={busy || selectedSavedCount === 0}
                      aria-label={activeGroup && groups.length <= 1 ? t('contacts:removeFromCurrentGroup', { name: activeGroup.name }) : t('contacts:batchAddToGroup')}
                      className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
                    >
                      <HugeiconsIcon icon={Folder01Icon} className="size-4" />
                    </DropdownMenuTrigger>
                    <DropdownMenuContent align="end" className="w-44">
                      {activeGroup && onBatchRemoveFromGroup && (
                        <>
                          <DropdownMenuItem onClick={onBatchRemoveFromGroup}>
                            <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
                            <span className="truncate">{t('contacts:removeFromCurrentGroup', { name: activeGroup.name })}</span>
                          </DropdownMenuItem>
                          {groups.some((group) => group.id !== activeGroup.id) && <DropdownMenuSeparator />}
                        </>
                      )}
                      {groups
                        .filter((group) => !activeGroup || group.id !== activeGroup.id)
                        .map((group) => (
                          <DropdownMenuItem key={group.id} onClick={() => onBatchAddToGroup(group.id)}>
                            <HugeiconsIcon icon={UserIcon} className="size-3.5" />
                            <span className="truncate">{group.name}</span>
                          </DropdownMenuItem>
                        ))}
                    </DropdownMenuContent>
                  </DropdownMenu>
                )}
                {selectedSavedCount >= 2 && (
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    className="h-7 px-2 text-xs"
                    disabled={busy}
                    onClick={onBatchMerge}
                  >
                    {t('contacts:batchMerge')}
                  </Button>
                )}
                <DropdownMenu>
                  <DropdownMenuTrigger
                    disabled={busy || selectedSavedCount === 0}
                    aria-label={t('contacts:batchExport')}
                    className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground disabled:pointer-events-none disabled:opacity-40"
                  >
                    <HugeiconsIcon icon={Download04Icon} className="size-4" />
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuItem onClick={() => onExportVcard([...selectedIds])}>
                      {t('contacts:exportVcard')}
                    </DropdownMenuItem>
                    <DropdownMenuItem onClick={() => onExportCsv([...selectedIds])}>
                      {t('contacts:exportCsv')}
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
                <IconButton
                  label={t('contacts:batchDelete')}
                  disabled={busy || selectedSavedCount === 0}
                  onClick={onBatchDelete}
                  className="text-destructive hover:text-destructive"
                >
                  <HugeiconsIcon icon={Delete02Icon} className="size-4" />
                </IconButton>
              </>
            )}
            <Button type="button" size="sm" variant="ghost" className="h-7 shrink-0 px-2 text-xs font-medium" onClick={onExitSelection}>
              {t('contacts:done')}
            </Button>
          </div>
        ) : (
          <>
            <h1 className="-ml-1.5 flex min-w-0 flex-1 text-base leading-tight font-semibold">
              <Popover open={groupMenuOpen} onOpenChange={setGroupMenuOpen}>
                <PopoverTrigger
                  data-slot="contacts-group-trigger"
                  aria-label={t('contacts:groupFilterLabel')}
                  className="flex max-w-full min-w-0 cursor-pointer items-center gap-1 rounded-md px-1.5 py-1 text-base leading-tight font-semibold transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  <span className="min-w-0 truncate">{activeGroup ? activeGroup.name : t('contacts:title')}</span>
                  {activeGroup && (
                    <span className="shrink-0 text-xs font-normal text-muted-foreground tabular-nums">
                      {activeGroup.memberCount}
                    </span>
                  )}
                  <HugeiconsIcon icon={ArrowDown01Icon} className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                </PopoverTrigger>
                <PopoverContent align="start" sideOffset={6} className="w-72 gap-2 p-2.5">
                  <div className="flex flex-col gap-0.5">
                    <button
                      type="button"
                      onClick={() => {
                        onGroupFilterChange(null)
                        if (tab === 'collected') onTabChange('all')
                        setGroupMenuOpen(false)
                      }}
                      className={cn(
                        'flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs transition-colors hover:bg-foreground/5',
                        activeGroupId === null && tab !== 'collected' && 'mail-selected font-medium',
                      )}
                    >
                      <HugeiconsIcon icon={UserMultiple02Icon} className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="flex-1 truncate">{t('contacts:allGroups')}</span>
                      <span className="text-muted-foreground tabular-nums">{contacts.length}</span>
                    </button>
                  </div>

                  <div className="px-2 pt-1 text-[11px] font-medium text-muted-foreground">{t('contacts:groups')}</div>
                  {groupsError ? (
                    <ErrorNotice
                      message={t('contacts:loadFailed')}
                      detail={errorText(groupsError)}
                      actionLabel={t('contacts:retry')}
                      onAction={onRetryGroups}
                    />
                  ) : groups.length === 0 ? (
                    <p className="px-2 py-1 text-xs text-muted-foreground">{t('contacts:noGroups')}</p>
                  ) : (
                    <div className="flex max-h-52 flex-col gap-0.5 overflow-y-auto">
                      {groups.map((group) => (
                        renamingGroupId === group.id ? (
                          <form key={group.id} className="flex items-center gap-1 px-1 py-0.5" onSubmit={(e) => void submitRenameGroup(e, group)}>
                            <Input
                              autoFocus
                              value={renamingGroupName}
                              onChange={(e) => setRenamingGroupName(e.target.value)}
                              onKeyDown={(e) => {
                                if (e.key === 'Escape') {
                                  e.preventDefault()
                                  e.stopPropagation()
                                  setRenamingGroupId(null)
                                }
                              }}
                              aria-label={`${t('contacts:renameGroup')} ${group.name}`}
                              maxLength={80}
                              className="h-7 text-xs"
                            />
                            <Button type="submit" size="sm" className="h-7 px-2 text-xs" disabled={busy || !renamingGroupName.trim()}>
                              {t('contacts:save')}
                            </Button>
                          </form>
                        ) : (
                          <div key={group.id} className="group/grow flex items-center gap-0.5 rounded-lg pr-1 hover:bg-foreground/5">
                            <button
                              type="button"
                              onClick={() => {
                                onGroupFilterChange(group.id)
                                if (tab === 'collected') onTabChange('all')
                                setGroupMenuOpen(false)
                              }}
                              className={cn(
                                'flex min-w-0 flex-1 items-center gap-2 rounded-lg px-2 py-1.5 text-left text-xs transition-colors',
                                activeGroupId === group.id && 'mail-selected font-medium',
                              )}
                            >
                              <HugeiconsIcon icon={UserIcon} className="size-3.5 shrink-0 text-muted-foreground" />
                              <span className="min-w-0 flex-1 truncate">{group.name}</span>
                              <span className="text-muted-foreground tabular-nums">{group.memberCount}</span>
                            </button>
                            <div className="flex shrink-0 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover/grow:opacity-100">
                              <button
                                type="button"
                                aria-label={`${t('contacts:composeGroup')} ${group.name}`}
                                title={t('contacts:composeGroup')}
                                className="rounded p-1 text-muted-foreground hover:text-foreground"
                                onClick={() => { setGroupMenuOpen(false); onComposeToGroup(group) }}
                              >
                                <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
                              </button>
                              <button
                                type="button"
                                aria-label={`${t('contacts:renameGroup')} ${group.name}`}
                                title={t('contacts:renameGroup')}
                                className="rounded p-1 text-muted-foreground hover:text-foreground"
                                onClick={() => { setRenamingGroupId(group.id); setRenamingGroupName(group.name) }}
                              >
                                <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" />
                              </button>
                              <button
                                type="button"
                                aria-label={`${t('contacts:deleteGroup')} ${group.name}`}
                                title={t('contacts:deleteGroup')}
                                className="rounded p-1 text-muted-foreground hover:text-destructive"
                                onClick={() => { setGroupMenuOpen(false); onDeleteGroupRequest(group) }}
                              >
                                <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
                              </button>
                            </div>
                          </div>
                        )
                      ))}
                    </div>
                  )}

                  <form className="flex items-center gap-1 pt-1" onSubmit={(e) => void submitNewGroup(e)}>
                    <Input
                      value={newGroupName}
                      onChange={(e) => setNewGroupName(e.target.value)}
                      placeholder={t('contacts:newGroupInlinePlaceholder')}
                      aria-label={t('contacts:groupNamePlaceholder')}
                      maxLength={80}
                      className="h-7 text-xs"
                    />
                    <Button type="submit" size="sm" variant="secondary" className="h-7 shrink-0 px-2 text-xs" disabled={busy || !newGroupName.trim()}>
                      {t('contacts:create')}
                    </Button>
                  </form>
                </PopoverContent>
              </Popover>
              {activeGroup && (
                <button
                  type="button"
                  aria-label={t('contacts:clearGroupFilter')}
                  title={t('contacts:clearGroupFilter')}
                  onClick={() => onGroupFilterChange(null)}
                  className="ml-0.5 self-center rounded p-0.5 text-muted-foreground hover:bg-foreground/5 hover:text-foreground"
                >
                  <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
                </button>
              )}
            </h1>

            <div className="flex shrink-0 items-center gap-0.5">
              {selectableIds.length > 0 && (
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
                  onClick={() => onEnterSelection()}
                >
                  {t('contacts:select')}
                </Button>
              )}
              <DropdownMenu>
                <DropdownMenuTrigger
                  aria-label={t('contacts:moreActions')}
                  disabled={busy}
                  className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  <HugeiconsIcon icon={MoreHorizontalIcon} className="size-4" />
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="w-44">
                  <DropdownMenuItem onClick={onImportVcard}>
                    <HugeiconsIcon icon={Folder01Icon} className="size-3.5" />
                    <span>{t('contacts:importVcard')}</span>
                  </DropdownMenuItem>
                  <DropdownMenuItem onClick={() => onExportVcard()}>
                    <HugeiconsIcon icon={Download04Icon} className="size-3.5" />
                    <span>{t('contacts:exportVcard')}</span>
                  </DropdownMenuItem>
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onClick={onImportCsv}>
                    <HugeiconsIcon icon={Folder01Icon} className="size-3.5" />
                    <span>{t('contacts:importCsv')}</span>
                  </DropdownMenuItem>
                  <DropdownMenuItem onClick={() => onExportCsv()}>
                    <HugeiconsIcon icon={Download04Icon} className="size-3.5" />
                    <span>{t('contacts:exportCsv')}</span>
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
              <Button
                type="button"
                size="sm"
                className="h-7 gap-1 px-2 text-xs"
                onClick={onNewContact}
                aria-label={t('contacts:newContact')}
              >
                <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
                <span className="hidden sm:inline">{t('contacts:newContact')}</span>
              </Button>
            </div>
          </>
        )}
      </div>

      {/* Row 2: Search + segmented view pills + sort control */}
      <div className="flex shrink-0 flex-col gap-2 px-3 pb-2">
        <div className="relative">
          <HugeiconsIcon
            icon={Search01Icon}
            className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
            aria-hidden
          />
          <Input
            ref={searchInputRef}
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
            placeholder={t('contacts:searchPlaceholder')}
            aria-label={t('contacts:searchPlaceholder')}
            className="h-8 bg-background/70 pr-7 pl-8 text-xs"
          />
          {query && (
            <button
              type="button"
              aria-label={t('contacts:cancel')}
              onClick={() => onQueryChange('')}
              className="absolute top-1/2 right-2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground"
            >
              <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
            </button>
          )}
        </div>

        <div className="flex items-center justify-between gap-1.5">
          <div className="flex min-w-0 items-center gap-0.5 rounded-lg bg-foreground/5 p-0.5" role="tablist" aria-label={t('contacts:title')}>
            {(
              [
                ['all', t('contacts:allContacts'), contacts.length],
                ['starred', t('contacts:starred'), starredCount],
                ['collected', t('contacts:collected'), null],
              ] as const
            ).map(([key, label, count]) => {
              const active = tab === key
              return (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  onClick={() => onTabChange(key)}
                  className={cn(
                    'flex items-center gap-1 rounded-md px-2 py-1 text-xs transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                    active
                      ? 'bg-background font-medium text-foreground shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  <span className="truncate">{label}</span>
                  {count !== null && count > 0 && (
                    <span className="text-[10px] text-muted-foreground tabular-nums">{count}</span>
                  )}
                </button>
              )
            })}
          </div>

          {tab !== 'collected' && (
            <DropdownMenu>
              <DropdownMenuTrigger
                aria-label={t('contacts:sortLabel')}
                title={t('contacts:sortLabel')}
                className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <HugeiconsIcon icon={SortByDown02Icon} className="size-3.5" />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" className="w-44">
                {(
                  [
                    ['name', t('contacts:sortName')],
                    ['recent', t('contacts:sortRecent')],
                    ['frequency', t('contacts:sortFrequency')],
                    ['organization', t('contacts:sortOrganization')],
                  ] as const
                ).map(([mode, label]) => (
                  <DropdownMenuItem key={mode} onClick={() => onSortChange(mode)} className="justify-between">
                    <span>{label}</span>
                    {sort === mode && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 text-primary" />}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuContent>
            </DropdownMenu>
          )}
        </div>
      </div>

      {/* Virtualized contact list */}
      <div
        ref={viewportRef}
        data-slot="scroll-area-viewport"
        className="min-h-0 flex-1 overflow-y-auto px-2"
        role="list"
        aria-label={t('contacts:listLabel')}
      >
        {tab === 'collected' ? (
          collectedPending ? (
            <div className="flex justify-center p-6"><Spinner className="size-5" /></div>
          ) : collectedError ? (
            <div className="flex min-h-full flex-col p-3">
              <ErrorNotice
                layout="centered"
                message={t('contacts:loadFailed')}
                detail={errorText(collectedError)}
                actionLabel={t('contacts:retry')}
                onAction={onRetryCollected}
              />
            </div>
          ) : collected.length === 0 ? (
            <Empty className="p-4">
              <EmptyHeader>
                <EmptyMedia variant="icon"><HugeiconsIcon icon={Mail01Icon} /></EmptyMedia>
                <EmptyTitle>{t('contacts:emptyCollected')}</EmptyTitle>
                <EmptyDescription>{t('contacts:emptyCollectedHint')}</EmptyDescription>
              </EmptyHeader>
            </Empty>
          ) : (
            <div style={{ height: `${virtualizer.getTotalSize()}px`, position: 'relative', width: '100%' }}>
              {virtualizer.getVirtualItems().map((virtualItem) => {
                const row = virtualRows[virtualItem.index]
                if (!row || row.kind !== 'collected') return null
                const { item } = row
                const checked = selectedIds.has(item.address)
                const isSelected = !selecting && selectedCollectedAddress === item.address
                const isHovered = hoveredRowKey === row.key
                const actionsArmed = !isHovered || armedRowKey === row.key
                return (
                  <div
                    key={row.key}
                    data-index={virtualItem.index}
                    ref={virtualizer.measureElement}
                    role="listitem"
                    data-picked={checked || undefined}
                    style={{
                      position: 'absolute',
                      top: 0,
                      left: 0,
                      width: '100%',
                      transform: `translateY(${virtualItem.start}px)`,
                    }}
                    onMouseEnter={() => armRow(row.key)}
                    onMouseLeave={() => leaveRow(row.key)}
                    className={cn(
                      'mail-row group/row relative flex items-center gap-2.5 rounded-xl px-2.5 py-2 transition-colors',
                      checked
                        ? 'mail-pick ring-[1.5px] ring-inset ring-[var(--mail-selection-accent)]'
                        : isSelected
                          ? 'mail-selected'
                          : 'hover:bg-foreground/5',
                    )}
                  >
                    <button
                      type="button"
                      aria-label={t('contacts:select')}
                      onClick={(event) => {
                        event.stopPropagation()
                        if (selecting) onToggleSelect(item.address, event.shiftKey)
                        else onEnterSelection(item.address)
                      }}
                      className="relative shrink-0 rounded-full focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                    >
                      {checked ? (
                        <span className="flex size-8 items-center justify-center rounded-full bg-[var(--mail-selection-accent)] text-white">
                          <HugeiconsIcon icon={Tick02Icon} className="size-4" />
                        </span>
                      ) : (
                        <ContactAvatar name={item.name ?? ''} address={item.address} />
                      )}
                    </button>
                    <button
                      type="button"
                      role={selecting ? 'checkbox' : undefined}
                      aria-checked={selecting ? checked : undefined}
                      onClick={(event) => handleRowClick(item.address, event, () => onSelectCollected(item))}
                      className="min-w-0 flex-1 text-left focus-visible:outline-none"
                    >
                      <span className="block truncate text-sm font-medium">{item.name?.trim() || item.address}</span>
                      <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
                        <span className="min-w-0 flex-1 truncate">{item.address}</span>
                        <span className="shrink-0 text-[10px] tabular-nums">
                          {t('contacts:interactionSummary', { sent: item.sentCount, received: item.receivedCount })}
                        </span>
                      </span>
                    </button>
                    {!selecting && (
                      <div
                        className={cn(
                          'row-actions row-backing absolute inset-y-1 right-1.5 flex items-center gap-0.5 rounded-r-lg pl-1 opacity-0 transition-opacity group-hover/row:opacity-100 group-focus-within/row:opacity-100',
                          !actionsArmed && 'pointer-events-none',
                        )}
                      >
                        <IconButton
                          label={t('contacts:saveContact')}
                          className="size-6"
                          onClick={(event) => { event.stopPropagation(); onSaveCollected(item) }}
                        >
                          <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
                        </IconButton>
                        <IconButton
                          label={t('contacts:suppressSuggestion')}
                          className="size-6"
                          onClick={(event) => { event.stopPropagation(); onSuppressCollected(item) }}
                        >
                          <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
                        </IconButton>
                      </div>
                    )}
                  </div>
                )
              })}
            </div>
          )
        ) : contactsPending ? (
          <div className="flex justify-center p-6"><Spinner className="size-5" /></div>
        ) : contactsError ? (
          <div className="flex min-h-full flex-col p-3">
            <ErrorNotice
              layout="centered"
              message={t('contacts:loadFailed')}
              detail={errorText(contactsError)}
              actionLabel={t('contacts:retry')}
              onAction={onRetryContacts}
            />
          </div>
        ) : virtualRows.length === 0 ? (
          <Empty className="p-4">
            <EmptyHeader>
              <EmptyMedia variant="icon"><HugeiconsIcon icon={UserMultiple02Icon} /></EmptyMedia>
              <EmptyTitle>{contacts.length === 0 ? t('contacts:emptyContacts') : t('contacts:emptyList')}</EmptyTitle>
              <EmptyDescription>{t('contacts:emptyContactsHint')}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div style={{ height: `${virtualizer.getTotalSize()}px`, position: 'relative', width: '100%' }}>
            {virtualizer.getVirtualItems().map((virtualItem) => {
              const row = virtualRows[virtualItem.index]
              if (!row) return null
              if (row.kind === 'heading') {
                return (
                  <div
                    key={row.key}
                    style={{
                      position: 'absolute',
                      top: 0,
                      left: 0,
                      width: '100%',
                      transform: `translateY(${virtualItem.start}px)`,
                    }}
                    className="flex h-7 items-center gap-1.5 px-2.5 text-[11px] font-medium text-muted-foreground"
                  >
                    {row.starredHeading && <HugeiconsIcon icon={StarIcon} className="size-3 text-amber-500" aria-hidden />}
                    <span className="truncate">{row.label}</span>
                  </div>
                )
              }
              if (row.kind !== 'contact') return null
              const { contact } = row
              const primary = primaryAddressOf(contact)
              const extraEmailCount = Math.max(0, contact.emails.length - 1)
              const firstGroupName = contact.groupIds.map((gid) => groupNameById.get(gid)).find(Boolean) ?? null
              const extraGroupCount = Math.max(0, contact.groupIds.filter((gid) => groupNameById.has(gid)).length - 1)
              const isPriority = contact.emails.some((e) => priorityAddresses.has(e.address.toLowerCase()))
              const checked = selectedIds.has(contact.id)
              const isSelected = !selecting && selectedContactId === contact.id
              const isHovered = hoveredRowKey === row.key
              const actionsArmed = !isHovered || armedRowKey === row.key
              const orgPrefix = [contact.title.trim(), contact.company.trim()].filter(Boolean).join(' · ')
              const secondaryLine = orgPrefix ? `${orgPrefix} · ${primary}` : primary

              return (
                <div
                  key={row.key}
                  data-index={virtualItem.index}
                  ref={virtualizer.measureElement}
                  role="listitem"
                  data-picked={checked || undefined}
                  style={{
                    position: 'absolute',
                    top: 0,
                    left: 0,
                    width: '100%',
                    transform: `translateY(${virtualItem.start}px)`,
                  }}
                  onMouseEnter={() => armRow(row.key)}
                  onMouseLeave={() => leaveRow(row.key)}
                  className={cn(
                    'mail-row group/row relative flex items-center gap-2.5 rounded-xl px-2.5 py-2 transition-colors',
                    checked
                      ? 'mail-pick ring-[1.5px] ring-inset ring-[var(--mail-selection-accent)]'
                      : isSelected
                        ? 'mail-selected'
                        : 'hover:bg-foreground/5',
                  )}
                >
                  <button
                    type="button"
                    aria-label={t('contacts:select')}
                    onClick={(event) => {
                      event.stopPropagation()
                      if (selecting) onToggleSelect(contact.id, event.shiftKey)
                      else onEnterSelection(contact.id)
                    }}
                    className="relative shrink-0 rounded-full focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                  >
                    {checked ? (
                      <span className="flex size-8 items-center justify-center rounded-full bg-[var(--mail-selection-accent)] text-white">
                        <HugeiconsIcon icon={Tick02Icon} className="size-4" />
                      </span>
                    ) : (
                      <ContactAvatar name={contact.displayName} address={primary} />
                    )}
                  </button>

                  <button
                    type="button"
                    role={selecting ? 'checkbox' : undefined}
                    aria-checked={selecting ? checked : undefined}
                    onClick={(event) => handleRowClick(contact.id, event, () => onSelectContact(contact))}
                    className="min-w-0 flex-1 text-left focus-visible:outline-none"
                  >
                    <span className="flex items-center gap-1.5">
                      <span className="min-w-0 truncate text-sm font-medium">{contact.displayName}</span>
                      {contact.isStarred && (
                        <HugeiconsIcon icon={StarIcon} className="size-3 shrink-0 text-amber-500" fill="currentColor" aria-label={t('contacts:starredLabel')} />
                      )}
                      {isPriority && (
                        <HugeiconsIcon icon={FlashIcon} className="size-3 shrink-0 text-amber-500" aria-label={t('contacts:rulesPriority')} />
                      )}
                      {firstGroupName && !activeGroupId && (
                        <span className="inline-flex h-4 max-w-20 shrink-0 items-center truncate rounded-full bg-foreground/7 px-1.5 text-[10px] leading-none text-muted-foreground">
                          {firstGroupName}
                        </span>
                      )}
                      {extraGroupCount > 0 && !activeGroupId && (
                        <span className="shrink-0 text-[10px] text-muted-foreground tabular-nums">
                          {t('contacts:moreGroupsBadge', { count: extraGroupCount })}
                        </span>
                      )}
                    </span>
                    <span className="flex items-center gap-1 text-xs text-muted-foreground">
                      <span className="min-w-0 flex-1 truncate">{secondaryLine}</span>
                      {extraEmailCount > 0 && (
                        <span className="shrink-0 rounded-full bg-foreground/6 px-1.5 py-0.5 text-[10px] leading-none tabular-nums">
                          {t('contacts:moreEmailsBadge', { count: extraEmailCount })}
                        </span>
                      )}
                    </span>
                  </button>

                  {!selecting && (
                    <div
                      className={cn(
                        'row-actions row-backing absolute inset-y-1 right-1.5 flex items-center gap-0.5 rounded-r-lg pl-1 opacity-0 transition-opacity group-hover/row:opacity-100 group-focus-within/row:opacity-100',
                        !actionsArmed && 'pointer-events-none',
                      )}
                    >
                      <IconButton
                        label={t('contacts:compose')}
                        className="size-6"
                        onClick={(event) => { event.stopPropagation(); onComposeTo(contact) }}
                      >
                        <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
                      </IconButton>
                      <IconButton
                        label={t('contacts:starredLabel')}
                        className="size-6"
                        onClick={(event) => { event.stopPropagation(); onToggleStar(contact) }}
                      >
                        <HugeiconsIcon
                          icon={StarIcon}
                          className={cn('size-3.5', contact.isStarred && 'text-amber-500')}
                          fill={contact.isStarred ? 'currentColor' : 'none'}
                        />
                      </IconButton>
                    </div>
                  )}
                </div>
              )
            })}
          </div>
        )}
      </div>

      {/* Quiet footer entry for suppressed autocomplete addresses inside Collected view */}
      {tab === 'collected' && (suppressions.length > 0 || Boolean(suppressionsError)) && (
        <div className="shrink-0 px-3 py-2">
          {suppressionsError ? (
            <ErrorNotice
              message={t('contacts:loadFailed')}
              detail={errorText(suppressionsError)}
              actionLabel={t('contacts:retry')}
              onAction={onRetrySuppressions}
            />
          ) : (
            <button
              type="button"
              onClick={() => setSuppressionsOpen(true)}
              className="flex w-full items-center justify-between rounded-lg px-2.5 py-1.5 text-xs text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground"
            >
              <span>{t('contacts:suppressedManage', { count: suppressions.length })}</span>
              <HugeiconsIcon icon={ArrowDown01Icon} className="size-3.5 -rotate-90" aria-hidden />
            </button>
          )}
        </div>
      )}

      <Dialog open={suppressionsOpen} onOpenChange={setSuppressionsOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>{t('contacts:suppressedAddresses')}</DialogTitle>
            <DialogDescription>{t('contacts:emptyCollectedHint')}</DialogDescription>
          </DialogHeader>
          {suppressions.length === 0 ? (
            <p className="py-4 text-center text-xs text-muted-foreground">{t('contacts:suppressedEmpty')}</p>
          ) : (
            <ul className="flex max-h-72 flex-col gap-1 overflow-y-auto">
              {suppressions.map((address) => (
                <li key={address} className="flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs hover:bg-foreground/5">
                  <span className="min-w-0 flex-1 truncate text-foreground select-text">{address}</span>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-6 shrink-0 px-2 text-xs"
                    onClick={() => onRestoreSuppression(address)}
                  >
                    <HugeiconsIcon icon={RefreshIcon} className="size-3" />
                    {t('contacts:restoreSuggestion')}
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </DialogContent>
      </Dialog>
    </section>
  )
}
