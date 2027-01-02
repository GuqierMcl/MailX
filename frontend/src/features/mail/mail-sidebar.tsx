import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { errorText } from '@/i18n/errors'
import { Fragment, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { DragDropProvider, useDragDropMonitor, useDroppable } from '@dnd-kit/react'
import { isSortable, useSortable } from '@dnd-kit/react/sortable'
import { OptimisticSortingPlugin } from '@dnd-kit/dom/sortable'
import { Accessibility } from '@dnd-kit/dom'
import { move } from '@dnd-kit/helpers'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Add01Icon,
  Alert02Icon,
  Archive03Icon,
  ArrowDown01Icon,
  ArrowRight01Icon,
  ArrowUp01Icon,
  AtSignIcon,
  Bookmark02Icon,
  Clock01Icon,
  CloudDownloadIcon,
  CloudOffIcon,
  Delete02Icon,
  Download01Icon,
  File01Icon,
  FilterHorizontalIcon,
  Folder01Icon,
  FolderDownloadIcon,
  FolderExportIcon,
  InboxIcon,
  Layers01Icon,
  Mail01Icon,
  MailUpload01Icon,
  MoreHorizontalIcon,
  PaintBoardIcon,
  PauseCircleIcon,
  PencilEdit02Icon,
  PinIcon,
  PinOffIcon,
  PlayCircleIcon,
  RefreshIcon,
  SentIcon,
  Settings01Icon,
  SidebarLeftIcon,
  SpamIcon,
  StarIcon,
  SunriseIcon,
  Tick02Icon,
  UnavailableIcon,
  UnfoldLessIcon,
  UnfoldMoreIcon,
  Unlink04Icon,
  ViewIcon,
  ViewOffSlashIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import type { Account, AccountGroup, AccountSyncState, DefaultNetworkRoute, Folder, FolderOfflineEstimate, FolderOfflineStatus, FolderRole, MailTag, SidebarFolderStyle, SyncFailure } from '@/generated/accounts'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuAction,
  SidebarMenuBadge,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarMenuSkeleton,
  SidebarMenuSub,
} from '@/components/ui/sidebar'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { Spinner } from '@/components/ui/spinner'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import { toast } from '@/components/ui/toast'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import { cn } from '@/lib/utils'
import {
  archivedItemToken,
  buildFolderTree,
  countedUnread,
  countsUnread,
  deriveArchivedPlacement,
  findFolderNode,
  folderMarkReadStats,
  folderPathLabel,
  folderSubtreeHasInbox,
  folderWithDescendants,
  isArchivedItemToken,
  loadCollapsed,
  loadExpanded,
  partitionFolderTree,
  pinnedFolderLabel,
  resolveAccountRootEntries,
  saveCollapsed,
  saveExpanded,
  type AccountRootEntry,
  type ArchivedPlacementMap,
  type FolderNode,
} from './folder-tree'
import {
  ACCOUNT_DRAG_TYPE,
  dragExpandableAccountIds,
  GROUP_DRAG_TYPE,
  isSiblingDragData,
  MAIL_DRAG_TYPE,
  MAIL_POINTER_SENSOR,
  PINNED_DRAG_TYPE,
  siblingDragType,
  TAG_DRAG_TYPE,
  useMailDnd,
  type AccountDragData,
  type AccountGroupJoinDropData,
  type AccountUngroupDropData,
  type AutoExpandDropData,
  type GroupDragData,
  type MailDropOutcome,
  type PinnedDragData,
  type SiblingDragData,
  type SidebarDropData,
  type SidebarDropTarget,
  type TagDragData,
} from './folder-dnd'
import { folderLabel, mailboxAccountId, type Mailbox } from './mailbox'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar } from '@/features/accounts/account-mark'
import { accountProblem, needsTrust, type AccountProblem } from '@/features/accounts/account-status'
import { signInNeeded } from '@/features/accounts/sign-in-state'
import { visibleSyncFailure } from '@/features/accounts/sync-quiet'
import { syncFailureHint, syncFailureHintText } from '@/features/accounts/sync-guidance'
import { formatFullTime } from './format'
import { useManualSync } from './use-manual-sync'
import { removeAsUser } from './own-removals'
import { openIntent } from '@/features/outbox/use-compose'
import { MoveRecoveryDialog } from './move-recovery-dialog'
import { AccountContextMenu, type AccountGroupContextMenuConfig } from './account-context-menu'
import {
  MAX_ACCOUNT_GROUPS,
  accountGroupStorageKey,
  accountTreeToken,
  buildCanonicalState,
  dissolveAccountGroup,
  dissolveAllAccountGroups,
  groupTreeToken,
  moveAccountToGroup,
  planProviderAutoGroups,
  reconcileUndoAccountGroupState,
  reorderGroupMembers,
  reorderTopLevelAccountTree,
  resolveAccountTree,
  setAccountGroupColor,
  upsertAccountGroup,
  type AccountGroupState,
  type ResolvedAccountTreeGroup,
} from './account-groups'
import { AccountGroupDialog } from './account-group-dialog'
import {
  AccountGroupContextMenuItems,
  AccountGroupDropdownMenuItems,
  type AccountGroupMenuCallbacks,
} from './account-group-menus'
import { FolderContextMenu, type MarkAllReadMenuAction } from './folder-context-menu'
import { SidebarIcon } from './sidebar-icon'
import { useSidebarMotion } from './sidebar-motion'
import { COMPOSE_SHORTCUT, ROLE_ICONS, type MailSidebarProps } from './sidebar-shared'
import {
  allowedZonesForSidebarItem,
  findSidebarItemZone,
  isSidebarSectionCollapsed,
  mailboxToSidebarItemId,
  moveSidebarItemToZone,
  resolveSidebarLayout,
  resolveSidebarSections,
  setHideTagsSection,
  setPinnedOrder,
  setSidebarArchivedPlacement,
  setSidebarSectionCollapsed,
  setSidebarSections,
  togglePinnedTag,
  toSidebarSettings,
  type SidebarItemId,
  type SidebarSectionId,
  type SidebarZone,
} from './sidebar-layout'
import type { MarkScopeReadRequest } from './use-mark-scope-read'
import { LocalFolderDialog } from './local-folder-dialog'
import {
  DeleteFolderDialog,
  EmptyFolderDialog,
  FolderNameDialog,
  PinnedAliasDialog,
} from './folder-dialogs'
import { ClearFolderOfflineDialog, FolderOfflineDownloadDialog } from './folder-offline-dialogs'
import { FolderTransferDialog, type FolderTransferRequest } from './folder-transfer-dialog'
import { useOfflineDownload } from './use-offline-download'
import { canManageRemoteFolders, isGmailAccount } from './folder-capabilities'
import { exportLocalFolder, importIntoLocalFolder } from './local-folder-actions'
import { TagDot } from './tag-badge'
import { nextTagColor, TAG_COLORS } from './tag-utils'
import { WebSidebarAccountMenu } from '@/features/web-auth/web-account-security'
import { TagDialog } from './tag-dialog'

const EMPTY_ARCHIVED_PLACEMENT: ArchivedPlacementMap = {}

/** What the right-click menu can do with a folder. */
type FolderManageAction = 'import' | 'export' | 'backupToLocal' | 'newSubfolder' | 'rename' | 'delete' | 'empty'

/** Local sidebar preference actions (pin/unpin, alias, hide/unhide, pause/resume sync). */
type FolderPreferenceAction = 'pin' | 'unpin' | 'pinnedAlias' | 'hide' | 'unhide' | 'pauseSync' | 'resumeSync'

type PinnedEntry =
  | { kind: 'folder'; key: string; sortId: string; folder: Folder }
  | { kind: 'tag'; key: string; sortId: string; tag: MailTag }

/** Offline download actions available in a folder's context menu. */
type FolderOfflineAction = 'toggle' | 'download' | 'clear'

function offlinePercent(status: FolderOfflineStatus) {
  if (status.total <= 0) return 0
  return Math.min(100, Math.round((status.done / status.total) * 100))
}

function offlinePauseLabel(reason: NonNullable<FolderOfflineStatus['pauseReason']>) {
  switch (reason) {
    case 'syncPaused': return t('mail:folderOfflinePausedSync')
    case 'network': return t('mail:folderOfflinePausedNetwork')
    case 'authentication': return t('mail:folderOfflinePausedAuth')
    case 'providerPolicy': return t('mail:folderOfflinePausedPolicy')
    case 'protocol': return t('mail:folderOfflinePausedProtocol')
    case 'storage': return t('mail:folderOfflinePausedStorage')
  }
}

function offlineStatusLabel(status: FolderOfflineStatus) {
  if (status.phase === 'downloading') {
    return t('mail:folderOfflineStatusDownloading', { percent: offlinePercent(status) })
  }
  if (status.phase === 'paused') {
    return t('mail:folderOfflineStatusPaused', {
      reason: offlinePauseLabel(status.pauseReason ?? 'syncPaused'),
    })
  }
  if (status.phase === 'complete') {
    return t('mail:folderOfflineStatusReady', { done: status.done, total: status.total })
  }
  return t('mail:folderOfflineStatusIdle', { done: status.done, total: status.total })
}

function offlineRowLabel(status: FolderOfflineStatus) {
  if (status.total === 0 && status.done === 0) return undefined
  if (status.phase === 'downloading') {
    return t('mail:folderOfflineStatusDownloading', { percent: offlinePercent(status) })
  }
  if (status.phase === 'paused') return t('mail:folderOfflineRowPaused')
  if (status.phase === 'complete' || status.done > 0) {
    return t('mail:folderOfflineStatusReady', { done: status.done, total: status.total })
  }
  return undefined
}

function offlineFailureLabel(status: FolderOfflineStatus) {
  const reasons = (status.failureReasons ?? []).map((entry) => {
    const label = entry.code === 'tooLarge'
      ? t('mail:folderOfflineFailureTooLarge')
      : entry.code === 'corrupt'
        ? t('mail:folderOfflineFailureCorrupt')
        : entry.code === 'parse'
          ? t('mail:folderOfflineFailureParse')
          : entry.code === 'protocol'
            ? t('mail:folderOfflineFailureProtocol')
            : entry.code === 'stale'
              ? t('mail:folderOfflineFailureStale')
              : entry.code
    return t('mail:folderOfflineFailureReason', { label, count: entry.count })
  }).join(t('mail:folderOfflineFailureJoiner'))
  return reasons
    ? t('mail:folderOfflineStatusFailedWithReasons', { failed: status.failed, reasons })
    : t('mail:folderOfflineStatusFailed', { failed: status.failed })
}

function offlineTooltip(status: FolderOfflineStatus) {
  const lines = [offlineStatusLabel(status)]
  if (status.failed > 0) lines.push(offlineFailureLabel(status))
  return lines.join(' · ')
}

/** Compact offline progress indicator on a folder row; full details live in the tooltip and menu. */
function FolderOfflineRowIndicator({ status }: { status?: FolderOfflineStatus }) {
  if (!status) return null
  const label = offlineRowLabel(status)
  const failed = status.failed
  if (!label && failed === 0) return null
  return (
    <>
      {label && (
        <span
          className="shrink-0 text-[10px] text-muted-foreground tabular-nums"
          aria-label={offlineTooltip(status)}
        >
          {label}
        </span>
      )}
      {failed > 0 && (
        <span
          className="shrink-0 text-[10px] text-destructive tabular-nums"
          title={offlineFailureLabel(status)}
          aria-label={offlineFailureLabel(status)}
        >
          {t('mail:folderOfflineRowFailed', { count: failed })}
        </span>
      )}
    </>
  )
}

/** Submenu with the keep-offline switch, one-shot download, progress and cache clear. */
function FolderOfflineMenu({
  folder,
  status,
  onAction,
}: {
  folder: Folder
  status?: FolderOfflineStatus
  onAction: (folder: Folder, action: FolderOfflineAction) => void
}) {
  return (
    <ContextMenuSub>
      <ContextMenuSubTrigger>
        <HugeiconsIcon icon={CloudDownloadIcon} />
        <span className="flex-1">{t('mail:folderMenu.offline')}</span>
        {status && (
          <span className="ml-1 text-xs text-muted-foreground tabular-nums">{offlinePercent(status)}%</span>
        )}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent className="w-64">
        {status && (
          <>
            <div className="px-2 py-1.5 text-xs text-muted-foreground" role="presentation">
              {t('mail:folderOfflineCount', { count: status.total })}
            </div>
            <div className="flex flex-col gap-1 px-2 pb-1.5 text-xs" role="presentation">
              <div className="flex items-center justify-between gap-3">
                <span>{offlineStatusLabel(status)}</span>
                <span className="tabular-nums text-muted-foreground">{t('mail:folderOfflineReadyCountShort', { count: status.done })}</span>
              </div>
              <div className="h-1 overflow-hidden rounded-full bg-muted" aria-hidden>
                <div className="h-full rounded-full bg-primary" style={{ width: `${offlinePercent(status)}%` }} />
              </div>
              {status.failed > 0 && <p className="text-destructive">{offlineFailureLabel(status)}</p>}
            </div>
            <ContextMenuSeparator />
          </>
        )}
        <ContextMenuItem onClick={() => onAction(folder, 'toggle')}>
          <HugeiconsIcon icon={folder.keepOffline ? CloudOffIcon : CloudDownloadIcon} />
          {folder.keepOffline ? t('mail:folderMenu.offlineDisable') : t('mail:folderMenu.offlineEnable')}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => onAction(folder, 'download')}>
          <HugeiconsIcon icon={Download01Icon} />
          {t('mail:folderMenu.offlineDownloadNow')}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem
          variant="destructive"
          disabled={!folder.keepOffline && !(status && (status.bytes > 0 || status.done > 0 || status.failed > 0))}
          onClick={() => onAction(folder, 'clear')}
        >
          <HugeiconsIcon icon={Delete02Icon} />
          {t('mail:folderMenu.offlineClear')}
        </ContextMenuItem>
        {folder.syncPaused && (
          <p className="px-2 py-1.5 text-xs text-muted-foreground">{t('mail:folderOfflinePausedSync')}</p>
        )}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )
}

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

const SPECIAL_ROLE_OPTIONS = ['archive', 'sent', 'drafts', 'junk', 'trash'] as const
type SpecialRoleOption = (typeof SPECIAL_ROLE_OPTIONS)[number]

function specialRoleLabel(role: SpecialRoleOption): string {
  switch (role) {
    case 'archive': return t('accounts:specialFoldersRoleArchive')
    case 'sent': return t('accounts:specialFoldersRoleSent')
    case 'drafts': return t('accounts:specialFoldersRoleDrafts')
    case 'junk': return t('accounts:specialFoldersRoleJunk')
    case 'trash': return t('accounts:specialFoldersRoleTrash')
  }
}

export function MailSidebar(props: MailSidebarProps) {
  const { hasProvider } = useMailDnd()
  if (hasProvider) {
    return <MailSidebarInner {...props} />
  }
  return (
    <DragDropProvider
      sensors={[MAIL_POINTER_SENSOR]}
      plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
    >
      <MailSidebarInner {...props} />
    </DragDropProvider>
  )
}

