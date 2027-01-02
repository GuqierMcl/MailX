import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useMemo, useRef, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Archive03Icon,
  AtSignIcon,
  Bookmark02Icon,
  Calendar03Icon,
  Cancel01Icon,
  CircleArrowUp01Icon,
  Clock01Icon,
  Delete02Icon,
  File01Icon,
  Folder01Icon,
  InboxIcon,
  LanguagesIcon,
  Layers01Icon,
  Mail01Icon,
  MailReply01Icon,
  News01Icon,
  Notification03Icon,
  PaintBoardIcon,
  PencilEdit02Icon,
  PinIcon,
  PrinterIcon,
  RefreshIcon,
  Search01Icon,
  SentIcon,
  Settings01Icon,
  SidebarLeftIcon,
  SlidersHorizontalIcon,
  SparklesIcon,
  SpamIcon,
  StarIcon,
  SunriseIcon,
  Tag01Icon,
  UnavailableIcon,
  UserAdd01Icon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import { useQuery } from '@tanstack/react-query'
import type { Account, EmailListQuery, EmailSummary, Folder, InboxView, MailAddress, MailCategory, MailCategoryDef, MailTag, ThemeMode } from '@/generated/accounts'
import {
  Command,
  CommandDialog,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from '@/components/ui/command'
import { useShell } from '@/features/shell/shell-context'
import { useOptionalUpdater } from '@/features/updater/updater-context'
import { updateVersion } from '@/features/updater/types'
import { useSettings, useUpdateAppearance, useUpdateMailSettings } from '@/features/settings/settings-queries'
import { useAssistantUsable } from '@/features/ai/use-assistant-usable'
import type { SettingsTarget } from '@/features/settings/settings-dialog'
import type { EmailTranslation } from './translation/use-email-translation'
import type { MailxClient } from '@/lib/mailx-client'
import { matchesTextOrPinyinInitials } from '@/lib/pinyin-match'
import { contactKeys, mailKeys } from '@/lib/query-client'
import { AccountBar } from '@/features/accounts/account-mark'
import { displayName, emailQuery, formatListTime } from './format'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { folderLabel, totalSetAsideCount, totalSnoozedCount, type Mailbox } from './mailbox'
import { resolveSidebarLayout, type SidebarItemId } from './sidebar-layout'
import { pinnedFolderLabel } from './folder-tree'
import { cn } from '@/lib/utils'
import { DateSearchCalendar } from './date-search-calendar'
import { AdvancedSearchPanel } from './advanced-search-panel'
import { categoryDisplayName, categoryIconElement, defaultBuiltinCategories } from './category-utils'
import { dateSearchLabel, parseCategorySearch, parseDateSearch, parseTagSearch, readSavedSearchScope, resolveDateSearch, writeSavedSearchScope, type DateSearchFilter, type MailSearchQuery, type SearchScopeMode } from './date-search'
import {
  advancedFieldLabels,
  buildFieldQueryParams,
  detectTrailingPeopleOperator,
  hasActiveMailSearch,
  mergeMailSearchFields,
  normalizeMailSearch,
  parseSearchOperators,
  sameMailSearch,
  type AdvancedFocusField,
} from './search-operators'
import { TagDot } from './tag-badge'
import { parseMailSearchHighlights } from './search-highlight'
import { HighlightText } from './search-highlight-text'

/** The core rejects longer search text. */
const SEARCH_MAX_CHARS = 256

const RESULT_LIMIT = 8
const SEARCH_DELAY_MS = 200
const PRESETS: DateSearchFilter[] = [{ kind: 'today' }, { kind: 'lastDays', days: 7 }, { kind: 'thisMonth' }]
const THEME_LABELS: Record<ThemeMode, string> = { get system() { return t('mail:systemTheme') }, get light() { return t('mail:lightTheme') }, get dark() { return t('mail:darkTheme') } }

export type CommandPaletteProps = {
  client: MailxClient
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Which view to open into: normal search/commands or the visual advanced search form. */
  initialView?: 'default' | 'advanced'
  /** Names what a search covers, e.g. "工作邮箱 · 收件箱". */
  scope: string
  /** The search currently applied to the message list. */
  search: MailSearchQuery
  now: Date
  /** The current list's scope, without its search conditions. */
  scopeQuery: Partial<EmailListQuery>
  sourceIdentity: string
  /** Names the cross-folder global scope, e.g. "全部邮件" or "工作组 · 全部邮件". */
  allScope?: string
  /** Cross-folder query without search conditions, excluding Junk and Trash. */
  allScopeQuery?: Partial<EmailListQuery>
  /** Cache identity for cross-folder previews across the active workspace. */
  allSourceIdentity?: string
  /** Start on the current view when standing inside an isolated view excluded from All mail (Junk, Trash, Blocked, Contact). */
  preferCurrentScope?: boolean
  /** Remembered default search scope preference. */
  preferredScope?: SearchScopeMode
  onPreferredScopeChange?: (mode: SearchScopeMode) => void
  accounts: Account[]
  folders: Folder[]
  onApplySearch: (search: MailSearchQuery) => void
  /** Applies the search and selects the message once the list shows it. */
  onOpenEmail: (email: EmailSummary, search: MailSearchQuery) => void
  onSelectMailbox: (mailbox: Mailbox) => void
  onOpenCategory?: (category: MailCategory) => void
  onOpenSubscriptions?: () => void
  categories?: MailCategoryDef[]
  onOpenAccounts: () => void
  onAddAccount: () => void
  onOpenSettings: (target?: SettingsTarget) => void
  onCompose: () => void
  onComposeTo?: (recipient: MailAddress) => void
  onComposeToGroup?: (recipients: MailAddress[]) => void
  onOpenContact?: (contactId: string) => void
  /** "问 AI": the caller opens the Now page and focuses its input. Offered only while the assistant is usable. */
  onAskAi?: () => void
  /** Opens the snooze picker for the currently open/selected inbox email(s). */
  onSnoozeCurrent?: () => void
  /** Cancels snooze on the currently open snoozed email. */
  onUnsnoozeCurrent?: () => void
  /** Sets aside the currently open/selected inbox email. */
  onSetAsideCurrent?: () => void
  /** Returns the currently open set-aside email back to Inbox. */
  onUnsetAsideCurrent?: () => void
  /** Opens Watch-for-Reply picker for the currently open sent/own-sent email. */
  onWatchReplyCurrent?: () => void
  /** Cancels Watch-for-Reply on the currently open watched email. */
  onUnwatchReplyCurrent?: () => void
  /** Total active/due reminders across the current workspace scope. */
  remindersTotal?: number
  /** Opens the currently open message as a brand-new draft ("Edit as New"). */
  onEditAsNewCurrent?: () => void
  /** Prints the currently open message or expanded conversation messages. */
  onPrintCurrent?: { label: string; run: () => void }
  /** "连接 AI": offered while the assistant is enabled but no model is configured yet. */
  onConnectAi?: () => void
  /** Translation of the open message; null when no translatable message is on screen. */
  translation?: EmailTranslation | null
  /** Whether locally blocked senders exist so the Blocked view appears in jump commands. */
  showBlocked?: boolean
  /** Local mail tags shown as jump targets. */
  tags?: MailTag[]
  profileCommands?: { id: string; title: string; run: () => void; preferExactMatch?: boolean }[]
  syncAccounts?: Account[]
  /** Account group actions (only rendered when >= 2 accounts or existing groups). */
  onNewAccountGroup?: () => void
  onGroupAccountsByProvider?: () => void
  canAutoGroupAccounts?: boolean
}

type Entry = { id: string; title: string; keywords?: string; color?: string | null; icon: Parameters<typeof HugeiconsIcon>[0]['icon']; run: () => void; keepOpen?: boolean }

const matches = (text: string, entry: Pick<Entry, 'title' | 'keywords'>) => {
  const haystack = `${entry.title} ${entry.keywords ?? ''}`.toLowerCase()
  return text.toLowerCase().split(/\s+/).filter(Boolean).every((word) => haystack.includes(word))
}

export function CommandPalette(props: CommandPaletteProps) {
  const [session, setSession] = useState({ open: props.open, openKey: 0 })
  if (props.open !== session.open) {
    setSession({ open: props.open, openKey: session.openKey + Number(props.open) })
  }
  return (
    <CommandDialog open={props.open} onOpenChange={props.onOpenChange}>
      {/* Preserve the contents through the exit animation, then start a fresh draft on reopen. */}
      <PaletteBody key={session.openKey} {...props} />
    </CommandDialog>
  )
}

function PaletteBody({
  client, open, onOpenChange, initialView = 'default', scope, search, now, scopeQuery, sourceIdentity, allScope, allScopeQuery, allSourceIdentity, preferCurrentScope = false, preferredScope, onPreferredScopeChange, accounts, folders,
  onApplySearch, onOpenEmail, onSelectMailbox, onOpenCategory, onOpenSubscriptions, categories, onOpenAccounts, onAddAccount, onOpenSettings, onCompose, onComposeTo, onComposeToGroup, onOpenContact, onAskAi, onSnoozeCurrent, onUnsnoozeCurrent, onSetAsideCurrent, onUnsetAsideCurrent, onWatchReplyCurrent, onUnwatchReplyCurrent, remindersTotal, onEditAsNewCurrent, onPrintCurrent, onConnectAi, translation, showBlocked = false, tags = [], profileCommands = [], syncAccounts = accounts,
  onNewAccountGroup, onGroupAccountsByProvider, canAutoGroupAccounts = false,
}: CommandPaletteProps) {
  const { i18n } = useTranslation()
  const [text, setText] = useState('')
  const [debounced, setDebounced] = useState('')
  const [draft, setDraft] = useState<MailSearchQuery>(() => normalizeMailSearch(search))
  const [view, setView] = useState<'default' | 'advanced' | 'calendar'>(() => (
    initialView === 'advanced' && accounts.length > 0 ? 'advanced' : 'default'
  ))
  const [calendarReturnView, setCalendarReturnView] = useState<'default' | 'advanced'>('default')
  const [advancedFocus, setAdvancedFocus] = useState<AdvancedFocusField | null>(null)
  const [activeItem, setActiveItem] = useState('')
  const canSwitchScope = Boolean(accounts.length > 0 && allScope && allScopeQuery && allScope !== scope)
  const appliedScope: SearchScopeMode = search.scope === 'all' ? 'all' : 'current'
  const [scopeMode, setScopeMode] = useState<SearchScopeMode>(() => {
    if (!canSwitchScope) return 'current'
    if (hasActiveMailSearch(search)) return appliedScope
    if (preferCurrentScope) return 'current'
    return preferredScope ?? readSavedSearchScope()
  })
  const [previewOverride, setPreviewOverride] = useState<SearchScopeMode | null>(null)
  const navSourceRef = useRef<'keyboard' | 'pointer'>('keyboard')
  const inputRef = useRef<HTMLInputElement>(null)
  const shell = useShell()
  const updater = useOptionalUpdater()
  const settings = useSettings(client)
  const contactDirectory = useContactDirectory()
  const assistant = useAssistantUsable(client)
  const updateAppearance = useUpdateAppearance(client)
  const updateMailSettings = useUpdateMailSettings(client)
  const inboxView: InboxView = settings.data?.settings.mail.inboxView ?? 'focused'
  const effectiveCategories = useMemo(
    () => (categories && categories.length > 0 ? categories : defaultBuiltinCategories()),
    [categories],
  )
  const categoriesById = useMemo(
    () => new Map(effectiveCategories.map((cat) => [cat.id, cat])),
    [effectiveCategories],
  )
  const enabledCategories = useMemo(
    () => effectiveCategories.filter((cat) => cat.enabled),
    [effectiveCategories],
  )
  const tagsById = useMemo(
    () => new Map(tags.map((tag) => [tag.id, tag])),
    [tags],
  )
  const theme = settings.data?.settings.appearance.theme
  const appearance = settings.data?.settings.appearance
  const weekStartsOn = appearance?.weekStartsOn ?? 'monday'
  const trimmed = text.trim()
  const parsedOperators = parseSearchOperators(trimmed)
  const textAfterOperators = parsedOperators.matched ? parsedOperators.text : trimmed
  const parsedTag = parseTagSearch(textAfterOperators, tags)
  const textAfterTag = parsedTag ? parsedTag.text : textAfterOperators
  const parsedCategory = parseCategorySearch(textAfterTag, effectiveCategories)
  const textAfterCategory = parsedCategory ? parsedCategory.text : textAfterTag
  const parsed = parseDateSearch(textAfterCategory, now)
  const draftTagIds = draft.tagIds ?? []
  const primary: MailSearchQuery = mergeMailSearchFields(draft, {
    ...parsedOperators.fields,
    text: parsed ? parsed.text : textAfterCategory,
    ...(parsed?.date ? { date: parsed.date } : {}),
    ...(parsedCategory?.category ? { category: parsedCategory.category } : {}),
    ...(parsedTag?.tagIds ? { tagIds: parsedTag.tagIds } : {}),
  })
  const primaryExceedsMax = [primary.text, primary.from, primary.to, primary.subject, primary.body, primary.attachment]
    .some((value) => (value?.length ?? 0) > SEARCH_MAX_CHARS)
  const mailHighlights = parseMailSearchHighlights(primary)
  const literal: MailSearchQuery = normalizeMailSearch({
    ...draft,
    text: [draft.text, trimmed].filter(Boolean).join(' '),
  })
  const draftHasFilter = hasActiveMailSearch(draft)
  const draftChanged = !sameMailSearch(draft, search)
    || (draftHasFilter && scopeMode !== appliedScope)
  const label = (value: MailSearchQuery) =>
    [
      ...advancedFieldLabels(value),
      value.category && categoryDisplayName(value.category, categoriesById),
      ...(value.tagIds ?? []).map((id) => tagsById.get(id)?.name).filter(Boolean),
      value.date && dateSearchLabel(value.date, i18n.language),
      value.text,
    ].filter(Boolean).join(' · ')
  const searchOptionLabel = (targetScope: string, value: MailSearchQuery) =>
    value.date && !value.text && !value.category && !(value.tagIds?.length) && advancedFieldLabels(value).length === 0
      ? t('mail:searchDateInScope', { scope: targetScope, date: label(value) })
      : t('mail:searchTermInScope', { scope: targetScope, query: label(value) })
  const trailingPeople = useMemo(() => detectTrailingPeopleOperator(text), [text])
  const trailingContactSuggestions = useMemo(() => {
    if (!trailingPeople) return []
    const q = trailingPeople.query.trim().toLowerCase()
    const out: { id: string; displayName: string; address: string }[] = []
    for (const contact of contactDirectory.contacts) {
      const primaryEmail = contact.emails.find((e) => e.isPrimary) ?? contact.emails[0]
      if (!primaryEmail) continue
      const hit = !q
        || matchesTextOrPinyinInitials(contact.displayName, q)
        || matchesTextOrPinyinInitials(contact.company, q)
        || contact.emails.some((e) => e.address.toLowerCase().includes(q))
      if (!hit) continue
      // Skip exact already-typed addresses so Enter applies the search instead of re-selecting a token.
      if (q && primaryEmail.address.toLowerCase() === q) continue
      out.push({ id: contact.id, displayName: contact.displayName, address: primaryEmail.address })
      if (out.length >= 5) break
    }
    return out
  }, [contactDirectory.contacts, trailingPeople])

  const scopeConfig = (mode: SearchScopeMode) => mode === 'all' && canSwitchScope
    ? { mode: 'all' as const, label: allScope!, query: allScopeQuery!, identity: allSourceIdentity ?? sourceIdentity }
    : { mode: 'current' as const, label: scope, query: scopeQuery, identity: sourceIdentity }
  const activeScope = scopeConfig(scopeMode)
  const alternateScope = canSwitchScope ? scopeConfig(scopeMode === 'all' ? 'current' : 'all') : null
  const previewScope = scopeConfig(previewOverride ?? scopeMode)

  const selectScopeMode = (nextMode: SearchScopeMode) => {
    if (!canSwitchScope) return
    writeSavedSearchScope(nextMode)
    onPreferredScopeChange?.(nextMode)
    setScopeMode(nextMode)
    setPreviewOverride(null)
    const nextDraftChanged = !sameMailSearch(draft, search)
      || (draftHasFilter && nextMode !== appliedScope)
    if (!trimmed && view === 'default') {
      if (nextDraftChanged) setActiveItem('search:draft')
      else if (activeItem === 'search:draft') setActiveItem('')
    }
    if (view === 'default') inputRef.current?.focus()
  }

  const handleActiveItemChange = (nextValue: string) => {
    setActiveItem(nextValue)
    if (nextValue === 'search:other-scope' && alternateScope) {
      // Only keyboard navigation onto the alternate scope row previews it; passing
      // the pointer across it on the way down to a previewed message must not
      // trigger a cross-scope refetch or tear down the clicked row.
      if (navSourceRef.current === 'keyboard') {
        setPreviewOverride(alternateScope.mode)
      }
    } else if (!nextValue.startsWith('mail:')) {
      setPreviewOverride(null)
    }
  }

  useEffect(() => {
    const timer = setTimeout(() => setDebounced(text.trim()), SEARCH_DELAY_MS)
    return () => clearTimeout(timer)
  }, [text])

  const query = emailQuery({
    ...previewScope.query,
    archive: previewScope.query.archive ?? 'include',
    snooze: previewScope.query.snooze ?? 'include',
    setAside: previewScope.query.setAside ?? 'include',
    category: primary.category ?? previewScope.query.category ?? null,
    ...(primary.tagIds?.length ? { tagIds: primary.tagIds } : {}),
    text: primary.text || null,
    ...buildFieldQueryParams(primary),
    hasAttachment: primary.hasAttachment ? true : (previewScope.query.hasAttachment ?? null),
    unread: primary.unread ? true : (previewScope.query.unread ?? null),
    starred: primary.starred ? true : (previewScope.query.starred ?? null),
    ...resolveDateSearch(primary.date, now, weekStartsOn),
    limit: RESULT_LIMIT,
  })
  const previewEnabled = open && view === 'default' && trimmed !== '' && trimmed === debounced && !primaryExceedsMax
  const results = useQuery({
    queryKey: mailKeys.palette(previewScope.identity, previewScope.mode, query),
    queryFn: () => client.listEmails(query),
    enabled: previewEnabled,
    placeholderData: (previous, prior) =>
      prior?.queryKey[2] === previewScope.identity && prior?.queryKey[3] === previewScope.mode ? previous : undefined,
  })
  const contactGroupsQuery = useQuery({
    queryKey: contactKeys.groups(),
    queryFn: () => client.listContactGroups(),
    enabled: open && view === 'default' && trimmed.length > 0 && Boolean(onComposeToGroup),
  })

  const close = () => onOpenChange(false)
  const act = (run: () => void) => () => {
    close()
    run()
  }
  const openAdvancedView = (focusField: AdvancedFocusField | null = null) => {
    if (trimmed) {
      setDraft(primary)
      setText('')
    }
    setAdvancedFocus(focusField)
    setView('advanced')
  }
  const applyDate = (date: DateSearchFilter) => {
    if (calendarReturnView === 'advanced') {
      setDraft((current) => ({ ...current, date }))
      setView('advanced')
      return
    }
    close()
    onApplySearch(normalizeMailSearch({ ...draft, date, scope: activeScope.mode }))
  }
  const applyCategoryFilter = (category: MailCategory) => {
    close()
    onApplySearch(normalizeMailSearch({ ...draft, category, scope: activeScope.mode }))
  }
  const applyTagFilter = (tagId: string) => {
    const nextTagIds = draftTagIds.includes(tagId) ? draftTagIds : [...draftTagIds, tagId]
    close()
    onApplySearch(normalizeMailSearch({ ...draft, tagIds: nextTagIds, scope: activeScope.mode }))
  }
  type DraftTokenPart =
    | 'text'
    | 'date'
    | 'category'
    | 'from'
    | 'to'
    | 'subject'
    | 'body'
    | 'attachment'
    | 'hasAttachment'
    | 'unread'
    | 'starred'
    | `tag:${string}`
  const removeToken = (part: DraftTokenPart) => {
    if (part === 'date') setDraft({ ...draft, date: null })
    else if (part === 'category') setDraft({ ...draft, category: null })
    else if (part.startsWith('tag:')) {
      const targetId = part.slice(4)
      const nextTagIds = draftTagIds.filter((id) => id !== targetId)
      setDraft({ ...draft, tagIds: nextTagIds.length > 0 ? nextTagIds : undefined })
    } else if (part === 'from') setDraft({ ...draft, from: undefined })
    else if (part === 'to') setDraft({ ...draft, to: undefined })
    else if (part === 'subject') setDraft({ ...draft, subject: undefined })
    else if (part === 'body') setDraft({ ...draft, body: undefined })
    else if (part === 'attachment') setDraft({ ...draft, attachment: undefined })
    else if (part === 'hasAttachment') setDraft({ ...draft, hasAttachment: undefined })
    else if (part === 'unread') setDraft({ ...draft, unread: undefined })
    else if (part === 'starred') setDraft({ ...draft, starred: undefined })
    else setDraft({ ...draft, text: '' })
    if (!trimmed) setActiveItem('search:draft')
    inputRef.current?.focus()
  }

  if (view === 'calendar') return (
    <DateSearchCalendar
      date={draft.date}
      weekStartsOn={weekStartsOn}
      onBack={() => setView(calendarReturnView)}
      onApply={applyDate}
    />
  )

  if (view === 'advanced') return (
    <AdvancedSearchPanel
      draft={draft}
      scope={scope}
      allScope={allScope}
      canSwitchScope={canSwitchScope}
      scopeMode={scopeMode}
      onScopeModeChange={selectScopeMode}
      categoriesById={categoriesById}
      tagsById={tagsById}
      contacts={contactDirectory.contacts}
      initialFocus={advancedFocus}
      closeOnEscape={initialView === 'advanced'}
      onBack={() => {
        setView('default')
        requestAnimationFrame(() => inputRef.current?.focus())
      }}
      onClose={close}
      onOpenCalendar={(currentForm) => {
        setDraft(currentForm)
        setCalendarReturnView('advanced')
        setView('calendar')
      }}
      onApply={(next) => {
        close()
        onApplySearch(next)
      }}
    />
  )

  const accountPosition = new Map(accounts.map((account, index) => [account.id, index]))
  const pinnedFolders = folders
    .filter((folder) => folder.selectable && folder.pinnedPosition != null && accountPosition.has(folder.accountId))
    .sort((left, right) => ((left.pinnedPosition ?? 0) - (right.pinnedPosition ?? 0)) || left.id.localeCompare(right.id))
  const orderedFolders = [...folders].sort((left, right) =>
    (accountPosition.get(left.accountId) ?? accounts.length) - (accountPosition.get(right.accountId) ?? accounts.length))
  const snoozedTotal = Math.max(totalSnoozedCount(folders), remindersTotal ?? 0)
  const setAsideTotal = totalSetAsideCount(folders)
  // The same views, in the same order, as the top of the sidebar (hidden views remain jumpable at the end).
  const resolvedSidebar = resolveSidebarLayout(settings.data?.settings.layout.sidebar)
  const viewById: Record<SidebarItemId, [string, string, Entry['icon'], Mailbox]> = {
    now: ['now', t('mail:nowView'), SunriseIcon, { kind: 'now' }],
    inbox: ['inbox', t('mail:allInboxes'), InboxIcon, { kind: 'unified', role: 'inbox' }],
    unread: ['unread', t('mail:allUnread'), Mail01Icon, { kind: 'unread' }],
    starred: ['starred', t('mail:starredView'), StarIcon, { kind: 'starred' }],
    drafts: ['drafts', t('mail:drafts'), File01Icon, { kind: 'drafts' }],
    sent: ['sent', t('mail:allSent'), SentIcon, { kind: 'unified', role: 'sent' }],
    contacts: ['contacts', t('mail:contactsView'), UserMultiple02Icon, { kind: 'contacts' }],
    archived: ['archived', t('mail:allArchived'), Archive03Icon, { kind: 'archived', accountId: null }],
    junk: ['junk', t('mail:allJunk'), SpamIcon, { kind: 'unified', role: 'junk' }],
    trash: ['trash', t('mail:allTrash'), Delete02Icon, { kind: 'unified', role: 'trash' }],
  }
  const snoozedAnchor: SidebarItemId | null = resolvedSidebar.main.includes('starred')
    ? 'starred'
    : resolvedSidebar.main.includes('inbox')
      ? 'inbox'
      : null
  const views: [string, string, Entry['icon'], Mailbox][] = [
    ...resolvedSidebar.header.map((id) => viewById[id]),
  ]
  if (snoozedTotal > 0 && snoozedAnchor === null) {
    views.push(['snoozed', t('mail:allSnoozed'), Clock01Icon, { kind: 'snoozed', accountId: null }])
  }
  if (setAsideTotal > 0 && snoozedAnchor === null) {
    views.push(['setAside', t('mail:allSetAside'), Bookmark02Icon, { kind: 'setAside', accountId: null }])
  }
  for (const id of resolvedSidebar.main) {
    views.push(viewById[id])
    if (snoozedTotal > 0 && id === snoozedAnchor) {
      views.push(['snoozed', t('mail:allSnoozed'), Clock01Icon, { kind: 'snoozed', accountId: null }])
    }
    if (setAsideTotal > 0 && id === snoozedAnchor) {
      views.push(['setAside', t('mail:allSetAside'), Bookmark02Icon, { kind: 'setAside', accountId: null }])
    }
  }
  for (const id of resolvedSidebar.more) {
    views.push(viewById[id])
  }
  if (showBlocked) {
    views.push(['blocked', t('mail:blockedView'), UnavailableIcon, { kind: 'blocked' }])
  }
  for (const id of resolvedSidebar.hidden) {
    views.push(viewById[id])
  }
  const jumps: Entry[] = [
    ...views.map(([id, title, icon, mailbox]): Entry => ({
      id: `jump:view:${id}`,
      title,
      keywords: id === 'now'
        ? undefined
        : id === 'snoozed'
          ? 'reminder reminders follow up watch snooze 提醒 跟进 延后 已延后 关注回复'
          : id === 'setAside'
            ? 'set aside park reference later 暂放 搁置 备查 稍后看'
          : `全部${title} 所有${title} all${id === 'trash' ? ' deleted' : ''}`,
      icon,
      run: () => onSelectMailbox(mailbox),
    })),
    ...pinnedFolders.map((folder): Entry => {
      const account = accounts.find((item) => item.id === folder.accountId)
      const prefix = account && account.authentication.kind !== 'local' ? `${account.displayName} · ` : ''
      return {
        id: `jump:pinned:${folder.id}`,
        title: `${t('mail:pinnedFoldersGroup')} · ${prefix}${pinnedFolderLabel(folder)}`,
        keywords: `pinned favorite 置顶 收藏 ${folder.pinnedAlias ?? ''} ${folder.name} ${account?.displayName ?? ''} ${account?.emailAddress ?? ''}`,
        color: account?.color ?? null,
        icon: PinIcon,
        run: () => onSelectMailbox({ kind: 'folder', folder }),
      }
    }),
    ...tags.map((tag): Entry => ({
      id: `jump:tag:${tag.id}`,
      title: `${t('mail:tagsGroup')} · ${tag.name}`,
      keywords: tag.name,
      color: tag.color,
      icon: Tag01Icon,
      run: () => onSelectMailbox({ kind: 'tag', tagId: tag.id }),
    })),
    ...orderedFolders.filter((folder) => folder.selectable).map((folder): Entry => {
      const account = accounts.find((item) => item.id === folder.accountId)
      return {
        id: `jump:${folder.id}`,
        title: `${account?.displayName ?? ''} · ${folderLabel(folder)}`,
        keywords: `${folder.name} ${account?.emailAddress ?? ''}`,
        color: account?.color ?? null,
        icon: folder.role === 'inbox' ? InboxIcon : Folder01Icon,
        run: () => onSelectMailbox({ kind: 'folder', folder }),
      }
    }),
    ...(onOpenSubscriptions ? [{
      id: 'jump:subscriptions',
      title: t('mail:manageSubscriptionsCommand'),
      keywords: 'subscriptions newsletters unsubscribe one click batch 订阅 订阅管理 退订 一键退订 批量退订',
      icon: News01Icon,
      run: onOpenSubscriptions,
    }] : []),
    ...(onOpenCategory ? enabledCategories.filter((cat) => cat.id !== 'personal').map((cat): Entry => ({
      id: `jump:category:${cat.id}`,
      title: cat.id === 'notifications'
        ? t('mail:jumpCategoryNotifications')
        : cat.id === 'newsletters'
          ? t('mail:jumpCategoryNewsletters')
          : t('mail:jumpCategoryCustom', { name: categoryDisplayName(cat) }),
      keywords: `inbox category 分类 收件箱 ${cat.id} ${categoryDisplayName(cat)} ${cat.id === 'notifications' ? 'notifications 通知' : cat.id === 'newsletters' ? 'newsletters subscriptions 订阅 周刊' : ''}`,
      color: cat.color,
      icon: cat.id === 'notifications'
        ? Notification03Icon
        : cat.id === 'newsletters'
          ? News01Icon
          : categoryIconElement(cat.icon),
      run: () => onOpenCategory(cat.id),
    })) : []),
  ]

  const translationCommand: Entry[] = !translation ? [] : [translation.translationVisible
    ? { id: 'cmd:translation', title: t('mail:translationShowOriginal'), keywords: 'translate translation original 翻译 原文', icon: LanguagesIcon, run: translation.showOriginal }
    : translation.status?.translation
      ? { id: 'cmd:translation', title: t('mail:translationShowTranslation'), keywords: 'translate translation 翻译 译文', icon: LanguagesIcon, run: translation.showTranslation }
      : {
        id: 'cmd:translation', title: t('mail:translationCommand'), keywords: 'translate translation 翻译', icon: LanguagesIcon,
        // Without a service there is nothing to run: go to where it is set up.
        run: () => translation.configured ? translation.translate() : onOpenSettings({ section: 'translation' }),
      }]
  const updateCommand: Entry[] = (() => {
    if (!updater?.checksEnabled || updater.snapshot.phase === 'checking') return []
    const version = updateVersion(updater.snapshot)
    const keywords = 'update upgrade check version release changelog 更新 检查更新 升级 版本 更新日志'
    if (updater.snapshot.phase === 'ready' && updater.snapshot.canInstall) {
      return [{
        id: 'cmd:update',
        title: t('updater:indicatorReady', { version: updater.snapshot.version }),
        keywords: `${keywords} restart 重启`,
        icon: CircleArrowUp01Icon,
        run: updater.openDialog,
      }]
    }
    if (version) {
      return [{
        id: 'cmd:update',
        title: t('mail:viewUpdateCommand', { version }),
        keywords,
        icon: CircleArrowUp01Icon,
        run: updater.openDialog,
      }]
    }
    return [{
      id: 'cmd:update',
      title: t('updater:checkNow'),
      keywords,
      icon: CircleArrowUp01Icon,
      run: () => { void updater.check() },
    }]
  })()
  const commands: Entry[] = [
    ...(accounts.length > 0 ? [{
      id: 'cmd:advanced-search', title: t('mail:advancedSearchCommand'), keywords: 'advanced search filter from to subject body attachment 高级 搜索 筛选 发件人 收件人 主题 正文 附件',
      icon: SlidersHorizontalIcon, keepOpen: true, run: () => openAdvancedView('from'),
    }] : []),
    ...(accounts.length > 0 && trimmed ? [{
      id: 'cmd:choose-date', title: t('mail:chooseSearchDate'), keywords: 'date calendar time 日期 日历 时间 筛选',
      icon: Calendar03Icon, keepOpen: true, run: () => {
        setCalendarReturnView('default')
        setView('calendar')
      },
    }] : []),
    ...(assistant.usable && onAskAi ? [{ id: 'cmd:ask-ai', title: t('mail:askAi'), keywords: 'ai ask assistant chat 助手 问', icon: SparklesIcon, run: onAskAi }] : []),
    ...(!assistant.usable && (settings.data?.settings.assistant.enabled ?? true) && onConnectAi ? [{ id: 'cmd:connect-ai', title: t('mail:connectAi'), keywords: 'ai ask assistant chat connect setup 助手 连接 配置', icon: SparklesIcon, run: onConnectAi }] : []),
    ...(onSnoozeCurrent ? [{ id: 'cmd:snooze', title: t('mail:snoozeCommand'), keywords: 'snooze remind later 延后 稍后提醒', icon: Clock01Icon, run: onSnoozeCurrent }] : []),
    ...(onUnsnoozeCurrent ? [{ id: 'cmd:unsnooze', title: t('mail:unsnooze'), keywords: 'unsnooze cancel snooze 取消延后 移回收件箱', icon: Cancel01Icon, run: onUnsnoozeCurrent }] : []),
    ...(onSetAsideCurrent ? [{ id: 'cmd:set-aside', title: t('mail:setAsideCommand'), keywords: 'set aside park reference later 暂放 搁置 备查', icon: Bookmark02Icon, run: onSetAsideCurrent }] : []),
    ...(onUnsetAsideCurrent ? [{ id: 'cmd:unset-aside', title: t('mail:unsetAside'), keywords: 'unset aside return inbox 取消暂放 移回收件箱', icon: InboxIcon, run: onUnsetAsideCurrent }] : []),
    ...(onWatchReplyCurrent ? [{ id: 'cmd:watch-reply', title: t('mail:watchReplyCommand'), keywords: 'watch reply follow up remind 关注回复 跟进 提醒', icon: MailReply01Icon, run: onWatchReplyCurrent }] : []),
    ...(onUnwatchReplyCurrent ? [{ id: 'cmd:unwatch-reply', title: t('mail:watchReplyClear'), keywords: 'unwatch cancel watch reply 取消关注回复 结束关注', icon: Cancel01Icon, run: onUnwatchReplyCurrent }] : []),
    ...(onEditAsNewCurrent ? [{ id: 'cmd:edit-as-new', title: t('mail:editAsNew'), keywords: 'edit as new reuse resend copy 再次编辑 作为新邮件 复用 重新发送', icon: PencilEdit02Icon, run: onEditAsNewCurrent }] : []),
    ...(onPrintCurrent ? [{ id: 'cmd:print', title: onPrintCurrent.label, keywords: 'print pdf 打印 导出pdf', icon: PrinterIcon, run: onPrintCurrent.run }] : []),
    ...translationCommand,
    ...(accounts.length > 0 ? [{ id: 'cmd:compose', title: t('mail:compose'), keywords: 'compose new mail 新邮件 撰写 发信', icon: PencilEdit02Icon, run: onCompose }] : []),
    ...(syncAccounts.length > 0 && settings.data ? ([
      ['focused', t('mail:switchToFocusedInboxCommand'), 'focused inbox 聚焦 收件箱 列表 分类'],
      ['split', t('mail:switchToSplitInboxCommand'), 'split inbox tabs category 分栏 收件箱 标签 分类'],
      ['simple', t('mail:switchToClassicInboxCommand'), 'simple classic inbox 简洁 经典 收件箱 列表'],
    ] as const).filter(([mode]) => mode !== inboxView).map(([mode, title, keywords]): Entry => ({
      id: `cmd:inbox-view:${mode}`,
      title,
      keywords,
      icon: mode === 'split' ? Layers01Icon : InboxIcon,
      run: () => updateMailSettings.mutate({ inboxView: mode }),
    })) : []),
    { id: 'cmd:settings', title: t('mail:openSettings'), keywords: 'settings 偏好', icon: Settings01Icon, run: () => onOpenSettings() },
    ...updateCommand,
    { id: 'cmd:accounts', title: t('mail:manageAccounts'), keywords: 'account 账号 邮箱', icon: AtSignIcon, run: onOpenAccounts },
    { id: 'cmd:add-account', title: t('mail:addAccount'), keywords: 'account 新增', icon: UserAdd01Icon, run: onAddAccount },
    ...(onNewAccountGroup ? [{
      id: 'cmd:new-account-group',
      title: t('mail:paletteNewAccountGroup'),
      keywords: 'account group folder 账号分组 新建分组',
      icon: Add01Icon,
      run: onNewAccountGroup,
    }] : []),
    ...(onGroupAccountsByProvider && canAutoGroupAccounts ? [{
      id: 'cmd:group-accounts-by-provider',
      title: t('mail:paletteGroupAccountsByProvider'),
      keywords: 'account group provider auto 自动分组 服务商 账号分组',
      icon: Layers01Icon,
      run: onGroupAccountsByProvider,
    }] : []),
    ...(['light', 'dark', 'system'] as const).filter((mode) => mode !== theme).map((mode): Entry => ({
      id: `cmd:theme:${mode}`,
      title: t('mail:appearanceCommand', { theme: THEME_LABELS[mode] }),
      keywords: 'theme 主题 明暗 暗色 深色 浅色 dark light',
      icon: PaintBoardIcon,
      run: () => appearance && updateAppearance.mutate({ theme: mode }),
    })),
    ...(syncAccounts.length > 0 ? [{
      id: 'cmd:sync',
      title: t('mail:syncAllAccounts'),
      keywords: 'sync refresh 刷新',
      icon: RefreshIcon,
      run: () => syncAccounts.forEach((account) => void client.refreshSync(account.id).catch(() => undefined)),
    }] : []),
    ...(shell ? [{
      id: 'cmd:nav',
      title: shell.navOpen ? t('mail:collapseSidebar') : t('mail:expandSidebar'),
      keywords: 'sidebar',
      icon: SidebarLeftIcon,
      run: shell.toggleNav,
    }] : []),
    ...(hasActiveMailSearch(search) ? [{ id: 'cmd:clear-search', title: t('mail:clearSearchTerm', { search: label(search) }), keywords: 'clear', icon: Cancel01Icon, run: () => onApplySearch({ text: '', date: null, category: null }) }] : []),
  ]

  const shownJumps = jumps.filter((entry) => matches(trimmed, entry))
  const profileEntries = profileCommands.map((profile) => ({ ...profile, icon: Layers01Icon, keywords: 'profile 邮箱分组 分组 账号组' }))
  const exactSwitch = profileEntries.find((entry) => entry.preferExactMatch && entry.title.toLowerCase() === trimmed.toLowerCase())
  const shownCommands = [...commands, ...profileEntries].filter((entry) => entry !== exactSwitch && matches(trimmed, entry))
  const contactEntries: { id: string; title: string; subtitle?: string; icon: Entry['icon']; run: () => void }[] = []
  if (trimmed) {
    const q = trimmed.toLowerCase()
    for (const contact of contactDirectory.contacts) {
      const primary = contact.emails.find((e) => e.isPrimary) ?? contact.emails[0]
      if (!primary) continue
      const hit = matchesTextOrPinyinInitials(contact.displayName, q)
        || matchesTextOrPinyinInitials(contact.company, q)
        || contact.emails.some((e) => e.address.toLowerCase().includes(q))
      if (!hit) continue
      if (onOpenContact) {
        contactEntries.push({
          id: `contact:open:${contact.id}`,
          title: contact.displayName,
          subtitle: contact.company.trim() || primary.address,
          icon: UserMultiple02Icon,
          run: () => onOpenContact(contact.id),
        })
      }
      if (onComposeTo) {
        contactEntries.push({
          id: `contact:compose:${contact.id}`,
          title: t('mail:paletteContactCompose', { name: contact.displayName }),
          subtitle: primary.address,
          icon: PencilEdit02Icon,
          run: () => onComposeTo({ name: contact.displayName, address: primary.address }),
        })
      }
      if (contactEntries.length >= 6) break
    }
    if (onComposeToGroup && contactEntries.length < 8) {
      const byId = new Map(contactDirectory.contacts.map((c) => [c.id, c]))
      for (const group of contactGroupsQuery.data ?? []) {
        if (!matchesTextOrPinyinInitials(group.name, q) || group.memberContactIds.length === 0) continue
        const recipients: MailAddress[] = []
        for (const cid of group.memberContactIds) {
          const c = byId.get(cid)
          const p = c?.emails.find((e) => e.isPrimary) ?? c?.emails[0]
          if (c && p) recipients.push({ name: c.displayName, address: p.address })
        }
        if (recipients.length > 0) {
          contactEntries.push({
            id: `contact-group:compose:${group.id}`,
            title: t('mail:paletteGroupCompose', { name: group.name, count: recipients.length }),
            icon: Mail01Icon,
            run: () => onComposeToGroup(recipients),
          })
        }
        if (contactEntries.length >= 8) break
      }
    }
  }
  const mails = previewEnabled ? results.data?.items ?? [] : []
  // The search item is always offered, so this only reports that nothing else matched.
  const nothingElse = trimmed !== '' && debounced === trimmed && !results.isFetching &&
    !exactSwitch && mails.length === 0 && contactEntries.length === 0 && trailingContactSuggestions.length === 0 && shownJumps.length === 0 && shownCommands.length === 0

  type TokenDescriptor = {
    key: string
    part: DraftTokenPart
    text: string
    leading?: React.ReactNode
    onEdit?: () => void
    editLabel?: string
  }
  const draftTokens: TokenDescriptor[] = [
    ...(draft.from ? [{ key: 'from', part: 'from' as const, text: t('mail:searchTokenFrom', { value: draft.from }), onEdit: () => openAdvancedView('from') }] : []),
    ...(draft.to ? [{ key: 'to', part: 'to' as const, text: t('mail:searchTokenTo', { value: draft.to }), onEdit: () => openAdvancedView('to') }] : []),
    ...(draft.subject ? [{ key: 'subject', part: 'subject' as const, text: t('mail:searchTokenSubject', { value: draft.subject }), onEdit: () => openAdvancedView('subject') }] : []),
    ...(draft.body ? [{ key: 'body', part: 'body' as const, text: t('mail:searchTokenBody', { value: draft.body }), onEdit: () => openAdvancedView('body') }] : []),
    ...(draft.attachment ? [{ key: 'attachment', part: 'attachment' as const, text: t('mail:searchTokenAttachment', { value: draft.attachment }), onEdit: () => openAdvancedView('attachment') }] : []),
    ...(draft.hasAttachment ? [{ key: 'hasAttachment', part: 'hasAttachment' as const, text: t('mail:searchTokenHasAttachment'), onEdit: () => openAdvancedView('attachment') }] : []),
    ...(draft.unread ? [{ key: 'unread', part: 'unread' as const, text: t('mail:searchTokenUnread'), onEdit: () => openAdvancedView(null) }] : []),
    ...(draft.starred ? [{ key: 'starred', part: 'starred' as const, text: t('mail:searchTokenStarred'), onEdit: () => openAdvancedView(null) }] : []),
    ...(draft.category ? [{ key: 'category', part: 'category' as const, text: categoryDisplayName(draft.category, categoriesById) }] : []),
    ...draftTagIds.flatMap((tagId) => {
      const tag = tagsById.get(tagId)
      return tag ? [{ key: `tag:${tag.id}`, part: `tag:${tag.id}` as const, text: tag.name, leading: <TagDot color={tag.color} className="size-1.5" /> }] : []
    }),
    ...(draft.date ? [{
      key: 'date',
      part: 'date' as const,
      text: dateSearchLabel(draft.date, i18n.language),
      editLabel: t('mail:editSearchDate', { date: dateSearchLabel(draft.date, i18n.language) }),
      onEdit: () => {
        setCalendarReturnView('default')
        setView('calendar')
      },
    }] : []),
    ...(draft.text ? [{ key: 'text', part: 'text' as const, text: draft.text, onEdit: () => openAdvancedView('text') }] : []),
  ]
  const visibleDraftTokens = draftTokens.length > 3 ? draftTokens.slice(0, 2) : draftTokens
  const hiddenDraftTokenCount = draftTokens.length - visibleDraftTokens.length

  const entryItem = (entry: Entry) => (
    <CommandItem key={entry.id} value={entry.id} onSelect={entry.keepOpen ? entry.run : act(entry.run)}>
      {entry.color && <AccountBar color={entry.color} className="h-3.5 w-[2px]" />}
      <HugeiconsIcon icon={entry.icon} strokeWidth={2} />
      <span className="truncate">{entry.title}</span>
    </CommandItem>
  )

  const jumpGroup = shownJumps.length > 0 && <CommandGroup heading={t('mail:jumpTo')}>{shownJumps.map(entryItem)}</CommandGroup>
  const commandGroup = shownCommands.length > 0 && <CommandGroup heading={t('mail:commands')}>{shownCommands.map(entryItem)}</CommandGroup>

  return (
    <Command
      shouldFilter={false}
      loop
      label={t('mail:commandPalette')}
      value={activeItem}
      onValueChange={handleActiveItemChange}
      onPointerMoveCapture={() => { navSourceRef.current = 'pointer' }}
      onKeyDownCapture={(event) => {
        if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return
        if (
          event.key === 'ArrowDown'
          || event.key === 'ArrowUp'
          || event.key === 'Home'
          || event.key === 'End'
          || (event.ctrlKey && ['n', 'p', 'j', 'k'].includes(event.key.toLowerCase()))
        ) {
          navSourceRef.current = 'keyboard'
        }
      }}
    >
      <CommandInput
        autoFocus ref={inputRef} maxLength={SEARCH_MAX_CHARS} value={text}
        onValueChange={(value) => {
          navSourceRef.current = 'keyboard'
          setText(value)
          setPreviewOverride(null)
        }}
        placeholder={t('mail:searchOrCommand', { scope: activeScope.label })}
        onKeyDown={(event) => {
          if (event.key !== 'Backspace' || text || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return
          const lastToken = draftTokens.at(-1)
          if (lastToken) {
            event.preventDefault()
            removeToken(lastToken.part)
          }
        }}
        tokens={draftTokens.length > 0 ? <>
          {visibleDraftTokens.map((token) => (
            <SearchToken
              key={token.key}
              text={token.text}
              leading={token.leading}
              onEdit={token.onEdit}
              editLabel={token.editLabel}
              onRemove={() => removeToken(token.part)}
            />
          ))}
          {hiddenDraftTokenCount > 0 && (
            <button
              type="button"
              onClick={() => openAdvancedView('from')}
              className="shrink-0 rounded-full bg-muted px-2 py-1 text-xs text-muted-foreground hover:text-foreground"
            >
              {t('mail:moreSearchFilters', { count: hiddenDraftTokenCount })}
            </button>
          )}
        </> : undefined}
        trailing={(accounts.length > 0 || canSwitchScope) ? (
          <div
            className="inline-flex shrink-0 items-center gap-1"
            onKeyDown={(event) => { if (event.key === 'Enter' || event.key === ' ') event.stopPropagation() }}
          >
            {accounts.length > 0 && (
              <button
                type="button"
                aria-label={t('mail:openAdvancedSearch')}
                title={t('mail:openAdvancedSearch')}
                onClick={() => openAdvancedView('from')}
                className="inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
              >
                <HugeiconsIcon icon={SlidersHorizontalIcon} strokeWidth={2} className="size-3.5" />
              </button>
            )}
            {canSwitchScope && (
              <div
                role="group"
                aria-label={t('mail:searchScopeLabel')}
                className="inline-flex shrink-0 items-center rounded-md bg-muted/70 p-0.5 text-xs"
              >
                <button
                  type="button"
                  aria-pressed={scopeMode === 'current'}
                  title={scope}
                  onClick={() => selectScopeMode('current')}
                  className={cn(
                    'max-w-28 truncate rounded-[5px] px-2 py-0.5 transition-colors',
                    scopeMode === 'current'
                      ? 'bg-background font-medium text-foreground shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {scope}
                </button>
                <button
                  type="button"
                  aria-pressed={scopeMode === 'all'}
                  title={allScope}
                  onClick={() => selectScopeMode('all')}
                  className={cn(
                    'shrink-0 rounded-[5px] px-2 py-0.5 transition-colors',
                    scopeMode === 'all'
                      ? 'bg-background font-medium text-foreground shadow-2xs'
                      : 'text-muted-foreground hover:text-foreground',
                  )}
                >
                  {t('mail:allMail')}
                </button>
              </div>
            )}
          </div>
        ) : undefined}
      />
      <CommandList>
        {exactSwitch && <CommandGroup>{entryItem(exactSwitch)}</CommandGroup>}
        {trailingPeople && trailingContactSuggestions.length > 0 && (
          <CommandGroup heading={t('mail:searchContactSuggestionsGroup')}>
            {trailingContactSuggestions.map((contact) => (
              <CommandItem
                key={`people:${trailingPeople.field}:${contact.id}`}
                value={`people:${trailingPeople.field}:${contact.id}`}
                onSelect={() => {
                  setDraft((current) => mergeMailSearchFields(current, { [trailingPeople.field]: contact.address }))
                  setText(trailingPeople.prefixText ? `${trailingPeople.prefixText} ` : '')
                  inputRef.current?.focus()
                }}
              >
                <HugeiconsIcon icon={UserMultiple02Icon} strokeWidth={2} />
                <span className="truncate">
                  {t(trailingPeople.field === 'from' ? 'mail:searchContactSuggestionFrom' : 'mail:searchContactSuggestionTo', { name: contact.displayName })}
                </span>
                <span className="ml-auto max-w-44 truncate text-xs text-muted-foreground">{contact.address}</span>
              </CommandItem>
            ))}
          </CommandGroup>
        )}
        {!trimmed && draftChanged && <CommandGroup heading={t('mail:search')}>
          <CommandItem value="search:draft" onSelect={act(() => onApplySearch(draftHasFilter ? normalizeMailSearch({ ...draft, scope: activeScope.mode }) : { text: '', date: null, category: null }))}>
            <HugeiconsIcon icon={Search01Icon} strokeWidth={2} />
            {draftHasFilter ? t('mail:updateSearch') : t('mail:clearSearch')}
          </CommandItem>
        </CommandGroup>}
        {trimmed && (
          <CommandGroup heading={t('mail:search')}>
            <CommandItem value="search:apply" disabled={primaryExceedsMax} onSelect={act(() => onApplySearch(normalizeMailSearch({ ...primary, scope: activeScope.mode })))}>
              <HugeiconsIcon icon={primary.date ? Calendar03Icon : Search01Icon} strokeWidth={2} />
              <span className="truncate">{searchOptionLabel(activeScope.label, primary)}</span>
            </CommandItem>
            {(parsed || parsedCategory || parsedTag || parsedOperators.matched) && <CommandItem value="search:literal" disabled={literal.text.length > SEARCH_MAX_CHARS} onSelect={act(() => onApplySearch(normalizeMailSearch({ ...literal, scope: activeScope.mode })))}>
              <HugeiconsIcon icon={Search01Icon} strokeWidth={2} />
              <span className="truncate">{t('mail:searchTermInScope', { scope: activeScope.label, query: label(literal) })}</span>
            </CommandItem>}
            {alternateScope && <CommandItem value="search:other-scope" disabled={primaryExceedsMax} onSelect={act(() => onApplySearch(normalizeMailSearch({ ...primary, scope: alternateScope.mode })))}>
              <HugeiconsIcon icon={primary.date ? Calendar03Icon : Search01Icon} strokeWidth={2} />
              <span className="truncate">{searchOptionLabel(alternateScope.label, primary)}</span>
            </CommandItem>}
          </CommandGroup>
        )}
        {mails.length > 0 && (
          <CommandGroup heading={t('mail:messagesInScope', { scope: previewScope.label })}>
            {mails.map((email) => {
              const emailAccount = accounts.length > 1 ? accounts.find((item) => item.id === email.accountId) : undefined
              const emailFolder = previewScope.mode === 'all' ? folders.find((item) => item.id === email.folderId) : undefined
              const folderBadge = previewScope.mode === 'all'
                ? (email.archived ? t('mail:archivedFolder') : emailFolder ? folderLabel(emailFolder) : null)
                : null
              return (
                <CommandItem
                  key={email.id}
                  value={`mail:${email.id}`}
                  className={cn(results.isPlaceholderData && 'opacity-60')}
                  onSelect={act(() => onOpenEmail(email, normalizeMailSearch({ ...primary, scope: previewScope.mode })))}
                >
                  {emailAccount?.color && <AccountBar color={emailAccount.color} title={emailAccount.displayName} className="h-3.5 w-[2px]" />}
                  <HugeiconsIcon icon={Mail01Icon} strokeWidth={2} />
                  <span className="w-24 shrink-0 truncate font-medium">
                    <HighlightText text={displayName(withContactName(contactDirectory, email.from))} terms={mailHighlights.sender} />
                  </span>
                  <span className="min-w-0 flex-1 truncate text-muted-foreground">
                    {email.subject ? <HighlightText text={email.subject} terms={mailHighlights.subject} /> : t('mail:noSubject')}
                  </span>
                  {folderBadge && (
                    <span className="max-w-24 shrink-0 truncate rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                      {folderBadge}
                    </span>
                  )}
                  <span className="shrink-0 text-muted-foreground">{formatListTime(email.receivedAt)}</span>
                </CommandItem>
              )
            })}
          </CommandGroup>
        )}
        {contactEntries.length > 0 && (
          <CommandGroup heading={t('mail:paletteContactsGroup')}>
            {contactEntries.map((entry) => (
              <CommandItem key={entry.id} value={entry.id} onSelect={act(entry.run)}>
                <HugeiconsIcon icon={entry.icon} strokeWidth={2} />
                <span className="truncate">{entry.title}</span>
                {entry.subtitle && (
                  <span className="ml-auto max-w-44 truncate text-xs text-muted-foreground">{entry.subtitle}</span>
                )}
              </CommandItem>
            ))}
          </CommandGroup>
        )}
        {/* With nothing typed the short command list comes first; the folder list can be long. */}
        {trimmed
          ? <>{jumpGroup}{commandGroup}</>
          : <>{commandGroup}{accounts.length > 0 && <CommandGroup heading={t('mail:timeSuggestions')}>
            {PRESETS.map((date) => <CommandItem key={date.kind} value={`time:${date.kind}`} onSelect={() => applyDate(date)}>
              <HugeiconsIcon icon={Calendar03Icon} strokeWidth={2} />
              {dateSearchLabel(date, i18n.language)}
            </CommandItem>)}
            <CommandItem value="time:choose" onSelect={() => {
              setCalendarReturnView('default')
              setView('calendar')
            }}>
              <HugeiconsIcon icon={Calendar03Icon} strokeWidth={2} />
              {t('mail:chooseSearchDate')}
            </CommandItem>
          </CommandGroup>}{accounts.length > 0 && enabledCategories.length > 0 && <CommandGroup heading={t('mail:categoryFilterSuggestions')}>
            {enabledCategories.map((cat) => (
              <CommandItem key={cat.id} value={`filter:category:${cat.id}`} onSelect={() => applyCategoryFilter(cat.id)}>
                <HugeiconsIcon icon={categoryIconElement(cat.icon)} strokeWidth={2} style={{ color: cat.color }} />
                <span>{t('mail:filterByCategoryItem', { name: categoryDisplayName(cat) })}</span>
              </CommandItem>
            ))}
          </CommandGroup>}{accounts.length > 0 && tags.some((tag) => !draftTagIds.includes(tag.id)) && <CommandGroup heading={t('mail:tagFilterSuggestions')}>
            {tags.filter((tag) => !draftTagIds.includes(tag.id)).map((tag) => (
              <CommandItem key={tag.id} value={`filter:tag:${tag.id}`} onSelect={() => applyTagFilter(tag.id)}>
                <TagDot color={tag.color} />
                <span>{t('mail:filterByTagItem', { name: tag.name })}</span>
              </CommandItem>
            ))}
          </CommandGroup>}{jumpGroup}</>}
        {nothingElse && <p role="status" className="px-3 pb-3 text-center text-xs text-muted-foreground">{t('mail:noMatches')}</p>}
      </CommandList>
    </Command>
  )
}

function SearchToken({ text, leading, onRemove, onEdit, editLabel }: { text: string; leading?: React.ReactNode; onRemove: () => void; onEdit?: () => void; editLabel?: string }) {
  return (
    <span
      className="inline-flex min-w-0 max-w-[28%] items-center gap-1 rounded-full bg-muted px-2 py-1 text-xs"
      onKeyDown={(event) => { if (event.key === 'Enter' || event.key === ' ') event.stopPropagation() }}
    >
      {leading}
      {onEdit
        ? <button type="button" className="truncate hover:underline" aria-label={editLabel ?? t('mail:editAdvancedSearchField', { token: text })} onClick={onEdit}>{text}</button>
        : <span className="truncate">{text}</span>}
      <button type="button" className="shrink-0 text-muted-foreground hover:text-foreground" aria-label={t('mail:removeSearchToken', { token: text })} onClick={onRemove}>
        <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
      </button>
    </span>
  )
}
