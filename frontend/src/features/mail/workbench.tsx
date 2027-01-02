import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { FailureBoundary } from '@/components/failure-boundary'
import { reportFailureTo } from '@/lib/report-failure'
import { useTranslation } from 'react-i18next'
import { useCallback, useContext, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { DragDropProvider, DragOverlay } from '@dnd-kit/react'
import { Accessibility } from '@dnd-kit/dom'
import { HugeiconsIcon } from '@hugeicons/react'
import { Archive03Icon, File01Icon, Mail01Icon, MailUpload01Icon } from '@hugeicons/core-free-icons'
import { hashKey, useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query'
import type { Account, AccountSyncState, ChatContext, ConversationPage, EmailListQuery, EmailSummary, Folder, FolderRole, MailAddress, MailCategory, MailCategoryDef, MailProfile, MailTag, OutboxItem, ReminderViewFilter, SidebarSettings, SubscriptionCleanupAction, SubscriptionSenderTarget } from '@/generated/accounts'
import { cn } from '@/lib/utils'
import { toast } from '@/components/ui/toast'
import { usePanelRef, type PanelImperativeHandle } from 'react-resizable-panels'
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from '@/components/ui/resizable'
import { cachedAppearance } from '@/lib/appearance'
import { clientFailure, clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { composeKeys, contactKeys, identityKeys, mailKeys, markMailStaleAfterSync, rereadMailAfterSync, tagKeys } from '@/lib/query-client'
import { beginSettingsResync } from '@/lib/settings-cache'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import type { SwipeReaderAction } from './inbox-swipe'
import { EmailList, type ListFilter, type RevealRequest } from './email-list'
import { escapeBelongsToSomethingElse } from './use-close-on-escape'
import { CommandPalette } from './command-palette'
import { MailSearch } from './mail-search'
import { localDateFromKey, readSavedSearchScope, resolveDateSearch, writeSavedSearchScope, type MailSearchQuery, type SearchScopeMode } from './date-search'
import { buildFieldQueryParams, hasActiveMailSearch } from './search-operators'
import { useLocalDate } from './use-local-date'
import { neighborAfterRemoval, type SavedThreadUiState, type ThreadMode } from './conversation-state'
import { useBodyDownloadQueue } from './body-download-queue'
import { RemoveLocalCopyDialog } from './email-view'
import { MailReaderPane } from './mail-reader-pane'
import { TranslationConsentDialog } from './translation/translation-consent-dialog'
import { emailQuery } from './format'
import { NAV_DEFAULT } from '@/features/shell/nav-width'
import { clampListWidth, LIST_DEFAULT, LIST_MIN, READER_MIN } from '@/features/shell/layout-defaults'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { ShellLayout } from '@/features/shell/shell-layout'
import { useSettingsRequests } from '@/features/settings/settings-requests'
import { SettingsDialog, type SettingsTarget } from '@/features/settings/settings-dialog'
import { normalizeRuleSubject } from '@/features/settings/mail-rule-utils'
import { QuickAiSetupDialog } from '@/features/settings/ai-provider-dialog'
import { AccountsDialog, type AccountsTarget } from '@/features/accounts/accounts-dialog'
import { MailProfileDialog } from '@/features/accounts/mail-profile-dialog'
import { AddAccountDialog } from '@/features/accounts/add-account-dialog'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { mergeAccountOrder, sortAccountsForDisplay } from '@/features/accounts/account-order'
import { canSend } from '@/features/accounts/account-status'
import { useDebouncedLayoutSave, useSettings, useUpdateAppearance, useUpdateLayout, useUpdateMailSettings, useUpdateNotifications, useUpdateProfiles } from '@/features/settings/settings-queries'
import { AccountGroupDialog } from './account-group-dialog'
import {
  MAX_ACCOUNT_GROUPS,
  accountGroupStorageKey,
  dissolveAccountGroup,
  dissolveAllAccountGroups,
  planProviderAutoGroups,
  reconcileUndoAccountGroupState,
  resolveAccountTree,
  syncAccountTreeWithAccountOrder,
  upsertAccountGroup,
  type AccountGroupState,
} from './account-groups'
import { loadExpanded, saveExpanded } from './folder-tree'
import { AvatarSourceProvider } from './sender-avatar'
import { ContactDirectoryProvider } from '@/features/contacts/contact-directory'
import { isMac, onDesktopShell, supports, transport } from '@/lib/host'
import { useControlProfileShortcuts, useProfileMenuCommands } from '@/features/app-menu/profile-commands'
import { ProfileSwitcher } from './profile-switcher'
import { profileSender, narrowAccountIds } from './profile-scope'
import { MailRail } from './mail-rail'
import { MailSidebar } from './mail-sidebar'
import { resolveSidebarLayout } from './sidebar-layout'
import { ReaderToggle } from './reader-toggle'
import { RefreshAllButton } from './refresh-all-button'
import { SyncTasksButton } from './sync-tasks-button'
import { E2eeSyncTitleIcon } from '@/features/settings/e2ee-sync-title-icon'
import { useBackfillTasks } from './use-backfill-tasks'
import { useOfflineDownload } from './use-offline-download'
import { UNCOUNTED_ROLES, partitionFolderTree } from './folder-tree'
import { folderLabel, mailboxAccountId, mailboxTitle, STARRED_EXCLUDED_ROLES, totalSetAsideCount, totalSnoozedCount, type Mailbox } from './mailbox'
import { acceptsSyncState, folderSyncStatus } from './folder-sync-state'
import { useEmailBody, usePrefetchEmail, type OpenedEmail } from './use-email-body'
import { normalizeAutoMarkAsReadDelay } from './mail-defaults'
import { useMarkOpenedAsRead, useMessageFlags } from './use-message-flags'
import { MarkScopeReadDialog } from './mark-scope-read-dialog'
import { useMarkScopeRead } from './use-mark-scope-read'
import { useEmailPreviews } from './use-email-previews'
import { loadMailTree } from './mail-tree'
import { DeleteConversationDialog, type DeleteConversationChoice } from './delete-conversation-dialog'
import { DeleteForGoodDialog } from './delete-for-good-dialog'
import { canArchive, effectiveArchiveMode, isArchivedOrInArchiveFolder, isInboxEmail, useArchiveEmail, useArchiveEmails, useArchiveInboxCategory } from './use-archive-email'
import { canSetAsideEmail, useSetAsideEmail } from './use-set-aside-email'
import { canSnoozeEmail, useSnoozeEmail } from './use-snooze-email'
import { canWatchReplyEmail, useWatchReplyEmail } from './use-watch-reply-email'
import { SnoozePickerDialog } from './snooze-picker'
import { WatchReplyPickerDialog } from '@/features/composer/watch-reply-menu'
import { useReminders } from '@/features/reminders/use-reminders'
import { ReminderTopBanner } from '@/features/reminders/reminder-top-banner'
import { RemindersTitleButton } from '@/features/reminders/reminders-title-button'
import { TagPickerDialog } from './tag-picker'
import type { TagTarget } from './tag-utils'
import { useMailTags } from './use-mail-tags'
import { CategoryDialog, type CategoryDialogSubmitValues } from './category-dialog'
import { extractSenderDomain, isPublicMailboxDomain, nextCategoryColor } from './category-utils'
import type { SplitInboxTabValue } from './split-inbox-bar'
import { SubscriptionManagerPane, type SubscriptionManagerHandle } from './subscription-manager'
import { useMailCategories } from './use-mail-categories'
import { useItemSelection } from './use-item-selection'
import { useCancelStaleTargets, useMailTargets } from './use-mail-targets'
import { rowMembers, SELECTION_LIMIT, useListSelection } from './use-list-selection'
import { subjectMembers } from './subject-group'
import { selectionAvailability, useSelectionActions } from './use-selection-actions'
import { SelectionSummary } from './selection-summary'
import { ShortcutHelpDialog } from './shortcut-help'
import { singleKeyBlocked, type SingleKeyShortcutId } from './shortcuts'
import { useMailShortcuts } from './use-mail-shortcuts'
import {
  createNavigationHistoryController,
  sameContact,
  sameContext,
  sameMailbox,
  subviewDepth,
  useWorkbenchNavigation,
  type NavigationContact,
  type NavigationDirection,
  type NavigationSnapshot,
} from './use-workbench-navigation'
import { useDeleteEmail, type BatchResult, type BatchSettle } from './use-delete-email'
import { accountMoveAbility, canItemRestoreToInbox, canMove, canRestoreToInbox, inboxOf, useMoveEmail, type MoveAbility, type MoveItem } from './use-move-email'
import {
  MAIL_DRAG_TYPE,
  MAIL_POINTER_SENSOR,
  MailDndContext,
  resolveMailDrop,
  resolveSidebarDrop,
  type AccountDragData,
  type ActiveMailDrag,
  type MailDndContextValue,
  type MailDragData,
  type MailDragItem,
  type PinnedDragData,
  type SiblingDragData,
  type SidebarDropData,
} from './folder-dnd'
import { pinnedFolderLabel } from './folder-tree'
import { ROLE_ICONS } from './sidebar-shared'
import { MoveToFolderDialog } from './move-to-folder-dialog'
import { EmptyFolderDialog } from './folder-dialogs'
import { canManageRemoteFolders } from './folder-capabilities'
import { useSaveToLocal } from './use-save-to-local'
import { usePrintEmail } from './use-print-email'
import { SaveToLocalDialog } from './save-to-local-dialog'
import type { MoveMenu } from './email-menu-actions'
import { ContactAggregationDialog, RenameAggregationDialog } from './contact-aggregation-dialog'
import { effectiveRuleName, useContactAggregation } from './use-contact-aggregation'
import { useSenderRules } from './use-sender-rules'
import { type AddressActions } from './address-popover'
import { parseMailtoUrl, sanitizeDraftRecipient } from './mailto'
import { useMailStateChanges } from './use-mail-state-changes'
import { forgetUserRemovals, removeAsUser, removedByUser } from './own-removals'
import { ReaderAddons, ReaderAddonSources } from './reader-addons'
import { NO_VERIFICATION_CODES, useReaderAddonSlots } from './reader-addon-slots'
import { isMailView } from './mailbox'
import type { AccountScopeControl, AccountScopeOption } from './account-scope-subtitle'
import { DraftList, OutboxList } from '@/features/outbox/compose-lists'
import { DraftDetail, DraftPlaceholder, OutboxDetail } from '@/features/outbox/compose-details'
import { useComposeActions, useComposeEvents, useDrafts, useOutbox, type OpenIntent } from '@/features/outbox/use-compose'
import { useInlineComposer } from '@/features/outbox/use-inline-composer'
import { InlineComposerPane } from '@/features/outbox/inline-composer'
import { FloatingComposer } from '@/features/outbox/floating-composer'
import { subscribeWebComposerOpen, subscribeWebInitialOpen } from '@/lib/http-client'
import { clearRemovedAccount } from './account-removal'
import { useDesktopActions } from '@/features/lifecycle/use-desktop-actions'
import { invokeAppMenuCommand, menuModalSelector, useAppMenuCommands } from '@/features/app-menu/commands'
import { NowPage } from '@/features/now/now-page'
import { ContactsWorkspace, INITIAL_CONTACTS_SESSION, type ContactsSessionState } from '@/features/contacts/contacts-workspace'
import type { ContextAnchor } from './context-inspector'
import { OnboardingStage, type OnboardingAct, type OnboardingMode } from '@/features/onboarding/onboarding-stage'
import {
  clearPendingWebPostSetupOnboarding,
  hasOnboardingPreviewParam,
  hasPendingWebPostSetupOnboarding,
  isOnboardingCompleted,
  markOnboardingCompleted,
} from '@/features/onboarding/onboarding-storage'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { WebWorkbenchTitleBarBrand } from '@/features/web-auth/web-branding-chrome'
import { AssistantChatProvider } from '@/features/ai/assistant-chat-provider'
import { AssistantCapsule, AssistantIsland, type AssistantView } from '@/features/ai/assistant-island'
import { useAssistantUsable } from '@/features/ai/use-assistant-usable'
import { ASSISTANT_DEFAULT, CONTACTS_LIST_DEFAULT, clampAssistantWidth, clampContactsListWidth } from '@/features/shell/layout-defaults'

const EMPTY_SEARCH: MailSearchQuery = { text: '', date: null, category: null }
const TREE_RELOAD_DELAY_MS = 250
/** Same beat as `.nav-rail`'s fold (260ms, cubic-bezier(0.23, 1, 0.32, 1)), which the reader matches. */
const READER_FOLD_MS = 260

type ReaderFold = {
  direction: 'collapse' | 'expand'
  /** Open reader width (px) the content holds during the fold; 0 falls back to reflowing. */
  contentWidth: number
  /** Expanding from the settled fold fades the content in; reversing a collapse does not. */
  enter: boolean
}

/**
 * The width the reader's content holds while its panel glides: the share it opens back
 * to, bounded by what the split can actually give it after a window resize.
 * When the split is narrower than both panels' minimums combined (`min > max`),
 * return 0 so the reader falls back to reflowing instead of holding a distorted width.
 */
function readerFoldWidth(share: number, groupWidth: number) {
  if (!Number.isFinite(share) || !Number.isFinite(groupWidth) || share <= 0 || groupWidth <= 0) return 0
  const min = READER_MIN
  const max = groupWidth - LIST_MIN
  if (min > max) return 0
  return Math.round(Math.min(Math.max(share / 100 * groupWidth, min), max))
}
const PAGE_SIZE = 100
/** The core's limit on kept ids (`MAX_KEEP_IDS`); the oldest drop out first. */
const MAX_KEPT = 500
/** Where the window starts unless the settings say the Now page; see `startupApplied`. */
const INITIAL_MAILBOX: Mailbox = { kind: 'unified', role: 'inbox' }
const NO_IDS: string[] = []
const NO_FOLDERS: Folder[] = []
const NO_PROFILES: MailProfile[] = []

function useRefetchErrorNotice(
  client: MailxClient,
  active: boolean,
  query: {
    isRefetchError: boolean
    error: unknown
    errorUpdatedAt: number
    errorUpdateCount: number
    refetch: () => Promise<unknown>
  },
  titleKey: 'composer:list.draftsFailed' | 'composer:list.outboxFailed',
) {
  const { isRefetchError, error, errorUpdatedAt, errorUpdateCount, refetch } = query
  const token = active && isRefetchError ? `${errorUpdatedAt}:${errorUpdateCount}` : null
  const reportedToken = useRef<string | null>(null)
  const toastId = useRef<string | null>(null)
  const retryRef = useRef<() => void>(() => undefined)

  useEffect(() => {
    retryRef.current = () => { void refetch() }
  }, [refetch])

  const notify = useEffectEvent(() => {
    reportFailureTo(client)('app')
    if (toastId.current) toast.close(toastId.current)
    toastId.current = toast.error(t(titleKey), {
      description: errorText(error),
      action: { label: t('mail:retry'), onClick: () => retryRef.current() },
    })
  })

  useEffect(() => {
    if (!token) {
      if (toastId.current) {
        toast.close(toastId.current)
        toastId.current = null
      }
      return
    }
    if (reportedToken.current === token) return
    reportedToken.current = token
    notify()
  }, [token])

  useEffect(() => () => {
    if (toastId.current) {
      toast.close(toastId.current)
      toastId.current = null
    }
  }, [])
}
/** Mail in these folders never shows up under a contact. */
const CONTACT_EXCLUDED_ROLES: FolderRole[] = ['junk', 'trash']

/** What was opened, and which server of its account it came from at that moment. */
type OpenedState = OpenedEmail & { source: string | null; swipeAction?: SwipeReaderAction; previewOnly?: boolean }

/**
 * One sender's mail, drilled into from a list. It sits on top of the mailbox
 * that was showing (which stays highlighted); `accountId` is that mailbox's
 * account when it was scoped to one, so the contact view stays inside it.
 */
type ContactView = NavigationContact

export function Workbench({ client }: { client: MailxClient }) {
  useTranslation()
  const queryClient = useQueryClient()
  // Shares the cache with `ContactDirectoryProvider`; used here to widen the
  // contact view to every address saved for the person (contacts.md §5).
  const contactsQuery = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => client.listContacts(),
  })
  const [settings, setSettings] = useState<SettingsTarget | null>(null)
  const listPanel = usePanelRef()
  const readerPanel = usePanelRef()
  // Folding the reader glides like the sidebar rail: the transition lives on
  // the panels only while a programmatic fold or unfold is under way, so a
  // drag of the handle still tracks the pointer. Across that fold the reader's
  // content keeps its open width, so the moving boundary wipes it away instead
  // of reflowing it every frame.
  const [readerFold, setReaderFold] = useState<ReaderFold | null>(null)
  const readerFoldTimer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const syncedReaderPanel = useRef<PanelImperativeHandle | null>(null)
  const readerGroup = useRef<HTMLDivElement>(null)
  const readerOpenShare = useRef(0)
  const clearReaderFold = useCallback(() => {
    if (readerFoldTimer.current !== null) {
      clearTimeout(readerFoldTimer.current)
      readerFoldTimer.current = null
    }
    setReaderFold(null)
  }, [])
  const listElement = useRef<HTMLDivElement>(null)
  const backButton = useRef<HTMLButtonElement>(null)
  const lastSingleMessage = useRef<string | null>(null)
  // Whether the reader is folded away: what was saved, until the user changes it.
  // The state is the truth and the panel follows it; dragging the handle past the
  // reader's minimum width collapses the panel by itself, and `onResize` below
  // reports that back here. Every change is saved (debounced) further down.
  const [readerChoice, setReaderChoice] = useState<boolean | null>(null)
  const saveLayout = useDebouncedLayoutSave(client)
  const [accountsTarget, setAccountsTarget] = useState<AccountsTarget | null>(null)
  const [profileEditor, setProfileEditor] = useState<{ id: string | null } | null>(null)
  const [senderChoice, setSenderChoice] = useState<{ intent?: OpenIntent } | null>(null)
  const [addingAccount, setAddingAccount] = useState(false)
  const [aiSetupOpen, setAiSetupOpen] = useState(false)
  const webInstanceId = useContext(WebSessionContext)?.instanceId ?? null
  const [hadAccounts, setHadAccounts] = useState(false)
  const [onboarding, setOnboarding] = useState<{ mode: OnboardingMode; initialAct: OnboardingAct } | null>(() => (
    hasOnboardingPreviewParam() ? { mode: 'replay', initialAct: 'welcome' } : null
  ))
  useEffect(() => {
    if (onboarding) clearPendingWebPostSetupOnboarding(webInstanceId)
  }, [onboarding, webInstanceId])
  const [onboardingLeaving, setOnboardingLeaving] = useState(false)
  const [navEntrance, setNavEntrance] = useState(false)
  const onboardingExitTimer = useRef<number | null>(null)
  const navEntranceTimer = useRef<number | null>(null)
  useEffect(() => () => {
    if (onboardingExitTimer.current !== null) window.clearTimeout(onboardingExitTimer.current)
    if (navEntranceTimer.current !== null) window.clearTimeout(navEntranceTimer.current)
  }, [])
  const [mailbox, setMailbox] = useState<Mailbox>(INITIAL_MAILBOX)
  const [filter, setFilter] = useState<ListFilter>('all')
  // Messages opened in one Unread view; see `keptIds` below.
  const [kept, setKept] = useState<{ view: string; ids: string[] }>({ view: '', ids: NO_IDS })
  const pendingKeptIdRef = useRef<string | null>(null)
  const [search, setSearch] = useState(EMPTY_SEARCH)
  const [preferredSearchScope, setPreferredSearchScope] = useState<SearchScopeMode>(() => readSavedSearchScope())
  const changePreferredSearchScope = useCallback((mode: SearchScopeMode) => {
    writeSavedSearchScope(mode)
    setPreferredSearchScope(mode)
  }, [])
  const queryText = search.text.trim()
  const now = useLocalDate()
  const [paletteOpen, setPaletteOpen] = useState(false)
  const [paletteInitialView, setPaletteInitialView] = useState<'default' | 'advanced'>('default')
  const openPalette = useCallback((mode: 'default' | 'advanced' = 'default') => {
    setPaletteInitialView(mode)
    setPaletteOpen(true)
  }, [])
  // Bumped by the palette's "问 AI": the Now page focuses its input when it changes.
  const [askToken, setAskToken] = useState(0)
  // The assistant's island beside the mail (ai-chat-ui.md 5.1); not kept across launches.
  const [assistantOpen, setAssistantOpen] = useState(false)
  /** A capsule suggestion or menu action for the island to send as it opens. */
  const [assistantAsk, setAssistantAsk] = useState<{ message: string; context?: ChatContext | null; key: number } | null>(null)
  /** A body selection excerpt prefilled into the island input without auto-sending. */
  const [assistantPrefill, setAssistantPrefill] = useState<{ text: string; key: number } | null>(null)
  const [assistantFocus, setAssistantFocus] = useState(0)
  // Set when the island gave its conversation to the Now page, so that page opens on it.
  const [nowHandoff, setNowHandoff] = useState(false)
  const [syncStates, setSyncStates] = useState<Record<string, AccountSyncState>>({})
  const syncSnapshots = useRef<Record<string, AccountSyncState>>({})
  const removedAccounts = useRef(new Set<string>())
  const { tasks: backfillTasks, setTasks: setBackfillTasks } = useBackfillTasks(client)
  const offlineStatuses = useOfflineDownload(client)
  const [olderRequest, setOlderRequest] = useState<{ folderId: string, error: string | null } | null>(null)
  // The message the reader shows. It is its own state, not "whichever listed message
  // matches": changing mailbox, filter or search, or the list refreshing, never
  // closes it. Only opening another message, closing it, or it ceasing to exist does.
  const [openedState, setOpened] = useState<OpenedState | null>(null)
  // The message whose conversation the reader shows. Opening a new message from
  // the list/search/notification creates a new session; expanding or activating
  // another card inside the open thread keeps the same `sessionId` so mounted
  // card iframes never remount.
  const threadSessionSeq = useRef(0)
  const [threadSession, setThreadSession] = useState<{ sessionId: number; anchorId: string; entryId: string; preferEntry?: boolean } | null>(null)
  const anchorId = threadSession?.anchorId ?? null
  const [threadModeOverride, setThreadModeOverride] = useState<{ sessionId: number; mode: ThreadMode } | null>(null)
  const savedThreadStates = useRef(new Map<number, SavedThreadUiState>())
  // Tracks message IDs already confirmed missing in this session so background
  // deletion of multiple messages in a thread can never bounce focus A <-> B.
  const lostInSession = useRef(new Set<string>())
  const bodyDownloadQueue = useBodyDownloadQueue(client)
  const [contact, setContact] = useState<ContactView | null>(null)
  const contactOpenSeq = useRef(0)
  const [categoryView, setCategoryView] = useState<MailCategory | null>(null)
  const [subscriptionsView, setSubscriptionsView] = useState(false)
  const [subscriptionAccountId, setSubscriptionAccountId] = useState<string | null>(null)
  const [subscriptionSelecting, setSubscriptionSelecting] = useState(false)
  const [subscriptionSelectAllAvailable, setSubscriptionSelectAllAvailable] = useState(false)
  const subscriptionManagerRef = useRef<SubscriptionManagerHandle | null>(null)
  const [splitCategoryTab, setSplitCategoryTab] = useState<SplitInboxTabValue>('personal')
  const [categoryDialog, setCategoryDialog] = useState<{ mode: 'create' } | { mode: 'edit'; category: MailCategoryDef } | null>(null)
  const [deleteCategoryTarget, setDeleteCategoryTarget] = useState<MailCategoryDef | null>(null)
  // Which way the list slides on a base <-> category <-> contact switch; null for any other change.
  const [slide, setSlide] = useState<'forward' | 'back' | null>(null)
  // Scroll offset of the base list and category sub-view for step-by-step restoration.
  const liveScroll = useRef(0)
  const savedScroll = useRef(0)
  const savedInboxScroll = useRef(0)
  const [restoreScroll, setRestoreScroll] = useState(0)
  const [scrollRestore, setScrollRestore] = useState<{ top: number; seq: number } | null>(null)
  const [navigationHistory] = useState(createNavigationHistoryController)
  const trackScroll = useCallback((offset: number) => {
    liveScroll.current = offset
    navigationHistory.noteScroll(offset)
  }, [navigationHistory])
  const reducedMotion = usePrefersReducedMotion()
  // The draft or outbox item shown in the reader while those views are open.
  const [draftChoice, setDraftChoice] = useState<string | null>(null)
  const [outboxChoice, setOutboxChoice] = useState<string | null>(null)

  const tree = useQuery({
    queryKey: mailKeys.tree(),
    queryFn: async () => {
      const tree = await loadMailTree(client)
      return {
        accounts: tree.accounts.filter((account) => !removedAccounts.current.has(account.id)),
        folders: tree.folders.filter((folder) => !removedAccounts.current.has(folder.accountId)),
      }
    },
  })
  const settingsQuery = useSettings(client)
  const { mutateAsync: saveProfiles, isPending: savingProfiles } = useUpdateProfiles(client)
  const savedProfiles = settingsQuery.data?.settings.profiles?.profiles ?? NO_PROFILES
  const profileSlots = settingsQuery.data?.settings.profiles?.shortcutSlots ?? NO_IDS
  const desktopProfileKeys = onDesktopShell()
  const updateActiveProfile = useCallback(async (id: string | null) => {
    try {
      await saveProfiles({ activeProfileId: id })
      return true
    } catch (cause) {
      toast.error(t('settings:saveFailed'), { description: errorText(cause) })
      return false
    }
  }, [saveProfiles])
  const updateAppearance = useUpdateAppearance(client)
  const updateLayout = useUpdateLayout(client)
  const updateNotifications = useUpdateNotifications(client)
  const updateMailSettings = useUpdateMailSettings(client)
  const resolvedSidebar = useMemo(
    () => resolveSidebarLayout(settingsQuery.data?.settings.layout.sidebar),
    [settingsQuery.data?.settings.layout.sidebar],
  )
  // The startup view applies once, when the settings first arrive, and never over a
  // view the user already picked (any pick is a new object) or a message already opened.
  const [startupApplied, setStartupApplied] = useState(false)
  if (!startupApplied && settingsQuery.data) {
    setStartupApplied(true)
    if (
      settingsQuery.data.settings.general.startupView === 'now'
      && !resolvedSidebar.hidden.includes('now')
      && mailbox === INITIAL_MAILBOX
      && !openedState
    ) setMailbox({ kind: 'now' })
  }
  const senderAvatars = settingsQuery.data
    ? (settingsQuery.data.settings.security.senderAvatars ?? true)
    : false
  const navWidth = settingsQuery.data?.settings.layout.navWidth ?? NAV_DEFAULT
  const navCollapsed = settingsQuery.data?.settings.layout.navCollapsed ?? false
  const listDensity = settingsQuery.data?.settings.appearance.listDensity ?? 'default'
  const listDividers = settingsQuery.data?.settings.appearance.listDividers ?? false
  const showOfflineMarker = settingsQuery.data?.settings.appearance.showOfflineMarker ?? true
  const previewLines = settingsQuery.data?.settings.appearance.previewLines ?? 'one'
  const mailboxLabel = settingsQuery.data?.settings.appearance.mailboxLabel ?? 'name'
  const tagIndicator = settingsQuery.data?.settings.appearance.tagIndicator ?? 'dotAndName'
  const [cachedConversationMode] = useState(() => cachedAppearance().conversationMode)
  const conversationMode = settingsQuery.data?.settings.appearance.conversationMode ?? cachedConversationMode
  const conversationDeleteSent = settingsQuery.data?.settings.mail.conversationDeleteSent ?? 'ask'
  const defaultThreadMode: ThreadMode = conversationMode === 'off' ? 'single' : 'thread'
  const threadMode: ThreadMode = threadModeOverride && threadSession && threadModeOverride.sessionId === threadSession.sessionId
    ? threadModeOverride.mode
    : defaultThreadMode
  const setThreadMode = useCallback((mode: ThreadMode) => {
    if (threadSession) setThreadModeOverride({ sessionId: threadSession.sessionId, mode })
  }, [threadSession])
  const [cachedThreadExpand] = useState(() => cachedAppearance().threadExpand)
  const [cachedCollapseLongThreads] = useState(() => cachedAppearance().collapseLongThreads)
  const [cachedSidebarMotion] = useState(() => cachedAppearance().sidebarMotion)
  const [cachedSidebarFolderStyle] = useState(() => cachedAppearance().sidebarFolderStyle)
  const threadOrder = settingsQuery.data?.settings.appearance.threadOrder ?? 'oldestFirst'
  const threadExpand = settingsQuery.data?.settings.appearance.threadExpand ?? cachedThreadExpand
  const collapseLongThreads = settingsQuery.data?.settings.appearance.collapseLongThreads ?? cachedCollapseLongThreads
  const sidebarMotion = settingsQuery.data?.settings.appearance.sidebarMotion ?? cachedSidebarMotion
  const sidebarFolderStyle = settingsQuery.data?.settings.appearance.sidebarFolderStyle ?? cachedSidebarFolderStyle
  const groupByDate = settingsQuery.data?.settings.appearance.groupByDate ?? true
  const weekStartsOn = settingsQuery.data?.settings.appearance.weekStartsOn ?? 'monday'
  const autoMarkAsRead: boolean | null = settingsQuery.isPending
    ? null
    : (settingsQuery.data?.settings.mail.autoMarkAsRead ?? true)
  const autoMarkAsReadDelayMs = normalizeAutoMarkAsReadDelay(
    settingsQuery.data?.settings.mail.autoMarkAsReadDelaySeconds,
  ) * 1000
  const listWidth = clampListWidth(settingsQuery.data?.settings.layout.listWidth ?? LIST_DEFAULT)
  const layoutReady = !settingsQuery.isPending
  const assistant = useAssistantUsable(client)
  // Going to the Now page takes the conversation along: the island closes and the page shows it.
  if (mailbox.kind === 'now' && assistantOpen) {
    setAssistantOpen(false)
    setAssistantPrefill(null)
    setNowHandoff(true)
  } else if (mailbox.kind !== 'now' && nowHandoff) {
    setNowHandoff(false)
  }
  const assistantShown = assistantOpen && assistant.usable && mailbox.kind !== 'now' && mailbox.kind !== 'contacts'
  const assistantWidth = clampAssistantWidth(settingsQuery.data?.settings.layout.assistantWidth ?? ASSISTANT_DEFAULT)
  const contactsListWidth = clampContactsListWidth(settingsQuery.data?.settings.layout.contactsListWidth ?? CONTACTS_LIST_DEFAULT)
  const [contextInspectorChoice, setContextInspectorChoice] = useState<boolean | null>(null)
  const contextInspectorOpen = contextInspectorChoice ?? (settingsQuery.data?.settings.layout.contextInspectorOpen ?? false)
  const toggleContextInspector = useCallback(() => {
    const next = !contextInspectorOpen
    setContextInspectorChoice(next)
    saveLayout({ contextInspectorOpen: next })
  }, [contextInspectorOpen, saveLayout])
  const [contactsSession, setContactsSession] = useState<ContactsSessionState>(INITIAL_CONTACTS_SESSION)
  const [contactReturnTarget, setContactReturnTarget] = useState<{ label: string } | null>(null)
  const [contextAnchorStack, setContextAnchorStack] = useState<ContextAnchor[]>([])
  const singleReading = settingsQuery.data?.settings.layout.readingMode === 'single'
  // With the island open, list and reader take turns as in single-pane mode, without touching the saved choice.
  const oneAtATime = singleReading || assistantShown
  const singlePane = oneAtATime && isMailView(mailbox)
  const savedCollapsed = settingsQuery.data?.settings.layout.readerCollapsed ?? false
  const readerCollapsed = readerChoice ?? savedCollapsed
  const setReaderCollapsed = setReaderChoice // stable, so effects may use it
  // The Now page replaces the panels; coming back mounts them anew, and they follow the state again.
  const nowPage = mailbox.kind === 'now'
  const contactsPage = mailbox.kind === 'contacts'
  // A fold belongs to the split view alone: stepping away from it (Now, contacts, single
  // pane), or turning reduced motion on mid-fold, drops it before the next paint so the
  // panels cannot come back carrying its held width and transition classes.
  if (readerFold !== null && (!layoutReady || nowPage || singlePane || contactsPage || reducedMotion)) {
    setReaderFold(null)
  }
  useLayoutEffect(() => {
    const reader = readerPanel.current
    if (!layoutReady || !reader || nowPage || singlePane || contactsPage) return
    const collapse = readerCollapsed && !reader.isCollapsed()
    const expand = !readerCollapsed && reader.isCollapsed()
    // A panel that is already on screen glides to its new width; one that just
    // mounted (first paint, back from the Now page) takes the layout at once.
    const glide = syncedReaderPanel.current === reader && !reducedMotion
    syncedReaderPanel.current = reader
    if (!collapse && !expand) return
    // The share the reader opens back to; a window resize while it is folded
    // only changes the pixels that share works out to, never the share itself.
    if (collapse) readerOpenShare.current = reader.getSize().asPercentage
    if (glide) {
      const contentWidth = readerFoldWidth(readerOpenShare.current, readerGroup.current?.clientWidth ?? 0)
      setReaderFold((active) => ({
        direction: collapse ? 'collapse' : 'expand',
        contentWidth,
        // Expanding while the collapse is still on screen reverses the glide of a
        // still-visible reader; only opening from the settled fold fades it in.
        enter: !collapse && active === null,
      }))
      if (readerFoldTimer.current !== null) clearTimeout(readerFoldTimer.current)
      readerFoldTimer.current = setTimeout(() => {
        readerFoldTimer.current = null
        setReaderFold(null)
      }, READER_FOLD_MS + 40)
    }
    if (collapse) reader.collapse()
    else reader.expand()
  }, [layoutReady, readerCollapsed, readerPanel, nowPage, singlePane, contactsPage, reducedMotion])
  // A fold in flight yields to anything else that changes the width: dragging or nudging the
  // handle, resizing the window, or the sidebar folding beside the group. Letting go of the
  // held width at once keeps those interactions direct instead of trailing the glide.
  const foldingReader = readerFold !== null
  useEffect(() => {
    if (!foldingReader) return
    const abort = () => clearReaderFold()
    window.addEventListener('resize', abort)
    const group = readerGroup.current
    let baselineWidth: number | null = null
    const observer = group && typeof ResizeObserver === 'function'
      ? new ResizeObserver((entries) => {
          const width = entries.at(-1)?.contentRect.width
          if (width === undefined) return
          if (baselineWidth === null) {
            baselineWidth = width
            return
          }
          if (Math.abs(width - baselineWidth) > 1) abort()
        })
      : null
    if (group) observer?.observe(group)
    return () => {
      window.removeEventListener('resize', abort)
      observer?.disconnect()
    }
  }, [foldingReader, clearReaderFold])
  // A fold dropped while rendering (changing views, reduced motion) leaves its timer behind;
  // clear it once the state is gone so it cannot fire against a later fold.
  useEffect(() => {
    if (readerFold !== null || readerFoldTimer.current === null) return
    clearTimeout(readerFoldTimer.current)
    readerFoldTimer.current = null
  }, [readerFold])
  useEffect(() => () => {
    if (readerFoldTimer.current !== null) clearTimeout(readerFoldTimer.current)
  }, [])
  // Each change is handed over as it happens; the debounce keeps only the last. Comparing
  // with the saved value here would let an earlier queued value win after a quick toggle back.
  useEffect(() => {
    if (readerChoice !== null) saveLayout({ readerCollapsed: readerChoice })
  }, [readerChoice, saveLayout])
  const treeLoading = tree.isPending
  const accounts = useMemo(() => tree.data?.accounts ?? [], [tree.data])
  if (!treeLoading && !tree.isError && accounts.length > 0 && !hadAccounts) {
    setHadAccounts(true)
  }
  if (!treeLoading && !tree.isError && accounts.length === 0 && !onboarding) {
    const mode: OnboardingMode = hadAccounts || isOnboardingCompleted(webInstanceId) ? 'readd' : 'firstRun'
    const skipWelcome = mode === 'firstRun' && hasPendingWebPostSetupOnboarding(webInstanceId)
    setOnboarding({ mode, initialAct: mode === 'firstRun' && !skipWelcome ? 'welcome' : 'account' })
  }
  const accountOrder = settingsQuery.data?.settings.layout.accountOrder
  const accountGroups = useMemo(() => settingsQuery.data?.settings.layout.accountGroups ?? [], [settingsQuery.data?.settings.layout.accountGroups])
  const accountTreeOrder = useMemo(() => settingsQuery.data?.settings.layout.accountTreeOrder ?? [], [settingsQuery.data?.settings.layout.accountTreeOrder])
  const displayAccounts = useMemo(() => sortAccountsForDisplay(accounts, accountOrder ?? []), [accounts, accountOrder])
  const folders = useMemo(() => tree.data?.folders ?? [], [tree.data])

  const remoteAccounts = useMemo(() => displayAccounts.filter((account) => account.authentication.kind !== 'local'), [displayAccounts])
  const profiles = useMemo(() => {
    // Wait for account discovery before treating an absent mailbox as removed.
    if (!tree.isSuccess) return savedProfiles
    const mailboxes = new Map(remoteAccounts.map((account) => [account.id, account]))
    return savedProfiles.map((profile) => {
      const accountIds = profile.accountIds.filter((id) => mailboxes.has(id))
      const senderId = profile.defaultSenderAccountId
      const sender = senderId && accountIds.includes(senderId) ? mailboxes.get(senderId) : undefined
      const defaultSenderAccountId = sender && canSend(sender) ? sender.id : null
      if (accountIds.length === profile.accountIds.length && defaultSenderAccountId === senderId) return profile
      return { ...profile, accountIds, defaultSenderAccountId }
    })
  }, [remoteAccounts, savedProfiles, tree.isSuccess])
  const activeProfile = profiles.find(({ id }) => id === settingsQuery.data?.settings.profiles?.activeProfileId)
  const profileAccounts = useMemo(() => activeProfile
    ? displayAccounts.filter((account) => activeProfile.accountIds.includes(account.id) && account.authentication.kind !== 'local')
    : displayAccounts, [activeProfile, displayAccounts])
  const profileAccountIds = useMemo(() => activeProfile ? profileAccounts.map(({ id }) => id).sort() : null, [activeProfile, profileAccounts])
  const navAccounts = useMemo(() => activeProfile
    ? [...profileAccounts, ...displayAccounts.filter((account) => account.authentication.kind === 'local')]
    : displayAccounts, [activeProfile, displayAccounts, profileAccounts])
  const profileFolders = useMemo(() => profileAccountIds === null ? folders : folders.filter((folder) => profileAccountIds.includes(folder.accountId)), [folders, profileAccountIds])
  const navFolders = activeProfile ? [...profileFolders, ...folders.filter((folder) => folder.origin === 'local')] : folders
  const activeProfileId = activeProfile?.id ?? null
  const [accountGroupDialog, setAccountGroupDialog] = useState<{
    mode: 'create' | 'edit'
    editingGroupId?: string | null
    initialAccountIds?: string[]
  } | null>(null)
  const visibleRemoteAccounts = useMemo(
    () => navAccounts.filter((account) => account.authentication.kind !== 'local'),
    [navAccounts],
  )
  const visibleRemoteAccountIdSet = useMemo(
    () => (activeProfile ? new Set(visibleRemoteAccounts.map((account) => account.id)) : null),
    [activeProfile, visibleRemoteAccounts],
  )
  const remoteAccountsRef = useRef(remoteAccounts)
  useEffect(() => { remoteAccountsRef.current = remoteAccounts }, [remoteAccounts])
  const visibleAccountTree = useMemo(
    () => resolveAccountTree({
      allRemoteAccounts: remoteAccounts,
      visibleAccountIds: visibleRemoteAccountIdSet,
      accountGroups,
      accountTreeOrder,
    }),
    [accountGroups, accountTreeOrder, remoteAccounts, visibleRemoteAccountIdSet],
  )
  const visibleGroups = useMemo(
    () => visibleAccountTree.visibleNodes.filter((node) => node.kind === 'group'),
    [visibleAccountTree.visibleNodes],
  )
  const showAccountGroupControls = Boolean(settingsQuery.data) && (visibleRemoteAccounts.length >= 2 || visibleGroups.length > 0)
  const autoGroupPlan = useMemo(
    () => (showAccountGroupControls ? planProviderAutoGroups({
      allRemoteAccounts: remoteAccounts,
      visibleAccountIds: visibleRemoteAccountIdSet,
      accountGroups,
      accountTreeOrder,
    }) : null),
    [accountGroups, accountTreeOrder, remoteAccounts, showAccountGroupControls, visibleRemoteAccountIdSet],
  )
  const saveAccountGroups = useCallback(async (next: AccountGroupState, options?: { silentErrorToast?: boolean }) => {
    try {
      await updateLayout.mutateAsync({
        accountGroups: next.accountGroups,
        accountTreeOrder: next.accountTreeOrder,
        accountOrder: next.accountOrder,
      })
    } catch (cause) {
      if (!options?.silentErrorToast) {
        toast.error(t('mail:accountGroupSaveFailed'), { description: errorText(cause) })
      }
      throw cause
    }
  }, [updateLayout])
  const runGroupByProvider = useCallback(() => {
    const previousState: AccountGroupState = {
      accountGroups,
      accountTreeOrder,
      accountOrder: remoteAccounts.map((account) => account.id),
    }
    const plan = planProviderAutoGroups({
      allRemoteAccounts: remoteAccounts,
      visibleAccountIds: visibleRemoteAccountIdSet,
      accountGroups,
      accountTreeOrder,
    })
    if (plan.newGroups.length === 0) {
      toast.info(t('mail:accountGroupAutoNoneToast'))
      return
    }
    void saveAccountGroups(plan.nextState).then(() => {
      const expanded = loadExpanded()
      for (const group of plan.newGroups) {
        expanded.delete(accountGroupStorageKey(group.id))
      }
      saveExpanded(expanded)
      toast.success(t('mail:accountGroupAutoCreatedToast', { count: plan.newGroups.length }), {
        timeout: 5000,
        action: {
          label: t('mail:accountGroupUndo'),
          onClick: () => {
            void saveAccountGroups(reconcileUndoAccountGroupState({
              snapshot: previousState,
              liveRemoteAccounts: remoteAccountsRef.current,
            })).catch(() => undefined)
          },
        },
      })
    }).catch(() => undefined)
  }, [accountGroups, accountTreeOrder, remoteAccounts, saveAccountGroups, visibleRemoteAccountIdSet])
  const runDissolveAccountGroup = useCallback((groupId: string) => {
    const previousState: AccountGroupState = {
      accountGroups,
      accountTreeOrder,
      accountOrder: remoteAccounts.map((account) => account.id),
    }
    const { dissolved, nextState } = dissolveAccountGroup({
      allRemoteAccounts: remoteAccounts,
      accountGroups,
      accountTreeOrder,
      groupId,
    })
    if (!dissolved) return
    void saveAccountGroups(nextState).then(() => {
      toast.success(t('mail:accountGroupDissolvedToast', { name: dissolved.name }), {
        timeout: 5000,
        action: {
          label: t('mail:accountGroupUndo'),
          onClick: () => {
            void saveAccountGroups(reconcileUndoAccountGroupState({
              snapshot: previousState,
              liveRemoteAccounts: remoteAccountsRef.current,
            })).catch(() => undefined)
          },
        },
      })
    }).catch(() => undefined)
  }, [accountGroups, accountTreeOrder, remoteAccounts, saveAccountGroups])
  const runDissolveAllAccountGroups = useCallback(() => {
    if (visibleGroups.length === 0) return
    const previousState: AccountGroupState = {
      accountGroups,
      accountTreeOrder,
      accountOrder: remoteAccounts.map((account) => account.id),
    }
    const nextState = dissolveAllAccountGroups({
      allRemoteAccounts: remoteAccounts,
      visibleAccountIds: visibleRemoteAccountIdSet,
      accountGroups,
      accountTreeOrder,
    })
    void saveAccountGroups(nextState).then(() => {
      toast.success(t('mail:accountGroupDissolvedAllToast'), {
        timeout: 5000,
        action: {
          label: t('mail:accountGroupUndo'),
          onClick: () => {
            void saveAccountGroups(reconcileUndoAccountGroupState({
              snapshot: previousState,
              liveRemoteAccounts: remoteAccountsRef.current,
            })).catch(() => undefined)
          },
        },
      })
    }).catch(() => undefined)
  }, [accountGroups, accountTreeOrder, remoteAccounts, saveAccountGroups, visibleGroups.length, visibleRemoteAccountIdSet])
  const openOutsideProfile = useCallback((accountId: string, open: () => void) => {
    if (profileAccountIds === null || profileAccountIds.includes(accountId)) return open()
    void updateActiveProfile(null).then((ok) => {
      if (!ok) return
      navigationHistory.reset()
      setContact(null)
      setContactReturnTarget(null)
      setContextAnchorStack([])
      setCategoryView(null)
      setSubscriptionsView(false)
      setSearch(EMPTY_SEARCH)
      setMailbox(INITIAL_MAILBOX)
      toast.info(t('profiles:switchedToAllAccounts'))
      open()
    })
  }, [navigationHistory, profileAccountIds, updateActiveProfile])

  const drafts = useDrafts(client)
  const outbox = useOutbox(client)
  // These local RPCs return the entire draft/unfinished-send lists without paging.
  const visibleDrafts = profileAccountIds === null ? drafts.data : drafts.data?.filter((draft) => profileAccountIds.includes(draft.accountId))
  const visibleOutbox = profileAccountIds === null ? outbox.data : outbox.data?.filter((item) => profileAccountIds.includes(item.accountId))
  const draftCount = visibleDrafts?.length ?? 0
  const outboxCount = visibleOutbox?.length ?? 0
  const draftCountsByAccount = useMemo(() => {
    const counts: Record<string, number> = {}
    for (const draft of visibleDrafts ?? []) counts[draft.accountId] = (counts[draft.accountId] ?? 0) + 1
    return counts
  }, [visibleDrafts])
  const outboxCountsByAccount = useMemo(() => {
    const counts: Record<string, number> = {}
    for (const item of visibleOutbox ?? []) counts[item.accountId] = (counts[item.accountId] ?? 0) + 1
    return counts
  }, [visibleOutbox])
  const [remindersPopoverOpen, setRemindersPopoverOpen] = useState(false)
  const [reminderFilter, setReminderFilter] = useState<ReminderViewFilter>('all')
  // The outbox entry exists only while something is unfinished; if the view is open
  // when the last item completes, fall back to the inbox.
  // Picking a mailbox from anywhere (sidebar, rail, palette, notification) ends the contact view.
  const switchMailbox = useCallback((next: Mailbox, options?: { preserveCategoryView?: boolean }) => {
    setContact(null)
    setContactReturnTarget(null)
    setContextAnchorStack([])
    if (options?.preserveCategoryView) savedInboxScroll.current = 0
    else setCategoryView(null)
    setSubscriptionsView(false)
    setSubscriptionSelecting(false)
    setSubscriptionSelectAllAvailable(false)
    setSlide(null)
    liveScroll.current = 0
    setRestoreScroll(0)
    const switchingSource = next.kind === 'archived' && mailbox.kind === 'archived' && next.source !== mailbox.source
    if (oneAtATime || switchingSource) setOpened(null)
    if (switchingSource) setThreadSession(null)
    const nextIsSent = (next.kind === 'unified' && next.role === 'sent') || (next.kind === 'folder' && next.folder.role === 'sent')
    if (next.kind === 'unread') setFilter('all')
    if (next.kind === 'blocked' || next.kind === 'tag' || nextIsSent) {
      setFilter((current) => current === 'priority' ? 'all' : current)
    }
    if (next.kind !== 'snoozed') setReminderFilter('all')
    if (isMailView(next)) {
      setSearch((current) => current.scope === 'all' ? { ...current, scope: 'current' } : current)
    }
    setMailbox(next)
  }, [oneAtATime, mailbox])
  // The inline composer sits in the reader (sending.md section 17.7). Opening it unfolds
  // the reader; from the Now page, which has no reader, it goes to the unified inbox.
  const composeActions = useRef<ReturnType<typeof useComposeActions> | null>(null)
  const inline = useInlineComposer(client, {
    onShow: () => {
      if (readerCollapsed && (!singleReading || (!nowPage && !singlePane))) setReaderChoice(false)
      setMailbox((current) => current.kind === 'now' || current.kind === 'contacts' ? INITIAL_MAILBOX : current)
    },
    onContinue: (draftId) => void composeActions.current?.openDraft(draftId),
  })
  const leaveInline = inline.leave
  useEffect(() => {
    if (supports('windowChrome')) return
    return subscribeWebComposerOpen(({ draftId, fresh, scheduledAt }) => {
      if (inline.draftId() === draftId) {
        if (inline.surface() === 'floating') inline.reveal()
        else void inline.switchSurface('floating')
        return
      }
      void inline.leave().then((ok) => {
        if (ok) inline.show(draftId, fresh, 'floating', scheduledAt ?? null)
      })
    })
  }, [inline])
  // Navigating away from the reading-pane inline composer saves it first (`leave`).
  // A floating composer stays open across emails, folders, Now and Contacts.
  const showMailbox = useCallback((next: Mailbox, options?: { preserveCategoryView?: boolean }) => {
    if (inline.surface() !== 'inline') return switchMailbox(next, options)
    if (next.kind === 'now' || next.kind === 'contacts') {
      void leaveInline().then((ok) => { if (ok) switchMailbox(next, options) })
      return
    }
    void leaveInline()
    switchMailbox(next, options)
  }, [inline, leaveInline, switchMailbox])
  const leaveInlineFor = useCallback(() => { if (inline.surface() === 'inline') void leaveInline() }, [inline, leaveInline])
  const scopedOutboxCount = mailbox.kind === 'outbox' && mailbox.accountId ? (outboxCountsByAccount[mailbox.accountId] ?? 0) : outboxCount
  const outboxGone = mailbox.kind === 'outbox' && outbox.isSuccess && scopedOutboxCount === 0
  const exitAnySelectionRef = useRef<() => void>(() => undefined)
  const selectOutboxItem = useCallback((outboxId: string, accountId: string) => {
    openOutsideProfile(accountId, () => {
      exitAnySelectionRef.current()
      setOutboxChoice(outboxId)
      showMailbox({ kind: 'outbox' })
    })
  }, [openOutsideProfile, showMailbox])
  // An outbox change can add, drop or swap a local sent copy (a matched server
  // copy replaces it), so lists that include Sent scopes are refetched. If the
  // opened message was such a copy, its detail refetch reports notFound and the
  // reader closes through the usual "message ceased to exist" path.
  const refetchSentLists = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
    void queryClient.invalidateQueries({ queryKey: tagKeys.all })
  }, [queryClient])
  useComposeEvents(client, selectOutboxItem, {
    onChange: refetchSentLists,
    // Undoing a send reopens the draft where the setting says.
    onReopen: (draftId) => composeActions.current ? composeActions.current.openDraft(draftId) : client.openComposer(draftId),
  })
  useEffect(() => client.onSentCopiesChanged(() => {
    refetchSentLists()
    void queryClient.invalidateQueries({ queryKey: composeKeys.outbox() })
  }), [client, queryClient, refetchSentLists])
  useEffect(() => client.onIdentitiesChanged((next) => {
    queryClient.setQueryData(identityKeys.list(), next)
    void queryClient.invalidateQueries({ queryKey: identityKeys.suggestions() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
  }), [client, queryClient])

  // One sync round can change many folders; reload the tree, the open message and
  // the rest of `MAIL_AFTER_SYNC` once for the burst.
  // The timer outlives the subscription effect below: snapshots are already
  // updated when it is scheduled, so dropping it on re-subscribe would lose the reload.
  const treeReloadTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  const scheduleTreeReload = useCallback(() => {
    clearTimeout(treeReloadTimer.current)
    treeReloadTimer.current = setTimeout(() => {
      rereadMailAfterSync(queryClient)
      // A synced server message can settle a pending or failed copy even if its writer is idle.
      const outstanding = queryClient.getQueryData<OutboxItem[]>(composeKeys.outbox())
      if (outstanding?.some((item) => item.state === 'accepted' && (item.copyStatus === 'pending' || item.copyStatus === 'failed'))) {
        void queryClient.invalidateQueries({ queryKey: composeKeys.outbox() })
      }
    }, TREE_RELOAD_DELAY_MS)
  }, [queryClient])
  useEffect(() => () => clearTimeout(treeReloadTimer.current), [])

  const listedRevisions = useRef(new Map<string, string>())
  const reportedListRefetch = useRef(new Map<string, string>())
  useEffect(() => client.onAccountRemoved((report) => {
    removedAccounts.current.add(report.accountId)
    navigationHistory.pruneAccount(report.accountId)
    listedRevisions.current.clear()
    reportedListRefetch.current.clear()
    clearTimeout(treeReloadTimer.current)
    const nextSync = { ...syncSnapshots.current }
    delete nextSync[report.accountId]
    syncSnapshots.current = nextSync
    setSyncStates(nextSync)
    setOpened((opened) => opened?.accountId === report.accountId ? null : opened)
    setContact((current) => current?.accountId === report.accountId ? null : current)
    setMailbox((current) => {
      if (mailboxAccountId(current) === report.accountId) {
        setCategoryView(null)
        setSubscriptionsView(false)
        return { kind: 'unified', role: 'inbox' }
      }
      return current
    })
    setDraftChoice((id) => id && report.draftIds.includes(id) ? null : id)
    clearRemovedAccount(queryClient, report)
    void queryClient.invalidateQueries({ queryKey: tagKeys.all })
  }), [client, navigationHistory, queryClient])

  const accountIdentity = JSON.stringify(accounts.map(({ id, mailboxSourceId }) => [id, mailboxSourceId]).sort())
  useLayoutEffect(() => {
    let active = true
    const currentAccounts = new Map<string, string>(JSON.parse(accountIdentity))
    const apply = (state: AccountSyncState, afterGap = false) => {
      if (!active || removedAccounts.current.has(state.accountId)) return
      const source = currentAccounts.get(state.accountId)
      const previous = syncSnapshots.current[state.accountId]
      if (!source || !acceptsSyncState({ mailboxSourceId: source }, previous, state)) return
      const previousGeneration = previous?.mailboxSourceId === state.mailboxSourceId && previous.generation === state.generation
        ? previous : undefined
      syncSnapshots.current = { ...syncSnapshots.current, [state.accountId]: state }
      setSyncStates(syncSnapshots.current)
      // The stream gap already triggered a reload for the new baseline.
      if (afterGap && !previous) return
      // A queried snapshot also recovers notifications missed while the tree was loading.
      // Revision zero is the initial baseline, so an unchanged snapshot cannot loop.
      if (state.folderRevision !== (previousGeneration?.folderRevision ?? 0) ||
        state.folders.some((folder) => folder.dataRevision !== (previousGeneration?.folders.find((item) => item.folderId === folder.folderId)?.dataRevision ?? 0))) {
        scheduleTreeReload()
        // Cached lists for other mailboxes may now be out of date. Mark them
        // stale without refetching; each refetches when shown again. The list on
        // screen refreshes through its own scope check below.
        markMailStaleAfterSync(queryClient)
      }
    }
    const stop = client.onSyncState(apply)
    let snapshotRequest = 0
    const readSnapshots = (afterGap = false) => {
      const request = ++snapshotRequest
      void client.listSyncStates().then((states) => {
        if (!active || request !== snapshotRequest) return
        states.forEach((state) => apply(state, afterGap))
        if (afterGap && states.length === 0) setSyncStates(syncSnapshots.current)
      }, () => undefined)
    }
    const refreshMailAfterGap = () => {
      // A restarted server can reuse generation and sequence numbers. Accept
      // live events from the new stream while its snapshot is in flight.
      syncSnapshots.current = {}
      readSnapshots(true)
      // A first page in flight has no cached data yet. Cancel it explicitly so
      // refetching cannot reuse a request started before the stream opened.
      const activeLists = { queryKey: mailKeys.emailLists(), type: 'active' } as const
      void queryClient.cancelQueries({ ...activeLists, predicate: (query) => query.state.data === undefined })
      markMailStaleAfterSync(queryClient)
      // Keep the last displayed scope revision. An identical snapshot won't run
      // the list effect again, and the next live change must still compare to it.
      void queryClient.refetchQueries(activeLists)
    }
    const stopInitialOpen = subscribeWebInitialOpen(client, () => {
      // StartupGate can preload the tree and the workbench can read sync state
      // and rows before SSE is listening. Each can change independently.
      refreshMailAfterGap()
      void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    })
    const stopResync = client.onResync(() => {
      if (!active) return
      if (transport === 'http') beginSettingsResync(queryClient)
      refreshMailAfterGap()
      scheduleTreeReload()
      void queryClient.invalidateQueries({
        // The Web export subscription reconciles its own in-flight pages after a gap.
        predicate: ({ queryKey }) => queryKey[0] !== mailKeys.all[0] && queryKey[0] !== tagKeys.all[0]
          && (transport !== 'http' || queryKey[0] !== 'attachment-exports'),
      })
    })
    readSnapshots()
    return () => {
      active = false
      stopInitialOpen?.()
      stopResync()
      stop()
    }
  }, [client, accountIdentity, scheduleTreeReload, queryClient])

  const senderRules = useSenderRules(client)
  const mailTags = useMailTags(client, !settingsQuery.isPending && !treeLoading, profileAccountIds)
  const tagsReady = !mailTags.isPending && !mailTags.isError
  const activeSearchTagIds = useMemo(() => {
    if (!search.tagIds?.length) return undefined
    const valid = tagsReady
      ? search.tagIds.filter((id) => mailTags.tagsById.has(id))
      : search.tagIds
    return valid.length > 0 ? valid : undefined
  }, [mailTags.tagsById, search.tagIds, tagsReady])
  const effectiveSearch = useMemo(() => {
    const prevLen = search.tagIds?.length ?? 0
    const nextLen = activeSearchTagIds?.length ?? 0
    if (prevLen === nextLen && (prevLen === 0 || search.tagIds === activeSearchTagIds)) return search
    return { ...search, tagIds: activeSearchTagIds }
  }, [activeSearchTagIds, search])
  const hasActiveSearch = hasActiveMailSearch(effectiveSearch)
  const searchFieldParams = useMemo(() => buildFieldQueryParams(effectiveSearch), [effectiveSearch])
  const searchHasAttachment = effectiveSearch.hasAttachment ? true : null
  const searchUnread = Boolean(effectiveSearch.unread)
  const searchStarred = Boolean(effectiveSearch.starred)
  const reminders = useReminders(client, profileAccountIds)
  const rawSelectedAccountId = mailboxAccountId(mailbox)
  const excludedMailbox = profileAccountIds !== null && rawSelectedAccountId !== null && (
    mailbox.kind === 'folder'
      ? mailbox.folder.origin !== 'local' && !profileAccountIds.includes(rawSelectedAccountId)
      : !profileAccountIds.includes(rawSelectedAccountId)
  )
  const accountMissing = !treeLoading && mailbox.kind !== 'folder' && rawSelectedAccountId !== null
    && !accounts.some((account) => account.id === rawSelectedAccountId)
  const currentFolder = mailbox.kind === 'folder' ? folders.find((folder) => folder.id === mailbox.folder.id && folder.selectable) : null
  const folderGone = mailbox.kind === 'folder' && !treeLoading && !currentFolder
  const scopedReminderTotal = (accountId: string | null) => {
    const folderSnoozed = totalSnoozedCount(profileFolders, accountId)
    if (!accountId) return Math.max(folderSnoozed, reminders.totalCount)
    const entry = reminders.snapshot.accounts.find((item) => item.accountId === accountId)
    return Math.max(folderSnoozed, (entry?.dueCount ?? 0) + (entry?.upcomingCount ?? 0))
  }
  const snoozedGone = mailbox.kind === 'snoozed' && !treeLoading && !reminders.isLoading && (
    (mailbox.accountId !== null && !accounts.some((account) => account.id === mailbox.accountId))
    || scopedReminderTotal(mailbox.accountId) === 0
  )
  const setAsideGone = mailbox.kind === 'setAside' && !treeLoading && (
    (mailbox.accountId !== null && !accounts.some((account) => account.id === mailbox.accountId))
    || totalSetAsideCount(profileFolders, mailbox.accountId) === 0
  )
  const blockedGone = mailbox.kind === 'blocked' && !senderRules.isLoading && !senderRules.isError && senderRules.blockedCount === 0
  const tagGone = mailbox.kind === 'tag' && !mailTags.isPending && !mailTags.isError && !mailTags.tagsById.has(mailbox.tagId)
  // Persist the fallback during render so React re-renders before painting and
  // a vanished Folder/Snoozed/SetAside/Outbox/Blocked/Tag view cannot stay latent in `mailbox` state.
  if (excludedMailbox || accountMissing || folderGone || outboxGone || snoozedGone || setAsideGone || blockedGone || tagGone) {
    setMailbox({ kind: 'unified', role: 'inbox' })
  }
  const activeMailbox: Mailbox = excludedMailbox || accountMissing || folderGone || outboxGone || snoozedGone || setAsideGone || blockedGone || tagGone
    ? { kind: 'unified', role: 'inbox' }
    : mailbox.kind === 'folder' && !treeLoading && currentFolder
      ? { kind: 'folder', folder: currentFolder }
      : mailbox
  const mailView = isMailView(activeMailbox)
  const globalSearchActive = mailView && hasActiveSearch && search.scope === 'all'
  const folderId = activeMailbox.kind === 'folder' ? activeMailbox.folder.id : null
  const archivedView = activeMailbox.kind === 'archived'
  const snoozedView = activeMailbox.kind === 'snoozed'
  const setAsideView = activeMailbox.kind === 'setAside'
  const unreadView = activeMailbox.kind === 'unread'
  const starredView = activeMailbox.kind === 'starred'
  const blockedView = activeMailbox.kind === 'blocked'
  const tagView = activeMailbox.kind === 'tag'
  const activeTagId = activeMailbox.kind === 'tag' ? activeMailbox.tagId : null
  const selectedAccountId = mailboxAccountId(activeMailbox)
  const mailCategories = useMailCategories(
    client,
    !settingsQuery.isPending && !treeLoading,
    selectedAccountId
      ? { accountId: selectedAccountId }
      : profileAccountIds !== null
        ? { accountIds: profileAccountIds }
        : undefined,
  )
  const activeSplitCategoryTab: SplitInboxTabValue =
    splitCategoryTab === 'all'
    || mailCategories.isPending
    || mailCategories.enabledCategories.some((cat) => cat.id === splitCategoryTab)
      ? splitCategoryTab
      : 'personal'
  if (activeSplitCategoryTab !== splitCategoryTab) {
    setSplitCategoryTab(activeSplitCategoryTab)
  }
  if (
    categoryView !== null
    && !mailCategories.isPending
    && !mailCategories.enabledCategories.some((cat) => cat.id === categoryView)
  ) {
    setCategoryView(null)
  }
  // Derive visibility, refresh targets and query scope from the same eligible folders.
  const mailSettings = settingsQuery.data?.settings.mail
  const archivedScopedAccounts = useMemo(() => {
    if (!archivedView) return []
    const remote = profileAccounts.filter((account) => account.authentication.kind !== 'local')
    const allowed = new Set(narrowAccountIds(remote.map(({ id }) => id), selectedAccountId))
    return remote.filter((account) => allowed.has(account.id))
  }, [archivedView, profileAccounts, selectedAccountId])
  const serverFolders = useMemo(() => {
    if (!archivedView) return NO_FOLDERS
    const allowed = new Set(archivedScopedAccounts.map(({ id }) => id))
    const eligible = profileFolders.filter((folder) => allowed.has(folder.accountId) && folder.origin === 'remote'
      && folder.selectable && (Boolean(folder.serverArchiveTarget) || folder.role === 'archive'))
    return eligible.length > 0 ? eligible : NO_FOLDERS
  }, [archivedScopedAccounts, archivedView, profileFolders])
  const serverAccountIds = useMemo(
    () => (serverFolders.length === 0 ? NO_IDS : [...new Set(serverFolders.map((folder) => folder.accountId))].sort()),
    [serverFolders],
  )
  const localArchivedTotal = useMemo(() => {
    if (!archivedView) return 0
    const allowed = new Set(archivedScopedAccounts.map(({ id }) => id))
    return profileFolders
      .filter((folder) => allowed.has(folder.accountId) && folder.origin === 'remote' && folder.selectable && folder.role === 'inbox')
      .reduce((sum, folder) => sum + folder.archivedCount, 0)
  }, [archivedScopedAccounts, archivedView, profileFolders])
  const migratableLocalArchiveCount = useMemo(() => {
    if (!archivedView) return 0
    const serverTargetAccounts = new Set(serverAccountIds)
    const eligibleIds = new Set(
      archivedScopedAccounts
        .filter((account) => serverTargetAccounts.has(account.id) && effectiveArchiveMode(mailSettings, account.id) === 'server')
        .map(({ id }) => id),
    )
    if (eligibleIds.size === 0) return 0
    return profileFolders
      .filter((folder) => eligibleIds.has(folder.accountId) && folder.origin === 'remote' && folder.selectable && folder.role === 'inbox')
      .reduce((sum, folder) => sum + folder.archivedCount, 0)
  }, [archivedScopedAccounts, archivedView, mailSettings, profileFolders, serverAccountIds])
  const anyScopedServerArchiveAccount = useMemo(
    () => archivedScopedAccounts.some((account) => serverAccountIds.includes(account.id) && effectiveArchiveMode(mailSettings, account.id) === 'server'),
    [archivedScopedAccounts, mailSettings, serverAccountIds],
  )
  const anyScopedLocalArchiveAccount = useMemo(
    () => archivedScopedAccounts.some((account) => effectiveArchiveMode(mailSettings, account.id) === 'local' || !serverAccountIds.includes(account.id)),
    [archivedScopedAccounts, mailSettings, serverAccountIds],
  )
  const serverArchive = activeMailbox.kind === 'archived'
    && serverFolders.length > 0
    && (activeMailbox.source === 'server' || (activeMailbox.source === undefined && anyScopedServerArchiveAccount))
  if (activeMailbox.kind === 'archived' && activeMailbox.source === 'server' && tree.isSuccess && serverFolders.length === 0) {
    setMailbox({ kind: 'archived', accountId: activeMailbox.accountId, source: 'local' })
    setOpened(null)
    setThreadSession(null)
    setRestoreScroll(0)
  }
  if (activeMailbox.kind === 'archived' && activeMailbox.source === 'local' && tree.isSuccess && serverFolders.length > 0 && localArchivedTotal === 0 && !anyScopedLocalArchiveAccount) {
    setMailbox({ kind: 'archived', accountId: activeMailbox.accountId, source: 'server' })
    setOpened(null)
    setThreadSession(null)
    setRestoreScroll(0)
  }
  const serverArchiveUsesAllMail = serverArchive && serverFolders.some((folder) => Boolean(folder.allMail))
  const folderRole = activeMailbox.kind === 'unified'
    ? activeMailbox.role
    : serverArchive
      ? (serverArchiveUsesAllMail ? null : 'archive')
      : (archivedView || setAsideView)
        ? 'inbox'
        : null
  const explicitLocalFolder = activeMailbox.kind === 'folder' && activeMailbox.folder.origin === 'local'
  const focusedRemoteFolderId = activeMailbox.kind === 'folder'
    && activeMailbox.folder.origin === 'remote'
    && activeMailbox.folder.selectable
    ? activeMailbox.folder.id
    : null
  const lastFocusedRemoteFolderRef = useRef<string | null>(null)
  useEffect(() => {
    if (focusedRemoteFolderId === lastFocusedRemoteFolderRef.current) return
    lastFocusedRemoteFolderRef.current = focusedRemoteFolderId
    void client.focusSyncFolder(focusedRemoteFolderId).catch(() => {})
  }, [client, focusedRemoteFolderId])
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | null = null
    const handleOnline = () => {
      if (timer !== null) clearTimeout(timer)
      timer = setTimeout(() => {
        timer = null
        void client.notifyNetworkOnline().catch(() => {})
      }, 1500)
    }
    window.addEventListener('online', handleOnline)
    return () => {
      window.removeEventListener('online', handleOnline)
      if (timer !== null) clearTimeout(timer)
    }
  }, [client])
  const workspaceAccountIds = explicitLocalFolder ? null : profileAccountIds
  const openMode = settingsQuery.data?.settings.compose.openMode ?? 'window'
  const inlineSurface = inline.current?.surface === 'inline'
  const floatingShown = inline.current?.surface === 'floating'
  const inlineShown = inlineSurface && !nowPage && mailbox.kind !== 'contacts'
  const underlyingSourceIdentity = JSON.stringify([
    activeProfileId,
    serverArchive ? serverFolders.map(({ id }) => id).sort() : null,
    accounts.filter(({ id }) => (workspaceAccountIds === null || workspaceAccountIds.includes(id)) && (!selectedAccountId || id === selectedAccountId))
      .map((account) => [account.id, account.mailboxSourceId]).sort(),
  ])
  const globalSourceIdentity = JSON.stringify([
    activeProfileId,
    null,
    accounts.filter(({ id }) => profileAccountIds === null || profileAccountIds.includes(id))
      .map((account) => [account.id, account.mailboxSourceId]).sort(),
  ])
  const sourceIdentity = globalSearchActive ? globalSourceIdentity : underlyingSourceIdentity
  // A cached archive may replace another without passing through a loading state.
  // Keep the header mounted when switching sources, but discard the previous row UI
  // and ignore any sender lookup that was started from it.
  const archiveScope = archivedView ? JSON.stringify([sourceIdentity, selectedAccountId]) : undefined
  useLayoutEffect(() => {
    contactOpenSeq.current += 1
    if (archiveScope) liveScroll.current = 0
  }, [archiveScope])
  const currentSyncStates = Object.fromEntries(accounts.flatMap((account) => {
    const state = syncStates[account.id]
    return state?.mailboxSourceId === account.mailboxSourceId ? [[account.id, state]] : []
  }))
  // Suggestions count synced Sent rows. A role change can add or remove a whole folder.
  const sentRevision = JSON.stringify(folders.filter((folder) => folder.role === 'sent' && folder.selectable).map((folder) => {
    const sync = currentSyncStates[folder.accountId]
    return [folder.id, sync?.mailboxSourceId, sync?.generation, sync?.folders.find((row) => row.folderId === folder.id)?.dataRevision ?? 0]
  }).sort())
  useEffect(() => {
    void queryClient.invalidateQueries({ queryKey: identityKeys.suggestions() })
  }, [queryClient, sentRevision])
  const rawSentView = mailView && (folderRole === 'sent' || (activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'sent'))
  const sentView = !globalSearchActive && rawSentView
  const rawTrashView = mailView && (folderRole === 'trash' || (activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'trash'))
  const trashView = !globalSearchActive && rawTrashView
  const rawJunkView = mailView && (folderRole === 'junk' || (activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'junk'))
  const junkView = !globalSearchActive && rawJunkView
  // Local folders have no server to sync; their empty state says so instead.
  const localFolderRole = !globalSearchActive && activeMailbox.kind === 'folder' && activeMailbox.folder.origin === 'local'
    ? activeMailbox.folder.role === 'trash' ? 'trash' as const : 'other' as const
    : undefined
  const contactView = mailView ? contact : null
  const isolatedMailbox = Boolean(
    blockedView
    || (activeProfile && explicitLocalFolder)
    || folderRole === 'junk'
    || folderRole === 'trash'
    || (activeMailbox.kind === 'folder' && (activeMailbox.folder.role === 'junk' || activeMailbox.folder.role === 'trash')),
  )
  const preferCurrentSearchScope = Boolean(contactView || isolatedMailbox)
  const baseInboxView = mailView && !archivedView && !snoozedView && !setAsideView && !starredView && !blockedView && !tagView
    && (activeMailbox.kind === 'unified' ? activeMailbox.role === 'inbox' : activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'inbox')
  const inboxView = baseInboxView && !contactView
  const customFolder = activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'other'
  const groupSenders = (inboxView || (customFolder && !contactView)) && !hasActiveSearch
  const subjectView = Boolean(contactView?.subject)
  const inboxList = inboxView || (baseInboxView && subjectView)
  const activeCategoryView = baseInboxView ? categoryView : null
  const showingCategoryList = inboxList ? categoryView : null
  const inboxViewSetting = settingsQuery.data?.settings.mail.inboxView ?? 'focused'
  const focusedInboxSetting = inboxViewSetting === 'focused'
  const splitInboxSetting = inboxViewSetting === 'split'
  const prevFocusedInboxRef = useRef(focusedInboxSetting)
  useEffect(() => {
    if (prevFocusedInboxRef.current && !focusedInboxSetting) {
      setCategoryView(null)
    }
    prevFocusedInboxRef.current = focusedInboxSetting
  }, [focusedInboxSetting])
  const scopedFolders = globalSearchActive
    ? profileFolders.filter((folder) => folder.selectable && !folder.onDemandSync && !STARRED_EXCLUDED_ROLES.includes(folder.role))
    : serverArchive && !contactView ? serverFolders : (explicitLocalFolder ? folders : profileFolders).filter((folder) => folder.selectable && (folderId ? folder.id === folderId : !folder.onDemandSync && (contactView
      ? !CONTACT_EXCLUDED_ROLES.includes(folder.role) && (!contactView.accountId || folder.accountId === contactView.accountId)
      : unreadView ? !UNCOUNTED_ROLES.has(folder.role) && (!selectedAccountId || folder.accountId === selectedAccountId)
        : (starredView || blockedView) ? !STARRED_EXCLUDED_ROLES.includes(folder.role) && (!selectedAccountId || folder.accountId === selectedAccountId)
          : tagView ? !STARRED_EXCLUDED_ROLES.includes(folder.role)
            : folder.role === folderRole && (!(archivedView || snoozedView || setAsideView) || !selectedAccountId || folder.accountId === selectedAccountId))))
  const scopeRevision = JSON.stringify(scopedFolders.map((folder) => [
    folder.id,
    accounts.find((account) => account.id === folder.accountId)?.mailboxSourceId,
    currentSyncStates[folder.accountId]?.generation ?? 0,
    currentSyncStates[folder.accountId]?.folders.find((state) => state.folderId === folder.id)?.dataRevision ?? 0,
  ]).sort())
  const { receivedAfter, receivedBefore } = resolveDateSearch(search.date, now, weekStartsOn)
  const effectiveFilter: ListFilter = globalSearchActive
    ? filter
    : ((unreadView && filter === 'unread') || ((blockedView || rawSentView || tagView || showingCategoryList) && filter === 'priority'))
      ? 'all'
      : filter
  const underlyingPriorityFilter = effectiveFilter === 'priority' && !blockedView && !rawSentView && !tagView && !showingCategoryList
  const globalPriorityFilter = effectiveFilter === 'priority'
  const listPriorityFilter = globalSearchActive ? globalPriorityFilter : underlyingPriorityFilter
  const focusedInboxActive = inboxList && !showingCategoryList && focusedInboxSetting && !hasActiveSearch && !listPriorityFilter
  const splitInboxActive = inboxView && !showingCategoryList && splitInboxSetting && !hasActiveSearch && !listPriorityFilter
  const splitInboxScopeActive = inboxList && !showingCategoryList && splitInboxSetting && !hasActiveSearch && !listPriorityFilter
  const activeSearchCategory = search.category ?? null
  const contactViewAddresses = useMemo(() => {
    if (!contactView || contactView.senderName || contactView.subject || contactView.folderGroup) return null
    const lower = contactView.address.trim().toLowerCase()
    const saved = (contactsQuery.data ?? []).find((contact) => contact.emails.some((email) => email.address.trim().toLowerCase() === lower))
    const addresses = saved ? saved.emails.map((email) => email.address) : [contactView.address]
    const unique = [...new Set(addresses.map((item) => item.trim().toLowerCase()).filter(Boolean))]
    return unique.slice(0, 32)
  }, [contactView, contactsQuery.data])
  const groupConversations = conversationMode === 'listAndReader'
  const autoGroupSenders = settingsQuery.data?.settings.mail.autoGroupSenders ?? false
  const resurfaceOverdueWatchInInbox = settingsQuery.data?.settings.mail.resurfaceOverdueWatchInInbox ?? true
  const underlyingListQuery = useMemo(() => contactView && !contactView.subject && !contactView.folderGroup ? (
    contactView.senderName
      ? emailQuery({
          fromAddress: contactView.address,
          fromSenderName: contactView.senderName,
          accountIds: narrowAccountIds(workspaceAccountIds, contactView.accountId),
          archive: 'include',
          snooze: 'include',
          setAside: 'include',
          blocked: 'include',
          excludeFolderRoles: CONTACT_EXCLUDED_ROLES,
          unread: effectiveFilter === 'unread' || searchUnread ? true : null,
          starred: searchStarred ? true : null,
          hasAttachment: searchHasAttachment,
          ...(underlyingPriorityFilter ? { priority: true } : {}),
          text: queryText || null,
          ...searchFieldParams,
          receivedAfter,
          receivedBefore,
          groupConversations,
          limit: PAGE_SIZE,
        })
      : emailQuery({
          correspondentAddresses: contactViewAddresses ?? [contactView.address],
          accountIds: narrowAccountIds(workspaceAccountIds, contactView.accountId),
          archive: 'include',
          snooze: 'include',
          setAside: 'include',
          blocked: 'include',
          excludeFolderRoles: CONTACT_EXCLUDED_ROLES,
          unread: effectiveFilter === 'unread' || searchUnread ? true : null,
          starred: searchStarred ? true : null,
          hasAttachment: searchHasAttachment,
          ...(underlyingPriorityFilter ? { priority: true } : {}),
          text: queryText || null,
          ...searchFieldParams,
          receivedAfter,
          receivedBefore,
          groupConversations,
          limit: PAGE_SIZE,
        })
  ) : blockedView ? emailQuery({
    accountIds: narrowAccountIds(workspaceAccountIds, selectedAccountId),
    archive: 'include',
    snooze: 'include',
    setAside: 'include',
    blocked: 'only',
    excludeFolderRoles: STARRED_EXCLUDED_ROLES,
    unread: effectiveFilter === 'unread' || searchUnread ? true : null,
    starred: searchStarred ? true : null,
    hasAttachment: searchHasAttachment,
    text: queryText || null,
    ...searchFieldParams,
    receivedAfter,
    receivedBefore,
    groupSenders: false,
    limit: PAGE_SIZE,
  }) : tagView ? emailQuery({
    accountIds: workspaceAccountIds,
    tagId: activeTagId,
    ...(activeSearchTagIds ? { tagIds: activeSearchTagIds } : {}),
    archive: 'include',
    snooze: 'include',
    setAside: 'include',
    excludeFolderRoles: STARRED_EXCLUDED_ROLES,
    unread: effectiveFilter === 'unread' || searchUnread ? true : null,
    starred: searchStarred ? true : null,
    hasAttachment: searchHasAttachment,
    text: queryText || null,
    ...searchFieldParams,
    receivedAfter,
    receivedBefore,
    groupSenders: false,
    groupConversations,
    limit: PAGE_SIZE,
  }) : emailQuery({
    folderId,
    folderRole,
    accountIds: serverArchive ? serverAccountIds : narrowAccountIds(workspaceAccountIds, folderId ? null : selectedAccountId),
    ...(serverArchiveUsesAllMail ? { serverArchive: true } : {}),
    // All Unread keeps the same folder and visibility rules even during search.
    ...(unreadView ? {
      excludeFolderRoles: [...UNCOUNTED_ROLES], archive: 'exclude', snooze: 'exclude', setAside: 'exclude', blocked: 'exclude',
    } : {
      archive: archivedView && !serverArchive ? 'only' : (starredView || hasActiveSearch) ? 'include' : null,
      ...(snoozedView ? { reminderFilter } : (starredView || hasActiveSearch) ? { snooze: 'include' as const } : {}),
      ...(setAsideView ? { setAside: 'only' as const } : (starredView || hasActiveSearch) ? { setAside: 'include' as const } : {}),
      ...(inboxView && !showingCategoryList && !hasActiveSearch && effectiveFilter === 'all' && resurfaceOverdueWatchInInbox ? { includeOverdueWatches: true } : {}),
      excludeFolderRoles: starredView ? STARRED_EXCLUDED_ROLES : [],
    }),
    starred: starredView || searchStarred ? true : null,
    unread: unreadView || effectiveFilter === 'unread' || searchUnread ? true : null,
    hasAttachment: searchHasAttachment,
    ...(underlyingPriorityFilter ? { priority: true } : {}),
    text: queryText || null,
    ...searchFieldParams,
    ...(activeSearchTagIds ? { tagIds: activeSearchTagIds } : {}),
    receivedAfter,
    receivedBefore,
    category: activeSearchCategory ?? showingCategoryList ?? (splitInboxScopeActive ? (activeSplitCategoryTab === 'all' ? null : activeSplitCategoryTab) : null),
    focusedInbox: focusedInboxActive,
    groupSenders,
    ...(groupSenders && autoGroupSenders ? { autoGroupSenders: true } : {}),
    groupConversations: !contactView?.subject && groupConversations,
    ...(contactView?.subject || contactView?.folderGroup ? {
      fromAddress: contactView.address,
      fromSenderName: contactView.senderName,
      exactSubject: contactView.subject,
    } : {}),
    limit: PAGE_SIZE,
  }), [contactView, contactViewAddresses, blockedView, tagView, activeTagId, activeSearchTagIds, folderId, folderRole, archivedView, serverArchive, serverArchiveUsesAllMail, serverAccountIds, snoozedView, setAsideView, reminderFilter, unreadView, starredView, inboxView, groupSenders, autoGroupSenders, showingCategoryList, focusedInboxActive, splitInboxScopeActive, activeSplitCategoryTab, activeSearchCategory, resurfaceOverdueWatchInInbox, selectedAccountId, effectiveFilter, underlyingPriorityFilter, queryText, searchFieldParams, searchHasAttachment, searchUnread, searchStarred, hasActiveSearch, receivedAfter, receivedBefore, workspaceAccountIds, groupConversations])
  const globalListQuery = useMemo(() => emailQuery({
    accountIds: profileAccountIds,
    archive: 'include',
    snooze: 'include',
    setAside: 'include',
    blocked: 'exclude',
    excludeFolderRoles: STARRED_EXCLUDED_ROLES,
    unread: effectiveFilter === 'unread' || searchUnread ? true : null,
    starred: searchStarred ? true : null,
    hasAttachment: searchHasAttachment,
    ...(globalPriorityFilter ? { priority: true } : {}),
    category: activeSearchCategory,
    ...(activeSearchTagIds ? { tagIds: activeSearchTagIds } : {}),
    text: queryText || null,
    ...searchFieldParams,
    receivedAfter,
    receivedBefore,
    groupSenders: false,
    limit: PAGE_SIZE,
  }), [profileAccountIds, effectiveFilter, globalPriorityFilter, activeSearchCategory, activeSearchTagIds, queryText, searchFieldParams, searchHasAttachment, searchUnread, searchStarred, receivedAfter, receivedBefore])
  const listQuery = globalSearchActive ? globalListQuery : underlyingListQuery
  const listKey = useMemo(() => mailKeys.emails(sourceIdentity, listQuery), [sourceIdentity, listQuery])
  // Mail opened from the Unread view stays listed, now read, until the view
  // changes (mailbox, filter or search), so rows do not vanish under the reader.
  // The ids ride along with every fetch of this list but are not part of its
  // key: opening a message must not start the list over from its first page.
  const viewKey = hashKey(listKey)
  // Coming back to the same view later starts with nothing kept.
  if (kept.ids.length > 0 && kept.view !== viewKey) setKept({ view: '', ids: NO_IDS })
  useLayoutEffect(() => {
    const pendingId = pendingKeptIdRef.current
    if (!pendingId) return
    pendingKeptIdRef.current = null
    if (!listQuery.unread) return
    setKept((current) => {
      const ids = current.view === viewKey ? current.ids : NO_IDS
      return ids.includes(pendingId) ? current : { view: viewKey, ids: [...ids, pendingId].slice(-MAX_KEPT) }
    })
  }, [listQuery.unread, viewKey])
  const keptIds = kept.view === viewKey ? kept.ids : NO_IDS
  const keptRef = useRef(kept)
  useLayoutEffect(() => { keptRef.current = kept }, [kept])
  const hasKept = keptIds.length > 0
  useEffect(() => {
    if (!hasKept) return
    // Discard the kept rows (and any in-flight refresh carrying them) when leaving the view.
    // Folder count updates can rebuild the query key array without changing the active query's hash.
    return () => {
      const target = {
        queryKey: mailKeys.emailLists(),
        predicate: (query: { queryHash: string }) => query.queryHash === viewKey,
      }
      void queryClient.cancelQueries(target, { silent: true })
      queryClient.removeQueries(target)
    }
  }, [hasKept, viewKey, queryClient])
  const selectQuery = useMemo(() => (keptIds.length > 0 ? { ...listQuery, keepIds: keptIds } : listQuery), [listQuery, keptIds])

  const list = useInfiniteQuery({
    queryKey: listKey,
    queryFn: ({ pageParam }) => client.listEmails({ ...listQuery, keepIds: keptRef.current.view === viewKey ? keptRef.current.ids : NO_IDS, cursor: pageParam }),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.nextCursor,
    enabled: !treeLoading && !settingsQuery.isPending && mailView,
    // Keep the previous rows (dimmed) while the next folder or filter loads, so
    // switching never blanks the list. Rows from another mailbox source (a
    // changed server), another sender (contact view), or a different search
    // query are never carried over so stale rows cannot sit under pointer-events-none
    // while search results load.
    placeholderData: (previous, previousQuery) => {
      const previousListQuery = previousQuery?.queryKey[3] as EmailListQuery | undefined
      const sameCorrespondent = JSON.stringify(previousListQuery?.correspondentAddresses ?? []) === JSON.stringify(listQuery.correspondentAddresses ?? [])
      const sameSearch =
        (previousListQuery?.text ?? null) === (listQuery.text ?? null) &&
        (previousListQuery?.fromQuery ?? null) === (listQuery.fromQuery ?? null) &&
        (previousListQuery?.toQuery ?? null) === (listQuery.toQuery ?? null) &&
        (previousListQuery?.subjectQuery ?? null) === (listQuery.subjectQuery ?? null) &&
        (previousListQuery?.bodyQuery ?? null) === (listQuery.bodyQuery ?? null) &&
        (previousListQuery?.attachmentQuery ?? null) === (listQuery.attachmentQuery ?? null) &&
        (previousListQuery?.hasAttachment ?? null) === (listQuery.hasAttachment ?? null) &&
        (previousListQuery?.receivedAfter ?? null) === (listQuery.receivedAfter ?? null) &&
        (previousListQuery?.receivedBefore ?? null) === (listQuery.receivedBefore ?? null) &&
        JSON.stringify(previousListQuery?.tagIds ?? []) === JSON.stringify(listQuery.tagIds ?? []) &&
        (!hasActiveSearch || (
          (previousListQuery?.unread ?? null) === (listQuery.unread ?? null) &&
          (previousListQuery?.starred ?? null) === (listQuery.starred ?? null) &&
          (previousListQuery?.folderRole ?? null) === (listQuery.folderRole ?? null) &&
          (previousListQuery?.folderId ?? null) === (listQuery.folderId ?? null)
        ))
      return previousQuery?.queryKey[2] === sourceIdentity &&
        sameCorrespondent &&
        sameSearch &&
        previousListQuery?.fromAddress === listQuery.fromAddress &&
        previousListQuery?.fromSenderName === listQuery.fromSenderName &&
        previousListQuery?.exactSubject === listQuery.exactSubject &&
        previousListQuery?.category === listQuery.category &&
        previousListQuery?.focusedInbox === listQuery.focusedInbox &&
        previousListQuery?.tagId === listQuery.tagId ? previous : undefined
    },
  })

  // Only data in this view's folders refreshes it; a refetch reloads every
  // page already shown, so scrolling position and "load more" progress survive.
  // Tracking the last seen revision per viewKey also catches sync updates that
  // landed while this view (e.g. a category sub-view or base Inbox) was inactive.
  useLayoutEffect(() => {
    if (!mailView || treeLoading) return
    const previous = listedRevisions.current.get(viewKey)
    listedRevisions.current.set(viewKey, scopeRevision)
    if (previous !== undefined && previous !== scopeRevision) {
      const target = { queryKey: listKey, exact: true }
      // A live SSE update can overtake the first page requested on open.
      // Invalidation alone would reuse that pending read until it has data.
      if (transport === 'http' && queryClient.getQueryData(listKey) === undefined) {
        void queryClient.cancelQueries(target)
      }
      void queryClient.invalidateQueries(target)
    }
  }, [queryClient, listKey, viewKey, scopeRevision, mailView, treeLoading])

  // Background refresh failures keep already-loaded rows visible; report each
  // distinct error occurrence once with a non-blocking retry toast and log.
  const treeRefetchToken = tree.isRefetchError ? `${tree.errorUpdatedAt}:${tree.errorUpdateCount}` : null
  const listRefetchActive = mailView && list.isRefetchError && !list.isFetchNextPageError && !list.isFetchPreviousPageError
  const listRefetchToken = listRefetchActive ? `${list.errorUpdatedAt}:${list.errorUpdateCount}` : null
  const mailRefetchToastId = useRef<string | null>(null)
  const reportedTreeRefetch = useRef<string | null>(null)
  const retryMailRefetchRef = useRef<() => void>(() => undefined)
  const treeRefetch = tree.refetch
  const listRefetch = list.refetch
  const treeIsRefetchError = tree.isRefetchError
  useEffect(() => {
    retryMailRefetchRef.current = () => {
      if (treeIsRefetchError) void treeRefetch()
      if (listRefetchActive) void listRefetch()
    }
  }, [treeIsRefetchError, listRefetchActive, treeRefetch, listRefetch])
  const notifyMailRefetchError = useEffectEvent((preferList: boolean) => {
    reportFailureTo(client)('app')
    if (mailRefetchToastId.current) toast.close(mailRefetchToastId.current)
    const cause = preferList ? list.error : tree.error
    mailRefetchToastId.current = toast.error(t('mail:loadMailFailed'), {
      description: errorText(cause),
      action: { label: t('mail:retry'), onClick: () => retryMailRefetchRef.current() },
    })
  })
  useEffect(() => {
    if (!treeRefetchToken && !listRefetchToken) {
      if (mailRefetchToastId.current) {
        toast.close(mailRefetchToastId.current)
        mailRefetchToastId.current = null
      }
      return
    }
    const treeIsNew = Boolean(treeRefetchToken && reportedTreeRefetch.current !== treeRefetchToken)
    const listIsNew = Boolean(listRefetchToken && reportedListRefetch.current.get(viewKey) !== listRefetchToken)
    if (!treeIsNew && !listIsNew) return
    if (treeIsNew && treeRefetchToken) reportedTreeRefetch.current = treeRefetchToken
    if (listIsNew && listRefetchToken) reportedListRefetch.current.set(viewKey, listRefetchToken)
    notifyMailRefetchError(listIsNew)
  }, [treeRefetchToken, listRefetchToken, viewKey])
  useEffect(() => () => {
    if (mailRefetchToastId.current) {
      toast.close(mailRefetchToastId.current)
      mailRefetchToastId.current = null
    }
  }, [])
  useRefetchErrorNotice(client, activeMailbox.kind === 'drafts', drafts, 'composer:list.draftsFailed')
  useRefetchErrorNotice(client, activeMailbox.kind === 'outbox', outbox, 'composer:list.outboxFailed')

  const pages = list.data?.pages
  const emails = useMemo(
    () => [...new Map((pages ?? []).flatMap((page) => page.items).map((email) => [email.id, email])).values()],
    [pages],
  )
  const scope = JSON.stringify([activeMailbox.kind, listKey])
  const failure = clientFailure(list.error)
  const groupingChanged = Boolean(pages?.length && !list.isPlaceholderData && failure.code === 'validation' && failure.field === 'cursorGrouping')
  // Keep the invalidation on the cached page. Preview and flag patches can
  // clear the query error without supplying a new first page, even offscreen.
  const first = pages?.[0]
  const suspended = groupingChanged || Boolean(first && 'regrouping' in first && first.regrouping)
  const selection = useListSelection(emails, scope, suspended)
  const captureTargets = useMailTargets(scope, suspended, emails, selection.items)
  const regroupedView = useRef<string | null>(null)
  useLayoutEffect(() => {
    if (regroupedView.current !== scope || (list.isSuccess && (pages?.length ?? 0) > 1)) {
      regroupedView.current = null
    }
    if (!groupingChanged || list.isFetching || !first) return
    // Only a network read can replace this page. Never append to it, even
    // after the automatic retry has already been spent.
    queryClient.setQueryData(listKey, { pages: [{ ...first, regrouping: true }], pageParams: [null] })
    if (!regroupedView.current) {
      regroupedView.current = scope
      void listRefetch()
    }
  }, [first, groupingChanged, list.isFetching, list.isSuccess, listKey, listRefetch, pages, queryClient, scope])
  const selecting = mailView && selection.active
  const listedDrafts = selectedAccountId ? visibleDrafts?.filter((draft) => draft.accountId === selectedAccountId) : visibleDrafts
  const listedOutbox = selectedAccountId ? visibleOutbox?.filter((item) => item.accountId === selectedAccountId) : visibleOutbox
  const draftSelectionScope = JSON.stringify([activeMailbox.kind === 'drafts' ? 'drafts' : 'other', activeProfileId, selectedAccountId])
  const outboxSelectionScope = JSON.stringify([activeMailbox.kind === 'outbox' ? 'outbox' : 'other', activeProfileId, selectedAccountId])
  const draftSelection = useItemSelection(listedDrafts ?? [], draftSelectionScope)
  const outboxSelection = useItemSelection(listedOutbox ?? [], outboxSelectionScope)
  const draftSelecting = activeMailbox.kind === 'drafts' && draftSelection.active
  const outboxSelecting = activeMailbox.kind === 'outbox' && outboxSelection.active
  const anySelecting = selecting || draftSelecting || outboxSelecting || (subscriptionsView && subscriptionSelecting)
  const exitSelection = selection.exit
  const exitDraftSelection = draftSelection.exit
  const exitOutboxSelection = outboxSelection.exit
  const exitAnySelection = useCallback(() => {
    exitSelection()
    exitDraftSelection()
    exitOutboxSelection()
    subscriptionManagerRef.current?.clearSelection()
    setSubscriptionSelecting(false)
  }, [exitSelection, exitDraftSelection, exitOutboxSelection])
  useEffect(() => {
    exitAnySelectionRef.current = exitAnySelection
  }, [exitAnySelection])
  const openedInProfile = !openedState || workspaceAccountIds === null || workspaceAccountIds.includes(openedState.accountId)
  const body = useEmailBody(client, openedInProfile ? openedState : null, accounts, currentSyncStates)
  // What must close the reader: the message is gone for good (deleted, or moved out
  // of sight by the server), or its account was replaced. Neither is a list change.
  // Being closed is derived, not stored, so there is nothing to keep in step.
  const accountsKnown = !treeLoading && !tree.isError
  const source = (accountId: string) => accounts.find((account) => account.id === accountId)?.mailboxSourceId ?? null
  const closedByAccount = !openedInProfile || Boolean(
    openedState && accountsKnown && source(openedState.accountId) !== openedState.source,
  )
  const conversation = useQuery({
    queryKey: mailKeys.conversation(anchorId ?? ''),
    queryFn: () => client.getConversation(anchorId!),
    enabled: Boolean(anchorId && openedState && !closedByAccount),
  })
  const rawThreadPage = openedState && !closedByAccount && conversation.data && anchorId ? conversation.data : null
  const activeNotFound = Boolean(
    openedState && body.detail.isError && clientFailureCode(body.detail.error) === 'notFound',
  )
  const hasOtherInThread = Boolean(
    rawThreadPage && openedState && rawThreadPage.messages.some((message) => message.id !== openedState.id),
  )
  const closedByLoss = Boolean(activeNotFound && !hasOtherInThread)
  const opened = openedState && !closedByAccount && !closedByLoss ? openedState : null
  // A view across accounts with no fixed sender: write from the open message's account.
  // With no message open, `null` lets the core pick the account last sent from.
  const fixedSender = settingsQuery.data?.settings.compose.defaultAccountId
  // A receive-only default (a POP3 account without SMTP) sends no mail; treat it as automatic.
  const automaticSender = settingsQuery.isSuccess && !accounts.some((account) => account.id === fixedSender && canSend(account))
  const senderAccounts = activeProfile ? profileAccounts.filter(canSend) : []
  const composeAccountId = activeProfile
    ? profileSender(senderAccounts, [selectedAccountId, activeProfile.defaultSenderAccountId, mailView ? opened?.accountId : null, fixedSender])
    : selectedAccountId ?? (automaticSender && mailView ? opened?.accountId ?? null : null)
  const chooseSender = useCallback((intent?: OpenIntent) => setSenderChoice({ intent }), [])
  const compose = useComposeActions(client, accounts, composeAccountId, {
    mode: openMode, inline, onChooseSender: activeProfile ? chooseSender : undefined, accountsLoaded: accountsKnown,
  })
  useEffect(() => { composeActions.current = compose })
  const listHidden = singlePane && Boolean(opened || inlineShown)
  const readerHidden = singlePane ? !listHidden : readerCollapsed
  const singleMessage = singlePane && opened && !inlineShown ? anchorId ?? opened.id : null
  useLayoutEffect(() => {
    const previous = lastSingleMessage.current
    lastSingleMessage.current = singleMessage
    if (singleMessage && !previous) {
      if (!document.activeElement?.closest('[role="dialog"], [role="alertdialog"], [role="menu"]')) {
        backButton.current?.focus({ preventScroll: true })
      }
    } else if (previous && singlePane && !listHidden) {
      const list = listElement.current
      const row = Array.from(list?.querySelectorAll<HTMLButtonElement>('[data-email-id]') ?? [])
        .find((button) => button.dataset.emailId === previous)
      const target = row ?? list
      target?.focus({ preventScroll: true })
    }
  }, [listHidden, singleMessage, singlePane])
  // Translation, the AI summary and verification codes run in `ReaderAddonSources`, each under its own
  // boundary; the palette, list, Now page and reader read them through `ReaderAddons`.
  const addons = useReaderAddonSlots()
  const openTranslationSettings = useCallback(() => setSettings({ section: 'translation' }), [])
  // The list highlights whichever row represents the opened message (directly or inside a collapsed thread).
  const highlighted = opened
    ? emails.find((email) => email.id === opened.id || email.threadGroup?.members.some((member) => member.id === opened.id))?.id
      ?? (anchorId
        ? emails.find((email) => email.id === anchorId || email.threadGroup?.members.some((member) => member.id === anchorId))?.id ?? null
        : null)
    : null
  const threadPage = opened && rawThreadPage ? rawThreadPage : null
  const threadPosition = threadPage?.messages.find((message) => message.id === opened?.id)
  // One-message threads and loading or failed lookups keep the single-message view;
  // local Sent replies linked to a conversation participate directly in conversation view.
  const threaded = Boolean(threadPage && threadPage.messages.length >= 2 && threadPosition)
  const conversationPending = Boolean(anchorId && opened && !closedByAccount && conversation.isPending)
  const openedFallbackSummary = useMemo(() => {
    if (!opened) return null
    if (body.email?.summary.id === opened.id) return body.email.summary
    return emails.find((item) => item.id === opened.id)
      ?? rawThreadPage?.messages.find((item) => item.id === opened.id)
      ?? null
  }, [body.email?.summary, emails, opened, rawThreadPage?.messages])
  const { setFlag, setFlags } = useMessageFlags(client)
  useMailStateChanges(client)
  useEmailPreviews(client)
  const requestPreviews = useCallback((ids: string[]) => { void client.requestPreviews(ids).catch(() => undefined) }, [client])
  const warmBody = useCallback((id: string) => { void client.warmBodySession(id).catch(() => undefined) }, [client])
  const prefetchEmail = usePrefetchEmail(client, accounts, currentSyncStates)
  // The mail is "opened" once its detail is on screen; a mail the user only
  // moved past stays unread.
  useMarkOpenedAsRead(
    opened ? body.email?.summary : null,
    // The reader shows the selection summary instead while picking messages,
    // and stays hidden when collapsed or outside mail views in split mode.
    Boolean(mailView && !readerHidden && !opened?.previewOnly && opened && body.email && !body.detail.isPending && !selecting && !inlineShown),
    (email, flag, wanted) => void setFlag(email, flag, wanted),
    autoMarkAsReadDelayMs,
    autoMarkAsRead,
  )

  // A clicked notification: one message opens in the reader (wherever the list
  // is), several show that account's inbox. Reads the latest tree through a ref
  // so the subscription does not restart on every tree change.
  const latestTree = useRef({ accounts, folders })
  useLayoutEffect(() => { latestTree.current = { accounts, folders } }, [accounts, folders])
  const [removeError, setRemoveError] = useState<{ emailId: string; message: string } | null>(null)
  if (removeError && opened?.id !== removeError.emailId) setRemoveError(null)
  const scopedRemoveError = opened && removeError?.emailId === opened.id ? removeError.message : null
  const readerActiveBody = useMemo(() => ({
    email: body.email,
    loading: body.detail.isPending,
    error: body.detail.isError ? (activeNotFound ? null : errorText(body.detail.error)) : scopedRemoveError,
    downloading: body.pending,
    refetching: body.refetching,
    reloadVersion: body.reloadVersion,
    onDownload: body.download,
    onRefetch: body.refetch,
    onRetryDetail: () => { void body.detail.refetch() },
  }), [activeNotFound, body.detail, body.download, body.email, body.pending, body.refetch, body.refetching, body.reloadVersion, scopedRemoveError])
  // A message that left the view lets go of the reader. When a keyboard shortcut
  // archived or deleted the opened message, its neighbour in the list opens instead.
  const advanceAfter = useRef<{ id: string; next: EmailSummary | null } | null>(null)
  const openedRef = useRef(openedState)
  useLayoutEffect(() => { openedRef.current = openedState }, [openedState])
  const readerHiddenRef = useRef(readerHidden)
  useLayoutEffect(() => { readerHiddenRef.current = readerHidden }, [readerHidden])
  const openedSummaryRef = useRef<EmailSummary | null>(null)
  useLayoutEffect(() => {
    openedSummaryRef.current = openedState
      ? (body.email?.summary ?? emails.find((item) => item.id === openedState.id) ?? null)
      : null
  }, [body.email?.summary, emails, openedState])
  const threadStateRef = useRef({ threadPage: rawThreadPage, threadSession, threaded, threadMode, threadOrder, accounts })
  const threadAnchorRef = useRef<string | null>(threadSession?.anchorId ?? null)
  const leavingConversationRef = useRef<{ sessionId: number; targetIds: ReadonlySet<string>; next: EmailSummary | null } | null>(null)
  useLayoutEffect(() => {
    threadStateRef.current = { threadPage: rawThreadPage, threadSession, threaded, threadMode, threadOrder, accounts }
    threadAnchorRef.current = threadSession?.anchorId ?? null
  }, [rawThreadPage, threadSession, threaded, threadMode, threadOrder, accounts])
  const openRef = useRef<(
    email: OpenedEmail,
    swipeAction?: SwipeReaderAction,
    options?: { preferEntry?: boolean; keepContextAnchor?: boolean; previewOnly?: boolean; skipKeepListed?: boolean },
  ) => void>(() => undefined)
  const [reveal, setReveal] = useState<RevealRequest | null>(null)
  const letGo = useCallback((email: { id: string }) => {
    navigationHistory.pruneEmail(email.id)
    const {
      threadPage: currentPage,
      threadSession: currentSession,
      threaded: isThreaded,
      threadMode: currentMode,
      threadOrder: currentOrder,
      accounts: currentAccounts,
    } = threadStateRef.current
    const leaving = leavingConversationRef.current
    if (leaving && currentSession && leaving.sessionId === currentSession.sessionId && leaving.targetIds.has(email.id)) {
      return
    }
    const effectiveAnchorId = threadAnchorRef.current ?? currentSession?.anchorId ?? null
    const effectivePage = (effectiveAnchorId
      ? queryClient.getQueryData<ConversationPage>(mailKeys.conversation(effectiveAnchorId))
      : undefined) ?? currentPage
    const inThread = Boolean(effectivePage?.messages.some((message) => message.id === email.id))
    const isOpened = openedRef.current?.id === email.id
    const follow = advanceAfter.current?.id === email.id ? advanceAfter.current : null
    if (!inThread && !isOpened && !follow) return
    // When a background sync deletes the active card, the conversation query may
    // refresh and drop that ID BEFORE the active card's detail reports `notFound`.
    // Still migrate focus to a surviving sibling instead of closing the thread.
    const backgroundLossOfActive = lostInSession.current.has(email.id) && isOpened
    if (currentMode === 'thread' && effectivePage && currentSession && ((isThreaded && inThread) || backgroundLossOfActive)) {
      const remaining = effectivePage.messages.filter(
        (message) => message.id !== email.id && !lostInSession.current.has(message.id),
      )
      if (remaining.length > 0) {
        if (advanceAfter.current?.id === email.id) advanceAfter.current = null
        // Focus the card that follows the removed one in the reader, whichever end is newest.
        const neighbor = neighborAfterRemoval(
          effectivePage.messages,
          email.id,
          (messageId) => lostInSession.current.has(messageId),
          currentOrder,
        )
        if (!neighbor) return
        const nextPage = { ...effectivePage, messages: remaining }
        if (effectiveAnchorId === email.id) {
          // Migrate conversation anchor to a surviving sibling without changing sessionId.
          threadAnchorRef.current = neighbor.id
          queryClient.setQueryData(mailKeys.conversation(neighbor.id), nextPage)
          // The lost anchor could not say what its conversation holds now, such as the
          // message that replaced it. Ask again from one that is still there.
          if (backgroundLossOfActive) void queryClient.invalidateQueries({ queryKey: mailKeys.conversation(neighbor.id) })
          setThreadSession((current) => current && current.sessionId === currentSession.sessionId
            ? { ...current, anchorId: neighbor.id }
            : current)
        } else if (effectiveAnchorId) {
          queryClient.setQueryData(mailKeys.conversation(effectiveAnchorId), nextPage)
        }
        if (isOpened) {
          const nextSource = currentAccounts.find((account) => account.id === neighbor.accountId)?.mailboxSourceId ?? null
          const nextOpened: OpenedState = {
            id: neighbor.id,
            accountId: neighbor.accountId,
            source: nextSource,
            ...(openedRef.current?.previewOnly ? { previewOnly: true } : {}),
          }
          openedRef.current = nextOpened
          setContextAnchorStack([])
          setOpened(nextOpened)
        }
        return
      }
    }
    if (follow) advanceAfter.current = null
    if (follow?.next && isOpened) openRef.current(follow.next)
    else {
      if (isOpened) {
        openedRef.current = null
        setContextAnchorStack([])
        threadAnchorRef.current = null
        setThreadSession(null)
      }
      setOpened((current) => current?.id === email.id ? null : current)
    }
  }, [navigationHistory, queryClient])
  // Runs a conversation-level triage action: while the batch settles, suppresses
  // single-card `letGo` migration so a protected Sent copy cannot keep the
  // deleted/archived/moved conversation open; closes or advances once all targets succeed,
  // or falls back to sibling migration if only part of the batch succeeded.
  const runConversationExitAction = useCallback((
    targets: readonly { id: string }[],
    next: EmailSummary | null,
    dispatch: (settle: BatchSettle) => void,
  ) => {
    const currentSession = threadStateRef.current.threadSession
    const currentPage = threadStateRef.current.threadPage
    const targetIdSet = new Set(targets.map((item) => item.id))
    const affectsOpenConversation = Boolean(
      currentSession
      && (
        (currentPage && currentPage.messages.some((message) => targetIdSet.has(message.id)))
        || (openedRef.current && targetIdSet.has(openedRef.current.id))
      ),
    )
    const guard = affectsOpenConversation && currentSession
      ? { sessionId: currentSession.sessionId, targetIds: targetIdSet, next }
      : null
    if (guard) leavingConversationRef.current = guard
    dispatch(({ done }) => {
      if (guard && leavingConversationRef.current === guard) {
        leavingConversationRef.current = null
      }
      if (!guard || done.length === 0) return
      const liveSession = threadStateRef.current.threadSession
      if (!liveSession || liveSession.sessionId !== guard.sessionId) return
      const doneSet = new Set(done)
      const allDone = targets.length > 0 && targets.every((item) => doneSet.has(item.id))
      if (allDone) {
        for (const id of done) navigationHistory.pruneEmail(id)
        navigationHistory.pruneEmail(liveSession.anchorId)
        if (openedRef.current) navigationHistory.pruneEmail(openedRef.current.id)
        if (guard.next) {
          openRef.current(guard.next)
          setReveal((previous) => ({ id: guard.next!.id, seq: (previous?.seq ?? 0) + 1 }))
        } else {
          openedRef.current = null
          setContextAnchorStack([])
          setOpened(null)
          setThreadSession(null)
          threadAnchorRef.current = null
        }
      } else {
        for (const id of done) letGo({ id })
      }
    })
  }, [letGo, navigationHistory])
  useEffect(() => { forgetUserRemovals(client) }, [client, threadSession?.sessionId])
  // The message the reader last had on screen. It stays on record while that message is
  // read again, under a new key if its sync worker restarted, and once that finds it gone.
  const lastShown = useRef<EmailSummary | null>(null)
  const readerShowsMail = mailView && !readerHidden && !selecting && !inlineShown
  useLayoutEffect(() => {
    if (activeNotFound) return
    if (!opened || !readerShowsMail) lastShown.current = null
    else if (body.email) lastShown.current = body.email.summary
    else if (lastShown.current?.id !== opened.id) lastShown.current = null
  }, [activeNotFound, body.email, opened, readerShowsMail])
  const lossNoticeId = useRef<string | null>(null)
  // Says why a message left the screen, unless the user took it away or it was only
  // the local copy of sent mail. Losing several in a row still shows one notice.
  const explainLoss = useCallback((id: string) => {
    const lost = lastShown.current
    if (lost?.id !== id || lost.localOnly || removedByUser(client, lost)) return
    if (lossNoticeId.current) toast.close(lossNoticeId.current)
    lossNoticeId.current = toast.info(t('mail:openMessageGone'), {
      description: t('mail:openMessageGoneHint'), timeout: 9000,
    })
  }, [client])
  // Handle background disappearance (notFound) of the active card safely inside an
  // effect instead of during render, recording lost IDs to prevent A <-> B loops.
  const activeIdForLoss = activeNotFound && openedState ? openedState.id : null
  useEffect(() => {
    if (!activeIdForLoss) return
    lostInSession.current.add(activeIdForLoss)
    let cancelled = false
    queueMicrotask(() => {
      if (cancelled) return
      explainLoss(activeIdForLoss)
      letGo({ id: activeIdForLoss })
    })
    return () => { cancelled = true }
  }, [activeIdForLoss, explainLoss, letGo])
  // A conversation is asked for by the message it was opened from. Once that one is gone
  // while another is being read, ask by the one being read: otherwise the lost card would
  // stay, and what arrives later would never show up.
  const lostAnchorId = openedState && anchorId !== openedState.id
    && conversation.isError && clientFailureCode(conversation.error) === 'notFound' ? anchorId : null
  useEffect(() => {
    const reading = openedRef.current
    if (!lostAnchorId || !reading) return
    navigationHistory.pruneEmail(lostAnchorId)
    const page = queryClient.getQueryData<ConversationPage>(mailKeys.conversation(lostAnchorId))
    if (page) {
      queryClient.setQueryData(mailKeys.conversation(reading.id), {
        ...page, messages: page.messages.filter((message) => message.id !== lostAnchorId),
      })
    }
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversation(reading.id) })
    threadAnchorRef.current = reading.id
    setThreadSession((current) => current?.anchorId === lostAnchorId ? { ...current, anchorId: reading.id } : current)
  }, [lostAnchorId, navigationHistory, queryClient])
  const removeLocalCopy = useCallback((email: { id: string }, settle?: BatchSettle) => {
    setRemoveError(null)
    client.removeLocalCopy(email.id).then(() => {
      letGo(email)
      settle?.({ done: [email.id], failed: [] })
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    }).catch((error: unknown) => {
      const message = errorText(error)
      const readerCanShowError = openedRef.current?.id === email.id && !readerHiddenRef.current
      if (readerCanShowError) setRemoveError({ emailId: email.id, message })
      else {
        toast.error(t('mail:removeLocalCopyFailed'), { description: message })
      }
      settle?.({ done: [], failed: [email.id] })
    })
  }, [client, letGo, queryClient])
  const [removeLocalChoice, setRemoveLocalChoice] = useState<{ email: EmailSummary; settle?: BatchSettle } | null>(null)
  const [emptyingFolder, setEmptyingFolder] = useState<Folder | null>(null)
  const requestRemoveLocal = useCallback((email: EmailSummary, settle?: BatchSettle) => {
    setRemoveLocalChoice({ email, settle })
  }, [setRemoveLocalChoice])
  const cancelRemoveLocal = useCallback(() => {
    const choice = removeLocalChoice
    setRemoveLocalChoice(null)
    if (choice) choice.settle?.({ done: [], failed: [choice.email.id] })
  }, [removeLocalChoice])
  const confirmRemoveLocal = useCallback(() => {
    const choice = removeLocalChoice
    setRemoveLocalChoice(null)
    if (choice) removeLocalCopy(choice.email, choice.settle)
  }, [removeLocalChoice, removeLocalCopy, setRemoveLocalChoice])
  useCancelStaleTargets(removeLocalChoice, (r) => [r.email.id], captureTargets, cancelRemoveLocal)
  const deleteEmail = useDeleteEmail(client, folders, letGo, captureTargets)
  const moveEmail = useMoveEmail(client, folders, letGo, captureTargets)
  const saveLocal = useSaveToLocal(client, captureTargets)
  const [expandedThreadMessages, setExpandedThreadMessages] = useState<EmailSummary[] | null>(null)
  const { printMessages } = usePrintEmail({
    client,
    securitySettings: settingsQuery.data?.settings.security,
    isSenderBlocked: (email) => Boolean(email.from?.address && senderRules.isBlocked(email.from.address)),
    getActiveTranslation: () => (opened ? { emailId: opened.id, translation: addons.translation.get() ?? undefined } : null),
  })
  const accountsById = useMemo(() => new Map(accounts.map((account) => [account.id, account])), [accounts])
  const [activeMailDrag, setActiveMailDrag] = useState<ActiveMailDrag | null>(null)
  const mailDndValue = useMemo<MailDndContextValue>(() => ({
    hasProvider: true,
    activeMailDrag,
    canDropOnFolder: (targetFolder) => (
      activeMailDrag ? resolveMailDrop(activeMailDrag.items, targetFolder, accountsById, folders) : null
    ),
    canDropOnTarget: (target) => (
      activeMailDrag ? resolveSidebarDrop(activeMailDrag.items, target, accountsById, folders) : null
    ),
  }), [activeMailDrag, accountsById, folders])
  // Export needs the complete original; the marker already says when it is on disk.
  const exportLocal = useCallback(async (emailId: string) => {
    try {
      if (await client.exportLocalMessage(emailId) === 'saved') toast.success(t('mail:exported'))
    } catch (error) {
      toast.error(t('mail:exportFailed'), { description: errorText(error) })
    }
  }, [client])
  // Mail already in the local container moves between its folders; copying it
  // there would only make a duplicate.
  const canSaveToLocal = useCallback((email: Pick<EmailSummary, 'accountId'>) => {
    const account = accounts.find((item) => item.id === email.accountId)
    return Boolean(account && account.authentication.kind !== 'local')
  }, [accounts])
  // Exchange accounts cannot move mail between folders yet; a POP3 or local
  // account moves only between the folders it owns on this device.
  const moveAbilityOf = useCallback((accountId: string): MoveAbility => (
    accountMoveAbility(accounts.find((item) => item.id === accountId))
  ), [accounts])
  const canMoveItems = useCallback((items: MoveItem[]) => canMove(items, folders, moveAbilityOf), [folders, moveAbilityOf])
  const moving: MoveMenu = useMemo(() => ({
    onMove: (email) => moveEmail.choose([email]),
    canMove: (email) => canMoveItems([email]),
    onMoveToInbox: (email) => {
      const inbox = inboxOf(folders, email.accountId)
      if (inbox) void moveEmail.moveTo([email], inbox)
    },
    // Back to the inbox from Trash (or Junk on server-backed accounts).
    // The local container has no inbox, so its Trash only offers "Move to…".
    canMoveToInbox: (email) => canItemRestoreToInbox(email, folders, moveAbilityOf),
    onSaveToLocal: (email) => saveLocal.choose([email.id]),
    canSaveToLocal,
    onExportLocal: (email) => void exportLocal(email.id),
    canExportLocal: (email) => email.offlineState === 'offlineReady'
      || (email.bodyState === 'ready' && email.offlineState !== 'bodyUnavailable'),
  }), [canMoveItems, folders, moveAbilityOf, moveEmail, saveLocal, canSaveToLocal, exportLocal])
  const listRowMoving: MoveMenu = useMemo(() => ({
    onMove: (email) => {
      const members = email.threadGroup && email.threadGroup.members.length > 0 ? email.threadGroup.members : [email]
      const targets = members.filter((member) => !member.localOnly)
      if (targets.length > 0) {
        runConversationExitAction(targets, null, (settle) => moveEmail.choose(targets, settle))
      }
    },
    canMove: (email) => {
      const members = email.threadGroup && email.threadGroup.members.length > 0 ? email.threadGroup.members : [email]
      const targets = members.filter((member) => !member.localOnly)
      return targets.length > 0 && canMoveItems(targets)
    },
    onMoveToInbox: (email) => {
      const members = email.threadGroup && email.threadGroup.members.length > 0 ? email.threadGroup.members : [email]
      const eligible = members.filter((member) => !member.localOnly && canItemRestoreToInbox(member, folders, moveAbilityOf))
      const inbox = inboxOf(folders, email.accountId)
      if (inbox && eligible.length > 0) {
        runConversationExitAction(eligible, null, (settle) => { void moveEmail.moveTo(eligible, inbox, settle) })
      }
    },
    canMoveToInbox: (email) => {
      const members = email.threadGroup && email.threadGroup.members.length > 0 ? email.threadGroup.members : [email]
      return members.some((member) => !member.localOnly && canItemRestoreToInbox(member, folders, moveAbilityOf))
    },
    onSaveToLocal: (email) => {
      const ids = email.threadGroup && email.threadGroup.members.length > 0
        ? email.threadGroup.members.filter((member) => !member.localOnly && canSaveToLocal(member)).map((member) => member.id)
        : (!email.localOnly && canSaveToLocal(email) ? [email.id] : [])
      if (ids.length > 0) saveLocal.choose(ids)
    },
    canSaveToLocal: (email) => email.threadGroup && email.threadGroup.members.length > 0
      ? email.threadGroup.members.some((member) => !member.localOnly && canSaveToLocal(member))
      : (!email.localOnly && canSaveToLocal(email)),
    onExportLocal: moving.onExportLocal,
    canExportLocal: moving.canExportLocal,
  }), [canMoveItems, canSaveToLocal, folders, moveAbilityOf, moveEmail, moving.canExportLocal, moving.onExportLocal, runConversationExitAction, saveLocal])
  const changeArchive = useArchiveEmail(client, letGo)
  const archiveEmail = changeArchive
  const inServerArchiveView = serverArchive && !contactView && !globalSearchActive
  const remoteArchiveFolderView = !contactView && !globalSearchActive
    && activeMailbox.kind === 'folder' && activeMailbox.folder.origin === 'remote' && activeMailbox.folder.role === 'archive'
  const archiveInboxCategory = useArchiveInboxCategory(client)
  const setAsideAction = useSetAsideEmail(client)
  const snoozeAction = useSnoozeEmail(client)
  const watchReplyAction = useWatchReplyEmail(client)
  const markScopeRead = useMarkScopeRead(client)
  const scopeAccountsFor = (scope: Parameters<typeof markScopeRead.requestMarkScopeRead>[0]['scope']) =>
    scope.kind === 'folder' && folders.some((folder) => folder.id === scope.folderId && folder.origin === 'local')
      ? null : profileAccountIds
  const requestScopedMarkRead: typeof markScopeRead.requestMarkScopeRead = (request) => {
    const accountIds = scopeAccountsFor(request.scope)
    markScopeRead.requestMarkScopeRead(accountIds === null ? request : { ...request, accountIds })
  }
  const pendingMark = markScopeRead.pending
  const scopedPendingMark = pendingMark && JSON.stringify(pendingMark.accountIds ?? null) === JSON.stringify(scopeAccountsFor(pendingMark.scope))
    ? pendingMark : null
  const [snoozeDialog, setSnoozeDialog] = useState<{
    emailIds: string[]
    currentUntil: string | null
    isSetAside?: boolean
    initialMode: 'presets' | 'custom'
    onDone?: () => void
  } | null>(null)
  const [watchReplyDialog, setWatchReplyDialog] = useState<{
    emailIds: string[]
    currentUntil: string | null
    isWatching: boolean
    initialMode: 'presets' | 'custom'
  } | null>(null)
  useCancelStaleTargets(snoozeDialog, (r) => r.emailIds, captureTargets, () => setSnoozeDialog(null))
  useCancelStaleTargets(watchReplyDialog, (r) => r.emailIds, captureTargets, () => setWatchReplyDialog(null))
  const handleSnoozeOne = useCallback((email: EmailSummary, until: Date) => {
    void snoozeAction.snooze([email.id], until, {
      onSuccess: () => {
        if (!snoozedView && !globalSearchActive) letGo(email)
      },
    })
  }, [globalSearchActive, letGo, snoozeAction, snoozedView])
  const handleUnsnoozeOne = useCallback((email: EmailSummary) => {
    void snoozeAction.unsnooze([email.id], {
      onSuccess: () => {
        if (snoozedView && !globalSearchActive) letGo(email)
      },
    })
  }, [globalSearchActive, letGo, snoozeAction, snoozedView])
  const handleSetAsideOne = useCallback((email: EmailSummary) => {
    void setAsideAction.setAside([email.id], {
      onSuccess: () => {
        if (!setAsideView && !globalSearchActive) letGo(email)
      },
    })
  }, [globalSearchActive, letGo, setAsideAction, setAsideView])
  const handleUnsetAsideOne = useCallback((email: EmailSummary) => {
    void setAsideAction.unsetAside([email.id], {
      onSuccess: () => {
        if (setAsideView && !globalSearchActive) letGo(email)
      },
    })
  }, [globalSearchActive, letGo, setAsideAction, setAsideView])
  const handleWatchReplyOne = useCallback((email: EmailSummary, until: Date) => {
    void watchReplyAction.watch([email.id], until)
  }, [watchReplyAction])
  const handleUnwatchReplyOne = useCallback((email: EmailSummary) => {
    void watchReplyAction.unwatch([email.id])
  }, [watchReplyAction])
  const handleAcknowledgeReminder = useCallback((email: EmailSummary) => {
    void reminders.dismiss({ emailIds: [email.id] })
  }, [reminders])
  const hideOpened = useCallback((email: { id: string }) => {
    navigationHistory.pruneEmail(email.id)
    const leaving = leavingConversationRef.current
    const currentSession = threadStateRef.current.threadSession
    if (leaving && currentSession && leaving.sessionId === currentSession.sessionId && leaving.targetIds.has(email.id)) {
      return
    }
    if (openedRef.current?.id === email.id) {
      setOpened((current) => current?.id === email.id ? null : current)
    }
  }, [navigationHistory])
  const archiveEmails = useArchiveEmails(client, hideOpened)
  const folderRoleOf = useCallback(
    (email: Pick<EmailSummary, 'folderId'>) => folders.find((folder) => folder.id === email.folderId)?.role,
    [folders],
  )
  const isSentMember = useCallback(
    (email: Pick<EmailSummary, 'folderId' | 'localOnly'>) => Boolean(email.localOnly) || folderRoleOf(email) === 'sent',
    [folderRoleOf],
  )
  const conversationDeletePromptSeq = useRef(0)
  const [pendingConversationDelete, setPendingConversationDelete] = useState<{
    promptKey: number
    multipleConversations: boolean
    primaryTargets: import('@/generated/accounts').SelectedEmail[]
    sentTargets: import('@/generated/accounts').SelectedEmail[]
    next: EmailSummary | null
    nextWithSent: EmailSummary | null
    cancelIds: string[]
    preservedInScopeIds: string[]
    externalSettle?: BatchSettle
  } | null>(null)
  const toSelectedEmail = useCallback((
    item: EmailSummary | import('@/generated/accounts').SelectedEmail,
  ): import('@/generated/accounts').SelectedEmail => {
    if ('subject' in item) {
      return {
        id: item.id,
        accountId: item.accountId,
        folderId: item.folderId,
        isRead: item.isRead,
        isStarred: item.isStarred,
        archived: item.archived,
        localOnly: Boolean(item.localOnly),
        ...(item.setAside ? { setAside: true } : {}),
        ...(item.tagIds && item.tagIds.length > 0 ? { tagIds: item.tagIds } : {}),
        ...(item.from?.address ? { senderAddress: item.from.address } : {}),
      }
    }
    return item
  }, [])
  const dedupTargets = useCallback(<T extends { id: string }>(items: readonly T[]): T[] => {
    const seen = new Set<string>()
    const out: T[] = []
    for (const item of items) {
      if (seen.has(item.id)) continue
      seen.add(item.id)
      out.push(item)
    }
    return out
  }, [])
  const resolveConversationTargets = useCallback((
    messages: readonly EmailSummary[],
    seedId?: string | null,
  ): { targets: EmailSummary[]; sentSiblings: EmailSummary[]; isolatedFolder: boolean } => {
    // `mail_conversation` only ever includes Trash/Junk members when seeded from
    // Trash/Junk. Keep Trash/Junk triage strictly scoped to those members even
    // after a Split-view sidebar switch so live Inbox/Sent siblings are never touched.
    const trashMembers = messages.filter((message) => !message.localOnly && folderRoleOf(message) === 'trash')
    if (trashMembers.length > 0) return { targets: trashMembers, sentSiblings: [], isolatedFolder: true }
    const junkMembers = messages.filter((message) => !message.localOnly && folderRoleOf(message) === 'junk')
    if (junkMembers.length > 0) return { targets: junkMembers, sentSiblings: [], isolatedFolder: true }
    if (trashView && !contactView) return { targets: [], sentSiblings: [], isolatedFolder: true }
    if (junkView && !contactView) return { targets: [], sentSiblings: [], isolatedFolder: true }
    const entryMessage = seedId ? messages.find((message) => message.id === seedId) : undefined
    const seededFromSent = Boolean(entryMessage && isSentMember(entryMessage))
    if (sentView && !contactView && (!entryMessage || seededFromSent)) {
      return { targets: messages.filter((message) => isSentMember(message)), sentSiblings: [], isolatedFolder: false }
    }
    const nonSent = messages.filter((message) => !isSentMember(message))
    if (nonSent.length > 0) {
      const sentSiblings = messages.filter((message) => isSentMember(message))
      return { targets: nonSent, sentSiblings, isolatedFolder: false }
    }
    return { targets: [...messages], sentSiblings: [], isolatedFolder: false }
  }, [contactView, folderRoleOf, isSentMember, junkView, sentView, trashView])
  const resolveRowConversationDelete = useCallback((
    row: EmailSummary,
  ): {
    targets: import('@/generated/accounts').SelectedEmail[]
    sentSiblings: import('@/generated/accounts').SelectedEmail[]
  } => {
    if (!row.threadGroup || row.threadGroup.members.length === 0) {
      return { targets: [toSelectedEmail(row)], sentSiblings: [] }
    }
    if ((trashView || junkView || sentView) && !contactView) {
      return { targets: row.threadGroup.members, sentSiblings: [] }
    }
    const combined = dedupTargets([
      ...row.threadGroup.members,
      ...(row.threadGroup.sentMembers ?? []),
    ])
    const nonSent = combined.filter((member) => !isSentMember(member))
    if (nonSent.length > 0) {
      return {
        targets: nonSent,
        sentSiblings: combined.filter((member) => isSentMember(member)),
      }
    }
    return { targets: combined, sentSiblings: [] }
  }, [contactView, dedupTargets, isSentMember, junkView, sentView, toSelectedEmail, trashView])
  const resolveConversationArchive = useCallback(<T extends Pick<EmailSummary, 'id' | 'accountId' | 'folderId' | 'localOnly' | 'archived'>>(
    messages: readonly T[],
  ): { targets: T[]; archiveWanted: boolean } | null => {
    const archivable = messages.filter((message) => !message.localOnly && canArchive(message, folders, inServerArchiveView))
    if (archivable.length === 0) return null
    if (inServerArchiveView) {
      // Inside Server Archive view, never archive an Inbox sibling that appears in the thread;
      // only allow unarchiving the server-archived member(s).
      const archivedMembers = archivable.filter((message) => isArchivedOrInArchiveFolder(message, folders, true))
      return archivedMembers.length > 0 ? { targets: archivedMembers, archiveWanted: false } : null
    }
    if (archivedView || remoteArchiveFolderView) {
      const archivedMembers = archivable.filter((message) => isArchivedOrInArchiveFolder(message, folders, false))
      if (archivedMembers.length > 0) return { targets: archivedMembers, archiveWanted: false }
    }
    const unarchivedMembers = archivable.filter((message) => !isArchivedOrInArchiveFolder(message, folders, false))
    if (unarchivedMembers.length > 0) return { targets: unarchivedMembers, archiveWanted: true }
    return { targets: archivable, archiveWanted: false }
  }, [archivedView, folders, inServerArchiveView, remoteArchiveFolderView])
  const executeConversationArchive = useCallback((
    targets: readonly (EmailSummary | import('@/generated/accounts').SelectedEmail)[],
    archiveWanted: boolean,
    next: EmailSummary | null,
    singleSummary?: EmailSummary,
  ) => {
    if (targets.length === 0) return
    if (targets.length === 1 && singleSummary) {
      runConversationExitAction([singleSummary], next, (settle) => {
        void archiveEmail(singleSummary, archiveWanted).then((ok) => {
          settle(ok ? { done: [singleSummary.id], failed: [] } : { done: [], failed: [singleSummary.id] })
        })
      })
      return
    }
    runConversationExitAction(targets, next, (settle) => {
      void archiveEmails(
        [...targets],
        archiveWanted,
        (item) => archiveWanted
          ? (isInboxEmail(item, folders) && !item.archived)
          : isArchivedOrInArchiveFolder(item, folders, inServerArchiveView),
        settle,
      )
    })
  }, [archiveEmail, archiveEmails, folders, inServerArchiveView, runConversationExitAction])
  const dispatchSelectedDelete = useCallback((
    targets: readonly import('@/generated/accounts').SelectedEmail[],
    next: EmailSummary | null,
    confirmed: boolean,
    externalSettle?: BatchSettle,
    singleSummary?: EmailSummary,
  ) => {
    if (targets.length === 0) {
      externalSettle?.({ done: [], failed: [] })
      return
    }
    const forward = (exitSettle: BatchSettle): BatchSettle => (result) => {
      exitSettle(result)
      externalSettle?.(result)
    }
    if (confirmed) {
      runConversationExitAction(targets, next, (exitSettle) => {
        deleteEmail.runConfirmed([...targets], forward(exitSettle))
      })
      return
    }
    if (targets.length === 1) {
      const only = targets[0]!
      runConversationExitAction([only], next, (exitSettle) => {
        const settle = forward(exitSettle)
        if (only.localOnly) {
          if (singleSummary) requestRemoveLocal(singleSummary, settle)
          else deleteEmail.requestBatch([only], settle)
        } else {
          deleteEmail.request(only, settle)
        }
      })
      return
    }
    runConversationExitAction(targets, next, (exitSettle) => {
      deleteEmail.requestBatch([...targets], forward(exitSettle))
    })
  }, [deleteEmail, requestRemoveLocal, runConversationExitAction])
  const requestConversationDelete = useCallback((
    primaryTargets: readonly (EmailSummary | import('@/generated/accounts').SelectedEmail)[],
    sentTargets: readonly (EmailSummary | import('@/generated/accounts').SelectedEmail)[],
    next: EmailSummary | null,
    options?: {
      nextWithSent?: EmailSummary | null
      externalSettle?: BatchSettle
      multipleConversations?: boolean
      singleSummary?: EmailSummary
      cancelIds?: string[]
      preservedInScopeIds?: string[]
    },
  ) => {
    const primary = dedupTargets(primaryTargets.map(toSelectedEmail))
    const primaryIds = new Set(primary.map((item) => item.id))
    const extraSent = dedupTargets(sentTargets.map(toSelectedEmail)).filter((item) => !primaryIds.has(item.id))
    const preservedInScopeIds = options?.preservedInScopeIds ?? []
    const settleKeepSent = (
      externalSettle: BatchSettle | undefined,
    ): BatchSettle | undefined => {
      if (!externalSettle || preservedInScopeIds.length === 0) return externalSettle
      return ({ done, failed }) => {
        if (failed.length === 0) {
          externalSettle({ done: [...done, ...preservedInScopeIds], failed: [] })
        } else {
          externalSettle({ done, failed })
        }
      }
    }
    if (primary.length === 0) {
      options?.externalSettle?.({ done: [], failed: [] })
      return
    }
    if (extraSent.length === 0 || conversationDeleteSent === 'keepSent') {
      dispatchSelectedDelete(
        primary,
        next,
        false,
        settleKeepSent(options?.externalSettle),
        options?.singleSummary,
      )
      return
    }
    if (conversationDeleteSent === 'includeSent') {
      dispatchSelectedDelete(
        dedupTargets([...primary, ...extraSent]),
        options?.nextWithSent !== undefined ? options.nextWithSent : next,
        false,
        options?.externalSettle,
      )
      return
    }
    conversationDeletePromptSeq.current += 1
    setPendingConversationDelete({
      promptKey: conversationDeletePromptSeq.current,
      multipleConversations: Boolean(options?.multipleConversations),
      primaryTargets: primary,
      sentTargets: extraSent,
      next,
      nextWithSent: options?.nextWithSent !== undefined ? options.nextWithSent : next,
      cancelIds: options?.cancelIds ?? primary.map((item) => item.id),
      preservedInScopeIds,
      externalSettle: options?.externalSettle,
    })
  }, [conversationDeleteSent, dedupTargets, dispatchSelectedDelete, toSelectedEmail])
  const handleConversationDeleteCancel = useCallback(() => {
    const pending = pendingConversationDelete
    if (!pending) return
    setPendingConversationDelete(null)
    pending.externalSettle?.({ done: [], failed: pending.cancelIds })
  }, [pendingConversationDelete])
  useCancelStaleTargets(pendingConversationDelete, (r) => [...r.cancelIds, ...r.sentTargets.map((item) => item.id)], captureTargets, handleConversationDeleteCancel)
  const handleConversationDeleteConfirm = useCallback((choice: DeleteConversationChoice) => {
    const pending = pendingConversationDelete
    if (!pending) return
    setPendingConversationDelete(null)
    if (choice.rememberChoice) {
      updateMailSettings.mutate({
        conversationDeleteSent: choice.includeSent ? 'includeSent' : 'keepSent',
      })
    }
    const chosen = choice.includeSent
      ? dedupTargets([...pending.primaryTargets, ...pending.sentTargets])
      : pending.primaryTargets
    const settle: BatchSettle | undefined = !choice.includeSent && pending.externalSettle && pending.preservedInScopeIds.length > 0
      ? ({ done, failed }) => {
          if (failed.length === 0) {
            pending.externalSettle?.({ done: [...done, ...pending.preservedInScopeIds], failed: [] })
          } else {
            pending.externalSettle?.({ done, failed })
          }
        }
      : pending.externalSettle
    dispatchSelectedDelete(
      chosen,
      choice.includeSent ? pending.nextWithSent : pending.next,
      true,
      settle,
    )
  }, [dedupTargets, dispatchSelectedDelete, pendingConversationDelete, updateMailSettings])
  const resolveBatchSentPartition = useCallback((
    items: readonly import('@/generated/accounts').SelectedEmail[],
  ) => {
    if ((trashView || junkView || sentView) && !contactView) return null
    const pickedIds = new Set(items.map((item) => item.id))
    const matchedConversationIds = new Set<string>()
    const matchedRowMemberIds = new Set<string>()
    const inScopeSentIds = new Set<string>()
    const extraSent: import('@/generated/accounts').SelectedEmail[] = []
    for (const row of emails) {
      const tg = row.threadGroup
      if (!tg || tg.members.length === 0) continue
      if (!tg.members.every((member) => pickedIds.has(member.id))) continue
      const nonSentMembers = tg.members.filter((member) => !isSentMember(member))
      if (nonSentMembers.length === 0) continue
      const inScopeSent = tg.members.filter((member) => isSentMember(member))
      const outOfScopeSent = tg.sentMembers ?? []
      if (inScopeSent.length === 0 && outOfScopeSent.length === 0) continue
      matchedConversationIds.add(tg.conversationId)
      for (const member of tg.members) matchedRowMemberIds.add(member.id)
      for (const sentMember of inScopeSent) {
        inScopeSentIds.add(sentMember.id)
        extraSent.push(sentMember)
      }
      for (const sentMember of outOfScopeSent) extraSent.push(sentMember)
    }
    const sentTargets = dedupTargets(extraSent)
    if (sentTargets.length === 0) return null
    const primaryTargets = items.filter((item) => !inScopeSentIds.has(item.id))
    if (primaryTargets.length === 0) return null
    const unmatchedItems = items.filter((item) => !matchedRowMemberIds.has(item.id)).length
    return {
      primaryTargets,
      sentTargets,
      multipleConversations: matchedConversationIds.size > 1 || (matchedConversationIds.size === 1 && unmatchedItems > 0),
      cancelIds: items.map((item) => item.id),
      preservedInScopeIds: [...inScopeSentIds],
    }
  }, [contactView, dedupTargets, emails, isSentMember, junkView, sentView, trashView])
  const requestBatchDeleteWithSentPolicy = useCallback((
    items: import('@/generated/accounts').SelectedEmail[],
    settle: BatchSettle,
  ) => {
    if (items.length === 0) {
      settle({ done: [], failed: [] })
      return
    }
    const partition = resolveBatchSentPartition(items)
    if (partition) {
      requestConversationDelete(partition.primaryTargets, partition.sentTargets, null, {
        externalSettle: settle,
        multipleConversations: partition.multipleConversations,
        cancelIds: partition.cancelIds,
        preservedInScopeIds: partition.preservedInScopeIds,
      })
      return
    }
    deleteEmail.requestBatch(items, settle)
  }, [deleteEmail, requestConversationDelete, resolveBatchSentPartition])
  const executeConversationDelete = useCallback((
    targets: readonly EmailSummary[],
    next: EmailSummary | null,
    sentSiblings: readonly EmailSummary[] = [],
    nextWithSent?: EmailSummary | null,
  ) => {
    if (targets.length === 0) return
    requestConversationDelete(targets, sentSiblings, next, {
      nextWithSent,
      singleSummary: targets.length === 1 ? targets[0] : undefined,
    })
  }, [requestConversationDelete])
  const isReaderThreadView = Boolean(threaded && threadPage && threadSession && opened && threadMode === 'thread')
  const toolbarConversation = useMemo(() => {
    if (!isReaderThreadView || !threadPage) return undefined
    const { targets: deleteTargets, sentSiblings, isolatedFolder } = resolveConversationTargets(threadPage.messages, threadSession?.entryId)
    const archivePlan = resolveConversationArchive(deleteTargets)
    const moveTargetsList = deleteTargets.filter((message) => !message.localOnly)
    const restoreTargetsList = deleteTargets.filter((message) => !message.localOnly && canItemRestoreToInbox(message, folders, moveAbilityOf))
    const labelAsConversation = !isolatedFolder || deleteTargets.length > 1
    const allLocalOnly = deleteTargets.length > 0 && deleteTargets.every((message) => message.localOnly)
    const threadToolbarMoving: MoveMenu = {
      onMove: () => {
        if (moveTargetsList.length > 0) {
          runConversationExitAction(moveTargetsList, null, (settle) => moveEmail.choose(moveTargetsList, settle))
        }
      },
      canMove: () => moveTargetsList.length > 0 && canMoveItems(moveTargetsList),
      onMoveToInbox: () => {
        if (restoreTargetsList.length > 0) {
          runConversationExitAction(restoreTargetsList, null, (settle) => {
            void moveEmail.restoreToInbox(restoreTargetsList, moveAbilityOf, settle)
          })
        }
      },
      canMoveToInbox: () => restoreTargetsList.length > 0,
      onSaveToLocal: () => {
        const ids = threadPage.messages
          .filter((message) => !message.localOnly && canSaveToLocal(message))
          .map((message) => message.id)
        if (ids.length > 0) saveLocal.choose(ids)
      },
      canSaveToLocal: () => threadPage.messages.some((message) => !message.localOnly && canSaveToLocal(message)),
      onExportLocal: moving.onExportLocal,
      canExportLocal: moving.canExportLocal,
    }
    return {
      labelAsConversation,
      archived: archivePlan ? !archivePlan.archiveWanted : false,
      allLocalOnly,
      onDelete: deleteTargets.length > 0 ? () => executeConversationDelete(deleteTargets, null, sentSiblings) : undefined,
      onRemoveLocal: allLocalOnly ? () => executeConversationDelete(deleteTargets, null) : undefined,
      onArchive: archivePlan
        ? () => executeConversationArchive(
          archivePlan.targets,
          archivePlan.archiveWanted,
          null,
          archivePlan.targets.length === 1 ? archivePlan.targets[0] : undefined,
        )
        : undefined,
      moving: threadToolbarMoving,
    }
  }, [
    canMoveItems,
    canSaveToLocal,
    executeConversationArchive,
    executeConversationDelete,
    folders,
    isReaderThreadView,
    moveAbilityOf,
    moveEmail,
    moving.canExportLocal,
    moving.onExportLocal,
    resolveConversationArchive,
    resolveConversationTargets,
    runConversationExitAction,
    saveLocal,
    threadPage,
    threadSession?.entryId,
  ])
  const snoozeMany = useCallback(async (
    items: import('@/generated/accounts').SelectedEmail[],
    until: Date,
    applicable: (item: import('@/generated/accounts').SelectedEmail) => boolean,
    settle: import('./use-delete-email').BatchSettle,
  ) => {
    const eligible = items.filter(applicable)
    if (eligible.length === 0) {
      settle({ done: [], failed: [] })
      return
    }
    const ids = eligible.map((item) => item.id)
    const ok = await snoozeAction.snooze(ids, until, {
      partial: true,
      onSuccess: () => {
        if (!snoozedView && !globalSearchActive) for (const item of eligible) hideOpened(item)
      },
    })
    settle(ok ? { done: ids, failed: [] } : { done: [], failed: ids })
  }, [globalSearchActive, hideOpened, snoozeAction, snoozedView])
  const unsnoozeMany = useCallback(async (
    items: import('@/generated/accounts').SelectedEmail[],
    applicable: (item: import('@/generated/accounts').SelectedEmail) => boolean,
    settle: import('./use-delete-email').BatchSettle,
  ) => {
    const eligible = items.filter(applicable)
    if (eligible.length === 0) {
      settle({ done: [], failed: [] })
      return
    }
    const ids = eligible.map((item) => item.id)
    const ok = await snoozeAction.unsnooze(ids, {
      partial: true,
      onSuccess: () => {
        if (snoozedView && !globalSearchActive) for (const item of eligible) hideOpened(item)
      },
    })
    settle(ok ? { done: ids, failed: [] } : { done: [], failed: ids })
  }, [globalSearchActive, hideOpened, snoozeAction, snoozedView])
  const setAsideMany = useCallback(async (
    items: import('@/generated/accounts').SelectedEmail[],
    applicable: (item: import('@/generated/accounts').SelectedEmail) => boolean,
    settle: import('./use-delete-email').BatchSettle,
  ) => {
    const eligible = items.filter(applicable)
    if (eligible.length === 0) {
      settle({ done: [], failed: [] })
      return
    }
    const ids = eligible.map((item) => item.id)
    const ok = await setAsideAction.setAside(ids, {
      partial: true,
      onSuccess: () => {
        if (!setAsideView && !globalSearchActive) for (const item of eligible) hideOpened(item)
      },
    })
    settle(ok ? { done: ids, failed: [] } : { done: [], failed: ids })
  }, [globalSearchActive, hideOpened, setAsideAction, setAsideView])
  const unsetAsideMany = useCallback(async (
    items: import('@/generated/accounts').SelectedEmail[],
    applicable: (item: import('@/generated/accounts').SelectedEmail) => boolean,
    settle: import('./use-delete-email').BatchSettle,
  ) => {
    const eligible = items.filter(applicable)
    if (eligible.length === 0) {
      settle({ done: [], failed: [] })
      return
    }
    const ids = eligible.map((item) => item.id)
    const ok = await setAsideAction.unsetAside(ids, {
      partial: true,
      onSuccess: () => {
        if (setAsideView && !globalSearchActive) for (const item of eligible) hideOpened(item)
      },
    })
    settle(ok ? { done: ids, failed: [] } : { done: [], failed: ids })
  }, [globalSearchActive, hideOpened, setAsideAction, setAsideView])
  const [tagPickerIds, setTagPickerIds] = useState<string[] | null>(null)
  useCancelStaleTargets(tagPickerIds, (ids) => ids, captureTargets, () => setTagPickerIds(null))
  const toggleTagForIds = useCallback(async (emailIds: string[], tagId: string, attach: boolean, partial = false) => {
    if (emailIds.length === 0) return
    await mailTags.setEmailTags({
      emailIds,
      addTagIds: attach ? [tagId] : [],
      removeTagIds: attach ? [] : [tagId],
    }, partial)
    selection.updateTags(emailIds, tagId, attach)
    if (tagView && !globalSearchActive && !attach && tagId === activeTagId) {
      selection.drop(emailIds)
    }
  }, [activeTagId, globalSearchActive, mailTags, selection, tagView])
  const createAndApplyTagForIds = useCallback(async (emailIds: string[], name: string, color: string, partial = false) => {
    if (emailIds.length === 0) return
    const valid = captureTargets(emailIds)
    const created = await mailTags.createTag({ name, color })
    if (!valid()) return
    await mailTags.setEmailTags({
      emailIds,
      addTagIds: [created.id],
      removeTagIds: [],
    }, partial)
    selection.updateTags(emailIds, created.id, true)
  }, [captureTargets, mailTags, selection])
  const tagPickerTargets = useMemo<TagTarget[]>(() => {
    if (!tagPickerIds || tagPickerIds.length === 0) return []
    const byId = new Map<string, readonly string[] | undefined>()
    for (const item of selection.items) byId.set(item.id, item.tagIds)
    for (const item of emails) byId.set(item.id, item.tagIds)
    if (rawThreadPage) {
      for (const item of rawThreadPage.messages) byId.set(item.id, item.tagIds)
    }
    if (body.email?.summary) byId.set(body.email.summary.id, body.email.summary.tagIds)
    return tagPickerIds.map((id) => ({ id, tagIds: byId.get(id) ?? [] }))
  }, [body.email, emails, rawThreadPage, selection.items, tagPickerIds])

  const inJunkOrTrash = activeMailbox.kind === 'folder'
    ? activeMailbox.folder.role === 'junk' || activeMailbox.folder.role === 'trash'
    : activeMailbox.kind === 'unified' && (activeMailbox.role === 'junk' || activeMailbox.role === 'trash')
  const pureBlockedView = blockedView && !contactView && !globalSearchActive
  const activeTagForSelection = tagView && !contactView && !globalSearchActive && activeTagId
    ? (mailTags.tagsById.get(activeTagId) ?? null)
    : null
  const senderAddressOfSelected = useCallback((item: import('@/generated/accounts').SelectedEmail) => {
    if (item.localOnly) return ''
    const direct = item.senderAddress?.trim()
    if (direct) return direct
    return emails.find((row) => row.id === item.id)?.from.address.trim() ?? ''
  }, [emails])
  const unblockMany = useCallback(async (
    items: import('@/generated/accounts').SelectedEmail[],
    settle: BatchSettle,
  ) => {
    const addressesByItem = items.map((item) => ({
      id: item.id,
      address: senderAddressOfSelected(item).toLowerCase(),
    }))
    const addresses = addressesByItem.map((entry) => entry.address).filter(Boolean)
    if (addresses.length === 0) {
      settle({ done: [], failed: items.map((item) => item.id) })
      return
    }
    const { unblocked } = await senderRules.unblockSenders(addresses)
    const done = addressesByItem.filter((entry) => entry.address && unblocked.has(entry.address)).map((entry) => entry.id)
    const doneSet = new Set(done)
    const failed = items.map((item) => item.id).filter((id) => !doneSet.has(id))
    for (const id of done) hideOpened({ id })
    settle({ done, failed })
  }, [hideOpened, senderAddressOfSelected, senderRules])

  const [migratingLocalArchives, setMigratingLocalArchives] = useState(false)
  const handleMigrateLocalArchives = useCallback(async () => {
    if (migratingLocalArchives) return
    setMigratingLocalArchives(true)
    try {
      const result = await client.migrateLocalArchives(
        selectedAccountId
          ? { accountId: selectedAccountId }
          : profileAccountIds !== null
            ? { accountIds: profileAccountIds }
            : null,
      )
      void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
      if (result.remainingCount > 0) {
        toast.info(t('mail:legacyLocalArchivesMore', { moved: result.movedCount, remaining: result.remainingCount }))
      } else if (result.movedCount > 0) {
        toast.success(t('mail:legacyLocalArchivesDone', { count: result.movedCount }))
      }
    } catch (error) {
      toast.error(t('mail:legacyLocalArchivesFailed'), { description: errorText(error) })
    } finally {
      setMigratingLocalArchives(false)
    }
  }, [client, migratingLocalArchives, profileAccountIds, queryClient, selectedAccountId])

  const selectionActions = useSelectionActions({
    client, selection, listQuery: selectQuery, folders, archivedView: archivedView && !serverArchive && !contactView && !globalSearchActive,
    serverArchiveView: inServerArchiveView,
    archiveFolderView: remoteArchiveFolderView,
    snoozedView: snoozedView && !contactView && !globalSearchActive,
    setAsideView: setAsideView && !contactView && !globalSearchActive,
    blockedView: pureBlockedView,
    showRestoreToInbox: inJunkOrTrash && !contactView && !globalSearchActive,
    activeTag: activeTagForSelection,
    deleteMany: requestBatchDeleteWithSentPolicy,
    moveMany: moveEmail.choose,
    canMoveMany: canMoveItems,
    restoreMany: (items, settle) => {
      void moveEmail.restoreToInbox(items, moveAbilityOf, settle)
    },
    canRestoreMany: (items) => canRestoreToInbox(items, folders, moveAbilityOf),
    unblockMany,
    canUnblockMany: (items) => items.some((item) => Boolean(senderAddressOfSelected(item))),
    saveMany: (items) => {
      const ids = items.filter((item) => canSaveToLocal(item)).map((item) => item.id)
      if (ids.length > 0) saveLocal.choose(ids)
    },
    canSaveMany: (items) => items.some((item) => canSaveToLocal(item)),
    archiveMany: archiveEmails,
    snoozeMany,
    unsnoozeMany,
    setAsideMany,
    unsetAsideMany,
    weekStartsOn,
    flagMany: setFlags,
    tags: mailTags.tags,
    tagBusy: mailTags.busy,
    tagMany: (items, tagId, attach) => toggleTagForIds(items.map((item) => item.id), tagId, attach, items.length > 1),
    createAndTagMany: (items, name, color) => createAndApplyTagForIds(items.map((item) => item.id), name, color, items.length > 1),
  })
  const pendingNotificationRef = useRef<{ accountId: string; emailId?: string | null; outboxId?: string | null } | null>(null)
  const [notificationListenerReady, setNotificationListenerReady] = useState(false)
  const openNotification = useCallback(({ accountId, emailId, outboxId }: { accountId: string; emailId?: string | null; outboxId?: string | null }) => {
    if (settingsQuery.isPending && !emailId) return false
    if (outboxId) {
      selectOutboxItem(outboxId, accountId)
      return true
    }
    const { accounts, folders } = latestTree.current
    const account = accounts.find((row) => row.id === accountId)
    if (!account) return false
    if (emailId) {
      openOutsideProfile(accountId, () => {
        leaveInlineFor()
        // Now, drafts and the outbox have no reader: leave them for the inbox,
        // or the message would open where nothing shows it.
        setMailbox((current) => isMailView(current) ? current : INITIAL_MAILBOX)
        if (readerCollapsed && !singleReading) setReaderChoice(false)
        setContextAnchorStack([])
        setOpened({ id: emailId, accountId, source: account.mailboxSourceId })
        const nextSession = ++threadSessionSeq.current
        savedThreadStates.current.clear()
        lostInSession.current.clear()
        setThreadSession({ sessionId: nextSession, anchorId: emailId, entryId: emailId, preferEntry: true })
        exitAnySelection()
      })
      // Prefetch an explicitly opened message during startup, then apply the saved
      // profile before painting it. Keep the request available for that second pass.
      return !settingsQuery.isPending
    }
    const inbox = folders.find((folder) => folder.accountId === accountId && folder.role === 'inbox' && folder.selectable)
    if (!inbox) return false
    openOutsideProfile(accountId, () => {
      setSearch(EMPTY_SEARCH)
      setFilter('all')
      showMailbox({ kind: 'folder', folder: inbox })
    })
    return true
  }, [exitAnySelection, leaveInlineFor, openOutsideProfile, readerCollapsed, selectOutboxItem, settingsQuery.isPending, showMailbox, singleReading])
  useEffect(() => {
    let active = true
    const ready = () => { if (active) setNotificationListenerReady(true) }
    const stop = client.onNotificationOpen((request) => {
      if (openNotification(request)) pendingNotificationRef.current = null
      else pendingNotificationRef.current = request
    }, ready)
    // Mock/test clients that do not accept a second parameter stay ready immediately.
    if (client.onNotificationOpen.length < 2) ready()
    return () => { active = false; stop() }
  }, [client, openNotification])

  const readerActive = mailView && Boolean(opened) && !readerHidden && !selecting && !inlineShown
  useEffect(() => {
    const pending = pendingNotificationRef.current
    if (!pending) return
    let cancelled = false
    queueMicrotask(() => {
      if (cancelled || pendingNotificationRef.current !== pending) return
      if (openNotification(pending)) pendingNotificationRef.current = null
    })
    return () => { cancelled = true }
  }, [accounts, folders, openNotification])

  // Cmd/Ctrl+N writes a new mail from anywhere in the main window.
  const composeNew = compose.compose
  const externalMailtoReady = !treeLoading && !settingsQuery.isPending
  const pendingExternalMailtoRef = useRef<string[]>([])
  const drainingExternalMailtoRef = useRef(false)
  const handleExternalMailto = useCallback(async (mailtoUrl: string) => {
    const prefill = parseMailtoUrl(mailtoUrl)
    if (!prefill) {
      toast.error(t('mail:invalidMailtoLink'))
      return
    }
    await composeNew({ externalSender: true, prefill })
  }, [composeNew])
  const handleExternalMailtoRef = useRef(handleExternalMailto)
  useEffect(() => { handleExternalMailtoRef.current = handleExternalMailto }, [handleExternalMailto])
  const drainExternalMailto = useCallback(() => {
    if (!externalMailtoReady || drainingExternalMailtoRef.current || pendingExternalMailtoRef.current.length === 0) return
    drainingExternalMailtoRef.current = true
    void (async () => {
      try {
        while (pendingExternalMailtoRef.current.length > 0) {
          const next = pendingExternalMailtoRef.current.shift()
          if (next) await handleExternalMailtoRef.current(next)
        }
      } finally {
        drainingExternalMailtoRef.current = false
      }
    })()
  }, [externalMailtoReady])
  useEffect(() => { drainExternalMailto() }, [drainExternalMailto])
  const openSettings = useSettingsRequests(setSettings)
  useDesktopActions((action) => {
    if (typeof action === 'object' && 'mailto' in action) {
      if (pendingExternalMailtoRef.current.length < 8) {
        pendingExternalMailtoRef.current.push(action.mailto)
      }
      drainExternalMailto()
    } else if (typeof action === 'object') {
      if (document.querySelector(menuModalSelector) || !invokeAppMenuCommand(action.menuCommand)) {
        toast.info(t('appMenu:unavailable'))
      }
    } else if (action === 'settings') openSettings()
    else if (action === 'compose') void composeNew()
  }, notificationListenerReady)
  const onComposeKeyDown = useEffectEvent((event: KeyboardEvent) => {
    // Keyboard opens follow the setting; only a Shift-click flips it.
    if (event.key.toLowerCase() === 'n' && (event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey) {
      event.preventDefault()
      void composeNew()
    }
  })
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => onComposeKeyDown(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  const contactRules = useContactAggregation(client, { autoGroupSenders })
  const subjectActionBusy = useRef(false)
  const runSubjectAction = async (email: EmailSummary, action: 'read' | 'archive') => {
    if (subjectActionBusy.current || globalSearchActive) return
    const group = email.senderGroup
    const scope = group?.subject ? {
      ...selectQuery,
      fromAddress: group.address,
      fromSenderName: group.senderName ?? null,
      exactSubject: group.subject,
      groupSenders: false,
    } : selectQuery
    if (!scope.exactSubject || !scope.fromAddress) return
    subjectActionBusy.current = true
    try {
      const members = await subjectMembers(client, scope)
      const items = members.filter((item) => action === 'read' ? !item.isRead : (isInboxEmail(item, folders) && !item.archived))
      for (let start = 0; start < items.length; start += SELECTION_LIMIT) {
        const batch = items.slice(start, start + SELECTION_LIMIT)
        let failed = false
        const settle: BatchSettle = (result) => { failed = result.failed.length > 0 }
        if (action === 'read') await setFlags(batch, 'read', true, settle)
        else await archiveEmails(batch, true, () => true, settle)
        if (failed) break
      }
    } catch (error) {
      toast.error(t('mail:selectAllFailed'), { description: clientFailure(error).field === 'cursorGrouping' ? t('mail:groupingChanged') : errorText(error) })
    } finally {
      subjectActionBusy.current = false
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    }
  }
  const baseTitle = mailboxTitle(activeMailbox, mailTags.tags)
  const categoryLabel = mailCategories.categoryLabel
  const openCategoryView = useCallback((category: MailCategory, previewEmail?: EmailSummary) => {
    if (splitInboxSetting) {
      setCategoryView(null)
      setSplitCategoryTab(category)
      return
    }
    savedInboxScroll.current = liveScroll.current
    liveScroll.current = 0
    setRestoreScroll(0)
    setFilter((current) => current === 'priority' ? 'all' : current)
    setCategoryView(category)
    setSlide('forward')
    if (previewEmail && !singlePane && !readerCollapsed && !inlineShown) {
      openRef.current(previewEmail, undefined, { previewOnly: true })
    }
  }, [inlineShown, readerCollapsed, singlePane, splitInboxSetting])
  const leaveCategoryView = useCallback(() => {
    setRestoreScroll(savedInboxScroll.current)
    setCategoryView(null)
    setSlide('back')
  }, [])
  // Into the contact view: remember where the list was, then slide to the sender's mail.
  const openScopedContactView = useCallback((target: {
    folderGroup?: boolean
    subject?: string | null
    address: string
    senderName?: string | null
    name: string | null
    accountId?: string | null
  }) => {
    const address = target.address.trim()
    if (!address) return
    contactOpenSeq.current += 1
    if (!contact) savedScroll.current = liveScroll.current
    if (globalSearchActive) {
      setSearch((current) => current.scope === 'all' ? { ...current, scope: 'current' } : current)
    }
    if (target.subject) {
      liveScroll.current = 0
      setRestoreScroll(0)
      setScrollRestore(null)
    }
    setContact({
      address,
      subject: target.subject,
      folderGroup: target.folderGroup,
      senderName: target.senderName?.trim() || null,
      name: target.name?.trim() || null,
      accountId: target.accountId !== undefined ? target.accountId : (globalSearchActive ? null : selectedAccountId),
    })
    setSlide('forward')
  }, [contact, globalSearchActive, selectedAccountId])
  const openContactView = useCallback((person: MailAddress) => {
    const address = person.address.trim()
    if (!address) return
    const savedName = (contactsQuery.data ?? [])
      .find((contact) => contact.emails.some((email) => email.address.trim().toLowerCase() === address.toLowerCase()))
      ?.displayName ?? null
    const matched = contactRules.findMatchingRule(person)
    if (matched) {
      openScopedContactView({
        address: matched.address,
        senderName: matched.senderName ?? null,
        name: savedName ?? effectiveRuleName(matched),
      })
      return
    }
    const senderName = person.name?.trim() || null
    const displayName = savedName ?? senderName
    if (!displayName) {
      openScopedContactView({ address, senderName: null, name: null })
      return
    }
    // Keep the shared-address check even for saved contacts: a shared relay
    // address (e.g. notifications@…) must stay one-way scoped per sender name.
    const seq = ++contactOpenSeq.current
    void client.inspectContactAggregation(address, senderName ?? displayName)
      .then((preview) => {
        if (seq !== contactOpenSeq.current) return
        openScopedContactView({
          address: preview.address,
          senderName: preview.isSharedAddress ? senderName : null,
          name: displayName,
        })
      })
      .catch(() => {
        if (seq !== contactOpenSeq.current) return
        openScopedContactView({ address, senderName: null, name: displayName })
      })
  }, [client, contactRules, contactsQuery.data, openScopedContactView])
  const openSenderGroup = useCallback((email: EmailSummary) => {
    const group = email.senderGroup
    if (!group || !group.address.trim()) return
    setContactReturnTarget(null)
    openScopedContactView({
      address: group.address,
      folderGroup: customFolder,
      subject: group.subject,
      senderName: group.senderName ?? null,
      name: group.customName?.trim() || group.displayName?.trim() || email.from.name?.trim() || null,
    })
    if (!singlePane && !readerCollapsed && !inlineShown) {
      pendingKeptIdRef.current = email.id
      openRef.current(email, undefined, { skipKeepListed: true })
    }
  }, [customFolder, inlineShown, openScopedContactView, readerCollapsed, singlePane])
  const viewContact = useCallback((email: EmailSummary) => {
    setContactReturnTarget(null)
    if (email.senderGroup) {
      const group = email.senderGroup
      openScopedContactView({
        address: group.address,
        senderName: group.senderName ?? null,
        name: group.customName?.trim() || group.displayName?.trim() || email.from.name?.trim() || null,
      })
      return
    }
    openContactView(email.from)
  }, [openContactView, openScopedContactView])
  const openContactInWorkspace = useCallback((contactId: string, edit = false) => {
    setContactReturnTarget(null)
    setContactsSession((prev) => ({
      ...prev,
      tab: 'all',
      activeGroupId: null,
      query: '',
      selectedContactId: contactId,
      selectedCollectedAddress: null,
      editingContactId: edit ? contactId : null,
    }))
    setMailbox({ kind: 'contacts' })
  }, [])
  const leaveContact = useCallback(() => {
    contactOpenSeq.current += 1
    setRestoreScroll(savedScroll.current)
    setContact(null)
    setSlide('back')
    if (contactReturnTarget) {
      setContactReturnTarget(null)
      setMailbox({ kind: 'contacts' })
    }
  }, [contactReturnTarget])
  const closeSubscriptionsManager = useCallback(() => {
    setSubscriptionsView(false)
    setSubscriptionSelecting(false)
    setSubscriptionSelectAllAvailable(false)
    setSlide('back')
  }, [])
  const stepBack = useCallback(() => {
    if (subscriptionsView) closeSubscriptionsManager()
    else if (contactView !== null) leaveContact()
    else if (activeCategoryView !== null) leaveCategoryView()
  }, [activeCategoryView, closeSubscriptionsManager, contactView, leaveCategoryView, leaveContact, subscriptionsView])
  // Esc yields to selection mode, to an open message (the reader closes first) and to anything else that uses it.
  // Mouse side buttons and keyboard Back/Forward are handled uniformly via `useWorkbenchNavigation`.
  const inSubView = subscriptionsView || contactView !== null || activeCategoryView !== null
  const escapeGoesBack = inSubView && !anySelecting && !(opened && !readerHidden) && !(singlePane && inlineShown)
  const onSubViewEscape = useEffectEvent((event: KeyboardEvent) => {
    if (event.key !== 'Escape' || escapeBelongsToSomethingElse(event)) return
    if (subscriptionsView && (subscriptionSelecting || subscriptionManagerRef.current?.isSelecting())) {
      event.preventDefault()
      subscriptionManagerRef.current?.clearSelection()
      setSubscriptionSelecting(false)
      return
    }
    if (!escapeGoesBack) return
    event.preventDefault()
    stepBack()
  })
  useLayoutEffect(() => {
    if (!escapeGoesBack && !(subscriptionsView && subscriptionSelecting)) return
    const onKeyDown = (event: KeyboardEvent) => onSubViewEscape(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [escapeGoesBack, subscriptionSelecting, subscriptionsView])

  const loadMore = () => {
    if (list.isFetching) return
    if (suspended) void listRefetch()
    else if (list.hasNextPage) void list.fetchNextPage()
  }
  const folderRequest = olderRequest?.folderId === folderId ? olderRequest : null
  const handleLoadOlder = useCallback(async () => {
    if (!folderId) return
    const pending = { folderId, error: null }
    setOlderRequest(pending)
    const request = () => client.loadOlderFolder(folderId)
    try {
      if (transport === 'http') await setBackfillTasks(request)
      else setBackfillTasks(await request())
      setOlderRequest((current) => current === pending ? null : current)
    } catch (error) {
      const message = errorText(error)
      setOlderRequest((current) => current === pending ? { folderId, error: message } : current)
    }
  }, [client, folderId, setBackfillTasks])

  // The assistant: the capsule and Cmd/Ctrl+J open its island beside the mail; on the Now page they
  // go to the page's own input, where the same conversation lives.
  const nowPageShown = mailbox.kind === 'now'
  const contactsViewShown = mailbox.kind === 'contacts'
  const openAssistant = useCallback(() => {
    if (nowPageShown) {
      setAskToken((token) => token + 1)
      return
    }
    if (contactsViewShown) return
    setAssistantOpen(true)
    setAssistantFocus((token) => token + 1)
  }, [contactsViewShown, nowPageShown])
  const askAi = useCallback(() => {
    if (nowPageShown || contactsViewShown || accounts.length === 0) {
      showMailbox({ kind: 'now' })
      setAskToken((token) => token + 1)
    } else {
      openAssistant()
    }
  }, [accounts.length, contactsViewShown, nowPageShown, openAssistant, showMailbox])
  const assistantUsable = assistant.usable
  const assistantEnabled = settingsQuery.data?.settings.assistant.enabled ?? true
  const onAssistantKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.code !== 'KeyJ' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey ||
      event.defaultPrevented || event.isComposing) return
    if (onboarding || accounts.length === 0 || contactsViewShown) return
    event.preventDefault()
    if (!assistantUsable) {
      if (!aiSetupOpen && !settings && !accountsTarget && !addingAccount && !paletteOpen) setAiSetupOpen(true)
      return
    }
    if (assistantShown) { setAssistantOpen(false); setAssistantPrefill(null) }
    else openAssistant()
  })
  useLayoutEffect(() => {
    if (!assistantUsable && !assistantEnabled) return
    const onKeyDown = (event: KeyboardEvent) => onAssistantKeyDown(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [assistantUsable, assistantEnabled])

  // A listed message opened in the Unread view stays in it once read; see `keptIds`.
  const keepListed = useCallback((id: string) => {
    if (!listQuery.unread || !emails.some((email) => email.id === id)) return
    setKept((current) => {
      const ids = current.view === viewKey ? current.ids : NO_IDS
      return ids.includes(id) ? current : { view: viewKey, ids: [...ids, id].slice(-MAX_KEPT) }
    })
  }, [emails, listQuery.unread, viewKey])
  // Activating a message inside the open conversation focuses it for shortcuts,
  // translation, AI summary, and reply without changing the thread session key.
  const activateInThread = useCallback((email: EmailSummary) => {
    keepListed(email.id)
    const nextSource = latestTree.current.accounts.find((account) => account.id === email.accountId)?.mailboxSourceId ?? null
    setOpened({ id: email.id, accountId: email.accountId, source: nextSource })
  }, [keepListed])
  const markReadInThread = useCallback((email: EmailSummary) => {
    if (autoMarkAsRead !== true || openedRef.current?.previewOnly) return
    keepListed(email.id)
    void setFlag(email, 'read', true)
  }, [autoMarkAsRead, keepListed, setFlag])
  const saveThreadUiState = useCallback((state: SavedThreadUiState) => {
    const session = threadStateRef.current.threadSession
    if (session) savedThreadStates.current.set(session.sessionId, state)
  }, [])
  const closeReader = useCallback(() => {
    setContextAnchorStack([])
    setOpened(null)
    setThreadSession(null)
  }, [])
  const handleMailto = useCallback((mailtoUrl: string, accountId?: string | null) => {
    const prefill = parseMailtoUrl(mailtoUrl)
    if (!prefill) {
      toast.error(t('mail:invalidMailtoLink'))
      return
    }
    void compose.compose({ accountId: accountId ?? selectedAccountId ?? undefined, prefill })
  }, [compose, selectedAccountId])
  const openedSummary = body.email?.summary ?? (opened ? emails.find((item) => item.id === opened.id) : undefined)
  const openedSender = openedSummary && !openedSummary.localOnly ? openedSummary.from.address.trim().toLowerCase() : null
  const contactViewAddress = contactView?.address.trim().toLowerCase() ?? null
  const {
    blockSender,
    isPriority,
    setPriority,
    isBlocked,
    unblockSender,
    isOwnAddress,
    categoryOverrideOf,
    effectiveCategoryOf,
    isShownInMainList,
    setCategoryOverride,
    setShowInMainList,
  } = senderRules
  const blockAddress = useCallback((person: MailAddress) => {
    void blockSender(person.address, {
      label: person.name?.trim() || person.address,
      onBlocked: (normalized) => {
        const keepingBlockedVisible = (!globalSearchActive && (blockedView || inJunkOrTrash)) || (!globalSearchActive && contactViewAddress === normalized)
        if (!keepingBlockedVisible && openedSender === normalized) {
          if (openedRef.current) navigationHistory.pruneEmail(openedRef.current.id)
          closeReader()
        }
      },
    })
  }, [blockSender, blockedView, closeReader, contactViewAddress, globalSearchActive, inJunkOrTrash, navigationHistory, openedSender])
  const emailCategoryFallback = useCallback((address: string): MailCategory => {
    const lower = address.trim().toLowerCase()
    if (openedSummary && !openedSummary.localOnly && openedSummary.from.address.trim().toLowerCase() === lower && openedSummary.category) {
      return openedSummary.category
    }
    const found = emails.find((item) => !item.localOnly && !item.categoryGroup && item.from.address.trim().toLowerCase() === lower && item.category)
    return found?.category ?? 'personal'
  }, [emails, openedSummary])
  const handleSubscriptionsCleanedUp = useCallback((action: SubscriptionCleanupAction, targets: SubscriptionSenderTarget[]) => {
    if (!subscriptionsView && (archivedView || globalSearchActive)) return
    const targetKeys = new Set(targets.map((target) => `${target.accountId}:${target.senderAddress.trim().toLowerCase()}`))
    const matchesTarget = (accountId: string, address: string) =>
      targetKeys.has(`${accountId}:${address.trim().toLowerCase()}`)
    const isAffected = (msg: EmailSummary): boolean => {
      if (msg.localOnly || !matchesTarget(msg.accountId, msg.from.address)) return false
      const role = folders.find((f) => f.id === msg.folderId)?.role
      if (action === 'archive') return role === 'inbox'
      return role !== undefined && role !== 'junk' && role !== 'trash' && role !== 'drafts' && role !== 'sent'
    }

    const current = openedSummaryRef.current
    const {
      threadPage: currentPage,
      threadSession: currentSession,
      threadOrder: currentOrder,
      accounts: currentAccounts,
    } = threadStateRef.current
    const effectiveAnchorId = threadAnchorRef.current ?? currentSession?.anchorId ?? null
    const effectivePage = (effectiveAnchorId
      ? queryClient.getQueryData<ConversationPage>(mailKeys.conversation(effectiveAnchorId))
      : undefined) ?? currentPage
    const threadMessages = effectivePage?.messages && effectivePage.messages.length > 0
      ? effectivePage.messages
      : (current ? [current] : [])
    const affectedIds = new Set(threadMessages.filter(isAffected).map((message) => message.id))
    if (current && isAffected(current)) affectedIds.add(current.id)
    if (affectedIds.size === 0) return

    for (const id of affectedIds) navigationHistory.pruneEmail(id)

    if (subscriptionsView) {
      closeReader()
      return
    }

    const surviving = threadMessages.filter(
      (message) => !affectedIds.has(message.id) && !lostInSession.current.has(message.id),
    )
    const staysOpen = inboxView
      ? surviving.some((message) => !message.archived && folders.find((f) => f.id === message.folderId)?.role === 'inbox')
      : surviving.length > 0
    if (!staysOpen) {
      closeReader()
      return
    }

    for (const id of affectedIds) lostInSession.current.add(id)
    if (effectivePage && currentSession && effectiveAnchorId) {
      const nextPage = { ...effectivePage, messages: surviving }
      const nextTarget = (openedRef.current && affectedIds.has(openedRef.current.id)) || affectedIds.has(effectiveAnchorId)
        ? neighborAfterRemoval(
          effectivePage.messages,
          openedRef.current?.id ?? effectiveAnchorId,
          (id) => affectedIds.has(id) || lostInSession.current.has(id),
          currentOrder,
        )
        : null
      if (affectedIds.has(effectiveAnchorId)) {
        const nextAnchor = nextTarget ?? surviving[0]
        if (!nextAnchor) {
          closeReader()
          return
        }
        threadAnchorRef.current = nextAnchor.id
        queryClient.setQueryData(mailKeys.conversation(nextAnchor.id), nextPage)
        setThreadSession((session) => session && session.sessionId === currentSession.sessionId
          ? { ...session, anchorId: nextAnchor.id }
          : session)
      } else {
        queryClient.setQueryData(mailKeys.conversation(effectiveAnchorId), nextPage)
      }
      if (openedRef.current && affectedIds.has(openedRef.current.id)) {
        const nextMessage = nextTarget ?? surviving[0]
        if (!nextMessage) {
          closeReader()
          return
        }
        const nextSource = currentAccounts.find((account) => account.id === nextMessage.accountId)?.mailboxSourceId ?? null
        const nextOpened: OpenedState = {
          id: nextMessage.id,
          accountId: nextMessage.accountId,
          source: nextSource,
          ...(openedRef.current.previewOnly ? { previewOnly: true } : {}),
        }
        openedRef.current = nextOpened
        setContextAnchorStack([])
        setOpened(nextOpened)
      }
    } else if (openedRef.current && affectedIds.has(openedRef.current.id)) {
      closeReader()
    }
  }, [archivedView, closeReader, folders, globalSearchActive, inboxView, navigationHistory, queryClient, subscriptionsView])
  const { findMatchingRule } = contactRules
  const addressActions = useMemo<AddressActions>(() => ({
    onComposeTo: (recipient, intent, accountId) => {
      const sanitized = sanitizeDraftRecipient(recipient)
      if (!sanitized) return
      void compose.compose({
        ...intent,
        accountId: accountId ?? opened?.accountId ?? selectedAccountId ?? undefined,
        prefill: { to: [sanitized] },
      })
    },
    onViewContact: (person) => {
      setContactReturnTarget(null)
      openContactView(person)
      if (oneAtATime) closeReader()
    },
    onOpenContact: openContactInWorkspace,
    viewingContact: contactView && !contactView.subject && !contactView.folderGroup
      ? { address: contactView.address, senderName: contactView.senderName }
      : null,
    onSearchAddress: (address) => {
      const trimmed = address.trim()
      if (!trimmed) return
      if (contact) {
        setContact(null)
        setSlide(null)
        savedScroll.current = 0
        setRestoreScroll(0)
      }
      if (!mailView) setMailbox({ kind: 'unified', role: 'inbox' })
      if (oneAtATime) closeReader()
      setSearch({ text: trimmed, date: null, scope: !isolatedMailbox ? preferredSearchScope : 'current' })
    },
    isAggregated: contactRules.isAddressAggregated,
    onAggregate: contactRules.setAddressAggregated,
    groupBySubject: (person) => Boolean(findMatchingRule(person)?.groupBySubject),
    onGroupMode: contactRules.setGroupBySubject,
    isPriority,
    onSetPriority: (person, priority) => { void setPriority(person.address, priority) },
    isBlocked,
    onBlock: blockAddress,
    onUnblock: (person) => { void unblockSender(person.address) },
    isOwnAddress,
    getSenderCategory: (address) => ({
      effective: effectiveCategoryOf(address, emailCategoryFallback(address)),
      override: categoryOverrideOf(address),
      showInMainList: isShownInMainList(address),
    }),
    onSetSenderCategory: (person, category) => { void setCategoryOverride(person.address, category) },
    onSetShowInMainList: (person, show) => { void setShowInMainList(person.address, show) },
    onSubscriptionCleanedUp: (action, accountId, senderAddress) => {
      handleSubscriptionsCleanedUp(action, [{ accountId, senderAddress }])
    },
  }), [
    blockAddress,
    categoryOverrideOf,
    closeReader,
    compose,
    contact,
    contactRules.isAddressAggregated,
    contactRules.setAddressAggregated,
    findMatchingRule,
    contactRules.setGroupBySubject,
    contactView,
    effectiveCategoryOf,
    emailCategoryFallback,
    handleSubscriptionsCleanedUp,
    isBlocked,
    isOwnAddress,
    isPriority,
    isShownInMainList,
    mailView,
    oneAtATime,
    openContactInWorkspace,
    openContactView,
    opened?.accountId,
    isolatedMailbox,
    preferredSearchScope,
    selectedAccountId,
    setCategoryOverride,
    setPriority,
    setShowInMainList,
    unblockSender,
  ])
  // Every way of opening a message (list click, search result, notification) shows the reader.
  const openEmail = (
    email: OpenedEmail,
    swipeAction?: SwipeReaderAction,
    options?: { preferEntry?: boolean; keepContextAnchor?: boolean; previewOnly?: boolean; skipKeepListed?: boolean },
  ) => {
    leaveInlineFor()
    if (!options?.keepContextAnchor) setContextAnchorStack([])
    if (!options?.previewOnly && !options?.skipKeepListed) keepListed(email.id)
    setOpened({
      id: email.id,
      accountId: email.accountId,
      source: source(email.accountId),
      swipeAction,
      previewOnly: options?.previewOnly,
    })
    const nextSession = ++threadSessionSeq.current
    savedThreadStates.current.clear()
    lostInSession.current.clear()
    setThreadSession({
      sessionId: nextSession,
      anchorId: email.id,
      entryId: email.id,
      preferEntry: options?.preferEntry ?? hasActiveSearch,
    })
    if (readerCollapsed && !singleReading) setReaderCollapsed(false)
    // Opening a message (from search or the palette) ends picking, so the reader can show it.
    exitSelection()
  }
  useEffect(() => { openRef.current = openEmail })
  // A message on the Now page opens in the unified inbox, where it lives.
  const openFromNow = (email: { id: string; accountId: string }) => {
    showMailbox({ kind: 'unified', role: 'inbox' })
    openEmail(email)
  }
  // The Now page's unread links: the unified inbox, Unread filter on, no search left over.
  const openUnreadFromNow = () => {
    showMailbox({ kind: 'unified', role: 'inbox' })
    setSearch(EMPTY_SEARCH)
    setFilter('unread')
  }
  // The Now page's priority unread link: the unified inbox with Priority filter active.
  const openPriorityFromNow = () => {
    showMailbox({ kind: 'unified', role: 'inbox' })
    setSearch(EMPTY_SEARCH)
    setFilter('priority')
  }
  // A person on the Now page: all of their mail across accounts, from the unified inbox,
  // reusing contact aggregation rules so shared relay addresses stay scoped by sender name.
  const openContactFromNow = (person: { address: string; name: string | null }) => {
    setContactReturnTarget(null)
    showMailbox({ kind: 'unified', role: 'inbox' })
    setSearch(EMPTY_SEARCH)
    setFilter('all')
    savedScroll.current = 0
    openContactView({ address: person.address.trim(), name: person.name?.trim() || null })
  }
  const categorizeEmails = useCallback(async (
    emailIds: string[],
    category: MailCategory | null,
    senders: string[] = [],
  ) => {
    const uniqueIds = [...new Set(emailIds.filter(Boolean))]
    if (uniqueIds.length === 0) return
    let receipt
    try {
      receipt = await mailCategories.setEmailsCategory({ emailIds: uniqueIds, category })
    } catch {
      return
    }
    if (receipt.changedCount === 0) {
      if (category === null && senders.length === uniqueIds.length) {
        const normalizedSenders = [...new Set(senders.map((item) => item.trim().toLowerCase()).filter(Boolean))]
        if (normalizedSenders.length === 1 && !isOwnAddress(normalizedSenders[0])) {
          const sharedSender = normalizedSenders[0]
          const prevOverride = categoryOverrideOf(sharedSender)
          if (prevOverride !== null) {
            const ok = await setCategoryOverride(sharedSender, null)
            if (ok) {
              toast.info(t('mail:categoryResetToast', { count: uniqueIds.length }), {
                action: {
                  label: t('mail:undo'),
                  onClick: () => { void setCategoryOverride(sharedSender, prevOverride) },
                },
              })
            }
          }
        }
      }
      return
    }
    const targetName = category ? mailCategories.categoryLabel(category) : ''
    const title = category === null
      ? t('mail:categoryResetToast', { count: receipt.changedCount })
      : t('mail:categorizedToast', { count: receipt.changedCount, category: targetName })

    const extraActions: { label: string; onClick: () => void }[] = []
    if (category !== null && senders.length === uniqueIds.length) {
      const normalizedSenders = [...new Set(senders.map((item) => item.trim().toLowerCase()).filter(Boolean))]
      if (normalizedSenders.length === 1 && !isOwnAddress(normalizedSenders[0])) {
        const sharedSender = normalizedSenders[0]
        extraActions.push({
          label: t('mail:categorizeApplyToSender'),
          onClick: () => {
            void setCategoryOverride(sharedSender, category, { clearMessageOverrides: true }).then((ok) => {
              if (ok) {
                toast.success(t('mail:categorizeAppliedToSender', { sender: sharedSender, category: targetName }))
              }
            })
          },
        })
        const domain = extractSenderDomain(sharedSender)
        const ownAccountDomains = new Set(
          accounts
            .filter((acct) => acct.authentication.kind !== 'local')
            .map((acct) => extractSenderDomain(acct.emailAddress))
            .filter((item): item is string => Boolean(item)),
        )
        const catDef = mailCategories.categoriesById.get(category)
        if (domain && !isPublicMailboxDomain(domain) && !ownAccountDomains.has(domain) && category !== 'personal' && catDef) {
          const domainToken = `@${domain}`
          extraActions.push({
            label: t('mail:categorizeApplyToDomain', { domain: domainToken }),
            onClick: () => {
              const existingRule = catDef.autoRule ?? { sendersAndDomains: [], subjectKeywords: [], accountIds: [] }
              const hasDomain = existingRule.sendersAndDomains.some((entry) => entry.trim().toLowerCase() === domainToken)
              const nextSenders = hasDomain
                ? existingRule.sendersAndDomains
                : [...existingRule.sendersAndDomains, domainToken]
              void mailCategories.updateCategory({
                id: catDef.id,
                autoRule: {
                  ...existingRule,
                  sendersAndDomains: nextSenders,
                },
                applyToExisting: true,
              }).then(() => {
                toast.success(t('mail:categorizeAppliedToDomain', { domain: domainToken, category: targetName }))
              }).catch(() => undefined)
            },
          })
        }
      }
    }

    toast.info(title, {
      timeout: extraActions.length > 0 ? 7000 : 5000,
      action: {
        label: t('mail:undo'),
        onClick: () => {
          void mailCategories.restoreEmailsCategory({ entries: receipt.previousOverrides }).catch(() => undefined)
        },
      },
      ...(extraActions.length > 0 ? { extraActions } : {}),
    })
  }, [accounts, categoryOverrideOf, isOwnAddress, mailCategories, setCategoryOverride])

  const openSubscriptionsManager = useCallback(() => {
    exitAnySelection()
    const remoteIds = profileAccounts.filter((account) => account.authentication.kind !== 'local')
    const initialAccountId = selectedAccountId && remoteIds.some((account) => account.id === selectedAccountId)
      ? selectedAccountId
      : null
    if (activeMailbox.kind === 'now' || activeMailbox.kind === 'contacts' || activeMailbox.kind === 'drafts' || activeMailbox.kind === 'outbox') {
      switchMailbox({ kind: 'unified', role: 'inbox' })
    }
    setSubscriptionAccountId((current) => (subscriptionsView ? current : initialAccountId))
    setContact(null)
    setSearch(EMPTY_SEARCH)
    setSubscriptionsView(true)
    setSlide('forward')
  }, [activeMailbox.kind, exitAnySelection, profileAccounts, selectedAccountId, subscriptionsView, switchMailbox])

  const openCategoryFromNow = (category: MailCategory) => {
    showMailbox({ kind: 'unified', role: 'inbox' })
    setSearch(EMPTY_SEARCH)
    setFilter('all')
    savedInboxScroll.current = 0
    if (inboxViewSetting === 'split') {
      setCategoryView(null)
      setSplitCategoryTab(category)
    } else {
      setCategoryView(category)
    }
  }

  const handleSplitCycleKey = useEffectEvent((event: KeyboardEvent) => {
    if (subscriptionsView || !splitInboxActive || !singleKeys || selecting || menuBlocked || onboarding || inlineShown) return
    if (event.repeat) return
    if (event.key !== '[' && event.key !== ']') return
    if (singleKeyBlocked(event)) return
    const tabOrder: SplitInboxTabValue[] = [
      ...mailCategories.enabledCategories.map((cat) => cat.id),
      'all',
    ]
    if (tabOrder.length <= 1) return
    event.preventDefault()
    const currentIndex = Math.max(0, tabOrder.indexOf(activeSplitCategoryTab))
    const delta = event.key === '[' ? -1 : 1
    const nextIndex = (currentIndex + delta + tabOrder.length) % tabOrder.length
    setSplitCategoryTab(tabOrder[nextIndex])
  })
  useLayoutEffect(() => {
    if (!splitInboxActive) return
    const onKeyDown = (event: KeyboardEvent) => handleSplitCycleKey(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [splitInboxActive])

  const handleCategoryDialogSubmit = useCallback(async (values: CategoryDialogSubmitValues) => {
    if (!categoryDialog) return
    if (categoryDialog.mode === 'create') {
      const created = await mailCategories.createCategory({
        name: values.name,
        icon: values.icon,
        color: values.color,
        foldInFocused: values.foldInFocused,
        muteNotifications: values.muteNotifications,
        autoRule: values.autoRule ?? undefined,
        applyToExisting: values.applyToExisting,
      })
      toast.success(t('mail:categoryCreated', { name: mailCategories.categoryLabel(created) }))
      if (splitInboxSetting) setSplitCategoryTab(created.id)
      setCategoryDialog(null)
      return
    }
    const target = categoryDialog.category
    const updated = await mailCategories.updateCategory({
      id: target.id,
      name: target.isBuiltin ? undefined : values.name,
      icon: values.icon,
      color: values.color,
      foldInFocused: target.id === 'personal' ? false : values.foldInFocused,
      muteNotifications: values.muteNotifications,
      autoRule: target.id === 'personal' ? null : values.autoRule,
      applyToExisting: values.applyToExisting,
    })
    toast.success(t('mail:categoryUpdated', { name: mailCategories.categoryLabel(updated) }))
    setCategoryDialog(null)
  }, [categoryDialog, mailCategories, splitInboxSetting])

  // Single-key shortcuts (see `shortcuts.ts`). Browsing moves the opened message
  // like a click on the next or previous row; group rows are not messages and are
  // skipped. Acting needs the opened message on screen, with the reader toolbar's rules.
  const singleKeys = settingsQuery.data?.settings.general.singleKeyShortcuts ?? true
  const [helpOpen, setHelpOpen] = useState(false)
  const actionSummary = mailView && opened && !readerHidden && !inlineShown && body.email?.summary.id === opened.id ? body.email.summary : null
  const selectionState = selectionAvailability(selection, selectionActions)
  const pickedMessagesVisible = selecting && !listHidden
  const runShortcut = (id: SingleKeyShortcutId): boolean => {
    if (id === 'help') {
      setHelpOpen(true)
      return true
    }
    if (id === 'search') {
      setPaletteOpen(true)
      return true
    }
    if (!mailView) return false
    if (subscriptionsView) {
      if (id === 'next' || id === 'previous' || id === 'open') return false
      if (subscriptionSelecting || !opened || readerHidden) return false
    }
    if (selecting) {
      // Picking: the flags, archive and delete go to the picked messages, as in the header.
      const state = selectionState
      if (state.none) return false
      if (id === 'archive' && !state.archiveBlocked) selectionActions.onArchive()
      else if (id === 'snooze' && !state.snoozeBlocked) {
        if (selectionActions.snoozeMode === 'unsnooze') {
          selectionActions.onUnsnooze?.()
        } else {
          const eligible = selection.items.filter((item) => selectionActions.canSnoozeItem?.(item) ?? false)
          if (eligible.length > 0) {
            setSnoozeDialog({
              emailIds: eligible.map((item) => item.id),
              currentUntil: null,
              isSetAside: eligible.every((item) => Boolean(item.setAside)),
              initialMode: 'presets',
              onDone: () => {
                if (!snoozedView) {
                  for (const item of eligible) hideOpened(item)
                }
                selection.drop(eligible.map((item) => item.id))
              },
            })
          }
        }
      }
      else if (id === 'setAside') {
        if (selectionActions.setAsideView && selectionActions.onUnsetAside) {
          selectionActions.onUnsetAside()
        } else if (selectionActions.onSetAside && selection.items.some((item) => selectionActions.canSetAsideItem?.(item) ?? false)) {
          selectionActions.onSetAside()
        } else {
          return false
        }
      }
      else if (id === 'delete' && state.deletable > 0) selectionActions.onDelete()
      else if (id === 'move' && selectionActions.onMove && selectionActions.canMovePicked) selectionActions.onMove()
      else if (id === 'tag') setTagPickerIds(selection.items.map((item) => item.id))
      else if (id === 'star' && state.changeable > 0) selectionActions.onFlag('starred', state.anyUnstarred)
      else if (id === 'read' && state.changeable > 0) selectionActions.onFlag('read', state.anyUnread)
      else return false
      return true
    }
    const rows = subscriptionsView ? [] : emails.filter((email) => !email.senderGroup && !email.categoryGroup)
    const rowMatchesEmail = (email: EmailSummary, targetId: string) =>
      email.id === targetId || Boolean(email.threadGroup?.members.some((member) => member.id === targetId))
    const nextRowAfterTargets = (atIndex: number, targetIds: ReadonlySet<string>): EmailSummary | null => {
      if (atIndex < 0) return null
      const isSurviving = (row: EmailSummary) =>
        !targetIds.has(row.id)
        && !(row.threadGroup && row.threadGroup.members.length > 0 && row.threadGroup.members.every((member) => targetIds.has(member.id)))
      for (let index = atIndex + 1; index < rows.length; index += 1) {
        if (isSurviving(rows[index]!)) return rows[index]!
      }
      for (let index = atIndex - 1; index >= 0; index -= 1) {
        if (isSurviving(rows[index]!)) return rows[index]!
      }
      return null
    }
    const own = opened ? rows.findIndex((email) => rowMatchesEmail(email, opened.id)) : -1
    // A message expanded inside a thread may not be listed; its thread's row is.
    const at = own >= 0 ? own : opened && anchorId ? rows.findIndex((email) => rowMatchesEmail(email, anchorId)) : -1
    const go = (email: EmailSummary | undefined) => {
      if (!email) return false
      openEmail(email)
      setReveal((previous) => ({ id: email.id, seq: (previous?.seq ?? 0) + 1 }))
      return true
    }
    if (id === 'next') {
      if (at >= 0 && at === rows.length - 1) loadMore()
      return go(at < 0 ? rows[0] : rows[at + 1])
    }
    if (id === 'previous') return go(at < 0 ? rows[0] : rows[at - 1])
    if (id === 'open') {
      if (!opened) return go(rows[0])
      if (!readerHidden || singlePane) return false
      setReaderCollapsed(false)
      return true
    }
    if (id === 'contextInspector') {
      if (!opened || readerHidden || selecting || inlineShown) return false
      toggleContextInspector()
      return true
    }
    // The inline composer covers the message, so acting shortcuts have nothing on screen to act on.
    const summary = actionSummary
    if (!summary) return false
    const currentRow = at >= 0 ? rows[at] : null
    const rowMembers = threadMode !== 'single' && currentRow?.threadGroup && currentRow.threadGroup.members.length > 0
      ? currentRow.threadGroup.members
      : null
    const threadShortcutActive = threadMode !== 'single' && Boolean(rowMembers || (isReaderThreadView && threadPage))
    // After archive or delete, the next row opens (the previous one at the end of the list).
    const advance = () => {
      advanceAfter.current = { id: summary.id, next: at >= 0 ? rows[at + 1] ?? rows[at - 1] ?? null : null }
    }
    switch (id) {
      case 'archive': {
        if (threadShortcutActive) {
          const source = rowMembers ?? resolveConversationTargets(threadPage!.messages, threadSession?.entryId).targets
          const plan = resolveConversationArchive(source)
          if (!plan) return false
          const next = nextRowAfterTargets(at, new Set(plan.targets.map((item) => item.id)))
          const singleSummary = plan.targets.length === 1
            ? (threadPage?.messages.find((message) => message.id === plan.targets[0]!.id)
              ?? (summary.id === plan.targets[0]!.id ? summary : currentRow?.id === plan.targets[0]!.id ? currentRow : undefined))
            : undefined
          executeConversationArchive(plan.targets, plan.archiveWanted, next, singleSummary)
          return true
        }
        if (!canArchive(summary, folders, inServerArchiveView)) return false
        const targetIsArchived = isArchivedOrInArchiveFolder(summary, folders, inServerArchiveView)
        if (inServerArchiveView && !targetIsArchived) return false
        advance()
        void archiveEmail(summary, !targetIsArchived)
        return true
      }
      case 'snooze':
        if (!canSnoozeEmail(summary, folders)) return false
        setSnoozeDialog({
          emailIds: [summary.id],
          currentUntil: summary.snoozedUntil ?? null,
          isSetAside: Boolean(summary.setAside),
          initialMode: 'presets',
          onDone: () => {
            if (!snoozedView) {
              advance()
              letGo(summary)
            }
          },
        })
        return true
      case 'setAside':
        if (threadShortcutActive) {
          const source = rowMembers ?? resolveConversationTargets(threadPage!.messages, threadSession?.entryId).targets
          const serverMembers = source.filter((member) => !member.localOnly)
          const setAsideMembers = serverMembers.filter((member) => Boolean(member.setAside))
          if (setAsideView || (setAsideMembers.length > 0 && setAsideMembers.length === serverMembers.length)) {
            if (setAsideMembers.length === 0) return false
            const next = nextRowAfterTargets(at, new Set(setAsideMembers.map((item) => item.id)))
            runConversationExitAction(setAsideMembers, next, (settle) => {
              void unsetAsideMany(setAsideMembers, (item) => Boolean(item.setAside), settle)
            })
            return true
          }
          const eligible = serverMembers.filter((member) => !member.setAside && canSetAsideEmail(member, folders))
          if (eligible.length === 0) return false
          const next = nextRowAfterTargets(at, new Set(eligible.map((item) => item.id)))
          runConversationExitAction(eligible, next, (settle) => {
            void setAsideMany(eligible, (item) => !item.setAside && canSetAsideEmail(item, folders), settle)
          })
          return true
        }
        if (summary.setAside) {
          advance()
          handleUnsetAsideOne(summary)
          return true
        }
        if (!canSetAsideEmail(summary, folders)) return false
        advance()
        handleSetAsideOne(summary)
        return true
      case 'delete':
        if (threadShortcutActive) {
          if (currentRow?.threadGroup && currentRow.threadGroup.members.length > 0) {
            const { targets, sentSiblings } = resolveRowConversationDelete(currentRow)
            if (targets.length === 0) return false
            const next = nextRowAfterTargets(at, new Set(targets.map((item) => item.id)))
            const onlyMember = targets.length === 1 ? targets[0]! : null
            const fullSummary = onlyMember
              ? (threadPage?.messages.find((message) => message.id === onlyMember.id)
                ?? (currentRow.id === onlyMember.id ? currentRow : summary.id === onlyMember.id ? summary : undefined))
              : undefined
            requestConversationDelete(targets, sentSiblings, next, { singleSummary: fullSummary })
            return true
          }
          if (isReaderThreadView && threadPage) {
            const { targets, sentSiblings } = resolveConversationTargets(threadPage.messages, threadSession?.entryId)
            if (targets.length === 0) return false
            const next = nextRowAfterTargets(at, new Set(targets.map((item) => item.id)))
            const nextWithSent = sentSiblings.length > 0
              ? nextRowAfterTargets(at, new Set([...targets, ...sentSiblings].map((item) => item.id)))
              : next
            executeConversationDelete(targets, next, sentSiblings, nextWithSent)
            return true
          }
        }
        advance()
        if (summary.localOnly) requestRemoveLocal(summary)
        else deleteEmail.request(summary)
        return true
      case 'move':
        if (threadShortcutActive) {
          const targets = rowMembers
            ? rowMembers.filter((member) => !member.localOnly)
            : resolveConversationTargets(threadPage!.messages, threadSession?.entryId).targets.filter((message) => !message.localOnly)
          if (targets.length === 0 || !canMoveItems(targets)) return false
          const next = nextRowAfterTargets(at, new Set(targets.map((item) => item.id)))
          runConversationExitAction(targets, next, (settle) => moveEmail.choose(targets, settle))
          return true
        }
        if (!canMoveItems([summary])) return false
        advance()
        moveEmail.choose([summary])
        return true
      case 'tag':
        setTagPickerIds([summary.id])
        return true
      case 'star':
      case 'read': {
        if (summary.localOnly) return false
        const flag = id === 'star' ? 'starred' : 'read'
        void setFlag(summary, flag, !(flag === 'starred' ? summary.isStarred : summary.isRead))
        return true
      }
      case 'reply':
      case 'replyAll':
      case 'forward':
        void compose.respond(summary.id, id)
        return true
    }
  }
  useMailShortcuts(singleKeys && activeMailbox.kind !== 'contacts' && !draftSelecting && !outboxSelecting && !(subscriptionsView && subscriptionSelecting), runShortcut)
  const menuBlocked = Boolean(profileEditor || senderChoice || settings || accountsTarget || addingAccount || aiSetupOpen || onboarding || paletteOpen || helpOpen || snoozeDialog || watchReplyDialog || tagPickerIds ||
    deleteEmail.confirmation.open || removeLocalChoice || moveEmail.picker.request)
  const currentPrintTargets = useMemo(() => {
    if (!mailView || selecting || readerHidden || inlineShown) return []
    if (isReaderThreadView) {
      if (expandedThreadMessages && expandedThreadMessages.length > 0) return expandedThreadMessages
      return actionSummary ? [actionSummary] : []
    }
    return actionSummary ? [actionSummary] : []
  }, [actionSummary, expandedThreadMessages, inlineShown, isReaderThreadView, mailView, readerHidden, selecting])
  const printCurrentReader = useCallback(() => {
    if (menuBlocked || currentPrintTargets.length === 0 || document.querySelector(menuModalSelector)) return
    void printMessages(currentPrintTargets)
  }, [currentPrintTargets, menuBlocked, printMessages])
  const onPrintKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (
      (event.code === 'KeyP' || event.key.toLowerCase() === 'p')
      && event.metaKey !== event.ctrlKey
      && !event.altKey
      && !event.shiftKey
      && !event.repeat
    ) {
      const target = event.target instanceof Element ? event.target : null
      if (
        menuBlocked
        || currentPrintTargets.length === 0
        || document.querySelector(menuModalSelector)
        || target?.closest('[data-slot="composer"], [data-slot="inline-composer"], [data-slot="floating-composer"]')
      ) {
        return
      }
      event.preventDefault()
      void printMessages(currentPrintTargets)
    }
  })
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => onPrintKeyDown(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])
  const canRestoreSnapshot = (entry: NavigationSnapshot): boolean => {
    const targetMailbox = entry.mailbox
    const targetAccountId = mailboxAccountId(targetMailbox)
    if (profileAccountIds !== null && targetAccountId !== null) {
      const allowed = targetMailbox.kind === 'folder'
        ? targetMailbox.folder.origin === 'local' || profileAccountIds.includes(targetAccountId)
        : profileAccountIds.includes(targetAccountId)
      if (!allowed) return false
    }
    if (targetMailbox.kind === 'folder') {
      if (!folders.some((folder) => folder.id === targetMailbox.folder.id && folder.selectable)) return false
    } else if (targetAccountId !== null && !accounts.some((account) => account.id === targetAccountId)) {
      return false
    }
    if (targetMailbox.kind === 'tag' && !mailTags.isPending && !mailTags.isError && !mailTags.tagsById.has(targetMailbox.tagId)) {
      return false
    }
    if (targetMailbox.kind === 'outbox' && !outbox.isPending && !outbox.isError && outboxCount === 0) {
      return false
    }
    if (targetMailbox.kind === 'snoozed' && !treeLoading && !reminders.isLoading && scopedReminderTotal(targetMailbox.accountId) === 0) {
      return false
    }
    if (targetMailbox.kind === 'blocked' && !senderRules.isLoading && !senderRules.isError && senderRules.blockedCount === 0) {
      return false
    }
    if (isMailView(targetMailbox) && entry.opened !== null) {
      if (!accounts.some((account) => account.id === entry.opened!.accountId)) return false
    }
    return true
  }
  const applyNavigationSnapshot = (
    target: NavigationSnapshot,
    from: NavigationSnapshot,
    direction: NavigationDirection,
  ): boolean => {
    contactOpenSeq.current += 1
    const mailboxChanged = !sameMailbox(from.mailbox, target.mailbox)
    const contextChanged = !sameContext(from, target)
    if (mailboxChanged) {
      const nextIsSent = (target.mailbox.kind === 'unified' && target.mailbox.role === 'sent')
        || (target.mailbox.kind === 'folder' && target.mailbox.folder.role === 'sent')
      if (target.mailbox.kind === 'unread') setFilter('all')
      if (target.mailbox.kind === 'blocked' || target.mailbox.kind === 'tag' || nextIsSent) {
        setFilter((current) => current === 'priority' ? 'all' : current)
      }
      if (target.mailbox.kind !== 'snoozed') setReminderFilter('all')
      setMailbox(target.mailbox)
    }
    if (
      (mailboxChanged && isMailView(from.mailbox) && isMailView(target.mailbox))
      || target.contact !== null
      || target.categoryView !== null
    ) {
      setSearch((current) => current.scope === 'all' ? { ...current, scope: 'current' } : current)
    }
    setCategoryView(target.categoryView)
    if (mailboxChanged || !sameContact(from.contact, target.contact)) {
      setContactReturnTarget(null)
    }
    setContextAnchorStack([])
    setContact(target.contact)
    if (
      !mailboxChanged
      && (from.categoryView !== target.categoryView || !sameContact(from.contact, target.contact))
    ) {
      const fromDepth = subviewDepth(from)
      const targetDepth = subviewDepth(target)
      setSlide(targetDepth < fromDepth ? 'back' : targetDepth > fromDepth ? 'forward' : direction)
    } else if (mailboxChanged) {
      setSlide(null)
    }
    if (contextChanged) {
      setSubscriptionsView(false)
      setSubscriptionSelecting(false)
      setSubscriptionSelectAllAvailable(false)
    }
    if (contextChanged && (!target.contact || target.contact.subject)) {
      liveScroll.current = target.listScrollTop
      setRestoreScroll(target.listScrollTop)
      setScrollRestore((previous) => ({ top: target.listScrollTop, seq: (previous?.seq ?? 0) + 1 }))
    }
    if (target.contact === null && contextChanged) {
      if (target.categoryView === null) {
        savedInboxScroll.current = target.listScrollTop
        savedScroll.current = target.listScrollTop
      } else {
        savedScroll.current = target.listScrollTop
      }
    }
    setDraftChoice(target.draftChoice)
    setOutboxChoice(target.outboxChoice)
    if (
      (target.mailbox.kind === 'drafts' && target.draftChoice !== null)
      || (target.mailbox.kind === 'outbox' && target.outboxChoice !== null)
    ) {
      if (readerCollapsed && !singleReading) setReaderCollapsed(false)
    }
    if (isMailView(target.mailbox)) {
      if (target.opened === null) {
        closeReader()
      } else {
        const account = latestTree.current.accounts.find((item) => item.id === target.opened!.accountId)
        if (account) {
          if (!target.opened.previewOnly) keepListed(target.opened.id)
          setOpened({
            id: target.opened.id,
            accountId: target.opened.accountId,
            source: account.mailboxSourceId,
            ...(target.opened.previewOnly ? { previewOnly: true } : {}),
          })
          if ((from.opened?.id ?? null) !== target.opened.id || !threadStateRef.current.threadSession) {
            const nextSession = ++threadSessionSeq.current
            savedThreadStates.current.clear()
            lostInSession.current.clear()
            setThreadSession({
              sessionId: nextSession,
              anchorId: target.thread?.anchorId ?? target.opened.id,
              entryId: target.thread?.entryId ?? target.opened.id,
            })
          }
          if (readerCollapsed && !singleReading) setReaderCollapsed(false)
          setReveal((previous) => ({ id: target.opened!.id, seq: (previous?.seq ?? 0) + 1 }))
        } else {
          if (!contextChanged && from.opened === null) return false
          closeReader()
        }
      }
    }
    exitAnySelection()
    return true
  }
  useWorkbenchNavigation({
    controller: navigationHistory,
    snapshot: {
      mailbox: activeMailbox,
      categoryView: activeCategoryView,
      contact: contactView,
      opened: mailView && opened
        ? { id: opened.id, accountId: opened.accountId, source: opened.source, ...(opened.previewOnly ? { previewOnly: true } : {}) }
        : null,
      thread: mailView && threadSession ? { sessionId: threadSession.sessionId, anchorId: threadSession.anchorId, entryId: threadSession.entryId } : null,
      draftChoice: activeMailbox.kind === 'drafts' ? draftChoice : null,
      outboxChoice: activeMailbox.kind === 'outbox' ? outboxChoice : null,
    },
    getScrollTop: () => liveScroll.current,
    canRestore: canRestoreSnapshot,
    startupApplied,
    blocked: menuBlocked || Boolean(onboarding) || inlineShown || anySelecting || Boolean(activeMailDrag),
    escapeBlocked: menuBlocked || Boolean(onboarding) || inlineShown || Boolean(activeMailDrag),
    readerActive,
    inSubView,
    stepBackFirst: subscriptionsView,
    escapeGoesBack,
    selecting: anySelecting,
    singleKeys,
    onApplySnapshot: applyNavigationSnapshot,
    onCloseReader: closeReader,
    onStepBack: stepBack,
    onExitSelection: exitAnySelection,
    onRunShortcut: runShortcut,
    onPrint: printCurrentReader,
  })
  const responseEnabled = !menuBlocked && !anySelecting && Boolean(actionSummary)
  const flagsEnabled = !menuBlocked && (selecting
    ? pickedMessagesVisible && !selectionState.none && selectionState.changeable > 0
    : !anySelecting && Boolean(actionSummary && !actionSummary.localOnly))
  const markRead = selecting ? selectionState.anyUnread : !actionSummary?.isRead
  const addStar = selecting ? selectionState.anyUnstarred : !actionSummary?.isStarred
  const selectableListVisible = !listHidden && (
    subscriptionsView
      ? subscriptionSelectAllAvailable
      : mailView
        ? (selecting || emails.some((email) => !email.senderGroup && !email.categoryGroup))
        : activeMailbox.kind === 'drafts'
          ? Boolean(listedDrafts && listedDrafts.length > 0)
          : activeMailbox.kind === 'outbox'
            ? Boolean(listedOutbox && listedOutbox.length > 0)
            : false
  )
  const runMenuSelectAll = () => {
    if (subscriptionsView) {
      subscriptionManagerRef.current?.selectAllVisible()
    } else if (activeMailbox.kind === 'drafts') {
      draftSelection.selectAll()
    } else if (activeMailbox.kind === 'outbox') {
      outboxSelection.selectAll()
    } else {
      selectionActions.onSelectAll()
    }
  }
  const shortcutRowMembers = useMemo(() => {
    if (subscriptionsView || !mailView || !opened || threadMode === 'single') return null
    const row = emails.find((email) => !email.senderGroup && !email.categoryGroup && (
      email.id === opened.id || Boolean(email.threadGroup?.members.some((member) => member.id === opened.id))
    )) ?? (anchorId
      ? emails.find((email) => !email.senderGroup && !email.categoryGroup && (
        email.id === anchorId || Boolean(email.threadGroup?.members.some((member) => member.id === anchorId))
      ))
      : undefined)
    return row?.threadGroup && row.threadGroup.members.length > 0 ? row.threadGroup.members : null
  }, [anchorId, emails, mailView, opened, subscriptionsView, threadMode])
  const menuArchivePlan = useMemo(() => {
    if (!actionSummary) return null
    if (shortcutRowMembers) return resolveConversationArchive(shortcutRowMembers)
    if (isReaderThreadView && threadPage) {
      return resolveConversationArchive(resolveConversationTargets(threadPage.messages, threadSession?.entryId).targets)
    }
    return canArchive(actionSummary, folders, inServerArchiveView)
      && (!inServerArchiveView || isArchivedOrInArchiveFolder(actionSummary, folders, true))
      ? { targets: [actionSummary], archiveWanted: !isArchivedOrInArchiveFolder(actionSummary, folders, inServerArchiveView) }
      : null
  }, [actionSummary, folders, inServerArchiveView, isReaderThreadView, resolveConversationArchive, resolveConversationTargets, shortcutRowMembers, threadPage, threadSession?.entryId])
  const menuDeleteState = useMemo(() => {
    if (!actionSummary) return { enabled: false, allLocalOnly: false, labelAsConversation: false }
    if (shortcutRowMembers) {
      return {
        enabled: shortcutRowMembers.length > 0,
        allLocalOnly: shortcutRowMembers.every((member) => member.localOnly),
        labelAsConversation: Boolean(toolbarConversation?.labelAsConversation || shortcutRowMembers.length > 1),
      }
    }
    if (toolbarConversation) {
      return {
        enabled: Boolean(toolbarConversation.onDelete || toolbarConversation.onRemoveLocal),
        allLocalOnly: Boolean(toolbarConversation.allLocalOnly),
        labelAsConversation: toolbarConversation.labelAsConversation,
      }
    }
    return {
      enabled: true,
      allLocalOnly: Boolean(actionSummary.localOnly),
      labelAsConversation: false,
    }
  }, [actionSummary, shortcutRowMembers, toolbarConversation])
  useAppMenuCommands({
    accounts: { run: () => setAccountsTarget({}), enabled: !menuBlocked },
    compose: { run: () => composeNew(), enabled: !menuBlocked && accounts.length > 0 },
    print: { run: () => printCurrentReader(), enabled: !menuBlocked && currentPrintTargets.length > 0 },
    search: { run: () => openPalette('default'), enabled: !menuBlocked && accounts.length > 0 },
    selectAll: { run: runMenuSelectAll, enabled: !menuBlocked && selectableListVisible && (subscriptionsView || !mailView || !selectionActions.busy) },
    toggleReader: {
      run: () => setReaderCollapsed(!readerCollapsed),
      enabled: !menuBlocked && accounts.length > 0 && layoutReady && !nowPage && activeMailbox.kind !== 'contacts' && !singlePane,
      checked: !nowPage && activeMailbox.kind !== 'contacts' && !readerHidden,
    },
    toggleAssistant: {
      run: () => {
        if (!assistantUsable) { setAiSetupOpen(true); return }
        if (assistantShown) { setAssistantOpen(false); setAssistantPrefill(null) }
        else openAssistant()
      },
      enabled: !menuBlocked && (assistantUsable || assistantEnabled) && accounts.length > 0 && activeMailbox.kind !== 'contacts',
      checked: assistantShown,
    },
    reply: { run: () => { runShortcut('reply') }, enabled: responseEnabled },
    replyAll: { run: () => { runShortcut('replyAll') }, enabled: responseEnabled },
    forward: { run: () => { runShortcut('forward') }, enabled: responseEnabled },
    toggleRead: { run: () => { runShortcut('read') }, enabled: flagsEnabled, label: t(markRead ? 'mail:markRead' : 'mail:markUnread') },
    toggleStar: { run: () => { runShortcut('star') }, enabled: flagsEnabled, label: t(addStar ? 'mail:star' : 'mail:unstar') },
    archive: {
      run: () => { runShortcut('archive') },
      enabled: !menuBlocked && (selecting
        ? pickedMessagesVisible && !selectionState.none && !selectionState.archiveBlocked
        : !anySelecting && Boolean(menuArchivePlan)),
      label: t(
        selecting
          ? (selectionActions.archiveMode === 'unarchive' ? 'mail:unarchive' : 'mail:archive')
          : (shortcutRowMembers || toolbarConversation?.labelAsConversation)
            ? (menuArchivePlan && !menuArchivePlan.archiveWanted ? 'mail:unarchiveConversation' : 'mail:archiveConversation')
            : (actionSummary && isArchivedOrInArchiveFolder(actionSummary, folders, inServerArchiveView) ? 'mail:unarchive' : 'mail:archive'),
      ),
    },
    delete: {
      run: () => { runShortcut('delete') },
      enabled: !menuBlocked && (selecting ? pickedMessagesVisible && !selectionState.none && selectionState.deletable > 0 : !anySelecting && menuDeleteState.enabled),
      label: t(
        selecting
          ? 'mail:delete'
          : menuDeleteState.labelAsConversation
            ? (menuDeleteState.allLocalOnly ? 'mail:removeLocalCopy' : 'mail:deleteConversation')
            : (menuDeleteState.allLocalOnly ? 'mail:removeLocalCopy' : 'mail:delete'),
      ),
    },
  })

  const refreshAccounts = () => queryClient.invalidateQueries({ queryKey: mailKeys.all })
  const finishOnboarding = useCallback(() => {
    clearPendingWebPostSetupOnboarding(webInstanceId)
    markOnboardingCompleted(webInstanceId)
    navigationHistory.reset()
    if (
      onboarding?.mode === 'firstRun'
      && settingsQuery.data?.settings.general.startupView !== 'inbox'
      && !resolvedSidebar.hidden.includes('now')
    ) {
      setMailbox({ kind: 'now' })
    }
    if (reducedMotion) {
      setOnboarding(null)
      setOnboardingLeaving(false)
      return
    }
    if (onboardingExitTimer.current !== null) return
    setOnboardingLeaving(true)
    onboardingExitTimer.current = window.setTimeout(() => {
      onboardingExitTimer.current = null
      setOnboarding(null)
      setOnboardingLeaving(false)
      setNavEntrance(true)
      if (navEntranceTimer.current !== null) window.clearTimeout(navEntranceTimer.current)
      navEntranceTimer.current = window.setTimeout(() => {
        navEntranceTimer.current = null
        setNavEntrance(false)
      }, 460)
    }, 420)
  }, [navigationHistory, onboarding?.mode, reducedMotion, resolvedSidebar.hidden, settingsQuery.data?.settings.general.startupView, webInstanceId])

  const resetProfileView = (next: Mailbox) => {
    navigationHistory.reset()
    switchMailbox(next)
    setSearch(EMPTY_SEARCH)
    setFilter('all')
    setOpened(null)
    setThreadSession(null)
    exitAnySelection()
    markScopeRead.cancel()
    setSnoozeDialog(null)
    setWatchReplyDialog(null)
    setTagPickerIds(null)
    setDraftChoice(null)
    setOutboxChoice(null)
    setSenderChoice(null)
  }
  const selectProfile = (id: string | null) => {
    if (id === activeProfileId || savingProfiles) return
    const preserve = !hasActiveSearch && !contactView && !mailboxAccountId(mailbox)
      && (mailbox.kind === 'now' || mailbox.kind === 'unified' || mailbox.kind === 'unread' || mailbox.kind === 'starred' || mailbox.kind === 'drafts' || mailbox.kind === 'contacts')
    resetProfileView(preserve ? mailbox : INITIAL_MAILBOX)
    void updateActiveProfile(id)
  }
  const newProfile = () => {
    if (!tree.isSuccess) {
      toast.error(t('accounts:loadAccountFailed'))
      return
    }
    setProfileEditor({ id: null })
  }
  const manageProfiles = () => setAccountsTarget({ section: 'profiles' })
  const showProfiles = !settingsQuery.isPending && (profiles.length > 0 || remoteAccounts.length > 1)
  useControlProfileShortcuts(desktopProfileKeys && !isMac && showProfiles && !savingProfiles && !menuBlocked, profileSlots, selectProfile)
  useProfileMenuCommands({
    profiles, activeProfileId, shortcutSlots: profileSlots,
    enabled: desktopProfileKeys && isMac && showProfiles && !savingProfiles,
    onSelect: selectProfile,
  })
  const switcher = showProfiles ? (
    <ProfileSwitcher profiles={profiles} activeProfileId={activeProfileId} disabled={savingProfiles} shortcutSlots={desktopProfileKeys ? profileSlots : undefined}
      onSelect={selectProfile} onNew={newProfile} onManage={manageProfiles} />
  ) : undefined

  const openAssistantDraft = (id: string, intent?: OpenIntent) => {
    const accountId = drafts.data?.find((draft) => draft.id === id)?.accountId
    if (accountId) openOutsideProfile(accountId, () => void compose.openDraft(id, intent))
    else if (activeProfileId === null) void compose.openDraft(id, intent)
    else void client.getDraft(id).then(
      (draft) => openOutsideProfile(draft.accountId, () => void compose.openDraft(id, intent)),
      (cause: unknown) => toast.error(t('composer:toast.openFailed'), { description: errorText(cause) }),
    )
  }

  const otherSenderAccounts = senderChoice
    ? displayAccounts.filter((account) => canSend(account) && !senderAccounts.includes(account)) : []
  const senderButton = (account: Account) => (
    <Button key={account.id} variant="ghost" className="w-full min-w-0 justify-start"
      onClick={() => {
        setSenderChoice(null)
        void compose.compose({ ...senderChoice?.intent, accountId: account.id })
      }}>
      <span className="truncate">{account.emailAddress}</span>
    </Button>
  )

  const dialog = (
    <>
      <SettingsDialog
        client={client}
        target={settings}
        onClose={() => setSettings(null)}
        onOpenAccounts={() => {
          setSettings(null)
          setAccountsTarget({})
        }}
        onReplayOnboarding={() => {
          setSettings(null)
          setOnboarding({ mode: 'replay', initialAct: 'welcome' })
        }}
        onViewContact={(person) => {
          contactOpenSeq.current += 1
          setSettings(null)
          setSearch(EMPTY_SEARCH)
          setFilter('all')
          if (!mailView) setMailbox({ kind: 'unified', role: 'inbox' })
          savedScroll.current = liveScroll.current
          setContact({
            address: person.address.trim(),
            senderName: person.senderName?.trim() || null,
            name: person.name?.trim() || null,
            accountId: mailView ? selectedAccountId : null,
          })
          setSlide('forward')
          if (oneAtATime) closeReader()
        }}
      />
      <QuickAiSetupDialog
        client={client}
        open={aiSetupOpen}
        onClose={() => setAiSetupOpen(false)}
      />
      <AccountsDialog
        client={client}
        target={accountsTarget}
        accounts={accounts}
        syncStates={currentSyncStates}
        onClose={() => setAccountsTarget(null)}
        onAccountsChanged={refreshAccounts}
        onAddAccount={() => setAddingAccount(true)}
        profiles={settingsQuery.isSuccess ? {
          items: profiles,
          shortcutSlots: desktopProfileKeys ? profileSlots : undefined,
          busy: savingProfiles || !tree.isSuccess,
          onReorder: (items) => saveProfiles({ profiles: items }),
          onNew: newProfile,
          onEdit: (id) => setProfileEditor({ id }),
          onDelete: async (id) => {
            if (id === activeProfileId) resetProfileView(INITIAL_MAILBOX)
            await saveProfiles({
              profiles: profiles.filter((profile) => profile.id !== id),
              ...(id === activeProfileId ? { activeProfileId: null } : {}),
            })
          },
          onToggleAccount: async (profileId, accountId, member) => {
            const targetProfile = profiles.find((profile) => profile.id === profileId)
            if (!targetProfile) return
            const nextAccountIds = member
              ? (targetProfile.accountIds.includes(accountId) ? targetProfile.accountIds : [...targetProfile.accountIds, accountId])
              : targetProfile.accountIds.filter((id) => id !== accountId)
            if (nextAccountIds.length === 0) return
            const nextProfiles = profiles.map((profile) => {
              if (profile.id !== profileId) return profile
              return {
                ...profile,
                accountIds: nextAccountIds,
                defaultSenderAccountId: !member && profile.defaultSenderAccountId === accountId ? null : profile.defaultSenderAccountId,
              }
            })
            if (profileId === activeProfileId) resetProfileView(INITIAL_MAILBOX)
            await saveProfiles({ profiles: nextProfiles })
          },
        } : undefined}
      />
      {profileEditor && <MailProfileDialog
        key={profileEditor.id ?? 'new'}
        profile={profiles.find((profile) => profile.id === profileEditor.id) ?? null}
        accounts={remoteAccounts}
        profiles={profiles}
        shortcutSlots={desktopProfileKeys ? profileSlots : undefined}
        onClose={() => setProfileEditor(null)}
        onSave={async (saved, nextShortcutSlots) => {
          if (!tree.isSuccess) throw new Error(t('accounts:loadAccountFailed'))
          const { id } = saved
          const editing = profileEditor.id !== null
          if (!editing || id === activeProfileId) resetProfileView(INITIAL_MAILBOX)
          await saveProfiles({
            profiles: editing
              ? profiles.map((profile) => profile.id === id ? saved : profile)
              : [...profiles, saved],
            ...(nextShortcutSlots ? { shortcutSlots: nextShortcutSlots } : {}),
            ...(editing ? {} : { activeProfileId: id }),
          })
        }}
        onDelete={async (id) => {
          if (id === activeProfileId) resetProfileView(INITIAL_MAILBOX)
          await saveProfiles({
            profiles: profiles.filter((profile) => profile.id !== id),
            ...(id === activeProfileId ? { activeProfileId: null } : {}),
          })
        }}
      />}
      <Dialog open={senderChoice !== null} onOpenChange={(open) => { if (!open) setSenderChoice(null) }}>
        <DialogContent className="sm:max-w-sm">
          <DialogHeader>
            <DialogTitle>{t('profiles:chooseSender')}</DialogTitle>
            <DialogDescription className={senderAccounts.length ? 'sr-only' : undefined}>
              {t(senderAccounts.length ? 'profiles:chooseSenderDescription' : 'profiles:noProfileSender')}
            </DialogDescription>
          </DialogHeader>
          {senderChoice && (
            <div className="flex flex-col gap-1">
              {senderAccounts.map(senderButton)}
              {otherSenderAccounts.length > 0 && (
                <details className="text-sm" open={senderAccounts.length === 0 || undefined}>
                  <summary className="cursor-pointer rounded-md px-3 py-2 text-muted-foreground">{t('profiles:otherAccounts')}</summary>
                  {otherSenderAccounts.map(senderButton)}
                </details>
              )}
            </div>
          )}
        </DialogContent>
      </Dialog>
      <AddAccountDialog
        client={client}
        open={addingAccount}
        accounts={accounts}
        onClose={() => setAddingAccount(false)}
        onCreated={(account) => {
          refreshAccounts()
          setAddingAccount(false)
          // Continue in the account manager with the new account selected.
          setAccountsTarget({ accountId: account.id })
        }}
        onBatchFinished={() => {
          refreshAccounts()
          setAddingAccount(false)
        }}
      />
      <SnoozePickerDialog
        open={snoozeDialog !== null}
        initialMode={snoozeDialog?.initialMode ?? 'presets'}
        currentUntil={snoozeDialog?.currentUntil ?? null}
        isSetAside={Boolean(snoozeDialog?.isSetAside)}
        weekStartsOn={weekStartsOn}
        count={snoozeDialog?.emailIds.length ?? 1}
        onOpenChange={(open) => { if (!open) setSnoozeDialog(null) }}
        onPick={(date) => {
          const target = snoozeDialog
          if (!target) return
          void snoozeAction.snooze(target.emailIds, date, {
            partial: target.emailIds.length > 1,
            onSuccess: target.onDone,
          })
        }}
        onSetAside={snoozeDialog && !snoozeDialog.isSetAside ? () => {
          const target = snoozeDialog
          if (!target) return
          void setAsideAction.setAside(target.emailIds, {
            partial: target.emailIds.length > 1,
            onSuccess: () => {
              if (!setAsideView && !globalSearchActive) {
                if (target.emailIds.length === 1 && actionSummary?.id === target.emailIds[0]) {
                  letGo(actionSummary)
                } else {
                  for (const id of target.emailIds) hideOpened({ id })
                }
              }
              if (selecting) selection.drop(target.emailIds)
            },
          })
        } : undefined}
        onUnsetAside={snoozeDialog?.isSetAside ? () => {
          const target = snoozeDialog
          if (!target) return
          void setAsideAction.unsetAside(target.emailIds, {
            partial: target.emailIds.length > 1,
            onSuccess: () => {
              if (setAsideView && !globalSearchActive) {
                if (target.emailIds.length === 1 && actionSummary?.id === target.emailIds[0]) {
                  letGo(actionSummary)
                } else {
                  for (const id of target.emailIds) hideOpened({ id })
                }
              }
              if (selecting) selection.drop(target.emailIds)
            },
          })
        } : undefined}
        onUnsnooze={snoozeDialog?.currentUntil ? () => {
          const target = snoozeDialog
          if (!target) return
          void snoozeAction.unsnooze(target.emailIds, {
            partial: target.emailIds.length > 1,
            onSuccess: () => {
              if (snoozedView && !globalSearchActive) {
                if (target.emailIds.length === 1 && actionSummary?.id === target.emailIds[0]) {
                  letGo(actionSummary)
                } else {
                  for (const id of target.emailIds) hideOpened({ id })
                }
              }
            },
          })
        } : undefined}
      />
      <WatchReplyPickerDialog
        open={watchReplyDialog !== null}
        initialMode={watchReplyDialog?.initialMode ?? 'presets'}
        currentUntil={watchReplyDialog?.currentUntil ?? null}
        weekStartsOn={weekStartsOn}
        onOpenChange={(open) => { if (!open) setWatchReplyDialog(null) }}
        onPick={(date) => {
          const target = watchReplyDialog
          if (!target) return
          void watchReplyAction.watch(target.emailIds, date, {
            partial: target.emailIds.length > 1,
          })
        }}
        onClear={watchReplyDialog?.isWatching ? () => {
          const target = watchReplyDialog
          if (!target) return
          void watchReplyAction.unwatch(target.emailIds, {
            partial: target.emailIds.length > 1,
          })
        } : undefined}
      />
    </>
  )
  const activeOnboarding = onboarding ?? (!treeLoading && !tree.isError && accounts.length === 0
    ? (() => {
        const mode: OnboardingMode = hadAccounts || isOnboardingCompleted(webInstanceId) ? 'readd' : 'firstRun'
        const skipWelcome = mode === 'firstRun' && hasPendingWebPostSetupOnboarding(webInstanceId)
        return { mode, initialAct: (mode === 'firstRun' && !skipWelcome ? 'welcome' : 'account') as OnboardingAct }
      })()
    : null)
  if (activeOnboarding) {
    return (
      <>
        <OnboardingStage
          client={client}
          initialAct={activeOnboarding.initialAct}
          mode={activeOnboarding.mode}
          accounts={displayAccounts}
          syncStates={currentSyncStates}
          leaving={onboardingLeaving}
          webInstanceId={webInstanceId}
          onAccountCreated={() => { refreshAccounts() }}
          onOpenSettings={openSettings}
          onComplete={finishOnboarding}
        />
        {dialog}
      </>
    )
  }
  const showAccountBadges = (!selectedAccountId || globalSearchActive) && mailView && profileAccounts.length > 1
  // Drafts and outbox are not searched; the title-bar search then speaks for the inbox.
  const searchMailbox = !mailView ? mailboxTitle(INITIAL_MAILBOX) : contactView
    ? contactView.name ?? contactView.address
    : activeMailbox.kind === 'folder'
      ? `${accounts.find((account) => account.id === activeMailbox.folder.accountId)?.displayName ?? ''} · ${folderLabel(activeMailbox.folder)}`
      : selectedAccountId
        ? `${accounts.find((account) => account.id === selectedAccountId)?.displayName ?? ''} · ${baseTitle}`
        : baseTitle
  const currentSearchScope = activeProfile && !explicitLocalFolder ? `${activeProfile.name} · ${searchMailbox}` : searchMailbox
  const allMailSearchScope = activeProfile ? `${activeProfile.name} · ${t('mail:allMail')}` : t('mail:allMail')
  const inactiveSearchScope = !preferCurrentSearchScope && preferredSearchScope === 'all' ? allMailSearchScope : currentSearchScope
  const listLoadError = tree.isLoadingError ? errorText(tree.error)
    : list.isLoadingError ? errorText(list.error) : null

  const selectMailbox = showMailbox
  // A search or a found message belongs to a mail list: leave the local views for it.
  const leaveLocalView = () => { if (!mailView) setMailbox({ kind: 'unified', role: 'inbox' }) }
  const selectedDraft = listedDrafts?.some((draft) => draft.id === draftChoice) ? draftChoice : null
  const selectedOutbox = listedOutbox?.find((item) => item.id === outboxChoice) ?? null
  const selectedAccount = selectedAccountId ? (accounts.find((account) => account.id === selectedAccountId) ?? null) : null
  const headerScopeAccount = selectedAccount
    ? (selectedAccount.authentication.kind === 'local' ? null : selectedAccount)
    : activeProfile
      ? { displayName: activeProfile.name, emailAddress: activeProfile.name, color: activeProfile.color }
      : null
  const headerScopeName = selectedAccount
    ? (selectedAccount.authentication.kind === 'local' ? t('mail:localFolders') : undefined)
    : activeProfile
      ? undefined
      : t('profiles:allAccounts')

  const headerScopeSpec = ((): {
    options: AccountScopeOption[]
    targetsByAccountId: Map<string, Mailbox>
    allTarget: Mailbox
    preserveCategoryView: boolean
  } | undefined => {
    if (globalSearchActive || contactView) return undefined
    const remoteProfileAccounts = profileAccounts.filter((account) => account.authentication.kind !== 'local')
    if (remoteProfileAccounts.length < 2) return undefined

    const allLabel = activeProfile
      ? t('mail:accountScopeAllInProfile', { name: activeProfile.name })
      : t('profiles:allAccounts')
    const allColor = activeProfile?.color ?? null
    const formatCount = (count: number, known = true) => (!known ? '—' : count > 0 ? String(count) : null)

    const buildSpec = (
      entries: Array<{ account: Account; badge: string | null; target: Mailbox }>,
      allTarget: Mailbox,
      allBadge: string | null,
      preserveCategoryView = false,
    ) => {
      if (entries.length < 2) return undefined
      const options: AccountScopeOption[] = [
        { accountId: null, label: allLabel, color: allColor, badge: allBadge },
        ...entries.map(({ account, badge }) => ({
          accountId: account.id,
          label: account.displayName,
          subtitle: account.emailAddress,
          color: account.color,
          badge,
        })),
      ]
      const targetsByAccountId = new Map(entries.map(({ account, target }) => [account.id, target]))
      return { options, targetsByAccountId, allTarget, preserveCategoryView }
    }

    // 1. Inbox (Unified Inbox, single-account remote Inbox, and Focused Inbox category sub-views)
    if (
      (activeMailbox.kind === 'unified' && activeMailbox.role === 'inbox')
      || (activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'inbox' && activeMailbox.folder.origin === 'remote')
    ) {
      const entries = remoteProfileAccounts.flatMap((account) => {
        const folder = profileFolders.find((item) => item.accountId === account.id && item.selectable && item.origin === 'remote' && item.role === 'inbox')
        if (!folder) return []
        return [{
          account,
          folder,
          badge: showingCategoryList ? null : formatCount(folder.unreadCount, folder.countsKnown),
          target: { kind: 'folder', folder } as Mailbox,
        }]
      })
      const allKnown = entries.every((entry) => entry.folder.countsKnown)
      const allUnread = entries.reduce((sum, entry) => sum + entry.folder.unreadCount, 0)
      return buildSpec(
        entries,
        { kind: 'unified', role: 'inbox' },
        showingCategoryList ? null : formatCount(allUnread, allKnown),
        Boolean(showingCategoryList),
      )
    }

    // 2. Sent (Unified Sent & single-account remote Sent)
    if (
      (activeMailbox.kind === 'unified' && activeMailbox.role === 'sent')
      || (activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'sent' && activeMailbox.folder.origin === 'remote')
    ) {
      const entries = remoteProfileAccounts.flatMap((account) => {
        const folder = profileFolders.find((item) => item.accountId === account.id && item.origin === 'remote' && item.selectable && item.role === 'sent')
        if (!folder) return []
        return [{ account, badge: null, target: { kind: 'folder', folder } as Mailbox }]
      })
      return buildSpec(entries, { kind: 'unified', role: 'sent' }, null)
    }

    // 3. Unread (match sidebar `unreadByAccount`: partition visible folder tree so Gmail virtualSummary & hidden subtrees are excluded)
    if (activeMailbox.kind === 'unread') {
      let allKnown = true
      let allUnread = 0
      const entries = remoteProfileAccounts.map((account) => {
        const visibleTree = partitionFolderTree(profileFolders.filter((item) => item.accountId === account.id)).visible
        const known = visibleTree.every((node) => node.countsKnown)
        const unread = visibleTree.reduce((sum, node) => sum + node.unreadWithChildren, 0)
        if (!known) allKnown = false
        allUnread += unread
        return {
          account,
          badge: formatCount(unread, known),
          target: { kind: 'unread', accountId: account.id } as Mailbox,
        }
      })
      return buildSpec(entries, { kind: 'unread' }, formatCount(allUnread, allKnown))
    }

    // 4. Starred
    if (activeMailbox.kind === 'starred') {
      const entries = remoteProfileAccounts.map((account) => ({
        account,
        badge: null,
        target: { kind: 'starred', accountId: account.id } as Mailbox,
      }))
      return buildSpec(entries, { kind: 'starred' }, null)
    }

    // 5. Archived (local archive or server archive)
    if (activeMailbox.kind === 'archived') {
      if (serverArchive) {
        const entries = remoteProfileAccounts.flatMap((account) => {
          const folder = profileFolders.find((item) => item.accountId === account.id && item.origin === 'remote' && item.selectable && (Boolean(item.serverArchiveTarget) || item.role === 'archive'))
          if (!folder) return []
          return [{
            account,
            folder,
            badge: folder.virtualSummary ? null : formatCount(folder.unreadCount, folder.countsKnown),
            target: { kind: 'archived', accountId: account.id, source: activeMailbox.source } as Mailbox,
          }]
        })
        const countable = entries.filter((entry) => !entry.folder.virtualSummary)
        const allKnown = countable.length > 0 && countable.every((entry) => entry.folder.countsKnown)
        const allUnread = countable.reduce((sum, entry) => sum + entry.folder.unreadCount, 0)
        return buildSpec(entries, { kind: 'archived', accountId: null, source: activeMailbox.source }, countable.length > 0 ? formatCount(allUnread, allKnown) : null)
      }
      const entries = remoteProfileAccounts.flatMap((account) => {
        const folder = profileFolders.find((item) => item.accountId === account.id && item.origin === 'remote' && item.selectable && item.role === 'inbox')
        if (!folder) return []
        return [{
          account,
          unread: folder.archivedUnreadCount,
          badge: formatCount(folder.archivedUnreadCount, true),
          target: { kind: 'archived', accountId: account.id, source: activeMailbox.source } as Mailbox,
        }]
      })
      const allUnread = entries.reduce((sum, entry) => sum + entry.unread, 0)
      return buildSpec(entries, { kind: 'archived', accountId: null, source: activeMailbox.source }, formatCount(allUnread, true))
    }

    // 6. Snoozed / Reminders (only include accounts with active reminders or the currently selected account; inbox folder is optional for watchReply reminders)
    if (activeMailbox.kind === 'snoozed') {
      const entries = remoteProfileAccounts.flatMap((account) => {
        const folder = profileFolders.find((item) => item.accountId === account.id && item.origin === 'remote' && item.selectable && item.role === 'inbox')
        const entry = reminders.snapshot.accounts.find((item) => item.accountId === account.id)
        const count = Math.max(folder?.snoozedCount ?? 0, (entry?.dueCount ?? 0) + (entry?.upcomingCount ?? 0))
        if (count === 0 && activeMailbox.accountId !== account.id) return []
        return [{
          account,
          count,
          badge: formatCount(count, true),
          target: { kind: 'snoozed', accountId: account.id } as Mailbox,
        }]
      })
      const total = Math.max(totalSnoozedCount(profileFolders, null), reminders.totalCount)
      return buildSpec(entries, { kind: 'snoozed', accountId: null }, formatCount(total, true))
    }

    // 7. Set Aside (only include accounts with active items or the currently selected account)
    if (activeMailbox.kind === 'setAside') {
      const entries = remoteProfileAccounts.flatMap((account) => {
        const folder = profileFolders.find((item) => item.accountId === account.id && item.origin === 'remote' && item.selectable && item.role === 'inbox')
        if (!folder) return []
        const count = folder.setAsideCount ?? 0
        if (count === 0 && activeMailbox.accountId !== account.id) return []
        return [{
          account,
          count,
          badge: formatCount(count, true),
          target: { kind: 'setAside', accountId: account.id } as Mailbox,
        }]
      })
      const total = totalSetAsideCount(profileFolders, null)
      return buildSpec(entries, { kind: 'setAside', accountId: null }, formatCount(total, true))
    }

    // 8. Drafts
    if (activeMailbox.kind === 'drafts') {
      let total = 0
      const entries = remoteProfileAccounts.map((account) => {
        const count = draftCountsByAccount[account.id] ?? 0
        total += count
        return {
          account,
          badge: formatCount(count, true),
          target: { kind: 'drafts', accountId: account.id } as Mailbox,
        }
      })
      return buildSpec(entries, { kind: 'drafts' }, formatCount(total, true))
    }

    // 9. Outbox (only include accounts with queued/failed items or the currently selected account)
    if (activeMailbox.kind === 'outbox') {
      let total = 0
      const entries = remoteProfileAccounts.flatMap((account) => {
        const count = outboxCountsByAccount[account.id] ?? 0
        total += count
        if (count === 0 && activeMailbox.accountId !== account.id) return []
        return [{
          account,
          badge: formatCount(count, true),
          target: { kind: 'outbox', accountId: account.id } as Mailbox,
        }]
      })
      return buildSpec(entries, { kind: 'outbox' }, formatCount(total, true))
    }

    // 10. Blocked senders
    if (activeMailbox.kind === 'blocked') {
      const entries = remoteProfileAccounts.map((account) => ({
        account,
        badge: null,
        target: { kind: 'blocked', accountId: account.id } as Mailbox,
      }))
      return buildSpec(entries, { kind: 'blocked' }, null)
    }

    return undefined
  })()

  const headerScopeControl: AccountScopeControl | undefined = headerScopeSpec
    ? {
        selectedAccountId,
        options: headerScopeSpec.options,
        onSelect: (nextAccountId) => {
          if ((selectedAccountId ?? null) === nextAccountId) return
          const target = nextAccountId
            ? headerScopeSpec.targetsByAccountId.get(nextAccountId)
            : headerScopeSpec.allTarget
          if (!target) return
          exitAnySelection()
          if (openedState?.previewOnly && nextAccountId && openedState.accountId !== nextAccountId) {
            closeReader()
          }
          showMailbox(target, headerScopeSpec.preserveCategoryView ? { preserveCategoryView: true } : undefined)
        },
      }
    : undefined

  // Dedicated scope state for Subscription Manager so switching accounts works
  // even when opened from non-Inbox folders via Cmd/Ctrl+K and never exits the view.
  const remoteProfileAccounts = profileAccounts.filter((account) => account.authentication.kind !== 'local')
  const effectiveSubscriptionAccountId = subscriptionAccountId && remoteProfileAccounts.some((account) => account.id === subscriptionAccountId)
    ? subscriptionAccountId
    : null
  const subscriptionSelectedAccount = effectiveSubscriptionAccountId
    ? remoteProfileAccounts.find((account) => account.id === effectiveSubscriptionAccountId) ?? null
    : null
  const subscriptionScopeAccount = subscriptionSelectedAccount
    ? subscriptionSelectedAccount
    : activeProfile
      ? { displayName: activeProfile.name, emailAddress: activeProfile.name, color: activeProfile.color }
      : null
  const subscriptionScopeName = subscriptionSelectedAccount
    ? undefined
    : activeProfile
      ? undefined
      : t('profiles:allAccounts')
  const subscriptionScopeControl: AccountScopeControl | undefined = remoteProfileAccounts.length >= 2
    ? {
        selectedAccountId: effectiveSubscriptionAccountId,
        options: [
          {
            accountId: null,
            label: activeProfile
              ? t('mail:accountScopeAllInProfile', { name: activeProfile.name })
              : t('profiles:allAccounts'),
            color: activeProfile?.color ?? null,
            badge: null,
          },
          ...remoteProfileAccounts.map((account) => ({
            accountId: account.id,
            label: account.displayName,
            subtitle: account.emailAddress,
            color: account.color,
            badge: null,
          })),
        ],
        onSelect: (nextAccountId) => {
          if (effectiveSubscriptionAccountId === nextAccountId) return
          subscriptionManagerRef.current?.clearSelection()
          setSubscriptionSelecting(false)
          setSubscriptionAccountId(nextAccountId)
          if (nextAccountId !== null && opened && opened.accountId !== nextAccountId) {
            closeReader()
          }
        },
      }
    : undefined

  // What the next message to the assistant is about: the draft being written, the emails picked in
  // the list, the draft previewed, or the email open in the reader (ai-chat-ui.md 5.1).
  const draftSubject = (id: string) => drafts.data?.find((draft) => draft.id === id)?.subject.trim() || t('mail:noSubject')
  const activeComposerDraft = (inlineShown || (floatingShown && !inline.minimized)) ? inline.current : null
  const assistantView: AssistantView | null = activeComposerDraft
    ? { context: { type: 'draft', draftId: activeComposerDraft.draftId }, label: draftSubject(activeComposerDraft.draftId) }
    : selecting && selection.items.length > 0
      ? { context: { type: 'emails', emailIds: selection.items.slice(0, 20).map((item) => item.id) }, label: t('ai:island.selected', { count: selection.items.length }) }
      : activeMailbox.kind === 'drafts'
        ? selectedDraft ? { context: { type: 'draft', draftId: selectedDraft }, label: draftSubject(selectedDraft) } : null
        : mailView && opened && !readerHidden
          ? { context: { type: 'email', emailId: opened.id }, label: body.email?.summary.subject.trim() || t('mail:noSubject') }
          : null
  // The inline and floating composers have their own AI button and sit at the bottom-right, so the capsule steps aside.
  const capsuleShown = assistant.usable && !nowPage && activeMailbox.kind !== 'contacts' && !assistantShown && layoutReady && !inlineShown && !floatingShown
  // What the capsule's suggestions may name: the sender of the open email, else of the newest unread one listed.
  const capsuleFacts = {
    sender: assistantView?.context.type === 'email'
      ? (body.email ? body.email.summary.from.name || body.email.summary.from.address : null)
      : (() => { const unread = emails.find((email) => !email.isRead); return unread ? unread.from.name || unread.from.address : null })(),
    count: selection.items.length,
  }
  const excludedAiAccounts = new Set(settingsQuery.data?.settings.assistant.excludedAccounts ?? [])
  const askAssistant = (message: string, context?: ChatContext | null) => {
    setAssistantAsk((current) => ({ message, context, key: (current?.key ?? 0) + 1 }))
    openAssistant()
  }
  const handleAiCreateRule = (email: EmailSummary) => {
    if (!assistant.usable || email.localOnly || excludedAiAccounts.has(email.accountId)) return
    if (selecting && selection.items.length > 1 && selection.items.some((item) => item.id === email.id)) {
      const otherIds = selection.items
        .filter((item) => item.id !== email.id && !item.localOnly && !excludedAiAccounts.has(item.accountId))
        .map((item) => item.id)
      const emailIds = [email.id, ...otherIds].slice(0, 20)
      if (emailIds.length > 1) {
        askAssistant(t('ai:suggest.emails.createRule'), { type: 'emails', emailIds })
        return
      }
      askAssistant(t('ai:suggest.email.createRule'), { type: 'email', emailId: email.id })
      return
    }
    askAssistant(t('ai:suggest.email.createRule'), { type: 'email', emailId: email.id })
  }
  const askAssistantSelection = (selection: string, targetEmail?: EmailSummary) => {
    const trimmed = selection.trim()
    if (!trimmed) return
    if (targetEmail && opened?.id !== targetEmail.id) {
      activateInThread(targetEmail)
    }
    const quoted = `${trimmed.split(/\r?\n/).map((line) => `> ${line}`).join('\n')}\n\n`
    setAssistantPrefill((current) => ({ text: quoted, key: (current?.key ?? 0) + 1 }))
    openAssistant()
  }
  const searchBodySelection = (query: string) => {
    const trimmed = query.trim()
    if (!trimmed) return
    leaveLocalView()
    setCategoryView(null)
    setSubscriptionsView(false)
    if (oneAtATime) setOpened(null)
    setSearch({ text: trimmed, date: null, scope: !preferCurrentSearchScope ? preferredSearchScope : 'current' })
  }

  const toggleReader = () => setReaderCollapsed(!readerCollapsed)
  // Only the user's own drags are saved, and not while the reader is folded away
  // (the list then fills the window, which is not the width to come back to).
  const saveListWidth = (_layout: unknown, meta: { isUserInteraction?: boolean } | undefined) => {
    if (singlePane || !meta?.isUserInteraction || readerPanel.current?.isCollapsed()) return
    const width = listPanel.current?.getSize().inPixels
    if (width === undefined) return
    const next = clampListWidth(width)
    if (next !== listWidth) saveLayout({ listWidth: next })
  }

  const changeAccountColor = async (account: Account, color: string | null) => {
    if (account.color === color) return
    try {
      await client.updateProfile({
        accountId: account.id,
        profile: {
          displayName: account.displayName,
          color,
          senderName: account.senderName,
          useProviderIcon: account.useProviderIcon,
          syncWindow: account.syncWindow,
          syncInterval: account.syncInterval ?? null,
          offlineWindow: account.offlineWindow ?? null,
        },
      })
      refreshAccounts()
    } catch (cause) {
      toast.error(t('mail:accountMenu.colorUpdateFailed'), { description: errorText(cause) })
    }
  }

  // What the full sidebar and its icon rail both show.
  const sidebarProps = {
    profileScopeKey: activeProfileId ?? 'all',
    accounts: navAccounts,
    folders: navFolders,
    syncStates: currentSyncStates,
    defaultNetworkRoute: settingsQuery.data?.settings.network.route,
    mailbox: activeMailbox,
    onSelect: selectMailbox,
    onOpenAccounts: (accountId?: string) => setAccountsTarget(accountId ? { accountId } : {}),
    onOpenSettings: () => openSettings(),
    onOpenWebAccount: () => setSettings({ section: 'webAccount' }),
    onCompose: (intent?: OpenIntent) => void compose.compose(intent),
    composing: compose.busy,
    draftCount,
    draftCountsByAccount,
    outboxCount,
    outboxCountsByAccount,
    reminders: reminders.snapshot,
    showBlocked: senderRules.blockedCount > 0 || blockedView,
    onRefresh: (accountId: string) => client.refreshSync(accountId),
    onReorderAccounts: settingsQuery.data
      ? async (visibleAccountIds: string[]) => {
          const nextOrder = mergeAccountOrder(
            remoteAccounts.map((account) => account.id),
            visibleAccountIds,
          )
          const patch = accountGroups.length > 0
            ? (() => {
                const synced = syncAccountTreeWithAccountOrder({
                  allRemoteAccounts: remoteAccounts,
                  accountOrder: nextOrder,
                  accountGroups,
                  accountTreeOrder,
                })
                return {
                  accountOrder: synced.accountOrder,
                  accountGroups: synced.accountGroups,
                  accountTreeOrder: synced.accountTreeOrder,
                }
              })()
            : (accountTreeOrder.length > 0 ? { accountOrder: nextOrder, accountTreeOrder: [] } : { accountOrder: nextOrder })
          try {
            await updateLayout.mutateAsync(patch)
          } catch (cause) {
            toast.error(t('accounts:accountOrderNotSaved'), { description: errorText(cause) })
            throw cause
          }
        }
      : undefined,
    allRemoteAccounts: remoteAccounts,
    accountGroups,
    accountTreeOrder,
    onUpdateAccountGroups: settingsQuery.data ? saveAccountGroups : undefined,
    onOpenAccountGroupDialog: settingsQuery.data ? setAccountGroupDialog : undefined,
    onGroupAccountsByProvider: settingsQuery.data ? runGroupByProvider : undefined,
    onDissolveAccountGroup: settingsQuery.data ? runDissolveAccountGroup : undefined,
    onDissolveAllAccountGroups: settingsQuery.data ? runDissolveAllAccountGroups : undefined,
    onChangeAccountColor: changeAccountColor,
    notificationsEnabled: settingsQuery.data?.settings.notifications.enabled ?? false,
    mutedAccountIds: settingsQuery.data?.settings.notifications.mutedAccounts,
    onToggleAccountMute: settingsQuery.data
      ? (account: Account, muted: boolean) => {
          const current = settingsQuery.data?.settings.notifications.mutedAccounts
          if (!current) return
          const next = new Set(current)
          if (muted) next.add(account.id)
          else next.delete(account.id)
          updateNotifications.mutate(
            { mutedAccounts: [...next].sort() },
            {
              onSuccess: () => {
                toast.success(
                  muted
                    ? t('mail:accountMenu.notificationsMuted', { name: account.displayName })
                    : t('mail:accountMenu.notificationsUnmuted', { name: account.displayName }),
                )
              },
              onError: (cause) => {
                toast.error(t('mail:accountMenu.notificationsUpdateFailed'), { description: errorText(cause) })
              },
            },
          )
        }
      : undefined,
    client,
    onFoldersChanged: refreshAccounts,
    onMarkScopeRead: requestScopedMarkRead,
    tags: mailTags.tags,
    onCreateTag: mailTags.createTag,
    onUpdateTag: mailTags.updateTag,
    onDeleteTag: mailTags.deleteTag,
    onReorderTags: async (tagIds: string[]) => { await mailTags.reorderTags(tagIds) },
    onCreateRuleFromTag: (tag: MailTag) => setSettings({
      section: 'contacts',
      contactsTab: 'incoming',
      ruleDraft: { addTagIds: [tag.id], nameSuggestion: tag.name },
    }),
    offlineStatuses,
    globalOfflineActive: (settingsQuery.data?.settings.mail.offlineWindow ?? 'off') !== 'off',
    sidebar: settingsQuery.data?.settings.layout.sidebar,
    onUpdateSidebar: (sidebar: SidebarSettings) => updateLayout.mutate({ sidebar }),
    onCustomizeSidebar: () => setSettings({ section: 'appearance', appearanceSection: 'sidebar' }),
    sidebarMotion,
    sidebarFolderStyle,
  }

  return (
    <>
      {/* The assistant conversation lives here, above the views, so it survives leaving the Now page. */}
      <AssistantChatProvider client={client}>
      <AvatarSourceProvider client={client} enabled={senderAvatars}>
      <ContactDirectoryProvider client={client}>
      <MailDndContext.Provider value={mailDndValue}>
      <DragDropProvider
        sensors={[MAIL_POINTER_SENSOR]}
        plugins={(defaults) => defaults.filter((plugin) => plugin !== Accessibility)}
        onDragStart={({ operation: { source } }) => {
          if (source?.type === MAIL_DRAG_TYPE) {
            const data = source.data as MailDragData | undefined
            if (data?.kind === 'mail-item') {
              setActiveMailDrag({ items: data.items, label: data.label, fromSelection: data.fromSelection })
            }
          }
        }}
        onDragEnd={(event) => {
          setActiveMailDrag(null)
          if (event.canceled) return
          const source = event.operation.source
          const target = event.operation.target
          if (source?.type !== MAIL_DRAG_TYPE) return
          const sourceData = source.data as MailDragData | undefined
          const targetData = target?.data as SidebarDropData | undefined
          if (sourceData?.kind !== 'mail-item' || targetData?.kind !== 'sidebar-drop') return
          const outcome = resolveSidebarDrop(sourceData.items, targetData.target, accountsById, folders)
          if (!outcome) return
          const settleSelection: BatchSettle | undefined = sourceData.fromSelection
            ? ({ done, failed }) => {
                if (failed.length === 0) selection.exit()
                else if (done.length > 0) selection.keep(failed)
              }
            : undefined
          const toSelectedItems = (items: MailDragItem[]): import('@/generated/accounts').SelectedEmail[] => items.map((item) => ({
            id: item.id,
            accountId: item.accountId,
            folderId: item.folderId,
            isRead: item.isRead ?? false,
            isStarred: item.isStarred ?? false,
            archived: item.archived ?? false,
            ...(item.setAside ? { setAside: true } : {}),
            localOnly: item.localOnly ?? false,
            ...(item.tagIds ? { tagIds: [...item.tagIds] } : {}),
          }))
          if (outcome.kind === 'move') {
            if (outcome.target.role === 'trash') {
              const selected = toSelectedItems(outcome.items)
              if (resolveBatchSentPartition(selected)) {
                requestBatchDeleteWithSentPolicy(selected, settleSelection ?? (() => {}))
                return
              }
            }
            void moveEmail.moveTo(outcome.items, outcome.target, settleSelection)
            return
          }
          if (outcome.kind === 'moveByAccount') {
            const tasks: Promise<BatchResult>[] = outcome.moves.map(
              (group) => new Promise<BatchResult>((resolve) => {
                void moveEmail.moveTo(group.items, group.target, resolve)
              }),
            )
            if (outcome.unarchiveItems && outcome.unarchiveItems.length > 0) {
              const unarchiveSelected = toSelectedItems(outcome.unarchiveItems)
              tasks.push(
                new Promise<BatchResult>((resolve) => {
                  void archiveEmails(unarchiveSelected, false, () => true, resolve)
                }),
              )
            }
            if (outcome.unsetAsideItems && outcome.unsetAsideItems.length > 0) {
              const unsetAsideSelected = toSelectedItems(outcome.unsetAsideItems)
              tasks.push(
                new Promise<BatchResult>((resolve) => {
                  void unsetAsideMany(unsetAsideSelected, () => true, resolve)
                }),
              )
            }
            void Promise.all(tasks).then((results) => {
              if (!settleSelection) return
              const done = results.flatMap((result) => result.done)
              const failed = results.flatMap((result) => result.failed)
              settleSelection({ done, failed })
            })
            return
          }
          if (outcome.kind === 'copyToLocal') {
            void saveLocal.saveTo(outcome.emailIds, outcome.target.id, false).then((ok) => {
              if (ok && sourceData.fromSelection) selection.exit()
            })
            return
          }
          if (outcome.kind === 'trashBatch') {
            requestBatchDeleteWithSentPolicy(toSelectedItems(outcome.items), settleSelection ?? (() => {}))
            return
          }
          if (outcome.kind === 'archive' || outcome.kind === 'unarchive') {
            const archiving = outcome.kind === 'archive'
            if (!sourceData.fromSelection && outcome.items.length === 1 && outcome.items[0].id === sourceData.email.id) {
              void changeArchive(sourceData.email, archiving)
              return
            }
            void archiveEmails(toSelectedItems(outcome.items), archiving, () => true, settleSelection ?? (() => {}))
            return
          }
          if (outcome.kind === 'setAside' || outcome.kind === 'unsetAside') {
            const parking = outcome.kind === 'setAside'
            if (!sourceData.fromSelection && outcome.items.length === 1 && outcome.items[0].id === sourceData.email.id) {
              if (parking) handleSetAsideOne(sourceData.email)
              else handleUnsetAsideOne(sourceData.email)
              return
            }
            const selected = toSelectedItems(outcome.items)
            if (parking) void setAsideMany(selected, () => true, settleSelection ?? (() => {}))
            else void unsetAsideMany(selected, () => true, settleSelection ?? (() => {}))
            return
          }
          if (outcome.kind === 'star') {
            if (!sourceData.fromSelection && outcome.items.length === 1 && outcome.items[0].id === sourceData.email.id) {
              void setFlag(sourceData.email, 'starred', true)
              return
            }
            void setFlags(toSelectedItems(outcome.items), 'starred', true, settleSelection ?? (() => {}))
            return
          }
          if (outcome.kind === 'category') {
            const senderById = new Map<string, string>()
            if (!sourceData.email.threadGroup) {
              senderById.set(sourceData.email.id, sourceData.email.from.address)
            }
            for (const row of emails) {
              if (!row.threadGroup) senderById.set(row.id, row.from.address)
            }
            const senders = outcome.emailIds
              .map((id) => senderById.get(id) ?? '')
              .filter(Boolean)
            void categorizeEmails(outcome.emailIds, outcome.category, senders)
              .then(() => { if (sourceData.fromSelection) selection.exit() })
              .catch(() => undefined)
            return
          }
          void toggleTagForIds(outcome.emailIds, outcome.tagId, true, outcome.emailIds.length > 1)
            .then(() => { if (sourceData.fromSelection) selection.exit() })
            .catch(() => undefined)
        }}
      >
      <ShellLayout
        navLabel={t('mail:mailboxNavigation')}
        navWidth={navWidth}
        navCollapsed={navCollapsed}
        menuBlocked={menuBlocked}
        animateNavEntrance={navEntrance}
        leadingBrand={({ folded }) => <WebWorkbenchTitleBarBrand folded={folded} />}
        navActions={<>
          {switcher}
          <RefreshAllButton accounts={remoteAccounts} syncStates={currentSyncStates} onRefresh={(accountId) => client.refreshSync(accountId)} menuBlocked={menuBlocked} />
        </>}
        onNavChange={saveLayout}
        nav={<MailSidebar {...sidebarProps} loading={treeLoading} />}
        rail={<MailRail {...sidebarProps} loading={treeLoading} />}
        asideRoom={assistantShown ? { aside: assistantWidth, content: mailView ? READER_MIN : LIST_MIN + READER_MIN } : undefined}
        aside={assistantShown ? (overlay) => (
          <FailureBoundary area="assistant" onFailure={reportFailureTo(client)}>
          <AssistantIsland
            client={client}
            service={assistant.service}
            view={assistantView}
            width={assistantWidth}
            overlay={overlay}
            onWidthCommit={(width) => saveLayout({ assistantWidth: width })}
            onClose={() => {
              setAssistantOpen(false)
              setAssistantAsk(null)
              setAssistantPrefill(null)
            }}
            onOpenEmail={(email) => openOutsideProfile(email.accountId, () => openEmail(email))}
            onOpenDraft={openAssistantDraft}
            onOpenContact={(contactId) => openContactInWorkspace(contactId)}
            allAccountScope={activeProfileId !== null}
            accounts={displayAccounts}
            folders={folders}
            onSelectMailbox={(next) => {
              if (next.kind === 'folder' && next.folder.origin !== 'local') {
                openOutsideProfile(next.folder.accountId, () => selectMailbox(next))
              } else selectMailbox(next)
            }}
            focusToken={assistantFocus}
            ask={assistantAsk}
            onAskConsumed={(key) => {
              setAssistantAsk((current) => (current?.key === key ? null : current))
            }}
            prefill={assistantPrefill}
            onPrefillConsumed={(key) => {
              setAssistantPrefill((current) => (current?.key === key ? null : current))
            }}
          />
          </FailureBoundary>
        ) : undefined}
      >
        <TitleBarActions side="center">
          <MailSearch
            value={mailView ? effectiveSearch : EMPTY_SEARCH}
            scope={inactiveSearchScope}
            allScope={allMailSearchScope}
            categoriesById={mailCategories.categoriesById}
            tagsById={mailTags.tagsById}
            onOpen={() => openPalette('default')}
            onOpenAdvanced={() => openPalette(navAccounts.length > 0 ? 'advanced' : 'default')}
            onClear={() => setSearch(EMPTY_SEARCH)}
          />
        </TitleBarActions>
        <FailureBoundary area="app" onFailure={reportFailureTo(client)}>
          <RemindersTitleButton
            items={reminders.due}
            open={remindersPopoverOpen}
            onOpenChange={setRemindersPopoverOpen}
            weekStartsOn={weekStartsOn}
            busy={reminders.busy}
            onOpenItem={(item) => {
              openNotification({ accountId: item.accountId, emailId: item.emailId })
            }}
            onFollowUp={(item) => {
              openNotification({ accountId: item.accountId, emailId: item.emailId })
              void compose.respond(item.emailId, 'reply')
            }}
            onSnooze={(item, until) => {
              void reminders.snooze(item.id, until)
            }}
            onDismiss={(items) => {
              void reminders.dismiss({ reminderIds: items.map((entry) => entry.id) })
            }}
            onOpenAllRemindersView={() => {
              setReminderFilter('all')
              selectMailbox({ kind: 'snoozed', accountId: null })
            }}
          />
        </FailureBoundary>
        {(settingsQuery.data?.settings.notifications.remindersInAppBanner ?? true) && !remindersPopoverOpen && reminders.unseenDue.length > 0 && (
          <FailureBoundary area="app" onFailure={reportFailureTo(client)}>
            <ReminderTopBanner
              items={reminders.unseenDue}
              weekStartsOn={weekStartsOn}
              busy={reminders.busy}
              onOpen={(item) => {
                openNotification({ accountId: item.accountId, emailId: item.emailId })
              }}
              onFollowUp={(item) => {
                openNotification({ accountId: item.accountId, emailId: item.emailId })
                void compose.respond(item.emailId, 'reply')
              }}
              onSnooze={(item, until) => {
                void reminders.snooze(item.id, until)
              }}
              onDismiss={(items) => {
                void reminders.dismiss({ reminderIds: items.map((entry) => entry.id) })
              }}
              onCollapse={reminders.collapseBanner}
              onViewAll={() => setRemindersPopoverOpen(true)}
            />
          </FailureBoundary>
        )}
        <FailureBoundary area="e2eeSync" onFailure={reportFailureTo(client)}>
          <E2eeSyncTitleIcon client={client} />
        </FailureBoundary>
        <SyncTasksButton
          client={client}
          accounts={accounts}
          folders={folders}
          tasks={backfillTasks}
          offlineStatuses={offlineStatuses}
          onTasksChange={setBackfillTasks}
          onOpenOfflineStorage={() => setSettings({ section: 'offlineStorage' })}
        />
        <ReaderAddons slots={addons}>{({ translation }) => (
        <CommandPalette
          client={client}
          open={paletteOpen}
          onOpenChange={(nextOpen) => {
            setPaletteOpen(nextOpen)
            if (!nextOpen) setPaletteInitialView('default')
          }}
          initialView={paletteInitialView}
          scope={currentSearchScope}
          search={mailView ? effectiveSearch : EMPTY_SEARCH}
          now={now}
          scopeQuery={mailView ? {
            accountIds: underlyingListQuery.accountIds,
            folderId: underlyingListQuery.folderId,
            folderRole: underlyingListQuery.folderRole,
            archive: underlyingListQuery.archive,
            ...(underlyingListQuery.snooze ? { snooze: underlyingListQuery.snooze } : {}),
            ...(underlyingListQuery.setAside ? { setAside: underlyingListQuery.setAside } : {}),
            ...(underlyingListQuery.reminderFilter ? { reminderFilter: underlyingListQuery.reminderFilter } : {}),
            ...(underlyingListQuery.blocked ? { blocked: underlyingListQuery.blocked } : {}),
            ...(underlyingListQuery.priority !== undefined ? { priority: underlyingListQuery.priority } : {}),
            ...(underlyingListQuery.tagId ? { tagId: underlyingListQuery.tagId } : {}),
            starred: starredView ? true : null,
            excludeFolderRoles: underlyingListQuery.excludeFolderRoles,
            fromAddress: underlyingListQuery.fromAddress,
            unread: unreadView || effectiveFilter === 'unread' ? true : null,
          } : { folderRole: 'inbox', accountIds: profileAccountIds, unread: filter === 'unread' ? true : null }}
          allScope={allMailSearchScope}
          allScopeQuery={{
            accountIds: profileAccountIds,
            archive: 'include',
            snooze: 'include',
            setAside: 'include',
            blocked: 'exclude',
            excludeFolderRoles: STARRED_EXCLUDED_ROLES,
            unread: filter === 'unread' ? true : null,
            ...(globalPriorityFilter ? { priority: true } : {}),
          }}
          allSourceIdentity={globalSourceIdentity}
          preferCurrentScope={preferCurrentSearchScope}
          preferredScope={preferredSearchScope}
          onPreferredScopeChange={changePreferredSearchScope}
          showBlocked={senderRules.blockedCount > 0 || blockedView}
          onNewAccountGroup={showAccountGroupControls && accountGroups.length < MAX_ACCOUNT_GROUPS ? () => setAccountGroupDialog({ mode: 'create' }) : undefined}
          onGroupAccountsByProvider={showAccountGroupControls ? runGroupByProvider : undefined}
          canAutoGroupAccounts={Boolean(autoGroupPlan && autoGroupPlan.newGroups.length > 0)}
          categories={mailCategories.categories}
          tags={mailTags.tags}
          sourceIdentity={underlyingSourceIdentity}
          accounts={navAccounts}
          syncAccounts={remoteAccounts}
          folders={navFolders}
          profileCommands={settingsQuery.isSuccess ? [
            ...[...(showProfiles ? [{ id: null, name: t('profiles:allAccounts') }] : []), ...profiles].map(({ id, name }) => ({
              id: `profile:${id ?? 'all'}`, title: t('profiles:switchToProfile', { name }), run: () => selectProfile(id), preferExactMatch: true,
            })),
            { id: 'profile:new', title: t('profiles:newProfile'), run: newProfile },
            { id: 'profile:manage', title: t('profiles:manageProfiles'), run: manageProfiles },
          ] : undefined}
          onApplySearch={(next) => {
            leaveLocalView()
            setCategoryView(null)
            setSubscriptionsView(false)
            if (next.scope === 'all' && contact) {
              setContact(null)
              setSlide(null)
            }
            if (oneAtATime) setOpened(null)
            setSearch(next)
          }}
          onOpenEmail={(email, next) => {
            leaveLocalView()
            setCategoryView(null)
            setSubscriptionsView(false)
            if (next.scope === 'all' && contact) {
              setContact(null)
              setSlide(null)
            }
            setSearch(next)
            openEmail(email, undefined, { preferEntry: true })
          }}
          onCompose={() => void compose.compose()}
          onComposeTo={(recipient) => {
            const sanitized = sanitizeDraftRecipient(recipient)
            if (!sanitized) return
            void compose.compose({ accountId: selectedAccountId ?? undefined, prefill: { to: [sanitized] } })
          }}
          onComposeToGroup={(recipients) => {
            const sanitized = recipients
              .map((recipient) => sanitizeDraftRecipient(recipient))
              .filter((recipient): recipient is MailAddress => recipient !== null)
            if (sanitized.length === 0) return
            void compose.compose({ accountId: selectedAccountId ?? undefined, prefill: { to: sanitized } })
          }}
          onOpenContact={(contactId) => openContactInWorkspace(contactId, false)}
          onAskAi={askAi}
          onSnoozeCurrent={actionSummary && canSnoozeEmail(actionSummary, folders) ? () => setSnoozeDialog({
            emailIds: [actionSummary.id],
            currentUntil: actionSummary.snoozedUntil ?? null,
            isSetAside: Boolean(actionSummary.setAside),
            initialMode: 'presets',
            onDone: () => { if (!snoozedView) letGo(actionSummary) },
          }) : undefined}
          onUnsnoozeCurrent={actionSummary?.snoozedUntil ? () => handleUnsnoozeOne(actionSummary) : undefined}
          onSetAsideCurrent={actionSummary && !actionSummary.setAside && canSetAsideEmail(actionSummary, folders) ? () => handleSetAsideOne(actionSummary) : undefined}
          onUnsetAsideCurrent={actionSummary?.setAside ? () => handleUnsetAsideOne(actionSummary) : undefined}
          onWatchReplyCurrent={actionSummary && canWatchReplyEmail(actionSummary, folders, (item) => senderRules.isOwnAddress(item.from.address)) ? () => setWatchReplyDialog({
            emailIds: [actionSummary.id],
            currentUntil: actionSummary.watchReplyUntil ?? null,
            isWatching: Boolean(actionSummary.watchReplyUntil || actionSummary.watchReplyPending),
            initialMode: 'presets',
          }) : undefined}
          onUnwatchReplyCurrent={actionSummary && (actionSummary.watchReplyUntil || actionSummary.watchReplyPending) ? () => handleUnwatchReplyOne(actionSummary) : undefined}
          remindersTotal={reminders.totalCount}
          onEditAsNewCurrent={actionSummary ? () => void compose.respond(actionSummary.id, 'editAsNew') : undefined}
          onPrintCurrent={currentPrintTargets.length > 0 ? {
            label: t(isReaderThreadView && currentPrintTargets.length > 1 ? 'mail:printConversation' : 'mail:printMessage'),
            run: () => void printMessages(currentPrintTargets),
          } : undefined}
          onConnectAi={() => setAiSetupOpen(true)}
          onSelectMailbox={selectMailbox}
          onOpenCategory={openCategoryFromNow}
          onOpenSubscriptions={remoteAccounts.length > 0 ? openSubscriptionsManager : undefined}
          onOpenAccounts={() => setAccountsTarget({})}
          onAddAccount={() => setAddingAccount(true)}
          onOpenSettings={openSettings}
          translation={mailView && !selecting && !readerHidden && !inlineShown && translation?.available ? translation : null}
        />
        )}</ReaderAddons>
        {activeMailbox.kind === 'now' && layoutReady ? (
          <ReaderAddons slots={addons}>{({ verification }) => (
          <NowPage
            client={client}
            accounts={profileAccounts}
            accountIds={profileAccountIds}
            profileDefaultSenderId={activeProfile?.defaultSenderAccountId ?? null}
            folders={profileFolders}
            syncStates={currentSyncStates}
            draftCount={draftCount}
            drafts={visibleDrafts ?? []}
            outbox={visibleOutbox ?? []}
            onSelectMailbox={(next) => {
              if (isMailView(next)) setSearch(EMPTY_SEARCH)
              selectMailbox(next)
            }}
            onOpenUnread={openUnreadFromNow}
            onOpenPriority={openPriorityFromNow}
            onOpenCategory={openCategoryFromNow}
            onOpenSubscriptions={remoteAccounts.length > 0 ? openSubscriptionsManager : undefined}
            onOpenContact={openContactFromNow}
            onOpenSavedContact={(contactId) => openContactInWorkspace(contactId)}
            onOpenAccount={(accountId) => setAccountsTarget({ accountId })}
            onOpenEmail={(email) => openOutsideProfile(email.accountId, () => openFromNow(email))}
            onReplyEmail={(emailId, intent) => { void compose.respond(emailId, 'reply', intent) }}
            onOpenDraft={openAssistantDraft}
            onOpenSettings={setSettings}
            onMailto={handleMailto}
            onConnectAi={() => setAiSetupOpen(true)}
            focusInputToken={askToken}
            openConversation={nowHandoff}
            verification={verification ?? NO_VERIFICATION_CODES}
          />
          )}</ReaderAddons>
        ) : !layoutReady ? (
          // The saved list width is only read when the group mounts, so it waits for the settings.
          <div className="min-h-0 flex-1 bg-mail-list" />
        ) : activeMailbox.kind === 'contacts' ? (
          <ContactsWorkspace
            client={client}
            accounts={displayAccounts}
            accountIds={activeProfileId && profileAccountIds ? profileAccountIds : undefined}
            weekStartsOn={weekStartsOn}
            listWidth={contactsListWidth}
            onListWidthChange={(width) => saveLayout({ contactsListWidth: width })}
            sessionState={contactsSession}
            onSessionStateChange={setContactsSession}
            onComposeTo={(recipient) => {
              const sanitized = sanitizeDraftRecipient(recipient)
              if (!sanitized) return
              void compose.compose({
                accountId: selectedAccountId ?? undefined,
                prefill: { to: [sanitized] },
              })
            }}
            onComposeToGroup={(recipients) => {
              const sanitized = recipients
                .map((recipient) => sanitizeDraftRecipient(recipient))
                .filter((recipient): recipient is MailAddress => recipient !== null)
              if (sanitized.length === 0) return
              void compose.compose({
                accountId: selectedAccountId ?? undefined,
                prefill: { to: sanitized },
              })
            }}
            onOpenEmail={(email, person) => openOutsideProfile(email.accountId, () => {
              if (person?.address) {
                setContactReturnTarget({ label: person.returnLabel || person.name || person.address })
                setSearch(EMPTY_SEARCH)
                setFilter('all')
                setMailbox({ kind: 'unified', role: 'inbox' })
                openContactView({ name: person.name, address: person.address })
                openEmail({ id: email.id, accountId: email.accountId }, undefined, { preferEntry: true })
              } else {
                openFromNow(email)
              }
            })}
            onViewContactMail={(person) => {
              // The contact view lives inside the mail panels, so leave the Contacts workspace first.
              setContactReturnTarget({ label: person.returnLabel || person.name || person.address })
              setSearch(EMPTY_SEARCH)
              setFilter('all')
              setMailbox({ kind: 'unified', role: 'inbox' })
              openContactView({ name: person.name, address: person.address })
              if (oneAtATime) closeReader()
            }}
            onOpenOpenPgpSettings={() => setSettings({ section: 'encryption' })}
          />
        ) : (
        <ResizablePanelGroup
          orientation="horizontal"
          disabled={singlePane}
          elementRef={readerGroup}
          className={cn(
            'min-h-0',
            // The panels share one flex row, so easing their grow ratio folds the
            // reader away on the sidebar rail's own 260ms curve.
            readerFold && '[&>[data-panel]]:transition-[flex-grow] [&>[data-panel]]:duration-[260ms] [&>[data-panel]]:ease-[cubic-bezier(0.23,1,0.32,1)] motion-reduce:[&>[data-panel]]:transition-none',
            // Both panels keep their layout and scroll containers in single-pane mode.
            singlePane && 'grid! grid-cols-[minmax(0,1fr)] grid-rows-[minmax(0,1fr)] [&>[data-panel]]:col-start-1 [&>[data-panel]]:row-start-1 [&>[aria-hidden=true]]:invisible',
          )}
          onLayoutChanged={saveListWidth}
        >
          <ResizablePanel
            data-slot="workbench-list"
            elementRef={listElement}
            panelRef={listPanel}
            defaultSize={listWidth}
            minSize={LIST_MIN}
            // Dedicated opaque compositing layer so reader mount/iframe/animation
            // churn inside the shared Island does not flip list font smoothing on 1x macOS displays.
            className="isolate bg-mail-list [contain:layout_paint] [transform:translateZ(0)]"
            tabIndex={singlePane ? -1 : undefined}
            inert={listHidden || undefined}
            aria-hidden={listHidden || undefined}
          >
            {activeMailbox.kind === 'drafts' ? (
              <DraftList
                client={client}
                selection={draftSelection}
                drafts={listedDrafts}
                loading={drafts.isPending}
                error={drafts.isLoadingError ? errorText(drafts.error) : null}
                accounts={!selectedAccountId && profileAccounts.length > 1 ? profileAccounts : null}
                scopeAccount={headerScopeAccount}
                scopeName={headerScopeName}
                scopeControl={headerScopeControl}
                selectedId={selectedDraft}
                listDensity={listDensity}
                listDividers={listDividers}
                mailboxLabel={mailboxLabel}
                onSelect={(id) => { leaveInlineFor(); setDraftChoice(id); if (readerCollapsed) setReaderCollapsed(false) }}
              />
            ) : activeMailbox.kind === 'outbox' ? (
              <OutboxList
                client={client}
                selection={outboxSelection}
                items={listedOutbox}
                loading={outbox.isPending}
                error={outbox.isLoadingError ? errorText(outbox.error) : null}
                accounts={!selectedAccountId && profileAccounts.length > 1 ? profileAccounts : null}
                scopeAccount={headerScopeAccount}
                scopeName={headerScopeName}
                scopeControl={headerScopeControl}
                selectedId={selectedOutbox?.id ?? null}
                listDensity={listDensity}
                listDividers={listDividers}
                mailboxLabel={mailboxLabel}
                onSelect={(id) => { leaveInlineFor(); setOutboxChoice(id); if (readerCollapsed) setReaderCollapsed(false) }}
              />
            ) : subscriptionsView ? (
              <div
                key="subscriptions-manager"
                data-slot="list-pane"
                className={cn('h-full min-h-0', slide && !reducedMotion && listSlideClass(slide))}
              >
                <SubscriptionManagerPane
                  ref={subscriptionManagerRef}
                  client={client}
                  scope={{
                    accountId: effectiveSubscriptionAccountId,
                    accountIds: effectiveSubscriptionAccountId ? null : profileAccountIds,
                  }}
                  accounts={profileAccounts}
                  scopeAccount={subscriptionScopeAccount}
                  scopeName={subscriptionScopeName}
                  scopeControl={subscriptionScopeControl}
                  selectedEmailId={opened?.id ?? null}
                  onBack={closeSubscriptionsManager}
                  onSelectSubscription={(item) => {
                    if (item.sampleEmailId) {
                      openEmail({ id: item.sampleEmailId, accountId: item.accountId }, undefined, { preferEntry: true })
                    } else {
                      setSubscriptionsView(false)
                      setSubscriptionSelecting(false)
                      openScopedContactView({
                        address: item.senderAddress,
                        name: item.senderName,
                        accountId: item.accountId,
                      })
                    }
                  }}
                  onMailto={handleMailto}
                  onBlockSender={(address) => blockAddress({ name: null, address })}
                  onCleanedUp={handleSubscriptionsCleanedUp}
                  onSelectingChange={setSubscriptionSelecting}
                  onSelectAllAvailableChange={setSubscriptionSelectAllAvailable}
                />
              </div>
            ) : (
            // The whole pane content slides as one piece on a base <-> category <-> contact switch; the
            // key replays it per view. Never the virtual rows themselves.
            <div
              key={contactView ? `contact:${contactView.address.toLowerCase()}:${contactView.senderName?.toLowerCase() ?? ''}:${contactView.subject ?? ''}:${contactView.folderGroup ? 'folder' : ''}` : activeCategoryView ? `category:${activeCategoryView}` : 'base'}
              data-slot="list-pane"
              className={cn('h-full min-h-0', slide && !reducedMotion && listSlideClass(slide))}
            >
            <ReaderAddons slots={addons}>{({ verification }) => (
            <EmailList
              canDragEmails={!(activeMailbox.kind === 'folder' && activeMailbox.folder.role === 'drafts')}
              verification={verification ?? undefined}
              onRequestPreviews={requestPreviews}
              onWarmBody={warmBody}
              onPrefetchEmail={prefetchEmail}
              title={globalSearchActive ? t('mail:allMail') : contactView ? contactView.name ?? contactView.address : activeCategoryView ? categoryLabel(activeCategoryView) : baseTitle}
              account={globalSearchActive
                ? (activeProfile ? { displayName: activeProfile.name, emailAddress: activeProfile.name, color: activeProfile.color } : null)
                : headerScopeAccount}
              accountName={globalSearchActive
                ? (activeProfile ? undefined : t('profiles:allAccounts'))
                : headerScopeName}
              accountScopeControl={headerScopeControl}
              contact={!globalSearchActive && contactView ? {
                folderGroup: contactView.folderGroup,
                name: contactView.name,
                subject: contactView.subject,
                address: contactView.address,
                senderName: contactView.senderName,
                backTitle: contactReturnTarget
                  ? t('contacts:returnToContact', { name: contactReturnTarget.label })
                  : activeCategoryView
                    ? categoryLabel(activeCategoryView)
                    : baseTitle,
                onBack: leaveContact,
              } : undefined}
              categoryHeading={!globalSearchActive && showingCategoryList ? {
                category: showingCategoryList,
                categoryDef: mailCategories.categoriesById.get(showingCategoryList) ?? null,
                title: categoryLabel(showingCategoryList),
                backTitle: baseTitle,
                unreadCount: emails.reduce((sum, item) => sum + (item.senderGroup ? item.senderGroup.unread : item.isRead ? 0 : 1), 0),
                countsKnown: !list.hasNextPage,
                onBack: leaveCategoryView,
                onManageSubscriptions: showingCategoryList === 'newsletters' ? openSubscriptionsManager : undefined,
                onMarkAllRead: () => requestScopedMarkRead({
                  scope: { kind: 'inboxCategory', category: showingCategoryList, accountId: selectedAccountId, focusedOnly: false },
                  label: categoryLabel(showingCategoryList),
                  unreadCount: emails.reduce((sum, item) => sum + (item.senderGroup ? item.senderGroup.unread : item.isRead ? 0 : 1), 0),
                  countsKnown: !list.hasNextPage,
                }),
                onArchiveAll: () => {
                  const targetCategory = showingCategoryList
                  const targetAccountId = selectedAccountId
                  void archiveInboxCategory({
                    category: targetCategory,
                    accountId: targetAccountId ?? undefined,
                    ...(profileAccountIds !== null ? { accountIds: profileAccountIds } : {}),
                    focusedOnly: false,
                  }).then((receipt) => {
                    const current = openedSummaryRef.current
                    if (!receipt || receipt.changedCount === 0 || !current) return
                    const folder = folders.find((f) => f.id === current.folderId)
                    if (folder?.role !== 'inbox') return
                    if (targetAccountId && current.accountId !== targetAccountId) return
                    if (profileAccountIds !== null && !profileAccountIds.includes(current.accountId)) return
                    if ((current.category ?? effectiveCategoryOf(current.from.address, 'personal')) !== targetCategory) return
                    navigationHistory.pruneEmail(current.id)
                    setOpened((openedNow) => openedNow?.id === current.id ? null : openedNow)
                  })
                },
              } : undefined}
              splitInbox={splitInboxActive ? {
                categories: mailCategories.categories,
                activeTab: activeSplitCategoryTab,
                onSelectTab: setSplitCategoryTab,
                onManageSubscriptions: openSubscriptionsManager,
                onCreateCategory: () => setCategoryDialog({ mode: 'create' }),
                onEditCategory: (cat) => setCategoryDialog({ mode: 'edit', category: cat }),
                onDeleteCategory: (cat) => setDeleteCategoryTarget(cat),
                onMarkCategoryRead: (category, unreadCount) => requestScopedMarkRead({
                  scope: { kind: 'inboxCategory', category, accountId: selectedAccountId, focusedOnly: false },
                  label: categoryLabel(category),
                  unreadCount,
                  countsKnown: true,
                }),
                onArchiveCategory: (category) => {
                  const targetAccountId = selectedAccountId
                  void archiveInboxCategory({
                    category,
                    accountId: targetAccountId ?? undefined,
                    ...(profileAccountIds !== null ? { accountIds: profileAccountIds } : {}),
                    focusedOnly: false,
                  }).then((receipt) => {
                    const current = openedSummaryRef.current
                    if (!receipt || receipt.changedCount === 0 || !current) return
                    const folder = folders.find((f) => f.id === current.folderId)
                    if (folder?.role !== 'inbox') return
                    if (targetAccountId && current.accountId !== targetAccountId) return
                    if (profileAccountIds !== null && !profileAccountIds.includes(current.accountId)) return
                    if ((current.category ?? effectiveCategoryOf(current.from.address, 'personal')) !== category) return
                    navigationHistory.pruneEmail(current.id)
                    setOpened((openedNow) => openedNow?.id === current.id ? null : openedNow)
                  })
                },
              } : undefined}
              inboxViewControl={inboxView && !globalSearchActive ? {
                value: inboxViewSetting,
                onChange: (nextInboxView) => {
                  const targetCategory = showingCategoryList
                  updateMailSettings.mutate({ inboxView: nextInboxView }, {
                    onSuccess: () => {
                      if (targetCategory) {
                        if (nextInboxView === 'split') {
                          setCategoryView(null)
                          setSplitCategoryTab(targetCategory)
                        } else if (nextInboxView === 'simple') {
                          setCategoryView(null)
                        }
                      }
                    },
                    onError: (error) => {
                      toast.error(t('settings:saveFailed'), { description: errorText(error) })
                    },
                  })
                },
                groupConversations: {
                  checked: conversationMode === 'listAndReader',
                  onChange: (checked) => {
                    updateAppearance.mutate({ conversationMode: checked ? 'listAndReader' : 'readerOnly' }, {
                      onSuccess: () => {
                        void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                      },
                      onError: (error) => {
                        toast.error(t('settings:saveFailed'), { description: errorText(error) })
                      },
                    })
                  },
                },
                autoGroupSenders: {
                  checked: autoGroupSenders,
                  onChange: (checked) => {
                    updateMailSettings.mutate({ autoGroupSenders: checked }, {
                      onSuccess: () => {
                        void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                      },
                      onError: (error) => {
                        toast.error(t('settings:saveFailed'), { description: errorText(error) })
                      },
                    })
                  },
                },
                onOpenSettings: () => setSettings({ section: 'receiving' }),
              } : undefined}
              initialScrollTop={contactView && !subjectView ? undefined : restoreScroll}
              scrollRestore={contactView && !subjectView ? null : scrollRestore}
              onScrollOffset={contactView && !subjectView ? undefined : trackScroll}
              onOpenSenderGroup={openSenderGroup}
              onViewContact={viewContact}
              onAggregate={contactRules.setAggregated}
              onRenameAggregation={contactRules.openRenameForEmail}
              onGroupMode={contactRules.setGroupBySubject}
              onSubjectAction={runSubjectAction}
              isAggregated={contactRules.isAggregated}
              onSetPriority={(email, priority) => { void senderRules.setPriority(email.from.address, priority) }}
              isPriority={(email) => senderRules.isPriority(email.from.address)}
              onCreateRule={(email) => {
                setSettings({
                  section: 'contacts',
                  contactsTab: 'incoming',
                  ruleDraft: {
                    accountId: email.accountId,
                    senderAddress: email.from.address,
                    senderName: email.from.name,
                    subjectSuggestion: normalizeRuleSubject(email.subject) || null,
                  },
                })
              }}
              onAiCreateRule={assistant.usable ? handleAiCreateRule : undefined}
              canAiCreateRule={(email) => !excludedAiAccounts.has(email.accountId)}
              onBlockSender={(email) => blockAddress(email.from)}
              onUnblockSender={(email) => { void senderRules.unblockSender(email.from.address) }}
              isBlocked={(email) => senderRules.isBlocked(email.from.address)}
              isOwnSender={(email) => senderRules.isOwnAddress(email.from.address)}
              categories={mailCategories.categories}
              categoriesById={mailCategories.categoriesById}
              getSenderCategory={(email) => ({
                effective: email.category ?? effectiveCategoryOf(email.from.address, 'personal'),
                override: categoryOverrideOf(email.from.address),
              })}
              onSetSenderCategory={(email, category) => {
                const members = rowMembers(email).filter((item) => !item.localOnly)
                const senders = !email.threadGroup || members.length <= 1 ? [email.from.address] : []
                void categorizeEmails(
                  members.map((item) => item.id),
                  category,
                  senders,
                )
              }}
              onCreateCategory={() => setCategoryDialog({ mode: 'create' })}
              onEditCategory={(cat) => setCategoryDialog({ mode: 'edit', category: cat })}
              onOpenCategory={openCategoryView}
              onSwitchCategoryToSplit={focusedInboxSetting ? (category) => {
                updateMailSettings.mutate({ inboxView: 'split' }, {
                  onSuccess: () => {
                    setCategoryView(null)
                    setSplitCategoryTab(category)
                  },
                  onError: (error) => {
                    toast.error(t('settings:saveFailed'), { description: errorText(error) })
                  },
                })
              } : undefined}
              onMarkCategoryRead={(category, unreadCount) => requestScopedMarkRead({
                scope: { kind: 'inboxCategory', category, accountId: selectedAccountId, focusedOnly: true },
                label: categoryLabel(category),
                unreadCount,
                countsKnown: true,
              })}
              onArchiveCategory={(category) => {
                const targetAccountId = selectedAccountId
                void archiveInboxCategory({
                  category,
                  accountId: targetAccountId ?? undefined,
                  ...(profileAccountIds !== null ? { accountIds: profileAccountIds } : {}),
                  focusedOnly: true,
                }).then((receipt) => {
                  const current = openedSummaryRef.current
                  if (!receipt || receipt.changedCount === 0 || !current) return
                  const folder = folders.find((f) => f.id === current.folderId)
                  if (folder?.role !== 'inbox') return
                  if (targetAccountId && current.accountId !== targetAccountId) return
                  if (profileAccountIds !== null && !profileAccountIds.includes(current.accountId)) return
                  if ((current.category ?? effectiveCategoryOf(current.from.address, 'personal')) !== category) return
                  if (senderRules.isPriority(current.from.address) || isShownInMainList(current.from.address)) return
                  navigationHistory.pruneEmail(current.id)
                  setOpened((openedNow) => openedNow?.id === current.id ? null : openedNow)
                })
              }}
              sentView={sentView}
              unreadView={unreadView && !contactView && !globalSearchActive}
              archiveScope={archiveScope}
              archiveSource={archivedView && !contactView && !globalSearchActive && serverFolders.length > 0 && (localArchivedTotal > 0 || anyScopedLocalArchiveAccount) ? {
                value: serverArchive ? 'server' : 'local',
                onChange: (value) => showMailbox({ kind: 'archived', accountId: selectedAccountId, source: value }),
              } : undefined}
              serverArchiveView={inServerArchiveView}
              legacyArchiveMigration={archivedView && !contactView && !globalSearchActive && migratableLocalArchiveCount > 0 ? {
                count: migratableLocalArchiveCount,
                busy: migratingLocalArchives,
                onMigrate: () => { void handleMigrateLocalArchives() },
              } : undefined}
              blockedView={blockedView && !contactView && !globalSearchActive}
              snoozedView={snoozedView && !contactView && !globalSearchActive}
              reminderFilter={snoozedView && !contactView && !globalSearchActive ? {
                value: reminderFilter,
                onChange: setReminderFilter,
              } : undefined}
              activeTag={!globalSearchActive && activeTagId ? (mailTags.tagsById.get(activeTagId) ?? null) : null}
              tags={mailTags.tags}
              tagsById={mailTags.tagsById}
              onToggleTag={(email, tagId, attach) => {
                const ids = email.threadGroup && email.threadGroup.members.length > 0
                  ? email.threadGroup.members.map((member) => member.id)
                  : [email.id]
                void toggleTagForIds(ids, tagId, attach, ids.length > 1)
              }}
              onOpenTagPicker={(email) => {
                const ids = email.threadGroup && email.threadGroup.members.length > 0
                  ? email.threadGroup.members.map((member) => member.id)
                  : [email.id]
                setTagPickerIds(ids)
              }}
              emails={emails}
              accounts={showAccountBadges ? accounts : null}
              loading={treeLoading || (!listLoadError && list.isPending)}
              syncStatus={folderSyncStatus(scopedFolders, currentSyncStates, pages?.at(-1)?.coverage.windowCapped ?? false)}
              localFolderRole={localFolderRole}
              emptyProfile={(globalSearchActive ? profileAccountIds : workspaceAccountIds)?.length === 0}
              hasMore={suspended || list.hasNextPage}
              loadingMore={list.isFetchingNextPage}
              refreshing={list.isFetching && !list.isFetchingNextPage}
              stale={list.isPlaceholderData || suspended}
              loadMoreError={suspended ? t('mail:groupingChanged') : list.isFetchNextPageError ? errorText(list.error) : null}
              error={listLoadError}
              filter={effectiveFilter}
              search={queryText}
              searchQuery={effectiveSearch}
              hasDateFilter={Boolean(search.date)}
              hasCategoryFilter={Boolean(search.category || activeSearchTagIds?.length)}
              onDateGroup={(kind) => setSearch((current) => ({ ...current, date: { kind } }))}
              indexedBodies={pages?.at(-1)?.coverage.indexedBodies ?? 0}
              searchScopeSwitch={mailView && hasActiveSearch ? (globalSearchActive ? {
                label: t('mail:searchInCurrentScope', { scope: currentSearchScope }),
                onSwitch: () => setSearch((current) => ({ ...current, scope: 'current' })),
              } : {
                label: t('mail:searchInAllMail'),
                onSwitch: () => {
                  if (contact) {
                    setContact(null)
                    setSlide(null)
                  }
                  setCategoryView(null)
                  setSearch((current) => ({ ...current, scope: 'all' }))
                },
              }) : undefined}
              selectedId={highlighted}
              listDensity={listDensity}
              listDividers={listDividers}
              showOfflineMarker={showOfflineMarker}
              previewLines={previewLines}
              mailboxLabel={mailboxLabel}
              tagIndicator={tagIndicator}
              groupByDate={groupByDate}
              weekStartsOn={weekStartsOn}
              onFilterChange={setFilter}
              onSelect={openEmail}
              swipe={settingsQuery.data ? {
                swipeLeft: settingsQuery.data.settings.mail.swipeLeft,
                swipeRight: settingsQuery.data.settings.mail.swipeRight,
                onReaderAction: (email, action) => {
                  if (action === 'aiTranslate' && settingsQuery.data.settings.translation.provider !== 'ai') {
                    toast.info(t('mail:swipeAiProvider'))
                    openTranslationSettings()
                  } else if (action === 'summary' && (!assistant.usable || settingsQuery.data.settings.assistant.excludedAccounts.includes(email.accountId))) {
                    toast.info(t('mail:swipeSummarySetup'))
                    setSettings({ section: 'ai' })
                  } else openEmail(email, action)
                },
              } : undefined}
              onFlag={(email, flag, wanted) => {
                const serverMembers = email.threadGroup?.members.filter((member) => !member.localOnly)
                if (serverMembers && serverMembers.length > 0) {
                  if (serverMembers.length === 1 && serverMembers[0]!.id === email.id) {
                    void setFlag(email, flag, wanted)
                  } else {
                    void setFlags(serverMembers, flag, wanted, () => undefined)
                  }
                } else if (!email.localOnly) {
                  void setFlag(email, flag, wanted)
                }
              }}
              onArchive={(email, archive) => {
                if (email.threadGroup && email.threadGroup.members.length > 0) {
                  const targets = email.threadGroup.members.filter((member) => !member.localOnly && (
                    archive
                      ? (isInboxEmail(member, folders) && !member.archived)
                      : isArchivedOrInArchiveFolder(member, folders, inServerArchiveView)
                  ))
                  if (targets.length === 1 && targets[0]!.id === email.id) {
                    executeConversationArchive([email], archive, null, email)
                  } else if (targets.length > 0) {
                    executeConversationArchive(targets, archive, null)
                  }
                } else if (!email.localOnly) {
                  executeConversationArchive([email], archive, null, email)
                }
              }}
              onSnooze={(email, until) => {
                const serverMembers = email.threadGroup?.members.filter((member) => !member.localOnly)
                if (serverMembers && serverMembers.length > 0) {
                  if (serverMembers.length === 1 && serverMembers[0]!.id === email.id) {
                    handleSnoozeOne(email, until)
                  } else {
                    void snoozeMany(serverMembers, until, (item) => canSnoozeEmail(item, folders), () => undefined)
                  }
                } else if (!email.localOnly) {
                  handleSnoozeOne(email, until)
                }
              }}
              onUnsnooze={(email) => {
                const serverMembers = email.threadGroup?.members.filter((member) => !member.localOnly)
                if (serverMembers && serverMembers.length > 0) {
                  if (serverMembers.length === 1 && serverMembers[0]!.id === email.id) {
                    handleUnsnoozeOne(email)
                  } else {
                    void unsnoozeMany(serverMembers, (item) => Boolean(item.snoozed), () => undefined)
                  }
                } else if (!email.localOnly) {
                  handleUnsnoozeOne(email)
                }
              }}
              onOpenCustomSnooze={(email, mode) => {
                const targetIds = email.threadGroup && email.threadGroup.members.length > 0
                  ? email.threadGroup.members.filter((member) => !member.localOnly && canSnoozeEmail(member, folders)).map((member) => member.id)
                  : [email.id]
                const ids = targetIds.length > 0 ? targetIds : [email.id]
                const rowSetAside = email.threadGroup && email.threadGroup.members.length > 0
                  ? email.threadGroup.members.some((member) => Boolean(member.setAside))
                  : Boolean(email.setAside)
                setSnoozeDialog({
                  emailIds: ids,
                  currentUntil: email.snoozedUntil ?? null,
                  isSetAside: rowSetAside,
                  initialMode: mode ?? 'presets',
                  onDone: () => { if (!snoozedView) for (const id of ids) letGo({ id }) },
                })
              }}
              canSnooze={(email) => email.threadGroup && email.threadGroup.members.length > 0
                ? email.threadGroup.members.some((member) => !member.localOnly && canSnoozeEmail(member, folders))
                : canSnoozeEmail(email, folders)}
              onSetAside={(email) => {
                const serverMembers = email.threadGroup?.members.filter((member) => !member.localOnly)
                if (serverMembers && serverMembers.length > 0) {
                  if (serverMembers.length === 1 && serverMembers[0]!.id === email.id) {
                    handleSetAsideOne(email)
                  } else {
                    void setAsideMany(serverMembers, (item) => !item.setAside && canSetAsideEmail(item, folders), () => undefined)
                  }
                } else if (!email.localOnly) {
                  handleSetAsideOne(email)
                }
              }}
              onUnsetAside={(email) => {
                const serverMembers = email.threadGroup?.members.filter((member) => !member.localOnly)
                if (serverMembers && serverMembers.length > 0) {
                  if (serverMembers.length === 1 && serverMembers[0]!.id === email.id) {
                    handleUnsetAsideOne(email)
                  } else {
                    void unsetAsideMany(serverMembers, (item) => Boolean(item.setAside), () => undefined)
                  }
                } else if (!email.localOnly) {
                  handleUnsetAsideOne(email)
                }
              }}
              canSetAside={(email) => email.threadGroup && email.threadGroup.members.length > 0
                ? email.threadGroup.members.some((member) => !member.localOnly && canSetAsideEmail(member, folders))
                : canSetAsideEmail(email, folders)}
              onWatchReply={handleWatchReplyOne}
              onUnwatchReply={handleUnwatchReplyOne}
              onOpenCustomWatchReply={(email, mode) => {
                setWatchReplyDialog({
                  emailIds: [email.id],
                  currentUntil: email.watchReplyUntil ?? null,
                  isWatching: Boolean(email.watchReplyUntil || email.watchReplyPending),
                  initialMode: mode ?? 'presets',
                })
              }}
              canWatchReply={(email) => canWatchReplyEmail(email, folders, (item) => senderRules.isOwnAddress(item.from.address))}
              onDelete={(email) => {
                if (email.threadGroup && email.threadGroup.members.length > 0) {
                  const { targets, sentSiblings } = resolveRowConversationDelete(email)
                  const singleSummary = targets.length === 1 && targets[0]!.id === email.id ? email : undefined
                  requestConversationDelete(targets, sentSiblings, null, { singleSummary })
                } else {
                  executeConversationDelete([email], null)
                }
              }}
              onRemoveLocal={(email) => {
                if (email.threadGroup && email.threadGroup.members.length > 0) {
                  const { targets, sentSiblings } = resolveRowConversationDelete(email)
                  const singleSummary = targets.length === 1 && targets[0]!.id === email.id ? email : undefined
                  requestConversationDelete(targets, sentSiblings, null, { singleSummary })
                } else {
                  executeConversationDelete([email], null)
                }
              }}
              canArchive={(email) => (email.threadGroup && email.threadGroup.members.length > 0
                ? resolveConversationArchive(email.threadGroup.members) !== null
                : (canArchive(email, folders, inServerArchiveView) && (!inServerArchiveView || isArchivedOrInArchiveFolder(email, folders, true))))}
              isArchived={(email) => {
                if (email.threadGroup && email.threadGroup.members.length > 0) {
                  const plan = resolveConversationArchive(email.threadGroup.members)
                  return plan ? !plan.archiveWanted : false
                }
                return isArchivedOrInArchiveFolder(email, folders, inServerArchiveView)
              }}
              moving={listRowMoving}
              onPrint={(email) => void printMessages([email])}
              onRespond={(email, kind, intent) => void compose.respond(email.id, kind, intent)}
              onLoadMore={loadMore}
              selection={suspended ? undefined : selection}
              selectionActions={selectionActions}
              emptyFolderAction={!globalSearchActive && activeMailbox.kind === 'folder' && !contactView && activeMailbox.folder.selectable && (activeMailbox.folder.role === 'trash' || activeMailbox.folder.role === 'junk') && (activeMailbox.folder.origin === 'local' || canManageRemoteFolders(accounts.find((account) => account.id === activeMailbox.folder.accountId))) ? {
                label: activeMailbox.folder.role === 'junk' ? t('mail:folderEmptyJunk') : t('mail:folderEmptyTrash'),
                disabled: emails.length === 0 && activeMailbox.folder.countsKnown && activeMailbox.folder.totalCount === 0,
                onTrigger: () => setEmptyingFolder(activeMailbox.folder),
              } : undefined}
              reveal={reveal}
              historyCoverage={(() => {
                const latestCoverage = pages?.at(-1)?.coverage
                const singleFolderView = activeMailbox.kind === 'folder' && !contactView && !globalSearchActive
                const activeAccountBackfill = folderId
                  ? backfillTasks.find((task) => task.accountId === selectedAccountId && task.phase === 'running')
                  : undefined
                if (!mailView || list.isPlaceholderData || !latestCoverage || latestCoverage.historyReachedEnd || !latestCoverage.syncedAfter) return undefined
                if (search.date && receivedAfter) {
                  const { syncedAfter } = latestCoverage
                  const syncedAfterTime = /^\d{4}-\d{2}-\d{2}$/.test(syncedAfter)
                    ? localDateFromKey(syncedAfter).getTime()
                    : Date.parse(syncedAfter)
                  if (Date.parse(receivedAfter) >= syncedAfterTime) return undefined
                }
                return {
                  syncedAfter: latestCoverage.syncedAfter,
                  historyReachedEnd: latestCoverage.historyReachedEnd,
                  canLoadOlder: singleFolderView,
                  loadingOlder: Boolean(folderRequest?.error === null || activeAccountBackfill),
                  loadOlderError: singleFolderView ? folderRequest?.error : null,
                  onLoadOlder: singleFolderView ? handleLoadOlder : undefined,
                  onAdjustSyncRange: singleFolderView && selectedAccountId
                    ? () => setAccountsTarget({ accountId: selectedAccountId })
                    : () => setSettings({ section: 'receiving' }),
                }
              })()}
            />
            )}</ReaderAddons>
            </div>
            )}
          </ResizablePanel>
          <ResizableHandle
            disabled={singlePane || readerCollapsed}
            onPointerDown={clearReaderFold}
            onKeyDown={clearReaderFold}
            className={cn(singlePane && 'hidden!', readerCollapsed && 'pointer-events-none opacity-0')}
          />
          <ResizablePanel
            data-slot="workbench-reader"
            panelRef={readerPanel}
            minSize={READER_MIN}
            collapsible
            collapsedSize={0}
            className={cn(
              'isolate bg-background [contain:layout_paint]',
              // Only a held open width is anchored to the right; a fallback fold reflows instead.
              readerFold && 'overflow-hidden!',
              readerFold && readerFold.contentWidth > 0 && 'flex justify-end',
            )}
            onResize={(size) => {
              if (singlePane) return
              const collapsed = readerPanel.current?.isCollapsed() ?? false
              if (collapsed !== readerCollapsed) setReaderCollapsed(collapsed)
              // Keep the share the reader opens back to current while it is open.
              if (!collapsed && readerFold === null) readerOpenShare.current = size.asPercentage
            }}
            // Folded away, the reader is out of reach for Tab and screen readers too.
            inert={readerHidden}
            aria-hidden={(singlePane && readerHidden) || undefined}
          >
            <div
              // Held at its open width while folding, anchored to the window edge
              // so the boundary wipes the reader in or out like the sidebar
              // instead of reflowing it every frame.
              className={cn(
                'h-full',
                readerFold && (readerFold.contentWidth > 0 ? 'shrink-0' : 'w-full min-w-0'),
                readerFold?.direction === 'expand' && readerFold.enter && readerFold.contentWidth > 0 &&
                  'animate-in fade-in-0 slide-in-from-right-1 duration-200 ease-[cubic-bezier(0.23,1,0.32,1)] motion-reduce:animate-none',
              )}
              style={readerFold && readerFold.contentWidth > 0 ? { width: readerFold.contentWidth } : undefined}
            >
            {inlineShown ? (
              <InlineComposerPane client={client} accounts={displayAccounts} inline={inline} onAskAi={assistant.usable ? openAssistant : undefined} />
            ) : activeMailbox.kind === 'drafts' ? (
              draftSelecting ? (
                <SelectionSummary
                  icon={File01Icon}
                  label={t('composer:list.draftSelectionSummary', { count: draftSelection.count })}
                  items={draftSelection.selectedItems}
                  accounts={displayAccounts}
                />
              ) : selectedDraft ? (
                <DraftDetail
                  key={selectedDraft}
                  client={client}
                  draftId={selectedDraft}
                  fallbackSummary={visibleDrafts?.find((item) => item.id === selectedDraft) ?? null}
                  accounts={accounts}
                  onEdit={(id, intent) => void compose.openDraft(id, intent)}
                  onMailto={handleMailto}
                  onGone={() => setDraftChoice(null)}
                />
              ) : <DraftPlaceholder />
            ) : activeMailbox.kind === 'outbox' ? (
              outboxSelecting ? (
                <SelectionSummary
                  icon={MailUpload01Icon}
                  label={t('composer:list.outboxSelectionSummary', { count: outboxSelection.count })}
                  items={outboxSelection.selectedItems}
                  accounts={displayAccounts}
                />
              ) : (
                <OutboxDetail
                  key={selectedOutbox?.id ?? ''}
                  client={client}
                  item={selectedOutbox}
                  accounts={accounts}
                  onRetryCopy={client.retrySentCopy}
                  onEdit={(id, intent) => void compose.openDraft(id, intent)}
                  onMailto={handleMailto}
                />
              )
            ) : selecting ? (
              <SelectionSummary items={selection.items} accounts={displayAccounts} />
            ) : (
            <ReaderAddons slots={addons}>{({ translation, summary, verification }) => (
            <MailReaderPane
              client={client}
              opened={opened}
              fallbackSummary={openedFallbackSummary}
              activeBody={readerActiveBody}
              identity={body.identity}
              accounts={displayAccounts}
              folders={folders}
              downloadQueue={bodyDownloadQueue}
              attachmentDisplay={settingsQuery.data?.settings.appearance.attachmentDisplay}
              attachmentPosition={settingsQuery.data?.settings.appearance.attachmentPosition}
              threaded={threaded}
              conversationPending={conversationPending}
              threadPage={threadPage}
              threadSession={threadSession}
              threadMode={threadMode}
              threadOrder={threadOrder}
              threadExpand={threadExpand}
              collapseLongThreads={collapseLongThreads}
              onThreadModeChange={setThreadMode}
              onThreadOrderChange={(nextOrder) => {
                updateAppearance.mutate({ threadOrder: nextOrder }, {
                  onError: (error) => {
                    toast.error(t('settings:saveFailed'), { description: errorText(error) })
                  },
                })
              }}
              savedThreadState={threadSession ? savedThreadStates.current.get(threadSession.sessionId) : undefined}
              onSaveThreadState={saveThreadUiState}
              onActivateInThread={activateInThread}
              onMarkReadInThread={markReadInThread}
              autoMarkAsRead={opened?.previewOnly ? null : autoMarkAsRead}
              autoMarkAsReadDelayMs={autoMarkAsReadDelayMs}
              hidden={readerHidden}
              escapeDisabled={anySelecting}
              backButton={singlePane ? backButton : undefined}
              onClose={closeReader}
              onFlag={(email, flag, wanted) => void setFlag(email, flag, wanted)}
              onRespond={(emailId, kind, intent) => void compose.respond(emailId, kind, intent)}
              isOwnSender={(email) => senderRules.isOwnAddress(email.from.address)}
              onDelete={deleteEmail.request}
              onRemoveLocal={removeLocalCopy}
              onArchive={archiveEmail}
              inServerArchiveView={inServerArchiveView}
              onSnooze={handleSnoozeOne}
              onUnsnooze={handleUnsnoozeOne}
              onSetAside={handleSetAsideOne}
              onUnsetAside={handleUnsetAsideOne}
              onAcknowledgeSnooze={handleAcknowledgeReminder}
              onWatchReply={handleWatchReplyOne}
              onUnwatchReply={handleUnwatchReplyOne}
              weekStartsOn={weekStartsOn}
              moving={moving}
              toolbarConversation={toolbarConversation}
              onRequestPreviews={requestPreviews}
              translation={translation ?? undefined}
              aiSummary={summary ?? undefined}
              verification={verification ?? undefined}
              onAskAi={openAssistant}
              onAskAiSelection={assistant.usable ? askAssistantSelection : undefined}
              onSearchSelection={searchBodySelection}
              onOpenAiSettings={() => setSettings({ section: 'ai' })}
              addressActions={addressActions}
              onMailto={handleMailto}
              tags={mailTags.tags}
              tagsById={mailTags.tagsById}
              tagBusy={mailTags.busy}
              onToggleTag={(email, tagId, attach) => toggleTagForIds([email.id], tagId, attach)}
              onCreateAndApplyTag={(email, name, color) => createAndApplyTagForIds([email.id], name, color)}
              onSelectTag={(tagId) => selectMailbox({ kind: 'tag', tagId })}
              onPrintMessages={(targets) => void printMessages(targets)}
              expandedThreadMessages={expandedThreadMessages}
              onExpandedThreadMessagesChange={setExpandedThreadMessages}
              onCreateRule={(email) => {
                setSettings({
                  section: 'contacts',
                  contactsTab: 'incoming',
                  ruleDraft: {
                    accountId: email.accountId,
                    senderAddress: email.from.address,
                    senderName: email.from.name,
                    subjectSuggestion: normalizeRuleSubject(email.subject) || null,
                  },
                })
              }}
              onAiCreateRule={assistant.usable && opened && !excludedAiAccounts.has(opened.accountId) ? handleAiCreateRule : undefined}
              contextAccountIds={profileAccountIds}
              contextInspectorOpen={contextInspectorOpen}
              onToggleContextInspector={toggleContextInspector}
              assistantOpen={assistantShown}
              contextAnchorStack={contextAnchorStack}
              onBackToContextAnchor={() => {
                const top = contextAnchorStack[contextAnchorStack.length - 1]
                if (!top) return
                setContextAnchorStack((prev) => prev.slice(0, -1))
                openEmail({ id: top.emailId, accountId: top.accountId }, undefined, { keepContextAnchor: true })
              }}
              onOpenRelatedEmail={(email) => {
                const current = openedSummaryRef.current
                if (current && current.id !== email.id) {
                  setContextAnchorStack((prev) => [...prev, { emailId: current.id, accountId: current.accountId, subject: current.subject }])
                }
                openEmail({ id: email.id, accountId: email.accountId }, undefined, { preferEntry: true, keepContextAnchor: true })
              }}
              onOpenContact={openContactInWorkspace}
              onComposeToAddress={(recipient, accId) => {
                const sanitized = sanitizeDraftRecipient(recipient)
                if (!sanitized) return
                void compose.compose({ accountId: accId ?? selectedAccountId ?? undefined, prefill: { to: [sanitized] } })
              }}
            />
            )}</ReaderAddons>
            )}
            </div>
          </ResizablePanel>
        </ResizablePanelGroup>
        )}
        {/* The Now page has no reader to fold. */}
        {accounts.length > 0 && !nowPage && activeMailbox.kind !== 'contacts' && !singlePane && <ReaderToggle collapsed={readerCollapsed} onToggle={toggleReader} />}
        {capsuleShown && <AssistantCapsule view={assistantView} onOpen={openAssistant} facts={capsuleFacts} onAsk={askAssistant} />}
      </ShellLayout>
      <DragOverlay dropAnimation={null}>
        {(source) => {
          const data = source?.data as MailDragData | PinnedDragData | SiblingDragData | AccountDragData | undefined
          if (data?.kind === 'mail-item') {
            return (
              <div className="pointer-events-none flex max-w-64 items-center gap-2 rounded-lg bg-popover px-3 py-1.5 text-xs font-medium text-popover-foreground shadow-lg ring-1 ring-border">
                <HugeiconsIcon icon={Mail01Icon} className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="min-w-0 truncate">{data.label}</span>
                {data.items.length > 1 && (
                  <span className="shrink-0 rounded-full bg-primary/15 px-1.5 py-0.5 text-[10px] font-semibold text-primary tabular-nums">
                    {data.items.length}
                  </span>
                )}
              </div>
            )
          }
          if (data?.kind === 'pinned-folder' || data?.kind === 'sibling-folder') {
            return (
              <div className="pointer-events-none flex max-w-52 items-center gap-2 rounded-lg bg-popover px-2.5 py-1.5 text-xs font-medium text-popover-foreground shadow-lg ring-1 ring-border">
                <HugeiconsIcon icon={ROLE_ICONS[data.folder.role]} className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="min-w-0 truncate">
                  {data.kind === 'pinned-folder' ? pinnedFolderLabel(data.folder) : folderLabel(data.folder)}
                </span>
              </div>
            )
          }
          if (data?.kind === 'sibling-archived') {
            return (
              <div className="pointer-events-none flex max-w-52 items-center gap-2 rounded-lg bg-popover px-2.5 py-1.5 text-xs font-medium text-popover-foreground shadow-lg ring-1 ring-border">
                <HugeiconsIcon icon={Archive03Icon} className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="min-w-0 truncate">{t('mail:archivedFolder')}</span>
              </div>
            )
          }
          if (data?.kind === 'sidebar-account') {
            return (
              <div className="pointer-events-none flex max-w-52 items-center gap-2 rounded-lg bg-popover px-2.5 py-1.5 text-xs font-medium text-popover-foreground shadow-lg ring-1 ring-border">
                <AccountAvatar
                  accountId={data.account.id}
                  displayName={data.account.displayName}
                  color={data.account.color}
                  providerId={data.account.providerId}
                  useProviderIcon={data.account.useProviderIcon}
                  icon={data.account.icon}
                  showColorRing={false}
                  className="size-4 text-[9px]"
                />
                <span className="min-w-0 truncate">{data.account.displayName}</span>
              </div>
            )
          }
          return null
        }}
      </DragOverlay>
      </DragDropProvider>
      </MailDndContext.Provider>
      <FloatingComposer
        client={client}
        accounts={displayAccounts}
        inline={inline}
        onAskAi={assistant.usable ? () => { inline.setMinimized(false); openAssistant() } : undefined}
      />
      {dialog}
      </ContactDirectoryProvider>
      </AvatarSourceProvider>
      <ReaderAddonSources
        slots={addons}
        client={client}
        email={opened ? body.email : null}
        swipeRequest={mailView && !readerHidden && !selecting && !inlineShown && opened?.id === body.email?.summary.id ? opened : null}
        codesReader={opened && !readerHidden && !selecting && mailView ? body.email?.summary ?? null : null}
        sourceIdentity={sourceIdentity}
        onCodeHidden={letGo}
        openTranslationSettings={openTranslationSettings}
        onFailure={reportFailureTo(client)}
      />
      <ReaderAddons slots={addons}>{({ translation }) => translation && <TranslationConsentDialog translation={translation} />}</ReaderAddons>
      <ShortcutHelpDialog
        open={helpOpen}
        onOpenChange={setHelpOpen}
        onOpenSettings={() => {
          setHelpOpen(false)
          setSettings({ section: 'shortcuts' })
        }}
      />
      <DeleteForGoodDialog {...deleteEmail.confirmation} />
      <DeleteConversationDialog
        open={pendingConversationDelete !== null}
        promptKey={pendingConversationDelete?.promptKey ?? 0}
        multipleConversations={pendingConversationDelete?.multipleConversations}
        primaryTargets={pendingConversationDelete?.primaryTargets ?? []}
        sentTargets={pendingConversationDelete?.sentTargets ?? []}
        folders={folders}
        onCancel={handleConversationDeleteCancel}
        onConfirm={handleConversationDeleteConfirm}
      />
      {moveEmail.picker.request && <MoveToFolderDialog
        {...moveEmail.picker}
        folders={folders}
        ability={moveAbilityOf(moveEmail.picker.request?.items.find((item) => !item.localOnly)?.accountId ?? '')}
        onCreateFolder={(() => {
          const targetAccountId = moveEmail.picker.request?.items.find((item) => !item.localOnly)?.accountId ?? ''
          const targetAccount = accounts.find((account) => account.id === targetAccountId)
          if (!targetAccount) return undefined
          if (targetAccount.authentication.kind === 'local') {
            return async (name: string) => {
              const created = await client.createLocalFolder(name)
              refreshAccounts()
              return created
            }
          }
          if (canManageRemoteFolders(targetAccount) && moveAbilityOf(targetAccountId) === 'server') {
            return async (name: string) => {
              const created = await client.createFolder(targetAccountId, name, null)
              refreshAccounts()
              return created
            }
          }
          return undefined
        })()}
        // `V` set the reader to advance; a cancelled picker moved nothing.
        onCancel={() => { advanceAfter.current = null; moveEmail.picker.onCancel() }}
      />}
      {emptyingFolder && (
        <EmptyFolderDialog
          open
          folder={emptyingFolder}
          onClose={() => setEmptyingFolder(null)}
          onConfirm={async () => {
            const emptiedId = emptyingFolder.id
            await removeAsUser(client, (email) => email.folderId === emptiedId, () => client.emptyFolder(emptiedId))
            if (openedRef.current) navigationHistory.pruneEmail(openedRef.current.id)
            navigationHistory.pruneWhere((entry) => entry.mailbox.kind === 'folder' && entry.mailbox.folder.id === emptiedId && entry.opened !== null)
            setOpened(null)
            toast.success(t('mail:folderEmptied', { name: folderLabel(emptyingFolder) }))
            refreshAccounts()
          }}
        />
      )}
      {saveLocal.request && (
        <SaveToLocalDialog
          request={saveLocal.request}
          folders={folders}
          client={client}
          onClose={saveLocal.onCancel}
          onSaved={saveLocal.onSaved}
          onFoldersChanged={refreshAccounts}
        />
      )}
      <RemoveLocalCopyDialog
        open={removeLocalChoice !== null}
        onOpenChange={(open) => { if (!open) cancelRemoveLocal() }}
        onConfirm={confirmRemoveLocal}
      />
      <MarkScopeReadDialog
        pending={scopedPendingMark}
        busy={markScopeRead.busy}
        onCancel={markScopeRead.cancel}
        onConfirm={markScopeRead.confirm}
      />
      {accountGroupDialog && (() => {
        const editingGroup = accountGroupDialog.mode === 'edit' && accountGroupDialog.editingGroupId
          ? accountGroups.find((group) => group.id === accountGroupDialog.editingGroupId) ?? null
          : null
        const initialAccountIds = accountGroupDialog.mode === 'edit' && editingGroup
          ? (visibleRemoteAccountIdSet
              ? editingGroup.accountIds.filter((id) => visibleRemoteAccountIdSet.has(id))
              : editingGroup.accountIds)
          : (accountGroupDialog.initialAccountIds ?? [])
        return (
          <AccountGroupDialog
            key={accountGroupDialog.mode === 'edit' ? `edit:${accountGroupDialog.editingGroupId}` : `create:${initialAccountIds.join(',')}`}
            open
            mode={accountGroupDialog.mode}
            accounts={visibleRemoteAccounts}
            allGroups={accountGroups}
            editingGroupId={accountGroupDialog.editingGroupId ?? null}
            initialName={editingGroup?.name ?? ''}
            initialColor={editingGroup?.color ?? null}
            initialAccountIds={initialAccountIds}
            onClose={() => setAccountGroupDialog(null)}
            onSubmit={async ({ name, color, accountIds }) => {
              const { group, nextState } = upsertAccountGroup({
                allRemoteAccounts: remoteAccounts,
                visibleAccountIds: visibleRemoteAccountIdSet,
                accountGroups,
                accountTreeOrder,
                editingGroupId: accountGroupDialog.mode === 'edit' ? accountGroupDialog.editingGroupId : null,
                name,
                color,
                selectedAccountIds: accountIds,
              })
              await saveAccountGroups(nextState, { silentErrorToast: true })
              if (accountGroupDialog.mode === 'create') {
                const expanded = loadExpanded()
                expanded.add(accountGroupStorageKey(group.id))
                saveExpanded(expanded)
              }
            }}
          />
        )
      })()}
      <TagPickerDialog
        open={tagPickerIds !== null}
        onOpenChange={(open) => { if (!open) setTagPickerIds(null) }}
        tags={mailTags.tags}
        targets={tagPickerTargets}
        busy={mailTags.busy}
        onToggleTag={(tagId, attach) => toggleTagForIds(tagPickerIds ?? [], tagId, attach, (tagPickerIds?.length ?? 0) > 1)}
        onCreateAndApply={(name, color) => createAndApplyTagForIds(tagPickerIds ?? [], name, color, (tagPickerIds?.length ?? 0) > 1)}
      />
      {categoryDialog && (
        <CategoryDialog
          key={categoryDialog.mode === 'edit' ? `edit:${categoryDialog.category.id}` : 'create'}
          open
          title={categoryDialog.mode === 'create' ? t('mail:categoryCreateTitle') : t('mail:categoryEditTitle')}
          description={categoryDialog.mode === 'create' ? t('mail:categoryCreateDescription') : undefined}
          editing={categoryDialog.mode === 'edit' ? categoryDialog.category : null}
          initialColor={nextCategoryColor(mailCategories.categories)}
          accounts={accounts}
          submitLabel={categoryDialog.mode === 'create' ? t('mail:categoryCreateSubmit') : t('mail:categorySaveSubmit')}
          onClose={() => setCategoryDialog(null)}
          onSubmit={handleCategoryDialogSubmit}
        />
      )}
      <AlertDialog
        open={deleteCategoryTarget !== null}
        onOpenChange={(open) => { if (!open) setDeleteCategoryTarget(null) }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t('mail:categoryDeleteTitle', {
                name: deleteCategoryTarget ? mailCategories.categoryLabel(deleteCategoryTarget) : '',
              })}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t('mail:categoryDeleteHint')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('mail:cancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (!deleteCategoryTarget) return
                const target = deleteCategoryTarget
                setDeleteCategoryTarget(null)
                void mailCategories.deleteCategory(target.id).then(() => {
                  toast.success(t('mail:categoryDeleted', { name: mailCategories.categoryLabel(target) }))
                }).catch(() => undefined)
              }}
            >
              {t('mail:categoryDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      {contactRules.scopePrompt && (
        <ContactAggregationDialog
          key={`${contactRules.scopePrompt.address}\t${contactRules.scopePrompt.senderName ?? ''}`}
          open
          address={contactRules.scopePrompt.address}
          senderName={contactRules.scopePrompt.senderName}
          preview={contactRules.scopePrompt.preview}
          onClose={contactRules.closeScopePrompt}
          onConfirm={contactRules.confirmScopePrompt}
        />
      )}
      {contactRules.renameTarget && (
        <RenameAggregationDialog
          key={`${contactRules.renameTarget.address}\t${contactRules.renameTarget.senderName ?? ''}`}
          open
          address={contactRules.renameTarget.address}
          senderName={contactRules.renameTarget.senderName}
          initialCustomName={contactRules.renameTarget.customName}
          defaultName={contactRules.renameTarget.defaultName}
          onClose={contactRules.closeRenameTarget}
          onSubmit={contactRules.submitRename}
        />
      )}
      </AssistantChatProvider>
    </>
  )
}

/** Entering a contact slides the list in from the right, coming back from the left. */
function listSlideClass(slide: 'forward' | 'back') {
  return cn(
    'animate-in fade-in-0 duration-200 ease-out',
    slide === 'forward' ? 'slide-in-from-right-6' : 'slide-in-from-left-6',
  )
}