function MailSidebarInner({ profileScopeKey, accounts, folders, loading, syncStates, defaultNetworkRoute, mailbox, onSelect, onOpenAccounts, onOpenSettings, onOpenWebAccount, onCompose, composing = false, draftCount, draftCountsByAccount, outboxCount, outboxCountsByAccount, reminders, showBlocked = false, onRefresh, onReorderAccounts, allRemoteAccounts: externalAllRemoteAccounts, accountGroups = [], accountTreeOrder = [], onUpdateAccountGroups, onOpenAccountGroupDialog, onGroupAccountsByProvider, onDissolveAccountGroup, onDissolveAllAccountGroups, onChangeAccountColor, notificationsEnabled, mutedAccountIds, onToggleAccountMute, client, onFoldersChanged, onMarkScopeRead, tags = [], onCreateTag, onUpdateTag, onDeleteTag, onReorderTags, onCreateRuleFromTag, offlineStatuses: externalOfflineStatuses, globalOfflineActive = false, sidebar, onUpdateSidebar, onCustomizeSidebar, sidebarMotion = 'full', sidebarFolderStyle = 'standard' }: MailSidebarProps) {
  useTranslation()
  const reducedMotion = usePrefersReducedMotion()
  const { activeMailDrag } = useMailDnd()
  const [sortingFolders, setSortingFolders] = useState(false)
  const dragging = Boolean(activeMailDrag) || sortingFolders
  const motionRoot = useSidebarMotion(reducedMotion || dragging, sidebarMotion)
  const [prevScopeKey, setPrevScopeKey] = useState(profileScopeKey)
  const [swapPhase, setSwapPhase] = useState<'a' | 'b' | null>(null)
  if (profileScopeKey !== undefined && profileScopeKey !== prevScopeKey) {
    setPrevScopeKey(profileScopeKey)
    setSwapPhase((current) => (current === 'a' ? 'b' : 'a'))
  }
  const [historyId, setHistoryId] = useState<string | null>(null)
  const historyAccount = accounts.find((a) => a.id === historyId)
  const [creatingLocalFolder, setCreatingLocalFolder] = useState(false)
  const [creatingLocalParent, setCreatingLocalParent] = useState<Folder | null>(null)
  const [creatingRemoteFolder, setCreatingRemoteFolder] = useState<{ account: Account; parent: Folder | null } | null>(null)
  const [renamingFolder, setRenamingFolder] = useState<Folder | null>(null)
  const [aliasingFolder, setAliasingFolder] = useState<Folder | null>(null)
  const [offlineDialog, setOfflineDialog] = useState<{ folder: Folder; mode: 'keepOffline' | 'download'; estimate: FolderOfflineEstimate } | null>(null)
  const [clearingOfflineFolder, setClearingOfflineFolder] = useState<Folder | null>(null)
  const [transferRequest, setTransferRequest] = useState<FolderTransferRequest | null>(null)
  const internalOfflineStatuses = useOfflineDownload(externalOfflineStatuses ? undefined : client)
  const offlineStatuses = externalOfflineStatuses ?? internalOfflineStatuses
  const [deletingFolder, setDeletingFolder] = useState<Folder | null>(null)
  const [emptyingFolder, setEmptyingFolder] = useState<Folder | null>(null)
  const [busyFolder, setBusyFolder] = useState<string | null>(null)
  const [showHiddenByAccount, setShowHiddenByAccount] = useState<Set<string>>(() => new Set())
  const [pinnedPreview, setPinnedPreview] = useState<PinnedEntry[] | null>(null)
  const [tagPreview, setTagPreview] = useState<MailTag[] | null>(null)
  const [accountPreview, setAccountPreview] = useState<Account[] | null>(null)
  const [accountGroupPreview, setAccountGroupPreview] = useState<{
    accountGroups: AccountGroup[]
    accountTreeOrder: string[]
  } | null>(null)
  const [draggingAccountGroupId, setDraggingAccountGroupId] = useState<string | null | undefined>(undefined)
  const [draggingGroupId, setDraggingGroupId] = useState<string | null>(null)
  const [joinTargetGroupId, setJoinTargetGroupId] = useState<string | null>(null)
  const [localGroupDialog, setLocalGroupDialog] = useState<{
    mode: 'create' | 'edit'
    editingGroupId?: string | null
    initialAccountIds?: string[]
  } | null>(null)
  const [localArchivedPlacement, setLocalArchivedPlacement] = useState<ArchivedPlacementMap>(() => ({}))
  const archivedPlacement: ArchivedPlacementMap = onUpdateSidebar
    ? (sidebar?.archivedPlacement ?? EMPTY_ARCHIVED_PLACEMENT)
    : localArchivedPlacement
  const sidebarRef = useRef(sidebar)
  useEffect(() => { sidebarRef.current = sidebar }, [sidebar])
  const archivedPlacementRef = useRef(archivedPlacement)
  useEffect(() => { archivedPlacementRef.current = archivedPlacement }, [archivedPlacement])
  const updateArchivedPlacement = useCallback((accountId: string, anchor: string | undefined) => {
    if (onUpdateSidebar) {
      const nextSidebar = setSidebarArchivedPlacement(sidebarRef.current, accountId, anchor)
      sidebarRef.current = nextSidebar
      archivedPlacementRef.current = nextSidebar.archivedPlacement ?? EMPTY_ARCHIVED_PLACEMENT
      onUpdateSidebar(nextSidebar)
      return
    }
    setLocalArchivedPlacement((current) => {
      const next = { ...current }
      if (anchor === undefined) delete next[accountId]
      else next[accountId] = anchor
      archivedPlacementRef.current = next
      return next
    })
  }, [onUpdateSidebar])
  const [localCollapsedSections, setLocalCollapsedSections] = useState<Set<SidebarSectionId>>(() => new Set())
  const [siblingPreview, setSiblingPreview] = useState<{ groupKey: string; ids: string[] } | null>(null)
  const [creatingTag, setCreatingTag] = useState(false)
  const [editingTag, setEditingTag] = useState<MailTag | null>(null)
  const [removingTag, setRemovingTag] = useState<MailTag | null>(null)
  const [busyTag, setBusyTag] = useState(false)
  // The local container has no inbox and its own group at the foot of the list.
  const remoteAccounts = useMemo(
    () => accounts.filter((account) => account.authentication.kind !== 'local'),
    [accounts],
  )
  const allRemoteAccounts = useMemo(
    () => (externalAllRemoteAccounts ?? remoteAccounts).filter((account) => account.authentication.kind !== 'local'),
    [externalAllRemoteAccounts, remoteAccounts],
  )
  const allRemoteAccountsRef = useRef(allRemoteAccounts)
  useEffect(() => { allRemoteAccountsRef.current = allRemoteAccounts }, [allRemoteAccounts])
  const isProfileFiltered = Boolean(profileScopeKey && profileScopeKey !== 'all')
    || Boolean(externalAllRemoteAccounts && allRemoteAccounts.length !== remoteAccounts.length)
  const visibleRemoteAccountIds = useMemo(
    () => (isProfileFiltered ? new Set(remoteAccounts.map((account) => account.id)) : null),
    [isProfileFiltered, remoteAccounts],
  )
  const displayedRemoteAccounts = useMemo(() => {
    if (!accountPreview) return remoteAccounts
    const currentById = new Map(remoteAccounts.map((account) => [account.id, account]))
    if (accountPreview.length !== currentById.size || accountPreview.some((account) => !currentById.has(account.id))) {
      return remoteAccounts
    }
    return accountPreview.map((account) => currentById.get(account.id) ?? account)
  }, [accountPreview, remoteAccounts])
  const effectiveAccountGroups = accountGroupPreview?.accountGroups ?? accountGroups
  const effectiveAccountTreeOrder = accountGroupPreview?.accountTreeOrder ?? accountTreeOrder
  const accountTree = useMemo(
    () => resolveAccountTree({
      allRemoteAccounts: allRemoteAccounts.length > 0 ? allRemoteAccounts : displayedRemoteAccounts,
      visibleAccountIds: visibleRemoteAccountIds,
      accountGroups: effectiveAccountGroups,
      accountTreeOrder: effectiveAccountTreeOrder,
    }),
    [allRemoteAccounts, displayedRemoteAccounts, effectiveAccountGroups, effectiveAccountTreeOrder, visibleRemoteAccountIds],
  )
  const visibleGroups = useMemo(
    () => accountTree.visibleNodes
      .filter((node): node is ResolvedAccountTreeGroup => node.kind === 'group')
      .map((node) => node.group),
    [accountTree.visibleNodes],
  )
  const canCreateGroup = accountGroups.length < MAX_ACCOUNT_GROUPS
  const showAccountGroupControls = Boolean(onUpdateAccountGroups) && (remoteAccounts.length >= 2 || visibleGroups.length > 0)
  const autoGroupPlan = useMemo(
    () => (showAccountGroupControls ? planProviderAutoGroups({
      allRemoteAccounts,
      visibleAccountIds: visibleRemoteAccountIds,
      accountGroups,
      accountTreeOrder,
    }) : null),
    [accountGroups, accountTreeOrder, allRemoteAccounts, showAccountGroupControls, visibleRemoteAccountIds],
  )
  const canAutoGroup = Boolean(autoGroupPlan && autoGroupPlan.newGroups.length > 0)
  const localAccounts = accounts.filter((account) => account.authentication.kind === 'local')
  const accountsById = useMemo(() => new Map(accounts.map((account) => [account.id, account])), [accounts])
  const foldersById = useMemo(() => new Map(folders.map((folder) => [folder.id, folder])), [folders])
  const [collapsed, setCollapsed] = useState(loadCollapsed)
  const toggle = (id: string, open: boolean) => {
    setCollapsed((prev) => {
      const next = new Set(prev)
      if (open) next.delete(id)
      else next.add(id)
      saveCollapsed(next)
      return next
    })
  }
  const toggleHiddenFolders = (accountId: string) => {
    setShowHiddenByAccount((current) => {
      const next = new Set(current)
      if (next.has(accountId)) next.delete(accountId)
      else next.add(accountId)
      return next
    })
  }

  // Folder dialogs (create, rename, delete, empty) stay in the modals below;
  // local import/export run inline with host file dialogs.
  const runFolderAction = (folder: Folder, action: FolderManageAction) => {
    if (action === 'newSubfolder') {
      if (folder.origin === 'local') {
        setCreatingLocalParent(folder)
        setCreatingLocalFolder(true)
      } else {
        const account = accountsById.get(folder.accountId)
        if (account) setCreatingRemoteFolder({ account, parent: folder })
      }
      return
    }
    if (action === 'rename') {
      setRenamingFolder(folder)
      return
    }
    if (action === 'delete') {
      setDeletingFolder(folder)
      return
    }
    if (action === 'empty') {
      setEmptyingFolder(folder)
      return
    }
    if (action === 'backupToLocal') {
      setTransferRequest({ kind: 'backup', folder })
      return
    }
    if (action === 'export' && folder.origin === 'remote') {
      setTransferRequest({ kind: 'export', folder })
      return
    }
    if (!client || busyFolder) return
    setBusyFolder(folder.id)
    const refresh = onFoldersChanged ?? (() => {})
    const work = action === 'import'
      ? importIntoLocalFolder(client, folder, refresh)
      : exportLocalFolder(client, folder)
    void work
      .catch((cause) => toast.error(t('mail:localFolderFailed'), { description: errorText(cause) }))
      .finally(() => setBusyFolder(null))
  }

  const assignFolderRole = (folder: Folder, role: SpecialRoleOption | null) => {
    if (!client || busyFolder) return
    setBusyFolder(folder.id)
    const work = role === null
      ? client.setFolderRoleOverride(folder.accountId, folder.role, null).then(() => {
        toast.success(t('mail:folderRoleReset', { folder: folder.name }))
      })
      : client.setFolderRoleOverride(folder.accountId, role, folder.id).then(() => {
        toast.success(t('mail:folderRoleAssigned', { folder: folder.name, role: specialRoleLabel(role) }))
      })
    void work
      .then(() => onFoldersChanged?.())
      .catch((cause) => toast.error(t('mail:folderRoleUpdateFailed'), { description: errorText(cause) }))
      .finally(() => setBusyFolder(null))
  }

  const runFolderPreference = (folder: Folder, action: FolderPreferenceAction) => {
    if (action === 'pinnedAlias') {
      setAliasingFolder(folder)
      return
    }
    if (!client || busyFolder) return
    setBusyFolder(folder.id)
    const patch = action === 'pin'
      ? { folderId: folder.id, pinned: true }
      : action === 'unpin'
        ? { folderId: folder.id, pinned: false }
        : action === 'hide'
          ? { folderId: folder.id, hidden: true }
          : action === 'unhide'
            ? { folderId: folder.id, hidden: false }
            : action === 'pauseSync'
              ? { folderId: folder.id, syncPaused: true }
              : { folderId: folder.id, syncPaused: false }
    const message = action === 'pin'
      ? t('mail:folderPinned', { name: folderLabel(folder) })
      : action === 'unpin'
        ? t('mail:folderUnpinned', { name: folderLabel(folder) })
        : action === 'hide'
          ? t('mail:folderHiddenToast', { name: folderLabel(folder) })
          : action === 'unhide'
            ? t('mail:folderUnhiddenToast', { name: folderLabel(folder) })
            : action === 'pauseSync'
              ? t('mail:folderSyncPausedToast', { name: folderLabel(folder) })
              : t('mail:folderSyncResumedToast', { name: folderLabel(folder) })
    void client.setFolderPreferences(patch)
      .then(() => {
        toast.success(message)
        onFoldersChanged?.()
      })
      .catch((cause) => toast.error(t('mail:folderOperationFailed'), { description: errorText(cause) }))
      .finally(() => setBusyFolder(null))
  }

  const runFolderOffline = (folder: Folder, action: FolderOfflineAction) => {
    if (!client || busyFolder) return
    if (action === 'clear') {
      setClearingOfflineFolder(folder)
      return
    }
    if (action === 'toggle' && folder.keepOffline) {
      setBusyFolder(folder.id)
      void client.setFolderPreferences({ folderId: folder.id, keepOffline: false })
        .then(() => {
          toast.success(t('mail:folderOfflineDisabledToast', { name: folderLabel(folder) }))
          onFoldersChanged?.()
        })
        .catch((cause) => toast.error(t('mail:folderOperationFailed'), { description: errorText(cause) }))
        .finally(() => setBusyFolder(null))
      return
    }
    const mode: 'keepOffline' | 'download' = action === 'toggle' ? 'keepOffline' : 'download'
    setBusyFolder(folder.id)
    void client.estimateFolderOffline(folder.id)
      .then((estimate) => setOfflineDialog({ folder, mode, estimate }))
      .catch((cause) => toast.error(t('mail:folderOperationFailed'), { description: errorText(cause) }))
      .finally(() => setBusyFolder(null))
  }

  const resetAccountFolderOrder = (account: Account) => {
    if (busyFolder) return
    const resetMessage = t('mail:folderOrderReset', {
      account: account.authentication.kind === 'local' ? t('mail:localFolders') : account.displayName,
    })
    if (!client) {
      if (archivedPlacementRef.current[account.id] !== undefined) {
        updateArchivedPlacement(account.id, undefined)
        toast.success(resetMessage)
      }
      return
    }
    setBusyFolder(account.id)
    void client.resetFolderOrder(account.id, null)
      .then(() => {
        if (archivedPlacementRef.current[account.id] !== undefined) {
          updateArchivedPlacement(account.id, undefined)
        }
        toast.success(resetMessage)
        onFoldersChanged?.()
      })
      .catch((cause) => toast.error(t('mail:folderOperationFailed'), { description: errorText(cause) }))
      .finally(() => setBusyFolder(null))
  }

  const scroller = useRef<HTMLDivElement>(null)
  const [fade, setFade] = useState({ top: false, bottom: false })
  const updateFade = () => {
    const el = scroller.current
    if (!el) return
    const top = el.scrollTop > 1
    const bottom = el.scrollTop + el.clientHeight < el.scrollHeight - 1
    setFade((prev) => (prev.top === top && prev.bottom === bottom ? prev : { top, bottom }))
  }
  // The list hides its scrollbar, so a fade at each clipped edge is the only hint that more lies beyond.
  useEffect(() => {
    const el = scroller.current
    if (!el) return
    updateFade()
    const observer = new ResizeObserver(updateFade)
    observer.observe(el)
    for (const child of el.children) observer.observe(child)
    return () => observer.disconnect()
  }, [])

  // Accounts and top rows start closed; `expanded` is what the user opened and is
  // remembered. `revealed` is opened for this session only, to show a selection
  // made elsewhere (command palette, notification); closing a row clears both.
  // `dragRevealed` is strictly ephemeral for the duration of an active mail drag.
  const [expanded, setExpanded] = useState(loadExpanded)
  useEffect(() => {
    const syncExpanded = () => setExpanded(loadExpanded())
    window.addEventListener('mailx:sidebar-expanded', syncExpanded)
    return () => window.removeEventListener('mailx:sidebar-expanded', syncExpanded)
  }, [])
  const [revealed, setRevealed] = useState<Set<string>>(() => new Set())
  const [dragRevealed, setDragRevealed] = useState<Set<string>>(() => new Set())
  const isAccountDragging = draggingAccountGroupId !== undefined
  if (!activeMailDrag && !isAccountDragging && dragRevealed.size > 0) {
    setDragRevealed(new Set())
  }
  const dragAutoAccountIds = useMemo(
    () => (activeMailDrag ? dragExpandableAccountIds(activeMailDrag.items, accountsById, folders) : new Set<string>()),
    [activeMailDrag, accountsById, folders],
  )
  const isOpen = (id: string) => expanded.has(id) || revealed.has(id)
  const isAccountOpen = (accountId: string) => (
    isOpen(`account:${accountId}`)
    || dragAutoAccountIds.has(accountId)
    || (Boolean(activeMailDrag) && dragRevealed.has(`account:${accountId}`))
  )
  const isGroupOpen = (groupId: string) => {
    if (draggingGroupId === groupId) return false
    const key = accountGroupStorageKey(groupId)
    return isOpen(key) || ((Boolean(activeMailDrag) || isAccountDragging) && dragRevealed.has(key))
  }
  const dragExpandedFolders = activeMailDrag ? dragRevealed : undefined
  const setOpen = (id: string, open: boolean) => {
    const next = new Set(expanded)
    if (open) next.add(id)
    else next.delete(id)
    setExpanded(next)
    saveExpanded(next)
    if (!open && revealed.has(id)) setRevealed((current) => new Set([...current].filter((item) => item !== id)))
  }
  const setManyGroupsExpanded = useCallback((groupIds: readonly string[], open: boolean) => {
    setExpanded((current) => {
      const next = new Set(current)
      for (const groupId of groupIds) {
        const key = accountGroupStorageKey(groupId)
        if (open) next.add(key)
        else next.delete(key)
      }
      saveExpanded(next)
      return next
    })
    if (!open) {
      const removing = new Set(groupIds.map(accountGroupStorageKey))
      setRevealed((current) => new Set([...current].filter((item) => !removing.has(item))))
    }
  }, [])

  const inboxes = folders.filter((folder) => folder.selectable && folder.role === 'inbox')
  const unifiedUnread = inboxes.reduce((total, folder) => total + folder.unreadCount, 0)
  const unifiedCountsKnown = inboxes.every((folder) => folder.countsKnown)
  // Locally archived & unified reminders/snoozes, counted apart from the inbox number.
  const archivedUnread = inboxes.reduce((total, folder) => total + folder.archivedUnreadCount, 0)
  const snoozedTotal = inboxes.reduce((total, folder) => total + (folder.snoozedCount ?? 0), 0)
  const setAsideTotal = inboxes.reduce((total, folder) => total + (folder.setAsideCount ?? 0), 0)
  const setAsideUnread = inboxes.reduce((total, folder) => total + (folder.setAsideUnreadCount ?? 0), 0)
  const remindersDue = reminders?.due.length ?? 0
  const remindersTotal = Math.max(snoozedTotal, remindersDue + (reminders?.upcomingCount ?? 0))
  const remindersByAccount = useMemo(
    () => new Map((reminders?.accounts ?? []).map((entry) => [entry.accountId, entry])),
    [reminders?.accounts],
  )
  const showSnoozed = remindersTotal > 0 || mailbox.kind === 'snoozed'
  const showSetAside = setAsideTotal > 0 || mailbox.kind === 'setAside'
  const junkFolders = folders.filter((folder) => folder.selectable && folder.origin === 'remote' && folder.role === 'junk')
  const junkUnreadCount = junkFolders.reduce((total, folder) => total + folder.unreadCount, 0)
  const junkCountsKnown = junkFolders.every((folder) => folder.countsKnown)
  const trashFolders = folders.filter((folder) => folder.selectable && folder.origin === 'remote' && folder.role === 'trash')
  const trashUnreadCount = trashFolders.reduce((total, folder) => total + folder.unreadCount, 0)
  const trashCountsKnown = trashFolders.every((folder) => folder.countsKnown)
  const junkUnread = folders.some((folder) => folder.selectable && folder.role === 'junk' && folder.countsKnown && folder.unreadCount > 0)
  const selectedId = mailbox.kind === 'folder' ? mailbox.folder.id : null
  const hasSyncFailure = accounts.some((account) => visibleSyncFailure(syncStates[account.id]))
  const fullAccountTrees = useMemo(
    () => new Map(accounts.map((account) => [account.id, buildFolderTree(folders.filter((folder) => folder.accountId === account.id))])),
    [accounts, folders],
  )
  const partitionedTrees = useMemo(
    () => new Map(accounts.map((account) => [account.id, partitionFolderTree(folders.filter((folder) => folder.accountId === account.id))])),
    [accounts, folders],
  )
  const accountTrees = fullAccountTrees
  const pinnedFolders = useMemo(
    () => folders
      .filter((folder) => folder.selectable && folder.pinnedPosition != null && accountsById.has(folder.accountId))
      .sort((a, b) => ((a.pinnedPosition ?? 0) - (b.pinnedPosition ?? 0)) || a.id.localeCompare(b.id)),
    [accountsById, folders],
  )
  const pinnedTagIdSet = useMemo(
    () => new Set(sidebar?.pinnedTagIds ?? []),
    [sidebar?.pinnedTagIds],
  )
  const pinnedItems = useMemo<PinnedEntry[]>(() => {
    const byKey = new Map<string, PinnedEntry>()
    for (const folder of pinnedFolders) {
      const key = `folder:${folder.id}`
      byKey.set(key, { kind: 'folder', key, sortId: `pin:${folder.id}`, folder })
    }
    const tagsById = new Map(tags.map((tag) => [tag.id, tag]))
    for (const tagId of sidebar?.pinnedTagIds ?? []) {
      const tag = tagsById.get(tagId)
      if (!tag) continue
      const key = `tag:${tag.id}`
      byKey.set(key, { kind: 'tag', key, sortId: `pin-tag:${tag.id}`, tag })
    }
    const ordered: PinnedEntry[] = []
    const added = new Set<string>()
    for (const token of sidebar?.pinnedOrder ?? []) {
      const entry = byKey.get(token)
      if (entry && !added.has(token)) {
        ordered.push(entry)
        added.add(token)
      }
    }
    for (const folder of pinnedFolders) {
      const key = `folder:${folder.id}`
      const entry = byKey.get(key)
      if (entry && !added.has(key)) {
        ordered.push(entry)
        added.add(key)
      }
    }
    for (const tagId of sidebar?.pinnedTagIds ?? []) {
      const key = `tag:${tagId}`
      const entry = byKey.get(key)
      if (entry && !added.has(key)) {
        ordered.push(entry)
        added.add(key)
      }
    }
    return ordered
  }, [pinnedFolders, sidebar?.pinnedOrder, sidebar?.pinnedTagIds, tags])
  const displayedPinned = pinnedPreview ?? pinnedItems
  const displayedTags = tagPreview ?? tags

  const sectionOrder = useMemo(() => resolveSidebarSections(sidebar), [sidebar])
  const isSectionCollapsed = useCallback(
    (id: SidebarSectionId) => (
      onUpdateSidebar
        ? isSidebarSectionCollapsed(sidebar, id)
        : localCollapsedSections.has(id)
    ),
    [localCollapsedSections, onUpdateSidebar, sidebar],
  )
  const isSectionOpen = useCallback(
    (id: SidebarSectionId) => (
      !isSectionCollapsed(id)
      || revealed.has(`section:${id}`)
      || (Boolean(activeMailDrag) && dragRevealed.has(`section:${id}`))
    ),
    [activeMailDrag, dragRevealed, isSectionCollapsed, revealed],
  )
  const toggleSectionOpen = useCallback((id: SidebarSectionId, open: boolean) => {
    if (!open && revealed.has(`section:${id}`)) {
      setRevealed((current) => new Set([...current].filter((item) => item !== `section:${id}`)))
    }
    if (onUpdateSidebar) {
      onUpdateSidebar(setSidebarSectionCollapsed(sidebar, id, !open))
    } else {
      setLocalCollapsedSections((current) => {
        const next = new Set(current)
        if (open) next.delete(id)
        else next.add(id)
        return next
      })
    }
  }, [onUpdateSidebar, revealed, sidebar])

  const baseRootEntriesByAccount = useMemo(() => {
    const map = new Map<string, AccountRootEntry[]>()
    for (const account of remoteAccounts) {
      const part = partitionedTrees.get(account.id)
      const full = fullAccountTrees.get(account.id) ?? []
      if (part) {
        map.set(account.id, resolveAccountRootEntries(account.id, part.visible, full, archivedPlacement[account.id]))
      }
    }
    return map
  }, [archivedPlacement, fullAccountTrees, partitionedTrees, remoteAccounts])

  // Map every visible sibling group key -> ordered child entry keys for local drag-reorder.
  const siblingGroupsRef = useRef<Map<string, { accountId: string; parentId: string | null; ids: string[] }>>(new Map())
  const siblingGroups = useMemo(() => {
    const groups = new Map<string, { accountId: string; parentId: string | null; ids: string[] }>()
    const collect = (accountId: string, parentId: string | null, nodes: FolderNode[]) => {
      const groupKey = `${accountId}:${parentId ?? 'root'}`
      groups.set(groupKey, { accountId, parentId, ids: nodes.map((node) => node.folder.id) })
      for (const node of nodes) {
        if (node.children.length > 0) collect(accountId, node.folder.id, node.children)
      }
    }
    for (const account of accounts) {
      const part = partitionedTrees.get(account.id)
      if (!part) continue
      if (account.authentication.kind !== 'local') {
        const rootEntries = baseRootEntriesByAccount.get(account.id) ?? []
        groups.set(`${account.id}:root`, {
          accountId: account.id,
          parentId: null,
          ids: rootEntries.map((entry) => entry.key),
        })
        for (const node of part.visible) {
          if (node.children.length > 0) collect(account.id, node.folder.id, node.children)
        }
      } else {
        collect(account.id, null, part.visible)
      }
    }
    return groups
  }, [accounts, baseRootEntriesByAccount, partitionedTrees])
  useEffect(() => { siblingGroupsRef.current = siblingGroups }, [siblingGroups])

  const pinnedStartKeys = useRef<string[]>([])
  const tagStartIds = useRef<string[]>([])
  const accountStartIds = useRef<string[]>([])
  const accountGroupStartState = useRef<{ accountGroups: AccountGroup[]; accountTreeOrder: string[] } | null>(null)
  const accountGroupPreviewRef = useRef<{ accountGroups: AccountGroup[]; accountTreeOrder: string[] } | null>(null)
  const groupDragStartKeysRef = useRef<string[]>([])
  const joinTargetGroupIdRef = useRef<string | null>(null)
  const accountGroupExpandTimer = useRef<{ groupId: string; handle: ReturnType<typeof setTimeout> } | null>(null)
  const siblingStart = useRef<{ groupKey: string; accountId: string; parentId: string | null; ids: string[] } | null>(null)
  const pinnedPreviewRef = useRef<PinnedEntry[] | null>(null)
  const tagPreviewRef = useRef<MailTag[] | null>(null)
  const accountPreviewRef = useRef<Account[] | null>(null)
  const accountReorderSeqRef = useRef(0)
  const siblingPreviewRef = useRef<{ groupKey: string; ids: string[] } | null>(null)
  const expandTimer = useRef<{ key: string; handle: ReturnType<typeof setTimeout> } | null>(null)

  const clearAccountGroupExpandTimer = () => {
    if (accountGroupExpandTimer.current) {
      clearTimeout(accountGroupExpandTimer.current.handle)
      accountGroupExpandTimer.current = null
    }
  }
  const clearExpandTimer = () => {
    if (expandTimer.current) {
      clearTimeout(expandTimer.current.handle)
      expandTimer.current = null
    }
  }
  useEffect(() => {
    if (!activeMailDrag) clearExpandTimer()
  }, [activeMailDrag])
  useEffect(() => () => {
    clearExpandTimer()
    clearAccountGroupExpandTimer()
  }, [])

  const commitAccountGroupState = useCallback(async (next: AccountGroupState): Promise<boolean> => {
    if (!onUpdateAccountGroups) return false
    try {
      await onUpdateAccountGroups(next)
      return true
    } catch (cause) {
      toast.error(t('mail:accountGroupSaveFailed'), { description: errorText(cause) })
      return false
    }
  }, [onUpdateAccountGroups])

  const triggerOpenGroupDialog = useCallback((request: {
    mode: 'create' | 'edit'
    editingGroupId?: string | null
    initialAccountIds?: string[]
  }) => {
    if (onOpenAccountGroupDialog) onOpenAccountGroupDialog(request)
    else setLocalGroupDialog(request)
  }, [onOpenAccountGroupDialog])

  const triggerGroupByProvider = useCallback(() => {
    if (onGroupAccountsByProvider) {
      onGroupAccountsByProvider()
      return
    }
    if (!onUpdateAccountGroups) return
    const previousState: AccountGroupState = {
      accountGroups,
      accountTreeOrder,
      accountOrder: allRemoteAccounts.map((account) => account.id),
    }
    const plan = planProviderAutoGroups({
      allRemoteAccounts,
      visibleAccountIds: visibleRemoteAccountIds,
      accountGroups,
      accountTreeOrder,
    })
    if (plan.newGroups.length === 0) {
      toast.info(t('mail:accountGroupAutoNoneToast'))
      return
    }
    // Batch-created provider groups default to collapsed to keep long lists compact.
    setManyGroupsExpanded(plan.newGroups.map((group) => group.id), false)
    void commitAccountGroupState(plan.nextState).then((ok) => {
      if (!ok) return
      toast.success(t('mail:accountGroupAutoCreatedToast', { count: plan.newGroups.length }), {
        timeout: 5000,
        action: {
          label: t('mail:accountGroupUndo'),
          onClick: () => {
            void commitAccountGroupState(reconcileUndoAccountGroupState({
              snapshot: previousState,
              liveRemoteAccounts: allRemoteAccountsRef.current,
            }))
          },
        },
      })
    })
  }, [accountGroups, accountTreeOrder, allRemoteAccounts, commitAccountGroupState, onGroupAccountsByProvider, onUpdateAccountGroups, setManyGroupsExpanded, visibleRemoteAccountIds])

  const triggerDissolveGroup = useCallback((groupId: string) => {
    if (onDissolveAccountGroup) {
      onDissolveAccountGroup(groupId)
      return
    }
    if (!onUpdateAccountGroups) return
    const previousState: AccountGroupState = {
      accountGroups,
      accountTreeOrder,
      accountOrder: allRemoteAccounts.map((account) => account.id),
    }
    const { dissolved, nextState } = dissolveAccountGroup({
      allRemoteAccounts,
      accountGroups,
      accountTreeOrder,
      groupId,
    })
    if (!dissolved) return
    void commitAccountGroupState(nextState).then((ok) => {
      if (!ok) return
      toast.success(t('mail:accountGroupDissolvedToast', { name: dissolved.name }), {
        timeout: 5000,
        action: {
          label: t('mail:accountGroupUndo'),
          onClick: () => {
            void commitAccountGroupState(reconcileUndoAccountGroupState({
              snapshot: previousState,
              liveRemoteAccounts: allRemoteAccountsRef.current,
            }))
          },
        },
      })
    })
  }, [accountGroups, accountTreeOrder, allRemoteAccounts, commitAccountGroupState, onDissolveAccountGroup, onUpdateAccountGroups])

  const triggerDissolveAllGroups = useCallback(() => {
    if (onDissolveAllAccountGroups) {
      onDissolveAllAccountGroups()
      return
    }
    if (!onUpdateAccountGroups || visibleGroups.length === 0) return
    const previousState: AccountGroupState = {
      accountGroups,
      accountTreeOrder,
      accountOrder: allRemoteAccounts.map((account) => account.id),
    }
    const nextState = dissolveAllAccountGroups({
      allRemoteAccounts,
      visibleAccountIds: visibleRemoteAccountIds,
      accountGroups,
      accountTreeOrder,
    })
    void commitAccountGroupState(nextState).then((ok) => {
      if (!ok) return
      toast.success(t('mail:accountGroupDissolvedAllToast'), {
        timeout: 5000,
        action: {
          label: t('mail:accountGroupUndo'),
          onClick: () => {
            void commitAccountGroupState(reconcileUndoAccountGroupState({
              snapshot: previousState,
              liveRemoteAccounts: allRemoteAccountsRef.current,
            }))
          },
        },
      })
    })
  }, [accountGroups, accountTreeOrder, allRemoteAccounts, commitAccountGroupState, onDissolveAllAccountGroups, onUpdateAccountGroups, visibleGroups.length, visibleRemoteAccountIds])

  useDragDropMonitor({
    onDragStart: ({ operation: { source } }) => {
      clearExpandTimer()
      clearAccountGroupExpandTimer()
      joinTargetGroupIdRef.current = null
      setJoinTargetGroupId(null)
      const data = source?.data as PinnedDragData | TagDragData | SiblingDragData | AccountDragData | GroupDragData | undefined
      const isPinnedDrag = data?.kind === 'pinned-folder' || data?.kind === 'pinned-tag'
      const isSiblingDrag = isSiblingDragData(data)
      setSortingFolders(
        isPinnedDrag
        || isSiblingDrag
        || data?.kind === 'sidebar-tag'
        || data?.kind === 'sidebar-account'
        || data?.kind === 'sidebar-account-group',
      )
      if (isPinnedDrag) {
        pinnedStartKeys.current = pinnedItems.map((entry) => entry.key)
        pinnedPreviewRef.current = pinnedItems
      } else if (data?.kind === 'sidebar-tag') {
        tagStartIds.current = tags.map((tag) => tag.id)
        tagPreviewRef.current = tags
      } else if (data?.kind === 'sidebar-account') {
        accountReorderSeqRef.current += 1
        accountStartIds.current = remoteAccounts.map((account) => account.id)
        accountPreviewRef.current = remoteAccounts
        accountGroupStartState.current = { accountGroups, accountTreeOrder }
        accountGroupPreviewRef.current = { accountGroups, accountTreeOrder }
        setDraggingAccountGroupId(data.groupId)
      } else if (data?.kind === 'sidebar-account-group') {
        accountReorderSeqRef.current += 1
        accountGroupStartState.current = { accountGroups, accountTreeOrder }
        accountGroupPreviewRef.current = { accountGroups, accountTreeOrder }
        groupDragStartKeysRef.current = accountTree.visibleNodes.map((node) => node.key)
        setDraggingGroupId(data.groupId)
      } else if (isSiblingDrag) {
        const group = siblingGroupsRef.current.get(data.groupKey)
        if (group) {
          siblingStart.current = { groupKey: data.groupKey, ...group }
          siblingPreviewRef.current = { groupKey: data.groupKey, ids: group.ids }
        }
      }
    },
    onDragOver: (event) => {
      const source = event.operation.source
      const target = event.operation.target
      const sourceData = source?.data as PinnedDragData | TagDragData | SiblingDragData | AccountDragData | GroupDragData | undefined
      if ((sourceData?.kind === 'pinned-folder' || sourceData?.kind === 'pinned-tag') && isSortable(source)) {
        const current = pinnedPreviewRef.current ?? pinnedItems
        const items = current.map((entry) => ({ id: entry.sortId, entry }))
        const next = move(items, event).map((item) => item.entry)
        pinnedPreviewRef.current = next
        setPinnedPreview(next)
        return
      }
      if (sourceData?.kind === 'sidebar-tag' && isSortable(source)) {
        const current = tagPreviewRef.current ?? tags
        const items = current.map((tag) => ({ id: `tag-sort:${tag.id}`, tag }))
        const next = move(items, event).map((item) => item.tag)
        tagPreviewRef.current = next
        setTagPreview(next)
        return
      }
      if (sourceData?.kind === 'sidebar-account-group' && isSortable(source)) {
        const previewState = accountGroupPreviewRef.current ?? { accountGroups, accountTreeOrder }
        const curTree = resolveAccountTree({
          allRemoteAccounts,
          visibleAccountIds: visibleRemoteAccountIds,
          accountGroups: previewState.accountGroups,
          accountTreeOrder: previewState.accountTreeOrder,
        })
        const items = curTree.visibleNodes.map((node) => ({
          id: node.kind === 'group' ? `top-tree:${node.key}` : `account-sort:${node.account.id}`,
          key: node.key,
        }))
        let nextKeys = move(items, event).map((item) => item.key)
        const currentKeys = curTree.visibleNodes.map((node) => node.key)
        if (nextKeys.every((key, idx) => key === currentKeys[idx])) {
          const targetData = target?.data as AccountDragData | GroupDragData | undefined
          const targetToken = targetData?.kind === 'sidebar-account-group'
            ? groupTreeToken(targetData.groupId)
            : targetData?.kind === 'sidebar-account' && targetData.groupId === null
              ? accountTreeToken(targetData.account.id)
              : null
          const sourceToken = groupTreeToken(sourceData.groupId)
          if (targetToken && targetToken !== sourceToken) {
            const withoutSource = currentKeys.filter((key) => key !== sourceToken)
            const targetIdx = withoutSource.indexOf(targetToken)
            if (targetIdx >= 0) {
              const pointerY = event.operation.position?.current?.y
              const rect = target?.element?.getBoundingClientRect()
              const before = rect && rect.height > 0 && typeof pointerY === 'number'
                ? (pointerY - rect.top) < rect.height / 2
                : false
              withoutSource.splice(before ? targetIdx : targetIdx + 1, 0, sourceToken)
              nextKeys = withoutSource
            }
          }
        }
        const nextState = reorderTopLevelAccountTree({
          allRemoteAccounts,
          accountGroups: previewState.accountGroups,
          accountTreeOrder: previewState.accountTreeOrder,
          reorderedVisibleKeys: nextKeys,
        })
        const nextPreview = {
          accountGroups: nextState.accountGroups,
          accountTreeOrder: nextState.accountTreeOrder,
        }
        accountGroupPreviewRef.current = nextPreview
        setAccountGroupPreview(nextPreview)
        return
      }
      if (sourceData?.kind === 'sidebar-account') {
        const targetData = target?.data as AccountDragData | GroupDragData | AccountUngroupDropData | AccountGroupJoinDropData | undefined
        const previewState = accountGroupPreviewRef.current ?? { accountGroups, accountTreeOrder }
        const hasGroups = previewState.accountGroups.length > 0

        if (!hasGroups && isSortable(source)) {
          clearAccountGroupExpandTimer()
          if (joinTargetGroupIdRef.current !== null) {
            joinTargetGroupIdRef.current = null
            setJoinTargetGroupId(null)
          }
          const current = accountPreviewRef.current ?? remoteAccounts
          const items = current.map((account) => ({ id: `account-sort:${account.id}`, account }))
          const next = move(items, event).map((item) => item.account)
          accountPreviewRef.current = next
          setAccountPreview(next)
          return
        }

        if (targetData?.kind === 'account-ungroup-drop') {
          clearAccountGroupExpandTimer()
          if (joinTargetGroupIdRef.current !== null) {
            joinTargetGroupIdRef.current = null
            setJoinTargetGroupId(null)
          }
          return
        }

        if (targetData?.kind === 'account-group-join' || targetData?.kind === 'sidebar-account-group') {
          const targetGroupId = targetData.groupId
          if (String(target?.id) === `account-group-empty:${targetGroupId}`) {
            clearAccountGroupExpandTimer()
            if (joinTargetGroupIdRef.current !== null) {
              joinTargetGroupIdRef.current = null
              setJoinTargetGroupId(null)
            }
            const nextState = moveAccountToGroup({
              allRemoteAccounts,
              accountGroups: previewState.accountGroups,
              accountTreeOrder: previewState.accountTreeOrder,
              accountId: sourceData.account.id,
              targetGroupId,
            })
            const nextPreview = {
              accountGroups: nextState.accountGroups,
              accountTreeOrder: nextState.accountTreeOrder,
            }
            accountGroupPreviewRef.current = nextPreview
            setAccountGroupPreview(nextPreview)
            return
          }
          const targetEl = target?.element
          const pointerY = event.operation.position?.current?.y
          const rect = targetEl?.getBoundingClientRect()
          const ratio = rect && rect.height > 0 && typeof pointerY === 'number'
            ? (pointerY - rect.top) / rect.height
            : 0.5
          const groupExpanded = isOpen(accountGroupStorageKey(targetGroupId)) || dragRevealed.has(accountGroupStorageKey(targetGroupId))
          const curTree = resolveAccountTree({
            allRemoteAccounts,
            visibleAccountIds: visibleRemoteAccountIds,
            accountGroups: previewState.accountGroups,
            accountTreeOrder: previewState.accountTreeOrder,
          })
          const curSourceGroupId = curTree.groupByAccountId.get(sourceData.account.id)?.id ?? null

          if (!groupExpanded && ratio >= 0.25 && ratio <= 0.75) {
            if (joinTargetGroupIdRef.current !== targetGroupId) {
              joinTargetGroupIdRef.current = targetGroupId
              setJoinTargetGroupId(targetGroupId)
              clearAccountGroupExpandTimer()
              const handle = setTimeout(() => {
                const key = accountGroupStorageKey(targetGroupId)
                setDragRevealed((current) => (current.has(key) ? current : new Set([...current, key])))
                joinTargetGroupIdRef.current = null
                setJoinTargetGroupId(null)
                accountGroupExpandTimer.current = null
              }, 500)
              accountGroupExpandTimer.current = { groupId: targetGroupId, handle }
            }
            return
          }

          clearAccountGroupExpandTimer()
          if (joinTargetGroupIdRef.current !== null) {
            joinTargetGroupIdRef.current = null
            setJoinTargetGroupId(null)
          }

          // Expanded group header lower 75%: insert at the top of that group instead of
          // jumping out below all members (prevents oscillation against the first member).
          if (groupExpanded && ratio >= 0.25) {
            if (curSourceGroupId === targetGroupId) {
              const groupNode = curTree.visibleNodes.find(
                (node): node is ResolvedAccountTreeGroup => node.kind === 'group' && node.group.id === targetGroupId,
              )
              const visibleIds = groupNode?.visibleMembers.map((member) => member.id) ?? []
              if (visibleIds[0] !== sourceData.account.id) {
                const nextVisibleIds = [
                  sourceData.account.id,
                  ...visibleIds.filter((id) => id !== sourceData.account.id),
                ]
                const nextState = reorderGroupMembers({
                  allRemoteAccounts,
                  accountGroups: previewState.accountGroups,
                  accountTreeOrder: previewState.accountTreeOrder,
                  groupId: targetGroupId,
                  reorderedVisibleAccountIds: nextVisibleIds,
                })
                const nextPreview = {
                  accountGroups: nextState.accountGroups,
                  accountTreeOrder: nextState.accountTreeOrder,
                }
                accountGroupPreviewRef.current = nextPreview
                setAccountGroupPreview(nextPreview)
              }
            } else {
              const nextState = moveAccountToGroup({
                allRemoteAccounts,
                accountGroups: previewState.accountGroups,
                accountTreeOrder: previewState.accountTreeOrder,
                accountId: sourceData.account.id,
                targetGroupId,
                insertIndex: 0,
              })
              const nextPreview = {
                accountGroups: nextState.accountGroups,
                accountTreeOrder: nextState.accountTreeOrder,
              }
              accountGroupPreviewRef.current = nextPreview
              setAccountGroupPreview(nextPreview)
            }
            return
          }

          // Upper 25% (collapsed or expanded) or lower 25% (collapsed): place before/after group.
          const insertPos: 'before' | 'after' = ratio < 0.25 ? 'before' : 'after'
          if (curSourceGroupId === null) {
            const visibleKeys = curTree.visibleNodes.map((node) => node.key)
            const sourceToken = accountTreeToken(sourceData.account.id)
            const targetToken = groupTreeToken(targetGroupId)
            const withoutSource = visibleKeys.filter((key) => key !== sourceToken)
            const targetIdx = withoutSource.indexOf(targetToken)
            if (targetIdx >= 0) {
              withoutSource.splice(insertPos === 'before' ? targetIdx : targetIdx + 1, 0, sourceToken)
              const nextState = reorderTopLevelAccountTree({
                allRemoteAccounts,
                accountGroups: previewState.accountGroups,
                accountTreeOrder: previewState.accountTreeOrder,
                reorderedVisibleKeys: withoutSource,
              })
              const nextPreview = {
                accountGroups: nextState.accountGroups,
                accountTreeOrder: nextState.accountTreeOrder,
              }
              accountGroupPreviewRef.current = nextPreview
              setAccountGroupPreview(nextPreview)
            }
          } else {
            const nextState = moveAccountToGroup({
              allRemoteAccounts,
              accountGroups: previewState.accountGroups,
              accountTreeOrder: previewState.accountTreeOrder,
              accountId: sourceData.account.id,
              targetGroupId: null,
              topLevelInsertToken: groupTreeToken(targetGroupId),
              topLevelPosition: insertPos,
            })
            const nextPreview = {
              accountGroups: nextState.accountGroups,
              accountTreeOrder: nextState.accountTreeOrder,
            }
            accountGroupPreviewRef.current = nextPreview
            setAccountGroupPreview(nextPreview)
          }
          return
        }

        clearAccountGroupExpandTimer()
        if (joinTargetGroupIdRef.current !== null) {
          joinTargetGroupIdRef.current = null
          setJoinTargetGroupId(null)
        }

        if (targetData?.kind === 'sidebar-account' && targetData.account.id !== sourceData.account.id) {
          const curTree = resolveAccountTree({
            allRemoteAccounts,
            visibleAccountIds: visibleRemoteAccountIds,
            accountGroups: previewState.accountGroups,
            accountTreeOrder: previewState.accountTreeOrder,
          })
          const curSourceGroupId = curTree.groupByAccountId.get(sourceData.account.id)?.id ?? null
          const destGroupId = targetData.groupId
          const headerEl = target?.element?.querySelector('[data-slot="account-row-header"]') ?? target?.element
          const rect = headerEl?.getBoundingClientRect()
          const pointerY = event.operation.position?.current?.y
          const hasGeometry = Boolean(rect && rect.height > 0 && typeof pointerY === 'number')
          const before = hasGeometry ? (pointerY! - rect!.top) < rect!.height / 2 : false

          if (destGroupId && curSourceGroupId === destGroupId) {
            const groupNode = curTree.visibleNodes.find(
              (node): node is ResolvedAccountTreeGroup => node.kind === 'group' && node.group.id === destGroupId,
            )
            const visibleIds = groupNode?.visibleMembers.map((member) => member.id) ?? []
            const fromIdx = visibleIds.indexOf(sourceData.account.id)
            const toIdx = visibleIds.indexOf(targetData.account.id)
            if (fromIdx >= 0 && toIdx >= 0 && fromIdx !== toIdx) {
              const crossedMidpoint = !hasGeometry
                || (fromIdx < toIdx && pointerY! >= rect!.top + rect!.height / 2)
                || (fromIdx > toIdx && pointerY! <= rect!.top + rect!.height / 2)
              if (crossedMidpoint) {
                const nextVisibleIds = [...visibleIds]
                const [moved] = nextVisibleIds.splice(fromIdx, 1)
                nextVisibleIds.splice(toIdx, 0, moved)
                const nextState = reorderGroupMembers({
                  allRemoteAccounts,
                  accountGroups: previewState.accountGroups,
                  accountTreeOrder: previewState.accountTreeOrder,
                  groupId: destGroupId,
                  reorderedVisibleAccountIds: nextVisibleIds,
                })
                const nextPreview = {
                  accountGroups: nextState.accountGroups,
                  accountTreeOrder: nextState.accountTreeOrder,
                }
                accountGroupPreviewRef.current = nextPreview
                setAccountGroupPreview(nextPreview)
              }
            }
          } else if (destGroupId) {
            const destGroup = previewState.accountGroups.find((group) => group.id === destGroupId)
            if (destGroup) {
              const withoutSource = destGroup.accountIds.filter((id) => id !== sourceData.account.id)
              const idx = withoutSource.indexOf(targetData.account.id)
              const insertIndex = idx >= 0 ? (before ? idx : idx + 1) : withoutSource.length
              const nextState = moveAccountToGroup({
                allRemoteAccounts,
                accountGroups: previewState.accountGroups,
                accountTreeOrder: previewState.accountTreeOrder,
                accountId: sourceData.account.id,
                targetGroupId: destGroupId,
                insertIndex,
              })
              const nextPreview = {
                accountGroups: nextState.accountGroups,
                accountTreeOrder: nextState.accountTreeOrder,
              }
              accountGroupPreviewRef.current = nextPreview
              setAccountGroupPreview(nextPreview)
            }
          } else if (curSourceGroupId === null) {
            const visibleKeys = curTree.visibleNodes.map((node) => node.key)
            const sourceToken = accountTreeToken(sourceData.account.id)
            const targetToken = accountTreeToken(targetData.account.id)
            const fromIdx = visibleKeys.indexOf(sourceToken)
            const toIdx = visibleKeys.indexOf(targetToken)
            if (fromIdx >= 0 && toIdx >= 0 && fromIdx !== toIdx) {
              const crossedMidpoint = !hasGeometry
                || (fromIdx < toIdx && pointerY! >= rect!.top + rect!.height / 2)
                || (fromIdx > toIdx && pointerY! <= rect!.top + rect!.height / 2)
              if (crossedMidpoint) {
                const nextVisibleKeys = [...visibleKeys]
                const [moved] = nextVisibleKeys.splice(fromIdx, 1)
                nextVisibleKeys.splice(toIdx, 0, moved)
                const nextState = reorderTopLevelAccountTree({
                  allRemoteAccounts,
                  accountGroups: previewState.accountGroups,
                  accountTreeOrder: previewState.accountTreeOrder,
                  reorderedVisibleKeys: nextVisibleKeys,
                })
                const nextPreview = {
                  accountGroups: nextState.accountGroups,
                  accountTreeOrder: nextState.accountTreeOrder,
                }
                accountGroupPreviewRef.current = nextPreview
                setAccountGroupPreview(nextPreview)
              }
            }
          } else {
            const nextState = moveAccountToGroup({
              allRemoteAccounts,
              accountGroups: previewState.accountGroups,
              accountTreeOrder: previewState.accountTreeOrder,
              accountId: sourceData.account.id,
              targetGroupId: null,
              topLevelInsertToken: accountTreeToken(targetData.account.id),
              topLevelPosition: before ? 'before' : 'after',
            })
            const nextPreview = {
              accountGroups: nextState.accountGroups,
              accountTreeOrder: nextState.accountTreeOrder,
            }
            accountGroupPreviewRef.current = nextPreview
            setAccountGroupPreview(nextPreview)
          }
          return
        }
        return
      }
      if (isSiblingDragData(sourceData) && isSortable(source)) {
        const start = siblingStart.current
        if (!start) return
        const currentIds = siblingPreviewRef.current?.groupKey === start.groupKey ? siblingPreviewRef.current.ids : start.ids
        const items = currentIds.map((id) => ({ id: `sibling:${id}`, folderId: id }))
        const nextIds = move(items, event).map((entry) => entry.folderId)
        siblingPreviewRef.current = { groupKey: start.groupKey, ids: nextIds }
        setSiblingPreview({ groupKey: start.groupKey, ids: nextIds })
        return
      }
      if (source?.type === MAIL_DRAG_TYPE) {
        const targetData = target?.data as AutoExpandDropData | SidebarDropData | undefined
        if (targetData?.kind === 'auto-expand') {
          const timerKey = targetData.targetType === 'more'
            ? 'more'
            : targetData.targetType === 'account-group'
              ? accountGroupStorageKey(targetData.id)
              : `${targetData.targetType}:${targetData.id}`
          if (expandTimer.current?.key !== timerKey) {
            clearExpandTimer()
            const delay = targetData.targetType === 'more' ? 350 : 500
            const handle = setTimeout(() => {
              setDragRevealed((current) => (current.has(timerKey) ? current : new Set([...current, timerKey])))
              expandTimer.current = null
            }, delay)
            expandTimer.current = { key: timerKey, handle }
          }
          return
        }
        if (targetData?.kind === 'sidebar-drop' && targetData.target.kind === 'folder' && !targetData.target.fromPinned) {
          const folder = targetData.target.folder
          const timerKey = `folder:${folder.id}`
          if (collapsed.has(folder.id) && !dragRevealed.has(timerKey)) {
            if (expandTimer.current?.key !== timerKey) {
              clearExpandTimer()
              const handle = setTimeout(() => {
                setDragRevealed((current) => (current.has(timerKey) ? current : new Set([...current, timerKey])))
                expandTimer.current = null
              }, 500)
              expandTimer.current = { key: timerKey, handle }
            }
            return
          }
        }
        clearExpandTimer()
      }
    },
    onDragEnd: (event) => {
      setSortingFolders(false)
      clearExpandTimer()
      clearAccountGroupExpandTimer()
      const joinedGroupId = joinTargetGroupIdRef.current
      joinTargetGroupIdRef.current = null
      setJoinTargetGroupId(null)
      setDraggingAccountGroupId(undefined)
      setDraggingGroupId(null)
      const sourceData = event.operation.source?.data as PinnedDragData | TagDragData | SiblingDragData | AccountDragData | GroupDragData | undefined
      const targetData = event.operation.target?.data as AccountUngroupDropData | AccountGroupJoinDropData | undefined
      if (sourceData?.kind === 'pinned-folder' || sourceData?.kind === 'pinned-tag') {
        const initial = pinnedStartKeys.current
        const current = pinnedItems.map((entry) => entry.key)
        const nextEntries = pinnedPreviewRef.current ?? pinnedItems
        const nextKeys = nextEntries.map((entry) => entry.key)
        pinnedPreviewRef.current = null
        if (
          event.canceled
          || initial.length !== current.length
          || initial.some((id, idx) => id !== current[idx])
          || !nextKeys.some((id, idx) => id !== current[idx])
        ) {
          setPinnedPreview(null)
          return
        }
        const nextFolderIds = nextEntries
          .filter((entry): entry is Extract<PinnedEntry, { kind: 'folder' }> => entry.kind === 'folder')
          .map((entry) => entry.folder.id)
        const nextTagIds = nextEntries
          .filter((entry): entry is Extract<PinnedEntry, { kind: 'tag' }> => entry.kind === 'tag')
          .map((entry) => entry.tag.id)
        if (onUpdateSidebar) {
          onUpdateSidebar(setPinnedOrder(sidebar, nextKeys, nextTagIds, new Set(pinnedItems.map((entry) => entry.key))))
        }
        const prevFolderIds = pinnedFolders.map((folder) => folder.id)
        const folderOrderChanged = nextFolderIds.length === prevFolderIds.length
          && nextFolderIds.some((id, idx) => id !== prevFolderIds[idx])
        if (client && folderOrderChanged) {
          void client.reorderPinnedFolders(nextFolderIds)
            .then(() => onFoldersChanged?.())
            .catch((cause) => toast.error(t('mail:folderOperationFailed'), { description: errorText(cause) }))
            .finally(() => setPinnedPreview(null))
        } else {
          setPinnedPreview(null)
        }
        return
      }
      if (sourceData?.kind === 'sidebar-tag') {
        const initial = tagStartIds.current
        const current = tags.map((tag) => tag.id)
        const next = (tagPreviewRef.current ?? tags).map((tag) => tag.id)
        tagPreviewRef.current = null
        if (
          event.canceled
          || !onReorderTags
          || initial.length !== current.length
          || initial.some((id, idx) => id !== current[idx])
          || !next.some((id, idx) => id !== current[idx])
        ) {
          setTagPreview(null)
          return
        }
        void onReorderTags(next)
          .catch(() => undefined)
          .finally(() => setTagPreview(null))
        return
      }
      if (sourceData?.kind === 'sidebar-account-group') {
        const start = accountGroupStartState.current
        const previewState = accountGroupPreviewRef.current
        accountGroupStartState.current = null
        accountGroupPreviewRef.current = null
        if (event.canceled || !start || !previewState || !onUpdateAccountGroups) {
          setAccountGroupPreview(null)
          return
        }
        const startTree = resolveAccountTree({
          allRemoteAccounts,
          visibleAccountIds: visibleRemoteAccountIds,
          accountGroups: start.accountGroups,
          accountTreeOrder: start.accountTreeOrder,
        })
        const nextTree = resolveAccountTree({
          allRemoteAccounts,
          visibleAccountIds: visibleRemoteAccountIds,
          accountGroups: previewState.accountGroups,
          accountTreeOrder: previewState.accountTreeOrder,
        })
        const startKeys = startTree.visibleNodes.map((node) => node.key)
        const nextKeys = nextTree.visibleNodes.map((node) => node.key)
        if (!nextKeys.some((key, idx) => key !== startKeys[idx])) {
          setAccountGroupPreview(null)
          return
        }
        const finalState = reorderTopLevelAccountTree({
          allRemoteAccounts,
          accountGroups: start.accountGroups,
          accountTreeOrder: start.accountTreeOrder,
          reorderedVisibleKeys: nextKeys,
        })
        const seq = ++accountReorderSeqRef.current
        void commitAccountGroupState(finalState).finally(() => {
          if (accountReorderSeqRef.current === seq) setAccountGroupPreview(null)
        })
        return
      }
      if (sourceData?.kind === 'sidebar-account') {
        const start = accountGroupStartState.current
        const previewState = accountGroupPreviewRef.current
        accountGroupStartState.current = null
        accountGroupPreviewRef.current = null
        if (event.canceled) {
          accountPreviewRef.current = null
          setAccountPreview(null)
          setAccountGroupPreview(null)
          return
        }
        const isEmptySlotDrop = targetData?.kind === 'account-group-join'
          && String(event.operation.target?.id) === `account-group-empty:${targetData.groupId}`
        if (start && (start.accountGroups.length > 0 || joinedGroupId !== null || isEmptySlotDrop || targetData?.kind === 'account-ungroup-drop') && onUpdateAccountGroups) {
          accountPreviewRef.current = null
          setAccountPreview(null)
          let nextState: AccountGroupState | null = null
          if (joinedGroupId !== null) {
            nextState = moveAccountToGroup({
              allRemoteAccounts,
              accountGroups: start.accountGroups,
              accountTreeOrder: start.accountTreeOrder,
              accountId: sourceData.account.id,
              targetGroupId: joinedGroupId,
            })
          } else if (isEmptySlotDrop) {
            nextState = moveAccountToGroup({
              allRemoteAccounts,
              accountGroups: start.accountGroups,
              accountTreeOrder: start.accountTreeOrder,
              accountId: sourceData.account.id,
              targetGroupId: targetData.groupId,
            })
          } else if (targetData?.kind === 'account-ungroup-drop') {
            nextState = moveAccountToGroup({
              allRemoteAccounts,
              accountGroups: start.accountGroups,
              accountTreeOrder: start.accountTreeOrder,
              accountId: sourceData.account.id,
              targetGroupId: null,
            })
          } else if (previewState) {
            nextState = buildCanonicalState(
              allRemoteAccounts,
              previewState.accountGroups,
              previewState.accountTreeOrder,
            )
          }
          const changed = nextState && (
            JSON.stringify(nextState.accountGroups) !== JSON.stringify(start.accountGroups)
            || JSON.stringify(nextState.accountTreeOrder) !== JSON.stringify(start.accountTreeOrder)
          )
          if (!nextState || !changed) {
            setAccountGroupPreview(null)
            return
          }
          const seq = ++accountReorderSeqRef.current
          void commitAccountGroupState(nextState).finally(() => {
            if (accountReorderSeqRef.current === seq) setAccountGroupPreview(null)
          })
          return
        }
        setAccountGroupPreview(null)
        const initial = accountStartIds.current
        const current = remoteAccounts.map((account) => account.id)
        const next = (accountPreviewRef.current ?? remoteAccounts).map((account) => account.id)
        accountPreviewRef.current = null
        if (
          !onReorderAccounts
          || initial.length !== current.length
          || initial.some((id, idx) => id !== current[idx])
          || !next.some((id, idx) => id !== current[idx])
        ) {
          setAccountPreview(null)
          return
        }
        const seq = ++accountReorderSeqRef.current
        void Promise.resolve(onReorderAccounts(next))
          .catch(() => undefined)
          .finally(() => {
            if (accountReorderSeqRef.current === seq) setAccountPreview(null)
          })
        return
      }
      if (isSiblingDragData(sourceData)) {
        const start = siblingStart.current
        const preview = siblingPreviewRef.current
        siblingStart.current = null
        siblingPreviewRef.current = null
        if (!start || event.canceled) {
          setSiblingPreview(null)
          return
        }
        const current = siblingGroupsRef.current.get(start.groupKey)?.ids ?? []
        const next = preview?.groupKey === start.groupKey ? preview.ids : current
        if (
          start.ids.length !== current.length
          || start.ids.some((id, idx) => id !== current[idx])
          || !next.some((id, idx) => id !== current[idx])
        ) {
          setSiblingPreview(null)
          return
        }
        const hasArchived = start.parentId === null && next.some(isArchivedItemToken)
        const prevFolderIds = current.filter((id) => !isArchivedItemToken(id))
        const nextFolderIds = next.filter((id) => !isArchivedItemToken(id))
        const folderOrderChanged = prevFolderIds.length === nextFolderIds.length
          && nextFolderIds.some((id, idx) => id !== prevFolderIds[idx])
        if (folderOrderChanged && !client) {
          setSiblingPreview(null)
          return
        }
        const prevAnchor = archivedPlacementRef.current[start.accountId]
        const nextAnchor = hasArchived
          ? deriveArchivedPlacement(
              start.accountId,
              next,
              folders.find((folder) => folder.accountId === start.accountId && folder.selectable && folder.role === 'inbox')?.id ?? null,
            )
          : prevAnchor
        const archivedChanged = hasArchived && nextAnchor !== prevAnchor
        if (archivedChanged) {
          updateArchivedPlacement(start.accountId, nextAnchor)
        }
        if (folderOrderChanged && client) {
          void client.reorderFolders(start.accountId, start.parentId, nextFolderIds)
            .then(() => onFoldersChanged?.())
            .catch((cause) => {
              if (archivedChanged) updateArchivedPlacement(start.accountId, prevAnchor)
              toast.error(t('mail:folderOperationFailed'), { description: errorText(cause) })
            })
            .finally(() => setSiblingPreview(null))
        } else {
          setSiblingPreview(null)
        }
      }
    },
  })

  const orderSiblings = (groupKey: string, nodes: FolderNode[]): FolderNode[] => {
    if (!siblingPreview || siblingPreview.groupKey !== groupKey) return nodes
    const byId = new Map(nodes.map((node) => [node.folder.id, node]))
    const ordered = siblingPreview.ids.map((id) => byId.get(id)).filter((node): node is FolderNode => Boolean(node))
    return ordered.length === nodes.length ? ordered : nodes
  }

  const orderRootEntries = (groupKey: string, entries: AccountRootEntry[]): AccountRootEntry[] => {
    if (!siblingPreview || siblingPreview.groupKey !== groupKey) return entries
    const byKey = new Map(entries.map((entry) => [entry.key, entry]))
    const ordered = siblingPreview.ids.map((key) => byKey.get(key)).filter((entry): entry is AccountRootEntry => Boolean(entry))
    return ordered.length === entries.length ? ordered : entries
  }

  /** Each account's folder of this role, in the user's account order. */
  const byAccount = (role: FolderRole): AccountChild[] => displayedRemoteAccounts.flatMap((account) => {
    const folder = folders.find((item) => item.accountId === account.id && item.selectable && item.role === role)
    if (!folder) return []
    const badge = role === 'inbox' ? countBadge(folder.unreadCount, folder.countsKnown)
      : role === 'junk' && folder.countsKnown && folder.unreadCount > 0 ? <UnreadDot /> : null
    const node = findFolderNode(accountTrees.get(account.id) ?? [], folder.id)
    const stats = node ? folderMarkReadStats(node) : null
    const markAllRead: MarkAllReadMenuAction | undefined = onMarkScopeRead && stats ? {
      enabled: !stats.countsKnown || stats.unreadCount > 0,
      onTrigger: () => onMarkScopeRead({
        scope: { kind: 'folder', folderId: folder.id },
        label: `${account.displayName} · ${folderLabel(folder)}`,
        unreadCount: stats.unreadCount,
        countsKnown: stats.countsKnown,
        alwaysConfirm: false,
      }),
    } : undefined
    const folderActions = client && (role === 'trash' || role === 'junk') ? (
      <ContextMenuItem
        variant="destructive"
        disabled={folder.countsKnown && folder.totalCount === 0}
        onClick={() => setEmptyingFolder(folder)}
      >
        <HugeiconsIcon icon={Delete02Icon} />
        {role === 'junk' ? t('mail:folderMenu.emptyJunk') : t('mail:folderMenu.emptyTrash')}
      </ContextMenuItem>
    ) : undefined
    const dropTarget: SidebarDropTarget | undefined = (role === 'inbox' || role === 'junk' || role === 'trash')
      ? { kind: 'folder', folder }
      : undefined
    return [{
      account,
      badge,
      active: folder.id === selectedId,
      mailbox: { kind: 'folder', folder },
      markAllRead,
      folderActions,
      dropId: dropTarget ? `drop-top-folder:${role}:${folder.id}` : undefined,
      dropTarget,
    }]
  })
  const archivedByAccount: AccountChild[] = displayedRemoteAccounts.flatMap((account) => {
    const inbox = inboxes.find((folder) => folder.accountId === account.id)
    if (!inbox) return []
    return [{
      account,
      badge: countBadge(inbox.archivedUnreadCount, true),
      active: mailbox.kind === 'archived' && mailbox.accountId === account.id,
      mailbox: { kind: 'archived', accountId: account.id },
      dropId: `drop-top-archive:${account.id}`,
      dropTarget: { kind: 'archive', accountId: account.id },
      markAllRead: onMarkScopeRead ? {
        enabled: inbox.archivedUnreadCount > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'archived', accountId: account.id },
          label: `${account.displayName} · ${t('mail:archivedFolder')}`,
          unreadCount: inbox.archivedUnreadCount,
          countsKnown: true,
          alwaysConfirm: false,
        }),
      } : undefined,
    }]
  })
  const snoozedByAccount: AccountChild[] = displayedRemoteAccounts.flatMap((account) => {
    const inbox = inboxes.find((folder) => folder.accountId === account.id)
    const acctRem = remindersByAccount.get(account.id)
    const due = acctRem?.dueCount ?? 0
    const count = Math.max(inbox?.snoozedCount ?? 0, due + (acctRem?.upcomingCount ?? 0))
    if (count === 0 && !(mailbox.kind === 'snoozed' && mailbox.accountId === account.id)) return []
    return [{
      account,
      badge: count > 0 ? (
        <span
          aria-label={t('mail:snoozedCount', { count })}
          className={due > 0 ? 'font-medium text-amber-600 dark:text-amber-400' : undefined}
        >
          {count}
        </span>
      ) : null,
      active: mailbox.kind === 'snoozed' && mailbox.accountId === account.id,
      mailbox: { kind: 'snoozed', accountId: account.id },
    }]
  })
  const setAsideByAccount: AccountChild[] = displayedRemoteAccounts.flatMap((account) => {
    const inbox = inboxes.find((folder) => folder.accountId === account.id)
    const count = inbox?.setAsideCount ?? 0
    const unread = inbox?.setAsideUnreadCount ?? 0
    if (count === 0 && !(mailbox.kind === 'setAside' && mailbox.accountId === account.id)) return []
    return [{
      account,
      badge: count > 0 ? <span aria-label={t('mail:setAsideCount', { count })}>{count}</span> : null,
      active: mailbox.kind === 'setAside' && mailbox.accountId === account.id,
      mailbox: { kind: 'setAside', accountId: account.id },
      dropId: `drop-top-set-aside:${account.id}`,
      dropTarget: { kind: 'setAside', accountId: account.id },
      markAllRead: onMarkScopeRead ? {
        enabled: unread > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'setAside', accountId: account.id },
          label: `${account.displayName} · ${t('mail:setAsideFolder')}`,
          unreadCount: unread,
          countsKnown: true,
          alwaysConfirm: false,
        }),
      } : undefined,
    }]
  })
  const unreadByAccount: AccountChild[] = displayedRemoteAccounts.map((account) => {
    const tree = partitionedTrees.get(account.id)?.visible ?? []
    const unread = tree.reduce((total, node) => total + node.unreadWithChildren, 0)
    const countsKnown = tree.every((node) => node.countsKnown)
    return {
      account,
      badge: countBadge(unread, countsKnown),
      active: mailbox.kind === 'unread' && mailbox.accountId === account.id,
      mailbox: { kind: 'unread', accountId: account.id },
    }
  })
  const starredByAccount: AccountChild[] = displayedRemoteAccounts.map((account) => ({
    account,
    badge: null,
    active: mailbox.kind === 'starred' && mailbox.accountId === account.id,
    mailbox: { kind: 'starred', accountId: account.id },
    dropId: `drop-top-star:${account.id}`,
    dropTarget: { kind: 'star', accountId: account.id },
  }))
  const draftsByAccount: AccountChild[] = displayedRemoteAccounts.map((account) => {
    const count = draftCountsByAccount?.[account.id] ?? 0
    return {
      account,
      badge: null,
      title: count > 0 ? `${account.emailAddress} · ${t('mail:draftCount', { count })}` : account.emailAddress,
      active: mailbox.kind === 'drafts' && mailbox.accountId === account.id,
      mailbox: { kind: 'drafts', accountId: account.id },
    }
  })
  const outboxByAccount: AccountChild[] = displayedRemoteAccounts.flatMap((account) => {
    const count = outboxCountsByAccount?.[account.id] ?? 0
    if (count === 0 && !(mailbox.kind === 'outbox' && mailbox.accountId === account.id)) return []
    return [{
      account,
      badge: count > 0 ? <span aria-label={t('mail:outboxCount', { count })}>{count}</span> : null,
      active: mailbox.kind === 'outbox' && mailbox.accountId === account.id,
      mailbox: { kind: 'outbox', accountId: account.id },
    }]
  })
  const blockedByAccount: AccountChild[] = displayedRemoteAccounts.map((account) => ({
    account,
    badge: null,
    active: mailbox.kind === 'blocked' && mailbox.accountId === account.id,
    mailbox: { kind: 'blocked', accountId: account.id },
  }))
  const isUnified = (role: FolderRole) => mailbox.kind === 'unified' && mailbox.role === role
  const unifiedMarkAllRead = (role: FolderRole, label: string): MarkAllReadMenuAction | undefined => {
    if (!onMarkScopeRead) return undefined
    if (role === 'inbox') {
      return {
        enabled: !unifiedCountsKnown || unifiedUnread > 0,
        onTrigger: () => onMarkScopeRead({ scope: { kind: 'unifiedRole', role: 'inbox' }, label, unreadCount: unifiedUnread, countsKnown: unifiedCountsKnown, alwaysConfirm: true }),
      }
    }
    if (role === 'junk') {
      return {
        enabled: !junkCountsKnown || junkUnreadCount > 0,
        onTrigger: () => onMarkScopeRead({ scope: { kind: 'unifiedRole', role: 'junk' }, label, unreadCount: junkUnreadCount, countsKnown: junkCountsKnown, alwaysConfirm: true }),
      }
    }
    if (role === 'trash') {
      return {
        enabled: !trashCountsKnown || trashUnreadCount > 0,
        onTrigger: () => onMarkScopeRead({ scope: { kind: 'unifiedRole', role: 'trash' }, label, unreadCount: trashUnreadCount, countsKnown: trashCountsKnown, alwaysConfirm: true }),
      }
    }
    return undefined
  }
  const resolvedSidebar = useMemo(() => resolveSidebarLayout(sidebar), [sidebar])
  const zoneLabel = (zone: SidebarZone) => {
    switch (zone) {
      case 'header': return t('mail:sidebarMenu.zoneHeader')
      case 'main': return t('mail:sidebarMenu.zoneMain')
      case 'more': return t('mail:sidebarMenu.zoneMore')
      case 'hidden': return t('mail:sidebarMenu.zoneHidden')
    }
  }
  const sidebarItemMenuActions = (id: SidebarItemId, currentZone: SidebarZone): React.ReactNode => {
    if (!onUpdateSidebar && !onCustomizeSidebar) return undefined
    const zones = allowedZonesForSidebarItem(id)
    return (
      <>
        {onUpdateSidebar && (
          <ContextMenuSub>
            <ContextMenuSubTrigger>
              <HugeiconsIcon icon={SidebarLeftIcon} />
              <span>{t('mail:sidebarMenu.position')}</span>
            </ContextMenuSubTrigger>
            <ContextMenuSubContent className="w-40">
              {zones.map((zone) => (
                <ContextMenuItem
                  key={zone}
                  disabled={zone === currentZone}
                  onClick={() => onUpdateSidebar(toSidebarSettings(moveSidebarItemToZone(resolvedSidebar, id, zone), sidebar))}
                  className="justify-between"
                >
                  <span>{zoneLabel(zone)}</span>
                  {zone === currentZone && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 text-primary" />}
                </ContextMenuItem>
              ))}
            </ContextMenuSubContent>
          </ContextMenuSub>
        )}
        {onCustomizeSidebar && (
          <ContextMenuItem onClick={onCustomizeSidebar}>
            <HugeiconsIcon icon={Settings01Icon} />
            <span>{t('mail:sidebarMenu.customize')}</span>
          </ContextMenuItem>
        )}
      </>
    )
  }
  const roleRow = (
    role: 'inbox' | 'sent' | 'junk' | 'trash',
    icon: IconSvgElement,
    label: string,
    zone: SidebarZone,
    badge: React.ReactNode = null,
  ) => {
    const dropTarget: SidebarDropTarget | undefined = (role === 'inbox' || role === 'junk' || role === 'trash')
      ? { kind: 'unifiedRole', role }
      : undefined
    return (
      <TopRow
        icon={icon} label={label} badge={badge}
        active={isUnified(role)} onSelect={() => onSelect({ kind: 'unified', role })}
        accounts={byAccount(role)} open={isOpen(`role:${role}`)} onOpenChange={(next) => setOpen(`role:${role}`, next)} onSelectChild={onSelect}
        markAllRead={unifiedMarkAllRead(role, label)}
        extraActions={sidebarItemMenuActions(role, zone)}
        dropId={dropTarget ? `drop-top-role:${role}` : undefined}
        dropTarget={dropTarget}
      />
    )
  }
  const renderStaticRow = (id: SidebarItemId, zone: SidebarZone): React.ReactNode => {
    switch (id) {
      case 'now':
        return (
          <TopRow
            icon={SunriseIcon}
            label={t('mail:nowView')}
            badge={null}
            active={mailbox.kind === 'now'}
            onSelect={() => onSelect({ kind: 'now' })}
            accounts={[]}
            open={false}
            onOpenChange={() => undefined}
            onSelectChild={onSelect}
            extraActions={sidebarItemMenuActions('now', zone)}
          />
        )
      case 'contacts':
        return (
          <TopRow
            icon={UserMultiple02Icon}
            label={t('mail:contactsView')}
            badge={null}
            active={mailbox.kind === 'contacts'}
            onSelect={() => onSelect({ kind: 'contacts' })}
            accounts={[]}
            open={false}
            onOpenChange={() => undefined}
            onSelectChild={onSelect}
            extraActions={sidebarItemMenuActions('contacts', zone)}
          />
        )
      case 'inbox':
        return roleRow('inbox', InboxIcon, t('mail:inbox'), zone, unifiedCountsKnown ? countBadge(unifiedUnread, true) : countBadge(0, false))
      case 'unread':
        return (
          <TopRow
            icon={Mail01Icon}
            label={t('mail:allUnread')}
            badge={null}
            active={mailbox.kind === 'unread' && !mailbox.accountId}
            onSelect={() => onSelect({ kind: 'unread' })}
            accounts={unreadByAccount}
            open={isOpen('role:unread')}
            onOpenChange={(next) => setOpen('role:unread', next)}
            onSelectChild={onSelect}
            extraActions={sidebarItemMenuActions('unread', zone)}
          />
        )
      case 'starred':
        return (
          <TopRow
            icon={StarIcon}
            label={t('mail:starredView')}
            badge={null}
            active={mailbox.kind === 'starred' && !mailbox.accountId}
            onSelect={() => onSelect({ kind: 'starred' })}
            accounts={starredByAccount}
            open={isOpen('role:starred')}
            onOpenChange={(next) => setOpen('role:starred', next)}
            onSelectChild={onSelect}
            extraActions={sidebarItemMenuActions('starred', zone)}
            dropId="drop-top-star:all"
            dropTarget={{ kind: 'star', accountId: null }}
          />
        )
      case 'drafts':
        // Drafts never clear themselves, so a standing number would turn into
        // noise. The count stays in the tooltip and the drafts view's own header.
        return (
          <TopRow
            icon={File01Icon}
            label={t('mail:drafts')}
            title={draftCount > 0 ? `${t('mail:drafts')} · ${t('mail:draftCount', { count: draftCount })}` : undefined}
            badge={null}
            active={mailbox.kind === 'drafts' && !mailbox.accountId}
            onSelect={() => onSelect({ kind: 'drafts' })}
            accounts={draftsByAccount}
            open={isOpen('role:drafts')}
            onOpenChange={(next) => setOpen('role:drafts', next)}
            onSelectChild={onSelect}
            extraActions={sidebarItemMenuActions('drafts', zone)}
          />
        )
      case 'sent':
        return roleRow('sent', SentIcon, t('mail:sent'), zone)
      case 'archived':
        return (
          <TopRow
            icon={Archive03Icon} label={t('mail:archive')} badge={countBadge(archivedUnread, true)}
            active={mailbox.kind === 'archived' && !mailbox.accountId} onSelect={() => onSelect({ kind: 'archived', accountId: null })}
            accounts={archivedByAccount} open={isOpen('role:archived')} onOpenChange={(next) => setOpen('role:archived', next)} onSelectChild={onSelect}
            dropId="drop-top-archive:all"
            dropTarget={{ kind: 'archive', accountId: null }}
            markAllRead={onMarkScopeRead ? {
              enabled: archivedUnread > 0,
              onTrigger: () => onMarkScopeRead({ scope: { kind: 'archived', accountId: null }, label: t('mail:archive'), unreadCount: archivedUnread, countsKnown: true, alwaysConfirm: true }),
            } : undefined}
            extraActions={sidebarItemMenuActions('archived', zone)}
          />
        )
      case 'junk':
        return roleRow('junk', SpamIcon, t('mail:junk'), zone, junkUnread ? <UnreadDot /> : null)
      case 'trash':
        return roleRow('trash', Delete02Icon, t('mail:trash'), zone)
    }
  }
  const renderSnoozedRow = () => (
    <TopRow
      icon={Clock01Icon}
      label={t('mail:snoozedView')}
      badge={remindersTotal > 0 ? (
        <span
          aria-label={t('mail:snoozedCount', { count: remindersTotal })}
          className={remindersDue > 0 ? 'font-medium text-amber-600 dark:text-amber-400' : undefined}
        >
          {remindersTotal}
        </span>
      ) : null}
      active={mailbox.kind === 'snoozed' && !mailbox.accountId}
      onSelect={() => onSelect({ kind: 'snoozed', accountId: null })}
      accounts={snoozedByAccount}
      open={isOpen('role:snoozed')}
      onOpenChange={(next) => setOpen('role:snoozed', next)}
      onSelectChild={onSelect}
    />
  )
  const renderSetAsideRow = () => (
    <TopRow
      icon={Bookmark02Icon}
      label={t('mail:setAsideView')}
      badge={setAsideTotal > 0 ? <span aria-label={t('mail:setAsideCount', { count: setAsideTotal })}>{setAsideTotal}</span> : null}
      active={mailbox.kind === 'setAside' && !mailbox.accountId}
      onSelect={() => onSelect({ kind: 'setAside', accountId: null })}
      accounts={setAsideByAccount}
      open={isOpen('role:setAside')}
      onOpenChange={(next) => setOpen('role:setAside', next)}
      onSelectChild={onSelect}
      dropId="drop-top-set-aside"
      dropTarget={{ kind: 'setAside', accountId: null }}
      markAllRead={onMarkScopeRead ? {
        enabled: setAsideUnread > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'setAside', accountId: null },
          label: t('mail:setAsideView'),
          unreadCount: setAsideUnread,
          countsKnown: true,
          alwaysConfirm: remoteAccounts.length > 1,
        }),
      } : undefined}
    />
  )
  const renderOutboxRow = () => (
    <TopRow
      icon={MailUpload01Icon}
      label={t('mail:outbox')}
      badge={outboxCount > 0 ? <span aria-label={t('mail:outboxCount', { count: outboxCount })}>{outboxCount}</span> : null}
      active={mailbox.kind === 'outbox' && !mailbox.accountId}
      onSelect={() => onSelect({ kind: 'outbox' })}
      accounts={outboxByAccount}
      open={isOpen('role:outbox')}
      onOpenChange={(next) => setOpen('role:outbox', next)}
      onSelectChild={onSelect}
    />
  )
  const showOutbox = outboxCount > 0 || mailbox.kind === 'outbox'
  const snoozedAnchor: SidebarItemId | null = resolvedSidebar.main.includes('starred')
    ? 'starred'
    : resolvedSidebar.main.includes('inbox')
      ? 'inbox'
      : null
  const outboxAnchor: SidebarItemId | null = resolvedSidebar.main.includes('sent')
    ? 'sent'
    : resolvedSidebar.main.includes('drafts')
      ? 'drafts'
      : null
  const headerRows: [string, () => React.ReactNode][] = resolvedSidebar.header.map((id) => [
    id,
    () => renderStaticRow(id, 'header'),
  ])
  const mainRows: [string, () => React.ReactNode][] = []
  if (showSnoozed && snoozedAnchor === null) {
    mainRows.push(['snoozed', renderSnoozedRow])
  }
  if (showSetAside && snoozedAnchor === null) {
    mainRows.push(['setAside', renderSetAsideRow])
  }
  for (const id of resolvedSidebar.main) {
    mainRows.push([id, () => renderStaticRow(id, 'main')])
    if (showSnoozed && id === snoozedAnchor) {
      mainRows.push(['snoozed', renderSnoozedRow])
    }
    if (showSetAside && id === snoozedAnchor) {
      mainRows.push(['setAside', renderSetAsideRow])
    }
    if (showOutbox && id === outboxAnchor) {
      mainRows.push(['outbox', renderOutboxRow])
    }
  }
  if (showOutbox && outboxAnchor === null) {
    mainRows.push(['outbox', renderOutboxRow])
  }
  const moreRows: [string, () => React.ReactNode][] = [
    ...resolvedSidebar.more.map((id): [string, () => React.ReactNode] => [
      id,
      () => renderStaticRow(id, 'more'),
    ]),
    ...(showBlocked || mailbox.kind === 'blocked'
      ? [['blocked', () => (
        <TopRow
          icon={UnavailableIcon}
          label={t('mail:blockedView')}
          badge={null}
          active={mailbox.kind === 'blocked' && !mailbox.accountId}
          onSelect={() => onSelect({ kind: 'blocked' })}
          accounts={blockedByAccount}
          open={isOpen('role:blocked')}
          onOpenChange={(next) => setOpen('role:blocked', next)}
          onSelectChild={onSelect}
        />
      )] as [string, () => React.ReactNode]]
      : []),
  ]
  const moreOpen = isOpen('more') || (Boolean(activeMailDrag) && dragRevealed.has('more'))

  // When the selection changes, open what it takes to show it, unless it is in sight
  // already: a view under 更多 opens 更多; a folder opens its account, unless the
  // top row it belongs to lists it.
  const shownUnderTop = (role: FolderRole, children: AccountChild[]) => {
    if (role !== 'inbox' && role !== 'sent' && role !== 'junk' && role !== 'trash') return false
    const zone = findSidebarItemZone(resolvedSidebar, role)
    if (zone === 'hidden') return false
    return children.length > 1 && isOpen(`role:${role}`) && (zone !== 'more' || moreOpen)
  }
  const isPinnedFolder = mailbox.kind === 'folder' && pinnedFolders.some((folder) => folder.id === mailbox.folder.id)
  const revealAccountKeys = (accountId: string) => {
    if (accountsById.get(accountId)?.authentication.kind === 'local') {
      return [`account:${accountId}`]
    }
    const parentGroup = accountTree.groupByAccountId.get(accountId)
    return parentGroup
      ? ['section:mailboxes', accountGroupStorageKey(parentGroup.id), `account:${accountId}`]
      : ['section:mailboxes', `account:${accountId}`]
  }
  const reveal: string[] = (() => {
    const topItemId = mailboxToSidebarItemId(mailbox)
    if (topItemId !== null) {
      const zone = findSidebarItemZone(resolvedSidebar, topItemId)
      const selectedAccount = mailboxAccountId(mailbox)
      if (!selectedAccount) {
        return zone === 'more' ? ['more'] : []
      }
      if (mailbox.kind === 'archived') {
        const shownInTopArchived = zone !== 'hidden'
          && archivedByAccount.length > 1
          && isOpen('role:archived')
          && (zone !== 'more' || moreOpen)
        return shownInTopArchived ? [] : revealAccountKeys(selectedAccount)
      }
      const children = mailbox.kind === 'unread'
        ? unreadByAccount
        : mailbox.kind === 'starred'
          ? starredByAccount
          : mailbox.kind === 'drafts'
            ? draftsByAccount
            : []
      if (zone === 'hidden' || children.length <= 1) return []
      return zone === 'more' ? ['more', `role:${topItemId}`] : [`role:${topItemId}`]
    }
    if (mailbox.kind === 'blocked') {
      return mailbox.accountId && blockedByAccount.length > 1 ? ['more', 'role:blocked'] : ['more']
    }
    if (mailbox.kind === 'outbox') {
      return mailbox.accountId && outboxByAccount.length > 1 ? ['role:outbox'] : []
    }
    if (mailbox.kind === 'snoozed') {
      if (mailbox.accountId && !(snoozedByAccount.length > 1 && isOpen('role:snoozed'))) {
        return snoozedByAccount.length > 1 ? ['role:snoozed'] : revealAccountKeys(mailbox.accountId)
      }
      return []
    }
    if (mailbox.kind === 'setAside') {
      if (mailbox.accountId && !(setAsideByAccount.length > 1 && isOpen('role:setAside'))) {
        return setAsideByAccount.length > 1 ? ['role:setAside'] : revealAccountKeys(mailbox.accountId)
      }
      return []
    }
    if (mailbox.kind === 'tag') {
      if (pinnedTagIdSet.has(mailbox.tagId) && isSectionOpen('pinned')) return []
      if (!sidebar?.hideTagsSection) return ['section:tags']
      return pinnedTagIdSet.has(mailbox.tagId) ? ['section:pinned'] : []
    }
    if (mailbox.kind === 'folder') {
      if (isPinnedFolder) return ['section:pinned']
      if (!shownUnderTop(mailbox.folder.role, byAccount(mailbox.folder.role))) {
        return revealAccountKeys(mailbox.folder.accountId)
      }
    }
    return []
  })()
  const selectionKey = JSON.stringify([
    mailbox.kind,
    mailbox.kind === 'folder'
      ? mailbox.folder.id
      : mailbox.kind === 'unified'
        ? mailbox.role
        : mailbox.kind === 'tag'
          ? mailbox.tagId
          : mailboxAccountId(mailbox),
  ])
  // `null` first, so a selection the sidebar starts with is revealed as well.
  const [revealedFor, setRevealedFor] = useState<string | null>(null)
  if (revealedFor !== selectionKey) {
    // Adjusting state during render: React re-renders before painting, so nothing flickers.
    setRevealedFor(selectionKey)
    const missing = reveal.filter((id) => !isOpen(id))
    if (missing.length > 0) setRevealed((current) => new Set([...current, ...missing]))
  }

  const pinnedUnreadTotal = useMemo(
    () => displayedPinned.reduce((sum, entry) => (
      entry.kind === 'folder'
        ? sum + (countsUnread(entry.folder) ? countedUnread(entry.folder) : 0)
        : sum + entry.tag.unreadCount
    ), 0),
    [displayedPinned],
  )
  const tagsUnreadTotal = useMemo(
    () => displayedTags.reduce((sum, tag) => sum + tag.unreadCount, 0),
    [displayedTags],
  )
  const mailboxesUnreadTotal = remoteAccounts.reduce((sum, account) => {
    const part = partitionedTrees.get(account.id)
    if (!part) return sum
    return sum + part.visible.reduce((acc, node) => acc + node.unreadWithChildren, 0)
  }, 0)
  const visibleLocalAccounts = localAccounts.filter((account) => folders.some((folder) => folder.accountId === account.id && folder.role !== 'trash'))
  const showTagsGroup = !sidebar?.hideTagsSection && (displayedTags.length > 0 || Boolean(onCreateTag) || Boolean(onUpdateSidebar))
  const visibleSectionIds: SidebarSectionId[] = sectionOrder.filter((id) => {
    if (id === 'pinned') return displayedPinned.length > 0
    if (id === 'tags') return showTagsGroup
    if (id === 'mailboxes') return loading || remoteAccounts.length > 0 || visibleGroups.length > 0
    if (id === 'localFolders') return visibleLocalAccounts.length > 0
    return false
  })

  const mailboxesSectionExtraMenu = showAccountGroupControls ? (
    <>
      <ContextMenuItem disabled={!canCreateGroup} onClick={() => triggerOpenGroupDialog({ mode: 'create' })}>
        <HugeiconsIcon icon={Add01Icon} />
        <span>{t('mail:accountGroupNew')}</span>
      </ContextMenuItem>
      <ContextMenuItem disabled={!canAutoGroup} onClick={triggerGroupByProvider}>
        <HugeiconsIcon icon={Layers01Icon} />
        <span>{t('mail:accountGroupByProvider')}</span>
      </ContextMenuItem>
      {visibleGroups.length > 0 && (
        <>
          <ContextMenuSeparator />
          <ContextMenuItem onClick={() => setManyGroupsExpanded(visibleGroups.map((group) => group.id), true)}>
            <HugeiconsIcon icon={UnfoldMoreIcon} />
            <span>{t('mail:accountGroupExpandAll')}</span>
          </ContextMenuItem>
          <ContextMenuItem onClick={() => setManyGroupsExpanded(visibleGroups.map((group) => group.id), false)}>
            <HugeiconsIcon icon={UnfoldLessIcon} />
            <span>{t('mail:accountGroupCollapseAll')}</span>
          </ContextMenuItem>
          <ContextMenuItem onClick={triggerDissolveAllGroups}>
            <HugeiconsIcon icon={Unlink04Icon} />
            <span>{t('mail:accountGroupDissolveAll')}</span>
          </ContextMenuItem>
        </>
      )}
    </>
  ) : null

  const sectionMoveMenuItems = (secId: SidebarSectionId) => {
    if (!onUpdateSidebar && !onCustomizeSidebar && !(secId === 'mailboxes' && mailboxesSectionExtraMenu)) return null
    const visibleIndex = visibleSectionIds.indexOf(secId)
    const canUp = visibleIndex > 0
    const canDown = visibleIndex >= 0 && visibleIndex < visibleSectionIds.length - 1
    const moveVisible = (direction: -1 | 1) => {
      if (!onUpdateSidebar) return
      const targetVisible = visibleSectionIds[visibleIndex + direction]
      if (!targetVisible) return
      const fullIndex = sectionOrder.indexOf(secId)
      const targetFullIndex = sectionOrder.indexOf(targetVisible)
      if (fullIndex < 0 || targetFullIndex < 0) return
      const nextOrder = [...sectionOrder]
      nextOrder.splice(fullIndex, 1)
      nextOrder.splice(targetFullIndex, 0, secId)
      onUpdateSidebar(setSidebarSections(sidebar, nextOrder))
    }
    return (
      <>
        {secId === 'mailboxes' && mailboxesSectionExtraMenu && (
          <>
            {mailboxesSectionExtraMenu}
            {(onUpdateSidebar || onCustomizeSidebar) && <ContextMenuSeparator />}
          </>
        )}
        {onUpdateSidebar && (
          <>
            <ContextMenuItem disabled={!canUp} onClick={() => moveVisible(-1)}>
              <HugeiconsIcon icon={ArrowUp01Icon} />
              <span>{t('mail:sidebarSectionMoveUp')}</span>
            </ContextMenuItem>
            <ContextMenuItem disabled={!canDown} onClick={() => moveVisible(1)}>
              <HugeiconsIcon icon={ArrowDown01Icon} />
              <span>{t('mail:sidebarSectionMoveDown')}</span>
            </ContextMenuItem>
          </>
        )}
        {secId === 'tags' && onCreateTag && (
          <>
            {onUpdateSidebar && <ContextMenuSeparator />}
            <ContextMenuItem onClick={() => setCreatingTag(true)}>
              <HugeiconsIcon icon={Add01Icon} />
              <span>{t('mail:tagCreateTitle')}</span>
            </ContextMenuItem>
          </>
        )}
        {secId === 'tags' && onUpdateSidebar && (
          <ContextMenuItem onClick={() => onUpdateSidebar(setHideTagsSection(sidebar, true))}>
            <HugeiconsIcon icon={ViewOffSlashIcon} />
            <span>{t('mail:sidebarHideTagsSection')}</span>
          </ContextMenuItem>
        )}
        {onCustomizeSidebar && (
          <>
            {(onUpdateSidebar || (secId === 'tags' && onCreateTag)) && <ContextMenuSeparator />}
            <ContextMenuItem onClick={onCustomizeSidebar}>
              <HugeiconsIcon icon={Settings01Icon} />
              <span>{t('mail:sidebarMenu.customize')}</span>
            </ContextMenuItem>
          </>
        )}
      </>
    )
  }

  return (
    <div ref={motionRoot} data-sidebar-drag={dragging || undefined} data-slot="mail-sidebar" className="flex h-full min-h-0 flex-col">
      <SidebarHeader className="gap-px px-0 pt-2 pb-1">
        <div className="px-2">
          <SidebarMenu>
            <SidebarMenuItem>
              <SidebarMenuButton onClick={(event) => onCompose(openIntent(event))} aria-busy={composing || undefined} className="font-medium" title={t('mail:composeShortcut', { shortcut: COMPOSE_SHORTCUT })}>
                {composing ? <Spinner className="size-4 shrink-0" /> : <SidebarIcon icon={PencilEdit02Icon} />}
                <span>{t('mail:compose')}</span>
              </SidebarMenuButton>
            </SidebarMenuItem>
          </SidebarMenu>
        </div>
        {headerRows.length > 0 && (
          <div data-sidebar-header-scroll="" className="no-scrollbar max-h-[45vh] overflow-y-auto px-2 py-0.5">
            <SidebarMenu>
              {headerRows.map(([key, row]) => <Fragment key={key}>{row()}</Fragment>)}
            </SidebarMenu>
          </div>
        )}
      </SidebarHeader>
      <SidebarContent ref={scroller} onScroll={updateFade} style={fadeMask(fade)}>
        {(mainRows.length > 0 || moreRows.length > 0) && (
          <SidebarGroup>
            <SidebarGroupContent>
              <SidebarMenu>
                {mainRows.map(([key, row]) => <Fragment key={key}>{row()}</Fragment>)}
                {moreRows.length > 0 && (
                  <Collapsible open={moreOpen} onOpenChange={(next) => setOpen('more', next)} render={<SidebarMenuItem />}>
                    <MoreAutoExpandTrigger open={moreOpen} activeMailDrag={Boolean(activeMailDrag)} />
                    <SidebarPanel>
                      <SidebarMenuSub>
                        {moreRows.map(([key, row]) => <Fragment key={key}>{row()}</Fragment>)}
                      </SidebarMenuSub>
                    </SidebarPanel>
                  </Collapsible>
                )}
              </SidebarMenu>
            </SidebarGroupContent>
          </SidebarGroup>
        )}
        {sectionOrder.map((secId) => {
          if (secId === 'pinned') {
            if (displayedPinned.length === 0) return null
            const open = isSectionOpen('pinned')
            return (
              <CollapsibleSidebarSection
                key="pinned"
                sectionId="pinned"
                slot="sidebar-pinned-group"
                label={t('mail:pinnedFoldersGroup')}
                open={open}
                onOpenChange={(next) => toggleSectionOpen('pinned', next)}
                activeMailDrag={Boolean(activeMailDrag)}
                collapsedUnread={pinnedUnreadTotal}
                contextMenuItems={sectionMoveMenuItems('pinned')}
              >
                {displayedPinned.map((entry, index) => {
                  if (entry.kind === 'tag') {
                    return (
                      <PinnedTagItem
                        key={entry.key}
                        tag={entry.tag}
                        sortId={entry.sortId}
                        index={index}
                        sortable={Boolean(onUpdateSidebar) && displayedPinned.length > 1}
                        reducedMotion={reducedMotion}
                        active={mailbox.kind === 'tag' && mailbox.tagId === entry.tag.id}
                        onSelect={() => onSelect({ kind: 'tag', tagId: entry.tag.id })}
                        onUnpin={onUpdateSidebar ? () => onUpdateSidebar(togglePinnedTag(sidebar, entry.tag.id)) : undefined}
                        onCreateRule={onCreateRuleFromTag ? () => onCreateRuleFromTag(entry.tag) : undefined}
                        onMarkScopeRead={onMarkScopeRead}
                        onEdit={onUpdateTag ? () => setEditingTag(entry.tag) : undefined}
                        onUpdateColor={onUpdateTag ? (color) => { void onUpdateTag({ id: entry.tag.id, color }).catch(() => undefined) } : undefined}
                        onDelete={onDeleteTag ? () => setRemovingTag(entry.tag) : undefined}
                      />
                    )
                  }
                  const folder = entry.folder
                  const account = accountsById.get(folder.accountId)
                  const fullNode = findFolderNode(fullAccountTrees.get(folder.accountId) ?? [], folder.id)
                  return (
                    <PinnedFolderItem
                      key={entry.key}
                      folder={folder}
                      index={index}
                      sortable={(Boolean(client) || Boolean(onUpdateSidebar)) && displayedPinned.length > 1}
                      reducedMotion={reducedMotion}
                      account={account}
                      showAccountSuffix={remoteAccounts.length > 1}
                      fullPath={folderPathLabel(folder, foldersById)}
                      fullNode={fullNode}
                      selectedId={selectedId}
                      onSelect={(target) => onSelect({ kind: 'folder', folder: target })}
                      onFolderAction={client ? runFolderAction : undefined}
                      onFolderPreference={client ? runFolderPreference : undefined}
                      offlineStatuses={offlineStatuses}
                      onFolderOffline={client ? runFolderOffline : undefined}
                      onMarkScopeRead={onMarkScopeRead}
                    />
                  )
                })}
              </CollapsibleSidebarSection>
            )
          }

          if (secId === 'tags') {
            if (!showTagsGroup) return null
            const open = isSectionOpen('tags')
            return (
              <CollapsibleSidebarSection
                key="tags"
                sectionId="tags"
                slot="sidebar-tags-group"
                label={t('mail:tagsGroup')}
                open={open}
                onOpenChange={(next) => toggleSectionOpen('tags', next)}
                activeMailDrag={Boolean(activeMailDrag)}
                collapsedUnread={tagsUnreadTotal}
                contextMenuItems={sectionMoveMenuItems('tags')}
                headerAction={onCreateTag ? (
                  <button
                    type="button"
                    aria-label={t('mail:tagCreateTitle')}
                    title={t('mail:tagCreateTitle')}
                    onClick={() => setCreatingTag(true)}
                    className="flex size-5 items-center justify-center rounded-md text-sidebar-foreground/70 outline-hidden transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring"
                  >
                    <HugeiconsIcon icon={Add01Icon} className="size-3.5" aria-hidden="true" />
                  </button>
                ) : undefined}
              >
                {displayedTags.length === 0 ? (
                  onCreateTag && (
                    <SidebarMenuItem>
                      <SidebarMenuButton
                        onClick={() => setCreatingTag(true)}
                        className="text-sidebar-foreground/65 hover:text-sidebar-foreground"
                      >
                        <SidebarIcon icon={Add01Icon} />
                        <span>{t('mail:tagCreateTitle')}</span>
                      </SidebarMenuButton>
                    </SidebarMenuItem>
                  )
                ) : (
                  displayedTags.map((tag, index) => (
                    <SidebarTagItem
                      key={tag.id}
                      tag={tag}
                      index={index}
                      sortable={Boolean(onReorderTags) && displayedTags.length > 1}
                      reducedMotion={reducedMotion}
                      active={mailbox.kind === 'tag' && mailbox.tagId === tag.id}
                      pinned={pinnedTagIdSet.has(tag.id)}
                      onTogglePin={onUpdateSidebar ? () => onUpdateSidebar(togglePinnedTag(sidebar, tag.id)) : undefined}
                      onCreateRule={onCreateRuleFromTag ? () => onCreateRuleFromTag(tag) : undefined}
                      onSelect={() => onSelect({ kind: 'tag', tagId: tag.id })}
                      onMarkScopeRead={onMarkScopeRead}
                      onEdit={onUpdateTag ? () => setEditingTag(tag) : undefined}
                      onUpdateColor={onUpdateTag ? (color) => { void onUpdateTag({ id: tag.id, color }).catch(() => undefined) } : undefined}
                      onDelete={onDeleteTag ? () => setRemovingTag(tag) : undefined}
                    />
                  ))
                )}
              </CollapsibleSidebarSection>
            )
          }

          if (secId === 'mailboxes') {
            if (!loading && remoteAccounts.length === 0 && visibleGroups.length === 0) return null
            const open = isSectionOpen('mailboxes')
            const allVisibleGrouped = accountTree.visibleNodes.length > 0
              && accountTree.visibleNodes.every((node) => node.kind === 'group')
            const showUngroupDropzone = Boolean(
              onUpdateAccountGroups
              && draggingAccountGroupId !== undefined
              && draggingAccountGroupId !== null
              && allVisibleGrouped,
            )
            const renderAccountRow = (account: Account, accountIndex: number, groupId: string | null) => {
              const own = folders.filter((folder) => folder.accountId === account.id)
              const partitioned = partitionedTrees.get(account.id) ?? { visible: [], hidden: [], hiddenCount: 0 }
              const rootGroupKey = `${account.id}:root`
              const baseRootEntries = baseRootEntriesByAccount.get(account.id) ?? []
              const rootEntries = orderRootEntries(rootGroupKey, baseRootEntries)
              const rootSortable = Boolean(client) && rootEntries.length > 1
              const showingHidden = showHiddenByAccount.has(account.id)
              const hasCustomArchivedOrder = archivedPlacement[account.id] !== undefined
              const hasCustomOrder = (Boolean(client) && own.some((folder) => folder.sortOrder != null)) || hasCustomArchivedOrder
              const unread = partitioned.visible.reduce((total, node) => total + node.unreadWithChildren, 0)
              const countsKnown = partitioned.visible.every((node) => node.countsKnown)
              const fullTree = fullAccountTrees.get(account.id) ?? []
              const fullUnread = fullTree.reduce((total, node) => total + node.unreadWithChildren, 0)
              const fullCountsKnown = fullTree.every((node) => node.countsKnown)
              const accountArchivedUnread = own
                .filter((folder) => folder.selectable && folder.role === 'inbox')
                .reduce((total, folder) => total + folder.archivedUnreadCount, 0)
              const accountTotalUnread = fullUnread + accountArchivedUnread
              const accountMarkAllRead: MarkAllReadMenuAction | undefined = onMarkScopeRead ? {
                enabled: own.length > 0 && (!fullCountsKnown || accountTotalUnread > 0),
                onTrigger: () => onMarkScopeRead({
                  scope: { kind: 'account', accountId: account.id },
                  label: account.displayName,
                  unreadCount: accountTotalUnread,
                  countsKnown: fullCountsKnown,
                  alwaysConfirm: true,
                }),
              } : undefined
              const sync = syncStates[account.id]
              const accountOpen = isAccountOpen(account.id)
              const accountInbox = own.find((folder) => folder.selectable && folder.role === 'inbox') ?? null
              const accountSortable = (
                Boolean(onUpdateAccountGroups && accountGroups.length > 0)
                || Boolean(onReorderAccounts && displayedRemoteAccounts.length > 1)
              )
              const accountGroupMenu: AccountGroupContextMenuConfig | undefined = showAccountGroupControls
                ? {
                    groups: accountGroups,
                    currentGroupId: accountTree.groupByAccountId.get(account.id)?.id ?? null,
                    canAutoGroup,
                    canCreateGroup,
                    onMoveToGroup: (targetAccount, targetGroupId) => {
                      const nextState = moveAccountToGroup({
                        allRemoteAccounts,
                        accountGroups,
                        accountTreeOrder,
                        accountId: targetAccount.id,
                        targetGroupId,
                      })
                      if (targetGroupId) setOpen(accountGroupStorageKey(targetGroupId), true)
                      void commitAccountGroupState(nextState)
                    },
                    onCreateGroupWithAccount: (targetAccount) => {
                      triggerOpenGroupDialog({ mode: 'create', initialAccountIds: [targetAccount.id] })
                    },
                    onGroupByProvider: triggerGroupByProvider,
                  }
                : undefined
              return (
                <RemoteAccountItem
                  key={account.id}
                  account={account}
                  index={accountIndex}
                  sortable={accountSortable}
                  sortGroup={groupId ? `sidebar-account-group:${groupId}` : (effectiveAccountGroups.length > 0 ? 'sidebar-top-tree' : 'sidebar-accounts')}
                  groupId={groupId}
                  reducedMotion={reducedMotion}
                  hasFolders={own.length > 0}
                  open={accountOpen}
                  onOpenChange={(next) => setOpen(`account:${account.id}`, next)}
                  accountInbox={accountInbox}
                  selectedId={selectedId}
                  onSelectInbox={(folder) => onSelect({ kind: 'folder', folder })}
                  activeMailDrag={Boolean(activeMailDrag)}
                  unread={unread}
                  countsKnown={countsKnown}
                  sync={sync}
                  defaultNetworkRoute={defaultNetworkRoute}
                  onRefresh={onRefresh}
                  onCompose={onCompose}
                  onOpenAccounts={onOpenAccounts}
                  onMoveHistory={client ? () => setHistoryId(account.id) : undefined}
                  onChangeAccountColor={onChangeAccountColor}
                  accountGroupMenu={accountGroupMenu}
                  notificationsEnabled={notificationsEnabled}
                  mutedAccountIds={mutedAccountIds}
                  onToggleAccountMute={onToggleAccountMute}
                  onCreateFolder={client && canManageRemoteFolders(account) ? (acc) => setCreatingRemoteFolder({ account: acc, parent: null }) : undefined}
                  hiddenFolderCount={partitioned.hiddenCount}
                  showingHiddenFolders={showingHidden}
                  onToggleHiddenFolders={() => toggleHiddenFolders(account.id)}
                  hasCustomFolderOrder={hasCustomOrder}
                  onResetFolderOrder={client || hasCustomArchivedOrder ? resetAccountFolderOrder : undefined}
                  markAllRead={accountMarkAllRead}
                  sidebarFolderStyle={sidebarFolderStyle}
                >
                  {rootEntries.map((entry, entryIndex) => {
                    if (entry.kind === 'archived') {
                      return (
                        <AccountArchivedItem
                          key={entry.key}
                          index={entryIndex}
                          siblingGroupKey={rootGroupKey}
                          sortable={rootSortable}
                          reducedMotion={reducedMotion}
                          folderStyle={sidebarFolderStyle}
                          account={account}
                          unreadCount={entry.inbox.archivedUnreadCount}
                          active={mailbox.kind === 'archived' && mailbox.accountId === account.id}
                          onSelect={() => onSelect({ kind: 'archived', accountId: account.id })}
                          onMarkScopeRead={onMarkScopeRead}
                        />
                      )
                    }
                    const { node } = entry
                    return (
                      <Fragment key={entry.key}>
                        <FolderItem
                          folderStyle={sidebarFolderStyle}
                          node={node}
                          index={entryIndex}
                          siblingGroupKey={rootGroupKey}
                          siblingParentId={null}
                          siblingSortable={rootSortable}
                          orderSiblings={orderSiblings}
                          reducedMotion={reducedMotion}
                          foldersById={foldersById}
                          account={account}
                          selectedId={selectedId}
                          collapsed={collapsed}
                          dragExpandedFolders={dragExpandedFolders}
                          onToggle={toggle}
                          onSelect={(folder) => onSelect({ kind: 'folder', folder })}
                          onFolderAction={client ? runFolderAction : undefined}
                          onFolderPreference={client ? runFolderPreference : undefined}
                          onAssignFolderRole={client ? assignFolderRole : undefined}
                          offlineStatuses={offlineStatuses}
                          onFolderOffline={client ? runFolderOffline : undefined}
                          onMarkScopeRead={onMarkScopeRead}
                        />
                        {node.folder.role === 'inbox' && node.folder.selectable && (
                          <>
                            {(() => {
                              const acctRem = remindersByAccount.get(account.id)
                              const acctDue = acctRem?.dueCount ?? 0
                              const acctTotal = Math.max(node.folder.snoozedCount ?? 0, acctDue + (acctRem?.upcomingCount ?? 0))
                              if (acctTotal === 0 && !(mailbox.kind === 'snoozed' && mailbox.accountId === account.id)) return null
                              return (
                                <SidebarMenuItem>
                                  <SidebarMenuButton
                                    data-nav-target=""
                                    isActive={mailbox.kind === 'snoozed' && mailbox.accountId === account.id}
                                    onClick={() => onSelect({ kind: 'snoozed', accountId: account.id })}
                                    style={{ ...compactRowStyle(sidebarFolderStyle, 0), paddingRight: rowEndPadding(acctTotal > 0 ? acctTotal : null) }}
                                  >
                                    <SidebarIcon icon={Clock01Icon} />
                                    <span>{t('mail:snoozedView')}</span>
                                  </SidebarMenuButton>
                                  {acctTotal > 0 && (
                                    <SidebarMenuBadge
                                      aria-label={t('mail:snoozedCount', { count: acctTotal })}
                                      className={acctDue > 0 ? 'font-medium text-amber-600 dark:text-amber-400' : undefined}
                                    >
                                      {acctTotal}
                                    </SidebarMenuBadge>
                                  )}
                                </SidebarMenuItem>
                              )
                            })()}
                            {(() => {
                              const acctSetAside = node.folder.setAsideCount ?? 0
                              if (acctSetAside === 0 && !(mailbox.kind === 'setAside' && mailbox.accountId === account.id)) return null
                              return (
                                <SidebarMenuItem>
                                  <SidebarMenuButton
                                    data-nav-target=""
                                    isActive={mailbox.kind === 'setAside' && mailbox.accountId === account.id}
                                    onClick={() => onSelect({ kind: 'setAside', accountId: account.id })}
                                    style={{ ...compactRowStyle(sidebarFolderStyle, 0), paddingRight: rowEndPadding(acctSetAside > 0 ? acctSetAside : null) }}
                                  >
                                    <SidebarIcon icon={Bookmark02Icon} />
                                    <span>{t('mail:setAsideView')}</span>
                                  </SidebarMenuButton>
                                  {acctSetAside > 0 && (
                                    <SidebarMenuBadge aria-label={t('mail:setAsideCount', { count: acctSetAside })}>
                                      {acctSetAside}
                                    </SidebarMenuBadge>
                                  )}
                                </SidebarMenuItem>
                              )
                            })()}
                          </>
                        )}
                      </Fragment>
                    )
                  })}
                  {partitioned.hiddenCount > 0 && (
                    <HiddenFoldersDisclosure
                      folderStyle={sidebarFolderStyle}
                      account={account}
                      hiddenNodes={partitioned.hidden}
                      open={showingHidden}
                      onToggleOpen={() => toggleHiddenFolders(account.id)}
                      foldersById={foldersById}
                      selectedId={selectedId}
                      collapsed={collapsed}
                      dragExpandedFolders={dragExpandedFolders}
                      onToggle={toggle}
                      onSelect={(folder) => onSelect({ kind: 'folder', folder })}
                      onFolderAction={client ? runFolderAction : undefined}
                      onFolderPreference={client ? runFolderPreference : undefined}
                      onAssignFolderRole={client ? assignFolderRole : undefined}
                      offlineStatuses={offlineStatuses}
                      onFolderOffline={client ? runFolderOffline : undefined}
                      onMarkScopeRead={onMarkScopeRead}
                    />
                  )}
                </RemoteAccountItem>
              )
            }
            const mailboxesHeaderAction = showAccountGroupControls ? (
              <DropdownMenu>
                <DropdownMenuTrigger
                  render={(
                    <button
                      type="button"
                      data-slot="mailboxes-section-more"
                      aria-label={t('mail:mailboxesSectionActions')}
                      title={t('mail:mailboxesSectionActions')}
                      className="flex size-5 items-center justify-center rounded-md text-sidebar-foreground/70 outline-hidden transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring data-popup-open:bg-sidebar-accent data-popup-open:text-sidebar-accent-foreground"
                    />
                  )}
                >
                  <HugeiconsIcon icon={MoreHorizontalIcon} className="size-3.5" aria-hidden="true" />
                </DropdownMenuTrigger>
                <DropdownMenuContent side="bottom" align="end" className="min-w-44">
                  <DropdownMenuItem disabled={!canCreateGroup} onClick={() => triggerOpenGroupDialog({ mode: 'create' })}>
                    <HugeiconsIcon icon={Add01Icon} />
                    <span>{t('mail:accountGroupNew')}</span>
                  </DropdownMenuItem>
                  <DropdownMenuItem disabled={!canAutoGroup} onClick={triggerGroupByProvider}>
                    <HugeiconsIcon icon={Layers01Icon} />
                    <span>{t('mail:accountGroupByProvider')}</span>
                  </DropdownMenuItem>
                  {visibleGroups.length > 0 && (
                    <>
                      <DropdownMenuSeparator />
                      <DropdownMenuItem onClick={() => setManyGroupsExpanded(visibleGroups.map((group) => group.id), true)}>
                        <HugeiconsIcon icon={UnfoldMoreIcon} />
                        <span>{t('mail:accountGroupExpandAll')}</span>
                      </DropdownMenuItem>
                      <DropdownMenuItem onClick={() => setManyGroupsExpanded(visibleGroups.map((group) => group.id), false)}>
                        <HugeiconsIcon icon={UnfoldLessIcon} />
                        <span>{t('mail:accountGroupCollapseAll')}</span>
                      </DropdownMenuItem>
                      <DropdownMenuItem onClick={triggerDissolveAllGroups}>
                        <HugeiconsIcon icon={Unlink04Icon} />
                        <span>{t('mail:accountGroupDissolveAll')}</span>
                      </DropdownMenuItem>
                    </>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>
            ) : undefined
            const topTreeNodes = effectiveAccountGroups.length === 0
              ? displayedRemoteAccounts.map((account, index): { kind: 'account'; key: string; account: Account; index: number } => ({
                  kind: 'account',
                  key: accountTreeToken(account.id),
                  account,
                  index,
                }))
              : accountTree.visibleNodes.map((node, index) => ({ ...node, index }))
            return (
              <CollapsibleSidebarSection
                key="mailboxes"
                sectionId="mailboxes"
                slot="sidebar-mailboxes-group"
                label={t('mail:mailboxes')}
                open={open}
                onOpenChange={(next) => toggleSectionOpen('mailboxes', next)}
                activeMailDrag={Boolean(activeMailDrag)}
                collapsedUnread={mailboxesUnreadTotal}
                headerAction={mailboxesHeaderAction}
                contextMenuItems={sectionMoveMenuItems('mailboxes')}
                menuProps={{ 'data-profile-swap': swapPhase ?? undefined }}
              >
                {loading &&
                  Array.from({ length: 4 }, (_, index) => (
                    <SidebarMenuItem key={index}>
                      <SidebarMenuSkeleton showIcon />
                    </SidebarMenuItem>
                  ))}
                {!(loading && remoteAccounts.length === 0) && topTreeNodes.map((node) => {
                  if (node.kind === 'account') {
                    return renderAccountRow(node.account, node.index, null)
                  }
                  const { group, visibleMembers } = node
                  const groupOpen = isGroupOpen(group.id)
                  const groupUnread = visibleMembers.reduce((sum, member) => {
                    const part = partitionedTrees.get(member.id)
                    if (!part) return sum
                    return sum + part.visible.reduce((acc, item) => acc + item.unreadWithChildren, 0)
                  }, 0)
                  const groupFullUnread = visibleMembers.reduce((sum, member) => {
                    const fullTree = fullAccountTrees.get(member.id) ?? []
                    const own = folders.filter((folder) => folder.accountId === member.id)
                    const archivedUnread = own
                      .filter((folder) => folder.selectable && folder.role === 'inbox')
                      .reduce((total, folder) => total + folder.archivedUnreadCount, 0)
                    return sum + fullTree.reduce((acc, item) => acc + item.unreadWithChildren, 0) + archivedUnread
                  }, 0)
                  const groupCountsKnown = visibleMembers.every((member) => (
                    (fullAccountTrees.get(member.id) ?? []).every((item) => item.countsKnown)
                  ))
                  const groupProblems: Array<{ account: Account; problem: AccountProblem; reason: string }> = []
                  for (const member of visibleMembers) {
                    const sync = syncStates[member.id]
                    const problem = accountProblem(member, sync)
                    if (!problem) continue
                    const reason = needsTrust(member)
                      ? t('accounts:credentialsNeedConfirmationShort')
                      : signInNeeded(member)
                        ? t('accounts:oauthNeedsReauthorization')
                        : sync?.failure
                          ? errorText(sync.failure)
                          : problem === 'stopped'
                            ? t('mail:accountGroupProblemStopped')
                            : t('mail:accountGroupProblemRetrying')
                    groupProblems.push({ account: member, problem, reason })
                  }
                  const highestProblem: AccountProblem | null = groupProblems.some((item) => item.problem === 'stopped')
                    ? 'stopped'
                    : groupProblems.some((item) => item.problem === 'retrying')
                      ? 'retrying'
                      : null
                  const selectedAccountId = mailboxAccountId(mailbox)
                  const hasSelectedInGroup = Boolean(
                    selectedAccountId && visibleMembers.some((member) => member.id === selectedAccountId),
                  )
                  const syncingAny = visibleMembers.some((member) => syncStates[member.id]?.phase === 'syncing')
                  const menuCallbacks: AccountGroupMenuCallbacks = {
                    group,
                    memberCount: visibleMembers.length,
                    syncing: syncingAny,
                    canMarkAllRead: Boolean(onMarkScopeRead) && visibleMembers.length > 0 && (!groupCountsKnown || groupFullUnread > 0),
                    canAutoGroup,
                    canCreateGroup,
                    onSyncGroup: () => {
                      for (const member of visibleMembers) {
                        void onRefresh(member.id).catch(() => undefined)
                      }
                    },
                    onMarkAllRead: () => {
                      if (!onMarkScopeRead) return
                      onMarkScopeRead({
                        scope: { kind: 'accounts', accountIds: visibleMembers.map((member) => member.id) },
                        label: group.name,
                        unreadCount: groupFullUnread,
                        countsKnown: groupCountsKnown,
                        alwaysConfirm: true,
                      })
                    },
                    onEditGroup: () => {
                      triggerOpenGroupDialog({ mode: 'edit', editingGroupId: group.id })
                    },
                    onChangeColor: (nextColor) => {
                      const nextState = setAccountGroupColor({
                        allRemoteAccounts,
                        accountGroups,
                        accountTreeOrder,
                        groupId: group.id,
                        color: nextColor,
                      })
                      void commitAccountGroupState(nextState)
                    },
                    onCreateGroup: () => {
                      triggerOpenGroupDialog({ mode: 'create' })
                    },
                    onGroupByProvider: triggerGroupByProvider,
                    onDissolveGroup: () => triggerDissolveGroup(group.id),
                  }
                  return (
                    <AccountGroupRow
                      key={node.key}
                      group={group}
                      index={node.index}
                      sortable={Boolean(onUpdateAccountGroups) && accountTree.visibleNodes.length > 1}
                      reducedMotion={reducedMotion}
                      open={groupOpen}
                      onOpenChange={(next) => setOpen(accountGroupStorageKey(group.id), next)}
                      activeMailDrag={Boolean(activeMailDrag)}
                      isAccountDragging={isAccountDragging}
                      joinHighlighted={joinTargetGroupId === group.id}
                      hasSelectedChild={hasSelectedInGroup}
                      unread={groupUnread}
                      problem={highestProblem}
                      problemItems={groupProblems}
                      menuCallbacks={menuCallbacks}
                      isEmpty={visibleMembers.length === 0}
                    >
                      {visibleMembers.map((member, memberIndex) => renderAccountRow(member, memberIndex, group.id))}
                    </AccountGroupRow>
                  )
                })}
                {showUngroupDropzone && <AccountUngroupDropzone />}
              </CollapsibleSidebarSection>
            )
          }

          if (secId === 'localFolders') {
            if (visibleLocalAccounts.length === 0) return null
            const localSectionMenu = sectionMoveMenuItems('localFolders')
            return (
              <SidebarGroup key="localFolders" data-slot="sidebar-local-folders-group">
                <SidebarGroupContent>
                  <SidebarMenu>
                    {visibleLocalAccounts.map((account) => {
                      const own = folders.filter((folder) => folder.accountId === account.id)
                      const partitioned = partitionedTrees.get(account.id) ?? { visible: [], hidden: [], hiddenCount: 0 }
                      const rootGroupKey = `${account.id}:root`
                      const tree = orderSiblings(rootGroupKey, partitioned.visible)
                      const showingHidden = showHiddenByAccount.has(account.id)
                      const hasCustomOrder = own.some((folder) => folder.sortOrder != null)
                      const open = isAccountOpen(account.id)
                      const localUnreadTotal = partitioned.visible.reduce((acc, node) => acc + node.unreadWithChildren, 0)
                      const hasLocalMenu = Boolean(localSectionMenu || (client && (hasCustomOrder || partitioned.hiddenCount > 0)))
                      const localHeaderTrigger = (
                        <CollapsibleTrigger render={<SidebarMenuButton className="ml-1.5 w-[calc(100%-0.375rem)] gap-1.5 pl-1.5 font-medium" title={t('mail:localFoldersHint')} />}>
                          <HugeiconsIcon icon={ArrowRight01Icon} className={cn('-mr-0.5 size-3.5! text-muted-foreground/70 transition-transform motion-reduce:transition-none', open && 'rotate-90')} />
                          <SidebarIcon icon={Folder01Icon} />
                          <span>{t('mail:localFolders')}</span>
                        </CollapsibleTrigger>
                      )
                      return (
                        <Collapsible
                          key={account.id}
                          open={open}
                          onOpenChange={(next) => setOpen(`account:${account.id}`, next)}
                          render={<SidebarMenuItem />}
                        >
                          <AccountAutoExpandHeader accountId={account.id} open={open} activeMailDrag={Boolean(activeMailDrag)} className="relative">
                            {hasLocalMenu ? (
                              <ContextMenu>
                                <ContextMenuTrigger
                                  render={localHeaderTrigger}
                                  onContextMenu={(event) => { anchorContextMenuAt(event, event.currentTarget) }}
                                />
                                <ContextMenuContent className="min-w-44">
                                  {client && partitioned.hiddenCount > 0 && (
                                    <ContextMenuItem onClick={() => toggleHiddenFolders(account.id)}>
                                      <HugeiconsIcon icon={showingHidden ? ViewOffSlashIcon : ViewIcon} />
                                      {showingHidden
                                        ? t('mail:folderMenu.hideHiddenFolders', { count: partitioned.hiddenCount })
                                        : t('mail:folderMenu.showHiddenFolders', { count: partitioned.hiddenCount })}
                                    </ContextMenuItem>
                                  )}
                                  {client && hasCustomOrder && (
                                    <ContextMenuItem onClick={() => resetAccountFolderOrder(account)}>
                                      <HugeiconsIcon icon={RefreshIcon} />
                                      {t('mail:accountMenu.resetFolderOrder')}
                                    </ContextMenuItem>
                                  )}
                                  {client && (hasCustomOrder || partitioned.hiddenCount > 0) && localSectionMenu && (
                                    <ContextMenuSeparator />
                                  )}
                                  {localSectionMenu}
                                </ContextMenuContent>
                              </ContextMenu>
                            ) : localHeaderTrigger}
                            {!open && localUnreadTotal > 0 && (
                              <SidebarMenuBadge
                                data-slot="section-collapsed-unread"
                                role="img"
                                aria-label={t('mail:railUnread', { label: t('mail:localFolders'), count: localUnreadTotal })}
                                className={cn(client && 'right-7')}
                              >
                                {localUnreadTotal}
                              </SidebarMenuBadge>
                            )}
                            {client && (
                              <SidebarMenuAction
                                showOnHover
                                aria-label={t('mail:localFolderCreateTitle')}
                                onClick={(event) => {
                                  event.stopPropagation()
                                  setCreatingLocalParent(null)
                                  setCreatingLocalFolder(true)
                                }}
                              >
                                <HugeiconsIcon icon={Add01Icon} />
                              </SidebarMenuAction>
                            )}
                          </AccountAutoExpandHeader>
                          <SidebarPanel>
                            <SidebarMenuSub className={folderListClasses(sidebarFolderStyle)}>
                              {tree.map((node, index) => (
                                <FolderItem
                                  folderStyle={sidebarFolderStyle}
                                  key={node.folder.id}
                                  node={node}
                                  index={index}
                                  siblingGroupKey={rootGroupKey}
                                  siblingParentId={null}
                                  siblingSortable={Boolean(client) && tree.length > 1}
                                  orderSiblings={orderSiblings}
                                  reducedMotion={reducedMotion}
                                  foldersById={foldersById}
                                  account={account}
                                  selectedId={selectedId}
                                  collapsed={collapsed}
                                  dragExpandedFolders={dragExpandedFolders}
                                  onToggle={toggle}
                                  onSelect={(folder) => onSelect({ kind: 'folder', folder })}
                                  onFolderAction={client ? runFolderAction : undefined}
                                  onFolderPreference={client ? runFolderPreference : undefined}
                                  offlineStatuses={offlineStatuses}
                                  onFolderOffline={client ? runFolderOffline : undefined}
                                  onMarkScopeRead={onMarkScopeRead}
                                />
                              ))}
                              {partitioned.hiddenCount > 0 && (
                                <HiddenFoldersDisclosure
                                  folderStyle={sidebarFolderStyle}
                                  account={account}
                                  hiddenNodes={partitioned.hidden}
                                  open={showingHidden}
                                  onToggleOpen={() => toggleHiddenFolders(account.id)}
                                  foldersById={foldersById}
                                  selectedId={selectedId}
                                  collapsed={collapsed}
                                  dragExpandedFolders={dragExpandedFolders}
                                  onToggle={toggle}
                                  onSelect={(folder) => onSelect({ kind: 'folder', folder })}
                                  onFolderAction={client ? runFolderAction : undefined}
                                  onFolderPreference={client ? runFolderPreference : undefined}
                                  offlineStatuses={offlineStatuses}
                                  onFolderOffline={client ? runFolderOffline : undefined}
                                  onMarkScopeRead={onMarkScopeRead}
                                />
                              )}
                            </SidebarMenuSub>
                          </SidebarPanel>
                        </Collapsible>
                      )
                    })}
                  </SidebarMenu>
                </SidebarGroupContent>
              </SidebarGroup>
            )
          }

          return null
        })}
      </SidebarContent>
      <SidebarFooter>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton onClick={() => onOpenAccounts()}>
              <SidebarIcon icon={AtSignIcon} />
              <span>{t('mail:accounts')}</span>
            </SidebarMenuButton>
            {hasSyncFailure && <SidebarMenuBadge aria-label={t('mail:someAccountsSyncFailed')} className="text-destructive">!</SidebarMenuBadge>}
          </SidebarMenuItem>
          <SidebarMenuItem>
            <SidebarMenuButton onClick={onOpenSettings}>
              <SidebarIcon icon={Settings01Icon} />
              <span>{t('mail:settings')}</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
          <WebSidebarAccountMenu
            variant="sidebar"
            onOpenWebAccount={onOpenWebAccount}
            onOpenMailAccounts={() => onOpenAccounts()}
            onOpenSettings={onOpenSettings}
          />
        </SidebarMenu>
      </SidebarFooter>
      {client && creatingLocalFolder && (
        <LocalFolderDialog
          open
          title={t('mail:localFolderCreateTitle')}
          description={creatingLocalParent
            ? t('mail:folderCreateUnder', { parent: folderLabel(creatingLocalParent) })
            : t('mail:localFoldersHint')}
          submitLabel={t('mail:localFolderCreate')}
          onClose={() => {
            setCreatingLocalFolder(false)
            setCreatingLocalParent(null)
          }}
          onSubmit={async (name) => {
            if (creatingLocalParent) {
              await client.createLocalFolder(name, creatingLocalParent.id)
            } else {
              await client.createLocalFolder(name)
            }
            onFoldersChanged?.()
          }}
        />
      )}
      {client && creatingRemoteFolder && (
        <FolderNameDialog
          open
          title={t('mail:folderCreateTitle')}
          description={creatingRemoteFolder.parent
            ? t('mail:folderCreateUnder', { parent: folderLabel(creatingRemoteFolder.parent) })
            : t('mail:folderCreateInAccount', { account: creatingRemoteFolder.account.displayName })}
          submitLabel={t('mail:folderCreateSubmit')}
          onClose={() => setCreatingRemoteFolder(null)}
          onSubmit={async (name) => {
            const created = await client.createFolder(
              creatingRemoteFolder.account.id,
              name,
              creatingRemoteFolder.parent?.id ?? null,
            )
            toast.success(t('mail:folderCreated', { name: created.name }))
            onFoldersChanged?.()
          }}
        />
      )}
      {client && renamingFolder && (
        <FolderNameDialog
          open
          title={t('mail:localFolderRenameTitle')}
          initialName={folderLabel(renamingFolder)}
          submitLabel={t('mail:localFolderRename')}
          maxLength={renamingFolder.origin === 'local' ? 255 : 120}
          onClose={() => setRenamingFolder(null)}
          onSubmit={async (name) => {
            const renamed = renamingFolder.origin === 'local'
              ? await client.renameLocalFolder(renamingFolder.id, name)
              : await client.renameFolder(renamingFolder.id, name)
            toast.success(t('mail:folderRenamed', { name: renamed.name }))
            onFoldersChanged?.()
          }}
        />
      )}
      {client && aliasingFolder && (
        <PinnedAliasDialog
          open
          folder={aliasingFolder}
          onClose={() => setAliasingFolder(null)}
          onSubmit={async (alias) => {
            await client.setFolderPreferences({ folderId: aliasingFolder.id, pinnedAlias: alias })
            toast.success(alias
              ? t('mail:pinnedAliasSaved', { name: alias })
              : t('mail:pinnedAliasCleared', { name: folderLabel(aliasingFolder) }))
            onFoldersChanged?.()
          }}
        />
      )}
      {client && deletingFolder && (() => {
        const account = accountsById.get(deletingFolder.accountId)
        const hasSubfolders = folders.some((row) => row.parentId === deletingFolder.id)
        const hasTrash = folders.some((row) => row.accountId === deletingFolder.accountId
          && row.origin === deletingFolder.origin
          && row.role === 'trash'
          && row.selectable)
        const gmail = deletingFolder.origin === 'remote' && isGmailAccount(account)
        return (
          <DeleteFolderDialog
            open
            folder={deletingFolder}
            hasSubfolders={hasSubfolders}
            hasTrash={hasTrash}
            isGmail={gmail}
            onClose={() => setDeletingFolder(null)}
            onConfirm={async (strategy) => {
              const subtree = folderWithDescendants(folders, deletingFolder.id)
              const deletedIds = await removeAsUser(client, (email) => subtree.includes(email.folderId), async () => {
                if (deletingFolder.origin === 'local' && strategy === 'moveToTrash') {
                  await client.deleteLocalFolder(deletingFolder.id)
                  return subtree
                }
                return (await client.deleteFolder(deletingFolder.id, strategy)).deletedFolderIds
              })
              if (mailbox.kind === 'folder' && deletedIds.includes(mailbox.folder.id)) {
                const fallbackInbox = folders.find((row) => row.accountId === deletingFolder.accountId
                  && row.role === 'inbox' && row.selectable && !deletedIds.includes(row.id))
                onSelect(fallbackInbox ? { kind: 'folder', folder: fallbackInbox } : { kind: 'unified', role: 'inbox' })
              }
              toast.success(t('mail:folderDeleted', { name: folderLabel(deletingFolder) }))
              onFoldersChanged?.()
            }}
          />
        )
      })()}
      {client && emptyingFolder && (
        <EmptyFolderDialog
          open
          folder={emptyingFolder}
          onClose={() => setEmptyingFolder(null)}
          onConfirm={async () => {
            await removeAsUser(client, (email) => email.folderId === emptyingFolder.id, () => client.emptyFolder(emptyingFolder.id))
            toast.success(t('mail:folderEmptied', { name: folderLabel(emptyingFolder) }))
            onFoldersChanged?.()
          }}
        />
      )}
      {onCreateTag && creatingTag && (
        <TagDialog
          open
          title={t('mail:tagCreateTitle')}
          initialColor={nextTagColor(tags)}
          submitLabel={t('mail:tagCreateSubmit')}
          onClose={() => setCreatingTag(false)}
          onSubmit={async ({ name, color }) => {
            await onCreateTag({ name, color })
          }}
        />
      )}
      {onUpdateTag && editingTag && (
        <TagDialog
          open
          title={t('mail:tagRenameTitle')}
          initialName={editingTag.name}
          initialColor={editingTag.color}
          submitLabel={t('mail:save')}
          onClose={() => setEditingTag(null)}
          onSubmit={async ({ name, color }) => {
            await onUpdateTag({ id: editingTag.id, name, color })
          }}
        />
      )}
      <AlertDialog open={removingTag !== null} onOpenChange={(open) => !open && !busyTag && setRemovingTag(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('mail:tagDeleteTitle', { name: removingTag?.name ?? '' })}</AlertDialogTitle>
            <AlertDialogDescription>{t('mail:tagDeleteHint')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busyTag}>{t('mail:cancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={busyTag}
              onClick={() => {
                if (!removingTag || !onDeleteTag) return
                setBusyTag(true)
                void onDeleteTag(removingTag.id)
                  .catch(() => undefined)
                  .finally(() => {
                    setBusyTag(false)
                    setRemovingTag(null)
                  })
              }}
            >
              {t('mail:tagDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {!onOpenAccountGroupDialog && localGroupDialog && (() => {
        const editingGroup = localGroupDialog.mode === 'edit' && localGroupDialog.editingGroupId
          ? accountGroups.find((group) => group.id === localGroupDialog.editingGroupId) ?? null
          : null
        const initialAccountIds = localGroupDialog.mode === 'edit' && editingGroup
          ? (visibleRemoteAccountIds
              ? editingGroup.accountIds.filter((id) => visibleRemoteAccountIds.has(id))
              : editingGroup.accountIds)
          : (localGroupDialog.initialAccountIds ?? [])
        return (
          <AccountGroupDialog
            key={localGroupDialog.mode === 'edit' ? `edit:${localGroupDialog.editingGroupId}` : `create:${initialAccountIds.join(',')}`}
            open
            mode={localGroupDialog.mode}
            accounts={remoteAccounts}
            allGroups={accountGroups}
            editingGroupId={localGroupDialog.editingGroupId ?? null}
            initialName={editingGroup?.name ?? ''}
            initialColor={editingGroup?.color ?? null}
            initialAccountIds={initialAccountIds}
            onClose={() => setLocalGroupDialog(null)}
            onSubmit={async ({ name, color, accountIds }) => {
              const { group, nextState } = upsertAccountGroup({
                allRemoteAccounts,
                visibleAccountIds: visibleRemoteAccountIds,
                accountGroups,
                accountTreeOrder,
                editingGroupId: localGroupDialog.mode === 'edit' ? localGroupDialog.editingGroupId : null,
                name,
                color,
                selectedAccountIds: accountIds,
              })
              if (localGroupDialog.mode === 'create') {
                setOpen(accountGroupStorageKey(group.id), true)
              }
              await onUpdateAccountGroups?.(nextState)
            }}
          />
        )
      })()}
      {client && historyAccount && <MoveRecoveryDialog key={historyAccount.mailboxSourceId} client={client} account={historyAccount}
        folders={folders} onClose={() => setHistoryId(null)} />}
      {client && transferRequest && (
        <FolderTransferDialog
          key={`${transferRequest.kind}:${transferRequest.folder.id}`}
          client={client}
          request={transferRequest}
          onClose={() => setTransferRequest(null)}
          onFoldersChanged={onFoldersChanged}
          onOpenFolder={(folder) => onSelect({ kind: 'folder', folder })}
        />
      )}
      {client && offlineDialog && (
        <FolderOfflineDownloadDialog
          mode={offlineDialog.mode}
          folder={offlineDialog.folder}
          estimate={offlineDialog.estimate}
          onLoadOlder={async () => {
            const folderId = offlineDialog.folder.id
            await client.loadOlderFolder(folderId)
            toast.success(t('mail:folderOfflineLoadOlderStarted'))
            onFoldersChanged?.()
            try {
              const estimate = await client.estimateFolderOffline(folderId)
              setOfflineDialog((current) =>
                current && current.folder.id === folderId ? { ...current, estimate } : current,
              )
            } catch {
              // The dialog keeps the previous estimate; the underlying sync
              // state still refreshes through folders.
            }
          }}
          onClose={() => setOfflineDialog(null)}
          onConfirm={async () => {
            const name = folderLabel(offlineDialog.folder)
            if (offlineDialog.mode === 'keepOffline') {
              await client.setFolderPreferences({ folderId: offlineDialog.folder.id, keepOffline: true })
              toast.success(t('mail:folderOfflineEnabledToast', { name }))
            } else {
              await client.downloadFolderOffline(offlineDialog.folder.id)
              toast.success(t('mail:folderOfflineStartedToast', { name }))
            }
            onFoldersChanged?.()
          }}
        />
      )}
      {client && clearingOfflineFolder && (() => {
        const clearingAccount = accounts.find((account) => account.id === clearingOfflineFolder.accountId)
        const effectiveOfflineActive = clearingAccount?.offlineWindow != null
          ? clearingAccount.offlineWindow !== 'off'
          : globalOfflineActive
        return (
          <ClearFolderOfflineDialog
            folder={clearingOfflineFolder}
            globalOfflineActive={effectiveOfflineActive}
            onClose={() => setClearingOfflineFolder(null)}
            onConfirm={async () => {
              await client.clearFolderOfflineCache(clearingOfflineFolder.id)
              toast.success(t('mail:folderOfflineClearedToast', { name: folderLabel(clearingOfflineFolder) }))
              onFoldersChanged?.()
            }}
          />
        )
      })()}
    </div>
  )
}

/**
 * List classes for a level of the folder tree. Levels indent on the left only, so
 * every row ends at the same right edge. Standard keeps a guide line per level and
 * steps in less from the third level on, so names five levels down stay readable in
 * the narrowest sidebar at the largest font. The compact style draws no guide line and
 * indents inside each row instead (`compactRowStyle`), keeping its fill full width.
 */
function folderListClasses(folderStyle: SidebarFolderStyle, depth = 0) {
  return cn(
    'mr-0 translate-x-0 pr-0',
    folderStyle === 'compact' ? 'ml-0 border-l-0 pl-0' : depth < 2 ? 'ml-2 pl-1' : 'ml-1.5 pl-0.5',
  )
}

/**
 * Right padding of a folder row: only what it draws at its end. A count widens it
 * with its digits (`ch`, plus the badge's offset, padding and a gap), so the number
 * never covers the name. Inline, to win over the button's own rule for a sibling action.
 */
function rowEndPadding(count: number | null, trailingArrow = false) {
  if (count === null) return trailingArrow ? '2rem' : '0.5rem'
  const digits = String(count).length
  return trailingArrow ? `max(3.5rem, ${digits}ch + 2.5rem)` : `max(2rem, ${digits}ch + 1rem)`
}

/** Left padding of a compact row, leaving an arrow's width before the icon even without an arrow. */
function compactRowStyle(folderStyle: SidebarFolderStyle, depth: number): React.CSSProperties | undefined {
  return folderStyle === 'compact' ? { paddingLeft: `${1.875 + depth * 0.75}rem` } : undefined
}

/** Shared highlight classes for sidebar mail drop targets. */
function sidebarDropClasses(dropOutcome: MailDropOutcome | undefined) {
  return cn(
    dropOutcome && 'bg-sidebar-accent text-sidebar-accent-foreground ring-2 ring-primary/60',
    dropOutcome === null && 'cursor-not-allowed opacity-45',
  )
}

/** One account's entry under a top row such as 收件箱. */
type AccountChild = {
  account: Account
  badge: React.ReactNode
  title?: string
  active: boolean
  mailbox: Mailbox
  markAllRead?: MarkAllReadMenuAction
  folderActions?: React.ReactNode
  dropId?: string
  dropTarget?: SidebarDropTarget
}

/** The closing list can still be visible, but is no longer interactive. */
function SidebarPanel({ children }: { children: React.ReactNode }) {
  return (
    <CollapsibleContent render={(props, state) => <div {...props} inert={!state.open} aria-hidden={!state.open || undefined} />}>
      {children}
    </CollapsibleContent>
  )
}

function MoreAutoExpandTrigger({ open, activeMailDrag }: { open: boolean; activeMailDrag: boolean }) {
  useTranslation()
  const { ref } = useDroppable<AutoExpandDropData>({
    id: 'auto-expand:more',
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'auto-expand', targetType: 'more', id: 'more' },
    disabled: !activeMailDrag || open,
  })
  return (
    <CollapsibleTrigger render={<SidebarMenuButton ref={ref} />}>
      <SidebarIcon icon={MoreHorizontalIcon} />
      <span className="flex-1">{t('mail:more')}</span>
      <HugeiconsIcon icon={ArrowRight01Icon} className={cn('transition-transform motion-reduce:transition-none', open && 'rotate-90')} />
    </CollapsibleTrigger>
  )
}

function CollapsibleSidebarSection({
  sectionId,
  slot,
  label,
  open,
  onOpenChange,
  activeMailDrag,
  collapsedUnread,
  headerAction,
  contextMenuItems,
  menuProps,
  children,
}: {
  sectionId: SidebarSectionId
  slot: string
  label: string
  open: boolean
  onOpenChange: (open: boolean) => void
  activeMailDrag: boolean
  collapsedUnread: number
  headerAction?: React.ReactNode
  contextMenuItems?: React.ReactNode
  menuProps?: React.ComponentProps<typeof SidebarMenu> & { 'data-profile-swap'?: string }
  children: React.ReactNode
}) {
  const { ref: autoExpandRef } = useDroppable<AutoExpandDropData>({
    id: `auto-expand:section:${sectionId}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'auto-expand', targetType: 'section', id: sectionId },
    disabled: !activeMailDrag || open,
  })
  const trigger = (
    <CollapsibleTrigger
      render={(
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-1 rounded-md py-0.5 pr-1 text-left outline-hidden transition-colors hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring"
        />
      )}
    >
      <HugeiconsIcon
        icon={ArrowRight01Icon}
        aria-hidden="true"
        className={cn('size-3 shrink-0 text-sidebar-foreground/60 transition-transform motion-reduce:transition-none', open && 'rotate-90')}
      />
      <span className="truncate">{label}</span>
    </CollapsibleTrigger>
  )

  return (
    <Collapsible open={open} onOpenChange={onOpenChange}>
      <SidebarGroup data-slot={slot} data-section-id={sectionId}>
        <SidebarGroupLabel
          ref={autoExpandRef}
          className="group/section-header flex items-center justify-between gap-1 pr-1"
        >
          {contextMenuItems ? (
            <ContextMenu>
              <ContextMenuTrigger
                render={trigger}
                onContextMenu={(event) => { anchorContextMenuAt(event, event.currentTarget) }}
              />
              <ContextMenuContent className="min-w-44">
                {contextMenuItems}
              </ContextMenuContent>
            </ContextMenu>
          ) : trigger}
          <div className="flex shrink-0 items-center gap-1">
            {!open && collapsedUnread > 0 && (
              <span
                data-slot="section-collapsed-unread"
                role="img"
                aria-label={t('mail:railUnread', { label, count: collapsedUnread })}
                className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-sidebar-accent px-1.5 text-[11px] font-medium tabular-nums text-sidebar-foreground/80"
              >
                {collapsedUnread}
              </span>
            )}
            {headerAction && (
              <span
                data-slot="section-header-action"
                className="flex items-center opacity-0 transition-opacity motion-reduce:transition-none group-hover/section-header:opacity-100 group-focus-within/section-header:opacity-100 has-data-popup-open:opacity-100"
              >
                {headerAction}
              </span>
            )}
          </div>
        </SidebarGroupLabel>
        <SidebarPanel>
          <SidebarGroupContent>
            <SidebarMenu {...menuProps}>
              {children}
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarPanel>
      </SidebarGroup>
    </Collapsible>
  )
}

function TagCountBadge({ tag, active }: { tag: MailTag; active: boolean }) {
  useTranslation()
  if (tag.totalCount === 0 && tag.unreadCount === 0) return null
  return (
    <SidebarMenuBadge
      data-slot="tag-count-badge"
      role="img"
      aria-label={tag.unreadCount > 0
        ? t('mail:tagCountUnreadTotal', { unread: tag.unreadCount, total: tag.totalCount })
        : t('mail:tagTotalCount', { count: tag.totalCount })}
      className="gap-0.5 tabular-nums"
    >
      {tag.unreadCount > 0 ? (
        <>
          <span className={cn('font-semibold', active ? 'text-primary-foreground' : 'text-sidebar-foreground')}>
            {tag.unreadCount}
          </span>
          <span className={cn('font-normal', active ? 'text-primary-foreground/70' : 'text-sidebar-foreground/45')}>
            / {tag.totalCount}
          </span>
        </>
      ) : (
        <span className={cn('font-normal', active ? 'text-primary-foreground/75' : 'text-sidebar-foreground/50')}>
          {tag.totalCount}
        </span>
      )}
    </SidebarMenuBadge>
  )
}

function TagContextMenuItems({
  tag,
  pinned,
  onSelect,
  onTogglePin,
  onCreateRule,
  onMarkScopeRead,
  onEdit,
  onUpdateColor,
  onDelete,
}: {
  tag: MailTag
  pinned: boolean
  onSelect: () => void
  onTogglePin?: () => void
  onCreateRule?: () => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
  onEdit?: () => void
  onUpdateColor?: (color: string) => void
  onDelete?: () => void
}) {
  useTranslation()
  return (
    <>
      <ContextMenuItem onClick={onSelect}>
        <TagDot color={tag.color} />
        <span>{t('mail:folderMenu.open')}</span>
      </ContextMenuItem>
      {onTogglePin && (
        <ContextMenuItem onClick={onTogglePin}>
          <HugeiconsIcon icon={pinned ? PinOffIcon : PinIcon} />
          <span>{pinned ? t('mail:folderMenu.unpin') : t('mail:folderMenu.pin')}</span>
        </ContextMenuItem>
      )}
      {onCreateRule && (
        <ContextMenuItem onClick={onCreateRule}>
          <HugeiconsIcon icon={FilterHorizontalIcon} />
          <span>{t('mail:tagCreateRule')}</span>
        </ContextMenuItem>
      )}
      {onMarkScopeRead && (
        <ContextMenuItem
          disabled={tag.unreadCount === 0}
          onClick={() => onMarkScopeRead({
            scope: { kind: 'tag', tagId: tag.id },
            label: tag.name,
            unreadCount: tag.unreadCount,
            countsKnown: true,
            alwaysConfirm: false,
          })}
        >
          <HugeiconsIcon icon={Tick02Icon} />
          <span>{t('mail:markAllRead')}</span>
        </ContextMenuItem>
      )}
      {(onEdit || onUpdateColor || onDelete) && <ContextMenuSeparator />}
      {onEdit && (
        <ContextMenuItem onClick={onEdit}>
          <HugeiconsIcon icon={PencilEdit02Icon} />
          <span>{t('mail:tagRename')}</span>
        </ContextMenuItem>
      )}
      {onUpdateColor && (
        <ContextMenuSub>
          <ContextMenuSubTrigger>
            <HugeiconsIcon icon={PaintBoardIcon} />
            <span>{t('mail:tagColorLabel')}</span>
          </ContextMenuSubTrigger>
          <ContextMenuSubContent className="w-40">
            {TAG_COLORS.map((preset) => (
              <ContextMenuItem
                key={preset.value}
                onClick={() => onUpdateColor(preset.value)}
                className="justify-between"
              >
                <span className="flex items-center gap-2">
                  <TagDot color={preset.value} />
                  <span>{preset.name}</span>
                </span>
                {tag.color.toLowerCase() === preset.value && (
                  <HugeiconsIcon icon={Tick02Icon} className="size-3.5 text-primary" />
                )}
              </ContextMenuItem>
            ))}
            {onEdit && (
              <>
                <ContextMenuSeparator />
                <ContextMenuItem onClick={onEdit}>
                  <HugeiconsIcon icon={PaintBoardIcon} />
                  <span>{t('mail:tagCustomColor')}</span>
                </ContextMenuItem>
              </>
            )}
          </ContextMenuSubContent>
        </ContextMenuSub>
      )}
      {onDelete && (
        <ContextMenuItem variant="destructive" onClick={onDelete}>
          <HugeiconsIcon icon={Delete02Icon} />
          <span>{t('mail:tagDelete')}</span>
        </ContextMenuItem>
      )}
    </>
  )
}

function SidebarTagItem({
  tag,
  index,
  sortable,
  reducedMotion,
  active,
  pinned,
  onSelect,
  onTogglePin,
  onCreateRule,
  onMarkScopeRead,
  onEdit,
  onUpdateColor,
  onDelete,
}: {
  tag: MailTag
  index: number
  sortable: boolean
  reducedMotion: boolean
  active: boolean
  pinned: boolean
  onSelect: () => void
  onTogglePin?: () => void
  onCreateRule?: () => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
  onEdit?: () => void
  onUpdateColor?: (color: string) => void
  onDelete?: () => void
}) {
  useTranslation()
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const draggedAt = useRef(0)
  const { ref: sortableRef, handleRef, isDragging } = useSortable<TagDragData>({
    id: `tag-sort:${tag.id}`,
    index,
    group: 'sidebar-tags',
    type: TAG_DRAG_TYPE,
    accept: TAG_DRAG_TYPE,
    data: { kind: 'sidebar-tag', tagId: tag.id },
    disabled: !sortable,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])
  const dropTarget: SidebarDropTarget = useMemo(() => ({ kind: 'tag', tagId: tag.id }), [tag.id])
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: `drop-tag:${tag.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'sidebar-drop', target: dropTarget },
    disabled: !activeMailDrag,
  })
  const buttonRef = useCallback((node: HTMLElement | null) => {
    dropRef(node)
    handleRef(node)
  }, [dropRef, handleRef])
  const dropOutcome = isDropTarget && activeMailDrag ? canDropOnTarget(dropTarget) : undefined
  const tooltip = tag.unreadCount > 0
    ? `${tag.name} · ${t('mail:tagCountUnreadTotal', { unread: tag.unreadCount, total: tag.totalCount })}`
    : `${tag.name} · ${t('mail:tagTotalCount', { count: tag.totalCount })}`
  const padClass = tag.unreadCount > 0 ? 'pr-12' : tag.totalCount > 0 ? 'pr-8' : undefined
  const rowButton = (
    <SidebarMenuButton
      data-nav-target=""
      data-nav-sortable={sortable || undefined}
      ref={buttonRef}
      isActive={active}
      title={tooltip}
      onClick={() => {
        if (isDragging || Date.now() - draggedAt.current < 250) return
        onSelect()
      }}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      data-drop-invalid={dropOutcome === null ? 'true' : undefined}
      className={cn(padClass, sidebarDropClasses(dropOutcome))}
    >
      <TagDot color={tag.color} />
      <span className="truncate">{tag.name}</span>
    </SidebarMenuButton>
  )
  return (
    <SidebarMenuItem
      ref={sortableRef}
      data-slot="sidebar-tag-item"
      data-dragging={isDragging ? 'true' : undefined}
      className={cn(isDragging && 'opacity-50')}
    >
      <ContextMenu>
        <ContextMenuTrigger render={rowButton} />
        <ContextMenuContent className="min-w-44">
          <TagContextMenuItems
            tag={tag}
            pinned={pinned}
            onSelect={onSelect}
            onTogglePin={onTogglePin}
            onCreateRule={onCreateRule}
            onMarkScopeRead={onMarkScopeRead}
            onEdit={onEdit}
            onUpdateColor={onUpdateColor}
            onDelete={onDelete}
          />
        </ContextMenuContent>
      </ContextMenu>
      <TagCountBadge tag={tag} active={active} />
    </SidebarMenuItem>
  )
}

function PinnedTagItem({
  tag,
  sortId,
  index,
  sortable,
  reducedMotion,
  active,
  onSelect,
  onUnpin,
  onCreateRule,
  onMarkScopeRead,
  onEdit,
  onUpdateColor,
  onDelete,
}: {
  tag: MailTag
  sortId: string
  index: number
  sortable: boolean
  reducedMotion: boolean
  active: boolean
  onSelect: () => void
  onUnpin?: () => void
  onCreateRule?: () => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
  onEdit?: () => void
  onUpdateColor?: (color: string) => void
  onDelete?: () => void
}) {
  useTranslation()
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const draggedAt = useRef(0)
  const { ref: sortableRef, handleRef, isDragging } = useSortable<PinnedDragData>({
    id: sortId,
    index,
    group: 'pinned-folders',
    type: PINNED_DRAG_TYPE,
    accept: PINNED_DRAG_TYPE,
    data: { kind: 'pinned-tag', key: `tag:${tag.id}`, tagId: tag.id },
    disabled: !sortable,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])
  const dropTarget: SidebarDropTarget = useMemo(() => ({ kind: 'tag', tagId: tag.id }), [tag.id])
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: `drop-pin-tag:${tag.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'sidebar-drop', target: dropTarget },
    disabled: !activeMailDrag,
  })
  const buttonRef = useCallback((node: HTMLElement | null) => {
    dropRef(node)
    handleRef(node)
  }, [dropRef, handleRef])
  const dropOutcome = isDropTarget && activeMailDrag ? canDropOnTarget(dropTarget) : undefined
  const tooltip = tag.unreadCount > 0
    ? `${tag.name} · ${t('mail:tagCountUnreadTotal', { unread: tag.unreadCount, total: tag.totalCount })}`
    : `${tag.name} · ${t('mail:tagTotalCount', { count: tag.totalCount })}`
  const padClass = tag.unreadCount > 0 ? 'pr-12' : tag.totalCount > 0 ? 'pr-8' : undefined
  const rowButton = (
    <SidebarMenuButton
      data-nav-target=""
      data-nav-sortable={sortable || undefined}
      ref={buttonRef}
      isActive={active}
      title={tooltip}
      onClick={() => {
        if (isDragging || Date.now() - draggedAt.current < 250) return
        onSelect()
      }}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      data-drop-invalid={dropOutcome === null ? 'true' : undefined}
      className={cn(padClass, sidebarDropClasses(dropOutcome))}
    >
      <TagDot color={tag.color} />
      <span className="truncate">{tag.name}</span>
    </SidebarMenuButton>
  )
  return (
    <SidebarMenuItem
      ref={sortableRef}
      data-slot="pinned-tag-item"
      data-dragging={isDragging ? 'true' : undefined}
      className={cn('relative', isDragging && 'opacity-50')}
    >
      <ContextMenu>
        <ContextMenuTrigger render={rowButton} />
        <ContextMenuContent className="min-w-44">
          <TagContextMenuItems
            tag={tag}
            pinned
            onSelect={onSelect}
            onTogglePin={onUnpin}
            onCreateRule={onCreateRule}
            onMarkScopeRead={onMarkScopeRead}
            onEdit={onEdit}
            onUpdateColor={onUpdateColor}
            onDelete={onDelete}
          />
        </ContextMenuContent>
      </ContextMenu>
      <TagCountBadge tag={tag} active={active} />
    </SidebarMenuItem>
  )
}

function AccountUngroupDropzone() {
  useTranslation()
  const { ref, isDropTarget } = useDroppable<AccountUngroupDropData>({
    id: 'account-ungroup-dropzone',
    accept: ACCOUNT_DRAG_TYPE,
    data: { kind: 'account-ungroup-drop' },
  })
  return (
    <SidebarMenuItem>
      <div
        ref={ref}
        data-slot="account-ungroup-dropzone"
        data-drop-active={isDropTarget ? 'true' : undefined}
        className={cn(
          'mx-1.5 mt-1 flex h-8 items-center justify-center rounded-md border border-dashed border-sidebar-border px-2 text-xs text-muted-foreground transition-colors',
          isDropTarget && 'border-primary/70 bg-sidebar-accent/70 text-sidebar-accent-foreground ring-2 ring-primary/40',
        )}
      >
        {t('mail:accountGroupDropToUngroup')}
      </div>
    </SidebarMenuItem>
  )
}

function AccountGroupRow({
  group,
  index,
  sortable,
  reducedMotion,
  open,
  onOpenChange,
  activeMailDrag,
  isAccountDragging,
  joinHighlighted,
  hasSelectedChild,
  unread,
  problem,
  problemItems,
  menuCallbacks,
  isEmpty,
  children,
}: {
  group: AccountGroup
  index: number
  sortable: boolean
  reducedMotion: boolean
  open: boolean
  onOpenChange: (open: boolean) => void
  activeMailDrag: boolean
  isAccountDragging: boolean
  joinHighlighted: boolean
  hasSelectedChild: boolean
  unread: number
  problem: AccountProblem | null
  problemItems: ReadonlyArray<{ account: Account; problem: AccountProblem; reason: string }>
  menuCallbacks: AccountGroupMenuCallbacks
  isEmpty: boolean
  children: React.ReactNode
}) {
  useTranslation()
  const draggedAt = useRef(0)
  const [menuOpen, setMenuOpen] = useState(false)
  const { ref: sortableRef, handleRef, isDragging } = useSortable<GroupDragData>({
    id: `top-tree:${groupTreeToken(group.id)}`,
    index,
    group: 'sidebar-top-tree',
    type: GROUP_DRAG_TYPE,
    accept: GROUP_DRAG_TYPE,
    data: { kind: 'sidebar-account-group', groupId: group.id },
    disabled: !sortable,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])

  const { ref: mailExpandRef } = useDroppable<AutoExpandDropData>({
    id: `auto-expand:account-group:${group.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'auto-expand', targetType: 'account-group', id: group.id },
    disabled: !activeMailDrag || open,
  })
  const { ref: accountJoinRef } = useDroppable<AccountGroupJoinDropData>({
    id: `account-group-join:${group.id}`,
    accept: ACCOUNT_DRAG_TYPE,
    data: { kind: 'account-group-join', groupId: group.id },
    disabled: !isAccountDragging,
  })
  const { ref: emptyGroupDropRef, isDropTarget: isEmptyGroupDropTarget } = useDroppable<AccountGroupJoinDropData>({
    id: `account-group-empty:${group.id}`,
    accept: ACCOUNT_DRAG_TYPE,
    data: { kind: 'account-group-join', groupId: group.id },
    disabled: !isAccountDragging || !open || !isEmpty,
  })
  const headerRef = useCallback((node: HTMLElement | null) => {
    mailExpandRef(node)
    accountJoinRef(node)
  }, [accountJoinRef, mailExpandRef])

  const showCollapsedUnread = !open && unread > 0
  const showCollapsedProblem = !open && problem !== null
  const countDigits = String(unread).length
  const restFadeClear = showCollapsedProblem
    ? (showCollapsedUnread ? `max(2.625rem, calc(${countDigits}ch + 1.875rem))` : '1.5rem')
    : (showCollapsedUnread ? `max(1.25rem, calc(${countDigits}ch + 0.5rem))` : undefined)
  const activeFadeClear = '1.75rem'
  const rowFadeStyle = {
    ...(restFadeClear ? { '--account-fade-rest': restFadeClear } : {}),
    '--account-fade-active': activeFadeClear,
  } as React.CSSProperties

  const problemTooltipLines = problemItems
    .map((item) => t('mail:accountGroupProblemLine', { account: item.account.displayName, reason: item.reason }))
    .join('\n')

  return (
    <Collapsible
      open={open}
      onOpenChange={onOpenChange}
      render={(
        <SidebarMenuItem
          ref={sortableRef}
          data-slot="account-group-item"
          data-group-id={group.id}
          data-dragging={isDragging ? 'true' : undefined}
          className={cn(isDragging && 'opacity-50')}
        />
      )}
    >
      <div
        ref={headerRef}
        data-slot="account-group-header"
        data-group-id={group.id}
        data-fade-rest={restFadeClear ? '' : undefined}
        data-menu-open={menuOpen ? '' : undefined}
        data-drop-join-group={joinHighlighted ? 'true' : undefined}
        className={cn(
          'sidebar-account-row group/account-group-row relative rounded-[calc(var(--radius-sm)+2px)]',
          joinHighlighted && 'bg-sidebar-accent/60 ring-2 ring-primary/60',
        )}
        style={rowFadeStyle}
      >
        <AccountBar
          color={group.color ?? null}
          className="pointer-events-none absolute top-1/2 left-0 h-3.5 w-[3px] -translate-y-1/2"
        />
        <ContextMenu>
          <ContextMenuTrigger
            render={(
              <CollapsibleTrigger
                render={(
                  <SidebarMenuButton
                    ref={handleRef}
                    size="sm"
                    data-nav-muted=""
                    data-nav-sortable={sortable || undefined}
                    aria-expanded={open}
                    onClick={(event) => {
                      if (isDragging || Date.now() - draggedAt.current < 250) {
                        event.preventDefault()
                        event.stopPropagation()
                      }
                    }}
                    className={cn(
                      'ml-1.5 w-[calc(100%-0.375rem)] gap-1.5 pr-2! pl-1.5 font-medium',
                      !open && hasSelectedChild && 'bg-sidebar-accent/70 text-sidebar-accent-foreground',
                    )}
                  />
                )}
              />
            )}
            onContextMenu={(event) => { anchorContextMenuAt(event, event.currentTarget) }}
          >
            <HugeiconsIcon
              icon={ArrowRight01Icon}
              aria-hidden="true"
              className={cn('-mr-0.5 size-3.5! shrink-0 text-muted-foreground/70 transition-transform motion-reduce:transition-none', open && 'rotate-90')}
            />
            <span className="sidebar-account-name min-w-0 flex-1">{group.name}</span>
          </ContextMenuTrigger>
          <ContextMenuContent className="min-w-44">
            <AccountGroupContextMenuItems {...menuCallbacks} />
          </ContextMenuContent>
        </ContextMenu>
        {!open && (showCollapsedProblem || showCollapsedUnread) && (
          <div
            data-slot="account-group-collapsed-status"
            className={cn(
              'pointer-events-none absolute top-1/2 right-1.5 flex -translate-y-1/2 items-center gap-1 transition-opacity motion-reduce:transition-none',
              'group-hover/account-group-row:opacity-0 group-focus-within/account-group-row:opacity-0',
              menuOpen && 'opacity-0',
            )}
          >
            {showCollapsedProblem && (
              <Tooltip>
                <TooltipTrigger
                  render={(
                    <span
                      data-slot="account-group-problem"
                      data-problem={problem}
                      role="img"
                      aria-label={problemTooltipLines}
                      className={cn(
                        'pointer-events-auto flex size-4 items-center justify-center',
                        problem === 'stopped' ? 'text-destructive' : 'text-amber-500 dark:text-amber-400',
                      )}
                    />
                  )}
                >
                  <HugeiconsIcon icon={Alert02Icon} className="size-3.5" aria-hidden="true" />
                </TooltipTrigger>
                <TooltipContent side="right" className="max-w-72 whitespace-pre-line">
                  {problemTooltipLines}
                </TooltipContent>
              </Tooltip>
            )}
            {showCollapsedUnread && (
              <span
                data-slot="account-group-unread"
                role="img"
                aria-label={t('mail:railUnread', { label: group.name, count: unread })}
                className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-sidebar-accent px-1.5 text-[11px] font-medium tabular-nums text-sidebar-foreground/80"
              >
                {unread}
              </span>
            )}
          </div>
        )}
        <div
          data-slot="account-group-actions"
          className={cn(
            'absolute top-1/2 right-1 flex -translate-y-1/2 items-center opacity-0 transition-opacity motion-reduce:transition-none',
            'group-hover/account-group-row:opacity-100 group-focus-within/account-group-row:opacity-100',
            menuOpen && 'opacity-100',
          )}
        >
          <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
            <DropdownMenuTrigger
              render={(
                <button
                  type="button"
                  aria-label={t('mail:accountGroupMoreActions', { name: group.name })}
                  onClick={(event) => event.stopPropagation()}
                  className="flex size-5 items-center justify-center rounded-md text-sidebar-foreground/70 outline-hidden transition-colors hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring"
                />
              )}
            >
              <HugeiconsIcon icon={MoreHorizontalIcon} className="size-3.5" aria-hidden="true" />
            </DropdownMenuTrigger>
            <DropdownMenuContent side="bottom" align="end" className="min-w-44">
              <AccountGroupDropdownMenuItems {...menuCallbacks} />
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </div>
      <SidebarPanel>
        <ul data-slot="account-group-list" className="flex w-full min-w-0 flex-col gap-px pb-0.5">
          {isEmpty ? (
            <SidebarMenuItem>
              <span
                ref={emptyGroupDropRef}
                data-slot="account-group-empty-hint"
                data-drop-active={isEmptyGroupDropTarget ? 'true' : undefined}
                className={cn(
                  'ml-1.5 flex h-7 items-center pl-1.5 pr-2 text-xs text-muted-foreground/70 transition-colors',
                  isEmptyGroupDropTarget && 'rounded-md bg-sidebar-accent/60 text-sidebar-accent-foreground ring-1 ring-primary/50',
                )}
              >
                {t('mail:accountGroupEmptyHint')}
              </span>
            </SidebarMenuItem>
          ) : children}
        </ul>
      </SidebarPanel>
    </Collapsible>
  )
}

