import { t } from '@/i18n'
import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, Cancel01Icon, CheckmarkCircle02Icon, CloudIcon, LockPasswordIcon, MailUpload01Icon, SparklesIcon } from '@hugeicons/core-free-icons'
import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query'
import type { Account, AccountSyncState, CodeCandidate, DraftSummary, Folder, MailCategory, OutboxItem, OverviewCode } from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { AiMark } from '@/features/ai/ai-mark'
import { toast } from '@/components/ui/toast'
import { cn } from '@/lib/utils'
import { errorDetail } from '@/i18n/errors'
import { latestSettingsSnapshot } from '@/lib/settings-cache'
import { instanceStorageKey } from '@/lib/instance-storage'
import type { MailxClient } from '@/lib/mailx-client'
import { e2eeSyncKeys, mailKeys, ruleKeys } from '@/lib/query-client'
import { reportFailureTo } from '@/lib/report-failure'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { useSettings, useUpdateNow } from '@/features/settings/settings-queries'
import type { SettingsTarget } from '@/features/settings/settings-dialog'
import { requestSettings } from '@/features/settings/settings-requests'
import { accountIssues, accountProblem } from '@/features/accounts/account-status'
import { signInNeeded } from '@/features/accounts/sign-in-state'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { displayName, emailQuery } from '@/features/mail/format'
import { categoryDisplayName } from '@/features/mail/category-utils'
import type { Mailbox } from '@/features/mail/mailbox'
import { MarkScopeReadDialog } from '@/features/mail/mark-scope-read-dialog'
import { useArchiveInboxCategory } from '@/features/mail/use-archive-email'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import { useMailTags } from '@/features/mail/use-mail-tags'
import { useMarkScopeRead } from '@/features/mail/use-mark-scope-read'
import { useSnoozeEmail } from '@/features/mail/use-snooze-email'
import { readyVerificationCode, type VerificationCodes, type VerificationTarget } from '@/features/mail/use-verification-codes'
import type { OpenIntent } from '@/features/outbox/use-compose'
import { lineContext, lineKey, localDay, type LineContext, type NowKey } from './greeting'
import { useAmbientContext } from './ambient/context'
import { NowAmbient } from './ambient/now-ambient'
import { useFestiveCeremonyEnabled } from '@/features/ceremony/preference'
import { resolveReplayCeremony } from '@/features/ceremony/registry'
import type { CeremonyPayload } from '@/features/ceremony/types'
import { useNowAmbientMode, useNowAmbientScene } from './ambient/preference'
import { useNowMailActions } from './use-now-mail-actions'
import { nowSuggestions } from './now-suggestions'
import { useFirstVisitToday, useLastVisit, useMinuteClock } from './visit'
import { entranceMode, motionProps } from './motion'
import { useFreshCodes } from './use-fresh-codes'
import { GreetingIcon } from './greeting-icon'
import { relativeTime } from './relative-time'
import { dayStarts, syncSummary } from './activity'
import { SummaryLine } from './summary-line'
import { useSharedAssistantChat } from '@/features/ai/assistant-chat-context'
import { useAssistantUsable } from '@/features/ai/use-assistant-usable'
import { NowChatShell } from './now-chat'
import { NowBriefing } from './now-briefing'
import { useNowSummary } from './use-now-summary'
import { suppressed } from './modules/arrange'
import { OVERVIEW_CODES } from './modules/codes'
import { DEFAULT_NOW } from './modules/defaults'
import { UNREAD_ROWS } from './modules/inbox'
import { ModuleSection } from './modules/module-section'
import { moduleById } from './modules/registry'
import { useSnoozed } from './modules/snooze'
import type { AttentionItem, NowContext, NowData, NowModule, NowModuleId, NowRenderEnv, ShownCode } from './modules/types'
import { useModuleOrder } from './modules/use-module-order'

/** The unified inbox with the Unread filter, newest first, as the workbench asks for it. */
const UNREAD_QUERY = emailQuery({ folderRole: 'inbox', archive: 'exclude', unread: true, limit: UNREAD_ROWS })
/** Unread priority mail in the unified inbox, surfaced ahead of general unread mail. */
const PRIORITY_UNREAD_QUERY = emailQuery({ folderRole: 'inbox', archive: 'exclude', unread: true, priority: true, limit: UNREAD_ROWS })
/** Compact secondary modules that can pair side-by-side on wide screens when adjacent. */
const PAIRABLE_MODULES = new Set<NowModuleId>(['drafts', 'schedule', 'attachments'])

