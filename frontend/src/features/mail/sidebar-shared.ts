import type { IconSvgElement } from '@hugeicons/react'
import { Delete02Icon, Folder01Icon, InboxIcon, SentIcon, SpamIcon } from '@hugeicons/core-free-icons'
import type { Account, AccountGroup, AccountSyncState, CreateMailTagRequest, DefaultNetworkRoute, Folder, FolderOfflineStatus, FolderRole, MailTag, RemindersSnapshot, SidebarFolderStyle, SidebarMotion, SidebarSettings, UpdateMailTagRequest } from '@/generated/accounts'
import { isMac } from '@/lib/host'
import type { OpenIntent } from '@/features/outbox/use-compose'
import type { MailxClient } from '@/lib/mailx-client'
import type { Mailbox } from './mailbox'
import type { MarkScopeReadRequest } from './use-mark-scope-read'

/** Shown in the tooltip; the shortcut itself is handled by the workbench. */
export const COMPOSE_SHORTCUT = isMac ? '⌘N' : 'Ctrl N'

/**
 * Icons of the folders under an account. Server drafts and archive folders look
 * like any other folder there, which sets them apart from MailX's local 草稿 and 归档.
 */
export const ROLE_ICONS: Record<FolderRole, IconSvgElement> = {
  inbox: InboxIcon,
  drafts: Folder01Icon,
  sent: SentIcon,
  archive: Folder01Icon,
  junk: SpamIcon,
  trash: Delete02Icon,
  other: Folder01Icon,
}

export type MailSidebarProps = {
  profileScopeKey?: string | null
  accounts: Account[]
  folders: Folder[]
  loading: boolean
  /** Latest sync state by account id; missing means no sync has reported yet. */
  syncStates: Record<string, AccountSyncState>
  /** Application default network route, so sync-failure tooltips resolve inherited routes. */
  defaultNetworkRoute?: DefaultNetworkRoute
  mailbox: Mailbox
  onSelect: (mailbox: Mailbox) => void
  onOpenAccounts: (accountId?: string) => void
  onOpenSettings: () => void
  /** Opens the Web-only Account & Security settings pane from the sidebar user menu. */
  onOpenWebAccount?: () => void
  /** Shift-click passes `{ flip: true }`: this once, the other open mode. */
  onCompose: (intent?: OpenIntent) => void
  /** True while creating a draft and opening the composer. */
  composing?: boolean
  /** Unfinished drafts; the entry is always there. */
  draftCount: number
  /** Unfinished draft counts keyed by accountId, for per-account Drafts tooltips. */
  draftCountsByAccount?: Record<string, number>
  /** Unfinished sends (queued, sending, failed, unknown); the entry only appears when there are some. */
  outboxCount: number
  /** Unfinished send counts keyed by accountId, for expanding Outbox by account. */
  outboxCountsByAccount?: Record<string, number>
  /** Unified reminder counts (due Snoozes + due/upcoming Watch-for-Reply) across the active scope. */
  reminders?: RemindersSnapshot
  /** Whether there are locally blocked senders (shows "Blocked" under More). */
  showBlocked?: boolean
  /** Starts the account's next sync round now. */
  onRefresh: (accountId: string) => Promise<void>
  /** Persists a new display order for the currently visible remote accounts. */
  onReorderAccounts?: (accountIds: string[]) => Promise<void> | void
  /** All remote accounts (including those outside the active MailProfile), for profile-safe group updates. */
  allRemoteAccounts?: Account[]
  /** Custom collapsible account groups (`layout.accountGroups`). */
  accountGroups?: AccountGroup[]
  /** Top-level interleaved order of groups and ungrouped accounts (`layout.accountTreeOrder`). */
  accountTreeOrder?: string[]
  /** Persists account group structure, top-level tree order, and flattened `accountOrder`. */
  onUpdateAccountGroups?: (next: {
    accountGroups: AccountGroup[]
    accountTreeOrder: string[]
    accountOrder: string[]
  }) => Promise<void> | void
  /** Optional external dialog opener (used when triggered from MailRail or CommandPalette). */
  onOpenAccountGroupDialog?: (request: {
    mode: 'create' | 'edit'
    editingGroupId?: string | null
    initialAccountIds?: string[]
  }) => void
  /** Optional external one-shot "Group by Provider" trigger (used from MailRail or CommandPalette). */
  onGroupAccountsByProvider?: () => void
  /** Optional external dissolve handler (for shared Undo toast management in Workbench). */
  onDissolveAccountGroup?: (groupId: string) => void
  /** Optional external dissolve-all handler (for shared Undo toast management in Workbench). */
  onDissolveAllAccountGroups?: () => void
  /** Updates the account's identification color directly from the sidebar menu. */
  onChangeAccountColor?: (account: Account, color: string | null) => Promise<void>
  /** Whether global new-mail notifications are enabled. */
  notificationsEnabled?: boolean
  /** Account IDs whose new-mail notifications are currently muted. */
  mutedAccountIds?: readonly string[]
  /** Toggles per-account new-mail notification mute from the sidebar menu. */
  onToggleAccountMute?: (account: Account, muted: boolean) => void
  /** Local folder management; omitted leaves the group read-only. */
  client?: MailxClient
  /** Re-reads accounts and folders after a local folder changes. */
  onFoldersChanged?: () => void | Promise<unknown>
  /** Marks all unread mail in a folder subtree, account, archived view, or unified role as read. */
  onMarkScopeRead?: (request: MarkScopeReadRequest) => void
  /** Local user tags rendered in the collapsible Tags section. */
  tags?: MailTag[]
  onCreateTag?: (request: CreateMailTagRequest) => Promise<MailTag>
  onUpdateTag?: (request: UpdateMailTagRequest) => Promise<MailTag>
  onDeleteTag?: (id: string) => Promise<void>
  onReorderTags?: (tagIds: string[]) => Promise<void>
  /** Opens Settings -> Rules with a new rule prefilled to apply this tag. */
  onCreateRuleFromTag?: (tag: MailTag) => void
  /** Optional lifted offline statuses so `Workbench` avoids duplicate subscriptions. */
  offlineStatuses?: Record<string, FolderOfflineStatus>
  /** True when global `offlineWindow` is enabled (shown in per-folder clear warning). */
  globalOfflineActive?: boolean
  /** Customizable top-level sidebar placement and ordering (`layout.sidebar`). */
  sidebar?: SidebarSettings
  /** Persists discrete sidebar placement edits from context menus. */
  onUpdateSidebar?: (sidebar: SidebarSettings) => void
  /** Opens Settings directly to the Sidebar customization section in Appearance. */
  onCustomizeSidebar?: () => void
  /** Interactive sidebar motion level (`appearance.sidebarMotion`). */
  sidebarMotion?: SidebarMotion
  /** How nested folders are drawn (`appearance.sidebarFolderStyle`). */
  sidebarFolderStyle?: SidebarFolderStyle
}