function RemoteAccountItem({
  account,
  index,
  sortable,
  sortGroup = 'sidebar-accounts',
  groupId = null,
  reducedMotion,
  hasFolders,
  open,
  onOpenChange,
  accountInbox,
  selectedId,
  onSelectInbox,
  activeMailDrag,
  unread,
  countsKnown,
  sync,
  defaultNetworkRoute,
  onRefresh,
  onCompose,
  onOpenAccounts,
  onMoveHistory,
  onChangeAccountColor,
  accountGroupMenu,
  notificationsEnabled,
  mutedAccountIds,
  onToggleAccountMute,
  onCreateFolder,
  hiddenFolderCount,
  showingHiddenFolders,
  onToggleHiddenFolders,
  hasCustomFolderOrder,
  onResetFolderOrder,
  markAllRead,
  sidebarFolderStyle,
  children,
}: {
  account: Account
  index: number
  sortable: boolean
  sortGroup?: string
  groupId?: string | null
  reducedMotion: boolean
  hasFolders: boolean
  open: boolean
  onOpenChange: (open: boolean) => void
  accountInbox: Folder | null
  selectedId: string | null
  onSelectInbox: (folder: Folder) => void
  activeMailDrag: boolean
  unread: number
  countsKnown: boolean
  sync: AccountSyncState | undefined
  defaultNetworkRoute?: DefaultNetworkRoute
  onRefresh: (accountId: string) => Promise<void>
  onCompose: MailSidebarProps['onCompose']
  onOpenAccounts: MailSidebarProps['onOpenAccounts']
  onMoveHistory?: () => void
  onChangeAccountColor?: MailSidebarProps['onChangeAccountColor']
  accountGroupMenu?: AccountGroupContextMenuConfig
  notificationsEnabled?: boolean
  mutedAccountIds?: readonly string[]
  onToggleAccountMute?: MailSidebarProps['onToggleAccountMute']
  onCreateFolder?: (account: Account) => void
  hiddenFolderCount: number
  showingHiddenFolders: boolean
  onToggleHiddenFolders: () => void
  hasCustomFolderOrder: boolean
  onResetFolderOrder?: (account: Account) => void
  markAllRead?: MarkAllReadMenuAction
  sidebarFolderStyle: SidebarFolderStyle
  children: React.ReactNode
}) {
  useTranslation()
  const draggedAt = useRef(0)
  const { ref: sortableRef, handleRef, isDragging } = useSortable<AccountDragData>({
    id: `account-sort:${account.id}`,
    index,
    group: sortGroup,
    type: ACCOUNT_DRAG_TYPE,
    accept: groupId === null ? [ACCOUNT_DRAG_TYPE, GROUP_DRAG_TYPE] : ACCOUNT_DRAG_TYPE,
    data: { kind: 'sidebar-account', account, groupId },
    disabled: !sortable,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])

  // A young retryable failure stays quiet here; the header still reports it.
  const failure = visibleSyncFailure(sync)
  const showCount = !countsKnown || unread > 0
  const countDigits = countsKnown ? String(unread).length : 1
  const hasRestSlot = showCount || Boolean(failure)
  // Distance from the name span's right edge (already 0.5rem inside the row via `pr-2`)
  // to 2px left of the visible right-side slot(s).
  const activeFadeClear = failure
    ? (showCount ? `max(2.625rem, calc(${countDigits}ch + 1.875rem))` : '2.625rem')
    : (showCount ? `max(1.125rem, calc(${countDigits}ch + 0.375rem))` : '1.125rem')
  const restFadeClear = failure
    ? (showCount ? activeFadeClear : '1.125rem')
    : (showCount ? activeFadeClear : undefined)
  const rowFadeStyle = {
    ...(restFadeClear ? { '--account-fade-rest': restFadeClear } : {}),
    '--account-fade-active': activeFadeClear,
  } as React.CSSProperties
  const status = (
    <>
      <AccountSyncSlot
        key={account.mailboxSourceId}
        unread={unread}
        countsKnown={countsKnown}
        sync={sync}
        label={account.displayName}
        onRefresh={() => onRefresh(account.id)}
        className={cn(failure && 'right-7')}
      />
      {failure && <SyncFailureAction failure={failure} account={account} defaultNetworkRoute={defaultNetworkRoute} />}
    </>
  )
  const avatar = (
    <AccountAvatar
      accountId={account.id}
      displayName={account.displayName}
      color={account.color}
      providerId={account.providerId}
      useProviderIcon={account.useProviderIcon}
      icon={account.icon}
      showColorRing={false}
      className="size-5 text-[10px]"
    />
  )

  // Before its first folder listing an account has nothing to fold: say why it is empty.
  if (!hasFolders) {
    return (
      <SidebarMenuItem
        ref={sortableRef}
        data-dragging={isDragging ? 'true' : undefined}
        className={cn(isDragging && 'opacity-50')}
      >
        <div
          data-slot="account-row-header"
          data-fade-rest={hasRestSlot ? '' : undefined}
          className="sidebar-account-row group/account-row relative"
          style={rowFadeStyle}
        >
          <AccountBar color={account.color} className="pointer-events-none absolute top-1/2 left-0 h-3.5 w-[3px] -translate-y-1/2" />
          <AccountContextMenu
            account={account}
            sync={sync}
            onRefresh={onRefresh}
            onCompose={onCompose}
            onOpenAccounts={onOpenAccounts}
            onMoveHistory={onMoveHistory}
            onChangeAccountColor={onChangeAccountColor}
            accountGroupMenu={accountGroupMenu}
            notificationsEnabled={notificationsEnabled}
            mutedAccountIds={mutedAccountIds}
            onToggleAccountMute={onToggleAccountMute}
            onCreateFolder={onCreateFolder}
            markAllRead={markAllRead}
          >
            <SidebarMenuButton
              ref={handleRef}
              render={<div />}
              data-nav-sortable={sortable || undefined}
              title={account.emailAddress}
              className="ml-1.5 w-[calc(100%-0.375rem)] gap-1.5 pr-2! pl-1.5 font-medium hover:bg-transparent active:bg-transparent"
            >
              <span aria-hidden className="-mr-0.5 size-3.5 shrink-0" />
              {avatar}
              <span className="sidebar-account-name min-w-0 flex-1">{account.displayName}</span>
            </SidebarMenuButton>
          </AccountContextMenu>
          {status}
        </div>
        <SidebarMenuSub className={folderListClasses(sidebarFolderStyle)}>
          <SidebarMenuItem>
            <span className="flex h-8 items-center gap-2 px-2 text-xs text-sidebar-foreground/70" style={compactRowStyle(sidebarFolderStyle, 0)}>
              {sync?.phase === 'failed' || sync?.phase === 'idle' ? t('mail:noFolders') : (
                <span role="status">{t('mail:syncingFolders')}</span>
              )}
            </span>
          </SidebarMenuItem>
        </SidebarMenuSub>
      </SidebarMenuItem>
    )
  }

  const inboxActive = accountInbox !== null && selectedId === accountInbox.id
  const handleAccountClick = () => {
    if (isDragging || Date.now() - draggedAt.current < 250) return
    if (accountInbox) {
      if (!open) {
        onOpenChange(true)
        if (!inboxActive) onSelectInbox(accountInbox)
      } else if (!inboxActive) {
        onOpenChange(true)
        onSelectInbox(accountInbox)
      } else {
        onOpenChange(false)
      }
    } else {
      onOpenChange(!open)
    }
  }

  return (
    <Collapsible
      open={open}
      onOpenChange={onOpenChange}
      render={(
        <SidebarMenuItem
          ref={sortableRef}
          data-dragging={isDragging ? 'true' : undefined}
          className={cn(isDragging && 'opacity-50')}
        />
      )}
    >
      <AccountAutoExpandHeader
        accountId={account.id}
        open={open}
        activeMailDrag={activeMailDrag}
        data-slot="account-row-header"
        data-fade-rest={hasRestSlot ? '' : undefined}
        className="sidebar-account-row group/account-row relative"
        style={rowFadeStyle}
      >
        <AccountBar color={account.color} className="pointer-events-none absolute top-1/2 left-0 h-3.5 w-[3px] -translate-y-1/2" />
        <AccountContextMenu
          account={account}
          sync={sync}
          onRefresh={onRefresh}
          onCompose={onCompose}
          onOpenAccounts={onOpenAccounts}
          onMoveHistory={onMoveHistory}
          onChangeAccountColor={onChangeAccountColor}
          accountGroupMenu={accountGroupMenu}
          notificationsEnabled={notificationsEnabled}
          mutedAccountIds={mutedAccountIds}
          onToggleAccountMute={onToggleAccountMute}
          onCreateFolder={onCreateFolder}
          hiddenFolderCount={hiddenFolderCount}
          showingHiddenFolders={showingHiddenFolders}
          onToggleHiddenFolders={onToggleHiddenFolders}
          hasCustomFolderOrder={hasCustomFolderOrder}
          onResetFolderOrder={onResetFolderOrder}
          markAllRead={markAllRead}
        >
          <SidebarMenuButton
            ref={handleRef}
            data-nav-sortable={sortable || undefined}
            aria-expanded={open}
            title={account.emailAddress}
            onClick={handleAccountClick}
            className="ml-1.5 w-[calc(100%-0.375rem)] gap-1.5 pr-2! pl-1.5 font-medium group-hover/account-row:bg-sidebar-accent group-hover/account-row:text-sidebar-accent-foreground"
          >
            <span aria-hidden className="-mr-0.5 size-3.5 shrink-0" />
            {avatar}
            <span className="sidebar-account-name min-w-0 flex-1">{account.displayName}</span>
          </SidebarMenuButton>
        </AccountContextMenu>
        <CollapsibleTrigger
          render={(
            <button
              type="button"
              aria-label={t('mail:toggleFolder', {
                action: open ? t('mail:collapse') : t('mail:expand'),
                folder: account.displayName,
              })}
              onContextMenu={(event) => {
                const button = event.currentTarget.parentElement?.querySelector<HTMLElement>('[data-sidebar="menu-button"]')
                if (!button) return
                event.preventDefault()
                event.stopPropagation()
                button.dispatchEvent(new MouseEvent('contextmenu', {
                  bubbles: true,
                  cancelable: true,
                  clientX: event.clientX,
                  clientY: event.clientY,
                  button: 2,
                }))
              }}
              className="absolute top-1/2 left-[0.6875rem] z-10 flex size-4 -translate-y-1/2 items-center justify-center rounded-sm text-muted-foreground/70 outline-hidden transition-colors hover:bg-foreground/10 hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring"
            />
          )}
        >
          <HugeiconsIcon
            icon={ArrowRight01Icon}
            className={cn('size-3.5 shrink-0 transition-transform motion-reduce:transition-none', open && 'rotate-90')}
          />
        </CollapsibleTrigger>
        {status}
      </AccountAutoExpandHeader>
      <SidebarPanel>
        <SidebarMenuSub className={folderListClasses(sidebarFolderStyle)}>
          {children}
        </SidebarMenuSub>
      </SidebarPanel>
    </Collapsible>
  )
}