export type NowPageProps = {
  client: MailxClient
  /** In the user's display order. */
  accounts: Account[]
  accountIds?: string[] | null
  /** Active profile's preferred default sender account id, when a profile is active. */
  profileDefaultSenderId?: string | null
  folders: Folder[]
  syncStates: Record<string, AccountSyncState>
  draftCount: number
  /** Recent unfinished drafts in the current scope. */
  drafts?: DraftSummary[]
  /** Unfinished sends, as the outbox view lists them. */
  outbox: OutboxItem[]
  onSelectMailbox: (mailbox: Mailbox) => void
  /** The unified inbox with the Unread filter on. */
  onOpenUnread: () => void
  /** The unified inbox with the Priority filter on. */
  onOpenPriority?: () => void
  /** The unified inbox drilled into a Focused/Split Inbox category sub-view. */
  onOpenCategory?: (category: MailCategory) => void
  /** One person's mail across folders and accounts, in the workbench's contact view. */
  onOpenContact: (contact: { address: string; name: string | null }) => void
  /** Opens a saved contact card in the first-level Contacts workspace. */
  onOpenSavedContact?: (contactId: string) => void
  onOpenAccount: (accountId: string) => void
  /** Shows the message in the reader, in the view it belongs to. */
  onOpenEmail: (email: { id: string; accountId: string }) => void
  /** Starts a reply composer for the given message. */
  onReplyEmail?: (emailId: string, intent?: OpenIntent) => void
  /** Opens a draft (from drafts list or assistant) in the compose window or inline composer. */
  onOpenDraft?: (draftId: string, intent?: OpenIntent) => void
  /** Opens a settings pane (e.g. Sync & Backup from attention alerts). */
  onOpenSettings?: (target: SettingsTarget) => void
  /** Opens a prefilled composer draft for a `mailto:` link (e.g. unsubscribe). */
  onMailto?: (mailtoUrl: string, accountId?: string | null) => void
  /** Opens the quick AI connection dialog when the user clicks the gentle setup strip. */
  onConnectAi?: () => void
  /** Replays the active festive ceremony stage on demand. */
  onReplayCeremony?: (payload: CeremonyPayload) => void
  /** Changes when something outside (the command palette) asks to start typing to the assistant. */
  focusInputToken?: number
  /** Open on the conversation rather than the overview: the assistant's island just handed it over. */
  openConversation?: boolean
  /** The workbench's shared verification-code controller: recognition and copying behave as in the list and reader. */
  verification: VerificationCodes
}

/**
 * The Now page (now-page.md): a greeting and what is going on in the mailbox,
 * all computed on this device. It fills the island; the content sits in one
 * column, vertically centred while it is shorter than the island and
 * scrolling when taller. Sections appear only with content.
 */
export const NOW_AI_PROMPT_DISMISSED_KEY = 'mailx.now.aiPromptDismissed'

function readAiPromptDismissed(): boolean {
  try { return localStorage.getItem(instanceStorageKey(NOW_AI_PROMPT_DISMISSED_KEY)) === '1' } catch { return false }
}