function AccountArchivedItem({
  index,
  siblingGroupKey,
  sortable,
  reducedMotion,
  folderStyle,
  account,
  unreadCount,
  active,
  onSelect,
  onMarkScopeRead,
}: {
  index: number
  siblingGroupKey: string
  sortable: boolean
  reducedMotion: boolean
  folderStyle: SidebarFolderStyle
  account: Account
  unreadCount: number
  active: boolean
  onSelect: () => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
}) {
  useTranslation()
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const draggedAt = useRef(0)
  const sortType = siblingDragType(siblingGroupKey)
  const canSort = sortable && Boolean(siblingGroupKey)
  const { ref: sortableRef, handleRef, isDragging } = useSortable<SiblingDragData>({
    id: `sibling:${archivedItemToken(account.id)}`,
    index,
    group: siblingGroupKey || `static:archived:${account.id}`,
    type: sortType,
    accept: sortType,
    data: {
      kind: 'sibling-archived',
      accountId: account.id,
      parentId: null,
      groupKey: siblingGroupKey,
    },
    disabled: !canSort,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])
  const dropTarget: SidebarDropTarget = useMemo(() => ({ kind: 'archive', accountId: account.id }), [account.id])
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: `drop-account-archive:${account.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'sidebar-drop', target: dropTarget },
    disabled: !activeMailDrag,
  })
  const buttonRef = useCallback((node: HTMLElement | null) => {
    dropRef(node)
    handleRef(node)
  }, [dropRef, handleRef])
  const dropOutcome = isDropTarget && activeMailDrag ? canDropOnTarget(dropTarget) : undefined
  return (
    <SidebarMenuItem
      ref={sortableRef}
      data-dragging={isDragging ? 'true' : undefined}
      className={cn(isDragging && 'opacity-50')}
    >
      <FolderContextMenu
        label={t('mail:archivedFolder')}
        onOpen={onSelect}
        markAllRead={onMarkScopeRead ? {
          enabled: unreadCount > 0,
          onTrigger: () => onMarkScopeRead({
            scope: { kind: 'archived', accountId: account.id },
            label: `${account.displayName} · ${t('mail:archivedFolder')}`,
            unreadCount,
            countsKnown: true,
            alwaysConfirm: false,
          }),
        } : undefined}
      >
        <SidebarMenuButton
          data-nav-target=""
          data-nav-sortable={canSort || undefined}
          ref={buttonRef}
          isActive={active}
          onClick={() => {
            if (isDragging || Date.now() - draggedAt.current < 250) return
            onSelect()
          }}
          data-drop-valid={dropOutcome ? 'true' : undefined}
          data-drop-invalid={dropOutcome === null ? 'true' : undefined}
          className={sidebarDropClasses(dropOutcome)}
          style={{ ...compactRowStyle(folderStyle, 0), paddingRight: rowEndPadding(unreadCount > 0 ? unreadCount : null) }}
        >
          <SidebarIcon icon={Archive03Icon} />
          <span>{t('mail:archivedFolder')}</span>
        </SidebarMenuButton>
      </FolderContextMenu>
      {unreadCount > 0 && <SidebarMenuBadge>{unreadCount}</SidebarMenuBadge>}
    </SidebarMenuItem>
  )
}

function TopAccountChildItem({
  child,
  onSelectChild,
}: {
  child: AccountChild
  onSelectChild: (mailbox: Mailbox) => void
}) {
  const fallbackId = useId()
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: child.dropId ?? `top-child-noop:${fallbackId}`,
    accept: MAIL_DRAG_TYPE,
    data: child.dropTarget ? { kind: 'sidebar-drop', target: child.dropTarget } : undefined,
    disabled: !activeMailDrag || !child.dropTarget,
  })
  const dropOutcome = isDropTarget && activeMailDrag && child.dropTarget
    ? canDropOnTarget(child.dropTarget)
    : undefined
  const childButton = (
    <SidebarMenuButton
      data-nav-target=""
      ref={child.dropTarget ? dropRef : undefined}
      isActive={child.active}
      title={child.title ?? child.account.emailAddress}
      onClick={() => onSelectChild(child.mailbox)}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      data-drop-invalid={dropOutcome === null ? 'true' : undefined}
      className={cn(child.badge != null && 'pr-8', sidebarDropClasses(dropOutcome))}
    >
      <AccountAvatar accountId={child.account.id} displayName={child.account.displayName} color={child.account.color} providerId={child.account.providerId} useProviderIcon={child.account.useProviderIcon} icon={child.account.icon} showColorRing={false} className="size-[18px] text-[10px]" />
      <span>{child.account.displayName}</span>
    </SidebarMenuButton>
  )
  return (
    <SidebarMenuItem className="pl-1.5">
      <AccountBar color={child.account.color} className="pointer-events-none absolute top-1/2 left-0 h-3 w-[2px] -translate-y-1/2" />
      {child.markAllRead || child.folderActions ? (
        <FolderContextMenu label={child.account.displayName} onOpen={() => onSelectChild(child.mailbox)} markAllRead={child.markAllRead} folderActions={child.folderActions}>
          {childButton}
        </FolderContextMenu>
      ) : childButton}
      {child.badge != null && <SidebarMenuBadge>{child.badge}</SidebarMenuBadge>}
    </SidebarMenuItem>
  )
}

/** An unread number, "—" while unknown, or nothing for none. */
function countBadge(count: number, known: boolean): React.ReactNode {
  if (!known) return <span aria-label={t('mail:unreadCountUnknown')}>—</span>
  return count > 0 ? count : null
}

/** Junk signals unread mail with a dot, never a number. */
function UnreadDot() {
  return (
    <span aria-label={t('mail:hasUnread')} className="flex items-center justify-center">
      <span className="size-1.5 rounded-full bg-current" />
    </span>
  )
}

/**
 * A view across all accounts. With two or more accounts a chevron, shown on
 * hover or focus and while open, lists each account's own folder below it;
 * the badge slides left to make room rather than being covered. `--show` is set
 * by this row's own button or slot only, since the item holds its children too.
 */
function TopRow({ icon, label, title, badge, active, onSelect, accounts, open: wanted, onOpenChange, onSelectChild, markAllRead, extraActions, dropId, dropTarget }: {
  icon: IconSvgElement
  label: string
  title?: string
  badge: React.ReactNode
  active: boolean
  onSelect: () => void
  accounts: AccountChild[]
  open: boolean
  onOpenChange: (open: boolean) => void
  onSelectChild: (mailbox: Mailbox) => void
  markAllRead?: MarkAllReadMenuAction
  extraActions?: React.ReactNode
  dropId?: string
  dropTarget?: SidebarDropTarget
}) {
  useTranslation()
  const fallbackId = useId()
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: dropId ?? `top-row-noop:${fallbackId}`,
    accept: MAIL_DRAG_TYPE,
    data: dropTarget ? { kind: 'sidebar-drop', target: dropTarget } : undefined,
    disabled: !activeMailDrag || !dropTarget,
  })
  const dropOutcome = isDropTarget && activeMailDrag && dropTarget ? canDropOnTarget(dropTarget) : undefined
  const expandable = accounts.length > 1
  const open = expandable && wanted
  const rowButton = (
    <SidebarMenuButton
      data-nav-target=""
      ref={dropTarget ? dropRef : undefined}
      isActive={active}
      title={title}
      onClick={onSelect}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      data-drop-invalid={dropOutcome === null ? 'true' : undefined}
      className={cn(
        expandable ? (badge != null ? 'pr-14' : 'pr-8') : badge != null && 'pr-8',
        sidebarDropClasses(dropOutcome),
      )}
    >
      <SidebarIcon icon={icon} />
      <span>{label}</span>
    </SidebarMenuButton>
  )
  return (
    <Collapsible open={open} onOpenChange={onOpenChange} render={<SidebarMenuItem />}>
      {markAllRead || extraActions ? (
        <FolderContextMenu label={label} onOpen={onSelect} markAllRead={markAllRead} folderActions={extraActions}>
          {rowButton}
        </FolderContextMenu>
      ) : rowButton}
      {(badge != null || expandable) && (
        <div
          className={cn(
            'sidebar-row-tools pointer-events-none absolute top-1.5 right-1 flex h-5 items-center text-xs font-medium tabular-nums text-sidebar-foreground select-none group-data-[collapsible=icon]:hidden',
            // A selected row keeps light text when hovered too, like `SidebarMenuBadge`.
            'peer-hover/menu-button:text-sidebar-accent-foreground peer-data-active/menu-button:text-primary-foreground peer-data-active/menu-button:peer-hover/menu-button:text-primary-foreground',
            open ? '[--show:1]' : '[--show:0] peer-hover/menu-button:[--show:1] hover:[--show:1] focus-within:[--show:1]',
          )}
        >
          {badge != null && <span className="flex min-w-5 items-center justify-center px-1">{badge}</span>}
          {expandable && (
            <CollapsibleTrigger
              render={(
                <button
                  type="button"
                  aria-label={t('mail:toggleAccounts', { action: open ? t('mail:collapse') : t('mail:expand'), folder: label })}
                  className={cn(
                    'pointer-events-auto flex h-5 w-[calc(1.25rem*var(--show))] shrink-0 items-center justify-center overflow-hidden rounded-md opacity-(--show) outline-hidden transition-[width,opacity] motion-reduce:transition-none focus-visible:ring-2 focus-visible:ring-sidebar-ring',
                    // On a selected row, a light tint like `SidebarMenuAction`, not the light hover fill.
                    active ? 'hover:bg-primary-foreground/15 hover:text-primary-foreground' : 'hover:bg-sidebar-accent hover:text-sidebar-accent-foreground',
                  )}
                />
              )}
            >
              <HugeiconsIcon icon={ArrowRight01Icon} className={cn('size-4 shrink-0 transition-transform motion-reduce:transition-none', open && 'rotate-90')} />
            </CollapsibleTrigger>
          )}
        </div>
      )}
      {expandable && (
        <SidebarPanel>
          <SidebarMenuSub>
            {accounts.map((child) => (
              <TopAccountChildItem key={child.account.id} child={child} onSelectChild={onSelectChild} />
            ))}
          </SidebarMenuSub>
        </SidebarPanel>
      )}
    </Collapsible>
  )
}

const FADE_SIZE = '1.75rem'

/** Fades the list out toward each edge that has more content behind it. */
function fadeMask({ top, bottom }: { top: boolean; bottom: boolean }): React.CSSProperties | undefined {
  if (!top && !bottom) return undefined
  const mask = `linear-gradient(to bottom, ${top ? `transparent, black ${FADE_SIZE}` : 'black'}, ${bottom ? `black calc(100% - ${FADE_SIZE}), transparent` : 'black'})`
  return { maskImage: mask, WebkitMaskImage: mask }
}

/** Only a user-requested refresh animates this glyph. */
function SyncIcon({ spinning, className }: { spinning: boolean; className?: string }) {
  return (
    <HugeiconsIcon
      icon={RefreshIcon}
      strokeWidth={2}
      className={cn(className, spinning && 'animate-spin [animation-duration:1.4s] motion-reduce:animate-none')}
    />
  )
}

/**
 * One slot at the end of the account row, shared by the unread count, the
 * refresh button and the spinner of a refresh the user started. The count
 * shows at rest; hovering or focusing this row puts the refresh button in its
 * place, and a manual refresh keeps the turning button there until it ends.
 * Automatic rounds never animate or announce a status, so the count stays.
 * `--show` is local to this row because the account's `li` also contains its
 * whole folder subtree.
 */
function AccountSyncSlot({ unread, countsKnown, sync, label, onRefresh, className }: {
  unread: number
  countsKnown: boolean
  sync: AccountSyncState | undefined
  label: string
  onRefresh: () => Promise<void>
  className?: string
}) {
  useTranslation()
  const { refreshing, refresh } = useManualSync(sync, onRefresh)
  const turning = useDelayedFlag(refreshing, 400, 700)
  const busy = sync?.phase === 'syncing' || refreshing || turning
  const showCount = !countsKnown || unread > 0
  const actionLabel = busy ? t('mail:syncingAccount', { label }) : t('mail:syncAccount', { label })
  return (
    <div
      data-slot="account-sync"
      data-sync-active={refreshing || turning ? '' : undefined}
      className={cn(
        'absolute top-1.5 right-1 flex h-5 min-w-5 items-center justify-center text-xs font-medium tabular-nums text-sidebar-foreground select-none group-data-[collapsible=icon]:hidden group-hover/account-row:text-sidebar-accent-foreground group-hover/account-row:[--show:1] focus-within:[--show:1]',
        refreshing || turning ? '[--show:1]' : '[--show:0]',
        className,
      )}
    >
      <span className="pointer-events-none flex items-center px-1 opacity-[calc(1-var(--show))] transition-opacity motion-reduce:transition-none">
        {showCount && (
          <span aria-label={!countsKnown ? t('mail:unreadCountUnknown') : undefined}>{countsKnown ? unread : '—'}</span>
        )}
      </span>
      <Tooltip>
        <TooltipTrigger
          render={(
            <button
              type="button"
              aria-label={actionLabel}
              aria-disabled={busy}
              onClick={() => { if (!busy) refresh() }}
              className="absolute inset-0 flex items-center justify-center rounded-md opacity-(--show) outline-hidden transition-opacity motion-reduce:transition-none hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 focus-visible:ring-sidebar-ring"
            />
          )}
        >
          {turning ? (
            <span role="status" aria-label={t('mail:syncing')}><SyncIcon className="size-3.5" spinning /></span>
          ) : <SyncIcon className="size-3.5" spinning={false} />}
        </TooltipTrigger>
        <TooltipContent side="right" className="flex-col items-start">
          <p>{actionLabel}</p>
          {sync?.lastSyncedAt && <p>{t('mail:lastSyncSucceededAt', { time: formatFullTime(sync.lastSyncedAt) })}</p>}
        </TooltipContent>
      </Tooltip>
    </div>
  )
}

function AccountAutoExpandHeader({
  accountId,
  open,
  activeMailDrag,
  children,
  ...rest
}: React.HTMLAttributes<HTMLDivElement> & {
  accountId: string
  open: boolean
  activeMailDrag: boolean
}) {
  const { ref } = useDroppable<AutoExpandDropData>({
    id: `auto-expand:account:${accountId}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'auto-expand', targetType: 'account', id: accountId },
    disabled: !activeMailDrag || open,
  })
  return (
    <div ref={ref} {...rest}>
      {children}
    </div>
  )
}

function PinnedFolderItem({
  folder,
  index,
  sortable,
  reducedMotion,
  account,
  showAccountSuffix = false,
  fullPath,
  fullNode,
  selectedId,
  onSelect,
  onFolderAction,
  onFolderPreference,
  offlineStatuses,
  onFolderOffline,
  onMarkScopeRead,
}: {
  folder: Folder
  index: number
  sortable: boolean
  reducedMotion: boolean
  account?: Account
  showAccountSuffix?: boolean
  fullPath: string
  fullNode: FolderNode | null
  selectedId: string | null
  onSelect: (folder: Folder) => void
  onFolderAction?: (folder: Folder, action: FolderManageAction) => void
  onFolderPreference?: (folder: Folder, action: FolderPreferenceAction) => void
  offlineStatuses?: Record<string, FolderOfflineStatus>
  onFolderOffline?: (folder: Folder, action: FolderOfflineAction) => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
}) {
  useTranslation()
  const { activeMailDrag, canDropOnFolder } = useMailDnd()
  const draggedAt = useRef(0)
  const { ref: sortableRef, handleRef, isDragging } = useSortable<PinnedDragData>({
    id: `pin:${folder.id}`,
    index,
    group: 'pinned-folders',
    type: PINNED_DRAG_TYPE,
    accept: PINNED_DRAG_TYPE,
    data: { kind: 'pinned-folder', key: `folder:${folder.id}`, folder },
    disabled: !sortable,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: `drop-folder:pin:${folder.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'sidebar-drop', target: { kind: 'folder', folder, fromPinned: true } },
    disabled: !activeMailDrag,
  })
  const buttonRef = useCallback((node: HTMLElement | null) => {
    dropRef(node)
    handleRef(node)
  }, [dropRef, handleRef])
  const dropOutcome = isDropTarget && activeMailDrag ? canDropOnFolder(folder) : undefined
  const isJunk = folder.role === 'junk'
  const unread = countedUnread(folder)
  const countsKnown = !countsUnread(folder) || folder.countsKnown
  const junkDot = isJunk && folder.selectable && folder.countsKnown && folder.unreadCount > 0
  const displayName = pinnedFolderLabel(folder)
  const isRemote = account && account.authentication.kind !== 'local'
  const rawOfflineStatus = offlineStatuses?.[folder.id]
  const offlineStatus = rawOfflineStatus?.windowOnly ? undefined : rawOfflineStatus
  const offlineTooltipText = offlineStatus ? offlineTooltip(offlineStatus) : ''
  const tooltip = [
    isRemote ? `${account.displayName} · ${fullPath}` : `${t('mail:localFolders')} · ${fullPath}`,
    folder.syncPaused ? t('mail:folderSyncPausedBadge') : undefined,
    offlineTooltipText || undefined,
  ].filter(Boolean).join(' · ')
  const markReadStats = fullNode ? folderMarkReadStats(fullNode) : null
  const markAllRead: MarkAllReadMenuAction | undefined = onMarkScopeRead && markReadStats ? {
    enabled: !markReadStats.countsKnown || markReadStats.unreadCount > 0,
    onTrigger: () => onMarkScopeRead({
      scope: { kind: 'folder', folderId: folder.id },
      label: displayName,
      unreadCount: markReadStats.unreadCount,
      countsKnown: markReadStats.countsKnown,
      alwaysConfirm: false,
    }),
  } : undefined
  const canEmpty = Boolean(
    onFolderAction
    && folder.selectable
    && (folder.role === 'trash' || folder.role === 'junk')
    && (folder.origin === 'local' || canManageRemoteFolders(account)),
  )
  const canOffline = Boolean(
    onFolderOffline
    && folder.origin === 'remote'
    && folder.selectable
    && !folder.onDemandSync
    && canManageRemoteFolders(account),
  )
  const folderActions = (onFolderPreference || canEmpty || canOffline) ? (
    <>
      {canOffline && onFolderOffline && (
        <FolderOfflineMenu folder={folder} status={offlineStatus} onAction={onFolderOffline} />
      )}
      {onFolderPreference && (
        <>
          {canOffline && <ContextMenuSeparator />}
          <ContextMenuItem onClick={() => onFolderPreference(folder, 'unpin')}>
            <HugeiconsIcon icon={PinOffIcon} />
            {t('mail:folderMenu.unpin')}
          </ContextMenuItem>
          <ContextMenuItem onClick={() => onFolderPreference(folder, 'pinnedAlias')}>
            <HugeiconsIcon icon={PencilEdit02Icon} />
            {t('mail:folderMenu.setPinnedAlias')}
          </ContextMenuItem>
        </>
      )}
      {canEmpty && onFolderAction && (
        <>
          {(onFolderPreference || canOffline) && <ContextMenuSeparator />}
          <ContextMenuItem
            variant="destructive"
            disabled={folder.countsKnown && folder.totalCount === 0}
            onClick={() => onFolderAction(folder, 'empty')}
          >
            <HugeiconsIcon icon={Delete02Icon} />
            {folder.role === 'junk' ? t('mail:folderMenu.emptyJunk') : t('mail:folderMenu.emptyTrash')}
          </ContextMenuItem>
        </>
      )}
    </>
  ) : undefined
  const button = (
    <SidebarMenuButton
      data-nav-target=""
      data-nav-sortable={sortable || undefined}
      ref={buttonRef}
      isActive={folder.id === selectedId}
      title={tooltip}
      onClick={() => {
        if (isDragging || Date.now() - draggedAt.current < 250) return
        onSelect(folder)
      }}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      data-drop-invalid={dropOutcome === null ? 'true' : undefined}
      className={cn(
        isRemote && 'pl-2.5',
        ((!countsKnown || unread > 0) && countsUnread(folder) || junkDot) && 'pr-8',
        sidebarDropClasses(dropOutcome),
      )}
    >
      <SidebarIcon icon={ROLE_ICONS[folder.role]} />
      <span className="flex min-w-0 flex-1 items-baseline gap-1 overflow-hidden">
        <span className="truncate">{displayName}</span>
        {showAccountSuffix && isRemote && account && (
          <span
            data-slot="pinned-folder-account"
            className={cn(
              'max-w-[42%] shrink-0 truncate text-[11px] font-normal',
              folder.id === selectedId ? 'text-primary-foreground/75' : 'text-sidebar-foreground/50',
            )}
          >
            · {account.displayName}
          </span>
        )}
      </span>
      <FolderOfflineRowIndicator status={offlineStatus} />
      {folder.syncPaused && (
        <HugeiconsIcon
          icon={PauseCircleIcon}
          aria-label={t('mail:folderSyncPausedBadge')}
          className="size-3.5 shrink-0 text-muted-foreground/70"
        />
      )}
    </SidebarMenuButton>
  )
  return (
    <SidebarMenuItem
      ref={sortableRef}
      data-slot="pinned-folder-item"
      data-dragging={isDragging ? 'true' : undefined}
      className={cn('relative', isDragging && 'opacity-50')}
    >
      {isRemote && (
        <AccountBar color={account.color} className="pointer-events-none absolute top-1/2 left-0.5 h-3.5 w-[2.5px] -translate-y-1/2" />
      )}
      <FolderContextMenu
        label={displayName}
        onOpen={() => onSelect(folder)}
        markAllRead={markAllRead}
        folderActions={folderActions}
      >
        {button}
      </FolderContextMenu>
      {junkDot ? (
        <SidebarMenuBadge aria-label={t('mail:hasUnread')}>
          <span className="size-1.5 rounded-full bg-current" />
        </SidebarMenuBadge>
      ) : (!countsKnown || unread > 0) && countsUnread(folder) && (
        <SidebarMenuBadge aria-label={!countsKnown ? t('mail:unreadCountUnknown') : undefined}>
          {countsKnown ? unread : '—'}
        </SidebarMenuBadge>
      )}
    </SidebarMenuItem>
  )
}

function HiddenFoldersDisclosure({
  folderStyle,
  account,
  hiddenNodes,
  open,
  onToggleOpen,
  foldersById,
  selectedId,
  collapsed,
  dragExpandedFolders,
  onToggle,
  onSelect,
  onFolderAction,
  onFolderPreference,
  onAssignFolderRole,
  offlineStatuses,
  onFolderOffline,
  onMarkScopeRead,
}: {
  folderStyle: SidebarFolderStyle
  account: Account
  hiddenNodes: FolderNode[]
  open: boolean
  onToggleOpen: () => void
  foldersById: ReadonlyMap<string, Folder>
  selectedId: string | null
  collapsed: Set<string>
  dragExpandedFolders?: ReadonlySet<string>
  onToggle: (id: string, open: boolean) => void
  onSelect: (folder: Folder) => void
  onFolderAction?: (folder: Folder, action: FolderManageAction) => void
  onFolderPreference?: (folder: Folder, action: FolderPreferenceAction) => void
  onAssignFolderRole?: (folder: Folder, role: SpecialRoleOption | null) => void
  offlineStatuses?: Record<string, FolderOfflineStatus>
  onFolderOffline?: (folder: Folder, action: FolderOfflineAction) => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
}) {
  useTranslation()
  return (
    <SidebarMenuItem data-slot="hidden-folders-disclosure">
      <SidebarMenuButton
        type="button"
        onClick={onToggleOpen}
        className="text-xs text-muted-foreground hover:text-sidebar-accent-foreground"
        style={compactRowStyle(folderStyle, 0)}
      >
        <HugeiconsIcon icon={open ? ViewOffSlashIcon : ViewIcon} className="size-3.5!" />
        <span className="truncate">
          {open
            ? t('mail:folderMenu.hideHiddenFolders', { count: hiddenNodes.length })
            : t('mail:folderMenu.showHiddenFolders', { count: hiddenNodes.length })}
        </span>
      </SidebarMenuButton>
      {open && (
        <SidebarMenuSub data-slot="hidden-folders-list" className={folderListClasses(folderStyle, 1)}>
          {hiddenNodes.map((node) => (
            <FolderItem
              key={node.folder.id}
              folderStyle={folderStyle}
              depth={1}
              node={node}
              index={0}
              siblingGroupKey=""
              siblingParentId={null}
              siblingSortable={false}
              reducedMotion
              foldersById={foldersById}
              account={account}
              selectedId={selectedId}
              collapsed={collapsed}
              dragExpandedFolders={dragExpandedFolders}
              mutedHidden
              ancestorHidden={false}
              onToggle={onToggle}
              onSelect={onSelect}
              onFolderAction={onFolderAction}
              onFolderPreference={onFolderPreference}
              onAssignFolderRole={onAssignFolderRole}
              offlineStatuses={offlineStatuses}
              onFolderOffline={onFolderOffline}
              onMarkScopeRead={onMarkScopeRead}
            />
          ))}
        </SidebarMenuSub>
      )}
    </SidebarMenuItem>
  )
}

type FolderItemProps = {
  folderStyle: SidebarFolderStyle
  /** Levels below the account, for the compact style's indentation. */
  depth?: number
  node: FolderNode
  index: number
  siblingGroupKey: string
  siblingParentId: string | null
  siblingSortable: boolean
  orderSiblings?: (groupKey: string, nodes: FolderNode[]) => FolderNode[]
  reducedMotion: boolean
  foldersById: ReadonlyMap<string, Folder>
  account?: Account
  selectedId: string | null
  collapsed: Set<string>
  dragExpandedFolders?: ReadonlySet<string>
  mutedHidden?: boolean
  ancestorHidden?: boolean
  onToggle: (id: string, open: boolean) => void
  onSelect: (folder: Folder) => void
  /** Right-click management actions (create subfolder, rename, delete, empty, local import/export). */
  onFolderAction?: (folder: Folder, action: FolderManageAction) => void
  /** Local sidebar preference actions (pin/unpin, alias, hide/unhide, pause/resume sync). */
  onFolderPreference?: (folder: Folder, action: FolderPreferenceAction) => void
  /** Offline download status keyed by folder id, plus its context-menu actions. */
  offlineStatuses?: Record<string, FolderOfflineStatus>
  onFolderOffline?: (folder: Folder, action: FolderOfflineAction) => void
  /** Quick special-role mapping override for remote selectable folders. */
  onAssignFolderRole?: (folder: Folder, role: SpecialRoleOption | null) => void
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
}

function FolderItem({
  folderStyle,
  depth = 0,
  node,
  index,
  siblingGroupKey,
  siblingParentId,
  siblingSortable,
  orderSiblings,
  reducedMotion,
  foldersById,
  account,
  selectedId,
  collapsed,
  dragExpandedFolders,
  mutedHidden = false,
  ancestorHidden = false,
  onToggle,
  onSelect,
  onFolderAction,
  onFolderPreference,
  offlineStatuses,
  onFolderOffline,
  onAssignFolderRole,
  onMarkScopeRead,
}: FolderItemProps) {
  useTranslation()
  const { folder } = node
  const childGroupKey = `${folder.accountId}:${folder.id}`
  const children = orderSiblings && !mutedHidden ? orderSiblings(childGroupKey, node.children) : node.children
  const hasChildren = children.length > 0
  const open = hasChildren && (!collapsed.has(folder.id) || Boolean(dragExpandedFolders?.has(`folder:${folder.id}`)))
  const { activeMailDrag, canDropOnFolder } = useMailDnd()
  const draggedAt = useRef(0)
  const sortType = siblingDragType(siblingGroupKey)
  const sortable = siblingSortable && Boolean(siblingGroupKey) && !mutedHidden
  const { ref: sortableRef, handleRef, isDragging } = useSortable<SiblingDragData>({
    id: `sibling:${folder.id}`,
    index,
    group: siblingGroupKey || `static:${folder.id}`,
    type: sortType,
    accept: sortType,
    data: {
      kind: 'sibling-folder',
      folder,
      accountId: folder.accountId,
      parentId: siblingParentId,
      groupKey: siblingGroupKey,
    },
    disabled: !sortable,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  useLayoutEffect(() => {
    if (!isDragging) return
    draggedAt.current = Date.now()
    return () => { draggedAt.current = Date.now() }
  }, [isDragging])
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: `drop-folder:${mutedHidden ? 'hidden' : 'tree'}:${folder.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'sidebar-drop', target: { kind: 'folder', folder } },
    disabled: !activeMailDrag,
  })
  const buttonRef = useCallback((node: HTMLElement | null) => {
    dropRef(node)
    handleRef(node)
  }, [dropRef, handleRef])
  const dropOutcome = isDropTarget && activeMailDrag ? canDropOnFolder(folder) : undefined
  // A collapsed parent carries its children's unread mail so nothing is hidden,
  // except junk, trash, drafts, and sent, which never add to a number.
  const isJunk = folder.role === 'junk'
  const own = open || !hasChildren
  const unread = own ? countedUnread(folder) : node.unreadWithChildren
  const countsKnown = own ? !countsUnread(folder) || folder.countsKnown : node.countsKnown
  // Junk shows a dot, not a number. A collapsed parent shows one when junk below it
  // has unread mail, so the signal is not hidden by folding the tree.
  const junkDot = own ? isJunk && folder.selectable && folder.countsKnown && folder.unreadCount > 0 : node.junkUnread
  const showJunkDot = junkDot && countsKnown && unread === 0
  const showCount = !showJunkDot && (!countsKnown || unread > 0) && (!own || countsUnread(folder))
  const hasBadge = showJunkDot || showCount
  const compact = folderStyle === 'compact'
  const trailingArrow = hasChildren && !compact
  // A dot or an unknown count takes no more room than one digit.
  const badgeCount = hasBadge ? (showCount && countsKnown ? unread : 0) : null
  const rowStyle = { ...compactRowStyle(folderStyle, depth), paddingRight: rowEndPadding(badgeCount, trailingArrow) }
  const badgeClass = cn(trailingArrow && 'right-7')
  const fullPath = folderPathLabel(folder, foldersById)
  const rawOfflineStatus = offlineStatuses?.[folder.id]
  const offlineStatus = rawOfflineStatus?.windowOnly ? undefined : rawOfflineStatus
  const offlineTooltipText = offlineStatus ? offlineTooltip(offlineStatus) : ''
  const tooltip = [
    fullPath,
    folder.syncPaused ? t('mail:folderSyncPausedBadge') : undefined,
    offlineTooltipText || undefined,
  ].filter(Boolean).join(' · ')
  const label = (
    <>
      <SidebarIcon icon={ROLE_ICONS[folder.role]} />
      <span className="min-w-0 flex-1 truncate">{folderLabel(folder)}</span>
      <FolderOfflineRowIndicator status={offlineStatus} />
      {folder.syncPaused && (
        <HugeiconsIcon
          icon={PauseCircleIcon}
          aria-label={t('mail:folderSyncPausedBadge')}
          className="size-3.5 shrink-0 text-muted-foreground/70"
        />
      )}
    </>
  )
  const dropClasses = sidebarDropClasses(dropOutcome)
  const button = (
    <SidebarMenuButton
      data-nav-target=""
      data-nav-sortable={sortable || undefined}
      ref={buttonRef}
      isActive={folder.id === selectedId}
      title={tooltip}
      onClick={() => {
        if (isDragging || Date.now() - draggedAt.current < 250) return
        onSelect(folder)
      }}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      data-drop-invalid={dropOutcome === null ? 'true' : undefined}
      className={cn(
        mutedHidden && 'opacity-65 hover:opacity-100',
        dropClasses,
      )}
      style={rowStyle}
    >
      {label}
    </SidebarMenuButton>
  )
  const markReadStats = folderMarkReadStats(node)
  const markAllRead: MarkAllReadMenuAction | undefined = onMarkScopeRead && markReadStats ? {
    enabled: !markReadStats.countsKnown || markReadStats.unreadCount > 0,
    onTrigger: () => onMarkScopeRead({
      scope: { kind: 'folder', folderId: folder.id },
      label: folderLabel(folder),
      unreadCount: markReadStats.unreadCount,
      countsKnown: markReadStats.countsKnown,
      alwaysConfirm: false,
    }),
  } : undefined

  const canPin = Boolean(onFolderPreference && folder.selectable)
  const isPinned = folder.pinnedPosition != null
  const canToggleHide = Boolean(
    onFolderPreference
    && !folderSubtreeHasInbox(node)
    && (folder.hidden || !ancestorHidden),
  )
  const canTogglePauseSync = Boolean(
    onFolderPreference
    && folder.origin === 'remote'
    && folder.selectable
    && folder.role !== 'inbox'
    && !folder.onDemandSync
    && canManageRemoteFolders(account),
  )
  const canOffline = Boolean(
    onFolderOffline
    && folder.origin === 'remote'
    && folder.selectable
    && !folder.onDemandSync
    && canManageRemoteFolders(account),
  )
  const hasPreferenceItems = canPin || canTogglePauseSync || canToggleHide
  const preferenceItems = (hasPreferenceItems || canOffline) ? (
    <>
      {canOffline && onFolderOffline && (
        <FolderOfflineMenu folder={folder} status={offlineStatus} onAction={onFolderOffline} />
      )}
      {hasPreferenceItems && (
        <>
          {canOffline && <ContextMenuSeparator />}
          {canPin && onFolderPreference && (
            <>
              <ContextMenuItem onClick={() => onFolderPreference(folder, isPinned ? 'unpin' : 'pin')}>
                <HugeiconsIcon icon={isPinned ? PinOffIcon : PinIcon} />
                {isPinned ? t('mail:folderMenu.unpin') : t('mail:folderMenu.pin')}
              </ContextMenuItem>
              {isPinned && (
                <ContextMenuItem onClick={() => onFolderPreference(folder, 'pinnedAlias')}>
                  <HugeiconsIcon icon={PencilEdit02Icon} />
                  {t('mail:folderMenu.setPinnedAlias')}
                </ContextMenuItem>
              )}
            </>
          )}
          {canTogglePauseSync && onFolderPreference && (
            <ContextMenuItem onClick={() => onFolderPreference(folder, folder.syncPaused ? 'resumeSync' : 'pauseSync')}>
              <HugeiconsIcon icon={folder.syncPaused ? PlayCircleIcon : PauseCircleIcon} />
              {folder.syncPaused ? t('mail:folderMenu.resumeSync') : t('mail:folderMenu.pauseSync')}
            </ContextMenuItem>
          )}
          {canToggleHide && onFolderPreference && (
            <ContextMenuItem onClick={() => onFolderPreference(folder, folder.hidden ? 'unhide' : 'hide')}>
              <HugeiconsIcon icon={folder.hidden ? ViewIcon : ViewOffSlashIcon} />
              {folder.hidden ? t('mail:folderMenu.unhide') : t('mail:folderMenu.hide')}
            </ContextMenuItem>
          )}
        </>
      )}
    </>
  ) : undefined

  const managementItems = (() => {
    if (!onFolderAction) return undefined
    if (folder.origin === 'local') {
      const isPop3Local = account != null && 'pop3' in account
      const canSub = !isPop3Local && folder.role !== 'trash' && !folder.noInferiors
      const canEdit = !isPop3Local && folder.role === 'other'
      const canEmpty = folder.selectable && (folder.role === 'trash' || folder.role === 'junk')
      const showLocalFileOps = !isPop3Local && folder.selectable
      if (!canSub && !canEdit && !canEmpty && !showLocalFileOps) return undefined
      return (
        <>
          {canSub && (
            <ContextMenuItem onClick={() => onFolderAction(folder, 'newSubfolder')}>
              <HugeiconsIcon icon={Add01Icon} />
              {t('mail:folderMenu.newSubfolder')}
            </ContextMenuItem>
          )}
          {showLocalFileOps && folder.role !== 'trash' && (
            <ContextMenuItem onClick={() => onFolderAction(folder, 'import')}>
              <HugeiconsIcon icon={MailUpload01Icon} />
              {t('mail:localFolderMenuImport')}
            </ContextMenuItem>
          )}
          {showLocalFileOps && (
            <ContextMenuItem onClick={() => onFolderAction(folder, 'export')}>
              <HugeiconsIcon icon={FolderExportIcon} />
              {t('mail:exportFolder')}
            </ContextMenuItem>
          )}
          {canEdit && (
            <>
              <ContextMenuSeparator />
              <ContextMenuItem onClick={() => onFolderAction(folder, 'rename')}>
                <HugeiconsIcon icon={PencilEdit02Icon} />
                {t('mail:localFolderMenuRename')}
              </ContextMenuItem>
              <ContextMenuItem variant="destructive" onClick={() => onFolderAction(folder, 'delete')}>
                <HugeiconsIcon icon={Delete02Icon} />
                {t('mail:localFolderMenuDelete')}
              </ContextMenuItem>
            </>
          )}
          {canEmpty && (
            <>
              {showLocalFileOps && <ContextMenuSeparator />}
              <ContextMenuItem
                variant="destructive"
                disabled={folder.countsKnown && folder.totalCount === 0}
                onClick={() => onFolderAction(folder, 'empty')}
              >
                <HugeiconsIcon icon={Delete02Icon} />
                {folder.role === 'junk' ? t('mail:folderMenu.emptyJunk') : t('mail:folderMenu.emptyTrash')}
              </ContextMenuItem>
            </>
          )}
        </>
      )
    }
    const canManage = canManageRemoteFolders(account)
    const canSub = canManage && !folder.noInferiors
    const canEdit = canManage && folder.role === 'other' && !folder.systemProtected
    const canEmpty = canManage && folder.selectable && (folder.role === 'trash' || folder.role === 'junk')
    const canExportOrBackup = folder.selectable && !folder.onDemandSync
    const canAssignRole = Boolean(
      onAssignFolderRole
      && canManage
      && folder.selectable
      && folder.role !== 'inbox'
      && !(folder.parentId === null && folder.name.toUpperCase() === 'INBOX')
      && !folder.onDemandSync
      && !folder.virtualSummary
      && (!folder.systemProtected || folder.roleOverridden),
    )
    if (!canSub && !canEdit && !canEmpty && !canAssignRole && !canExportOrBackup) return undefined
    return (
      <>
        {canSub && (
          <ContextMenuItem onClick={() => onFolderAction(folder, 'newSubfolder')}>
            <HugeiconsIcon icon={Add01Icon} />
            {t('mail:folderMenu.newSubfolder')}
          </ContextMenuItem>
        )}
        {canExportOrBackup && (
          <>
            {canSub && <ContextMenuSeparator />}
            <ContextMenuItem onClick={() => onFolderAction(folder, 'export')}>
              <HugeiconsIcon icon={FolderExportIcon} />
              {t('mail:exportFolder')}
            </ContextMenuItem>
            <ContextMenuItem onClick={() => onFolderAction(folder, 'backupToLocal')}>
              <HugeiconsIcon icon={FolderDownloadIcon} />
              {t('mail:folderMenuBackupToLocal')}
            </ContextMenuItem>
          </>
        )}
        {canEdit && (
          <>
            {(canSub || canExportOrBackup) && <ContextMenuSeparator />}
            <ContextMenuItem onClick={() => onFolderAction(folder, 'rename')}>
              <HugeiconsIcon icon={PencilEdit02Icon} />
              {t('mail:folderMenu.rename')}
            </ContextMenuItem>
            <ContextMenuItem variant="destructive" onClick={() => onFolderAction(folder, 'delete')}>
              <HugeiconsIcon icon={Delete02Icon} />
              {t('mail:folderMenu.delete')}
            </ContextMenuItem>
          </>
        )}
        {canAssignRole && (
          <>
            {(canSub || canExportOrBackup || canEdit) && <ContextMenuSeparator />}
            <ContextMenuSub>
              <ContextMenuSubTrigger>
                <HugeiconsIcon icon={Folder01Icon} />
                {t('mail:folderMenu.specialRole')}
              </ContextMenuSubTrigger>
              <ContextMenuSubContent>
                {SPECIAL_ROLE_OPTIONS.map((roleOption) => {
                  const activeRole = folder.role === roleOption
                  return (
                    <ContextMenuItem
                      key={roleOption}
                      disabled={activeRole && Boolean(folder.roleOverridden)}
                      onClick={() => onAssignFolderRole?.(folder, roleOption)}
                    >
                      <HugeiconsIcon icon={ROLE_ICONS[roleOption]} />
                      <span className="flex-1">{specialRoleLabel(roleOption)}</span>
                      {activeRole && <HugeiconsIcon icon={Tick02Icon} className="size-3.5" />}
                    </ContextMenuItem>
                  )
                })}
                {folder.roleOverridden && (
                  <>
                    <ContextMenuSeparator />
                    <ContextMenuItem onClick={() => onAssignFolderRole?.(folder, null)}>
                      {t('mail:folderMenu.resetSpecialRole')}
                    </ContextMenuItem>
                  </>
                )}
              </ContextMenuSubContent>
            </ContextMenuSub>
          </>
        )}
        {canEmpty && (
          <>
            {(canSub || canExportOrBackup || canEdit || canAssignRole) && <ContextMenuSeparator />}
            <ContextMenuItem
              variant="destructive"
              disabled={folder.countsKnown && folder.totalCount === 0}
              onClick={() => onFolderAction(folder, 'empty')}
            >
              <HugeiconsIcon icon={Delete02Icon} />
              {folder.role === 'junk' ? t('mail:folderMenu.emptyJunk') : t('mail:folderMenu.emptyTrash')}
            </ContextMenuItem>
          </>
        )}
      </>
    )
  })()

  const folderActions = (preferenceItems || managementItems) ? (
    <>
      {preferenceItems}
      {preferenceItems && managementItems && <ContextMenuSeparator />}
      {managementItems}
    </>
  ) : undefined

  return (
    <Collapsible
      open={open}
      onOpenChange={(next) => onToggle(folder.id, next)}
      render={(
        <SidebarMenuItem
          ref={sortableRef}
          data-dragging={isDragging ? 'true' : undefined}
          className={cn(isDragging && 'opacity-50')}
        />
      )}
    >
      {folder.selectable ? (
        <FolderContextMenu
          label={folderLabel(folder)}
          onOpen={() => onSelect(folder)}
          markAllRead={markAllRead}
          folderActions={folderActions}
        >
          {button}
        </FolderContextMenu>
      ) : (
        // IMAP \Noselect containers only group their children, yet user-created containers can still be managed.
        <FolderContextMenu label={folderLabel(folder)} markAllRead={markAllRead} folderActions={folderActions}>
          <CollapsibleTrigger
            render={(
              <SidebarMenuButton
                ref={buttonRef}
                data-nav-muted=""
                title={tooltip}
                onClickCapture={(event) => {
                  if (isDragging || Date.now() - draggedAt.current < 250) {
                    event.preventDefault()
                    event.stopPropagation()
                  }
                }}
                className={cn('text-sidebar-foreground/70', mutedHidden && 'opacity-65 hover:opacity-100', dropClasses)}
                style={rowStyle}
              />
            )}
          >
            {label}
          </CollapsibleTrigger>
        </FolderContextMenu>
      )}
      {showJunkDot ? (
        <SidebarMenuBadge aria-label={t('mail:hasUnread')} className={badgeClass}>
          <span className="size-1.5 rounded-full bg-current" />
        </SidebarMenuBadge>
      ) : showCount && (
        <SidebarMenuBadge aria-label={!countsKnown ? t('mail:unreadCountUnknown') : undefined} className={badgeClass}>{countsKnown ? unread : '—'}</SidebarMenuBadge>
      )}
      {hasChildren && (
        <>
          <CollapsibleTrigger
            render={(
              <SidebarMenuAction
                aria-label={t('mail:toggleFolder', { action: open ? t('mail:collapse') : t('mail:expand'), folder: folderLabel(folder) })}
                // The arrow stays a sibling after the button, so `peer-*` colours and the
                // icon + label pair still apply; compact only moves it before the icon.
                className={cn(compact && 'right-auto after:inset-x-0 [&>svg]:size-3.5')}
                style={compact ? { left: `${0.5 + depth * 0.75}rem` } : undefined}
              />
            )}
          >
            <HugeiconsIcon icon={ArrowRight01Icon} className={cn('transition-transform motion-reduce:transition-none', open && 'rotate-90')} />
          </CollapsibleTrigger>
          <SidebarPanel>
            <SidebarMenuSub className={folderListClasses(folderStyle, depth + 1)}>
              {children.map((child, childIndex) => (
                <FolderItem
                  folderStyle={folderStyle}
                  depth={depth + 1}
                  key={child.folder.id}
                  node={child}
                  index={childIndex}
                  siblingGroupKey={mutedHidden ? '' : childGroupKey}
                  siblingParentId={folder.id}
                  siblingSortable={!mutedHidden && Boolean(onFolderPreference) && children.length > 1}
                  orderSiblings={orderSiblings}
                  reducedMotion={reducedMotion}
                  foldersById={foldersById}
                  account={account}
                  selectedId={selectedId}
                  collapsed={collapsed}
                  dragExpandedFolders={dragExpandedFolders}
                  mutedHidden={mutedHidden}
                  ancestorHidden={ancestorHidden || Boolean(folder.hidden)}
                  onToggle={onToggle}
                  onSelect={onSelect}
                  onFolderAction={onFolderAction}
                  onFolderPreference={onFolderPreference}
                  offlineStatuses={offlineStatuses}
                  onFolderOffline={onFolderOffline}
                  onAssignFolderRole={onAssignFolderRole}
                  onMarkScopeRead={onMarkScopeRead}
                />
              ))}
            </SidebarMenuSub>
          </SidebarPanel>
        </>
      )}
    </Collapsible>
  )
}