export function NowPage({ client, accounts, accountIds, profileDefaultSenderId, folders, syncStates, draftCount, drafts, outbox, onSelectMailbox, onOpenUnread, onOpenPriority, onOpenCategory, onOpenContact, onOpenSavedContact, onOpenAccount, onOpenEmail, onReplyEmail, onOpenDraft, onOpenSettings, onMailto, onConnectAi, onReplayCeremony, focusInputToken, openConversation = false, verification }: NowPageProps) {
  const ambientContext = useAmbientContext()
  const { now, language, segment } = ambientContext
  const minute = useMinuteClock()
  const since = useLastVisit()
  const firstToday = useFirstVisitToday()
  const reducedMotion = usePrefersReducedMotion()
  // The day's first visit plays the full entrance, later ones a lighter one; reduced motion neither.
  const mode = entranceMode(firstToday, reducedMotion)
  const settings = useSettings(client)
  // The conversation lives above this page (it survives leaving it); the input shows only while the assistant is usable.
  const chat = useSharedAssistantChat()
  const assistant = useAssistantUsable(client)
  const assistantEnabled = settings.data?.settings.assistant.enabled ?? true
  const [aiPromptDismissed, setAiPromptDismissed] = useState(readAiPromptDismissed)
  const dismissAiPrompt = () => {
    setAiPromptDismissed(true)
    try { localStorage.setItem(instanceStorageKey(NOW_AI_PROMPT_DISMISSED_KEY), '1') } catch { /* ignore storage errors */ }
  }
  const showAiPrompt = Boolean(onConnectAi && assistantEnabled && !assistant.usable && !aiPromptDismissed)
  const chatOn = chat !== null && assistant.usable
  // Recomputed when the day clock passes midnight; the key changes with it.
  const starts = dayStarts(now)
  const profileScoped = accountIds != null
  const scopeKey = JSON.stringify(accountIds ?? null)
  const overview = useQuery({
    queryKey: [...mailKeys.overview(since, starts), scopeKey],
    queryFn: () => client.getMailOverview({ since, dayStarts: starts, ...(profileScoped ? { accountIds } : {}) }),
    placeholderData: (previous, query) => query?.queryKey.at(-1) === scopeKey ? previous : undefined,
  })
  // Under the mail list keys, so read marks, deletions and sync rounds update it like any list.
  const sources = JSON.stringify(accounts.map(({ id, mailboxSourceId }) => [id, mailboxSourceId]).sort())
  const unreadQuery = profileScoped ? { ...UNREAD_QUERY, accountIds } : UNREAD_QUERY
  const priorityQuery = profileScoped ? { ...PRIORITY_UNREAD_QUERY, accountIds } : PRIORITY_UNREAD_QUERY
  const unreadList = useInfiniteQuery({
    queryKey: mailKeys.emails(sources, unreadQuery),
    queryFn: () => client.listEmails(unreadQuery),
    initialPageParam: null as string | null,
    getNextPageParam: () => null,
  })
  const priorityUnreadList = useInfiniteQuery({
    queryKey: mailKeys.emails(sources, priorityQuery),
    queryFn: () => client.listEmails(priorityQuery),
    initialPageParam: null as string | null,
    getNextPageParam: () => null,
  })
  const refetchUnread = unreadList.refetch
  const refetchPriorityUnread = priorityUnreadList.refetch
  useInboxRefresh(folders, syncStates, () => Promise.all([refetchUnread(), refetchPriorityUnread()]))

  // Nothing but the backdrop until both answers are in (or failed), so the
  // greeting never moves once shown; after that it stays.
  const [shown, setShown] = useState(false)
  if (!shown && !overview.isPending && !unreadList.isPending) setShown(true)

  const data = overview.data
  // The AI sentence starts once the overview is in, for the same period and profile scope the page shows.
  const summary = useNowSummary({ client, enabled: true, ready: data !== undefined, since, dayStarts: starts, accountIds })
  const e2eeSync = useQuery({
    queryKey: e2eeSyncKeys.status(),
    queryFn: () => client.e2eeSyncStatus(),
    enabled: typeof client.e2eeSyncStatus === 'function',
    retry: false,
  })
  const contactDirectory = useContactDirectory()
  const { categoriesById } = useMailCategories(client, true, profileScoped ? { accountIds } : undefined)
  const { tags, tagsById } = useMailTags(client)
  const rulesQuery = useQuery({
    queryKey: ruleKeys.list(),
    queryFn: () => client.listMailRules(),
    enabled: assistant.usable,
    staleTime: 10_000,
  })
  const snoozeAction = useSnoozeEmail(client)
  const markScopeRead = useMarkScopeRead(client)
  const archiveInboxCategory = useArchiveInboxCategory(client)
  const [queuedPrompt, setQueuedPrompt] = useState<{ text: string | null; id: number }>({ text: null, id: 0 })
  const queueAiPrompt = (text: string) => setQueuedPrompt((prev) => ({ text, id: prev.id + 1 }))
  const freshCodes = useFreshCodes(data?.verificationCodes ?? [])
  const freshCandidates = useFreshCodes(data?.codeCandidates ?? [])
  useCodeTargets(verification, [...freshCodes, ...freshCandidates])
  // Only codes the shared recognizer has confirmed, so every one shown can be copied. A candidate
  // (a likely verification mail the overview found no code in yet) counts once the recognizer says so.
  const codes = [...freshCodes, ...freshCandidates].flatMap((code): ShownCode[] => {
    const ready = readyVerificationCode(verification.status(code.emailId))
    return ready ? [{ emailId: code.emailId, accountId: code.accountId, from: code.from, receivedAt: code.receivedAt, ready }] : []
  }).sort((a, b) => Date.parse(b.receivedAt) - Date.parse(a.receivedAt)).slice(0, OVERVIEW_CODES)

  // Needs attention: accounts that stopped, sends that failed or may not have gone. Drafts are a module of their own.
  const attention: AttentionItem[] = accounts.flatMap((account): AttentionItem[] => {
    const sync = syncStates[account.id]
    if (accountProblem(account, sync) !== 'stopped') return []
    const issues = accountIssues(account, sync)
    const key = issues.needsTrust ? 'now:accountConfirm'
      : signInNeeded(account, issues.stoppedForSignIn) ? 'now:accountSignIn' : 'now:accountStopped'
    return [{ id: `account:${account.id}`, icon: Alert02Icon, tone: 'alert', avatar: account, label: t(key, { account: account.displayName }), onClick: () => onOpenAccount(account.id) }]
  })
  const failed = outbox.filter((item) => item.state === 'failed').length
  const unknown = outbox.filter((item) => item.state === 'unknown').length
  if (failed > 0) attention.push({ id: 'failed', icon: MailUpload01Icon, tone: 'alert', label: t('now:outboxFailed', { count: failed }), onClick: () => onSelectMailbox({ kind: 'outbox' }) })
  if (unknown > 0) attention.push({ id: 'unknown', icon: MailUpload01Icon, tone: 'alert', label: t('now:outboxUnknown', { count: unknown }), onClick: () => onSelectMailbox({ kind: 'outbox' }) })
  const openSyncBackup = () => (onOpenSettings ? onOpenSettings({ section: 'syncBackup' }) : requestSettings({ section: 'syncBackup' }))
  const syncStatus = e2eeSync.data
  if (syncStatus?.phase === 'error') {
    attention.push({ id: 'e2ee-sync:error', icon: CloudIcon, tone: 'alert', label: t('now:syncError'), onClick: openSyncBackup })
  } else if (syncStatus?.autoSync && syncStatus?.backend && syncStatus?.phase === 'locked') {
    attention.push({ id: 'e2ee-sync:locked', icon: LockPasswordIcon, label: t('now:syncLocked'), onClick: openSyncBackup })
  }
  // Drafts never set the "attention" line: they pile up and never clear themselves.
  const urgent = attention.length > 0

  // Unread in the unified inbox, as the sidebar counts it; unknown counts show nothing.
  const inboxes = folders.filter((folder) => folder.selectable && folder.role === 'inbox')
  const unread = inboxes.every((folder) => folder.countsKnown) ? inboxes.reduce((total, folder) => total + folder.unreadCount, 0) : 0
  const accountUnread = accounts.length >= 2
    ? accounts.flatMap((account) => {
      const folder = inboxes.find((item) => item.accountId === account.id)
      return folder && folder.countsKnown ? [{ account, folder, unread: folder.unreadCount }] : []
    })
    : []
  const priorityItems = useMemo(() => priorityUnreadList.data?.pages[0]?.items ?? [], [priorityUnreadList.data])
  const unreadPageItems = useMemo(() => unreadList.data?.pages[0]?.items ?? [], [unreadList.data])
  const inboxView = settings.data?.settings.mail.inboxView ?? 'focused'
  const focusedInboxOn = inboxView === 'focused'
  const showCategoryPills = inboxView !== 'simple'
  const inboxRows = useMemo(() => {
    if (focusedInboxOn && data?.focusedUnread !== undefined) return data.focusedUnread
    const priorityIds = new Set(priorityItems.map((email) => email.id))
    return [
      ...priorityItems,
      ...unreadPageItems.filter((email) => !priorityIds.has(email.id)),
    ].slice(0, UNREAD_ROWS)
  }, [focusedInboxOn, data?.focusedUnread, priorityItems, unreadPageItems])
  const categoryUnread = showCategoryPills ? data?.categoryUnread : undefined
  const categoryUnreads = showCategoryPills ? data?.categoryUnreads : undefined
  const hasCategoryUnread = categoryUnreads !== undefined
    ? categoryUnreads.some((item) => item.unread > 0)
    : (categoryUnread?.notifications ?? 0) > 0 || (categoryUnread?.newsletters ?? 0) > 0
  const starredUnread = data?.starredUnread ?? 0
  const priorityUnread = data?.priorityUnread ?? 0
  const newMail = data?.newMail.total ?? 0
  const attachments = useMemo(() => data?.recentAttachments ?? [], [data?.recentAttachments])
  const scheduledOutbox = useMemo(
    () => outbox
      .filter((item) => item.state === 'queued' && item.scheduledAt !== null)
      .sort((a, b) => Date.parse(a.scheduledAt ?? a.notBefore) - Date.parse(b.scheduledAt ?? b.notBefore)),
    [outbox],
  )
  const snoozes = data?.snoozes
  const actionItems = useMemo(() => data?.actionItems ?? [], [data?.actionItems])
  const awaitingReplies = useMemo(() => data?.awaitingReplies ?? [], [data?.awaitingReplies])
  const moduleData: NowData = {
    attention,
    draftCount,
    drafts,
    codes,
    inbox: { newMail, unread, starredUnread, priorityUnread, categoryUnread, categoryUnreads, rows: inboxRows, accountUnread },
    attachments,
    activity: data?.activity,
    away: { sinceTime: Date.parse(since), ms: now.getTime() - Date.parse(since), total: newMail, senders: data?.newMail.senders ?? [] },
    unreadSenders: data?.unreadSenders ?? [],
    snoozes,
    scheduledOutbox,
    actionItems,
    awaitingReplies,
    now,
  }
  const sync = syncSummary(accounts, syncStates)

  const [ambientMode] = useNowAmbientMode()
  const [ambientScene] = useNowAmbientScene()
  const [festiveCeremonyEnabled] = useFestiveCeremonyEnabled()
  const replayCeremony = festiveCeremonyEnabled && onReplayCeremony
    ? resolveReplayCeremony({ date: now, language })
    : null
  const [inConversation, setInConversation] = useState(openConversation)
  const baseMailActions = useNowMailActions(client)
  const [workflowBusyIds, setWorkflowBusyIds] = useState<ReadonlySet<string>>(() => new Set())
  const mailActions = useMemo(() => {
    const busy = workflowBusyIds.size === 0
      ? baseMailActions.busy
      : new Set([...baseMailActions.busy, ...workflowBusyIds])
    return {
      ...baseMailActions,
      busy,
      snooze: (email: { id: string }, until: Date) => void snoozeAction.snooze([email.id], until),
      snoozeBusy: snoozeAction.busy,
    }
  }, [baseMailActions, snoozeAction, workflowBusyIds])
  const context = lineContext(now, language, { attention: urgent, newMail, unread })
  const nothingPending = data !== undefined && attention.length === 0 && draftCount === 0 && newMail === 0 && unread === 0
    && starredUnread === 0 && priorityUnread === 0 && !hasCategoryUnread
    && codes.length === 0 && attachments.length === 0
    && (snoozes?.awakened.length ?? 0) === 0 && (snoozes?.activeCount ?? 0) === 0
    && (snoozes?.overdueWatches?.length ?? 0) === 0 && (snoozes?.activeWatchCount ?? 0) === 0
    && scheduledOutbox.length === 0
    && actionItems.length === 0 && awaitingReplies.length === 0

  const remoteAccounts = useMemo(
    () => accounts.filter((account) => account.authentication.kind !== 'local'),
    [accounts],
  )
  const defaultId = settings.data?.settings.compose.defaultAccountId
  const greetingAccount = (profileDefaultSenderId ? remoteAccounts.find((account) => account.id === profileDefaultSenderId) : undefined)
    ?? (defaultId ? remoteAccounts.find((account) => account.id === defaultId) : undefined)
    ?? remoteAccounts[0]
  const name = greetingAccount?.senderName?.trim() || null
  const greeting = name ? t(`now:greetingNamed.${segment}`, { name }) : t(`now:greeting.${segment}`)
  const date = new Intl.DateTimeFormat(language, { month: 'long', day: 'numeric', weekday: 'long' }).format(now)

  // The order is worked out once for the stay; hiding and snoozing apply as they happen.
  const nowSettings = settings.data?.settings.now ?? DEFAULT_NOW
  const sinceTime = Date.parse(since)
  const slots = useModuleOrder(shown && !settings.isPending, nowSettings, { now, awayMs: now.getTime() - sinceTime, firstToday, data: moduleData } satisfies NowContext)
  const { snoozed, snooze, restore } = useSnoozed()
  const today = localDay(now)
  const updateNow = useUpdateNow(client)
  const queryClient = useQueryClient()

  const hideForever = (module: NowModule) => {
    const current = latestSettingsSnapshot(queryClient)?.settings.now ?? nowSettings
    if (current.hidden.includes(module.id)) return
    const failure = () => toast.error(t('now:hideFailed'))
    updateNow.mutate({ hidden: [...current.hidden, module.id] }, { onError: failure })
    toast.info(t('now:hidden', { module: module.title() }), {
      description: t('now:hiddenHint'),
      action: {
        label: t('now:undo'),
        onClick: () => {
          const latest = latestSettingsSnapshot(queryClient)?.settings.now ?? current
          updateNow.mutate({ hidden: latest.hidden.filter((id) => id !== module.id) }, { onError: failure })
        },
      },
    })
  }
  const hideToday = (module: NowModule) => {
    snooze(module.id, module.signature(moduleData))
    // The module's button is gone with it; the toast offers the way back.
    toast.info(t('now:hiddenToday', { module: module.title() }), {
      action: { label: t('now:undo'), onClick: () => restore(module.id) },
    })
  }
  const setWorkflowBusy = (emailId: string, active: boolean) => {
    setWorkflowBusyIds((current) => {
      if (active) {
        if (current.has(emailId)) return current
        return new Set(current).add(emailId)
      }
      if (!current.has(emailId)) return current
      const next = new Set(current)
      next.delete(emailId)
      return next
    })
  }
  const acknowledgeSnooze = (emailId: string) => {
    if (workflowBusyIds.has(emailId)) return
    setWorkflowBusy(emailId, true)
    const work = typeof client.dismissReminders === 'function'
      ? client.dismissReminders({ emailIds: [emailId] })
      : client.acknowledgeSnooze([emailId])
    void work
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.emailDetails() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
        void queryClient.invalidateQueries({ queryKey: mailKeys.reminders() })
      })
      .catch((error) => toast.error(t('now:snoozeAcknowledgeFailed'), { description: errorDetail(error) }))
      .finally(() => setWorkflowBusy(emailId, false))
  }
  const dismissReply = (emailId: string) => {
    if (workflowBusyIds.has(emailId)) return
    setWorkflowBusy(emailId, true)
    void client.setReplyDismissed([emailId], true)
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
        toast.info(t('now:replyDismissed'), {
          action: {
            label: t('now:undo'),
            onClick: () => {
              void client.setReplyDismissed([emailId], false)
                .then(() => { void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() }) })
                .catch((error) => toast.error(t('now:replyUndoFailed'), { description: errorDetail(error) }))
            },
          },
        })
      })
      .catch((error) => toast.error(t('now:replyDismissFailed'), { description: errorDetail(error) }))
      .finally(() => setWorkflowBusy(emailId, false))
  }
  const accountsById = useMemo(() => new Map(accounts.map((account) => [account.id, account])), [accounts])
  const excludedAiAccounts = useMemo(
    () => new Set(settings.data?.settings.assistant.excludedAccounts ?? []),
    [settings.data?.settings.assistant.excludedAccounts],
  )
  const env: NowRenderEnv = {
    data: moduleData,
    language,
    minute,
    mode,
    sinceTime,
    verification,
    contactAccountId: remoteAccounts[0]?.id ?? '',
    accountsById,
    excludedAiAccounts,
    categoriesById,
    tagsById,
    mailboxLabel: settings.data?.settings.appearance.mailboxLabel ?? 'name',
    tagIndicator: settings.data?.settings.appearance.tagIndicator ?? 'dotAndName',
    weekStartsOn: settings.data?.settings.appearance.weekStartsOn,
    accountIds,
    client,
    folders,
    mailActions,
    actions: {
      onSelectMailbox,
      onOpenUnread,
      onOpenPriority,
      onOpenCategory,
      onMarkCategoryRead: (category, unreadCount) => markScopeRead.requestMarkScopeRead({
        scope: { kind: 'inboxCategory', category, accountId: null, focusedOnly: focusedInboxOn },
        accountIds: accountIds ?? undefined,
        label: categoryDisplayName(category, categoriesById),
        unreadCount,
        countsKnown: true,
      }),
      onArchiveCategory: (category) => void archiveInboxCategory({
        category,
        ...(accountIds != null ? { accountIds } : {}),
        focusedOnly: focusedInboxOn,
      }),
      onOpenContact,
      onOpenAccount,
      onOpenEmail,
      onReplyEmail,
      onAcknowledgeSnooze: acknowledgeSnooze,
      onDismissReply: dismissReply,
      onOpenDraft,
      onMailto,
      onAskAi: chatOn ? queueAiPrompt : undefined,
    },
  }
  // A failed overview is reported once, where its first module would be.
  const overviewFailed = overview.isError && data === undefined
  let overviewReported = false
  let index = 1
  const next = () => index++
  const visibleModules: NowModule[] = []
  const errorAt = new Set<NowModuleId>()
  for (const id of slots ?? ([] as NowModuleId[])) {
    const module = moduleById(id)
    if (suppressed(module, nowSettings, snoozed, moduleData, today)) continue
    if (overviewFailed && module.fromOverview && !overviewReported) {
      overviewReported = true
      errorAt.add(module.id)
    }
    if (module.hasContent(moduleData)) visibleModules.push(module)
  }
  // Adjacent compact modules pair into two columns on wide screens without changing order.
  const isPairable = (id: NowModuleId) => PAIRABLE_MODULES.has(id)
    && (id !== 'drafts' || (drafts?.length ?? 0) <= 1)
    && (id !== 'schedule' || ((snoozes?.awakened.length ?? 0) === 0 && (snoozes?.overdueWatches?.length ?? 0) === 0))
  const paired = new Set<NowModuleId>()
  for (let i = 0; i < visibleModules.length - 1; i += 1) {
    const current = visibleModules[i]
    const following = visibleModules[i + 1]
    if (isPairable(current.id) && isPairable(following.id)) {
      paired.add(current.id)
      paired.add(following.id)
      i += 1
    }
  }
  const blocks: ReactNode[] = []
  let errorRendered = false
  for (const module of visibleModules) {
    if (errorAt.has(module.id)) {
      errorRendered = true
      blocks.push(
        <div key="overview-error" {...motionProps(mode, next(), 'px-3 lg:col-span-2')}>
          <ErrorNotice message={t('now:overviewFailed')} detail={errorDetail(overview.error)} actionLabel={t('now:retry')} onAction={() => void overview.refetch()} actionDisabled={overview.isFetching} />
        </div>,
      )
    }
    const section = (
      <ModuleSection
        key={module.id}
        title={module.title()}
        compact={module.compact}
        mode={mode}
        index={next()}
        className={paired.has(module.id) ? 'lg:col-span-1' : 'lg:col-span-2'}
        menu={module.hideable ? { onHideToday: () => hideToday(module), onHideForever: () => hideForever(module) } : undefined}
      >
        {module.render(env)}
      </ModuleSection>
    )
    blocks.push(
      module.id === 'actions'
        ? (
          <FailureBoundary key={module.id} area="actionItems" onFailure={reportFailureTo(client)} resetKey={module.signature(moduleData)}>
            {section}
          </FailureBoundary>
        )
        : section,
    )
  }
  if (overviewReported && !errorRendered) {
    blocks.push(
      <div key="overview-error" {...motionProps(mode, next(), 'px-3 lg:col-span-2')}>
        <ErrorNotice message={t('now:overviewFailed')} detail={errorDetail(overview.error)} actionLabel={t('now:retry')} onAction={() => void overview.refetch()} actionDisabled={overview.isFetching} />
      </div>,
    )
  }

  // The conversation view keeps this much of the overview: the greeting and, when known, the unread count.
  const chatSummary = unread > 0 ? `${greeting} · ${t('ai:chat.summaryUnread', { count: unread })}` : greeting
  const suggestions = nowSuggestions(moduleData, {
    excludedAiAccounts,
    resolveSenderName: (from) => displayName(withContactName(contactDirectory, from)),
  })
  const mentionSources = useMemo(() => ({
    contacts: contactDirectory.contacts,
    emails: [
      ...(snoozes?.awakened ?? []),
      ...(snoozes?.overdueWatches ?? []),
      ...awaitingReplies.map((item) => item.email),
      ...actionItems.map((item) => item.email),
      ...inboxRows,
      ...attachments.map((item) => item.email),
    ],
    folders,
    drafts: drafts ?? [],
    tags,
    rules: rulesQuery.data ?? [],
    accountsById,
    excludedAccountIds: excludedAiAccounts,
  }), [contactDirectory.contacts, snoozes, awaitingReplies, actionItems, inboxRows, attachments, folders, drafts, tags, rulesQuery.data, accountsById, excludedAiAccounts])

  return (
    <div data-slot="now-page" className="relative min-h-0 flex-1 overflow-hidden bg-background">
      <NowAmbient context={ambientContext} scene={ambientScene} mode={ambientMode} dimmed={inConversation} />
      <NowChatShell
        client={client}
        chat={chat}
        usable={assistant.usable}
        globalMailScope={profileScoped}
        service={assistant.service}
        summary={chatSummary}
        suggestions={suggestions}
        mentionSources={mentionSources}
        onConversationChange={setInConversation}
        onOpenEmail={onOpenEmail}
        onOpenDraft={onOpenDraft ?? noop}
        onOpenContact={onOpenSavedContact}
        accounts={accounts}
        folders={folders}
        onSelectMailbox={onSelectMailbox}
        focusToken={focusInputToken}
        openConversation={openConversation}
        queuedPrompt={queuedPrompt.text !== null ? { text: queuedPrompt.text, id: queuedPrompt.id } : null}
        onQueuedPromptHandled={() => setQueuedPrompt((prev) => ({ ...prev, text: null }))}
      >
      <div className="relative h-full overflow-y-auto">
        {/* The column sits between two spacers that share the free height 2:3, so a
            short page rests a little above the middle and a long one scrolls. */}
        <div className="flex min-h-full flex-col px-5 sm:px-10">
          <div aria-hidden className="min-h-10 flex-[2] sm:min-h-14" />
          {shown && (
            <div data-slot="now-content" className="mx-auto grid w-full max-w-210 shrink-0 grid-cols-1 gap-x-6 gap-y-8 lg:grid-cols-2">
              <header {...motionProps(mode, 0, 'px-3 lg:col-span-2')}>
                <div className="flex flex-wrap items-center gap-2.5">
                  <p className="text-sm text-muted-foreground">{date}</p>
                  {replayCeremony && (
                    <button
                      type="button"
                      data-slot="now-ceremony-replay"
                      onClick={() => onReplayCeremony?.(replayCeremony)}
                      className="inline-flex cursor-pointer items-center gap-1 rounded-full bg-amber-500/12 px-2.5 py-0.5 text-xs font-medium text-amber-700 transition-colors hover:bg-amber-500/18 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring dark:bg-amber-400/14 dark:text-amber-300 dark:hover:bg-amber-400/22"
                    >
                      <span aria-hidden="true" className="text-[10px]">✦</span>
                      <span>{replayCeremony.replayChip}</span>
                    </button>
                  )}
                </div>
                <h1 className="mt-1 text-3xl font-semibold tracking-tight text-balance"><GreetingIcon segment={segment} mode={mode} />{greeting}</h1>
                <SummaryLine client={client} preset={data ? summaryLine(now, context) : null} summary={summary} mode={mode} />
                <NowBriefing
                  client={client}
                  ready={data !== undefined}
                  since={since}
                  dayStarts={starts}
                  accountIds={accountIds}
                  scopeKey={scopeKey}
                  accounts={accounts}
                  folders={folders}
                  onOpenEmail={onOpenEmail}
                  onOpenDraft={onOpenDraft ?? noop}
                  onOpenContact={onOpenSavedContact}
                  onSelectMailbox={onSelectMailbox}
                />
                {nothingPending && (
                  <div data-slot="now-quiet-badge" className="mt-4 inline-flex items-center gap-2 rounded-full bg-muted/55 px-3.5 py-1.5 text-sm text-muted-foreground">
                    <HugeiconsIcon aria-hidden icon={SparklesIcon} className="size-3.5 shrink-0 text-primary/70" />
                    <span>{context.kind !== 'clear' ? t('now:allClear') : t('now:quietMoment')}</span>
                  </div>
                )}
              </header>

              {blocks}

              {showAiPrompt && (
                <div
                  data-slot="now-ai-prompt"
                  {...motionProps(mode, next(), 'flex flex-wrap items-center gap-2.5 rounded-2xl bg-muted/45 px-4 py-2.5 text-xs text-muted-foreground lg:col-span-2')}
                >
                  <AiMark className="size-3.5 shrink-0" />
                  <span className="min-w-0 flex-1 leading-relaxed">{t('now:aiPrompt')}</span>
                  <div className="flex shrink-0 items-center gap-1">
                    <Button type="button" variant="ghost" size="sm" onClick={onConnectAi} className="h-7 px-2.5 text-xs font-medium text-foreground">
                      {t('now:aiPromptConnect')}
                    </Button>
                    <IconButton label={t('now:aiPromptDismiss')} size="icon-xs" onClick={dismissAiPrompt} className="text-muted-foreground hover:text-foreground">
                      <HugeiconsIcon icon={Cancel01Icon} strokeWidth={2} className="size-3.5" aria-hidden="true" />
                    </IconButton>
                  </div>
                </div>
              )}

              {sync && (
                <p data-slot="now-sync" {...motionProps(mode, next(), 'flex items-center gap-1.5 px-3 text-xs text-muted-foreground lg:col-span-2')}>
                  {sync.kind === 'synced' ? (
                    <>
                      {t('now:syncedAt', { time: relativeTime(sync.at, language, minute) })}
                      <HugeiconsIcon
                        aria-hidden
                        data-slot="now-sync-icon"
                        icon={CheckmarkCircle02Icon}
                        className="size-3.5 shrink-0 text-[color-mix(in_oklab,var(--color-emerald-600)_60%,var(--muted-foreground))] dark:text-[color-mix(in_oklab,var(--color-emerald-400)_60%,var(--muted-foreground))]"
                      />
                    </>
                  ) : t(sync.kind === 'syncing' ? 'now:syncing' : 'now:syncIssue')}
                </p>
              )}
            </div>
          )}
          {/* Room for the input when it is there, so the last block can scroll clear of it. */}
          <div aria-hidden className={cn('flex-[3]', chatOn ? 'min-h-[calc(var(--chat-footer-h,0px)+2rem)]' : 'min-h-16')} />
        </div>
      </div>
      </NowChatShell>
      <MarkScopeReadDialog
        pending={markScopeRead.pending}
        busy={markScopeRead.busy}
        onCancel={markScopeRead.cancel}
        onConfirm={markScopeRead.confirm}
      />
    </div>
  )
}