function SyncFailureAction({ failure, account, defaultNetworkRoute }: {
  failure: SyncFailure
  account: Account
  defaultNetworkRoute?: DefaultNetworkRoute
}) {
  useTranslation()
  const hint = syncFailureHint(failure, account, defaultNetworkRoute)
  return (
    <Tooltip>
      <TooltipTrigger render={<SidebarMenuAction aria-label={t('mail:syncFailure', { reason: errorText(failure) })} className="text-destructive" />}>
        <HugeiconsIcon icon={Alert02Icon} />
      </TooltipTrigger>
      <TooltipContent side="right" className="max-w-72">
        <p>{errorText(failure)}</p>
        {hint && <p className="mt-1 opacity-80">{syncFailureHintText(hint)}</p>}
        {failure.detail && <p className="mt-1 opacity-70">{failure.detail}</p>}
        <p className="mt-1 opacity-70">{failure.willRetry ? t('mail:willRetryAutomatically') : failure.code === 'providerPolicy' ? t('mail:retryAfterProviderPolicy') : failure.code === 'signInRequired' ? t('mail:retryAfterSignIn') : failure.code === 'authentication' ? t('mail:retryAfterAuthOrRefresh') : failure.code === 'certificate' ? t('mail:retryAfterCertificate') : t('mail:retryAfterAccountChange')}</p>
      </TooltipContent>
    </Tooltip>
  )
}