const noop = () => undefined

/**
 * Refetches the unread list when a sync round changed an inbox: the workbench
 * only marks other lists stale, and this one is on screen.
 */
function useInboxRefresh(folders: Folder[], syncStates: Record<string, AccountSyncState>, refetch: () => unknown) {
  const revision = JSON.stringify(folders.filter((folder) => folder.selectable && folder.role === 'inbox').map((folder) => [
    folder.id,
    syncStates[folder.accountId]?.generation ?? 0,
    syncStates[folder.accountId]?.folders.find((state) => state.folderId === folder.id)?.dataRevision ?? 0,
  ]).sort())
  const seen = useRef(revision)
  useEffect(() => {
    if (seen.current === revision) return
    seen.current = revision
    void refetch()
  }, [revision, refetch])
}

/** Asks the shared controller to recognize the codes and candidates; nothing while the page is gone. */
function useCodeTargets(verification: VerificationCodes, codes: (OverviewCode | CodeCandidate)[]) {
  const key = JSON.stringify(codes.map((code): VerificationTarget => ({ emailId: code.emailId, bodyState: code.bodyState })))
  const targets = useMemo(() => JSON.parse(key) as VerificationTarget[], [key])
  const request = verification.requestVisible
  useEffect(() => { request(targets) }, [request, targets])
  useEffect(() => () => { request([]) }, [request])
}

function summaryLine(now: Date, context: LineContext) {
  const key: NowKey = lineKey(now, context)
  switch (context.kind) {
    case 'newMail': return t(key, { count: context.count })
    case 'newYearEve': return t(key, { year: context.year })
    case 'holiday': return t(key, { holiday: t(`now:holidays.${context.holiday}`) })
    case 'solarTerm': return t(key, { term: t(`now:solarTerms.${context.term}`) })
    default: return t(key)
  }
}
