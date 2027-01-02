import { AUTO_MARK_AS_READ_DELAY_SECONDS, DEFAULT_MAIL_SETTINGS, normalizeAutoMarkAsReadDelay } from '@/features/mail/mail-defaults'
import { normalizeSidebarSettings } from '@/features/mail/sidebar-layout'
import { resolveEffectiveSignatureId } from '@/features/settings/signature-defaults'
import { createMockOpenPgp } from './mock-openpgp'
import { matchNameRange } from './pinyin-match'
import { writeClipboardText } from './clipboard'
import { randomUuid } from './uuid'
import type {
  AiCatalogProvider,
  AiConnectionState,
  AiContactSignatureResult,
  AiMailRuleDraftRequest,
  AiMailRuleDraftResult,
  AiModel,
  AiState,
  EmailListQuery,
  Account,
  AccountBackfillTask,
  AccountCustomIconData,
  AccountFolderRoles,
  AccountGroup,
  AccountIcon,
  AccountRemoval,
  AccountConfigInput,
  OAuthSessionHandle,
  OAuthSignInResult,
  RouteInput,
  Draft,
  InlineImage,
  DraftChanged,
  DraftSummary,
  AccountReplySignatureMode,
  AccountSignatureMode,
  DraftSignatureSelection,
  GlobalReplySignatureMode,
  IdentityReplySignature,
  IdentitySignature,
  IdentitySuggestion,
  IdentitySmtpTarget,
  ProtocolVerification,
  SenderIdentity,
  Signature,
  SignaturesState,
  StagedSignatureImage,
  OutboxChanged,
  OutboxItem,
  OutboxState,
  ConversationPage,
  CollectedContact,
  Contact,
  ContactAggregation,
  ContactGroup,
  ContactInteractionStats,
  ContactSenderPreview,
  ContactSuggestion,
  CorrespondentAttachment,
  CorrespondentAttachmentsPage,
  CsvExportResult,
  CsvImportResult,
  EmailContextSnapshot,
  ExtractedContactProfile,
  MergeContactsInput,
  OrganizationPeer,
  SavedContactAggregation,
  UpsertContactGroupInput,
  UpsertContactInput,
  VcardExportResult,
  VcardImportResult,
  EmailDetail,
  EmailHeaderInsights,
  EmailPreviews,
  EmailSummary,
  EmailUnsubscribe,
  Folder,
  FolderBackupOutcome,
  FolderExportOutcome,
  FolderOfflineEstimate,
  FolderOfflineStatus,
  FolderRole,
  ArchiveInboxCategoryRequest,
  CategoryAutoRule,
  CategoryGroup,
  CategoryUnreadItem,
  CreateMailCategoryRequest,
  ListMailCategoriesRequest,
  MailAddress,
  MailCategory,
  MailCategoryDef,
  MailStateChanged,
  MailTag,
  MailRule,
  MailRulePreview,
  MailRuleRunOutcome,
  PreviousEmailCategoryOverride,
  RestoreEmailsCategoryRequest,
  SetEmailsCategoryOutcome,
  SetEmailsCategoryRequest,
  UpdateMailCategoryRequest,
  UpsertMailRuleRequest,
  OfflineDownload,
  CreateMailTagRequest,
  UpdateMailTagRequest,
  SetEmailTagsRequest,
  SetEmailTagsOutcome,
  SenderRule,
  SenderRuleState,
  SenderRulesSnapshot,
  SetAsideOutcome,
  CleanupSubscriptionsRequest,
  ListSubscriptionsRequest,
  OneClickUnsubscribeOutcome,
  OneClickUnsubscribeRequest,
  SetSubscriptionStateRequest,
  SubscriptionCleanupOutcome,
  SubscriptionState,
  SubscriptionSummary,
  UnsubscribeMethod,
  SnoozeDue,
  SnoozeOutcome,
  RemindersDue,
  ReminderItem,
  RemindersSnapshot,
  OverviewActivity,
  OverviewSender,
  RouteConfig,
  TranslationProviderId,
  TranslationStatus,
  Template,
  TemplatesState,
  AccountTemplateMode,
  DraftKind,
  E2eeBackendSummary,
  E2eeSyncChanged,
  E2eeSyncStatus,
} from '@/generated/accounts'
import {
  DEFAULT_APPEARANCE,
  INTERFACE_FONT_SIZE_MAX,
  INTERFACE_FONT_SIZE_MIN,
  MAIL_FONT_SIZE_MAX,
  MAIL_FONT_SIZE_MIN,
  cachedAppearance,
  clampInterfaceFontSize,
  clampMailFontSize,
  parseFontFamilies,
} from '@/lib/appearance'
import { MailxClientError, type MailxClient } from '@/lib/mailx-client'
import { mergeMockProfiles } from '@/lib/mock-profiles'
import { createMockAssistant } from '@/lib/mock-assistant'
import { createMockConversations } from '@/lib/mock-conversations'
import { matchEmailStructured, parseSearchTerms } from '@/lib/mock-search'
import { isValidAddress } from '@/features/composer/address-parse'
import { aliasCredentialIssue, isValidIdentityAddress, pickRecipientIdentity, resolveSenderIdentity, withoutSenderTag } from '@/lib/sender-identities'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { DEFAULT_LAYOUT } from '@/features/shell/layout-defaults'
import { MAX_ACCOUNT_GROUP_NAME_CHARS, MAX_ACCOUNT_GROUPS, MAX_ACCOUNT_TREE_ORDER } from '@/features/mail/account-groups'
import { SHOWCASE_DATASET } from '@/lib/mock-showcase'
import type { McpClientConfig, McpStatus } from '@/features/mcp/types'
import { mockMcpAgents } from '@/features/mcp/mock-agents'
import { mockDraftBody, mockPlainToHtml } from './mock-draft-body'
import { mockFillSubject, mockFillVariables, mockReplaceUserRegion, mockTemplateVariables, mockToTemplate, mockUserRegion, type MockVariableValues } from './mock-templates'
import { draftIsUntouched, untouchedFingerprint } from '@/features/composer/draft-html'
import { effectiveTemplateId } from '@/features/settings/template-defaults'
import { cachedLanguage, systemLocale } from '@/i18n/locale'

// Browser preview mirrors the desktop command's closed list of help targets.
const IS_TEST_ENV = import.meta.env.MODE === 'test'
const NETEASE_HELP = 'https://help.mail.163.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2a5feb28b66796d3b'
const ALIYUN_HELP = 'https://help.aliyun.com/zh/document_detail/36576.html'
const MAIL_189_HELP = 'https://help.189.cn/client/client.html'
const PROVIDER_HELP_URLS = new Map<string, string>([
  ['qq', 'https://help.mail.qq.com/detail/0/1087'],
  ['linuxdo', 'https://webmail.linux.do/'],
  ['139', 'https://help.mail.10086.cn/statichtml/22/Content/1234606.html'],
  ['189', MAIL_189_HELP],
  ['icloud', 'https://support.apple.com/en-us/102654'],
  ['gmail', 'https://support.google.com/accounts/answer/185833'],
  ['netease163', NETEASE_HELP], ['netease126', NETEASE_HELP], ['neteaseYeah', NETEASE_HELP],
  ['sina', 'https://help.sina.com.cn/comquestiondetail/view/1566/'],
  ['feishu', 'https://www.feishu.cn/hc/zh-CN/articles/902478147400'],
  ['lark', 'https://www.larksuite.com/hc/en-US/articles/378111206512-log-in-to-lark-mail-through-a-third-party-email-client'],
  ['aliyun', ALIYUN_HELP], ['aliyun-qiye', ALIYUN_HELP],
  ['yahoo', 'https://help.yahoo.com/kb/generate-third-party-passwords-sln15241.html'],
  ['yandex', 'https://yandex.com/support/yandex-360/customers/mail/en/mail-clients/others'],
])

/** The core's rule for Now module ids: lowercase-initial ASCII letters, at most 32 characters, at most 32 distinct ids. */
function normalizedModuleIds(ids: string[]): string[] {
  return [...new Set(ids.filter((id) => /^[a-z][A-Za-z]{0,31}$/.test(id)))].slice(0, 32)
}

function canonicalUuid(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const id = value.trim().replace(/^urn:uuid:/, '').replace(/^\{(.*)\}$/, '$1')
  if (!/^(?:[\da-f]{32}|[\da-f]{8}-[\da-f]{4}-[\da-f]{4}-[\da-f]{4}-[\da-f]{12})$/i.test(id)) return null
  const hex = id.replaceAll('-', '').toLowerCase()
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

function normalizedAccountOrder(value: unknown): string[] | null {
  if (!Array.isArray(value) || value.length > 256) return null
  const order = new Set<string>()
  for (const entry of value) {
    const id = canonicalUuid(entry)
    if (!id) return null
    order.add(id)
  }
  return [...order]
}

const ACCOUNT_GROUP_ALLOWED_KEYS = new Set(['id', 'name', 'color', 'accountIds'])

function normalizedAccountGroups(value: unknown): AccountGroup[] | null {
  if (!Array.isArray(value) || value.length > MAX_ACCOUNT_GROUPS) return null
  const seenGroupIds = new Set<string>()
  const seenMemberIds = new Set<string>()
  let totalMembers = 0
  const out: AccountGroup[] = []
  for (const raw of value) {
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
    const entry = raw as Record<string, unknown>
    for (const key of Object.keys(entry)) {
      if (!ACCOUNT_GROUP_ALLOWED_KEYS.has(key)) return null
    }
    const id = canonicalUuid(entry.id)
    if (!id || seenGroupIds.has(id)) return null
    seenGroupIds.add(id)

    if (typeof entry.name !== 'string') return null
    const name = entry.name.trim()
    if (!name || [...name].length > MAX_ACCOUNT_GROUP_NAME_CHARS || /\p{Cc}/u.test(name)) return null

    let color: string | null = null
    if (entry.color !== undefined && entry.color !== null) {
      if (typeof entry.color !== 'string') return null
      const trimmedColor = entry.color.trim()
      if (trimmedColor.length > 0) {
        if (!/^#[\da-fA-F]{6}$/.test(trimmedColor)) return null
        color = trimmedColor.toLowerCase()
      }
    }

    const rawMembers = entry.accountIds === undefined ? [] : entry.accountIds
    if (!Array.isArray(rawMembers)) return null
    const accountIds: string[] = []
    const seenInGroup = new Set<string>()
    for (const rawMember of rawMembers) {
      const memberId = canonicalUuid(rawMember)
      if (!memberId) return null
      if (seenInGroup.has(memberId)) continue
      seenInGroup.add(memberId)
      if (seenMemberIds.has(memberId)) return null
      seenMemberIds.add(memberId)
      totalMembers += 1
      if (totalMembers > 256) return null
      accountIds.push(memberId)
    }

    out.push({ id, name, color, accountIds })
  }
  return out
}

function normalizedAccountTreeOrder(value: unknown, groups: readonly AccountGroup[]): string[] | null {
  if (!Array.isArray(value) || value.length > MAX_ACCOUNT_TREE_ORDER) return null
  const validGroupIds = new Set(groups.map((group) => group.id))
  const groupedAccountIds = new Set(groups.flatMap((group) => group.accountIds))
  const seen = new Set<string>()
  const out: string[] = []
  let accountCount = 0
  for (const raw of value) {
    if (typeof raw !== 'string') return null
    const trimmed = raw.trim()
    let kind: 'group' | 'account'
    let uuidText: string
    if (trimmed.startsWith('group:')) {
      kind = 'group'
      uuidText = trimmed.slice('group:'.length)
    } else if (trimmed.startsWith('account:')) {
      kind = 'account'
      uuidText = trimmed.slice('account:'.length)
    } else {
      return null
    }
    const parsed = canonicalUuid(uuidText)
    if (!parsed) return null
    const canonical = `${kind}:${parsed}`
    if (seen.has(canonical)) continue
    seen.add(canonical)
    if (kind === 'group') {
      if (!validGroupIds.has(parsed)) continue
    } else {
      if (groupedAccountIds.has(parsed)) continue
      accountCount += 1
      if (accountCount > 256) return null
    }
    out.push(canonical)
  }
  if (groups.length === 0) return []
  for (const group of groups) {
    const token = `group:${group.id}`
    if (!seen.has(token)) {
      seen.add(token)
      out.push(token)
    }
  }
  return out.length <= MAX_ACCOUNT_TREE_ORDER ? out : null
}

/**
 * In-memory client for designing the UI in a plain browser (`bun run dev`).
 * Data is synthetic and lost on reload; nothing touches the network or disk.
 * Settings start from the first-paint appearance cache so a reload keeps them.
 */
export type MockClientOptions = {
  /** Time from the end of the undo window to `sending`, and from `sending` to `accepted`. Default 600 ms each. */
  sendStepMs?: number
  /** Browser preview only: called when the main window "opens" a composer, e.g. to open a tab for it. */
  onOpenComposer?: (draft: Draft, fresh: boolean, scheduledAt?: string | null) => void
  /**
   * Browser preview only: a composer tab starts with an empty mock, so it asks here for the draft
   * its URL names. Return `null` and the mock makes a blank draft with that id.
   */
  resolveDraft?: (id: string) => Draft | null
  /** `showcase` loads the fictitious screenshot dataset. */
  seed?: string | null
  /** Delay between the assistant's streamed events. Default 40 ms. */
  assistantStepMs?: number
}

function receivedBoundary(value: string | null | undefined, field: 'receivedAfter' | 'receivedBefore') {
  if (value == null) return null
  const match = /^(\d{4}-\d{2}-\d{2})T(?:[01]\d|2[0-3]):[0-5]\d:[0-5]\d(?:\.\d+)?(?:Z|[+-](?:[01]\d|2[0-3]):[0-5]\d)$/i.exec(value)
  const time = Date.parse(value)
  // Date.parse also accepts dates such as February 30 and normalizes them.
  const day = match && new Date(`${match[1]}T00:00:00Z`)
  if (!day || !Number.isFinite(time) || !Number.isFinite(day.getTime()) ||
      day.toISOString().slice(0, 10) !== match[1] || new Date(time).toISOString().length !== 24) {
    throw new MailxClientError({ code: 'validation', message: '无效的收件时间。', field })
  }
  return time
}

export function createMockClient(options: MockClientOptions = {}): MailxClient {
  const emptySeed = options.seed === 'empty'
  const dataset = options.seed === 'showcase' ? showcaseDataset() : DEFAULT_DATASET
  const accounts = emptySeed ? [] : dataset.accounts.map((account) => structuredClone(account))
  const emails = emptySeed ? [] : buildEmails(dataset)
  // Explicit screenshot fixtures only: the production recognizer lives in Rust.
  const verificationCodes = emptySeed ? new Map<string, string>() : new Map(dataset.seeds.flatMap((seed, index) => seed.verificationCode
    ? [[emails[index].summary.id, seed.verificationCode] as const] : []))
  const sentCopiesListeners = new Set<(change: import('@/generated/accounts').SentCopiesChanged) => void>()
  const e2eeSyncListeners = new Set<(changed: E2eeSyncChanged) => void>()
  let e2eeSyncPassphrase: string | null = null
  let e2eeSyncStatusState: E2eeSyncStatus = {
    phase: 'unconfigured',
    autoSync: true,
    categories: {
      accounts: true,
      contacts: true,
      secrets: false,
      composeAssets: true,
      organize: true,
      preferences: true,
      openpgp: true,
      networkRoutes: false,
      offlineCache: false,
    },
    backend: null,
    route: { kind: 'inherit' },
    routePasswordConfigured: false,
    deviceId: 'dev_mocklocal',
    vaultId: null,
    remoteAppVersion: null,
    remoteUpdatedByDevice: null,
    remoteUpdatedAtMs: undefined,
    pendingChanges: 0,
    lastSyncAt: null,
    lastError: null,
    accountsNeedingOauth: [],
    accountsNeedingOauthIds: [],
    accountsNeedingSecurityConfirmation: [],
    skippedAttachmentsCount: 0,
  }
  const emitE2eeSync = (appliedRecords = 0) => {
    const payload: E2eeSyncChanged = {
      status: structuredClone(e2eeSyncStatusState),
      appliedRecords,
    }
    e2eeSyncListeners.forEach((listener) => listener(payload))
  }
  const accountCustomIcons = new Map<string, AccountCustomIconData>()
  const folders = accounts.flatMap((account) => buildFolders(account.id, emails, dataset.customFolders))
  /** The local container, created the first time a local folder needs it. */
  const localAccount = (): Account => {
    const existing = accounts.find((account) => account.authentication.kind === 'local')
    if (existing) return existing
    const timestamp = new Date().toISOString()
    const account: Account = {
      id: 'local', revision: 1, displayName: 'Local Folders', color: null, senderName: null, useProviderIcon: false,
      syncWindow: null, syncInterval: null, offlineWindow: null, emailAddress: '', providerId: null, mailboxSourceId: 'local',
      authentication: { kind: 'local' }, route: { kind: 'inherit' }, routeRevision: 1, defaultRouteRevision: null,
      connectionStatus: 'unverified', createdAt: timestamp, updatedAt: timestamp, backend: 'local',
    }
    accounts.push(account)
    folders.push({
      id: 'local-trash', accountId: account.id, parentId: null, name: 'Trash', role: 'trash', origin: 'local',
      selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
    })
    return account
  }
  const cleanLocalFolderName = (name: string) => {
    const clean = name.trim()
    if (!clean || [...clean].length > 255 || [...clean].some((character) => character.charCodeAt(0) < 32 || character.charCodeAt(0) === 127)) {
      throw new MailxClientError({ code: 'validation', message: '文件夹名称不能为空。', field: null })
    }
    return clean
  }
  const localFolderWithName = (accountId: string, parentId: string | null, name: string, except?: string) =>
    folders.find((folder) => folder.accountId === accountId && folder.origin === 'local'
      && (folder.parentId ?? null) === parentId && folder.name.toLowerCase() === name.toLowerCase() && folder.id !== except)
  let networkProxyPasswordValue: string | null = null
  let defaultRouteRevision = 1
  // A stored settings file that opens on the inbox (the app default is the Now page): the workbench tests start from the list.
  let settings: import('@/generated/accounts').SettingsSnapshot = { effectiveLocale: cachedLanguage().effectiveLocale, revision: 1, settings: { profiles: mergeMockProfiles(undefined), general: { language: cachedLanguage().language, autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: emptySeed ? 'now' : 'inbox', downloadDirectory: null, askDownloadLocation: true }, network: { route: { kind: 'system' } }, mail: DEFAULT_MAIL_SETTINGS, appearance: cachedAppearance(), security: { remoteImages: 'ask' as const, senderAvatars: true, trustedImageSenders: [], trustedImageDomains: [] }, layout: DEFAULT_LAYOUT, notifications: DEFAULT_NOTIFICATIONS, badge: DEFAULT_BADGE, now: DEFAULT_NOW, compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window', collapseHeader: true, signatureDivider: true }, mcp: { enabled: false, allowTrash: false, readHtml: false, maxConnections: 32, excludedAccounts: [] }, assistant: { enabled: true, model: null, consented: null, excludedAccounts: [], organize: 'direct' as const, aiDrafts: 'direct' as const, send: 'confirm' as const, instructions: '', saveHistory: true, readHtml: false, summary: { auto: false, senders: [], style: 'brief' as const, language: { mode: 'interface' as const }, collapsed: false }, actionItems: { autoExtract: false, promptDismissed: false } }, translation: { provider: 'microsoftFree', microsoftRegion: '', route: { kind: 'inherit' }, targetLanguage: 'auto', suggest: true, neverSuggest: [], alwaysTranslate: [], includeQuotes: false, comparisonLayout: 'inline', comparisonStyle: 'quote', consentedProvider: null, consentedAi: null } }, stored: !emptySeed, recovered: false }

  function normalizeMockMailSettings(
    raw: Partial<import('@/generated/accounts').MailSettings> | undefined,
  ): import('@/generated/accounts').MailSettings {
    const rawAccountModes = raw?.accountArchiveModes
    const accountArchiveModes: Record<string, 'local' | 'server'> | undefined = rawAccountModes && typeof rawAccountModes === 'object'
      ? Object.fromEntries(
          Object.entries(rawAccountModes)
            .map(([k, v]) => [k.trim().toLowerCase(), v] as const)
            .filter((entry): entry is readonly [string, 'local' | 'server'] => entry[0].length > 0 && (entry[1] === 'local' || entry[1] === 'server')),
        )
      : undefined
    return {
      offlineWindow: (['off', 'days7', 'days30', 'days90', 'year1', 'all'] as const).includes(raw?.offlineWindow as never)
        ? raw!.offlineWindow!
        : ((raw as { prefetchInboxBodies?: unknown } | undefined)?.prefetchInboxBodies === true ? 'days30' : 'off'),
      autoCopyVerificationCodes: raw?.autoCopyVerificationCodes === true,
      markVerificationMailReadAfterCopy: raw?.markVerificationMailReadAfterCopy === true,
      trashVerificationMailAfterCopy: raw?.trashVerificationMailAfterCopy === true,
      syncWindow: raw?.syncWindow ?? 'days30',
      syncInterval: (['seconds30', 'minute1', 'minutes3', 'minutes5', 'minutes15', 'manual'] as const).includes(raw?.syncInterval as never)
        ? raw!.syncInterval!
        : 'minute1',
      detectActionItems: raw?.detectActionItems !== false,
      quickReplyBar: raw?.quickReplyBar !== false,
      swipeLeft: raw?.swipeLeft ?? 'archive',
      swipeRight: raw?.swipeRight ?? 'read',
      autoMarkAsRead: raw?.autoMarkAsRead !== false,
      autoMarkAsReadDelaySeconds: normalizeAutoMarkAsReadDelay(raw?.autoMarkAsReadDelaySeconds),
      markReadOnArchiveOrDelete: raw?.markReadOnArchiveOrDelete === true,
      inboxView: raw?.inboxView === 'simple' || raw?.inboxView === 'split' || raw?.inboxView === 'focused'
        ? raw.inboxView
        : ((raw as { focusedInbox?: unknown } | undefined)?.focusedInbox === false ? 'simple' : 'focused'),
      unreadCountsMainListOnly: raw?.unreadCountsMainListOnly === true,
      subjectChangeThreading: raw?.subjectChangeThreading === 'split' ? 'split' : 'keep',
      conversationDeleteSent: raw?.conversationDeleteSent === 'keepSent' || raw?.conversationDeleteSent === 'includeSent'
        ? raw.conversationDeleteSent
        : 'ask',
      resurfaceOverdueWatchInInbox: raw?.resurfaceOverdueWatchInInbox !== false,
      autoGroupSenders: raw?.autoGroupSenders === true,
      archiveMode: raw?.archiveMode === 'server' ? 'server' : 'local',
      ...(accountArchiveModes && Object.keys(accountArchiveModes).length > 0 ? { accountArchiveModes } : {}),
    }
  }

  function readStoredSettings() {
    try {
      const value = JSON.parse(localStorage.getItem('mailx.mock.settings') ?? 'null') as typeof settings | null
      if (value && Number.isSafeInteger(value.revision) && value.revision >= settings.revision &&
          ['system', 'zh-CN', 'en', 'zh-TW', 'ja'].includes(value.settings?.general?.language) &&
          ['zh-CN', 'en', 'zh-TW', 'ja'].includes(value.effectiveLocale) &&
          ['appearance', 'security', 'layout', 'notifications', 'compose'].every((key) =>
            typeof value.settings[key as keyof typeof value.settings] === 'object')) {
        // Like the core, fields a stored copy lacks (saved by an older preview) take their defaults.
        settings = { ...value, settings: { ...value.settings, network: value.settings.network ?? { route: { kind: 'system' } }, profiles: mergeMockProfiles(value.settings.profiles), mail: normalizeMockMailSettings(value.settings.mail), notifications: { ...DEFAULT_NOTIFICATIONS, ...value.settings.notifications, scope: value.settings.notifications?.scope ?? (value.settings.notifications?.priorityOnly ? 'priorityOnly' : 'all') }, badge: { ...DEFAULT_BADGE, ...value.settings.badge }, translation: value.settings.translation ?? settings.settings.translation,
          assistant: { ...settings.settings.assistant, ...value.settings.assistant },
          security: {
            remoteImages: value.settings.security?.remoteImages === 'automatic' || value.settings.security?.remoteImages === 'never'
              ? value.settings.security.remoteImages
              : 'ask',
            senderAvatars: typeof value.settings.security?.senderAvatars === 'boolean'
              ? value.settings.security.senderAvatars
              : true,
            trustedImageSenders: Array.isArray(value.settings.security?.trustedImageSenders)
              ? value.settings.security.trustedImageSenders
              : [],
            trustedImageDomains: Array.isArray(value.settings.security?.trustedImageDomains)
              ? value.settings.security.trustedImageDomains
              : [],
          },
          appearance: {
            ...DEFAULT_APPEARANCE,
            ...value.settings.appearance,
            appIcon: value.settings.appearance.appIcon === 'light' ? 'light' : 'dark',
            conversationMode: value.settings.appearance.conversationMode === 'readerOnly' || value.settings.appearance.conversationMode === 'off'
              ? value.settings.appearance.conversationMode
              : 'listAndReader',
            sidebarMotion: value.settings.appearance.sidebarMotion === 'selection' || value.settings.appearance.sidebarMotion === 'off'
              ? value.settings.appearance.sidebarMotion
              : 'full',
            sidebarFolderStyle: value.settings.appearance.sidebarFolderStyle === 'compact' ? 'compact' : 'standard',
            interfaceFontSize: clampInterfaceFontSize(value.settings.appearance.interfaceFontSize),
            mailFontSize: clampMailFontSize(value.settings.appearance.mailFontSize),
          },
          now: { ...DEFAULT_NOW, ...value.settings.now },
          layout: { ...DEFAULT_LAYOUT, ...value.settings.layout,
          readingMode: value.settings.layout.readingMode === 'single' ? 'single' : 'split',
          accountOrder: normalizedAccountOrder(value.settings.layout.accountOrder ?? []) ?? [],
          accountGroups: normalizedAccountGroups(value.settings.layout.accountGroups ?? []) ?? [],
          accountTreeOrder: normalizedAccountTreeOrder(
            value.settings.layout.accountTreeOrder ?? [],
            normalizedAccountGroups(value.settings.layout.accountGroups ?? []) ?? [],
          ) ?? [],
          sidebar: normalizeSidebarSettings(value.settings.layout.sidebar) } } }
      }
    } catch { /* The browser preview cache is optional. */ }
  }
  readStoredSettings()

  const notFound = () => new MailxClientError(missing)
  const sendStepMs = options.sendStepMs ?? 600
  const defaultSentFolder = (accountId: string) => folders.find((folder) => folder.accountId === accountId && folder.role === 'sent' && folder.selectable)?.id ?? null
  const outbox = createMockOutbox(sendStepMs, (item) => {
    const identity = resolveSenderIdentity(currentIdentities(), item.accountId, item.senderEmailAddress)
    if (!identity) return 'accountChanged'
    return identity.smtp ? aliasCredentialIssue(identity.smtp) : null
  },
    defaultSentFolder, (accountId) => sentCopiesListeners.forEach((listener) => listener({ accountId })))
  const drafts = new Map<string, Draft>()
  const overridableFolderRoles: readonly FolderRole[] = ['archive', 'sent', 'drafts', 'junk', 'trash']
  const detectedFolderRoles = new Map<string, FolderRole>(
    folders.filter((folder) => folder.origin === 'remote').map((folder) => [folder.id, folder.role]),
  )
  const folderRoleOverrides = new Map<string, Partial<Record<FolderRole, string>>>()
  function recomputeMockFolderRoles(accountId: string): AccountFolderRoles {
    const overrides = folderRoleOverrides.get(accountId) ?? {}
    const accountFolders = folders.filter((folder) => folder.accountId === accountId && folder.origin === 'remote')
    for (const folder of accountFolders) {
      if (!detectedFolderRoles.has(folder.id)) detectedFolderRoles.set(folder.id, folder.role)
    }
    const overrideByFolder = new Map<string, FolderRole>()
    const overriddenRoles = new Set<FolderRole>()
    for (const role of overridableFolderRoles) {
      const fid = overrides[role]
      if (!fid) continue
      const target = accountFolders.find((f) => f.id === fid && f.selectable && (detectedFolderRoles.get(f.id) ?? f.role) !== 'inbox')
      if (!target) {
        delete overrides[role]
        continue
      }
      overriddenRoles.add(role)
      overrideByFolder.set(fid, role)
    }
    for (const folder of accountFolders) {
      const detected = detectedFolderRoles.get(folder.id) ?? folder.role
      if (detected === 'inbox') {
        folder.role = 'inbox'
        folder.roleOverridden = false
      } else if (overrideByFolder.has(folder.id)) {
        folder.role = overrideByFolder.get(folder.id)!
        folder.roleOverridden = true
      } else if (overriddenRoles.has(detected)) {
        folder.role = 'other'
        folder.roleOverridden = false
      } else {
        folder.role = detected
        folder.roleOverridden = false
      }
      if (folder.selectable && folder.role === 'archive') {
        folder.serverArchiveTarget = true
      } else {
        delete folder.serverArchiveTarget
      }
    }
    return {
      accountId,
      roles: overridableFolderRoles.map((role) => ({
        role,
        overrideFolderId: overrides[role] ?? null,
        detectedFolderId: accountFolders.find((f) => f.selectable && (detectedFolderRoles.get(f.id) ?? f.role) === role)?.id ?? null,
        effectiveFolderId: accountFolders.find((f) => f.selectable && f.role === role)?.id ?? null,
      })),
    }
  }
  // Aliases (identities.md); the primary address is each account's own.
  const aliases: SenderIdentity[] = []
  const primarySettings = new Map<string, Pick<SenderIdentity, 'bcc' | 'replyTo' | 'sentFolder'>>()
  const trustedSmtpEndpoints = new WeakMap<SenderIdentity, string>()
  const dismissedSuggestions = new Map<string, Set<string>>()
  const identityListeners = new Set<(list: SenderIdentity[]) => void>()
  const currentIdentities = (): SenderIdentity[] => accounts.flatMap((account) => [
    {
      id: null, accountId: account.id, address: account.emailAddress, senderName: account.senderName, replyTo: null,
      signature: { mode: 'followAccount' } as IdentitySignature, replySignature: { mode: 'auto' } as IdentityReplySignature, smtp: null, sentFolder: null, template: [], bcc: [], isWildcard: false, hidden: false, isPrimary: true,
      isDefault: !aliases.some((alias) => alias.accountId === account.id && alias.isDefault),
      ...clone(primarySettings.get(account.id) ?? {}),
    },
    ...aliases.filter((alias) => alias.accountId === account.id && !sameAddress(alias.address, account.emailAddress)).map(clone),
  ])
  const emitIdentities = () => {
    const list = currentIdentities()
    for (const listener of identityListeners) listener(clone(list))
    return list
  }
  const sameAddress = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase()
  const invalidIdentity = (field: string) => new MailxClientError({ code: 'validation', message: '配置参数无效，请检查标记的字段。', field })
  function sentFolder(accountId: string, selected: string | null | undefined, previous: string | null) {
    if (selected === undefined) return previous
    if (selected !== null && !folders.some((folder) => folder.id === selected && folder.accountId === accountId && folder.selectable && folder.role !== 'trash' && folder.role !== 'junk')) throw invalidIdentity('sentFolder')
    return selected
  }
  function smtpAlias({ accountId, identityId }: IdentitySmtpTarget) {
    if (accountId === identityId) throw invalidIdentity('identityId')
    const account = accounts.find((a) => a.id === accountId)
    if (!account) throw notFound()
    if ('ews' in account || ('backend' in account && account.backend === 'graph')) throw new MailxClientError({ code: 'unsupported', message: '', field: null })
    const alias = aliases.find((a) => a.accountId === accountId && a.id === identityId && !sameAddress(a.address, account.emailAddress))
    if (!alias) throw notFound()
    return alias
  }
  function verifyCredential(configured: boolean, trust: string): ProtocolVerification {
    if (!configured) return { status: 'failed', stage: 'configuration', code: 'credentialMissing' }
    if (trust !== 'trusted') return { status: 'failed', stage: 'configuration', code: 'credentialUntrusted' }
    return { status: 'verified', stage: 'complete', code: null }
  }
  function cleanBcc(entries: string[]) {
    const addresses: string[] = []
    for (const entry of entries) {
      const address = entry.trim()
      if (!isValidAddress(address)) throw invalidIdentity('bcc')
      if (!addresses.some((seen) => sameAddress(seen, address))) addresses.push(address)
    }
    if (addresses.length > 5) throw invalidIdentity('bcc')
    return addresses
  }
  function cleanReplyTo(value: string | null | undefined) {
    const address = value?.trim() || null
    if (address && !isValidAddress(address)) throw invalidIdentity('replyTo')
    return address
  }
  function suggestions(): IdentitySuggestion[] {
    const identities = currentIdentities()
    const sent = new Set(folders.filter((folder) => folder.role === 'sent').map((folder) => folder.id))
    return accounts.flatMap(({ id }) => {
      const counts = new Map<string, IdentitySuggestion>()
      for (const { summary } of emails) {
        if (summary.accountId !== id || summary.localOnly || !sent.has(summary.folderId)) continue
        const address = summary.from.address.toLowerCase()
        if (address.startsWith('*@') || !isValidAddress(address) || resolveSenderIdentity(identities, id, address) || dismissedSuggestions.get(id)?.has(address)) continue
        const entry = counts.get(address) ?? { accountId: id, address, count: 0, lastSentAt: summary.receivedAt }
        entry.count++
        if (summary.receivedAt > entry.lastSentAt) entry.lastSentAt = summary.receivedAt
        counts.set(address, entry)
      }
      return [...counts.values()].sort((a, b) => b.count - a.count || b.lastSentAt.localeCompare(a.lastSentAt) || a.address.localeCompare(b.address)).slice(0, 5)
    })
  }
  const recipientsOf = (email: EmailDetail) => [...email.to, ...email.cc].map(({ address }) => address)
  function readerDetail(email: EmailDetail) {
    const reached = pickRecipientIdentity(currentIdentities(), email.summary.accountId, recipientsOf(email))
    return clone({
      ...email,
      summary: summaryWithRules(email.summary),
      receivedAs: reached && !reached.identity.isPrimary ? withoutSenderTag(reached.address) : null,
    })
  }
  const ownAddresses = () => new Set([
    ...currentIdentities().filter((identity) => !identity.isWildcard).map((identity) => identity.address),
    ...outbox.acceptedWildcardAddresses(),
  ].map((address) => address.toLowerCase()))
  const senderUnavailable = () => new MailxClientError({ code: 'senderUnavailable', message: '这个发件地址已不可用，请重新选择发件人。', field: null })
  /** The draft value for `requested` on `accountId`: `null` is the primary address. */
  const draftSender = (accountId: string, requested: string | null | undefined): string | null => {
    const own = currentIdentities().filter((identity) => identity.accountId === accountId)
    const identity = requested == null
      ? own.find((row) => row.isDefault) ?? own[0]
      : resolveSenderIdentity(own, accountId, requested)
    if (!identity) throw senderUnavailable()
    if (identity.isPrimary) return null
    return identity.isWildcard ? requested!.trim() : identity.address
  }
  function senderAccount(address: string) {
    const identities = currentIdentities()
    const owners = accounts.flatMap(({ id }) => resolveSenderIdentity(identities, id, address) ?? [])
    const concrete = owners.filter((identity) => !identity.isWildcard)
    const tier = concrete.length ? concrete : owners
    if (!tier.length) throw senderUnavailable()
    if (tier.length > 1) throw invalidIdentity('senderAddress')
    return tier[0].accountId
  }
  const signatures = new Map<string, Signature>()
  const accountSignatures = new Map<string, AccountSignatureMode>()
  let globalReplySignature: GlobalReplySignatureMode = { mode: 'followNew' }
  const accountReplySignatures = new Map<string, AccountReplySignatureMode>()
  const signatureImageBytes = new Map<string, Uint8Array>()
  const signatureListeners = new Set<(state: SignaturesState) => void>()
  const currentSignaturesState = (): SignaturesState => ({
    signatures: [...signatures.values()].map(clone),
    accountDefaults: [...accountSignatures.entries()].map(([accountId, selection]) => ({ accountId, selection: clone(selection) })),
    replyDefault: clone(globalReplySignature),
    accountReplyDefaults: [...accountReplySignatures.entries()].map(([accountId, selection]) => ({ accountId, selection: clone(selection) })),
  })
  const emitSignatures = () => {
    const snap = currentSignaturesState()
    signatureListeners.forEach((listener) => listener(clone(snap)))
  }
  function startingSignature(accountId: string, address: string | null, kind: DraftKind, requested?: DraftSignatureSelection) {
    if (requested && requested.mode !== 'default') {
      if (requested.mode === 'none') return null
      const signature = signatures.get(requested.signatureId)
      if (!signature) throw notFound()
      return signature
    }
    const alias = resolveSenderIdentity(currentIdentities(), accountId, address)
    const sigId = resolveEffectiveSignatureId(currentSignaturesState(), accountId, kind, alias)
    return sigId ? signatures.get(sigId) ?? null : null
  }
  const DEFAULT_SIGNATURE_DIVIDER_HTML = '<hr data-rule-color="#b5c4df" data-rule-width="210px" data-rule-height="1px">'
  const firstLineTextBeforeBr = (el: Element): string | null => {
    let text = ''
    const stack: Node[] = Array.from(el.childNodes).reverse()
    while (stack.length > 0) {
      const node = stack.pop()!
      if (node.nodeType === Node.TEXT_NODE) {
        text += node.nodeValue ?? ''
      } else if (node.nodeType === Node.ELEMENT_NODE) {
        const tag = (node as Element).tagName.toLowerCase()
        if (tag === 'br') break
        if (tag === 'img') return null
        const children = Array.from(node.childNodes)
        for (let i = children.length - 1; i >= 0; i--) stack.push(children[i])
      }
    }
    return text
  }
  const isTextDividerLine = (text: string): boolean => {
    const trimmed = text.trim()
    return trimmed === '--' || /^--\s/u.test(trimmed) || (trimmed.length >= 2 && /^[-_—─━]+$/.test(trimmed))
  }
  const hasBlockChild = (el: Element): boolean => (
    Array.from(el.children).some((child) => /^(p|div|blockquote|ul|ol|table|pre|hr|h[1-6])$/i.test(child.tagName))
  )
  const inspectLeadingNodes = (nodes: Node[]): boolean | null => {
    for (const node of nodes) {
      if (node.nodeType === Node.TEXT_NODE) {
        if (!(node.nodeValue ?? '').trim()) continue
        return true
      }
      if (node.nodeType !== Node.ELEMENT_NODE) continue
      const el = node as Element
      const tag = el.tagName.toLowerCase()
      if (tag === 'hr') return false
      if (tag === 'p' && !(el.textContent ?? '').trim() && !el.querySelector('img')) continue
      if (tag === 'div') {
        if (hasBlockChild(el)) {
          const inner = inspectLeadingNodes(Array.from(el.childNodes))
          if (inner !== null) return inner
          continue
        }
        if (!el.querySelector('img') && !(el.textContent ?? '').trim()) continue
        const line = firstLineTextBeforeBr(el)
        if (line === null) return true
        if (!line.trim()) return true
        return !isTextDividerLine(line)
      }
      if (tag === 'p') {
        const line = firstLineTextBeforeBr(el)
        if (line === null) return true
        if (!line.trim()) return true
        return !isTextDividerLine(line)
      }
      return true
    }
    return null
  }
  const shouldPrependSignatureDivider = (html: string): boolean => {
    const template = document.createElement('template')
    template.innerHTML = html
    return inspectLeadingNodes(Array.from(template.content.childNodes)) ?? false
  }
  const replaceSignatureBlock = (bodyHtml: string, sig: Signature | null): string => {
    // DOM, not a regex: a source signature may contain nested divs and tables, which a lazy
    // `</div>` match would cut in half and leave the rest of the body inside the signature.
    const template = document.createElement('template')
    template.innerHTML = bodyHtml
    Array.from(template.content.children)
      .filter((block) => block.matches('div[data-mailx-signature]'))
      .forEach((block) => block.remove())
    if (!sig || !sig.bodyHtml.trim()) return template.innerHTML
    const wrapper = document.createElement('div')
    wrapper.setAttribute('data-mailx-signature', sig.id)
    wrapper.setAttribute('data-mailx-signature-mode', sig.editorMode)
    const includeDivider = (settings.settings.compose.signatureDivider ?? true)
      && sig.editorMode === 'visual'
      && shouldPrependSignatureDivider(sig.bodyHtml)
    wrapper.innerHTML = `${includeDivider ? DEFAULT_SIGNATURE_DIVIDER_HTML : ''}${sig.bodyHtml}`
    const block = wrapper.outerHTML
    const trimmed = template.innerHTML.trim()
    if (!trimmed || trimmed === '<p></p>') return `<p></p><p></p>${block}`
    return `${template.innerHTML}<p></p>${block}`
  }
  const templates = new Map<string, Template>()
  const templateDefaults = new Map<DraftKind, string>()
  const accountTemplates = new Map<string, { accountId: string; kind: DraftKind; selection: AccountTemplateMode }>()
  const templateListeners = new Set<(state: TemplatesState) => void>()
  const currentTemplatesState = (): TemplatesState => ({
    templates: [...templates.values()].map(clone),
    defaults: [...templateDefaults.entries()].map(([kind, templateId]) => ({ kind, templateId })),
    accountDefaults: [...accountTemplates.values()].map(clone),
  })
  const emitTemplates = () => {
    const snap = currentTemplatesState()
    templateListeners.forEach((listener) => listener(clone(snap)))
  }
  /** The template a new draft starts with: the explicit choice, else the address's default, else the account's. */
  const startingTemplate = (accountId: string, senderAddress: string | null, kind: DraftKind, selection: { mode: string; templateId?: string } | undefined, hasBody: boolean): Template | null => {
    if (selection?.mode === 'none') return null
    if (selection?.mode === 'specific') return templates.get(selection.templateId ?? '') ?? null
    if (hasBody) return null
    const identity = senderAddress ? resolveSenderIdentity(currentIdentities(), accountId, senderAddress) : undefined
    const id = effectiveTemplateId(currentTemplatesState(), accountId, kind, identity)
    return id ? templates.get(id) ?? null : null
  }
  /** As the core: my name and address are what `From` carries (an alias's own name, else the account's). */
  const variableValues = (accountId: string, senderAddress: string | null, to: readonly MailAddress[], sourceEmailId: string | null): MockVariableValues => {
    const account = accounts.find((row) => row.id === accountId)
    const alias = senderAddress ? currentIdentities().find((row) => row.accountId === accountId && sameAddress(row.address, senderAddress)) : undefined
    const source = sourceEmailId ? emails.find((row) => row.summary.id === sourceEmailId) : undefined
    return {
      to,
      myName: alias?.senderName || account?.senderName || account?.displayName || alias?.address || account?.emailAddress || '',
      myEmail: alias?.address ?? account?.emailAddress ?? '',
      original: source ? {
        sender: source.summary.from.name || source.summary.from.address,
        subject: source.summary.subject,
        date: source.summary.receivedAt.slice(0, 16).replace('T', ' '),
      } : null,
    }
  }
  const templateFiles = (draft: Draft) => draft.attachments.filter((item) => item.fromTemplate && !item.inline).length
  const activeTemplateRecipients = (draft: Pick<Draft, 'to' | 'cc' | 'bcc' | 'templateRecipients'>) => {
    const owned = draft.templateRecipients
    if (!owned) return 0
    const countRow = (entries: readonly MailAddress[], list: readonly string[]) =>
      list.filter((addr) => entries.some((entry) => entry.address.trim().toLowerCase() === addr)).length
    return countRow(draft.to, owned.to) + countRow(draft.cc, owned.cc) + countRow(draft.bcc, owned.bcc)
  }
  const hasUserRecipients = (draft: Pick<Draft, 'to' | 'cc' | 'bcc' | 'templateRecipients'>) => {
    const owned = draft.templateRecipients ?? { to: [], cc: [], bcc: [] }
    const hasOther = (entries: readonly MailAddress[], list: readonly string[]) =>
      entries.some((entry) => !list.includes(entry.address.trim().toLowerCase()))
    return hasOther(draft.to, owned.to) || hasOther(draft.cc, owned.cc) || hasOther(draft.bcc, owned.bcc)
  }
  const pruneTemplateRecipients = (draft: Pick<Draft, 'to' | 'cc' | 'bcc' | 'templateRecipients'>) => {
    const owned = draft.templateRecipients
    if (!owned) return undefined
    const keep = (saved: readonly string[], current: readonly MailAddress[]) =>
      saved.filter((addr) => current.some((entry) => entry.address.trim().toLowerCase() === addr))
    const next = { to: keep(owned.to, draft.to), cc: keep(owned.cc, draft.cc), bcc: keep(owned.bcc, draft.bcc) }
    return next.to.length + next.cc.length + next.bcc.length > 0 ? next : undefined
  }
  const cleanTemplateRecipients = (to: readonly MailAddress[] = [], cc: readonly MailAddress[] = [], bcc: readonly MailAddress[] = []) => {
    const seen = new Set<string>()
    const cleanRow = (entries: readonly MailAddress[], field: string) => entries.flatMap((entry) => {
      const address = entry.address.trim()
      if (!isValidAddress(address)) throw new MailxClientError({ code: 'validation', message: '收件人地址无效。', field })
      const key = address.toLowerCase()
      if (seen.has(key)) return []
      seen.add(key)
      const name = entry.name?.trim() || null
      return [{ name, address }]
    })
    const cleaned = { to: cleanRow(to, 'template.to'), cc: cleanRow(cc, 'template.cc'), bcc: cleanRow(bcc, 'template.bcc') }
    if (cleaned.to.length + cleaned.cc.length + cleaned.bcc.length > 100) {
      throw new MailxClientError({ code: 'validation', message: '收件人数量超过上限。', field: 'template.recipients' })
    }
    return cleaned
  }
  const mergeTemplateRecipients = (
    kind: DraftKind,
    initialTo: readonly MailAddress[],
    initialCc: readonly MailAddress[],
    initialBcc: readonly MailAddress[],
    prev: Draft['templateRecipients'],
    template: Template | null,
    own: readonly string[] = [],
  ) => {
    const owned = prev ?? { to: [], cc: [], bcc: [] }
    const strip = (entries: readonly MailAddress[], list: readonly string[]) =>
      entries.filter((entry) => !list.includes(entry.address.trim().toLowerCase()))
    const to = strip(initialTo, owned.to)
    const cc = strip(initialCc, owned.cc)
    const bcc = strip(initialBcc, owned.bcc)
    const seen = new Set([...to, ...cc, ...bcc].map((entry) => entry.address.trim().toLowerCase()))
    const added = { to: [] as string[], cc: [] as string[], bcc: [] as string[] }
    if (template) {
      const skipOwn = kind !== 'new'
      const append = (into: MailAddress[], record: string[], source: readonly MailAddress[]) => {
        for (const entry of source) {
          if (to.length + cc.length + bcc.length >= 100) break
          const address = entry.address.trim()
          if (!isValidAddress(address)) continue
          if (skipOwn && own.some((addr) => sameAddress(addr, address) || sameAddress(addr, withoutSenderTag(address)))) continue
          const key = address.toLowerCase()
          if (seen.has(key)) continue
          seen.add(key)
          into.push({ name: entry.name?.trim() || null, address })
          record.push(key)
        }
      }
      append(to, added.to, template.to)
      append(cc, added.cc, template.cc)
      append(bcc, added.bcc, template.bcc)
    }
    return {
      to,
      cc,
      bcc,
      templateRecipients: added.to.length + added.cc.length + added.bcc.length > 0 ? added : undefined,
    }
  }
  const placeTemplateRecipients = (draft: Draft, template: Template | null, own: readonly string[] = []) => {
    const merged = mergeTemplateRecipients(draft.kind, draft.to, draft.cc, draft.bcc, draft.templateRecipients, template, own)
    draft.to = merged.to
    draft.cc = merged.cc
    draft.bcc = merged.bcc
    draft.templateRecipients = merged.templateRecipients
  }
  /** Copies a template's files into a draft, replacing the files the previous template brought. */
  const placeTemplateFiles = (draft: Draft, template: Template | null) => {
    draft.attachments = [
      ...draft.attachments.filter((item) => !item.fromTemplate),
      ...(template?.attachments ?? []).map((file) => ({ id: randomUuid(), fileName: file.fileName, mediaType: file.mediaType, size: file.size, origin: 'user' as const, inline: false, contentId: null, fromTemplate: true })),
    ]
  }
  const draftsByMutation = new Map<string, string>()
  const previewListeners = new Set<(previews: EmailPreviews) => void>()
  let previewRequest = 0
  const draftListeners = new Set<(change: DraftChanged) => void>()
  const backfillTasks: AccountBackfillTask[] = []
  const backfillListeners = new Set<(tasks: AccountBackfillTask[]) => void>()
  const offlineStatuses = new Map<string, FolderOfflineStatus>()
  const offlineListeners = new Set<(progress: OfflineDownload) => void>()
  const emitOffline = (accountId: string) => {
    const progress: OfflineDownload = {
      accountId,
      folders: structuredClone([...offlineStatuses.values()].filter((row) => row.accountId === accountId)),
    }
    offlineListeners.forEach((listener) => listener(progress))
    return progress
  }
  const offlineFolderEstimate = (folderId: string): FolderOfflineEstimate => {
    const folder = folders.find((row) => row.id === folderId)
    if (!folder) throw notFound()
    const rows = emails.filter((row) => row.summary.folderId === folderId)
    const ready = rows.filter((row) => row.summary.offlineState === 'offlineReady').length
    const total = rows.length
    return {
      folderId,
      accountId: folder.accountId,
      keepOffline: Boolean(folder.keepOffline),
      total,
      ready,
      pending: Math.max(0, total - ready),
      failed: 0,
      estimatedBytes: Math.max(0, total - ready) * 50_000,
      diskFreeBytes: null,
      historyComplete: true,
    }
  }
  const emitBackfill = () => {
    const snapshot = structuredClone(backfillTasks)
    backfillListeners.forEach((listener) => listener(snapshot))
    return snapshot
  }
  let mcpStatus: McpStatus = { state: 'off' }
  const mcpConfig: McpClientConfig = { command: '/Applications/MailX.app/Contents/MacOS/mailx-mcp', args: ['--discovery', '/Users/mock/Library/Application Support/MailX/mcp-discovery.json'], display: { command: '/Applications/MailX.app/Contents/MacOS/mailx-mcp', discovery: '~/Library/Application Support/MailX/mcp-discovery.json' } }
  let mcpAgents = mockMcpAgents(mcpConfig)
  const mcpListeners = new Set<(status: McpStatus) => void>()
  const lockedDrafts = new Set<string>()
  const consentChanged = () => {
    settings = { ...settings, revision: settings.revision + 1 }
    window.dispatchEvent(new CustomEvent('mailx:mock-settings', { detail: settings.revision }))
  }
  const assistantBinding = () => {
    const model = settings.settings.assistant.model ?? aiDefault
    const connection = model && aiConnections.find((item) => item.id === model.connectionId)
    return connection ? { connectionId: connection.id, baseUrl: connection.baseUrl } : null
  }
  const assistant = createMockAssistant({
    stepMs: options.assistantStepMs ?? (IS_TEST_ENV ? 2 : 40),
    binding: () => assistantBinding(),
    locale: () => settings.effectiveLocale,
    overview() {
      const inbox = emails.filter((email) => folders.find((folder) => folder.id === email.summary.folderId)?.role === 'inbox' && !email.summary.archived)
      return { unread: inbox.filter((email) => !email.summary.isRead).length, starred: inbox.filter((email) => email.summary.isStarred).length }
    },
    firstUnread() {
      const email = emails.find((row) => !row.summary.isRead && !row.summary.archived && folders.find((folder) => folder.id === row.summary.folderId)?.role === 'inbox')
      return email ? { id: email.summary.id } : null
    },
    firstFolder() {
      const folder = folders.find((row) => row.role === 'inbox' && row.selectable)
      return folder ? { id: folder.id } : null
    },
    archive: async (emailIds) => (await client.archiveEmails(emailIds)).undoToken,
    async draftToSend() {
      const draft = await client.createDraft({
        accountId: null, to: [{ name: 'Alex Chen', address: 'alex@example.test' }], cc: [], bcc: [],
        subject: 'Meeting notes', bodyHtml: '<p>Here are the notes from today.</p>', clientMutationId: randomUuid(),
      })
      const account = accounts.find((row) => row.id === draft.accountId) ?? accounts[0]
      return { draft, accountName: account.displayName, accountAddress: account.emailAddress }
    },
    send: (draft) => client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: randomUuid() }),
    email(id) {
      const found = emails.find((row) => row.summary.id === id)
      return found ? { subject: found.summary.subject, sender: found.summary.from.name || found.summary.from.address } : null
    },
    summaryDefaults() {
      const { style, language } = settings.settings.assistant.summary
      const uiLanguage = settings.effectiveLocale === 'zh-CN' ? 'zh-Hans' : settings.effectiveLocale === 'zh-TW' ? 'zh-Hant' : settings.effectiveLocale === 'ja' ? 'ja' : 'en'
      return { style, language: language.mode === 'fixed' ? language.code : language.mode === 'original' ? 'original' : uiLanguage }
    },
  })
  // Saved chats: a chat is kept when its run ends, like the core does unless history is off.
  const history = createMockConversations({
    locale: () => settings.effectiveLocale,
    saveHistory: () => settings.settings.assistant.saveHistory,
    snapshot: (runId) => assistant.snapshot(runId),
    firstEmail: () => {
      const email = emails.find((row) => !row.summary.archived && folders.find((folder) => folder.id === row.summary.folderId)?.role === 'inbox')
      return email ? { id: email.summary.id } : null
    },
    firstFolder: () => {
      const folder = folders.find((row) => row.role === 'inbox' && row.selectable)
      return folder ? { id: folder.id } : null
    },
    chats: options.seed === 'showcase'
      ? (zh) => SHOWCASE_DATASET.chats(zh, {
        email: (subject) => emails.find((row) => row.summary.subject === subject)?.summary.id ?? null,
        draft: () => {
          const draft = showcaseReplyDraft()
          return draft ? { id: draft.id, subject: draft.subject } : null
        },
      })
      : undefined,
  })
  assistant.onEvent((event) => history.observe(event))
  const removedDrafts = new Set<string>()
  const removals = new Map<string, { revision: number; result: AccountRemoval }>()
  const removalListeners = new Set<(removal: AccountRemoval) => void>()
  const oauthSessions = createOAuthSessions()
  const announceDraft = (change: DraftChanged) => draftListeners.forEach((listener) => listener(structuredClone(change)))
  const clone = <T,>(value: T) => structuredClone(value)
  const MOCK_DELETE_UNDO_MS = 5000
  const pendingDeletions = new Map<string, { timer: ReturnType<typeof setTimeout>; emails: typeof emails }>()
  const verificationDeletions = new Set<string>()
  // Moves in their undo window: email id to batch, and each batch's emails
  // with the folder they came from.
  const pendingMoves = new Map<string, string>()
  const moveBatches = new Map<string, { timer: ReturnType<typeof setTimeout>; moved: { email: (typeof emails)[number]; source: string }[] }>()
  type ArchiveReceiptEntry = {
    emailId: string
    prevFolderId: string
    prevArchived: boolean
    prevIsRead: boolean
    prevSetAside?: boolean
    prevSnoozedUntil?: string
    prevSnoozeAwakenedAt?: string
    prevSnoozePending?: boolean
  }
  const archiveReceipts = new Map<string, { emailIds: string[]; entries: ArchiveReceiptEntry[]; expires: number }>()
  const mailStateListeners = new Set<(change: MailStateChanged) => void>()

  // AI providers: in memory only, like the real keys live only in the secret store and are never read back.
  const MOCK_AI_PROVIDERS: AiCatalogProvider[] = [
    { id: 'openai', name: 'OpenAI', protocol: 'openaiCompatible', baseUrl: 'https://api.openai.com/v1', builtIn: true },
    { id: 'anthropic', name: 'Anthropic', protocol: 'anthropic', baseUrl: 'https://api.anthropic.com/v1', builtIn: true },
    { id: 'deepseek', name: 'DeepSeek', protocol: 'openaiCompatible', baseUrl: 'https://api.deepseek.com', builtIn: true },
    { id: 'xai', name: 'xAI', protocol: 'openaiCompatible', baseUrl: 'https://api.x.ai/v1', builtIn: true },
    { id: 'ollama', name: 'Ollama', protocol: 'openaiCompatible', baseUrl: 'http://localhost:11434/v1', builtIn: true, local: true },
    { id: 'magpie', name: 'Magpie', protocol: 'openaiCompatible', baseUrl: 'http://127.0.0.1:3425/v1', builtIn: true, local: true },
    { id: 'groq', name: 'Groq', protocol: 'openaiCompatible', baseUrl: 'https://api.groq.com/openai/v1', builtIn: false },
    { id: 'mistral', name: 'Mistral', protocol: 'openaiCompatible', baseUrl: 'https://api.mistral.ai/v1', builtIn: false },
  ]
  const MOCK_AI_MODELS: AiModel[] = [
    { id: 'large-1', name: 'Large 1', contextLength: 200000, outputLength: 32000, toolCall: true, source: 'provider' },
    { id: 'small-1', name: 'Small 1', contextLength: 128000, outputLength: 16000, toolCall: true, source: 'provider' },
  ]
  const MOCK_AI_PRESETS: AiModel[] = [
    { id: 'legacy', name: 'Legacy', contextLength: null, outputLength: null, toolCall: false, source: 'catalog' },
  ]
  const aiKeys = new Map<string, string>()
  const aiCachedModels = new Map<string, { fetchedAt: string; models: import('@/generated/accounts').AiModel[] | null }>()
  let aiConnections: Omit<AiConnectionState, 'hasKey' | 'cachedModelCount' | 'modelsFetchedAt' | 'modelsUnsupported'>[] = []
  let aiDefault: AiState['defaultModel'] = null
  let aiTranslation: AiState['translationModel'] = null
  let aiRoute: AiState['route'] = { kind: 'direct' }
  let aiProxyPassword: string | null = null
  const aiState = (): AiState => ({
    connections: aiConnections.map((connection) => {
      const cached = aiCachedModels.get(connection.id)
      return {
        ...connection,
        hasKey: aiKeys.has(connection.id),
        ...(cached?.models ? { cachedModelCount: cached.models.length } : {}),
        ...(cached?.fetchedAt ? { modelsFetchedAt: cached.fetchedAt } : {}),
        ...(cached && cached.models === null ? { modelsUnsupported: true } : {}),
      }
    }),
    defaultModel: aiDefault, translationModel: aiTranslation, route: aiRoute, proxyPasswordSet: aiProxyPassword !== null,
  })
  const aiFailure = (code: Extract<import('@/generated/accounts').ErrorCode, `ai${string}`>) => new MailxClientError({ code, message: '服务商未响应。', field: null })
  const aiDelay = () => new Promise((resolve) => setTimeout(resolve, IS_TEST_ENV ? 5 : 400))
  // Browser preview only: a key containing "bad" is refused, so the failure text can be seen.
  const aiCheckKey = (id: string | null, key: string | null) => {
    if ((key !== null ? key : id ? aiKeys.get(id) ?? '' : '').includes('bad')) throw aiFailure('aiKeyRejected')
  }

  const MOCK_ATTACHMENT_LIMIT = 20 * 1024 * 1024
  const MOCK_TRANSLATION_KEYS: TranslationProviderId[] = ['deepl', 'microsoft', 'google']
  const isKeyless = (provider: TranslationProviderId) => provider === 'microsoftFree' || provider === 'googleFree'
  /** A chosen service that is ready: keyless ones always, keyed ones once a key is saved. */
  const providerReady = (provider: TranslationProviderId | null) => provider !== null && (provider === 'ai' ? aiTranslationConnection() !== null : isKeyless(provider) || translationSecrets.has(provider))
  /** The connection translation would use: the translation model's, else the default model's. */
  const aiTranslationConnection = () => {
    const model = aiTranslation ?? aiDefault
    return aiConnections.find((connection) => connection.id === model?.connectionId) ?? null
  }
  /** Agreed to send mail to this service; for `ai`, to this very connection and address. */
  const consentedTo = (config: import('@/generated/accounts').TranslationSettings) => {
    if (config.consentedProvider !== config.provider) return false
    if (config.provider !== 'ai') return true
    const connection = aiTranslationConnection()
    return connection !== null && config.consentedAi?.connectionId === connection.id && config.consentedAi.baseUrl === connection.baseUrl
  }
  const MOCK_TRANSLATION_MS = IS_TEST_ENV ? 15 : 900
  // Keys live only in memory, like the real ones live only in the secret store: nothing reads them back out.
  const translationSecrets = new Map<TranslationProviderId, string>()
  let proxyPassword: string | null = null
  const translations = new Map<string, { provider: TranslationProviderId; sourceLanguage: string | null; subject: string }>()
  const translationRuns = new Map<string, { cancel: () => void }>()
  const translationKey = (emailId: string, target: string) => `${emailId}|${target}|${settings.settings.translation.includeQuotes}`
  const translationFailure = (code: Extract<import('@/generated/accounts').ErrorCode, `translation${string}`>) =>
    new MailxClientError({ code, message: '翻译未完成。', field: null })
  const resolvedTarget = () => {
    const { targetLanguage } = settings.settings.translation
    const uiLanguage = settings.effectiveLocale === 'zh-CN' ? 'zh-Hans' : settings.effectiveLocale === 'zh-TW' ? 'zh-Hant' : settings.effectiveLocale === 'ja' ? 'ja' : 'en'
    return targetLanguage === 'auto' ? uiLanguage : targetLanguage
  }
  function translationStatusOf(emailId: string, explicitTarget?: string): TranslationStatus {
    const email = emails.find((row) => row.summary.id === emailId)
    if (!email) throw notFound()
    const config = settings.settings.translation
    const target = explicitTarget ?? resolvedTarget()
    const detected = detectLanguage(email.body?.text ?? '')
    const keyed = providerReady(config.provider)
    const reliable = detected !== null
    const suggested = keyed && config.suggest && reliable && detected !== target.split('-')[0] && !config.neverSuggest.includes(detected)
    const found = translations.get(translationKey(emailId, target))
    return {
      emailId, targetLanguage: target, detectedLanguage: detected, detectionReliable: reliable, suggested,
      autoTranslate: suggested && consentedTo(config) && config.alwaysTranslate.includes(detected),
      translation: found ? { ...found, partial: false } : null,
    }
  }
  const MOCK_ATTACHMENT_SAMPLES: [string, string, number][] = [
    ['季度报表.xlsx', 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', 86_000],
    ['产品演示.pdf', 'application/pdf', 1_840_000],
    ['现场照片.png', 'image/png', 8_500_000],
    ['完整录屏.mp4', 'video/mp4', 12_000_000],
  ]
  let mockAttachmentCursor = 0

  function mutableDraft(id: string, expectedRevision?: number) {
    const draft = requireDraft(id)
    if (lockedDrafts.has(id)) throw new MailxClientError({ code: 'draftLocked', message: '草稿已进入发送队列，不能修改。', field: null })
    if (expectedRevision !== undefined && draft.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '草稿已被修改，请重新加载后重试。', field: null })
    return draft
  }

  function touchDraft(draft: Draft) {
    draft.revision += 1
    draft.updatedAt = new Date().toISOString()
    announceDraft({ draftId: draft.id, accountId: draft.accountId, change: 'updated' })
    return clone(draft)
  }

  function addMockAttachment(draft: Draft, [fileName, mediaType, size]: [string, string, number]) {
    const total = draft.attachments.reduce((sum, a) => sum + a.size, 0)
    if (draft.attachments.length >= 20) throw new MailxClientError({ code: 'tooManyAttachments', message: '附件最多 20 个。', field: null })
    if (total + size > MOCK_ATTACHMENT_LIMIT) throw new MailxClientError({ code: 'attachmentTooLarge', message: '附件总大小超过 20 MB。', field: null })
    draft.attachments.push({ id: randomUuid(), fileName, mediaType, size, origin: 'user', inline: false, contentId: null, fromTemplate: false })
    return touchDraft(draft)
  }

  // Inline images keep their bytes so the preview can hand them back.
  const inlineBytes = new Map<string, Uint8Array>()
  const MOCK_PIXEL = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='), (c) => c.charCodeAt(0))
  function addMockInline(draft: Draft, fileName: string, bytes: Uint8Array) {
    const hex = Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('')
    const image: InlineImage = { attachmentId: randomUuid(), contentId: `${hex}@example.com`, fileName }
    draft.attachments.push({ id: image.attachmentId, fileName, mediaType: 'image/png', size: bytes.byteLength, origin: 'user', inline: true, contentId: image.contentId, fromTemplate: false })
    inlineBytes.set(image.attachmentId, bytes)
    return image
  }

  function requireDraft(id: string) {
    if (removedDrafts.has(id)) throw notFound()
    const draft = drafts.get(id) ?? adoptDraft(id)
    if (!draft) throw notFound()
    return draft
  }
  // Browser preview of `?composer=<id>`: the page's own mock has no such draft yet.
  function adoptDraft(id: string) {
    if (!options.resolveDraft) return null
    const now = new Date().toISOString()
    const found = options.resolveDraft(id)
    const draft: Draft = found ?? {
      id, accountId: accounts[0]?.id ?? '', kind: 'new', origin: 'user', sourceEmailId: null, to: [], cc: [], bcc: [], subject: '', bodyHtml: '<p></p>', bodyText: '',
      inReplyTo: null, references: null, createdAt: now, updatedAt: now, revision: 1, attachments: [], templateId: null, untouchedFingerprint: null, senderAddress: null,
    }
    if (!accounts.some((row) => row.id === draft.accountId)) draft.accountId = accounts[0]?.id ?? ''
    drafts.set(id, draft)
    return draft
  }
  // Showcase only: the AI reply draft the saved chats point to, made the first time a chat asks for it.
  let replyDraft: Draft | null = null
  function showcaseReplyDraft() {
    if (replyDraft) return replyDraft
    const { account, source, to, subject, text } = SHOWCASE_DATASET.replyDraft
    const email = emails.find((row) => row.summary.subject === source)
    if (!email || !accounts.some((row) => row.id === account)) return null
    replyDraft = newDraft({
      accountId: account, kind: 'reply', origin: 'ai', sourceEmailId: email.summary.id, to: [to], cc: [], bcc: [],
      subject, bodyHtml: `<p>${text}</p>`, bodyText: text, inReplyTo: null, references: null,
    })
    return replyDraft
  }
  function newDraft(draft: Omit<Draft, 'id' | 'createdAt' | 'updatedAt' | 'revision' | 'attachments' | 'templateId' | 'untouchedFingerprint' | 'senderAddress' | 'sourceSubject' | 'threadDetached'> & Partial<Pick<Draft, 'templateId' | 'untouchedFingerprint' | 'senderAddress' | 'sourceSubject' | 'threadDetached'>>, signature?: Signature | null) {
    const now = new Date().toISOString()
    const created: Draft = { templateId: null, untouchedFingerprint: null, senderAddress: null, threadDetached: false, ...draft, id: randomUuid(), createdAt: now, updatedAt: now, revision: 1, attachments: [] }
    if (signature?.images.length) {
      const html = document.createElement('template')
      html.innerHTML = created.bodyHtml
      const images = Array.from(html.content.children)
        .filter((block) => block.matches('div[data-mailx-signature]'))
        .flatMap((block) => [...block.querySelectorAll('img')])
      for (const image of signature.images) {
        const refs = images.filter((img) => img.getAttribute('src') === `cid:${image.contentId}`)
        if (!refs.length) continue
        const bytes = signatureImageBytes.get(image.id)
        if (!bytes) throw notFound()
        const attached = addMockInline(created, image.fileName, bytes)
        for (const ref of refs) ref.setAttribute('src', `cid:${attached.contentId}`)
      }
      created.bodyHtml = html.innerHTML
    }
    drafts.set(created.id, created)
    announceDraft({ draftId: created.id, accountId: created.accountId, change: 'created' })
    return created
  }
  const summary = (draft: Draft): DraftSummary => ({
    id: draft.id, accountId: draft.accountId, senderAddress: draft.senderAddress, kind: draft.kind, origin: draft.origin, sourceEmailId: draft.sourceEmailId, to: draft.to,
    subject: draft.subject, preview: draft.bodyText.replace(/\s+/g, ' ').slice(0, 120), updatedAt: draft.updatedAt, revision: draft.revision,
  })

  // A simulated send: never contacts anything. The item moves queued -> sending -> accepted on timers.
  outbox.onAccepted = (item) => {
    if (item.draftId) {
      const draft = drafts.get(item.draftId)
      if (draft?.sourceEmailId && (draft.kind === 'reply' || draft.kind === 'replyAll' || draft.kind === 'forward')) {
        const source = emails.find((row) => row.summary.id === draft.sourceEmailId)
        if (source) {
          if (draft.kind === 'forward') source.summary.isForwarded = true
          else source.summary.isReplied = true
          const event: MailStateChanged = {
            kind: 'flags',
            source: 'user',
            accountIds: [source.summary.accountId],
            emailIds: [source.summary.id],
            changedCount: 1,
            undoToken: null,
          }
          for (const listener of mailStateListeners) listener(structuredClone(event))
        }
      }
      if (drafts.delete(item.draftId)) {
        outbox.dropDead(item.draftId)
        lockedDrafts.delete(item.draftId)
        announceDraft({ draftId: item.draftId, accountId: item.accountId, change: 'deleted' })
      }
    }
  }
  const unlock = (item: OutboxItem) => {
    if (item.draftId && lockedDrafts.delete(item.draftId)) {
      announceDraft({ draftId: item.draftId, accountId: item.accountId, change: 'unlocked' })
    }
  }
  outbox.onCanceled = unlock
  // A failed send leaves the draft editable again; `unknown` keeps it locked.
  outbox.onFailed = unlock

  // Local archive: only inbox mail, all or nothing; the server is not involved.
  // With `partial`, ids that are not visible inbox mail are skipped and reported instead.
  type SnoozeSnapshot = {
    emailId: string
    snoozedUntil?: string
    snoozeAwakenedAt?: string
    snoozePending?: boolean
    archived: boolean
    setAside?: boolean
  }
  const snoozeReceipts = new Map<string, { entries: SnoozeSnapshot[]; expires: number }>()
  type SetAsideSnapshot = {
    emailId: string
    setAside: boolean
    archived: boolean
    snoozedUntil?: string
    snoozeAwakenedAt?: string
    snoozePending?: boolean
  }
  const setAsideReceipts = new Map<string, { entries: SetAsideSnapshot[]; expires: number }>()
  const snoozeDueListeners = new Set<(due: SnoozeDue) => void>()
  type WatchReplySnapshot = {
    emailId: string
    watchReplyUntil?: string
    watchReplyOverdueAt?: string
    watchReplyPending?: boolean
  }
  const watchReplyReceipts = new Map<string, { entries: WatchReplySnapshot[]; expires: number }>()
  const remindersDueListeners = new Set<(due: RemindersDue) => void>()

  function buildRemindersSnapshot(accountIds?: string[] | null): RemindersSnapshot {
    const scopeSet = accountIds ? new Set(accountIds) : null
    const due: ReminderItem[] = []
    const perAccount = new Map<string, { dueCount: number; upcomingCount: number }>()
    const bump = (accountId: string, field: 'dueCount' | 'upcomingCount') => {
      const cur = perAccount.get(accountId) ?? { dueCount: 0, upcomingCount: 0 }
      cur[field] += 1
      perAccount.set(accountId, cur)
    }
    const accountLabel = (accountId: string) => {
      const acc = accounts.find((a) => a.id === accountId)
      return acc?.displayName.trim() || acc?.emailAddress || ''
    }
    for (const row of emails) {
      const s = row.summary
      if (scopeSet && !scopeSet.has(s.accountId)) continue
      if (s.snoozedUntil) {
        bump(s.accountId, 'upcomingCount')
      } else if (s.snoozePending && s.snoozeAwakenedAt) {
        bump(s.accountId, 'dueCount')
        due.push({
          id: `snooze:${s.accountId}:i:${s.id}`,
          kind: 'snooze',
          accountId: s.accountId,
          accountName: accountLabel(s.accountId),
          emailId: s.id,
          counterpart: s.from,
          additionalRecipients: 0,
          subject: s.subject,
          messageAt: s.receivedAt,
          dueAt: s.snoozeAwakenedAt,
          isDue: true,
          isRead: s.isRead,
        })
      }
      if (s.watchReplyUntil) {
        bump(s.accountId, 'upcomingCount')
      } else if (s.watchReplyPending && s.watchReplyOverdueAt) {
        bump(s.accountId, 'dueCount')
        const firstRecipient = s.to.addresses[0] ?? row.to[0] ?? { name: null, address: '' }
        due.push({
          id: `watchReply:${s.accountId}:i:${s.id}`,
          kind: 'watchReply',
          accountId: s.accountId,
          accountName: accountLabel(s.accountId),
          emailId: s.id,
          counterpart: firstRecipient,
          additionalRecipients: Math.max(0, (s.to.total || row.to.length) - 1),
          subject: s.subject,
          messageAt: s.receivedAt,
          dueAt: s.watchReplyOverdueAt,
          isDue: true,
          isRead: true,
        })
      }
    }
    due.sort((a, b) => b.dueAt.localeCompare(a.dueAt) || a.id.localeCompare(b.id))
    let upcomingCount = 0
    const accountCounts = [...perAccount.entries()].map(([accountId, counts]) => {
      upcomingCount += counts.upcomingCount
      return { accountId, dueCount: counts.dueCount, upcomingCount: counts.upcomingCount }
    })
    return { due, upcomingCount, accounts: accountCounts }
  }

  function changeWatchReply(emailIds: string[], dueAt: string | null, partial = false): SnoozeOutcome {
    const requested = [...new Set(emailIds)]
    if (requested.length === 0 || requested.length > 500) {
      throw new MailxClientError({ code: 'validation', message: 'Invalid watch reply batch', field: 'emailIds' })
    }
    if (dueAt !== null) {
      const parsed = Date.parse(dueAt)
      if (Number.isNaN(parsed) || parsed <= Date.now()) {
        throw new MailxClientError({ code: 'validation', message: 'Invalid watch deadline', field: 'dueAt' })
      }
    }
    const skippedIds: string[] = []
    const targets: EmailDetail[] = []
    for (const id of requested) {
      const email = emails.find((row) => row.summary.id === id)
      const folder = email ? folders.find((f) => f.id === email.summary.folderId) : null
      const eligible = Boolean(
        email
        && folder
        && folder.role !== 'drafts'
        && folder.role !== 'trash'
        && folder.role !== 'junk'
        && (email.summary.localOnly || folder.role === 'sent' || ownAddresses().has(email.summary.from.address.toLowerCase())),
      )
      if (!eligible) {
        if (partial) { skippedIds.push(id); continue }
        throw notFound()
      }
      targets.push(email!)
    }
    if (targets.length === 0) throw notFound()
    const entries: WatchReplySnapshot[] = []
    const changed: EmailDetail[] = []
    for (const email of targets) {
      const s = email.summary
      if (dueAt === null && !s.watchReplyUntil && !s.watchReplyPending) continue
      if (dueAt !== null && s.watchReplyUntil === dueAt && !s.watchReplyOverdueAt) continue
      entries.push({
        emailId: s.id,
        watchReplyUntil: s.watchReplyUntil,
        watchReplyOverdueAt: s.watchReplyOverdueAt,
        watchReplyPending: s.watchReplyPending,
      })
      s.watchReplyUntil = dueAt ?? undefined
      s.watchReplyOverdueAt = undefined
      s.watchReplyPending = undefined
      changed.push(email)
    }
    let undoToken: string | null = null
    if (entries.length > 0) {
      undoToken = randomUuid()
      watchReplyReceipts.set(undoToken, { entries, expires: Date.now() + 10 * 60 * 1000 })
      const event: MailStateChanged = {
        accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
        emailIds: changed.map((email) => email.summary.id),
        source: 'user',
        kind: dueAt ? 'watchReply' : 'unwatchReply',
        changedCount: changed.length,
        undoToken,
      }
      for (const listener of mailStateListeners) listener(event)
    }
    return { processedCount: targets.length, changedCount: changed.length, undoToken, skippedIds }
  }

  function changeSnooze(emailIds: string[], snoozedUntil: string | null, partial = false): SnoozeOutcome {
    const requested = [...new Set(emailIds)]
    if (requested.length === 0 || requested.length > 500) {
      throw new MailxClientError({ code: 'validation', message: '一次只能处理 1 到 500 封邮件。', field: null })
    }
    if (snoozedUntil !== null) {
      const parsed = Date.parse(snoozedUntil)
      if (Number.isNaN(parsed) || parsed <= Date.now()) {
        throw new MailxClientError({ code: 'validation', message: '延后时间必须在当前时间之后。', field: 'snoozedUntil' })
      }
    }
    const find = (id: string) =>
      emails.find((row) => row.summary.id === id && !row.summary.localOnly && folders.find((folder) => folder.id === row.summary.folderId)?.role === 'inbox')
    const skippedIds = partial ? requested.filter((id) => !find(id)) : []
    const ids = requested.filter((id) => !skippedIds.includes(id))
    if (ids.length === 0) throw notFound()
    const picked = ids.map(find)
    if (picked.some((email) => !email)) throw notFound()
    for (const [token, receipt] of archiveReceipts) {
      if (receipt.expires <= Date.now() || receipt.emailIds.some((id) => ids.includes(id))) archiveReceipts.delete(token)
    }
    for (const [token, receipt] of snoozeReceipts) {
      if (receipt.expires <= Date.now() || receipt.entries.some((e) => ids.includes(e.emailId))) snoozeReceipts.delete(token)
    }
    for (const [token, receipt] of setAsideReceipts) {
      if (receipt.expires <= Date.now() || receipt.entries.some((e) => ids.includes(e.emailId))) setAsideReceipts.delete(token)
    }
    const snapshots: SnoozeSnapshot[] = []
    const changed: EmailDetail[] = []
    const touchedFolders = new Set<string>()
    for (const email of picked) {
      if (!email) continue
      const currentUntil = email.summary.snoozedUntil ?? null
      if (currentUntil === snoozedUntil && !email.summary.snoozeAwakenedAt && !(snoozedUntil && (email.summary.archived || email.summary.setAside))) continue
      snapshots.push({
        emailId: email.summary.id,
        snoozedUntil: email.summary.snoozedUntil,
        snoozeAwakenedAt: email.summary.snoozeAwakenedAt,
        snoozePending: email.summary.snoozePending,
        archived: email.summary.archived,
        setAside: email.summary.setAside,
      })
      if (snoozedUntil) {
        if (email.summary.archived) {
          email.summary.archived = false
        }
        if (email.summary.setAside) {
          email.summary.setAside = undefined
        }
        email.summary.snoozedUntil = snoozedUntil
        email.summary.snoozeAwakenedAt = undefined
        email.summary.snoozePending = undefined
      } else {
        email.summary.snoozedUntil = undefined
        email.summary.snoozeAwakenedAt = undefined
        email.summary.snoozePending = undefined
      }
      changed.push(email)
      touchedFolders.add(email.summary.folderId)
    }
    for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
    const undoToken = changed.length > 0 ? randomUuid() : null
    if (undoToken) {
      if (snoozeReceipts.size >= 100) snoozeReceipts.delete(snoozeReceipts.keys().next().value!)
      snoozeReceipts.set(undoToken, { entries: snapshots, expires: Date.now() + 10 * 60 * 1000 })
    }
    if (changed.length > 0) {
      const event: MailStateChanged = {
        accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
        emailIds: changed.map((email) => email.summary.id),
        source: 'user',
        kind: snoozedUntil ? 'snooze' : 'unsnooze',
        changedCount: changed.length,
        undoToken,
      }
      for (const listener of mailStateListeners) listener(event)
    }
    return { processedCount: ids.length, changedCount: changed.length, undoToken, skippedIds }
  }

  function effectiveMockArchiveMode(accountId: string): 'local' | 'server' {
    const overrides = settings.settings.mail.accountArchiveModes ?? {}
    return overrides[accountId.toLowerCase()] ?? overrides[accountId] ?? settings.settings.mail.archiveMode ?? 'local'
  }

  function serverArchiveFolderOf(accountId: string): Folder | undefined {
    return folders.find((folder) =>
      folder.accountId === accountId
      && folder.origin === 'remote'
      && folder.selectable
      && Boolean(folder.serverArchiveTarget || folder.role === 'archive'),
    )
  }

  function remoteInboxFolderOf(accountId: string): Folder | undefined {
    return folders.find((folder) =>
      folder.accountId === accountId
      && folder.origin === 'remote'
      && folder.selectable
      && folder.role === 'inbox',
    )
  }

  function changeArchive(
    emailIds: string[],
    archived: boolean,
    undo = false,
    partial = false,
  ) {
    const requested = [...new Set(emailIds)]
    if (requested.length === 0 || requested.length > 500) throw new MailxClientError({ code: 'validation', message: '一次只能处理 1 到 500 封邮件。', field: null })
    const find = (id: string) => emails.find((row) => {
      if (row.summary.id !== id || row.summary.localOnly) return false
      const folder = folders.find((f) => f.id === row.summary.folderId)
      if (!folder) return false
      if (archived) return folder.role === 'inbox'
      if (folder.role === 'inbox') return true
      return Boolean(
        folder.origin === 'remote'
        && folder.selectable
        && (folder.serverArchiveTarget || folder.role === 'archive')
        && remoteInboxFolderOf(row.summary.accountId),
      )
    })
    const skippedIds = partial ? requested.filter((id) => !find(id)) : []
    const ids = requested.filter((id) => !skippedIds.includes(id))
    if (ids.length === 0) throw notFound()
    const picked = ids.map(find)
    if (picked.some((email) => !email)) throw notFound()
    for (const [token, receipt] of archiveReceipts) {
      if (receipt.expires <= Date.now() || receipt.emailIds.some((id) => ids.includes(id))) archiveReceipts.delete(token)
    }
    for (const [token, receipt] of snoozeReceipts) {
      if (receipt.expires <= Date.now() || receipt.entries.some((e) => ids.includes(e.emailId))) snoozeReceipts.delete(token)
    }
    for (const [token, receipt] of setAsideReceipts) {
      if (receipt.expires <= Date.now() || receipt.entries.some((e) => ids.includes(e.emailId))) setAsideReceipts.delete(token)
    }
    const changed: EmailDetail[] = []
    const entries: ArchiveReceiptEntry[] = []
    const touchedFolders = new Set<string>()
    for (const email of picked) {
      if (!email) continue
      const prevFolderId = email.summary.folderId
      const prevArchived = email.summary.archived
      const prevIsRead = email.summary.isRead
      const prevSetAside = email.summary.setAside
      const prevSnoozedUntil = email.summary.snoozedUntil
      const prevSnoozeAwakenedAt = email.summary.snoozeAwakenedAt
      const prevSnoozePending = email.summary.snoozePending

      if (archived) {
        const useServer = effectiveMockArchiveMode(email.summary.accountId) === 'server'
        const target = useServer ? serverArchiveFolderOf(email.summary.accountId) : undefined
        if (target && email.summary.folderId !== target.id) {
          email.summary.folderId = target.id
          email.summary.archived = false
          email.summary.snoozedUntil = undefined
          email.summary.snoozeAwakenedAt = undefined
          email.summary.snoozePending = undefined
          email.summary.setAside = undefined
          if (!undo && settings.settings.mail.markReadOnArchiveOrDelete && !email.summary.isRead) {
            email.summary.isRead = true
          }
          touchedFolders.add(prevFolderId)
          touchedFolders.add(target.id)
        } else {
          if (email.summary.archived) continue
          email.summary.archived = true
          email.summary.snoozedUntil = undefined
          email.summary.snoozeAwakenedAt = undefined
          email.summary.snoozePending = undefined
          email.summary.setAside = undefined
          if (!undo && settings.settings.mail.markReadOnArchiveOrDelete && !email.summary.isRead) {
            email.summary.isRead = true
          }
          touchedFolders.add(prevFolderId)
        }
      } else {
        const folder = folders.find((f) => f.id === email.summary.folderId)
        if (folder?.role === 'inbox') {
          if (!email.summary.archived) continue
          email.summary.archived = false
          touchedFolders.add(prevFolderId)
        } else {
          const inboxFolder = remoteInboxFolderOf(email.summary.accountId)
          if (!inboxFolder || email.summary.folderId === inboxFolder.id) continue
          email.summary.folderId = inboxFolder.id
          email.summary.archived = false
          touchedFolders.add(prevFolderId)
          touchedFolders.add(inboxFolder.id)
        }
      }
      entries.push({
        emailId: email.summary.id,
        prevFolderId,
        prevArchived,
        prevIsRead,
        prevSetAside,
        prevSnoozedUntil,
        prevSnoozeAwakenedAt,
        prevSnoozePending,
      })
      changed.push(email)
    }
    for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
    const undoToken = changed.length > 0 && !undo ? randomUuid() : null
    if (undoToken) {
      if (archiveReceipts.size >= 100) archiveReceipts.delete(archiveReceipts.keys().next().value!)
      archiveReceipts.set(undoToken, {
        emailIds: changed.map((email) => email.summary.id),
        entries,
        expires: Date.now() + 10 * 60 * 1000,
      })
    }
    if (changed.length > 0) {
      const event: MailStateChanged = {
        accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
        emailIds: changed.map((email) => email.summary.id), source: 'user',
        kind: undo ? 'undoArchive' : archived ? 'archive' : 'unarchive', changedCount: changed.length, undoToken,
      }
      for (const listener of mailStateListeners) listener(event)
    }
    return { processedCount: ids.length, changedCount: changed.length, undoToken, skippedIds }
  }

  function changeSetAside(emailIds: string[], setAside: boolean, partial = false): SetAsideOutcome {
    const requested = [...new Set(emailIds)]
    if (requested.length === 0 || requested.length > 500) {
      throw new MailxClientError({ code: 'validation', message: '一次只能处理 1 到 500 封邮件。', field: null })
    }
    const find = (id: string) =>
      emails.find((row) => row.summary.id === id && !row.summary.localOnly && folders.find((folder) => folder.id === row.summary.folderId)?.role === 'inbox')
    const skippedIds = partial ? requested.filter((id) => !find(id)) : []
    const ids = requested.filter((id) => !skippedIds.includes(id))
    if (ids.length === 0) throw notFound()
    const picked = ids.map(find)
    if (picked.some((email) => !email)) throw notFound()
    for (const [token, receipt] of archiveReceipts) {
      if (receipt.expires <= Date.now() || receipt.emailIds.some((id) => ids.includes(id))) archiveReceipts.delete(token)
    }
    for (const [token, receipt] of snoozeReceipts) {
      if (receipt.expires <= Date.now() || receipt.entries.some((e) => ids.includes(e.emailId))) snoozeReceipts.delete(token)
    }
    for (const [token, receipt] of setAsideReceipts) {
      if (receipt.expires <= Date.now() || receipt.entries.some((e) => ids.includes(e.emailId))) setAsideReceipts.delete(token)
    }
    const snapshots: SetAsideSnapshot[] = []
    const changed: EmailDetail[] = []
    const touchedFolders = new Set<string>()
    for (const email of picked) {
      if (!email) continue
      const current = Boolean(email.summary.setAside)
      if (current === setAside && !(setAside && (email.summary.archived || email.summary.snoozedUntil || email.summary.snoozeAwakenedAt))) continue
      snapshots.push({
        emailId: email.summary.id,
        setAside: current,
        archived: email.summary.archived,
        snoozedUntil: email.summary.snoozedUntil,
        snoozeAwakenedAt: email.summary.snoozeAwakenedAt,
        snoozePending: email.summary.snoozePending,
      })
      if (setAside) {
        email.summary.setAside = true
        email.summary.archived = false
        email.summary.snoozedUntil = undefined
        email.summary.snoozeAwakenedAt = undefined
        email.summary.snoozePending = undefined
      } else {
        email.summary.setAside = undefined
      }
      changed.push(email)
      touchedFolders.add(email.summary.folderId)
    }
    for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
    const undoToken = changed.length > 0 ? randomUuid() : null
    if (undoToken) {
      if (setAsideReceipts.size >= 100) setAsideReceipts.delete(setAsideReceipts.keys().next().value!)
      setAsideReceipts.set(undoToken, { entries: snapshots, expires: Date.now() + 10 * 60 * 1000 })
    }
    if (changed.length > 0) {
      const event: MailStateChanged = {
        accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
        emailIds: changed.map((email) => email.summary.id),
        source: 'user',
        kind: setAside ? 'setAside' : 'unsetAside',
        changedCount: changed.length,
        undoToken,
      }
      for (const listener of mailStateListeners) listener(event)
    }
    return { processedCount: ids.length, changedCount: changed.length, undoToken, skippedIds }
  }

  function applyFlag(emailId: string, flag: 'read' | 'starred', wanted: boolean) {
    const email = emails.find((row) => row.summary.id === emailId)
    if (!email) throw notFound()
    if (email.summary.localOnly) throw new MailxClientError({ code: 'validation', message: '本机副本不能更改标记。', field: null })
    const key = flag === 'read' ? 'isRead' : 'isStarred'
    if (email.summary[key] === wanted) return 'unchanged' as const
    email.summary[key] = wanted
    // Like the core: a read change moves its folder's unread number in the same
    // step, and only the folder tree is where a client reads that number from.
    if (flag === 'read') {
      const folder = folders.find((row) => row.id === email.summary.folderId)
      const hideBlocked = folder && (folder.role === 'inbox' || folder.role === 'archive' || folder.role === 'other')
      if (!hideBlocked || !isBlockedSummary(email.summary)) {
        if (email.summary.archived && folder) {
          // Archived unread mail counts in the archived views, not in the inbox number.
          folder.archivedUnreadCount = Math.max(0, folder.archivedUnreadCount + (wanted ? -1 : 1))
        } else if (email.summary.setAside && folder) {
          const next = Math.max(0, (folder.setAsideUnreadCount ?? 0) + (wanted ? -1 : 1))
          folder.setAsideUnreadCount = next > 0 ? next : undefined
        } else if (folder?.countsKnown && !email.summary.snoozedUntil) {
          folder.unreadCount = Math.max(0, folder.unreadCount + (wanted ? -1 : 1))
        }
      }
    }
    // The second account stands in for a server that cannot keep stars.
    if (flag === 'starred' && email.summary.accountId === accounts[1]?.id) return 'localOnly' as const
    return 'queued' as const
  }

  /** Aggregated sender rules keyed by `${address}\t${senderNameKey}` (empty key = whole address). */
  const contactRules = new Map<string, {
    address: string
    senderNameKey: string
    senderName: string | null
    customName: string | null
    groupBySubject: boolean
    exempt: boolean
    createdAt: string
  }>()
  const savedContacts = new Map<string, Contact>()
  const savedContactGroups = new Map<string, ContactGroup>()
  const suppressedSuggestions = new Set<string>()
  let nextMockContactSeq = 1
  let nextMockGroupSeq = 1
  const normalizeSenderNameKey = (raw: string | null | undefined, field?: string): { display: string; key: string } | null => {
    if (raw == null) return null
    const trimmed = raw.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '')
    if (!trimmed) return null
    // eslint-disable-next-line no-control-regex
    if (trimmed.length > 320 || /[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) {
      if (field) throw new MailxClientError({ code: 'validation', message: '', field })
      return null
    }
    return { display: trimmed, key: trimmed.replace(/[A-Z]/g, (ch) => ch.toLowerCase()) }
  }
  const normalizeCustomName = (raw: string | null | undefined, field: string): string | null => {
    if (raw == null) return null
    const trimmed = raw.trim()
    if (!trimmed) return null
    // eslint-disable-next-line no-control-regex
    if (trimmed.length > 120 || /[\u0000-\u001f\u007f-\u009f]/.test(trimmed)) {
      throw new MailxClientError({ code: 'validation', message: '', field })
    }
    return trimmed
  }
  const addressDistinctSenders = (address: string): string[] => {
    const byKey = new Map<string, { name: string; at: string }>()
    for (const email of emails) {
      if (email.summary.localOnly || email.summary.from.address.toLowerCase() !== address) continue
      const role = folders.find((folder) => folder.id === email.summary.folderId)?.role
      if (role === 'junk' || role === 'trash') continue
      const norm = normalizeSenderNameKey(email.summary.from.name)
      if (!norm) continue
      const prev = byKey.get(norm.key)
      if (!prev || email.summary.receivedAt > prev.at) {
        byKey.set(norm.key, { name: norm.display, at: email.summary.receivedAt })
      }
    }
    return [...byKey.values()]
      .sort((a, b) => b.at.localeCompare(a.at))
      .map((entry) => entry.name)
  }
  const addressHasAnyContactRule = (address: string) => {
    for (const rule of contactRules.values()) {
      if (rule.address === address) return true
    }
    return false
  }
  const matchingContactRule = (email: EmailSummary) => {
    if (email.localOnly) return null
    const addr = email.from.address.toLowerCase()
    const addrWide = contactRules.get(`${addr}\t`)
    if (addrWide) return addrWide.exempt ? null : addrWide
    const sn = normalizeSenderNameKey(email.from.name)
    if (!sn) return null
    const sub = contactRules.get(`${addr}\t${sn.key}`) ?? null
    return sub && !sub.exempt ? sub : null
  }
  /** Global exact-address priority/block/category rules. */
  const senderRules = new Map<string, { isPriority: boolean; isBlocked: boolean; categoryOverride: MailCategory | null; showInMainList: boolean; updatedAt: string }>()
  /** Local per-(accountId, senderAddress) unsubscribe states for mock mode. */
  const subscriptionStates = new Map<string, { method: UnsubscribeMethod; unsubscribedAt: string }>()
  /** Local mail tags and email -> tagIds bindings. */
  const mailTags: Array<{ id: string; name: string; color: string; sortOrder: number; createdAt: string; updatedAt: string }> = []
  const mailRules: MailRule[] = []
  const emailTagSets = new Map<string, Set<string>>()

  const orderedTagIdsFor = (emailId: string): string[] => {
    const attached = emailTagSets.get(emailId)
    if (!attached || attached.size === 0) return []
    return [...mailTags]
      .sort((a, b) => a.sortOrder - b.sortOrder || a.createdAt.localeCompare(b.createdAt) || a.id.localeCompare(b.id))
      .filter((tag) => attached.has(tag.id))
      .map((tag) => tag.id)
  }

  const listMockTags = (accountIds?: string[] | null): MailTag[] =>
    [...mailTags]
      .sort((a, b) => a.sortOrder - b.sortOrder || a.createdAt.localeCompare(b.createdAt) || a.id.localeCompare(b.id))
      .map((tag) => {
        const matching = emails.filter((row) => {
          if (accountIds && !accountIds.includes(row.summary.accountId)) return false
          const attached = emailTagSets.get(row.summary.id)
          if (!attached?.has(tag.id)) return false
          const role = folders.find((f) => f.id === row.summary.folderId)?.role
          return role !== 'junk' && role !== 'trash' && !isBlockedSummary(row.summary)
        })
        return {
          ...tag,
          totalCount: matching.length,
          unreadCount: matching.filter((row) => !row.summary.isRead).length,
        }
      })

  const emitTagChange = (emailIds: string[] = [], accountIds: string[] = [], changedCount = 1) => {
    const event: MailStateChanged = {
      accountIds,
      emailIds,
      source: 'user',
      kind: 'tags',
      changedCount,
      undoToken: null,
    }
    mailStateListeners.forEach((listener) => listener(structuredClone(event)))
  }

  const normalizeExactSenderAddress = (value: string, field: string) => {
    const address = value.trim().toLowerCase()
    // eslint-disable-next-line no-control-regex
    if (!address || address.length > 320 || /[\u0000-\u001f\u007f-\u009f\s*]/.test(address)) {
      throw new MailxClientError({ code: 'validation', message: '请输入有效的邮箱地址。', field })
    }
    const parts = address.split('@')
    if (parts.length !== 2 || !parts[0] || !parts[1].includes('.') || parts[1].startsWith('.') || parts[1].endsWith('.') || parts[1].includes('..')) {
      throw new MailxClientError({ code: 'validation', message: '请输入有效的邮箱地址。', field })
    }
    return address
  }

  const ruleForAddress = (address: string) => senderRules.get(address.trim().toLowerCase())
  const isBlockedSummary = (summary: EmailSummary) => !summary.localOnly && Boolean(ruleForAddress(summary.from.address)?.isBlocked)
  const isPrioritySummary = (summary: EmailSummary) => !summary.localOnly && Boolean(ruleForAddress(summary.from.address)?.isPriority)
  const isCodeCandidateSubject = (subject: string) => /验证码|verification|sign[ -]?in|log ?in|登录|verify|otp|one[- ]time/i.test(subject) && !/^(re|fwd?|回复|转发)[:：]/i.test(subject)
  const detectSummaryCategory = (summary: Pick<EmailSummary, 'category' | 'from' | 'subject'>): MailCategory => {
    if (summary.category) return summary.category
    if (isCodeCandidateSubject(summary.subject)) return 'notifications'
    const addr = summary.from.address.trim().toLowerCase()
    const [local = '', domain = ''] = addr.split('@')
    if (/(newsletter|digest|weekly|daily|editorial|substack|briefing|magazine|周刊|订阅)/i.test(`${local} ${domain} ${summary.subject}`)) {
      return 'newsletters'
    }
    if (/(no-?reply|donotreply|notification|alerts?|billing|receipt|invoice|security|github\.com|linear\.app|stripe\.com|vercel\.com|system|mailer-daemon)/i.test(`${local} ${domain}`)) {
      return 'notifications'
    }
    return 'personal'
  }
  const mailCategories: Omit<MailCategoryDef, 'inboxUnreadCount' | 'inboxTotalCount'>[] = [
    { id: 'personal', isBuiltin: true, name: '', icon: 'user', color: '#2563eb', sortOrder: 0, enabled: true, foldInFocused: false, muteNotifications: false, createdAt: '1970-01-01T00:00:00.000Z', updatedAt: '1970-01-01T00:00:00.000Z' },
    { id: 'notifications', isBuiltin: true, name: '', icon: 'notification', color: '#d97706', sortOrder: 10, enabled: true, foldInFocused: true, muteNotifications: false, createdAt: '1970-01-01T00:00:00.000Z', updatedAt: '1970-01-01T00:00:00.000Z' },
    { id: 'newsletters', isBuiltin: true, name: '', icon: 'news', color: '#16a34a', sortOrder: 20, enabled: true, foldInFocused: true, muteNotifications: false, createdAt: '1970-01-01T00:00:00.000Z', updatedAt: '1970-01-01T00:00:00.000Z' },
  ]
  const messageCategoryOverrides = new Map<string, MailCategory>()
  const messageAutoCategories = new Map<string, MailCategory>()
  const categoryById = (id: MailCategory) => mailCategories.find((c) => c.id === id)
  const isEnabledCategory = (id: MailCategory | null | undefined): id is MailCategory => Boolean(id && categoryById(id)?.enabled)
  const matchesMockAutoRule = (rule: CategoryAutoRule, summary: EmailSummary): boolean => {
    const senders = rule.sendersAndDomains ?? []
    const keywords = rule.subjectKeywords ?? []
    const accts = rule.accountIds ?? []
    if (senders.length === 0 && keywords.length === 0 && accts.length === 0) return false
    if (accts.length > 0 && !accts.includes(summary.accountId)) return false
    if (senders.length === 0 && keywords.length === 0) return accts.length > 0
    const from = summary.from.address.trim().toLowerCase()
    const domain = from.split('@')[1] ?? ''
    for (const raw of senders) {
      const token = raw.trim().toLowerCase()
      if (!token) continue
      if (token.startsWith('@')) {
        const d = token.slice(1)
        if (domain === d || domain.endsWith(`.${d}`)) return true
      } else if (token.includes('@')) {
        if (from === token) return true
      } else if (domain === token || domain.endsWith(`.${token}`)) {
        return true
      }
    }
    const subj = summary.subject.toLowerCase()
    for (const kw of keywords) {
      const needle = kw.trim().toLowerCase()
      if (needle && subj.includes(needle)) return true
    }
    return false
  }
  const emitCategoryChange = (emailIds: string[] = []) => {
    for (const listener of mailStateListeners) {
      listener({
        accountIds: [],
        emailIds,
        source: 'user',
        kind: 'categories',
        changedCount: Math.max(1, emailIds.length),
        undoToken: null,
      })
    }
  }
  const effectiveCategoryOf = (summary: EmailSummary): MailCategory => {
    if (summary.localOnly) return 'personal'
    const manual = messageCategoryOverrides.get(summary.id)
    if (isEnabledCategory(manual)) return manual
    const override = ruleForAddress(summary.from.address)?.categoryOverride
    if (isEnabledCategory(override)) return override
    const autoAssigned = messageAutoCategories.get(summary.id)
    if (isEnabledCategory(autoAssigned)) return autoAssigned
    const detected = detectSummaryCategory(summary)
    return isEnabledCategory(detected) ? detected : 'personal'
  }
  const isInMainListSummary = (summary: EmailSummary, now = Date.now()): boolean => {
    const cat = categoryById(effectiveCategoryOf(summary))
    if (!cat || !cat.enabled || !cat.foldInFocused) return true
    const rule = ruleForAddress(summary.from.address)
    if (rule?.isPriority || rule?.showInMainList) return true
    if (summary.snoozePending) return true
    if (isCodeCandidateSubject(summary.subject) && Date.parse(summary.receivedAt) >= now - 15 * 60_000) return true
    return false
  }
  const summaryWithRules = (summary: EmailSummary): EmailSummary => {
    const tagIds = orderedTagIdsFor(summary.id)
    return {
      ...summary,
      isPriority: isPrioritySummary(summary),
      isBlocked: isBlockedSummary(summary),
      category: effectiveCategoryOf(summary),
      ...(tagIds.length > 0 ? { tagIds } : {}),
    }
  }

  function recomputeFolderUnreadCounts(folderId: string) {
    const folder = folders.find((row) => row.id === folderId)
    if (!folder) return
    const hideBlocked = folder.role === 'inbox' || folder.role === 'archive' || folder.role === 'other'
    const visible = emails.filter((row) => row.summary.folderId === folderId && (!hideBlocked || !isBlockedSummary(row.summary)))
    if (folder.role === 'inbox') {
      const snoozed = visible.filter((row) => !row.summary.localOnly && Boolean(row.summary.snoozedUntil))
      const snoozedUnread = snoozed.filter((row) => !row.summary.isRead).length
      folder.snoozedCount = snoozed.length > 0 ? snoozed.length : undefined
      folder.snoozedUnreadCount = snoozedUnread > 0 ? snoozedUnread : undefined
      const setAside = visible.filter((row) => !row.summary.localOnly && Boolean(row.summary.setAside))
      const setAsideUnread = setAside.filter((row) => !row.summary.isRead).length
      folder.setAsideCount = setAside.length > 0 ? setAside.length : undefined
      folder.setAsideUnreadCount = setAsideUnread > 0 ? setAsideUnread : undefined
    }
    folder.archivedCount = visible.filter((row) => row.summary.archived).length
    folder.archivedUnreadCount = visible.filter((row) => row.summary.archived && !row.summary.isRead).length
    const mainListOnly = folder.role === 'inbox' && settings.settings.mail.unreadCountsMainListOnly === true
    folder.unreadCount = visible.filter((row) =>
      !row.summary.isRead
      && !row.summary.archived
      && !row.summary.snoozedUntil
      && !row.summary.setAside
      && (!mainListOnly || isInMainListSummary(row.summary)),
    ).length
  }

  /** Like the core: trimmed, non-empty, at most 320 characters, with an `@` and no control characters. */
  function senderAddress(value: string, field: string) {
    const address = value.trim()
    // eslint-disable-next-line no-control-regex
    if (!address || address.length > 320 || !address.includes('@') || /[\u0000-\u001f\u007f-\u009f]/.test(address)) {
      throw new MailxClientError({ code: 'validation', message: '', field })
    }
    return address.toLowerCase()
  }

  /**
   * Every message a list query matches, newest first, as `emails_list` orders them:
   * `items` are the list rows (aggregated senders collapsed into group rows when the
   * query groups them) and `individual` the messages that are listed as themselves.
   */
  function matchingEmails(query: EmailListQuery) {
    const after = receivedBoundary(query.receivedAfter, 'receivedAfter')
    const before = receivedBoundary(query.receivedBefore, 'receivedBefore')
    const parseField = (raw: string | null | undefined, field: string) => {
      const parsed = raw?.trim() ? parseSearchTerms(raw) : []
      if (!parsed) throw new MailxClientError({ code: 'validation', message: '搜索词过多或过长。', field })
      return parsed
    }
    const searchPlan = {
      any: parseField(query.text, 'text'),
      from: parseField(query.fromQuery, 'fromQuery'),
      to: parseField(query.toQuery, 'toQuery'),
      subject: parseField(query.subjectQuery, 'subjectQuery'),
      body: parseField(query.bodyQuery, 'bodyQuery'),
      attachment: parseField(query.attachmentQuery, 'attachmentQuery'),
    }
    const totalSearchTerms = searchPlan.any.length + searchPlan.from.length + searchPlan.to.length
      + searchPlan.subject.length + searchPlan.body.length + searchPlan.attachment.length
    if (totalSearchTerms > 32) {
      throw new MailxClientError({ code: 'validation', message: '搜索词过多或过长。', field: 'text' })
    }
    const hasSearchTerms = totalSearchTerms > 0
    const fromAddress = query.fromAddress == null ? null : senderAddress(query.fromAddress, 'fromAddress')
    const fromSenderName = normalizeSenderNameKey(query.fromSenderName, 'fromSenderName')?.key ?? null
    if (fromSenderName != null && fromAddress == null) {
      throw new MailxClientError({ code: 'validation', message: '', field: 'fromSenderName' })
    }
    const trimSubject = (subject: string) => subject.replace(/^ +| +$/g, '')
    const exactSubject = query.exactSubject == null ? null : trimSubject(query.exactSubject)
    // eslint-disable-next-line no-control-regex
    if (exactSubject != null && (fromAddress == null || !exactSubject.trim() || Array.from(exactSubject).length > 998 || /[\u0000-\u001f\u007f-\u009f]/.test(exactSubject))) {
      throw new MailxClientError({ code: 'validation', message: '', field: 'exactSubject' })
    }
    const correspondentSet = query.correspondentAddresses?.length
      ? new Set(query.correspondentAddresses.map((addr) => senderAddress(addr, 'correspondentAddresses')))
      : null
    if (correspondentSet && (fromAddress != null || fromSenderName != null)) {
      throw new MailxClientError({ code: 'validation', message: '', field: 'correspondentAddresses' })
    }
    if (query.serverArchive && (query.folderId != null || query.folderRole != null)) {
      throw new MailxClientError({ code: 'validation', message: '', field: 'serverArchive' })
    }
    const archiveScope = query.archive ?? (hasSearchTerms ? 'include' : 'exclude')
    const snoozeScope = query.snooze ?? (hasSearchTerms ? 'include' : 'exclude')
    const setAsideScope = query.setAside ?? (hasSearchTerms ? 'include' : 'exclude')
    const scopedJunkOrTrash = query.folderRole === 'junk' || query.folderRole === 'trash'
      || Boolean(query.folderId && folders.some((folder) => folder.id === query.folderId && (folder.role === 'junk' || folder.role === 'trash')))
    const blockedScope = query.blocked ?? (scopedJunkOrTrash ? 'include' : 'exclude')
    const inScope = query.reminderFilter
      ? emails.filter((email) => {
          const s = email.summary
          if (query.accountIds && !query.accountIds.includes(s.accountId)) return false
          if (query.unread != null && s.isRead === query.unread) return false
          if (query.starred != null && s.isStarred !== query.starred) return false
          if (query.priority != null && isPrioritySummary(s) !== query.priority) return false
          if (query.hasAttachment != null && s.hasAttachment !== query.hasAttachment) return false
          if (query.tagId != null && !emailTagSets.get(s.id)?.has(query.tagId)) return false
          if (query.tagIds?.length && !query.tagIds.every((tid) => emailTagSets.get(s.id)?.has(tid))) return false
          const isDueSnooze = Boolean(s.snoozePending)
          const isUpcomingSnooze = Boolean(s.snoozedUntil)
          const isDueWatch = Boolean(s.watchReplyPending)
          const isUpcomingWatch = Boolean(s.watchReplyUntil)
          switch (query.reminderFilter) {
            case 'due': return isDueSnooze || isDueWatch
            case 'snoozed': return isUpcomingSnooze
            case 'watching': return isUpcomingWatch
            case 'all': return isDueSnooze || isUpcomingSnooze || isDueWatch || isUpcomingWatch
            default: return false
          }
        })
      : emails.filter((email) => {
          const overdueResurface = Boolean(
            query.includeOverdueWatches
            && query.folderRole === 'inbox'
            && email.summary.watchReplyPending
            && (!query.accountIds || query.accountIds.includes(email.summary.accountId))
            && query.unread !== true
            && query.starred !== true
            && query.priority !== true
            && !hasSearchTerms
            && fromAddress == null
            && !correspondentSet,
          )
          if (overdueResurface) return true
          return (
            (after === null || Date.parse(email.summary.receivedAt) >= after) &&
            (before === null || Date.parse(email.summary.receivedAt) < before) &&
            (!query.accountIds || query.accountIds.includes(email.summary.accountId)) &&
            (!query.folderId || email.summary.folderId === query.folderId) &&
            (!query.folderRole || folders.some((folder) => folder.id === email.summary.folderId && folder.role === query.folderRole)) &&
            (!query.serverArchive || (!email.summary.localOnly && folders.some((folder) =>
              folder.id === email.summary.folderId
              && folder.origin === 'remote'
              && folder.selectable
              && Boolean(folder.serverArchiveTarget || folder.role === 'archive'),
            ))) &&
            !(query.excludeFolderRoles ?? []).some((role) => folders.some((folder) => folder.id === email.summary.folderId && folder.role === role)) &&
            // Like the core: archived mail only shows in the archived views and in searches.
            (archiveScope === 'include' || (archiveScope === 'only') === email.summary.archived) &&
            // Like the core: snoozed mail only shows in the snoozed view and in searches.
            (snoozeScope === 'include' || (snoozeScope === 'only') === Boolean(email.summary.snoozedUntil)) &&
            // Like the core: set-aside mail only shows in the set-aside view and in searches.
            (setAsideScope === 'include' || (setAsideScope === 'only') === Boolean(email.summary.setAside)) &&
            (query.unread == null || email.summary.isRead === !query.unread || (query.keepIds ?? []).includes(email.summary.id)) &&
            (query.starred == null || email.summary.isStarred === query.starred) &&
            (query.priority == null || isPrioritySummary(email.summary) === query.priority) &&
            (query.category == null || effectiveCategoryOf(email.summary) === query.category) &&
            (query.tagId == null || Boolean(emailTagSets.get(email.summary.id)?.has(query.tagId))) &&
            (!query.tagIds?.length || query.tagIds.every((tid) => Boolean(emailTagSets.get(email.summary.id)?.has(tid)))) &&
            (blockedScope === 'include' || (blockedScope === 'only' ? isBlockedSummary(email.summary) : !isBlockedSummary(email.summary))) &&
            (query.hasAttachment == null || email.summary.hasAttachment === query.hasAttachment) &&
            // A local Sent copy's sender is the account's own address.
            (fromAddress == null || (email.summary.localOnly
              ? accounts.find((account) => account.id === email.summary.accountId)?.emailAddress.toLowerCase() === fromAddress
              : email.summary.from.address.toLowerCase() === fromAddress)) &&
            (fromSenderName == null || (normalizeSenderNameKey(email.summary.from.name)?.key ?? '') === fromSenderName) &&
            (exactSubject == null || trimSubject(email.summary.subject) === exactSubject) &&
            (!correspondentSet || (() => {
              if (!email.summary.localOnly && correspondentSet.has(email.summary.from.address.toLowerCase())) return true
              const isSent = email.summary.localOnly
                || folders.some((folder) => folder.id === email.summary.folderId && folder.role === 'sent')
                || ownAddresses().has(email.summary.from.address.toLowerCase())
              if (!isSent) return false
              return email.to.some((r) => correspondentSet.has(r.address.toLowerCase()))
                || email.cc.some((r) => correspondentSet.has(r.address.toLowerCase()))
                || email.summary.to.addresses.some((r) => correspondentSet.has(r.address.toLowerCase()))
            })())
          )
        })
    const effectiveSortAt = (email: EmailSummary) => {
      let best = email.receivedAt
      if (email.snoozeAwakenedAt && email.snoozeAwakenedAt > best) best = email.snoozeAwakenedAt
      if (email.watchReplyOverdueAt && email.watchReplyOverdueAt > best) best = email.watchReplyOverdueAt
      return best
    }
    const sortRows = (a: EmailSummary, b: EmailSummary) => {
      if (query.reminderFilter) {
        const aDue = Boolean(a.snoozePending || a.watchReplyPending)
        const bDue = Boolean(b.snoozePending || b.watchReplyPending)
        if (aDue !== bDue) return aDue ? -1 : 1
        const aTs = aDue ? (a.snoozeAwakenedAt ?? a.watchReplyOverdueAt ?? a.receivedAt) : (a.snoozedUntil ?? a.watchReplyUntil ?? a.receivedAt)
        const bTs = bDue ? (b.snoozeAwakenedAt ?? b.watchReplyOverdueAt ?? b.receivedAt) : (b.snoozedUntil ?? b.watchReplyUntil ?? b.receivedAt)
        return aDue
          ? (bTs.localeCompare(aTs) || b.id.localeCompare(a.id))
          : (aTs.localeCompare(bTs) || a.id.localeCompare(b.id))
      }
      if (snoozeScope === 'only') {
        return (a.snoozedUntil ?? '').localeCompare(b.snoozedUntil ?? '') || a.id.localeCompare(b.id)
      }
      return effectiveSortAt(b).localeCompare(effectiveSortAt(a)) || b.id.localeCompare(a.id)
    }
    const matched = inScope
      .flatMap((email) => {
        const enriched = summaryWithRules(email.summary)
        if (!hasSearchTerms) return [{ ...enriched, matchSnippet: null }]
        const { matched, snippet } = matchEmailStructured(email, searchPlan)
        return matched ? [{ ...enriched, matchSnippet: snippet }] : []
      })
      .sort(sortRows)
    const now = Date.now()
    const focused = Boolean(
      query.focusedInbox
      && query.category == null
      && !hasSearchTerms
      && query.hasAttachment == null
      && after === null
      && before === null
      && (fromAddress == null || exactSubject != null)
      && query.priority == null
      && archiveScope === 'exclude'
      && snoozeScope === 'exclude'
      && setAsideScope === 'exclude'
      && blockedScope === 'exclude',
    )
    const mainRows = focused ? matched.filter((email) => isInMainListSummary(email, now)) : matched
    const foldedRows = focused ? matched.filter((email) => !isInMainListSummary(email, now)) : []
    // Never in a text search, single-sender view, Snoozed due-order view, Set aside view, or Blocked view.
    const grouping = query.groupSenders && !hasSearchTerms && fromAddress == null && snoozeScope !== 'only' && setAsideScope !== 'only' && blockedScope !== 'only'
    const autoGrouping = grouping && Boolean(query.autoGroupSenders)
    const groupFor = (email: EmailSummary) => {
      if (!grouping) return null
      const rule = matchingContactRule(email)
      if (rule) {
        const subject = rule.groupBySubject ? trimSubject(email.subject) : null
        // Invalid exact-subject values must remain individual: a group could not be opened.
        // eslint-disable-next-line no-control-regex
        if (subject != null && (!subject.trim() || Array.from(subject).length > 998 || /[\u0000-\u001f\u007f-\u009f]/.test(subject))) return null
        return { rule, implicit: false, subject, key: JSON.stringify([rule.address, rule.senderNameKey, subject]) }
      }
      if (!autoGrouping || email.localOnly) return null
      const addr = email.from.address.trim().toLowerCase()
      if (!addr || addressHasAnyContactRule(addr)) return null
      return {
        rule: {
          address: addr,
          senderNameKey: '',
          senderName: null,
          customName: null,
          groupBySubject: false,
          exempt: false,
          createdAt: '',
        },
        implicit: true,
        subject: null,
        key: JSON.stringify([addr, '', null]),
      }
    }
    const groups = new Map<string, { total: number; unread: number }>()
    for (const email of mainRows) {
      const group = groupFor(email)
      if (!group) continue
      const { key } = group
      const counts = groups.get(key) ?? { total: 0, unread: 0 }
      counts.total += 1
      if (!email.isRead) counts.unread += 1
      groups.set(key, counts)
    }
    const collapsedGroupFor = (email: EmailSummary) => {
      const group = groupFor(email)
      if (!group) return null
      const needsMultiple = group.implicit || group.subject != null
      return !needsMultiple || groups.get(group.key)!.total > 1 ? group : null
    }
    const shown = new Set<string>()
    const regularItems = mainRows.filter((email) => {
      const group = collapsedGroupFor(email)
      if (!group) return true
      const { key } = group
      if (shown.has(key)) return false
      shown.add(key)
      return true
    }).map((email) => {
      const group = collapsedGroupFor(email)
      if (!group) return email
      const { key, rule, subject } = group
      const fromName = email.from.name?.trim() || null
      const multiSender = rule.senderNameKey === '' && !rule.customName && addressDistinctSenders(rule.address).length >= 2
      const displayName = rule.customName
        ?? (rule.senderName ? (fromName ?? rule.senderName) : multiSender ? rule.address : (fromName ?? rule.address))
      return {
        ...email,
        senderGroup: {
          address: rule.address,
          ...(rule.senderName ? { senderName: rule.senderName } : {}),
          displayName,
          ...(rule.customName ? { customName: rule.customName } : {}),
          ...(subject != null ? { subject } : {}),
          ...groups.get(key)!,
        },
      }
    })
    const categoryItems: EmailSummary[] = []
    if (focused && exactSubject == null && foldedRows.length > 0) {
      const foldedDefs = [...mailCategories]
        .filter((c) => c.enabled && c.foldInFocused)
        .sort((a, b) => a.sortOrder - b.sortOrder)
      for (const def of foldedDefs) {
        const cat = def.id
        const bucket = foldedRows.filter((email) => effectiveCategoryOf(email) === cat)
        if (bucket.length === 0) continue
        const latest = bucket[0]
        const senders: string[] = []
        const seenSenders = new Set<string>()
        for (const item of bucket) {
          const addr = item.from.address.trim().toLowerCase()
          if (seenSenders.has(addr)) continue
          seenSenders.add(addr)
          senders.push(item.from.name?.trim() || item.from.address)
          if (senders.length >= 3) break
        }
        const group: CategoryGroup = {
          category: cat,
          total: bucket.length,
          unread: bucket.filter((item) => !item.isRead).length,
          senders,
        }
        categoryItems.push({ ...latest, categoryGroup: group, senderGroup: null })
      }
    }
    const items = [...regularItems, ...categoryItems].sort(sortRows)
    return { inScope, items, individual: mainRows.filter((email) => !collapsedGroupFor(email)) }
  }

  const openPgp = createMockOpenPgp(() => [
    ...accounts.filter((account) => account.emailAddress).map((account) => account.emailAddress),
    ...aliases.filter((alias) => !alias.isWildcard).map((alias) => alias.address),
  ])

  const client: MailxClient = {
    available: true,
    getStartupStatus: async () => ({ state: 'ready', revision: 1 }),
    retryStartup: async () => ({ state: 'ready', revision: 1 }),
    listAccounts: async () => structuredClone(accounts),
    async getAccount(accountId) {
      const account = accounts.find((row) => row.id === accountId)
      if (!account) throw notFound()
      return structuredClone(account)
    },
    async discoverEwsSettings() { return { status: 'notFound' as const, endpoint: null, source: null, targetGrant: null } },
    async verifyAccountConnection(accountId, expectedRevision, signal) {
      if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
      const account = accounts.find((row) => row.id === accountId)
      if (!account) throw notFound()
      if (account.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '配置已被修改，请重新加载后重试。', field: null })
      if (account.authentication.kind === 'local') {
        throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      }
      if (account.authentication.kind === 'ewsNtlm') {
        const unused = { status: 'failed' as const, stage: 'configuration' as const, code: 'unsupported' as const }
        return { accountId, revision: account.revision, imap: unused, smtp: unused, ews: verifyCredential(account.authentication.credential.passwordConfigured, account.authentication.credential.trust) }
      }
      if ('backend' in account && account.backend === 'graph' && account.authentication.kind === 'oauth2') {
        const unused = { status: 'failed' as const, stage: 'configuration' as const, code: 'unsupported' as const }
        return { accountId, revision: account.revision, imap: unused, smtp: unused, graph: verifyCredential(account.authentication.imap.credentialConfigured, account.authentication.imap.trust) }
      }
      if (account.authentication.kind === 'pop3') {
        // POP3 is checked on its receive endpoint; without an outgoing server
        // there is no SMTP result to report.
        const unused = { status: 'failed' as const, stage: 'configuration' as const, code: 'unsupported' as const }
        return {
          accountId, revision: account.revision,
          imap: verifyCredential(account.authentication.pop3.credentialConfigured, account.authentication.pop3.trust),
          smtp: account.authentication.smtp
            ? verifyCredential(account.authentication.smtp.credentialConfigured, account.authentication.smtp.trust)
            : unused,
        }
      }
      return { accountId, revision: account.revision, imap: verifyCredential((account.authentication.kind === 'password' ? account.authentication.imap.passwordConfigured : account.authentication.imap.credentialConfigured), account.authentication.imap.trust), smtp: verifyCredential((account.authentication.kind === 'password' ? account.authentication.smtp.passwordConfigured : account.authentication.smtp.credentialConfigured), account.authentication.smtp.trust) }
    },
    async verifyDraftConnection(connection, signal) {
      if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
      const authentication = connection.authentication
      if (authentication.kind !== 'password') throw new MailxClientError({ code: 'unsupported', message: '', field: 'authentication' })
      const secrets: [import('@/generated/accounts').SecretUpdate, string][] = authentication.mode === 'shared'
        ? [[authentication.password, 'sharedPassword']]
        : authentication.mode === 'pop3'
          ? ([[authentication.password, 'pop3Password']] as [import('@/generated/accounts').SecretUpdate, string][])
            .concat(authentication.smtpPassword ? [[authentication.smtpPassword, 'smtpPassword']] : [])
          : [[authentication.imapPassword, 'imapPassword'], [authentication.smtpPassword, 'smtpPassword']]
      if (connection.route.kind === 'custom' && connection.route.authentication) secrets.push([connection.route.authentication.password, 'proxyPassword'])
      for (const [secret, field] of secrets) {
        if (secret.action !== 'replace' || !secret.value) throw new MailxClientError({ code: 'validation', message: '', field })
      }
      const verified = { status: 'verified' as const, stage: 'complete' as const, code: null }
      return { verificationId: randomUuid(), imap: { ...verified }, smtp: { ...verified }, ...('ews' in connection ? { ews: { ...verified } } : {}) }
    },
    async openProviderHelp(providerId) {
      const url = PROVIDER_HELP_URLS.get(providerId)
      if (!url) throw new MailxClientError({ code: 'validation', message: '配置参数无效。', field: 'providerId' })
      window.open(url, '_blank', 'noopener,noreferrer')
    },
    async createAccount({ config }) {
      const account = accountFromConfig(randomUuid(), 1, config)
      accounts.push(account)
      folders.push(...buildFolders(account.id, emails, dataset.customFolders))
      return structuredClone(account)
    },
    async beginOAuthAccount({ providerId, route, customClient, cloud, clientId: rawChinaClientId, tenant: rawChinaTenant }) {
      if (!OAUTH_PROVIDER_IDS.includes(providerId)) throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      if (providerId === 'gmail') {
        if (cloud === 'china21Vianet') throw new MailxClientError({ code: 'validation', message: '', field: 'cloud' })
        const clientId = customClient?.clientId.trim() ?? ''
        const clientSecret = customClient?.clientSecret.trim() ?? ''
        if (!clientId || !/\.apps\.googleusercontent\.com$/i.test(clientId)) {
          throw new MailxClientError({ code: 'validation', message: '', field: 'customClient.clientId' })
        }
        if (!clientSecret) {
          throw new MailxClientError({ code: 'validation', message: '', field: 'customClient.clientSecret' })
        }
        return oauthSessions.begin({ kind: 'create', providerId, route, customClientId: clientId, hint: mockSignInAddress(providerId), mailbox: null, attempts: 0 })
      }
      if (customClient) throw new MailxClientError({ code: 'validation', message: '', field: 'customClient' })
      if (cloud === 'china21Vianet') {
        if (providerId !== 'microsoft-work') throw new MailxClientError({ code: 'validation', message: '', field: 'cloud' })
        const trimmedClientId = rawChinaClientId?.trim().toLowerCase() ?? ''
        if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(trimmedClientId)) {
          throw new MailxClientError({ code: 'validation', message: '', field: 'clientId' })
        }
        const authority = rawChinaTenant?.trim().toLowerCase() || 'organizations'
        if (authority === 'common' || authority === 'consumers') {
          throw new MailxClientError({ code: 'validation', message: '', field: 'tenant' })
        }
        return oauthSessions.begin({
          kind: 'create',
          providerId,
          cloud: 'china21Vianet',
          authority,
          route,
          customClientId: trimmedClientId,
          hint: mockSignInAddress(providerId),
          mailbox: null,
          attempts: 0,
        })
      }
      return oauthSessions.begin({ kind: 'create', providerId, route, hint: mockSignInAddress(providerId), mailbox: null, attempts: 0 })
    },
    async reauthorizeOAuthAccount({ providerId, accountId, expectedRevision, customClient, clientId: chinaClientId }) {
      const account = accounts.find((row) => row.id === accountId)
      if (!account) throw notFound()
      if (account.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '', field: null })
      return oauthSessions.begin({
        kind: 'reauthorize',
        providerId,
        accountId,
        customClientId: customClient?.clientId.trim() ?? chinaClientId?.trim().toLowerCase(),
      })
    },
    async finishOAuthAccount(sessionId) {
      const session = await oauthSessions.wait(sessionId, 'create')
      if (session.hint.startsWith('denied')) {
        oauthSessions.cancel(sessionId)
        throw new MailxClientError({ code: 'oauthAuthorizationDenied', message: '', field: null })
      }
      // Like the host: the sign-in's address is tried first, and a refused or
      // missing one leaves the address to the user.
      if (session.hint.startsWith('alias') || session.hint.startsWith('refused')) return { kind: 'needsMailbox', suggestion: session.hint }
      session.mailbox = session.hint
      return { kind: 'verified', emailAddress: session.hint }
    },
    async confirmOAuthMailbox({ sessionId, emailAddress }) {
      const session = oauthSessions.signedIn(sessionId)
      if (session.mailbox !== null) throw new MailxClientError({ code: 'oauthInvalidResponse', message: '', field: null })
      const typed = emailAddress.trim()
      session.attempts += 1
      if (!/^[^\s@]+@[^\s@]+$/.test(typed) || typed.toLowerCase().startsWith('refused')) {
        if (session.attempts >= MOCK_MAILBOX_ATTEMPTS) oauthSessions.cancel(sessionId)
        throw new MailxClientError({ code: 'oauthMailboxRefused', message: '', field: null })
      }
      session.mailbox = typed
      return { kind: 'verified', emailAddress: typed } satisfies OAuthSignInResult
    },
    async createOAuthAccount({ sessionId, profile }) {
      const session = oauthSessions.signedIn(sessionId)
      if (session.mailbox === null) throw new MailxClientError({ code: 'oauthMailboxRefused', message: '', field: null })
      const displayName = profile.displayName.trim()
      if (!displayName) throw new MailxClientError({ code: 'validation', message: '', field: 'displayName' })
      const account = oauthAccountFromSession(randomUuid(), session, { ...profile, displayName })
      accounts.push(account)
      folders.push(...buildFolders(account.id, emails, dataset.customFolders))
      oauthSessions.cancel(sessionId)
      return structuredClone(account)
    },
    async finishOAuthReauthorization(sessionId) {
      const session = await oauthSessions.wait(sessionId, 'reauthorize')
      const index = accounts.findIndex((row) => row.id === session.accountId)
      if (index < 0) throw notFound()
      const current = accounts[index]
      if (current.authentication.kind !== 'oauth2') throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      accounts[index] = {
        ...current,
        revision: current.revision + 1,
        authentication: {
          ...current.authentication,
          configuration: {
            ...current.authentication.configuration,
            ...(session.customClientId ? { customClientId: session.customClientId } : {}),
          },
          state: 'connected',
          imap: { ...current.authentication.imap, credentialConfigured: true },
          smtp: { ...current.authentication.smtp, credentialConfigured: true },
        },
        updatedAt: new Date().toISOString(),
      }
      oauthSessions.cancel(sessionId)
      return structuredClone(accounts[index])
    },
    async cancelOAuthAccount(sessionId) { oauthSessions.cancel(sessionId) },
    async verifyOAuthTokenAccount({ providerId, cloud, emailAddress, clientId, refreshToken, protocol = 'auto', tenant, route }) {
      if (providerId !== 'microsoft-personal' && providerId !== 'microsoft-work') {
        throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      }
      if (cloud === 'china21Vianet' && providerId !== 'microsoft-work') {
        throw new MailxClientError({ code: 'validation', message: '', field: 'cloud' })
      }
      const trimmedEmail = emailAddress.trim()
      if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(trimmedEmail)) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'emailAddress' })
      }
      const trimmedClientId = clientId.trim().toLowerCase()
      if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(trimmedClientId)) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'clientId' })
      }
      if (!refreshToken.trim()) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'refreshToken' })
      }
      const authority = tenant?.trim().toLowerCase() || (providerId === 'microsoft-personal' ? 'consumers' : 'organizations')
      if (cloud === 'china21Vianet' && (authority === 'common' || authority === 'consumers')) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'tenant' })
      }
      const resolvedProtocol = protocol === 'imapSmtp' ? 'imapSmtp' : 'graph'
      const handle = oauthSessions.begin({
        kind: 'create',
        providerId,
        cloud,
        authority,
        route,
        customClientId: trimmedClientId,
        hint: trimmedEmail,
        mailbox: trimmedEmail,
        attempts: 0,
        importedToken: { protocol: resolvedProtocol, canWrite: true, canSend: true },
      })
      return {
        sessionId: handle.sessionId,
        emailAddress: trimmedEmail,
        providerId,
        protocol: resolvedProtocol,
        canWrite: true,
        canSend: true,
      }
    },
    async createOAuthTokenAccount({ providerId, cloud, emailAddress, clientId, refreshToken, protocol = 'auto', tenant, route, profile }) {
      if (providerId !== 'microsoft-personal' && providerId !== 'microsoft-work') {
        throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      }
      if (cloud === 'china21Vianet' && providerId !== 'microsoft-work') {
        throw new MailxClientError({ code: 'validation', message: '', field: 'cloud' })
      }
      const trimmedEmail = emailAddress.trim()
      if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(trimmedEmail)) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'emailAddress' })
      }
      const trimmedClientId = clientId.trim().toLowerCase()
      if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(trimmedClientId)) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'clientId' })
      }
      if (!refreshToken.trim()) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'refreshToken' })
      }
      const authority = tenant?.trim().toLowerCase() || (providerId === 'microsoft-personal' ? 'consumers' : 'organizations')
      if (cloud === 'china21Vianet' && (authority === 'common' || authority === 'consumers')) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'tenant' })
      }
      const resolvedProtocol = protocol === 'imapSmtp' ? 'imapSmtp' : 'graph'
      const session: CreateSession = {
        kind: 'create',
        providerId,
        cloud,
        authority,
        route,
        customClientId: trimmedClientId,
        hint: trimmedEmail,
        mailbox: trimmedEmail,
        attempts: 0,
        importedToken: { protocol: resolvedProtocol, canWrite: true, canSend: true },
      }
      const displayName = profile.displayName.trim() || trimmedEmail
      const account = oauthAccountFromSession(randomUuid(), session, { ...profile, displayName })
      accounts.push(account)
      folders.push(...buildFolders(account.id, emails, dataset.customFolders))
      return { account: structuredClone(account), protocol: resolvedProtocol, canWrite: true, canSend: true }
    },
    async reauthorizeOAuthTokenAccount({ accountId, expectedRevision, clientId, refreshToken }) {
      const index = accounts.findIndex((row) => row.id === accountId)
      if (index < 0) throw notFound()
      const current = accounts[index]
      if (current.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '', field: null })
      if (current.authentication.kind !== 'oauth2' || current.authentication.configuration.reauthorization !== 'importedToken') {
        throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      }
      const trimmedClientId = clientId.trim().toLowerCase()
      if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(trimmedClientId)) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'clientId' })
      }
      if (!refreshToken.trim()) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'refreshToken' })
      }
      const protocol = 'backend' in current && current.backend === 'graph' ? 'graph' : 'imapSmtp'
      accounts[index] = {
        ...current,
        revision: current.revision + 1,
        authentication: {
          ...current.authentication,
          configuration: {
            ...current.authentication.configuration,
            customClientId: trimmedClientId,
            reauthorization: 'importedToken',
            canSend: true,
            canWrite: true,
          },
          state: 'connected',
          imap: { ...current.authentication.imap, credentialConfigured: true },
          smtp: { ...current.authentication.smtp, credentialConfigured: true },
        },
        updatedAt: new Date().toISOString(),
      }
      return { account: structuredClone(accounts[index]), protocol, canWrite: true, canSend: true }
    },
    async updateConnection({ accountId, expectedRevision, connection }) {
      const index = accounts.findIndex((row) => row.id === accountId)
      if (index < 0) throw notFound()
      const current = accounts[index]
      if (current.revision !== expectedRevision) {
        throw new MailxClientError({ code: 'conflict', message: '配置已被修改，请重新加载后重试。', field: null })
      }
      const config = { ...connection, displayName: current.displayName, color: current.color, senderName: current.senderName, useProviderIcon: current.useProviderIcon, syncWindow: current.syncWindow, syncInterval: current.syncInterval ?? null, offlineWindow: current.offlineWindow ?? null }
      accounts[index] = { ...accountFromConfig(accountId, expectedRevision + 1, config), createdAt: current.createdAt }
      return structuredClone(accounts[index])
    },
    async updateProfile({ accountId, profile }) {
      const index = accounts.findIndex((row) => row.id === accountId)
      if (index < 0) throw notFound()
      const displayName = profile.displayName.trim()
      if (!displayName) throw new MailxClientError({ code: 'validation', message: '请填写账号名称。', field: 'displayName' })
      accounts[index] = { ...accounts[index], displayName, color: profile.color?.toLowerCase() || null, senderName: profile.senderName?.trim() || null, useProviderIcon: profile.useProviderIcon ?? true, syncWindow: profile.syncWindow ?? null, syncInterval: profile.syncInterval ?? null, offlineWindow: profile.offlineWindow ?? null, updatedAt: new Date().toISOString() }
      return structuredClone(accounts[index])
    },
    async setAccountIcon({ accountId, icon }) {
      const index = accounts.findIndex((row) => row.id === accountId)
      if (index < 0) throw notFound()
      let nextIcon: AccountIcon | undefined
      if (!icon) {
        nextIcon = undefined
        accountCustomIcons.delete(accountId)
      } else if (icon.kind === 'preset') {
        nextIcon = { kind: 'preset', id: icon.id }
        accountCustomIcons.delete(accountId)
      } else if (icon.kind === 'emoji') {
        const value = icon.value.trim()
        if (!value) throw new MailxClientError({ code: 'validation', message: '无效的表情图标。', field: 'icon' })
        nextIcon = { kind: 'emoji', value }
        accountCustomIcons.delete(accountId)
      } else if (icon.kind === 'upload') {
        const data = icon.dataBase64.trim()
        if (!data) throw new MailxClientError({ code: 'validation', message: '无效的图片数据。', field: 'icon' })
        const hash = `mock-${randomUuid().replace(/-/g, '')}`
        const mimeType = data.startsWith('PHN2Zy') || data.startsWith('PD94bWw') ? 'image/svg+xml' : 'image/png'
        accountCustomIcons.set(accountId, { hash, mimeType, data })
        nextIcon = { kind: 'custom', hash, mimeType }
      }
      const next = { ...accounts[index], updatedAt: new Date().toISOString() }
      if (nextIcon) next.icon = nextIcon
      else delete next.icon
      accounts[index] = next
      return structuredClone(accounts[index])
    },
    async getAccountIcon(accountId) {
      return structuredClone(accountCustomIcons.get(accountId) ?? null)
    },
    async updateAccountRoute({ accountId, expectedRevision, route }) {
      const index = accounts.findIndex((row) => row.id === accountId)
      if (index < 0) throw notFound()
      const current = accounts[index]
      if (current.authentication.kind === 'local') {
        throw new MailxClientError({ code: 'unsupported', message: '', field: null })
      }
      if (current.revision !== expectedRevision) {
        throw new MailxClientError({ code: 'conflict', message: '配置已被修改，请重新加载后重试。', field: null })
      }
      const nextRoute: Account['route'] = route.kind === 'custom'
        ? {
          kind: 'custom',
          proxyKind: route.proxyKind,
          host: route.host.trim().toLowerCase(),
          port: route.port,
          dns: route.dns,
          imageProxyDns: Boolean(route.imageProxyDns && route.confirmImageProxyDns),
          authentication: route.authentication
            ? { username: route.authentication.username, passwordConfigured: true, trust: 'trusted' }
            : null,
        }
        : { kind: route.kind }
      accounts[index] = {
        ...current,
        revision: current.revision + 1,
        route: nextRoute,
        routeRevision: current.routeRevision + 1,
        defaultRouteRevision: nextRoute.kind === 'inherit' ? defaultRouteRevision : null,
        updatedAt: new Date().toISOString(),
      }
      return structuredClone(accounts[index])
    },
    async removeAccount({ accountId, expectedRevision }) {
      const receipt = removals.get(accountId)
      if (receipt) {
        if (receipt.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '', field: null })
        removalListeners.forEach((listener) => listener(clone(receipt.result)))
        return clone(receipt.result)
      }
      const index = accounts.findIndex((account) => account.id === accountId)
      if (index < 0) throw notFound()
      if (accounts[index].revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '', field: null })
      // Check before changing any account data, just like the core transaction.
      outbox.removeAccount(accountId)
      const draftIds = [...drafts.values()].filter((draft) => draft.accountId === accountId).map((draft) => draft.id)
      accounts.splice(index, 1)
      primarySettings.delete(accountId)
      dismissedSuggestions.delete(accountId)
      const canonicalRemoved = accountId.toLowerCase()
      const removedToken = `account:${canonicalRemoved}`
      let prefsChanged = false
      const nextProfiles = settings.settings.profiles.profiles.map((profile) => {
        const filtered = profile.accountIds.filter((id) => id.toLowerCase() !== canonicalRemoved)
        const nextSender = profile.defaultSenderAccountId?.toLowerCase() === canonicalRemoved
          ? null
          : profile.defaultSenderAccountId
        if (filtered.length !== profile.accountIds.length || nextSender !== profile.defaultSenderAccountId) {
          prefsChanged = true
          return { ...profile, accountIds: filtered, defaultSenderAccountId: nextSender }
        }
        return profile
      })
      const nextOrder = settings.settings.layout.accountOrder.filter((id) => id.toLowerCase() !== canonicalRemoved)
      if (nextOrder.length !== settings.settings.layout.accountOrder.length) prefsChanged = true
      const nextGroups = (settings.settings.layout.accountGroups ?? []).map((group) => {
        const filtered = group.accountIds.filter((id) => id.toLowerCase() !== canonicalRemoved)
        if (filtered.length !== group.accountIds.length) {
          prefsChanged = true
          return { ...group, accountIds: filtered }
        }
        return group
      })
      const nextTreeOrder = (settings.settings.layout.accountTreeOrder ?? []).filter((token) => token.toLowerCase() !== removedToken)
      if (nextTreeOrder.length !== (settings.settings.layout.accountTreeOrder ?? []).length) prefsChanged = true
      if (prefsChanged) {
        settings = {
          ...settings,
          revision: settings.revision + 1,
          settings: {
            ...settings.settings,
            profiles: { ...settings.settings.profiles, profiles: nextProfiles },
            layout: {
              ...settings.settings.layout,
              accountOrder: nextOrder,
              accountGroups: nextGroups,
              accountTreeOrder: nextTreeOrder,
            },
          },
        }
        try { localStorage.setItem('mailx.mock.settings', JSON.stringify(settings)) } catch { /* Optional preview cache. */ }
        window.dispatchEvent(new CustomEvent('mailx:mock-settings', { detail: settings.revision }))
      }
      for (let i = aliases.length - 1; i >= 0; i--) if (aliases[i].accountId === accountId) aliases.splice(i, 1)
      for (let i = folders.length - 1; i >= 0; i--) if (folders[i].accountId === accountId) folders.splice(i, 1)
      for (let i = emails.length - 1; i >= 0; i--) if (emails[i].summary.accountId === accountId) emails.splice(i, 1)
      for (const draftId of draftIds) {
        drafts.delete(draftId)
        removedDrafts.add(draftId)
        lockedDrafts.delete(draftId)
      }
      const result = { accountId, draftIds, credentialsPending: false }
      removals.set(accountId, { revision: expectedRevision, result })
      removalListeners.forEach((listener) => listener(clone(result)))
      for (const draftId of draftIds) announceDraft({ accountId, draftId, change: 'deleted' })
      return clone(result)
    },
    onAccountRemoved(listener) { removalListeners.add(listener); return () => { removalListeners.delete(listener) } },
    listFolders: async (accountId) => structuredClone(folders.filter((folder) => folder.accountId === accountId)),
    async createFolder(accountId, name, parentId = null) {
      const account = accounts.find((row) => row.id === accountId)
      if (!account) throw notFound()
      if (account.authentication.kind === 'local') {
        return this.createLocalFolder(name, parentId)
      }
      if ('pop3' in account) {
        throw new MailxClientError({ code: 'unsupported', message: 'POP3 账号不支持创建服务器文件夹。', field: null })
      }
      const clean = cleanLocalFolderName(name)
      if (parentId != null) {
        const parent = folders.find((row) => row.id === parentId && row.accountId === accountId && row.origin === 'remote')
        if (!parent) throw notFound()
        if (parent.noInferiors || parent.role === 'trash') {
          throw new MailxClientError({ code: 'unsupported', message: '无法在此文件夹下新建子文件夹。', field: null })
        }
      }
      const dup = folders.some((row) => row.accountId === accountId && row.origin === 'remote'
        && (row.parentId ?? null) === parentId && row.name.toLowerCase() === clean.toLowerCase())
      if (dup) {
        throw new MailxClientError({ code: 'folderAlreadyExists', message: '同一位置已有同名文件夹。', field: null })
      }
      const folder: Folder = {
        id: `remote-${randomUuid()}`, accountId, parentId, name: clean, role: 'other', origin: 'remote',
        selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
      }
      folders.push(folder)
      return structuredClone(folder)
    },
    async renameFolder(folderId, name) {
      const folder = folders.find((row) => row.id === folderId)
      if (!folder) throw notFound()
      if (folder.origin === 'local') return this.renameLocalFolder(folderId, name)
      const clean = cleanLocalFolderName(name)
      if (folder.role !== 'other' || folder.systemProtected) {
        throw new MailxClientError({ code: 'unsupported', message: '这个文件夹不能重命名。', field: null })
      }
      const dup = folders.some((row) => row.accountId === folder.accountId && row.origin === 'remote'
        && (row.parentId ?? null) === (folder.parentId ?? null) && row.id !== folder.id
        && row.name.toLowerCase() === clean.toLowerCase())
      if (dup) {
        throw new MailxClientError({ code: 'folderAlreadyExists', message: '同一位置已有同名文件夹。', field: null })
      }
      folder.name = clean
      return structuredClone(folder)
    },
    async deleteFolder(folderId, strategy) {
      const folder = folders.find((row) => row.id === folderId)
      if (!folder) throw notFound()
      if (folder.role !== 'other' || folder.systemProtected) {
        throw new MailxClientError({ code: 'unsupported', message: '这个文件夹不能删除。', field: null })
      }
      const subtree = new Set([folder.id])
      for (let changed = true; changed;) {
        changed = false
        for (const row of folders) {
          if (row.parentId && subtree.has(row.parentId) && !subtree.has(row.id)) {
            subtree.add(row.id)
            changed = true
          }
        }
      }
      const trash = strategy === 'moveToTrash'
        ? folders.find((row) => row.accountId === folder.accountId && row.role === 'trash' && row.origin === folder.origin && row.selectable)
        : undefined
      let movedMessages = 0
      if (strategy === 'moveToTrash' && trash) {
        const moved = emails.filter((email) => subtree.has(email.summary.folderId))
        for (const email of moved) email.summary.folderId = trash.id
        movedMessages = moved.length
        if (moved.length > 0) {
          trash.totalCount += moved.length
          trash.unreadCount += moved.filter((email) => !email.summary.isRead).length
        }
      } else if (strategy === 'permanent') {
        for (let i = emails.length - 1; i >= 0; i -= 1) {
          if (subtree.has(emails[i].summary.folderId)) emails.splice(i, 1)
        }
      }
      const deletedFolderIds = Array.from(subtree)
      for (const id of deletedFolderIds) {
        const index = folders.findIndex((row) => row.id === id)
        if (index >= 0) folders.splice(index, 1)
      }
      return { folderId, deletedFolderIds, movedMessages, trashFolderId: trash?.id ?? null }
    },
    async emptyFolder(folderId) {
      const folder = folders.find((row) => row.id === folderId)
      if (!folder) throw notFound()
      if (!folder.selectable || (folder.role !== 'trash' && folder.role !== 'junk')) {
        throw new MailxClientError({ code: 'unsupported', message: '此文件夹不支持清空。', field: null })
      }
      let deletedCount = 0
      for (let i = emails.length - 1; i >= 0; i -= 1) {
        if (emails[i].summary.folderId === folderId) {
          emails.splice(i, 1)
          deletedCount += 1
        }
      }
      folder.totalCount = 0
      folder.unreadCount = 0
      return { folderId, deletedCount }
    },
    async getFolderRoleOverrides(accountId) {
      const account = accounts.find((row) => row.id === accountId)
      if (!account) throw notFound()
      if ('pop3' in account || account.authentication.kind === 'local') {
        throw new MailxClientError({ code: 'unsupported', message: '此账号不支持特殊文件夹映射。', field: null })
      }
      return structuredClone(recomputeMockFolderRoles(accountId))
    },
    async setFolderRoleOverride(accountId, role, folderId = null) {
      const account = accounts.find((row) => row.id === accountId)
      if (!account) throw notFound()
      if ('pop3' in account || account.authentication.kind === 'local' || !overridableFolderRoles.includes(role)) {
        throw new MailxClientError({ code: 'unsupported', message: '无法更改此特殊文件夹映射。', field: null })
      }
      const current = folderRoleOverrides.get(accountId) ?? {}
      if (folderId != null) {
        const target = folders.find((row) => row.id === folderId && row.accountId === accountId && row.origin === 'remote')
        if (!target) throw notFound()
        const detected = detectedFolderRoles.get(target.id) ?? target.role
        if (
          !target.selectable
          || detected === 'inbox'
          || (target.parentId === null && target.name.toUpperCase() === 'INBOX')
          || target.onDemandSync
          || target.virtualSummary
          || target.systemProtected
        ) {
          throw new MailxClientError({ code: 'unsupported', message: '此文件夹不能作为特殊文件夹目标。', field: null })
        }
        for (const key of overridableFolderRoles) {
          if (current[key] === folderId && key !== role) delete current[key]
        }
        current[role] = folderId
      } else {
        delete current[role]
      }
      folderRoleOverrides.set(accountId, current)
      return structuredClone(recomputeMockFolderRoles(accountId))
    },
    async setFolderPreferences(patch) {
      const target = folders.find((row) => row.id === patch.folderId)
      if (!target) throw notFound()
      const account = accounts.find((row) => row.id === target.accountId)
      if (!account) throw notFound()
      if (patch.pinned === true) {
        if (!target.selectable) {
          throw new MailxClientError({ code: 'unsupported', message: '此文件夹不能置顶。', field: null })
        }
        if (target.pinnedPosition == null) {
          const maxPos = folders.reduce((max, row) => Math.max(max, row.pinnedPosition ?? -1), -1)
          target.pinnedPosition = maxPos + 1
        }
      } else if (patch.pinned === false) {
        delete target.pinnedPosition
        delete target.pinnedAlias
        const remaining = folders
          .filter((row) => row.selectable && row.pinnedPosition != null)
          .sort((a, b) => (a.pinnedPosition! - b.pinnedPosition!) || a.id.localeCompare(b.id))
        remaining.forEach((row, index) => { row.pinnedPosition = index })
      }
      if (patch.pinnedAlias !== undefined) {
        const trimmed = patch.pinnedAlias.trim()
        if (!trimmed) {
          delete target.pinnedAlias
        } else {
          if (trimmed.length > 120 || /\p{Cc}/u.test(trimmed)) {
            throw new MailxClientError({ code: 'validation', message: '文件夹名称无效。', field: 'folder.name' })
          }
          if (target.pinnedPosition == null) {
            throw new MailxClientError({ code: 'validation', message: '请先置顶文件夹。', field: 'folder.pinned' })
          }
          target.pinnedAlias = trimmed
        }
      }
      if (patch.hidden !== undefined) {
        if (patch.hidden) {
          if (target.role === 'inbox') {
            throw new MailxClientError({ code: 'unsupported', message: '无法隐藏收件箱。', field: null })
          }
          const subtree = new Set([target.id])
          for (let changed = true; changed;) {
            changed = false
            for (const row of folders) {
              if (row.accountId === target.accountId && row.parentId && subtree.has(row.parentId) && !subtree.has(row.id)) {
                subtree.add(row.id)
                changed = true
              }
            }
          }
          if (folders.some((row) => subtree.has(row.id) && row.role === 'inbox')) {
            throw new MailxClientError({ code: 'unsupported', message: '无法隐藏包含收件箱的文件夹。', field: null })
          }
          target.hidden = true
        } else {
          delete target.hidden
        }
      }
      if (patch.syncPaused !== undefined) {
        if (patch.syncPaused) {
          if (
            target.origin !== 'remote'
            || !target.selectable
            || target.role === 'inbox'
            || target.onDemandSync
            || 'pop3' in account
            || account.authentication.kind === 'local'
          ) {
            throw new MailxClientError({ code: 'unsupported', message: '此文件夹不支持暂停后台同步。', field: null })
          }
          target.syncPaused = true
        } else {
          delete target.syncPaused
        }
      }
      if (patch.keepOffline !== undefined) {
        if (patch.keepOffline) {
          if (
            target.origin !== 'remote'
            || !target.selectable
            || target.onDemandSync
            || 'pop3' in account
            || account.authentication.kind === 'local'
          ) {
            throw new MailxClientError({ code: 'unsupported', message: '此文件夹不支持离线保存。', field: null })
          }
          target.keepOffline = true
        } else {
          delete target.keepOffline
          offlineStatuses.delete(target.id)
        }
      }
      return structuredClone(target)
    },
    listFolderOfflineStatus: async () => structuredClone([...offlineStatuses.values()]),
    estimateFolderOffline: async (folderId) => offlineFolderEstimate(folderId),
    async downloadFolderOffline(folderId) {
      const estimate = offlineFolderEstimate(folderId)
      const folder = folders.find((row) => row.id === folderId)
      if (!folder) throw notFound()
      offlineStatuses.set(folderId, {
        folderId,
        accountId: folder.accountId,
        keepOffline: Boolean(folder.keepOffline),
        phase: 'complete',
        done: estimate.ready + estimate.pending,
        total: estimate.total,
        failed: 0,
        bytes: estimate.estimatedBytes,
        estimatedBytes: 0,
        failureReasons: [],
      })
      emitOffline(folder.accountId)
      return estimate
    },
    async retryAccountOffline(accountId) {
      if (!accounts.some((row) => row.id === accountId)) throw notFound()
      for (const [folderId, status] of offlineStatuses.entries()) {
        if (status.accountId === accountId && status.phase === 'paused' && status.pauseReason !== 'syncPaused') {
          offlineStatuses.set(folderId, { ...status, phase: 'downloading', pauseReason: undefined })
        }
      }
      emitOffline(accountId)
      return structuredClone([...offlineStatuses.values()])
    },
    async clearFolderOfflineCache(folderId) {
      const target = folders.find((row) => row.id === folderId)
      if (!target) throw notFound()
      delete target.keepOffline
      offlineStatuses.delete(folderId)
      emitOffline(target.accountId)
      return structuredClone(target)
    },
    async clearAllOfflineCache() {
      const accountsAffected = new Set<string>()
      for (const row of folders) {
        if (row.keepOffline || offlineStatuses.has(row.id)) accountsAffected.add(row.accountId)
        delete row.keepOffline
      }
      offlineStatuses.clear()
      for (const account of accounts) {
        if (account.offlineWindow && account.offlineWindow !== 'off') {
          account.offlineWindow = null
        }
      }
      if (settings.settings.mail.offlineWindow && settings.settings.mail.offlineWindow !== 'off') {
        settings = {
          ...settings,
          revision: settings.revision + 1,
          settings: {
            ...settings.settings,
            mail: { ...settings.settings.mail, offlineWindow: 'off' },
          },
        }
        try { localStorage.setItem('mailx.mock.settings', JSON.stringify(settings)) } catch { /* Optional preview cache. */ }
        window.dispatchEvent(new CustomEvent('mailx:mock-settings', { detail: settings.revision }))
      }
      for (const accountId of accountsAffected) emitOffline(accountId)
      return { totalBytes: 0, totalMessages: 0, folders: [] }
    },
    async getOfflineStorage() {
      const rows = [...offlineStatuses.values()]
        .filter((status) => status.bytes > 0 || status.keepOffline)
        .map((status) => {
          const folder = folders.find((row) => row.id === status.folderId)
          const account = accounts.find((row) => row.id === status.accountId)
          return {
            folderId: status.folderId,
            accountId: status.accountId,
            folderName: folder?.name ?? '',
            accountName: account?.displayName ?? '',
            keepOffline: status.keepOffline,
            bytes: status.bytes,
            messages: status.done,
          }
        })
      return {
        totalBytes: rows.reduce((sum, row) => sum + row.bytes, 0),
        totalMessages: rows.reduce((sum, row) => sum + row.messages, 0),
        folders: rows,
      }
    },
    onOfflineDownload(listener) {
      offlineListeners.add(listener)
      return () => { offlineListeners.delete(listener) }
    },
    async reorderPinnedFolders(folderIds) {
      const unique = new Set(folderIds)
      if (unique.size !== folderIds.length) {
        throw new MailxClientError({ code: 'validation', message: '置顶顺序无效。', field: 'folderIds' })
      }
      if (folderIds.length === 0) return
      const pinned = folders
        .filter((row) => row.selectable && row.pinnedPosition != null)
        .sort((a, b) => (a.pinnedPosition! - b.pinnedPosition!) || a.id.localeCompare(b.id))
      const pinnedById = new Map(pinned.map((row) => [row.id, row]))
      for (const id of folderIds) {
        if (!pinnedById.has(id)) {
          throw new MailxClientError({ code: 'validation', message: '置顶顺序无效。', field: 'folderIds' })
        }
      }
      const next = pinned.map((row) => row.id)
      let cursor = 0
      for (let i = 0; i < next.length; i++) {
        if (unique.has(next[i])) {
          next[i] = folderIds[cursor++]
        }
      }
      next.forEach((id, index) => {
        const row = pinnedById.get(id)
        if (row) row.pinnedPosition = index
      })
    },
    async reorderFolders(accountId, parentId, folderIds) {
      if (!accounts.some((row) => row.id === accountId)) throw notFound()
      const unique = new Set(folderIds)
      if (unique.size !== folderIds.length) {
        throw new MailxClientError({ code: 'validation', message: '文件夹顺序无效。', field: 'folderIds' })
      }
      const own = folders.filter((row) => row.accountId === accountId)
      const ids = new Set(own.map((row) => row.id))
      if (parentId != null && !ids.has(parentId)) throw notFound()
      if (folderIds.length === 0) return
      const siblings = own.filter((row) => ((row.parentId && ids.has(row.parentId)) ? row.parentId : null) === parentId)
      const siblingById = new Map(siblings.map((row) => [row.id, row]))
      for (const id of folderIds) {
        if (!siblingById.has(id)) {
          throw new MailxClientError({ code: 'validation', message: '文件夹顺序无效。', field: 'folderIds' })
        }
      }
      const roleOrder = ['inbox', 'drafts', 'sent', 'archive', 'junk', 'trash', 'other']
      const sorted = [...siblings].sort((a, b) => {
        if (a.sortOrder != null && b.sortOrder != null && a.sortOrder !== b.sortOrder) return a.sortOrder - b.sortOrder
        if (a.sortOrder != null) return -1
        if (b.sortOrder != null) return 1
        return roleOrder.indexOf(a.role) - roleOrder.indexOf(b.role) || a.name.localeCompare(b.name)
      })
      const next = sorted.map((row) => row.id)
      let cursor = 0
      for (let i = 0; i < next.length; i++) {
        if (unique.has(next[i])) {
          next[i] = folderIds[cursor++]
        }
      }
      next.forEach((id, index) => {
        const row = siblingById.get(id)
        if (row) row.sortOrder = index
      })
    },
    async resetFolderOrder(accountId, parentId = null) {
      if (!accounts.some((row) => row.id === accountId)) throw notFound()
      const own = folders.filter((row) => row.accountId === accountId)
      const ids = new Set(own.map((row) => row.id))
      if (parentId != null && !ids.has(parentId)) throw notFound()
      for (const row of own) {
        const effectiveParent = row.parentId && ids.has(row.parentId) ? row.parentId : null
        if (parentId === null || effectiveParent === parentId) {
          delete row.sortOrder
        }
      }
    },
    async createLocalFolder(name, parentId = null) {
      const clean = cleanLocalFolderName(name)
      const account = localAccount()
      if (parentId != null) {
        const parent = folders.find((folder) => folder.id === parentId && folder.accountId === account.id
          && folder.origin === 'local' && folder.selectable && folder.role !== 'trash')
        if (!parent) throw new MailxClientError({ code: 'validation', message: '父文件夹不存在。', field: null })
      }
      if (localFolderWithName(account.id, parentId, clean)) {
        throw new MailxClientError({ code: 'validation', message: '同一位置已有同名文件夹。', field: null })
      }
      const folder: Folder = {
        id: `local-${randomUuid()}`, accountId: account.id, parentId, name: clean, role: 'other', origin: 'local',
        selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0,
      }
      folders.push(folder)
      return structuredClone(folder)
    },
    async renameLocalFolder(folderId, name) {
      const clean = cleanLocalFolderName(name)
      const folder = folders.find((row) => row.id === folderId && row.origin === 'local')
      if (!folder) throw notFound()
      if (folder.role !== 'other') throw new MailxClientError({ code: 'unsupported', message: '这个文件夹不能重命名。', field: null })
      if (localFolderWithName(folder.accountId, folder.parentId ?? null, clean, folder.id)) {
        throw new MailxClientError({ code: 'validation', message: '同一位置已有同名文件夹。', field: null })
      }
      folder.name = clean
      return structuredClone(folder)
    },
    async deleteLocalFolder(folderId) {
      const folder = folders.find((row) => row.id === folderId && row.origin === 'local')
      if (!folder) throw notFound()
      if (folder.role !== 'other') throw new MailxClientError({ code: 'unsupported', message: '这个文件夹不能删除。', field: null })
      const trash = folders.find((row) => row.accountId === folder.accountId && row.role === 'trash' && row.origin === 'local')
      if (!trash) throw new MailxClientError({ code: 'unsupported', message: '没有可用的已删除文件夹。', field: null })
      const subtree = new Set([folder.id])
      for (let changed = true; changed;) {
        changed = false
        for (const row of folders) {
          if (row.parentId && subtree.has(row.parentId) && !subtree.has(row.id)) {
            subtree.add(row.id)
            changed = true
          }
        }
      }
      const moved = emails.filter((email) => subtree.has(email.summary.folderId))
      for (const email of moved) email.summary.folderId = trash.id
      if (moved.length > 0) {
        trash.totalCount += moved.length
        trash.unreadCount += moved.filter((email) => !email.summary.isRead).length
      }
      for (const id of subtree) {
        const index = folders.findIndex((row) => row.id === id)
        if (index >= 0) folders.splice(index, 1)
      }
      return { folderId, movedMessages: moved.length, trashFolderId: trash.id }
    },
    async saveEmailsToLocal(emailIds, targetFolderId, deleteOriginal) {
      const target = folders.find((folder) => folder.id === targetFolderId)
      if (!target) throw notFound()
      if (target.origin !== 'local' || !target.selectable || target.role !== 'other') {
        throw new MailxClientError({ code: 'validation', message: '不能保存到这个文件夹。', field: null })
      }
      const picked = [...new Set(emailIds)]
      const sources = picked.map((id) => emails.find((row) => row.summary.id === id && !row.summary.localOnly))
      if (sources.some((row) => row === undefined)) throw notFound()
      const copiedIds: string[] = []
      for (const source of sources as EmailDetail[]) {
        const copy = structuredClone(source)
        copy.summary = {
          ...copy.summary, id: randomUuid(), accountId: target.accountId, folderId: target.id,
          localOnly: true, archived: false,
        }
        emails.push(copy)
        copiedIds.push(copy.summary.id)
        target.totalCount += 1
        if (!copy.summary.isRead) target.unreadCount += 1
      }
      // The browser preview keeps the originals; the core schedules their deletion
      // behind the undo window.
      void deleteOriginal
      return { copiedIds, deletion: null }
    },
    // Native file dialogs and the local filesystem belong to the desktop host.
    async importLocalMessages() { return null },
    async undoLocalImport() { return 0 },
    async exportLocalMessage() { return 'cancelled' as const },
    async exportLocalFolder() { return 'cancelled' as const },
    async exportFolderMbox(folderId): Promise<FolderExportOutcome> {
      const folder = folders.find((row) => row.id === folderId)
      return {
        status: 'cancelled',
        filename: `${folder?.name ?? 'folder'}.mbox`,
        totalCount: folder?.totalCount ?? 0,
        exportedCount: 0,
        skippedCount: 0,
        bytesWritten: 0,
      }
    },
    async backupFolderToLocal(folderId): Promise<FolderBackupOutcome> {
      const source = folders.find((row) => row.id === folderId)
      if (!source) throw notFound()
      const target = await this.createLocalFolder(source.name)
      const matching = emails.filter((email) => email.summary.folderId === folderId)
      for (const email of matching) {
        const copy = structuredClone(email)
        copy.summary = {
          ...copy.summary,
          id: randomUuid(),
          accountId: target.accountId,
          folderId: target.id,
          localOnly: true,
          archived: false,
        }
        emails.push(copy)
        target.totalCount += 1
        if (!copy.summary.isRead) target.unreadCount += 1
      }
      return {
        status: 'complete',
        targetFolder: { ...target },
        totalCount: matching.length,
        backedUpCount: matching.length,
        skippedCount: 0,
      }
    },
    async cancelFolderTransfer() { return false },
    onFolderTransfer: () => () => undefined,
    listSyncStates: async () =>
      accounts.map((account) => ({
        accountId: account.id, mailboxSourceId: account.mailboxSourceId, generation: 1, sequence: 1, folderRevision: 1,
        phase: 'idle', lastSyncedAt: new Date().toISOString(), failure: null, failureSince: null,
        folders: folders.filter((folder) => folder.accountId === account.id && folder.selectable).map((folder) => ({
          folderId: folder.id, phase: 'idle', lastSyncedAt: new Date().toISOString(), failure: null, failureSince: null, dataRevision: 0,
        })),
      })),
    onSyncState: () => () => undefined,
    onResync: () => () => undefined,
    // The mock has no mail connections to open ahead of time.
    async warmBodySession() {},
    async requestPreviews(emailIds) {
      const wanted = emails.filter((email) => emailIds.includes(email.summary.id) && email.summary.previewState === 'missing')
      if (!wanted.length) return
      // Like the host: answer later, and a newer request supersedes one that has not started.
      const request = ++previewRequest
      setTimeout(() => {
        if (request !== previewRequest) return
        const items = wanted.map((email) => {
          email.summary.preview = (email.body?.text ?? '').replace(/\s+/g, ' ').slice(0, 120)
          email.summary.previewState = 'ready'
          return { emailId: email.summary.id, preview: email.summary.preview, previewState: 'ready' as const }
        })
        previewListeners.forEach((listener) => listener({ items }))
      }, IS_TEST_ENV ? 15 : 600)
    },
    onEmailPreviews(listener) {
      previewListeners.add(listener)
      return () => { previewListeners.delete(listener) }
    },
    async listEmails(query) {
      const { inScope, items } = matchingEmails(query)
      const offset = query.cursor ? Number(query.cursor) : 0
      const limit = query.limit ?? 50
      const page = items.slice(offset, offset + limit)
      return {
        items: structuredClone(page),
        nextCursor: offset + limit < items.length ? String(offset + limit) : null,
        coverage: {
          headersComplete: true, bodiesComplete: false,
          indexedBodies: (query.text?.trim() || query.bodyQuery?.trim())
            ? inScope.filter((email) => email.summary.bodyState === 'ready').length
            : 0,
          syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false,
        },
      }
    },
    async selectEmails(query) {
      // Group rows stand for several messages and cannot be selected.
      const { individual } = matchingEmails(query.selectUnreadOnly && query.unread === true ? { ...query, unread: null } : query)
      const items = query.selectUnreadOnly ? individual.filter((email) => !email.isRead) : individual
      return {
        items: items.slice(0, 500).map(({ id, accountId, folderId, isRead, isStarred, archived, setAside, localOnly, snoozedUntil, tagIds, from }) => {
          const senderAddress = !localOnly ? from.address.trim() : ''
          return {
            id,
            accountId,
            folderId,
            isRead,
            isStarred,
            archived,
            localOnly,
            ...(snoozedUntil ? { snoozed: true } : {}),
            ...(setAside ? { setAside: true } : {}),
            ...(tagIds?.length ? { tagIds } : {}),
            ...(senderAddress ? { senderAddress } : {}),
          }
        }),
        truncated: items.length > 500,
      }
    },
    async listSenderRules(): Promise<SenderRulesSnapshot> {
      const own = [...ownAddresses()].sort()
      const rules: SenderRule[] = [...senderRules.entries()].map(([address, state]) => {
        const ownMsgs = emails
          .filter((email) => {
            if (email.summary.localOnly || email.summary.from.address.trim().toLowerCase() !== address) return false
            const role = folders.find((f) => f.id === email.summary.folderId)?.role
            return role !== 'junk' && role !== 'trash'
          })
          .map((email) => email.summary)
          .sort((a, b) => b.receivedAt.localeCompare(a.receivedAt) || b.id.localeCompare(a.id))
        return {
          address,
          name: ownMsgs.find((m) => m.from.name?.trim())?.from.name?.trim() ?? null,
          isPriority: state.isPriority,
          isBlocked: state.isBlocked,
          ...(state.categoryOverride ? { categoryOverride: state.categoryOverride } : {}),
          detectedCategory: ownMsgs[0] ? detectSummaryCategory(ownMsgs[0]) : 'personal',
          showInMainList: state.showInMainList,
          messageCount: ownMsgs.length,
          latestReceivedAt: ownMsgs[0]?.receivedAt ?? null,
          updatedAt: state.updatedAt,
        }
      }).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt) || a.address.localeCompare(b.address))
      return { rules, ownAddresses: own }
    },
    async setSenderRule(address, isPriority, isBlocked, options): Promise<SenderRuleState> {
      const key = normalizeExactSenderAddress(address, 'address')
      if (isPriority && isBlocked) {
        throw new MailxClientError({ code: 'validation', message: '不能同时将发件人标记为优先和已屏蔽。', field: null })
      }
      if (isBlocked && ownAddresses().has(key)) {
        throw new MailxClientError({ code: 'validation', message: '不能屏蔽自己的邮箱地址。', field: 'address' })
      }
      const prev = senderRules.get(key)
      const previous: SenderRuleState = {
        isPriority: prev?.isPriority ?? false,
        isBlocked: prev?.isBlocked ?? false,
        ...(prev?.categoryOverride ? { categoryOverride: prev.categoryOverride } : {}),
        showInMainList: prev?.showInMainList ?? false,
      }
      const categoryOverride = options?.categoryOverride ?? null
      const showInMainList = isBlocked || categoryOverride === 'personal' ? false : Boolean(options?.showInMainList)
      if (!isPriority && !isBlocked && !categoryOverride && !showInMainList) {
        senderRules.delete(key)
      } else {
        senderRules.set(key, { isPriority, isBlocked, categoryOverride, showInMainList, updatedAt: new Date().toISOString() })
      }
      const touchedFolders = new Set<string>()
      const touchedIds: string[] = []
      const touchedAccounts = new Set<string>()
      for (const email of emails) {
        if (!email.summary.localOnly && email.summary.from.address.trim().toLowerCase() === key) {
          if (options?.clearMessageOverrides) {
            messageCategoryOverrides.delete(email.summary.id)
            messageAutoCategories.delete(email.summary.id)
          }
          email.summary.isPriority = isPriority
          email.summary.isBlocked = isBlocked
          email.summary.category = effectiveCategoryOf(email.summary)
          touchedFolders.add(email.summary.folderId)
          touchedIds.push(email.summary.id)
          touchedAccounts.add(email.summary.accountId)
        }
      }
      if (previous.isBlocked !== isBlocked || settings.settings.mail.unreadCountsMainListOnly) {
        for (const fid of touchedFolders) recomputeFolderUnreadCounts(fid)
      }
      if (
        previous.isPriority !== isPriority
        || previous.isBlocked !== isBlocked
        || (previous.categoryOverride ?? null) !== categoryOverride
        || Boolean(previous.showInMainList) !== showInMainList
      ) {
        const event: MailStateChanged = {
          accountIds: [...touchedAccounts],
          emailIds: touchedIds.slice(0, 500),
          source: 'user',
          kind: 'senderRule',
          changedCount: touchedIds.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
      return previous
    },
    async listContactAggregations(): Promise<ContactAggregation[]> {
      return [...contactRules.values()].map((rule) => {
        const own = emails
          .filter((email) => {
            if (email.summary.localOnly || email.summary.from.address.toLowerCase() !== rule.address) return false
            const role = folders.find((folder) => folder.id === email.summary.folderId)?.role
            if (role === 'junk' || role === 'trash') return false
            if (rule.senderNameKey !== '') {
              return (normalizeSenderNameKey(email.summary.from.name)?.key ?? '') === rule.senderNameKey
            }
            return true
          })
          .map((email) => email.summary)
          .sort((a, b) => b.receivedAt.localeCompare(a.receivedAt) || b.id.localeCompare(a.id))
        const multiSenderAddress = addressDistinctSenders(rule.address).length >= 2
        const newestName = own[0]?.from.name?.trim() || null
        const displayName = rule.customName
          ?? (rule.senderName ? (newestName ?? rule.senderName) : multiSenderAddress ? rule.address : (newestName ?? rule.address))
        return {
          address: rule.address,
          name: newestName,
          ...(rule.senderName ? { senderName: rule.senderName } : {}),
          ...(rule.customName ? { customName: rule.customName } : {}),
          groupBySubject: rule.groupBySubject,
          exempt: rule.exempt,
          displayName,
          multiSenderAddress,
          messageCount: own.length,
          latestReceivedAt: own[0]?.receivedAt ?? null,
          createdAt: rule.createdAt,
        }
      }).sort((a, b) =>
        (a.displayName ?? a.name ?? a.address).toLowerCase().localeCompare((b.displayName ?? b.name ?? b.address).toLowerCase())
        || a.address.localeCompare(b.address)
        || (a.senderName ?? '').toLowerCase().localeCompare((b.senderName ?? '').toLowerCase()))
    },
    async setContactAggregation(address, aggregated, options): Promise<SavedContactAggregation[]> {
      if (aggregated && options?.exempt) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'exempt' })
      }
      const addr = senderAddress(address, 'address')
      const sender = normalizeSenderNameKey(options?.senderName, 'senderName')
      if (options?.exempt && sender) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'senderName' })
      }
      const customName = aggregated ? normalizeCustomName(options?.customName, 'customName') : null
      const existing = [...contactRules.values()].filter((rule) => rule.address === addr)
      const toSaved = (list: typeof existing): SavedContactAggregation[] =>
        list.map((rule) => ({
          address: rule.address,
          ...(rule.senderName ? { senderName: rule.senderName } : {}),
          ...(rule.customName ? { customName: rule.customName } : {}),
          groupBySubject: rule.groupBySubject,
          ...(rule.exempt ? { exempt: true } : {}),
        }))
      if (!aggregated && !options?.exempt) {
        const targetKey = sender?.key ?? ''
        const removed = existing.filter((rule) => rule.senderNameKey === targetKey)
        contactRules.delete(`${addr}\t${targetKey}`)
        return toSaved(removed)
      }
      if (!aggregated && options?.exempt) {
        for (const rule of existing) {
          if (rule.senderNameKey !== '') contactRules.delete(`${addr}\t${rule.senderNameKey}`)
        }
        const prev = contactRules.get(`${addr}\t`)
        contactRules.set(`${addr}\t`, {
          address: addr,
          senderNameKey: '',
          senderName: null,
          customName: null,
          groupBySubject: false,
          exempt: true,
          createdAt: prev?.createdAt ?? new Date().toISOString(),
        })
        return toSaved(existing)
      }
      if (!sender) {
        for (const rule of existing) {
          if (rule.senderNameKey !== '') contactRules.delete(`${addr}\t${rule.senderNameKey}`)
        }
        const prev = contactRules.get(`${addr}\t`)
        const prevActive = prev && !prev.exempt ? prev : undefined
        contactRules.set(`${addr}\t`, {
          address: addr,
          senderNameKey: '',
          senderName: null,
          customName: customName ?? prevActive?.customName ?? null,
          groupBySubject: options?.groupBySubject ?? prevActive?.groupBySubject ?? false,
          exempt: false,
          createdAt: prev?.createdAt ?? new Date().toISOString(),
        })
        return toSaved(existing)
      }
      const affected = existing.filter((rule) => rule.senderNameKey === '' || rule.senderNameKey === sender.key)
      contactRules.delete(`${addr}\t`)
      const prev = contactRules.get(`${addr}\t${sender.key}`)
      const prevActive = prev && !prev.exempt ? prev : undefined
      contactRules.set(`${addr}\t${sender.key}`, {
        address: addr,
        senderNameKey: sender.key,
        senderName: sender.display,
        customName: customName ?? prevActive?.customName ?? null,
        groupBySubject: options?.groupBySubject ?? prevActive?.groupBySubject ?? false,
        exempt: false,
        createdAt: prev?.createdAt ?? new Date().toISOString(),
      })
      return toSaved(affected)
    },
    async renameContactAggregation(address, customName, senderName): Promise<ContactAggregation> {
      const addr = senderAddress(address, 'address')
      const sender = normalizeSenderNameKey(senderName, 'senderName')
      const nextCustom = normalizeCustomName(customName, 'customName')
      const key = `${addr}\t${sender?.key ?? ''}`
      const existing = contactRules.get(key)
      if (!existing || existing.exempt) throw new MailxClientError({ code: 'notFound', message: '', field: null })
      existing.customName = nextCustom
      const all = await this.listContactAggregations()
      const updated = all.find((item) => item.address === addr && (item.senderName?.toLowerCase() ?? '') === (sender?.key ?? ''))
      if (!updated) throw new MailxClientError({ code: 'notFound', message: '', field: null })
      return updated
    },
    async inspectContactAggregation(address, senderName): Promise<ContactSenderPreview> {
      const addr = senderAddress(address, 'address')
      const sender = normalizeSenderNameKey(senderName)
      const distinct = addressDistinctSenders(addr).slice(0, 50)
      const existing = [...contactRules.values()].filter((rule) => rule.address === addr && !rule.exempt)
      const hasAddressRule = existing.some((rule) => rule.senderNameKey === '')
      const existingSubRuleCount = existing.filter((rule) => rule.senderNameKey !== '').length
      const [local = '', domain = ''] = addr.split('@')
      const relayLocal = /no-?reply|do-?not-?reply/.test(local)
        || local.split(/[.\-_+]/).some((token) => ['notification', 'notifications', 'notify', 'bot', 'mailer', 'daemon'].includes(token))
      const cleanName = (sender?.display ?? '').replace(/[^a-zA-Z0-9]/g, '').toLowerCase()
      const brandMatch = Boolean(cleanName) && domain
        .split('.')
        .filter((label) => label && !['com', 'org', 'net', 'io', 'app', 'dev', 'co', 'cn', 'mail', 'notify', 'notifications', 'docs'].includes(label))
        .some((label) => cleanName === label || cleanName === `${label}notifications`)
      return {
        address: addr,
        distinctSenderNames: distinct.slice(0, 5),
        distinctSenderCount: distinct.length,
        isSharedAddress: distinct.length >= 2 || existingSubRuleCount > 0 || (Boolean(sender) && relayLocal && !brandMatch),
        existingSubRuleCount,
        hasAddressRule,
      }
    },
    async listContacts(): Promise<Contact[]> {
      return [...savedContacts.values()].sort(
        (a, b) => Number(b.isStarred) - Number(a.isStarred) || a.displayName.localeCompare(b.displayName),
      )
    },
    async upsertContact(request: UpsertContactInput): Promise<Contact> {
      const displayName = request.displayName.trim()
      if (!displayName) throw new MailxClientError({ code: 'validation', message: '', field: 'displayName' })
      if (!request.emails.length) throw new MailxClientError({ code: 'validation', message: '', field: 'emails' })
      const now = new Date().toISOString()
      const id = request.id?.trim() || `contact-${nextMockContactSeq++}`
      const existing = savedContacts.get(id)
      const emailsNormalized = request.emails.map((e, idx) => ({
        address: senderAddress(e.address, 'emails'),
        label: (e.label ?? '').trim(),
        isPrimary: Boolean(e.isPrimary),
        idx,
      }))
      const primaryIdx = emailsNormalized.findIndex((e) => e.isPrimary)
      const emailsFinal = emailsNormalized.map((e, idx) => ({
        address: e.address,
        label: e.label,
        isPrimary: primaryIdx >= 0 ? idx === primaryIdx : idx === 0,
      }))
      for (const other of savedContacts.values()) {
        if (other.id === id) continue
        if (other.emails.some((oe) => emailsFinal.some((ne) => ne.address === oe.address))) {
          throw new MailxClientError({ code: 'conflict', message: '', field: null })
        }
      }
      for (const e of emailsFinal) suppressedSuggestions.delete(e.address)
      const saved: Contact = {
        id,
        bookId: 'local-default',
        displayName,
        emails: emailsFinal,
        company: (request.company ?? '').trim(),
        title: (request.title ?? '').trim(),
        phone: (request.phone ?? '').trim(),
        notes: (request.notes ?? '').trim(),
        isStarred: Boolean(request.isStarred),
        source: existing?.source ?? 'manual',
        groupIds: [...new Set(request.groupIds ?? [])],
        createdAt: existing?.createdAt ?? now,
        updatedAt: now,
      }
      savedContacts.set(id, saved)
      for (const group of savedContactGroups.values()) {
        const has = group.memberContactIds.includes(id)
        const want = saved.groupIds.includes(group.id)
        if (want && !has) {
          group.memberContactIds = [...group.memberContactIds, id]
          group.memberCount = group.memberContactIds.length
        } else if (!want && has) {
          group.memberContactIds = group.memberContactIds.filter((cid) => cid !== id)
          group.memberCount = group.memberContactIds.length
        }
      }
      return saved
    },
    async deleteContact(id: string): Promise<boolean> {
      const removed = savedContacts.delete(id)
      if (removed) {
        for (const group of savedContactGroups.values()) {
          group.memberContactIds = group.memberContactIds.filter((cid) => cid !== id)
          group.memberCount = group.memberContactIds.length
        }
      }
      return removed
    },
    async listContactGroups(): Promise<ContactGroup[]> {
      return [...savedContactGroups.values()].sort((a, b) => a.sortOrder - b.sortOrder || a.name.localeCompare(b.name))
    },
    async upsertContactGroup(request: UpsertContactGroupInput): Promise<ContactGroup> {
      const name = request.name.trim()
      if (!name) throw new MailxClientError({ code: 'validation', message: '', field: 'name' })
      const id = request.id?.trim() || `group-${nextMockGroupSeq++}`
      for (const other of savedContactGroups.values()) {
        if (other.id !== id && other.name.toLowerCase() === name.toLowerCase()) {
          throw new MailxClientError({ code: 'conflict', message: '', field: null })
        }
      }
      const now = new Date().toISOString()
      const existing = savedContactGroups.get(id)
      const memberIds = request.memberContactIds !== undefined
        ? [...new Set(request.memberContactIds)]
        : (existing?.memberContactIds ?? [])
      const group: ContactGroup = {
        id,
        bookId: 'local-default',
        name,
        sortOrder: existing?.sortOrder ?? savedContactGroups.size,
        memberCount: memberIds.length,
        memberContactIds: memberIds,
        createdAt: existing?.createdAt ?? now,
        updatedAt: now,
      }
      savedContactGroups.set(id, group)
      for (const contact of savedContacts.values()) {
        const has = contact.groupIds.includes(id)
        const want = memberIds.includes(contact.id)
        if (want && !has) contact.groupIds = [...contact.groupIds, id]
        else if (!want && has) contact.groupIds = contact.groupIds.filter((gid) => gid !== id)
      }
      return group
    },
    async deleteContactGroup(id: string): Promise<boolean> {
      const removed = savedContactGroups.delete(id)
      if (removed) {
        for (const contact of savedContacts.values()) {
          contact.groupIds = contact.groupIds.filter((gid) => gid !== id)
        }
      }
      return removed
    },
    async listCollectedContacts(options): Promise<CollectedContact[]> {
      const role = (email: EmailDetail) => folders.find((folder) => folder.id === email.summary.folderId)?.role
      const includeSaved = options?.includeSaved === true
      const sort = options?.sort ?? 'frequency'
      const savedAddrs = includeSaved
        ? new Set<string>()
        : new Set([...savedContacts.values()].flatMap((c) => c.emails.map((e) => e.address)))
      const own = ownAddresses()
      const byAddr = new Map<string, {
        name: string | null
        sentCount: number
        receivedCount: number
        last: string
        lastSentAt: string | null
        lastReceivedAt: string | null
      }>()
      for (const email of emails) {
        const r = role(email)
        if (r === 'junk' || r === 'trash') continue
        const fromAddr = email.summary.from.address.toLowerCase()
        if (!email.summary.localOnly && !own.has(fromAddr) && !savedAddrs.has(fromAddr) && !suppressedSuggestions.has(fromAddr) && !isBlockedSummary(email.summary)) {
          const entry = byAddr.get(fromAddr) ?? {
            name: null, sentCount: 0, receivedCount: 0, last: '', lastSentAt: null, lastReceivedAt: null,
          }
          entry.receivedCount += 1
          if (!entry.lastReceivedAt || email.summary.receivedAt >= entry.lastReceivedAt) {
            entry.lastReceivedAt = email.summary.receivedAt
          }
          if (email.summary.receivedAt >= entry.last) {
            entry.last = email.summary.receivedAt
            if (email.summary.from.name?.trim()) entry.name = email.summary.from.name.trim()
          }
          byAddr.set(fromAddr, entry)
        }
        if (r === 'sent' || email.summary.localOnly) {
          for (const rec of [...email.to, ...email.cc]) {
            const addr = rec.address.toLowerCase()
            if (own.has(addr) || savedAddrs.has(addr) || suppressedSuggestions.has(addr)) continue
            const entry = byAddr.get(addr) ?? {
              name: null, sentCount: 0, receivedCount: 0, last: '', lastSentAt: null, lastReceivedAt: null,
            }
            entry.sentCount += 1
            if (!entry.lastSentAt || email.summary.receivedAt >= entry.lastSentAt) {
              entry.lastSentAt = email.summary.receivedAt
            }
            if (email.summary.receivedAt >= entry.last) {
              entry.last = email.summary.receivedAt
              if (rec.name?.trim()) entry.name = rec.name.trim()
            }
            byAddr.set(addr, entry)
          }
        }
      }
      const q = options?.query?.trim().toLowerCase() ?? ''
      const rows = [...byAddr.entries()]
        .filter(([addr, info]) => !q || contactMatches(q, addr, info.name))
        .map(([address, info]) => ({
          address,
          name: info.name,
          sentCount: info.sentCount,
          receivedCount: info.receivedCount,
          lastInteractionAt: info.last,
          ...(info.lastSentAt ? { lastSentAt: info.lastSentAt } : {}),
          ...(info.lastReceivedAt ? { lastReceivedAt: info.lastReceivedAt } : {}),
        }))
      if (sort === 'recent') {
        rows.sort((a, b) => {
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
      } else {
        rows.sort((a, b) => {
          const aSent = a.sentCount > 0 ? 0 : 1
          const bSent = b.sentCount > 0 ? 0 : 1
          if (aSent !== bSent) return aSent - bSent
          const scoreA = a.sentCount * 3 + a.receivedCount
          const scoreB = b.sentCount * 3 + b.receivedCount
          if (scoreA !== scoreB) return scoreB - scoreA
          if (a.lastInteractionAt !== b.lastInteractionAt) return b.lastInteractionAt.localeCompare(a.lastInteractionAt)
          return a.address.localeCompare(b.address)
        })
      }
      return rows.slice(0, options?.limit ?? 200)
    },
    async listSuppressedSuggestions(): Promise<string[]> {
      return [...suppressedSuggestions]
    },
    async setSuggestionSuppression(address: string, suppressed: boolean): Promise<void> {
      const addr = senderAddress(address, 'address')
      if (suppressed) suppressedSuggestions.add(addr)
      else suppressedSuggestions.delete(addr)
    },
    async importContactsVcard(vcardText: string): Promise<VcardImportResult> {
      const blocks = vcardText.split(/BEGIN:VCARD/i).slice(1)
      let imported = 0
      let updated = 0
      let skipped = 0
      for (const block of blocks) {
        const fnMatch = block.match(/^FN[^:]*:(.+)$/im)
        const emailMatches = [...block.matchAll(/^EMAIL[^:]*:(.+)$/gim)].map((m) => m[1].trim().toLowerCase()).filter((a) => a.includes('@'))
        if (!emailMatches.length) {
          skipped += 1
          continue
        }
        const existing = [...savedContacts.values()].find((c) => c.emails.some((e) => emailMatches.includes(e.address)))
        if (existing) {
          updated += 1
        } else {
          await this.upsertContact({
            displayName: fnMatch?.[1]?.trim() || emailMatches[0].split('@')[0],
            emails: emailMatches.map((address, idx) => ({ address, label: '', isPrimary: idx === 0 })),
            company: '',
            title: '',
            phone: '',
            notes: '',
            isStarred: false,
            groupIds: [],
          })
          imported += 1
        }
      }
      return { imported, updated, skipped }
    },
    async exportContactsVcard(contactIds?: string[]): Promise<VcardExportResult> {
      const list = [...savedContacts.values()].filter((c) => !contactIds || contactIds.includes(c.id))
      const text = list.map((c) => [
        'BEGIN:VCARD',
        'VERSION:4.0',
        `UID:${c.id}`,
        `FN:${c.displayName}`,
        ...c.emails.map((e) => `EMAIL${e.isPrimary ? ';PREF=1' : ''}:${e.address}`),
        ...(c.phone ? [`TEL:${c.phone}`] : []),
        ...(c.company ? [`ORG:${c.company}`] : []),
        ...(c.title ? [`TITLE:${c.title}`] : []),
        ...(c.notes ? [`NOTE:${c.notes.replace(/\n/g, '\\n')}`] : []),
        'END:VCARD',
      ].join('\r\n')).join('\r\n') + (list.length ? '\r\n' : '')
      return { vcardText: text, count: list.length }
    },
    async saveContactsVcardFile(contactIds?: string[]) {
      const list = [...savedContacts.values()].filter((c) => !contactIds || contactIds.includes(c.id))
      return { status: 'saved' as const, count: list.length }
    },
    async mergeContacts(request: MergeContactsInput): Promise<Contact> {
      const target = savedContacts.get(request.targetId)
      if (!target) throw new MailxClientError({ code: 'notFound', message: '找不到该联系人。', field: null })
      const allEmails = [...target.emails]
      const groupSet = new Set(target.groupIds)
      for (const sid of request.sourceIds) {
        const src = savedContacts.get(sid)
        if (!src) continue
        for (const e of src.emails) {
          if (!allEmails.some((x) => x.address === e.address)) allEmails.push({ ...e, isPrimary: false })
        }
        for (const gid of src.groupIds) groupSet.add(gid)
        savedContacts.delete(sid)
        for (const group of savedContactGroups.values()) {
          group.memberContactIds = group.memberContactIds.filter((id) => id !== sid)
        }
      }
      const primaryAddr = request.primaryAddress?.trim().toLowerCase()
      const mergedEmails = allEmails.map((e, i) => ({
        ...e,
        isPrimary: primaryAddr ? e.address === primaryAddr : i === 0,
      }))
      const updated: Contact = {
        ...target,
        displayName: request.displayName.trim() || target.displayName,
        emails: mergedEmails,
        company: request.company ?? '',
        title: request.title ?? '',
        phone: request.phone ?? '',
        notes: request.notes ?? '',
        isStarred: request.isStarred ?? false,
        groupIds: [...groupSet],
        updatedAt: new Date().toISOString(),
      }
      savedContacts.set(updated.id, updated)
      for (const gid of updated.groupIds) {
        const group = savedContactGroups.get(gid)
        if (group && !group.memberContactIds.includes(updated.id)) {
          group.memberContactIds = [...group.memberContactIds, updated.id]
        }
      }
      return updated
    },
    async importContactsCsv(csvText: string): Promise<CsvImportResult> {
      const lines = csvText.replace(/^\uFEFF/, '').split(/\r?\n/).filter((l) => l.trim().length > 0)
      if (lines.length <= 1) return { imported: 0, updated: 0, skipped: 0 }
      let imported = 0
      let updated = 0
      let skipped = 0
      for (const line of lines.slice(1)) {
        const cols = line.split(',').map((c) => c.trim().replace(/^"|"$/g, ''))
        const email = cols.find((c) => c.includes('@'))?.toLowerCase()
        if (!email) {
          skipped += 1
          continue
        }
        const existing = [...savedContacts.values()].find((c) => c.emails.some((e) => e.address === email))
        if (existing) {
          updated += 1
        } else {
          await this.upsertContact({
            displayName: cols[0] && !cols[0].includes('@') ? cols[0] : email.split('@')[0],
            emails: [{ address: email, label: '', isPrimary: true }],
            company: cols[3] ?? '',
            title: cols[4] ?? '',
            phone: cols[5] ?? '',
            notes: '',
            isStarred: false,
            groupIds: [],
          })
          imported += 1
        }
      }
      return { imported, updated, skipped }
    },
    async exportContactsCsv(contactIds?: string[]): Promise<CsvExportResult> {
      const list = [...savedContacts.values()].filter((c) => !contactIds || contactIds.includes(c.id))
      const rows = list.map((c) => {
        const primary = c.emails.find((e) => e.isPrimary) ?? c.emails[0]
        const extra = c.emails.filter((e) => e.address !== primary?.address).map((e) => e.address).join('; ')
        return [c.displayName, primary?.address ?? '', extra, c.company, c.title, c.phone, '', c.isStarred ? 'true' : '', c.notes]
          .map((v) => (/[,"\r\n]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v))
          .join(',')
      })
      const csvText = `\uFEFFName,Primary Email,Additional Emails,Company,Title,Phone,Groups,Starred,Notes\r\n${rows.join('\r\n')}${rows.length ? '\r\n' : ''}`
      return { csvText, count: list.length }
    },
    async saveContactsCsvFile(contactIds?: string[]) {
      const list = [...savedContacts.values()].filter((c) => !contactIds || contactIds.includes(c.id))
      return { status: 'saved' as const, count: list.length }
    },
    async listContactStats(accountIds?: string[] | null): Promise<ContactInteractionStats[]> {
      const scope = accountIds ? new Set(accountIds) : null
      const map = new Map<string, ContactInteractionStats>()
      const own = new Set([...accounts.values()].map((a) => a.emailAddress.toLowerCase()))
      for (const email of emails) {
        if (scope && !scope.has(email.summary.accountId)) continue
        const fromAddr = email.summary.from.address.toLowerCase()
        const isOut = own.has(fromAddr)
        const targets = isOut ? [...email.to, ...email.cc].map((a) => a.address.toLowerCase()) : [fromAddr]
        for (const addr of new Set(targets)) {
          if (!addr || own.has(addr)) continue
          const cur = map.get(addr) ?? { address: addr, sentCount: 0, receivedCount: 0, lastInteractionAt: '' }
          if (isOut) cur.sentCount += 1
          else cur.receivedCount += 1
          if (email.summary.receivedAt > cur.lastInteractionAt) cur.lastInteractionAt = email.summary.receivedAt
          map.set(addr, cur)
        }
      }
      return [...map.values()]
    },
    async listCorrespondentAttachments(options): Promise<CorrespondentAttachmentsPage> {
      const wanted = new Set(options.addresses.map((a) => a.trim().toLowerCase()))
      const scope = options.accountIds ? new Set(options.accountIds) : null
      const own = new Set([...accounts.values()].map((a) => a.emailAddress.toLowerCase()))
      const items: CorrespondentAttachment[] = []
      const limit = options.limit ?? 40
      for (const email of emails) {
        if (scope && !scope.has(email.summary.accountId)) continue
        const participants = [email.summary.from, ...email.to, ...email.cc].map((a) => a.address.toLowerCase())
        if (!participants.some((addr) => wanted.has(addr))) continue
        const isOutbound = own.has(email.summary.from.address.toLowerCase())
        for (const att of email.attachments) {
          if (att.isInline) continue
          items.push({
            emailId: email.summary.id,
            accountId: email.summary.accountId,
            attachment: att,
            subject: email.summary.subject,
            from: email.summary.from,
            receivedAt: email.summary.receivedAt,
            isOutbound,
          })
          if (items.length >= limit) break
        }
        if (items.length >= limit) break
      }
      return { items, uncachedMessageCount: 0 }
    },
    async listOrganizationPeers(options): Promise<OrganizationPeer[]> {
      const excludeAddrs = new Set(options.addresses.map((a) => a.trim().toLowerCase()))
      const publicDomains = new Set(['gmail.com', 'outlook.com', 'qq.com', '163.com', '126.com', 'icloud.com', 'yahoo.com', 'example.com'])
      const domains = new Set(
        options.addresses
          .map((a) => a.split('@')[1]?.toLowerCase() ?? '')
          .filter((d) => d && !publicDomains.has(d)),
      )
      const companyKey = options.company?.trim().toLowerCase() || ''
      const peers: OrganizationPeer[] = []
      for (const c of savedContacts.values()) {
        if (options.excludeContactId && c.id === options.excludeContactId) continue
        if (c.emails.some((e) => excludeAddrs.has(e.address))) continue
        const sameCompany = Boolean(companyKey && c.company.trim().toLowerCase() === companyKey)
        const sameDomain = c.emails.some((e) => domains.has(e.address.split('@')[1]?.toLowerCase() ?? ''))
        if (!sameCompany && !sameDomain) continue
        const primary = c.emails.find((e) => e.isPrimary) ?? c.emails[0]
        if (!primary) continue
        peers.push({
          contactId: c.id,
          displayName: c.displayName,
          address: primary.address,
          company: c.company,
          title: c.title,
          isSaved: true,
        })
      }
      return peers.slice(0, options.limit ?? 8)
    },
    async getEmailContext(options): Promise<EmailContextSnapshot> {
      const anchor = emails.find((e) => e.summary.id === options.emailId)
      if (!anchor) throw new MailxClientError({ code: 'notFound', message: '找不到该邮件。', field: null })
      const own = new Set([...accounts.values()].map((a) => a.emailAddress.toLowerCase()))
      const raw: { addr: MailAddress; role: 'from' | 'to' | 'cc' }[] = [
        { addr: anchor.summary.from, role: 'from' },
        ...anchor.to.map((addr) => ({ addr, role: 'to' as const })),
        ...anchor.cc.map((addr) => ({ addr, role: 'cc' as const })),
      ]
      const participants: EmailContextSnapshot['participants'] = []
      const seenKey = new Set<string>()
      for (const { addr, role } of raw) {
        const norm = addr.address.trim().toLowerCase()
        const saved = [...savedContacts.values()].find((c) => c.emails.some((e) => e.address === norm))
        const key = saved ? `contact:${saved.id}` : `addr:${norm}`
        if (seenKey.has(key)) continue
        seenKey.add(key)
        participants.push({
          key,
          contactId: saved?.id ?? null,
          displayName: saved?.displayName ?? (addr.name?.trim() || norm),
          primaryAddress: saved ? (saved.emails.find((e) => e.isPrimary) ?? saved.emails[0])?.address ?? norm : norm,
          addresses: saved ? saved.emails.map((e) => e.address) : [norm],
          role,
          isSelf: own.has(norm),
          isStarred: saved?.isStarred ?? false,
          isPriority: senderRules.get(norm)?.isPriority ?? false,
          company: saved?.company ?? '',
          title: saved?.title ?? '',
          notes: saved?.notes ?? '',
        })
      }
      const reqFocus = options.focusAddress?.trim().toLowerCase()
      const focus = (reqFocus ? participants.find((p) => p.addresses.includes(reqFocus)) : null)
        ?? participants.find((p) => !p.isSelf)
        ?? participants[0]
      const focusSet = new Set(focus?.addresses ?? [])
      const fromCorrespondent: EmailSummary[] = []
      const toCorrespondent: EmailSummary[] = []
      const coRecipientEmails: EmailSummary[] = []
      const nonSelfGroups = participants.filter((p) => !p.isSelf)
      for (const email of emails) {
        if (email.summary.id === anchor.summary.id) continue
        const fromLower = email.summary.from.address.toLowerCase()
        const recips = [...email.to, ...email.cc].map((a) => a.address.toLowerCase())
        if (focusSet.has(fromLower)) {
          if (fromCorrespondent.length < 10) fromCorrespondent.push(email.summary)
        } else if (recips.some((a) => focusSet.has(a))) {
          if (toCorrespondent.length < 10) toCorrespondent.push(email.summary)
        }
        const allAddrs = new Set([fromLower, ...recips])
        const hitCount = nonSelfGroups.filter((g) => g.addresses.some((a) => allAddrs.has(a))).length
        if (hitCount >= 2 && coRecipientEmails.length < 10) coRecipientEmails.push(email.summary)
      }
      const sharedAttachments = focus
        ? (await this.listCorrespondentAttachments({ addresses: focus.addresses, accountIds: options.accountIds, limit: 8 })).items
        : []
      const sameOrgPeers = focus
        ? await this.listOrganizationPeers({ addresses: focus.addresses, company: focus.company || null, accountIds: options.accountIds, excludeContactId: focus.contactId, limit: 8 })
        : []
      return {
        anchorEmailId: anchor.summary.id,
        focusAddress: focus?.primaryAddress ?? null,
        focusName: focus?.displayName ?? null,
        participants,
        coRecipientEmails,
        fromCorrespondent,
        toCorrespondent,
        sharedAttachments,
        sameOrgPeers,
      }
    },
    async extractContactSignature(): Promise<ExtractedContactProfile> {
      return { displayName: null, company: null, title: null, phone: null, sourceEmailId: null, sourceReceivedAt: null }
    },
    async extractContactSignatureAi(): Promise<AiContactSignatureResult> {
      return {
        needsConsent: false,
        profile: { displayName: null, company: null, title: null, phone: null, sourceEmailId: null, sourceReceivedAt: null },
      }
    },
    async setContactAutoSavePreference(options) {
      return this.updateSettings({
        compose: {
          ...settings.settings.compose,
          ...(options.autoSaveContacts !== undefined ? { autoSaveContacts: options.autoSaveContacts } : {}),
          ...(options.autoSaveContactsPromptDismissed !== undefined
            ? { autoSaveContactsPromptDismissed: options.autoSaveContactsPromptDismissed }
            : {}),
        },
      })
    },
    async suggestContacts(query, limit, includeGroups) {
      if (limit !== undefined && (!Number.isInteger(limit) || limit < 1 || limit > 20)) {
        throw new MailxClientError({ code: 'validation', field: 'limit', message: '配置参数无效。' })
      }
      if ([...query.trim()].length > 320) {
        throw new MailxClientError({ code: 'validation', field: 'query', message: '配置参数无效。' })
      }
      const q = query.trim().toLowerCase()
      if (!q) return []
      const cap = limit ?? 8
      const out: ContactSuggestion[] = []
      const seen = new Set<string>()
      if (includeGroups) {
        for (const group of savedContactGroups.values()) {
          if (out.length >= cap) break
          const nameMatch = matchNameRange(group.name, q)
          if (!group.memberContactIds.length || !nameMatch) continue
          const members: MailAddress[] = []
          for (const cid of group.memberContactIds) {
            const c = savedContacts.get(cid)
            const primary = c?.emails.find((e) => e.isPrimary) ?? c?.emails[0]
            if (c && primary) members.push({ name: c.displayName, address: primary.address })
          }
          if (members.length) {
            out.push({ name: group.name, nameMatch, address: '', groupId: group.id, groupMembers: members, isSaved: true })
          }
        }
      }
      for (const c of savedContacts.values()) {
        if (out.length >= cap) break
        const nameMatch = matchNameRange(c.displayName, q)
        const nameOrCompanyHit = nameMatch !== null || matchNameRange(c.company, q) !== null
        for (const e of c.emails) {
          if (out.length >= cap) break
          if ((nameOrCompanyHit || e.address.includes(q)) && !seen.has(e.address)) {
            seen.add(e.address)
            out.push({
              name: c.displayName,
              ...(nameMatch ? { nameMatch } : {}),
              address: e.address,
              contactId: c.id,
              isSaved: true,
            })
          }
        }
      }
      if (out.length < cap) {
        const role = (email: EmailDetail) => folders.find((folder) => folder.id === email.summary.folderId)?.role
        const history = mockContactSuggestions(emails, role, ownAddresses(), query, cap)
          .filter((item) => !seen.has(item.address) && !suppressedSuggestions.has(item.address))
        out.push(...history.slice(0, cap - out.length))
      }
      return out
    },
    async getMailOverview(query) {
      // Same scope rules as the core (app/overview.rs): inbox mail that is not
      // archived; starred unread outside junk and trash.
      const now = Date.now()
      const accountIds = query.accountIds
      const scopedMail = accountIds == null ? emails : emails.filter((row) => accountIds.includes(row.summary.accountId))
      const role = (email: EmailDetail) => folders.find((folder) => folder.id === email.summary.folderId)?.role
      const newestFirst = (a: EmailDetail, b: EmailDetail) => b.summary.receivedAt.localeCompare(a.summary.receivedAt) || b.summary.id.localeCompare(a.summary.id)
      const inbox = scopedMail
        .filter((email) => role(email) === 'inbox' && !email.summary.archived && !email.summary.snoozedUntil && !isBlockedSummary(email.summary))
        .sort(newestFirst)
      const since = query.since == null ? null : Date.parse(query.since)
      if (since != null && Number.isNaN(since)) throw new MailxClientError({ code: 'validation', field: 'since', message: '配置参数无效。' })
      const fresh = since == null ? [] : inbox.filter((email) => Date.parse(email.summary.receivedAt) > since)
      const perAccount = new Map<string, number>()
      for (const email of fresh) perAccount.set(email.summary.accountId, (perAccount.get(email.summary.accountId) ?? 0) + 1)
      const within = (email: EmailDetail, ms: number) => Date.parse(email.summary.receivedAt) >= now - ms
      // A stand-in for the core's detector: only the mock's own wording.
      const code = (email: EmailDetail) => {
        const text = email.summary.bodyState === 'ready' ? email.body?.text ?? '' : email.summary.preview
        return /(?:验证码|verification code)\D{0,6}(\d{4,8})/i.exec(`${email.summary.subject}\n${text}`)?.[1] ?? null
      }
      // Subjects the core's `is_candidate_subject` would admit (the mock's own wording).
      const candidateSubject = (subject: string) => /验证码|verification|sign[ -]?in|log ?in|登录|verify/i.test(subject) && !/^(re|fwd?|回复|转发)[:：]/i.test(subject)
      const shown = inbox.filter((email) => within(email, 15 * 60_000)).flatMap((email) => code(email) ? [email] : []).slice(0, 3)
      return structuredClone({
        newMail: {
          total: fresh.length,
          accounts: [...perAccount].sort(([a], [b]) => a.localeCompare(b)).map(([accountId, count]) => ({ accountId, count })),
          latest: fresh.slice(0, 5).map((email) => email.summary),
          senders: mockSenders(fresh, 1),
        },
        unreadSenders: mockSenders(inbox.filter((email) => !email.summary.isRead), 3),
        starredUnread: scopedMail.filter((email) => email.summary.isStarred && !email.summary.isRead && !isBlockedSummary(email.summary) && role(email) !== 'junk' && role(email) !== 'trash').length,
        priorityUnread: inbox.filter((email) => !email.summary.isRead && isPrioritySummary(email.summary)).length,
        focusedUnread: inbox
          .filter((email) => !email.summary.isRead && isInMainListSummary(email.summary, now))
          .slice(0, 6)
          .map((email) => summaryWithRules(email.summary)),
        categoryUnread: {
          notifications: inbox.filter((email) => !email.summary.isRead && !isInMainListSummary(email.summary, now) && effectiveCategoryOf(email.summary) === 'notifications').length,
          newsletters: inbox.filter((email) => !email.summary.isRead && !isInMainListSummary(email.summary, now) && effectiveCategoryOf(email.summary) === 'newsletters').length,
        },
        categoryUnreads: [...mailCategories]
          .filter((c) => c.enabled && c.foldInFocused)
          .sort((a, b) => a.sortOrder - b.sortOrder)
          .map((c): CategoryUnreadItem => ({
            category: c.id,
            unread: inbox.filter((email) => !email.summary.isRead && !isInMainListSummary(email.summary, now) && effectiveCategoryOf(email.summary) === c.id).length,
          }))
          .filter((item) => item.unread > 0),
        verificationCodes: inbox.filter((email) => within(email, 15 * 60_000)).flatMap((email) => {
          const found = code(email)
          return found ? [{ emailId: email.summary.id, accountId: email.summary.accountId, folderId: email.summary.folderId, from: email.summary.from, code: found, receivedAt: email.summary.receivedAt, bodyState: email.summary.bodyState }] : []
        }).slice(0, 3),
        codeCandidates: inbox
          .filter((email) => within(email, 15 * 60_000) && !shown.includes(email) && candidateSubject(email.summary.subject))
          .slice(0, 5)
          .map((email) => ({ emailId: email.summary.id, accountId: email.summary.accountId, folderId: email.summary.folderId, from: email.summary.from, receivedAt: email.summary.receivedAt, bodyState: email.summary.bodyState })),
        recentAttachments: inbox.filter((email) => email.summary.hasAttachment && within(email, 7 * 86_400_000)).slice(0, 5).map((email) => ({
          email: email.summary,
          // Names are known once the body is cached, as in the core.
          fileNames: email.summary.bodyState === 'ready' ? email.attachments.filter((part) => !part.isInline).map((part) => part.filename ?? '').filter(Boolean) : [],
        })),
        ...(query.dayStarts == null ? {} : {
          activity: mockActivity(scopedMail, role, ownAddresses(), query.dayStarts, now),
        }),
        generatedAt: new Date(now).toISOString(),
      })
    },
    async getEmail(emailId) {
      const email = emails.find((row) => row.summary.id === emailId)
      if (!email) throw notFound()
      return readerDetail(email)
    },
    async getConversation(emailId): Promise<ConversationPage> {
      const email = emails.find((row) => row.summary.id === emailId)
      if (!email) throw notFound()
      const seedRole = folders.find((folder) => folder.id === email.summary.folderId)?.role
      const includeBlocked = seedRole === 'junk' || seedRole === 'trash' || isBlockedSummary(email.summary)
      // The mock has no threading headers: group by subject within the account.
      const key = normalizedSubject(email.summary.subject)
      const related = key
        ? emails.filter((row) =>
            row.summary.accountId === email.summary.accountId
            && normalizedSubject(row.summary.subject) === key
            && (includeBlocked || !isBlockedSummary(row.summary)),
          )
        : [email]
      const messages = related
        .map((row) => structuredClone(summaryWithRules(row.summary)))
        .sort((a, b) => a.receivedAt.localeCompare(b.receivedAt) || a.id.localeCompare(b.id))
      return { messages, possiblyIncomplete: false }
    },
    async getEmailHeaderInsights(emailId): Promise<EmailHeaderInsights> {
      const email = emails.find((row) => row.summary.id === emailId)
      if (!email) throw notFound()
      if (email.summary.bodyState !== 'ready') {
        return {
          available: false,
          senderDate: null,
          auth: { authservId: null, spf: null, dkim: null, dmarc: null },
          origin: { kind: 'unavailable', clientIp: null, clientIpHeader: null, relayProvider: null, relayHost: null },
          hops: [],
          hopsTruncated: false,
          messageId: null,
          returnPath: null,
          userAgent: null,
          rawHeaders: '',
          rawHeadersTruncated: false,
        }
      }
      const fromDomain = email.summary.from.address.split('@')[1]?.toLowerCase() ?? 'example.com'
      const recipient = email.to[0]?.address ?? 'me@example.com'
      const receivedIso = email.summary.receivedAt
      const parsedDate = new Date(receivedIso)
      const localDate = Number.isNaN(parsedDate.getTime())
        ? '2026-12-23 18:15:00'
        : new Date(parsedDate.getTime() + 8 * 3600_000).toISOString().replace('T', ' ').slice(0, 19)
      const relayHost = `mail-relay.${fromDomain}`
      const rawHeaders = [
        `Authentication-Results: mx.mailx.example; spf=pass smtp.mailfrom=${email.summary.from.address}; dkim=pass header.d=${fromDomain}; dmarc=pass header.from=${fromDomain}`,
        `Received: from ${relayHost} (${relayHost} [209.85.220.41]) by mx.mailx.example with ESMTPS; ${parsedDate.toUTCString()}`,
        `Date: ${parsedDate.toUTCString()}`,
        `From: ${email.summary.from.name ? `${email.summary.from.name} <${email.summary.from.address}>` : email.summary.from.address}`,
        `To: ${recipient}`,
        `Subject: ${email.summary.subject}`,
        `Message-ID: <${email.summary.id}@${fromDomain}>`,
        `Return-Path: <${email.summary.from.address}>`,
      ].join('\n')
      return {
        available: true,
        senderDate: {
          sentAtUtc: receivedIso,
          senderLocalTime: localDate,
          utcOffsetMinutes: 480,
          utcOffsetLabel: 'UTC+08:00',
          localZoneKnown: true,
        },
        auth: {
          authservId: 'mx.mailx.example',
          spf: { status: 'pass', detail: email.summary.from.address },
          dkim: { status: 'pass', detail: fromDomain },
          dmarc: { status: 'pass', detail: fromDomain },
        },
        origin: {
          kind: 'providerRelay',
          clientIp: null,
          clientIpHeader: null,
          relayProvider: fromDomain.includes('gmail') ? 'Google Mail' : null,
          relayHost,
        },
        hops: [
          {
            hop: 1,
            fromHost: relayHost,
            byHost: 'mx.mailx.example',
            withProtocol: 'ESMTPS',
            ip: '209.85.220.41',
            timestampUtc: receivedIso,
          },
        ],
        hopsTruncated: false,
        messageId: `<${email.summary.id}@${fromDomain}>`,
        returnPath: `<${email.summary.from.address}>`,
        userAgent: null,
        rawHeaders,
        rawHeadersTruncated: false,
      }
    },
    async fetchBody(emailId) {
      const email = emails.find((row) => row.summary.id === emailId)
      if (!email) throw notFound()
      // Like the core: a full body also settles the row's preview.
      if (email.summary.bodyState !== 'ready') {
        email.summary.bodyState = 'ready'
        email.summary.preview = (email.body?.text ?? '').replace(/\s+/g, ' ').slice(0, 120)
        email.summary.previewState = 'ready'
        email.summary.offlineState = 'offlineReady'
      }
      return readerDetail(email)
    },
    setFlag: async (emailId, flag, wanted) => applyFlag(emailId, flag, wanted),
    async setFlags(emailIds, flag, wanted) {
      const ids = [...new Set(emailIds)]
      if (ids.length === 0 || ids.length > 500) throw new MailxClientError({ code: 'validation', message: '一次只能处理 1 到 500 封邮件。', field: null })
      const results = []
      for (const emailId of ids) {
        const email = emails.find((row) => row.summary.id === emailId)
        // Like the core: a local sent copy reports notFound; one failure leaves the rest alone.
        if (!email || email.summary.localOnly) {
          results.push({ emailId, outcome: 'failed' as const, code: 'notFound' as const })
          continue
        }
        results.push({ emailId, outcome: applyFlag(emailId, flag, wanted), code: null })
      }
      return { results }
    },
    async listMailCategories(request?: ListMailCategoriesRequest) {
      const scopedInbox = emails.filter((row) => {
        if (row.summary.localOnly || row.summary.archived || row.summary.snoozedUntil || row.summary.setAside || isBlockedSummary(row.summary)) return false
        const folder = folders.find((f) => f.id === row.summary.folderId)
        if (folder?.role !== 'inbox') return false
        if (request?.accountId && row.summary.accountId !== request.accountId) return false
        if (request?.accountIds != null && !request.accountIds.includes(row.summary.accountId)) return false
        return true
      })
      return [...mailCategories]
        .sort((a, b) => a.sortOrder - b.sortOrder)
        .map((cat): MailCategoryDef => {
          const matched = scopedInbox.filter((row) => effectiveCategoryOf(row.summary) === cat.id)
          return structuredClone({
            ...cat,
            inboxUnreadCount: matched.filter((row) => !row.summary.isRead).length,
            inboxTotalCount: matched.length,
          })
        })
    },
    async createMailCategory(request: CreateMailCategoryRequest) {
      const name = request.name.trim()
      const color = request.color.trim().toLowerCase()
      if (!name || name.length > 48) {
        throw new MailxClientError({ code: 'validation', message: '分类名称无效。', field: 'name' })
      }
      if (!/^#[0-9a-f]{6}$/.test(color)) {
        throw new MailxClientError({ code: 'validation', message: '颜色格式无效。', field: 'color' })
      }
      if (mailCategories.some((c) => c.name && c.name.toLowerCase() === name.toLowerCase())) {
        throw new MailxClientError({ code: 'conflict', message: '已存在同名分类。', field: 'name' })
      }
      const nowIso = new Date().toISOString()
      const sortOrder = mailCategories.reduce((max, c) => Math.max(max, c.sortOrder), 0) + 10
      const created: Omit<MailCategoryDef, 'inboxUnreadCount' | 'inboxTotalCount'> = {
        id: randomUuid(),
        isBuiltin: false,
        name,
        icon: request.icon,
        color,
        sortOrder,
        enabled: true,
        foldInFocused: request.foldInFocused ?? true,
        muteNotifications: request.muteNotifications ?? false,
        ...(request.autoRule ? { autoRule: structuredClone(request.autoRule) } : {}),
        createdAt: nowIso,
        updatedAt: nowIso,
      }
      mailCategories.push(created)
      if (request.applyToExisting && created.autoRule) {
        for (const row of emails) {
          if (matchesMockAutoRule(created.autoRule, row.summary)) {
            messageAutoCategories.set(row.summary.id, created.id)
          }
        }
      }
      emitCategoryChange()
      return structuredClone({ ...created, inboxUnreadCount: 0, inboxTotalCount: 0 })
    },
    async updateMailCategory(request: UpdateMailCategoryRequest) {
      const target = mailCategories.find((c) => c.id === request.id)
      if (!target) {
        throw new MailxClientError({ code: 'notFound', message: '分类不存在。', field: null })
      }
      if (request.name !== undefined) target.name = request.name.trim()
      if (request.icon !== undefined) target.icon = request.icon
      if (request.color !== undefined) target.color = request.color.trim().toLowerCase()
      if (request.enabled !== undefined && target.id !== 'personal') target.enabled = request.enabled
      if (request.foldInFocused !== undefined && target.id !== 'personal') target.foldInFocused = request.foldInFocused
      if (request.muteNotifications !== undefined && target.id !== 'personal') target.muteNotifications = request.muteNotifications
      if (request.autoRule !== undefined && target.id !== 'personal') {
        target.autoRule = request.autoRule ? structuredClone(request.autoRule) : undefined
      }
      target.updatedAt = new Date().toISOString()
      if (request.applyToExisting) {
        for (const [id, assigned] of messageAutoCategories.entries()) {
          if (assigned === target.id) messageAutoCategories.delete(id)
        }
        if (target.enabled && target.autoRule) {
          for (const row of emails) {
            if (matchesMockAutoRule(target.autoRule, row.summary)) {
              messageAutoCategories.set(row.summary.id, target.id)
            }
          }
        }
      }
      emitCategoryChange()
      return structuredClone({ ...target, inboxUnreadCount: 0, inboxTotalCount: 0 })
    },
    async deleteMailCategory(id: string) {
      const idx = mailCategories.findIndex((c) => c.id === id && !c.isBuiltin)
      if (idx < 0) {
        throw new MailxClientError({ code: 'validation', message: '无法删除此分类。', field: 'id' })
      }
      mailCategories.splice(idx, 1)
      for (const [eid, cat] of messageCategoryOverrides.entries()) {
        if (cat === id) messageCategoryOverrides.delete(eid)
      }
      for (const [eid, cat] of messageAutoCategories.entries()) {
        if (cat === id) messageAutoCategories.delete(eid)
      }
      for (const [addr, rule] of senderRules.entries()) {
        if (rule.categoryOverride === id) {
          rule.categoryOverride = null
          if (!rule.isPriority && !rule.isBlocked && !rule.showInMainList) senderRules.delete(addr)
        }
      }
      emitCategoryChange()
    },
    async reorderMailCategories(categoryIds: MailCategory[]) {
      const ordered = ['personal', ...categoryIds.filter((id) => id !== 'personal')]
      ordered.forEach((id, idx) => {
        const cat = mailCategories.find((c) => c.id === id)
        if (cat) cat.sortOrder = idx * 10
      })
      emitCategoryChange()
      return this.listMailCategories()
    },
    async setEmailsCategory(request: SetEmailsCategoryRequest): Promise<SetEmailsCategoryOutcome> {
      const previousOverrides: PreviousEmailCategoryOverride[] = []
      let processedCount = 0
      let changedCount = 0
      const changedIds: string[] = []
      for (const emailId of request.emailIds) {
        const row = emails.find((e) => e.summary.id === emailId)
        if (!row) continue
        processedCount += 1
        const prev = messageCategoryOverrides.get(emailId) ?? null
        previousOverrides.push({ emailId, category: prev })
        if (prev !== request.category) {
          if (request.category) messageCategoryOverrides.set(emailId, request.category)
          else messageCategoryOverrides.delete(emailId)
          changedCount += 1
          changedIds.push(emailId)
        }
      }
      if (changedCount > 0) emitCategoryChange(changedIds)
      return { processedCount, changedCount, previousOverrides }
    },
    async restoreEmailsCategory(request: RestoreEmailsCategoryRequest) {
      const changedIds: string[] = []
      for (const entry of request.entries) {
        if (entry.category) messageCategoryOverrides.set(entry.emailId, entry.category)
        else messageCategoryOverrides.delete(entry.emailId)
        changedIds.push(entry.emailId)
      }
      if (changedIds.length > 0) emitCategoryChange(changedIds)
    },
    async listMailTags(accountIds) {
      return structuredClone(listMockTags(accountIds))
    },
    async createMailTag(request: CreateMailTagRequest) {
      const name = request.name.trim()
      const color = request.color.trim().toLowerCase()
      // eslint-disable-next-line no-control-regex
      if (!name || name.length > 64 || /[\u0000-\u001f\u007f-\u009f]/.test(name)) {
        throw new MailxClientError({ code: 'validation', message: '标签名无效。', field: 'name' })
      }
      if (!/^#[0-9a-f]{6}$/.test(color)) {
        throw new MailxClientError({ code: 'validation', message: '颜色格式无效。', field: 'color' })
      }
      if (mailTags.some((tag) => tag.name.toLowerCase() === name.toLowerCase())) {
        throw new MailxClientError({ code: 'conflict', message: '已存在同名标签。', field: 'name' })
      }
      const timestamp = new Date().toISOString()
      const sortOrder = mailTags.reduce((max, tag) => Math.max(max, tag.sortOrder), -1) + 1
      const created = { id: randomUuid(), name, color, sortOrder, createdAt: timestamp, updatedAt: timestamp }
      mailTags.push(created)
      emitTagChange()
      return { ...created, unreadCount: 0, totalCount: 0 }
    },
    async updateMailTag(request: UpdateMailTagRequest) {
      const existing = mailTags.find((tag) => tag.id === request.id)
      if (!existing) throw notFound()
      const nextName = request.name !== undefined ? request.name.trim() : existing.name
      const nextColor = request.color !== undefined ? request.color.trim().toLowerCase() : existing.color
      // eslint-disable-next-line no-control-regex
      if (!nextName || nextName.length > 64 || /[\u0000-\u001f\u007f-\u009f]/.test(nextName)) {
        throw new MailxClientError({ code: 'validation', message: '标签名无效。', field: 'name' })
      }
      if (!/^#[0-9a-f]{6}$/.test(nextColor)) {
        throw new MailxClientError({ code: 'validation', message: '颜色格式无效。', field: 'color' })
      }
      if (mailTags.some((tag) => tag.id !== existing.id && tag.name.toLowerCase() === nextName.toLowerCase())) {
        throw new MailxClientError({ code: 'conflict', message: '已存在同名标签。', field: 'name' })
      }
      existing.name = nextName
      existing.color = nextColor
      existing.updatedAt = new Date().toISOString()
      emitTagChange()
      return structuredClone(listMockTags().find((tag) => tag.id === existing.id)!)
    },
    async deleteMailTag(id) {
      const index = mailTags.findIndex((tag) => tag.id === id)
      if (index < 0) throw notFound()
      mailTags.splice(index, 1)
      for (const attached of emailTagSets.values()) attached.delete(id)
      emitTagChange()
    },
    async reorderMailTags(tagIds) {
      const seen = new Set<string>()
      for (const id of tagIds) {
        if (seen.has(id)) throw new MailxClientError({ code: 'validation', message: '重复的标签顺序。', field: 'tagIds' })
        if (!mailTags.some((tag) => tag.id === id)) throw notFound()
        seen.add(id)
      }
      const rest = mailTags
        .slice()
        .sort((a, b) => a.sortOrder - b.sortOrder)
        .map((tag) => tag.id)
        .filter((id) => !seen.has(id))
      const fullOrder = [...tagIds, ...rest]
      const timestamp = new Date().toISOString()
      fullOrder.forEach((id, order) => {
        const tag = mailTags.find((item) => item.id === id)
        if (tag) {
          tag.sortOrder = order
          tag.updatedAt = timestamp
        }
      })
      emitTagChange()
      return structuredClone(listMockTags())
    },
    async listMailRules() {
      return structuredClone([...mailRules].sort((a, b) => a.sortOrder - b.sortOrder || a.createdAt.localeCompare(b.createdAt)))
    },
    async upsertMailRule(request: UpsertMailRuleRequest) {
      const name = request.name.trim()
      if (!name) throw new MailxClientError({ code: 'validation', message: '规则名称不能为空。', field: 'name' })
      const now = new Date().toISOString()
      const existing = request.id ? mailRules.find((r) => r.id === request.id) : undefined
      if (existing) {
        existing.name = name
        existing.enabled = request.enabled
        existing.accountId = request.accountId
        existing.matchMode = request.matchMode
        existing.conditions = structuredClone(request.conditions)
        existing.actions = structuredClone(request.actions)
        existing.stopProcessing = request.stopProcessing
        existing.updatedAt = now
        return structuredClone(existing)
      }
      const created: MailRule = {
        id: request.id ?? randomUuid(),
        name,
        enabled: request.enabled,
        sortOrder: mailRules.reduce((max, r) => Math.max(max, r.sortOrder), -1) + 1,
        accountId: request.accountId,
        matchMode: request.matchMode,
        conditions: structuredClone(request.conditions),
        actions: structuredClone(request.actions),
        stopProcessing: request.stopProcessing,
        hitCount: 0,
        lastHitAt: null,
        unresolvedFolderName: null,
        createdAt: now,
        updatedAt: now,
      }
      mailRules.push(created)
      return structuredClone(created)
    },
    async deleteMailRule(id: string) {
      const idx = mailRules.findIndex((r) => r.id === id)
      if (idx < 0) return false
      mailRules.splice(idx, 1)
      return true
    },
    async reorderMailRules(ruleIds: string[]) {
      const order = new Map(ruleIds.map((id, idx) => [id, idx]))
      mailRules.forEach((rule) => {
        const next = order.get(rule.id)
        if (next !== undefined) rule.sortOrder = next
      })
      return structuredClone([...mailRules].sort((a, b) => a.sortOrder - b.sortOrder))
    },
    async previewMailRule(): Promise<MailRulePreview> {
      return { totalMatched: 0, actionableCount: 0, capped: false, samples: [] }
    },
    async runMailRule(): Promise<MailRuleRunOutcome> {
      return { matchedCount: 0, appliedCount: 0, capped: false }
    },
    async generateMailRuleDraft(request: AiMailRuleDraftRequest): Promise<AiMailRuleDraftResult> {
      const instruction = request.instruction.trim()
      return {
        needsConsent: false,
        draft: {
          name: instruction.slice(0, 40) || 'AI Rule',
          accountId: request.current?.accountId ?? null,
          matchMode: request.current?.matchMode ?? 'all',
          conditions: request.current?.conditions.length
            ? request.current.conditions
            : [{ field: 'subject', op: 'contains', values: [instruction || 'newsletter'] }],
          tagIds: request.current?.tagIds ?? [],
          newTagNames: request.current?.pendingNewTags ?? [],
          skipInbox: request.current?.skipInbox ?? true,
          moveToFolderId: request.current?.moveToFolderId ?? null,
          markRead: request.current?.markRead ?? true,
          markStarred: request.current?.markStarred ?? false,
          muteNotification: request.current?.muteNotification ?? true,
          moveToTrash: request.current?.moveToTrash ?? false,
          setCategory: request.current?.setCategory ?? null,
          stopProcessing: request.current?.stopProcessing ?? true,
        },
      }
    },
    async setEmailTags(request: SetEmailTagsRequest, partial = false): Promise<SetEmailTagsOutcome> {
      const addIds = [...new Set(request.addTagIds)]
      const removeIds = [...new Set(request.removeTagIds)]
      if ((addIds.length === 0 && removeIds.length === 0) || request.emailIds.length === 0) {
        throw new MailxClientError({ code: 'validation', message: '标签更新参数无效。', field: 'tagIds' })
      }
      for (const tagId of [...addIds, ...removeIds]) {
        if (!mailTags.some((tag) => tag.id === tagId)) throw notFound()
      }
      let processedCount = 0
      let changedCount = 0
      const skippedIds: string[] = []
      const changedEmails: string[] = []
      const changedAccounts = new Set<string>()
      for (const emailId of new Set(request.emailIds)) {
        const row = emails.find((item) => item.summary.id === emailId)
        if (!row) {
          if (partial) {
            skippedIds.push(emailId)
            continue
          }
          throw notFound()
        }
        processedCount += 1
        const set = emailTagSets.get(emailId) ?? new Set<string>()
        let changed = false
        for (const tagId of addIds) {
          if (!set.has(tagId)) {
            set.add(tagId)
            changed = true
          }
        }
        for (const tagId of removeIds) {
          if (set.delete(tagId)) changed = true
        }
        emailTagSets.set(emailId, set)
        if (changed) {
          changedCount += 1
          changedEmails.push(emailId)
          changedAccounts.add(row.summary.accountId)
        }
      }
      if (changedCount > 0) emitTagChange(changedEmails, [...changedAccounts], changedCount)
      return { processedCount, changedCount, skippedIds }
    },
    async markScopeRead(scope, accountIds) {
      const excludedRoles = new Set(['junk', 'trash', 'drafts', 'sent'])
      const isSnoozed = (row: EmailDetail) => Boolean(row.summary.snoozedUntil)
      let targets: EmailDetail[]
      if (scope.kind === 'folder') {
        const root = folders.find((folder) => folder.id === scope.folderId)
        if (!root) throw notFound()
        if (root.role === 'drafts' || root.role === 'sent') {
          throw new MailxClientError({ code: 'validation', message: '该文件夹不支持全部标为已读。', field: null })
        }
        const isChildAllowed = (role: string) => {
          if (root.role === 'junk') return role !== 'trash' && role !== 'drafts' && role !== 'sent'
          if (root.role === 'trash') return role !== 'junk' && role !== 'drafts' && role !== 'sent'
          return !excludedRoles.has(role)
        }
        const subtree = new Set<string>([root.id])
        let added = true
        while (added) {
          added = false
          for (const folder of folders) {
            if (folder.parentId && subtree.has(folder.parentId) && !subtree.has(folder.id) && isChildAllowed(folder.role)) {
              subtree.add(folder.id)
              added = true
            }
          }
        }
        const eligible = new Set(
          folders
            .filter((folder) => subtree.has(folder.id) && folder.selectable)
            .map((folder) => folder.id),
        )
        targets = emails.filter((row) => !row.summary.localOnly && !row.summary.isRead && eligible.has(row.summary.folderId) && !row.summary.archived && !isSnoozed(row) && !row.summary.setAside && (root.role === 'junk' || root.role === 'trash' || !isBlockedSummary(row.summary)))
      } else if (scope.kind === 'account') {
        if (!accounts.some((account) => account.id === scope.accountId)) throw notFound()
        const eligible = new Set(
          folders
            .filter((folder) => folder.accountId === scope.accountId && folder.selectable && !excludedRoles.has(folder.role))
            .map((folder) => folder.id),
        )
        targets = emails.filter((row) => !row.summary.localOnly && !row.summary.isRead && row.summary.accountId === scope.accountId && eligible.has(row.summary.folderId) && !isSnoozed(row) && !row.summary.setAside && !isBlockedSummary(row.summary))
      } else if (scope.kind === 'archived') {
        if (scope.accountId && !accounts.some((account) => account.id === scope.accountId)) throw notFound()
        const inboxes = new Set(
          folders
            .filter((folder) => folder.role === 'inbox' && folder.selectable && folder.origin === 'remote' && (!scope.accountId || folder.accountId === scope.accountId))
            .map((folder) => folder.id),
        )
        targets = emails.filter((row) => !row.summary.localOnly && !row.summary.isRead && row.summary.archived && inboxes.has(row.summary.folderId) && !isBlockedSummary(row.summary))
      } else if (scope.kind === 'setAside') {
        if (scope.accountId && !accounts.some((account) => account.id === scope.accountId)) throw notFound()
        const inboxes = new Set(
          folders
            .filter((folder) => folder.role === 'inbox' && folder.selectable && folder.origin === 'remote' && (!scope.accountId || folder.accountId === scope.accountId))
            .map((folder) => folder.id),
        )
        targets = emails.filter((row) => !row.summary.localOnly && !row.summary.isRead && Boolean(row.summary.setAside) && inboxes.has(row.summary.folderId) && !isBlockedSummary(row.summary))
      } else if (scope.kind === 'inboxCategory') {
        if (scope.accountId && !accounts.some((account) => account.id === scope.accountId)) throw notFound()
        const inboxes = new Set(
          folders
            .filter((folder) => folder.role === 'inbox' && folder.selectable && folder.origin === 'remote' && (!scope.accountId || folder.accountId === scope.accountId))
            .map((folder) => folder.id),
        )
        targets = emails.filter((row) =>
          !row.summary.localOnly
          && !row.summary.isRead
          && !row.summary.archived
          && !isSnoozed(row)
          && !row.summary.setAside
          && !isBlockedSummary(row.summary)
          && inboxes.has(row.summary.folderId)
          && effectiveCategoryOf(row.summary) === scope.category
          && (!scope.focusedOnly || !isInMainListSummary(row.summary)),
        )
      } else if (scope.kind === 'tag') {
        if (!mailTags.some((tag) => tag.id === scope.tagId)) throw notFound()
        targets = emails.filter((row) => {
          if (row.summary.localOnly || row.summary.isRead || isBlockedSummary(row.summary)) return false
          if (!emailTagSets.get(row.summary.id)?.has(scope.tagId)) return false
          const role = folders.find((folder) => folder.id === row.summary.folderId)?.role
          return role !== 'junk' && role !== 'trash'
        })
      } else {
        if (!['inbox', 'archive', 'junk', 'trash'].includes(scope.role)) {
          throw new MailxClientError({ code: 'validation', message: '该视图不支持全部标为已读。', field: null })
        }
        const matchingFolders = new Set(
          folders
            .filter((folder) => folder.role === scope.role && folder.selectable && folder.origin === 'remote')
            .map((folder) => folder.id),
        )
        targets = emails.filter((row) => !row.summary.localOnly && !row.summary.isRead && matchingFolders.has(row.summary.folderId) && (scope.role !== 'inbox' || (!row.summary.archived && !isSnoozed(row) && !row.summary.setAside)) && (scope.role === 'junk' || scope.role === 'trash' || !isBlockedSummary(row.summary)))
      }
      const changed: EmailDetail[] = []
      for (const email of targets) {
        if (accountIds && !accountIds.includes(email.summary.accountId)) continue
        if (applyFlag(email.summary.id, 'read', true) !== 'unchanged') {
          if (email.summary.snoozePending) email.summary.snoozePending = false
          changed.push(email)
        }
      }
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.slice(0, 500).map((email) => email.summary.id),
          source: 'user',
          kind: 'flags',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
      return { changedCount: changed.length }
    },
    onFlagWriteBack: () => () => undefined,
    async deleteEmails(emailIds, confirmedPermanent, partial = false) {
      const requested = [...new Set(emailIds)]
      if (requested.length === 0) throw new MailxClientError({ code: 'validation', message: '没有要删除的邮件。', field: null })
      const find = (id: string) => emails.find((row) => row.summary.id === id && !row.summary.localOnly)
      const skippedIds = partial ? requested.filter((id) => !find(id)) : []
      if (partial && skippedIds.length === requested.length) throw notFound()
      const picked = requested.filter((id) => !skippedIds.includes(id)).map(find)
      // Like the core: outside Trash a message moves there; in Trash, or in an
      // account without one, it goes for good and needs the user's yes.
      const plans = picked.map((email) => {
        if (!email) throw notFound()
        const source = folders.find((folder) => folder.id === email.summary.folderId)
        const trash = source?.role === 'trash'
          ? undefined
          : folders.find((folder) => folder.accountId === email.summary.accountId && folder.role === 'trash')
        return { email, trash }
      })
      const permanent = plans.some((plan) => !plan.trash)
      if (permanent && !confirmedPermanent) throw new MailxClientError({ code: 'confirmationRequired', message: '永久删除前需要确认。', field: null })
      if (settings.settings.mail.markReadOnArchiveOrDelete) {
        for (const { email, trash } of plans) {
          if (trash && !email.summary.isRead) applyFlag(email.summary.id, 'read', true)
        }
      }
      for (const { email } of plans) emails.splice(emails.indexOf(email), 1)
      const batchId = randomUuid()
      const timer = setTimeout(() => {
        pendingDeletions.delete(batchId)
        for (const { email, trash } of plans) {
          if (!trash) continue
          email.summary.folderId = trash.id
          emails.push(email)
        }
      }, MOCK_DELETE_UNDO_MS)
      pendingDeletions.set(batchId, { timer, emails: plans.map((plan) => plan.email) })
      return { batchId, undoUntil: new Date(Date.now() + MOCK_DELETE_UNDO_MS).toISOString(), permanent, skippedIds }
    },
    async getVerificationCode(emailId) {
      if (!emails.some((email) => email.summary.id === emailId)) throw notFound()
      const code = verificationCodes.get(emailId)
      return code ? { emailId, state: 'ready', code, recognitionId: `mock-code:${emailId}` }
        : { emailId, state: 'notFound', code: null, recognitionId: null }
    },
    async copyVerificationCode(emailId, recognitionId) {
      const email = emails.find((row) => row.summary.id === emailId)
      if (!email || !verificationCodes.has(emailId) || recognitionId !== `mock-code:${emailId}`) throw notFound()
      // Browser demonstration only: this acknowledges the synthetic copy without
      // reading or writing the visitor's real clipboard.
      const source = folders.find((folder) => folder.id === email.summary.folderId)
      let markedRead = false
      if (settings.settings.mail.markVerificationMailReadAfterCopy && !email.summary.localOnly && !email.summary.isRead) {
        applyFlag(email.summary.id, 'read', true)
        markedRead = true
      }
      const base = { emailId, accountId: email.summary.accountId, markedRead }
      if (!settings.settings.mail.trashVerificationMailAfterCopy) return { ...base, cleanup: 'disabled', deletion: null }
      const trash = source?.role === 'trash' ? undefined : folders.find((folder) => folder.accountId === email.summary.accountId && folder.role === 'trash' && folder.selectable)
      if (!trash) return { ...base, cleanup: 'unavailable', deletion: null }
      emails.splice(emails.indexOf(email), 1)
      const batchId = randomUuid()
      verificationDeletions.add(batchId)
      const timer = setTimeout(() => {
        pendingDeletions.delete(batchId)
        verificationDeletions.delete(batchId)
        email.summary.folderId = trash.id
        emails.push(email)
      }, MOCK_DELETE_UNDO_MS)
      pendingDeletions.set(batchId, { timer, emails: [email] })
      return { ...base, cleanup: 'queued', deletion: { batchId, undoUntil: new Date(Date.now() + MOCK_DELETE_UNDO_MS).toISOString(), permanent: false, skippedIds: [] } }
    },
    async undoVerificationCodeDelete(batchId) {
      const pending = verificationDeletions.has(batchId) ? pendingDeletions.get(batchId) : undefined
      if (!pending) throw notFound()
      clearTimeout(pending.timer)
      pendingDeletions.delete(batchId)
      verificationDeletions.delete(batchId)
      emails.push(...pending.emails)
    },
    onVerificationCodeCopied: () => () => undefined,
    onVerificationCodeChanged: () => () => undefined,
    async undoDelete(batchId) {
      const pending = pendingDeletions.get(batchId)
      if (!pending) throw notFound()
      clearTimeout(pending.timer)
      pendingDeletions.delete(batchId)
      emails.push(...pending.emails)
    },
    async moveEmails(emailIds, targetFolderId, partial = false) {
      const requested = [...new Set(emailIds)]
      if (requested.length === 0) throw new MailxClientError({ code: 'validation', message: '没有要移动的邮件。', field: null })
      const target = folders.find((folder) => folder.id === targetFolderId)
      if (!target) throw notFound()
      if (!target.selectable || target.role === 'drafts') throw new MailxClientError({ code: 'validation', message: '不能移动到这个文件夹。', field: null })
      const movable = (id: string) => emails.find((row) => row.summary.id === id && !row.summary.localOnly
        && !pendingMoves.has(id) && row.summary.folderId !== targetFolderId
        && folders.find((folder) => folder.id === row.summary.folderId)?.role !== 'drafts')
      const skippedIds = partial ? requested.filter((id) => !movable(id)) : []
      if (partial && skippedIds.length === requested.length) throw notFound()
      const picked = requested.filter((id) => !skippedIds.includes(id)).map((id) => {
        const email = movable(id)
        if (!email) throw notFound()
        if (email.summary.accountId !== target.accountId) throw new MailxClientError({ code: 'validation', message: '只能移动同一账号的邮件。', field: null })
        return email
      })
      const batchId = randomUuid()
      const moved = picked.map((email) => ({ email, source: email.summary.folderId }))
      for (const { email } of moved) {
        email.summary.folderId = targetFolderId
        pendingMoves.set(email.summary.id, batchId)
        if (target.role === 'inbox') email.summary.archived = false
      }
      // A folder on this device has no server to wait for: the move is done and
      // there is nothing to take back.
      if (target.origin === 'local') {
        for (const { email } of moved) pendingMoves.delete(email.summary.id)
        return { batchId, undoUntil: new Date().toISOString(), undoable: false, serverCopiesGone: 0, skippedIds }
      }
      const timer = setTimeout(() => {
        moveBatches.delete(batchId)
        for (const { email } of moved) pendingMoves.delete(email.summary.id)
      }, MOCK_DELETE_UNDO_MS)
      moveBatches.set(batchId, { timer, moved })
      return { batchId, undoUntil: new Date(Date.now() + MOCK_DELETE_UNDO_MS).toISOString(), undoable: true, serverCopiesGone: 0, skippedIds }
    },
    async undoMove(batchId) {
      const batch = moveBatches.get(batchId)
      if (!batch) throw notFound()
      clearTimeout(batch.timer)
      moveBatches.delete(batchId)
      for (const { email, source } of batch.moved) {
        email.summary.folderId = source
        pendingMoves.delete(email.summary.id)
      }
    },
    onMoves: () => () => undefined,
    moveBatches: async () => ({ batches: [], next: null }),
    moveDetails: async () => ({ items: [], next: null }),
    claimMoveNotice: async () => (false),
    recheckMove: async () => (false),
    saveMoveOriginal: async () => (null),
    discardMoveFlag: async () => (false),
    clearMovePin: async () => (false),
    async archiveEmails(emailIds, partial = false) {
      return changeArchive(emailIds, true, false, partial)
    },
    async archiveInboxCategory(request: ArchiveInboxCategoryRequest) {
      if (request.accountId && !accounts.some((account) => account.id === request.accountId)) throw notFound()
      const inboxes = new Set(
        folders
          .filter((folder) => folder.role === 'inbox' && folder.selectable && folder.origin === 'remote' && (!request.accountId || folder.accountId === request.accountId))
          .map((folder) => folder.id),
      )
      const matching = emails.filter((row) =>
        !row.summary.localOnly
        && !row.summary.archived
        && !row.summary.snoozedUntil
        && !row.summary.setAside
        && !isBlockedSummary(row.summary)
        && inboxes.has(row.summary.folderId)
        && (request.accountIds == null || request.accountIds.includes(row.summary.accountId))
        && effectiveCategoryOf(row.summary) === request.category
        && (!request.focusedOnly || !isInMainListSummary(row.summary)),
      )
      if (matching.length === 0) {
        return { processedCount: 0, changedCount: 0, undoToken: null, skippedIds: [] }
      }
      return changeArchive(matching.map((row) => row.summary.id), true, false, false)
    },
    async listSubscriptions(request: ListSubscriptionsRequest = {}): Promise<SubscriptionSummary[]> {
      const excludedRoles = new Set(['junk', 'trash', 'drafts', 'sent'])
      const eligibleFolderIds = new Set(
        folders
          .filter((folder) => folder.selectable && !excludedRoles.has(folder.role))
          .map((folder) => folder.id),
      )
      const localAccounts = new Set(
        accounts.filter((a) => a.authentication.kind === 'local').map((a) => a.id),
      )
      const ownAddresses = new Set(
        accounts
          .filter((a) => a.authentication.kind !== 'local')
          .map((a) => a.emailAddress.trim().toLowerCase()),
      )
      const allowedAccounts = request.accountId
        ? new Set([request.accountId])
        : request.accountIds
          ? new Set(request.accountIds)
          : null
      const cutoff30d = Date.now() - 30 * 24 * 3600 * 1000
      const buckets = new Map<string, {
        accountId: string
        senderAddress: string
        senderName: string | null
        totalCount: number
        unreadCount: number
        recent30dCount: number
        latestReceivedAt: string | null
        sampleEmailId: string | null
        unsubscribeEmailId: string | null
        hasValidUnsub: boolean
        hasNewsletter: boolean
        capabilities: SubscriptionSummary['capabilities']
      }>()
      for (const row of emails) {
        const s = row.summary
        if (s.localOnly || localAccounts.has(s.accountId) || !eligibleFolderIds.has(s.folderId)) continue
        if (allowedAccounts && !allowedAccounts.has(s.accountId)) continue
        const addr = s.from.address.trim().toLowerCase()
        if (!addr || ownAddresses.has(addr)) continue
        const key = `${s.accountId}:${addr}`
        const acc = buckets.get(key) ?? {
          accountId: s.accountId,
          senderAddress: addr,
          senderName: s.from.name?.trim() || null,
          totalCount: 0,
          unreadCount: 0,
          recent30dCount: 0,
          latestReceivedAt: null,
          sampleEmailId: null,
          unsubscribeEmailId: null,
          hasValidUnsub: false,
          hasNewsletter: false,
          capabilities: { oneClick: false, webUrl: null, webIsHttp: false, mailtoUrl: null },
        }
        acc.totalCount += 1
        if (!s.isRead) acc.unreadCount += 1
        if (Date.parse(s.receivedAt) >= cutoff30d) acc.recent30dCount += 1
        if (!acc.senderName && s.from.name?.trim()) acc.senderName = s.from.name.trim()
        if (!acc.latestReceivedAt || s.receivedAt > acc.latestReceivedAt) {
          acc.latestReceivedAt = s.receivedAt
          acc.sampleEmailId = s.id
        }
        if (effectiveCategoryOf(s) === 'newsletters') acc.hasNewsletter = true
        if (row.unsubscribe && (row.unsubscribe.webUrl || row.unsubscribe.mailtoUrl)) {
          const oneClick = Boolean(row.unsubscribe.oneClick && row.unsubscribe.webUrl?.startsWith('https://'))
          if (!acc.hasValidUnsub || (!acc.capabilities.oneClick && oneClick)) {
            acc.hasValidUnsub = true
            acc.unsubscribeEmailId = s.id
            acc.capabilities = {
              oneClick,
              webUrl: row.unsubscribe.webUrl,
              webIsHttp: Boolean(row.unsubscribe.webUrl?.startsWith('http://')),
              mailtoUrl: row.unsubscribe.mailtoUrl,
            }
          }
        }
        buckets.set(key, acc)
      }
      const remaining = new Map(subscriptionStates)
      const items: SubscriptionSummary[] = []
      for (const [key, acc] of buckets) {
        const saved = remaining.get(key)
        remaining.delete(key)
        if (!acc.hasValidUnsub && !acc.hasNewsletter && !saved) continue
        const state: SubscriptionState = saved ? 'unsubscribed' : 'active'
        const resumed = Boolean(
          saved
          && acc.latestReceivedAt
          && Date.parse(acc.latestReceivedAt) > Date.parse(saved.unsubscribedAt) + 48 * 3600 * 1000,
        )
        items.push({
          accountId: acc.accountId,
          senderAddress: acc.senderAddress,
          senderName: acc.senderName,
          totalCount: acc.totalCount,
          unreadCount: acc.unreadCount,
          recent30dCount: acc.recent30dCount,
          latestReceivedAt: acc.latestReceivedAt,
          sampleEmailId: acc.sampleEmailId,
          unsubscribeEmailId: acc.unsubscribeEmailId,
          capabilities: acc.capabilities,
          state,
          method: saved?.method ?? null,
          unsubscribedAt: saved?.unsubscribedAt ?? null,
          resumedAfterUnsubscribe: resumed,
          isBlocked: senderRules.get(acc.senderAddress)?.isBlocked ?? false,
        })
      }
      for (const [key, saved] of remaining) {
        const sep = key.indexOf(':')
        const accountId = key.slice(0, sep)
        const senderAddress = key.slice(sep + 1)
        if (localAccounts.has(accountId)) continue
        if (allowedAccounts && !allowedAccounts.has(accountId)) continue
        items.push({
          accountId,
          senderAddress,
          senderName: null,
          totalCount: 0,
          unreadCount: 0,
          recent30dCount: 0,
          latestReceivedAt: null,
          sampleEmailId: null,
          unsubscribeEmailId: null,
          capabilities: { oneClick: false, webUrl: null, webIsHttp: false, mailtoUrl: null },
          state: 'unsubscribed',
          method: saved.method,
          unsubscribedAt: saved.unsubscribedAt,
          resumedAfterUnsubscribe: false,
          isBlocked: senderRules.get(senderAddress)?.isBlocked ?? false,
        })
      }
      return items.sort((a, b) => b.totalCount - a.totalCount || (b.latestReceivedAt ?? '').localeCompare(a.latestReceivedAt ?? ''))
    },
    async unsubscribeOneClick(request: OneClickUnsubscribeRequest): Promise<OneClickUnsubscribeOutcome> {
      const key = `${request.accountId}:${request.senderAddress.trim().toLowerCase()}`
      const unsubscribedAt = new Date().toISOString()
      subscriptionStates.set(key, { method: 'oneClickPost', unsubscribedAt })
      return { status: 'completed', httpStatus: 200, failure: null, unsubscribedAt }
    },
    async setSubscriptionState(request: SetSubscriptionStateRequest): Promise<void> {
      const key = `${request.accountId}:${request.senderAddress.trim().toLowerCase()}`
      if (request.state === 'active') subscriptionStates.delete(key)
      else subscriptionStates.set(key, { method: request.method ?? 'manualMarked', unsubscribedAt: new Date().toISOString() })
    },
    async cleanupSubscriptions(request: CleanupSubscriptionsRequest): Promise<SubscriptionCleanupOutcome> {
      const targetSet = new Set(request.targets.map((t) => `${t.accountId}:${t.senderAddress.trim().toLowerCase()}`))
      const excludedRoles = new Set(['junk', 'trash', 'drafts', 'sent'])
      const eligibleFolderIds = new Set(
        folders.filter((f) => f.selectable && !excludedRoles.has(f.role)).map((f) => f.id),
      )
      const matching = emails.filter((row) =>
        !row.summary.localOnly
        && eligibleFolderIds.has(row.summary.folderId)
        && targetSet.has(`${row.summary.accountId}:${row.summary.from.address.trim().toLowerCase()}`),
      )
      if (request.action === 'archive') {
        const inboxes = new Set(folders.filter((f) => f.role === 'inbox' && f.selectable).map((f) => f.id))
        const toArchive = matching.filter((row) => !row.summary.archived && inboxes.has(row.summary.folderId))
        if (toArchive.length === 0) {
          return { action: 'archive', changedCount: 0, skippedNoTrashCount: 0, archiveUndoToken: null, deletion: null }
        }
        const receipt = changeArchive(toArchive.map((row) => row.summary.id), true, false, false)
        return { action: 'archive', changedCount: receipt.changedCount, skippedNoTrashCount: 0, archiveUndoToken: receipt.undoToken, deletion: null }
      }
      const plans: Array<{ email: EmailDetail; trash: Folder }> = []
      let skippedNoTrashCount = 0
      for (const row of matching) {
        const trash = folders.find((f) => f.accountId === row.summary.accountId && f.role === 'trash' && f.selectable)
        if (!trash) { skippedNoTrashCount += 1; continue }
        plans.push({ email: row, trash })
      }
      if (plans.length === 0) {
        return { action: 'trash', changedCount: 0, skippedNoTrashCount, archiveUndoToken: null, deletion: null }
      }
      for (const { email } of plans) emails.splice(emails.indexOf(email), 1)
      const batchId = randomUuid()
      const timer = setTimeout(() => {
        pendingDeletions.delete(batchId)
        for (const { email, trash } of plans) {
          email.summary.folderId = trash.id
          emails.push(email)
        }
      }, MOCK_DELETE_UNDO_MS)
      pendingDeletions.set(batchId, { timer, emails: plans.map((p) => p.email) })
      return {
        action: 'trash',
        changedCount: plans.length,
        skippedNoTrashCount,
        archiveUndoToken: null,
        deletion: { batchId, undoUntil: new Date(Date.now() + MOCK_DELETE_UNDO_MS).toISOString(), permanent: false, skippedIds: [] },
      }
    },
    async unarchiveEmails(emailIds, partial = false) {
      return changeArchive(emailIds, false, false, partial)
    },
    async migrateLocalArchives(scope?: string | { accountId?: string | null; accountIds?: string[] | null } | null) {
      let allowedAccountIds: Set<string> | null = null
      if (typeof scope === 'string') {
        allowedAccountIds = new Set([scope])
      } else if (scope && typeof scope === 'object') {
        if (scope.accountId != null && scope.accountIds != null) {
          throw new MailxClientError({ code: 'validation', message: '不能同时指定 accountId 和 accountIds。', field: 'accountIds' })
        }
        if (scope.accountId != null) {
          allowedAccountIds = new Set([scope.accountId])
        } else if (scope.accountIds != null) {
          allowedAccountIds = new Set(scope.accountIds)
        }
      }
      const eligible = emails.filter((row) => {
        if (row.summary.localOnly || !row.summary.archived) return false
        if (allowedAccountIds && !allowedAccountIds.has(row.summary.accountId)) return false
        const folder = folders.find((f) => f.id === row.summary.folderId)
        if (!folder || folder.origin !== 'remote' || folder.role !== 'inbox') return false
        return effectiveMockArchiveMode(row.summary.accountId) === 'server'
          && Boolean(serverArchiveFolderOf(row.summary.accountId))
      })
      const batch = eligible.slice(0, 500)
      const remainingCount = Math.max(0, eligible.length - batch.length)
      const touchedFolders = new Set<string>()
      const movedIds: string[] = []
      const movedAccounts = new Set<string>()
      for (const row of batch) {
        const target = serverArchiveFolderOf(row.summary.accountId)
        if (!target) continue
        touchedFolders.add(row.summary.folderId)
        touchedFolders.add(target.id)
        row.summary.folderId = target.id
        row.summary.archived = false
        movedIds.push(row.summary.id)
        movedAccounts.add(row.summary.accountId)
      }
      for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
      if (movedIds.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...movedAccounts],
          emailIds: movedIds,
          source: 'user',
          kind: 'archive',
          changedCount: movedIds.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
      return { movedCount: movedIds.length, remainingCount }
    },
    async undoArchive(undoToken) {
      const receipt = archiveReceipts.get(undoToken)
      if (!receipt || receipt.expires <= Date.now()) throw notFound()
      archiveReceipts.delete(undoToken)
      const changed: EmailDetail[] = []
      const touchedFolders = new Set<string>()
      for (const entry of receipt.entries) {
        const email = emails.find((row) => row.summary.id === entry.emailId)
        if (!email) continue
        touchedFolders.add(email.summary.folderId)
        touchedFolders.add(entry.prevFolderId)
        email.summary.folderId = entry.prevFolderId
        email.summary.archived = entry.prevArchived
        email.summary.isRead = entry.prevIsRead
        email.summary.setAside = entry.prevSetAside
        email.summary.snoozedUntil = entry.prevSnoozedUntil
        email.summary.snoozeAwakenedAt = entry.prevSnoozeAwakenedAt
        email.summary.snoozePending = entry.prevSnoozePending
        changed.push(email)
      }
      for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.map((email) => email.summary.id),
          source: 'user',
          kind: 'undoArchive',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
    },
    async setAsideEmails(emailIds, partial = false) {
      return changeSetAside(emailIds, true, partial)
    },
    async unsetAsideEmails(emailIds, partial = false) {
      return changeSetAside(emailIds, false, partial)
    },
    async undoSetAside(undoToken) {
      const receipt = setAsideReceipts.get(undoToken)
      if (!receipt || receipt.expires <= Date.now()) throw notFound()
      setAsideReceipts.delete(undoToken)
      const changed: EmailDetail[] = []
      const touchedFolders = new Set<string>()
      for (const entry of receipt.entries) {
        const email = emails.find((row) => row.summary.id === entry.emailId)
        if (!email) continue
        email.summary.setAside = entry.setAside ? true : undefined
        email.summary.archived = entry.archived
        email.summary.snoozedUntil = entry.snoozedUntil
        email.summary.snoozeAwakenedAt = entry.snoozeAwakenedAt
        email.summary.snoozePending = entry.snoozePending
        changed.push(email)
        touchedFolders.add(email.summary.folderId)
      }
      for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.map((email) => email.summary.id),
          source: 'user',
          kind: 'undoSetAside',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
    },
    async snoozeEmails(emailIds, snoozedUntil, partial = false) {
      return changeSnooze(emailIds, snoozedUntil, partial)
    },
    async unsnoozeEmails(emailIds, partial = false) {
      return changeSnooze(emailIds, null, partial)
    },
    async undoSnooze(undoToken) {
      const receipt = snoozeReceipts.get(undoToken)
      if (!receipt || receipt.expires <= Date.now()) throw notFound()
      snoozeReceipts.delete(undoToken)
      const changed: EmailDetail[] = []
      const touchedFolders = new Set<string>()
      for (const entry of receipt.entries) {
        const email = emails.find((row) => row.summary.id === entry.emailId)
        if (!email) continue
        email.summary.snoozedUntil = entry.snoozedUntil
        email.summary.snoozeAwakenedAt = entry.snoozeAwakenedAt
        email.summary.snoozePending = entry.snoozePending
        email.summary.archived = entry.archived
        email.summary.setAside = entry.setAside
        changed.push(email)
        touchedFolders.add(email.summary.folderId)
      }
      for (const folderId of touchedFolders) recomputeFolderUnreadCounts(folderId)
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.map((email) => email.summary.id),
          source: 'user',
          kind: 'undoSnooze',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
    },
    async acknowledgeSnooze(emailIds) {
      const changed: EmailDetail[] = []
      for (const id of emailIds) {
        const email = emails.find((row) => row.summary.id === id)
        if (email?.summary.snoozePending) {
          email.summary.snoozePending = undefined
          changed.push(email)
        }
      }
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.map((email) => email.summary.id),
          source: 'user',
          kind: 'snoozeAwakened',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
    },
    async watchReplyEmails(emailIds, dueAt, partial = false) {
      return changeWatchReply(emailIds, dueAt, partial)
    },
    async unwatchReplyEmails(emailIds, partial = false) {
      return changeWatchReply(emailIds, null, partial)
    },
    async undoWatchReply(undoToken) {
      const receipt = watchReplyReceipts.get(undoToken)
      if (!receipt || receipt.expires <= Date.now()) throw notFound()
      watchReplyReceipts.delete(undoToken)
      const changed: EmailDetail[] = []
      for (const entry of receipt.entries) {
        const email = emails.find((row) => row.summary.id === entry.emailId)
        if (!email) continue
        email.summary.watchReplyUntil = entry.watchReplyUntil
        email.summary.watchReplyOverdueAt = entry.watchReplyOverdueAt
        email.summary.watchReplyPending = entry.watchReplyPending
        changed.push(email)
      }
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.map((email) => email.summary.id),
          source: 'user',
          kind: 'undoWatchReply',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
    },
    async listReminders(accountIds) {
      return buildRemindersSnapshot(accountIds)
    },
    async dismissReminders({ reminderIds = [], emailIds = [] }) {
      const changed: EmailDetail[] = []
      const targetEmailIds = new Set(emailIds)
      for (const reminderId of reminderIds) {
        const idx = reminderId.lastIndexOf(':i:')
        if (idx >= 0) targetEmailIds.add(reminderId.slice(idx + 3))
      }
      for (const id of targetEmailIds) {
        const email = emails.find((row) => row.summary.id === id)
        if (!email) continue
        let touched = false
        if (email.summary.snoozePending) {
          email.summary.snoozePending = undefined
          touched = true
        }
        if (email.summary.watchReplyPending || email.summary.watchReplyUntil) {
          email.summary.watchReplyPending = undefined
          email.summary.watchReplyOverdueAt = undefined
          email.summary.watchReplyUntil = undefined
          touched = true
        }
        if (touched) changed.push(email)
      }
      if (changed.length > 0) {
        const event: MailStateChanged = {
          accountIds: [...new Set(changed.map((email) => email.summary.accountId))],
          emailIds: changed.map((email) => email.summary.id),
          source: 'user',
          kind: 'reminderDismissed',
          changedCount: changed.length,
          undoToken: null,
        }
        for (const listener of mailStateListeners) listener(event)
      }
    },
    async snoozeReminder(reminderId, dueAt) {
      const idx = reminderId.lastIndexOf(':i:')
      if (idx < 0) throw notFound()
      const emailId = reminderId.slice(idx + 3)
      if (reminderId.startsWith('watchReply:')) {
        changeWatchReply([emailId], dueAt, false)
      } else {
        changeSnooze([emailId], dueAt, false)
      }
    },
    async setReplyDismissed(emailIds) {
      const event: MailStateChanged = {
        accountIds: accounts.map((a) => a.id),
        emailIds,
        source: 'user',
        kind: 'flags',
        changedCount: emailIds.length,
        undoToken: null,
      }
      for (const listener of mailStateListeners) listener(event)
    },
    onSnoozeDue(listener) {
      snoozeDueListeners.add(listener)
      return () => { snoozeDueListeners.delete(listener) }
    },
    onRemindersDue(listener) {
      remindersDueListeners.add(listener)
      return () => { remindersDueListeners.delete(listener) }
    },
    onMailStateChanged(listener) {
      mailStateListeners.add(listener)
      return () => { mailStateListeners.delete(listener) }
    },
    onBodyDownloadProgress: () => () => undefined,
    onDeletions: () => () => undefined,
    refreshSync: async () => undefined,
    listBackfillTasks: async () => structuredClone(backfillTasks),
    async loadOlderFolder(folderId) {
      const folder = folders.find((row) => row.id === folderId)
      if (!folder) throw notFound()
      if (!backfillTasks.some((task) => task.accountId === folder.accountId)) {
        backfillTasks.push({
          accountId: folder.accountId,
          phase: 'running',
          targetDate: '2026-07-01',
          coveredSince: '2026-09-01',
          fetched: 0,
          total: 25,
          activeFolderName: folder.name,
          failure: null,
        })
      }
      return emitBackfill()
    },
    async controlBackfill(accountId, action) {
      const index = backfillTasks.findIndex((task) => task.accountId === accountId)
      if (index >= 0) {
        if (action === 'cancel') backfillTasks.splice(index, 1)
        else backfillTasks[index] = { ...backfillTasks[index], phase: action === 'pause' ? 'paused' : 'running', failure: null }
      }
      return emitBackfill()
    },
    async focusSyncFolder() {
      return false
    },
    async notifyNetworkOnline() {},
    onBackfill(listener) {
      backfillListeners.add(listener)
      return () => { backfillListeners.delete(listener) }
    },
    getAvatar: async () => null,
    saveAttachmentArchive: async (_emailId, _attachmentIds, options) => ({
      status: 'saved' as const,
      revealToken: 'mock-reveal-archive',
      usedDefaultDirectory: Boolean(!options?.prompt && settings.settings.general.downloadDirectory && !settings.settings.general.askDownloadLocation),
      fallbackFromMissingDirectory: false,
    }),
    saveAttachment: async (_emailId, _attachmentId, options) => ({
      status: 'saved' as const,
      revealToken: 'mock-reveal-file',
      usedDefaultDirectory: Boolean(!options?.prompt && settings.settings.general.downloadDirectory && !settings.settings.general.askDownloadLocation),
      fallbackFromMissingDirectory: false,
    }),
    attachmentImagePreview: async () => new Uint8Array([
      137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 144, 119, 83, 222,
      0, 0, 0, 12, 73, 68, 65, 84, 8, 215, 99, 248, 207, 192, 0, 0, 3, 1, 1, 0, 24, 221, 141, 176, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ]).buffer,
    bodyImagePreview: async () => new Uint8Array([
      137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 144, 119, 83, 222,
      0, 0, 0, 12, 73, 68, 65, 84, 8, 215, 99, 248, 207, 192, 0, 0, 3, 1, 1, 0, 24, 221, 141, 176, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ]).buffer,
    copyBodyImage: async () => undefined,
    saveBodyImage: async () => ({
      status: 'saved',
      revealToken: 'mock-reveal-body-image',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    }),
    copyBodyImageUrl: async () => undefined,
    copyText: async (text) => {
      await writeClipboardText(text)
    },
    revealSavedAttachment: async () => undefined,
    clearImageCache: async () => undefined,
    translationStatus: async (emailId) => translationStatusOf(emailId),
    async translateEmail(emailId, targetLanguage) {
      const email = emails.find((row) => row.summary.id === emailId)
      if (!email) throw notFound()
      if (email.summary.localOnly || !email.body?.hasHtml) throw new MailxClientError({ code: 'unsupported', message: '此邮件无法翻译。', field: null })
      const config = settings.settings.translation
      if (!config.provider || !providerReady(config.provider)) throw translationFailure('translationNotConfigured')
      if (!consentedTo(config)) throw translationFailure('translationConsentRequired')
      // Preview only: a model id containing "missing" is gone at the provider.
      if (config.provider === 'ai' && (aiTranslation ?? aiDefault)?.modelId.includes('missing')) throw aiFailure('aiModelNotFound')
      // Preview only: the keyless Google channel is out of reach without a proxy, as in mainland China.
      const translationHasProxy = config.route.kind === 'proxy'
        || (config.route.kind === 'inherit' && settings.settings.network.route.kind === 'custom')
      if (config.provider === 'googleFree' && !translationHasProxy) throw translationFailure('translationNetwork')
      const target = targetLanguage ?? resolvedTarget()
      // A newer request for the same message supersedes the running one.
      translationRuns.get(emailId)?.cancel()
      const translated = await new Promise<true>((resolve, reject) => {
        const timer = setTimeout(() => { translationRuns.delete(emailId); resolve(true) }, MOCK_TRANSLATION_MS)
        translationRuns.set(emailId, { cancel: () => { clearTimeout(timer); translationRuns.delete(emailId); reject(translationFailure('translationCancelled')) } })
      })
      if (translated) {
        const source = detectLanguage(email.body?.text ?? '')
        const seed = dataset.seeds[emails.indexOf(email)]
        translations.set(translationKey(emailId, target), {
          provider: config.provider, sourceLanguage: source,
          subject: seed?.translatedSubject ?? `[${target}] ${email.summary.subject}`,
        })
      }
      return translationStatusOf(emailId, target)
    },
    cancelTranslation: async (emailId) => { translationRuns.get(emailId)?.cancel() },
    clearTranslation: async (emailId) => {
      for (const key of [...translations.keys()]) if (key.startsWith(`${emailId}|`)) translations.delete(key)
    },
    clearTranslations: async () => { translations.clear() },
    translationCacheStats: async () => {
      const count = new Set([...translations.keys()].map((key) => key.split('|')[0])).size
      return { count, bytes: count * 41_000 }
    },
    translationKeys: async () => MOCK_TRANSLATION_KEYS.map((provider) => ({ provider, configured: translationSecrets.has(provider) })),
    setTranslationKey: async (provider, key) => {
      if (!MOCK_TRANSLATION_KEYS.includes(provider)) throw new MailxClientError({ code: 'validation', message: '配置参数无效。', field: 'translation.provider' })
      if (!key.trim()) throw new MailxClientError({ code: 'validation', message: '配置参数无效。', field: 'key' })
      translationSecrets.set(provider, key.trim())
      return MOCK_TRANSLATION_KEYS.map((id) => ({ provider: id, configured: translationSecrets.has(id) }))
    },
    removeTranslationKey: async (provider) => {
      translationSecrets.delete(provider)
      return MOCK_TRANSLATION_KEYS.map((id) => ({ provider: id, configured: translationSecrets.has(id) }))
    },
    translationProxyPassword: async () => ({ configured: proxyPassword !== null }),
    setTranslationProxyPassword: async (password) => {
      // Not trimmed: a password may start or end with a space.
      if (!password || /\p{Cc}/u.test(password)) throw new MailxClientError({ code: 'validation', message: '配置参数无效。', field: 'translation.route.password' })
      proxyPassword = password
      return { configured: true }
    },
    removeTranslationProxyPassword: async () => {
      proxyPassword = null
      return { configured: false }
    },
    // Browser preview only: a key containing "bad" is refused, so the failure text can be seen.
    testTranslation: async () => {
      await new Promise((resolve) => setTimeout(resolve, IS_TEST_ENV ? 5 : 500))
      const { provider, route } = settings.settings.translation
      if (!provider || !providerReady(provider)) throw translationFailure('translationNotConfigured')
      const translationHasProxy = route.kind === 'proxy'
        || (route.kind === 'inherit' && settings.settings.network.route.kind === 'custom')
      if (provider === 'googleFree' && !translationHasProxy) throw translationFailure('translationNetwork')
      const key = translationSecrets.get(provider) ?? ''
      if (key.includes('bad')) throw translationFailure('translationKeyRejected')
      if (route.kind === 'proxy' && (route.host.includes('bad') || (route.username !== '' && proxyPassword?.includes('bad')))) throw translationFailure('translationProxy')
      return { translated: resolvedTarget().startsWith('zh') ? '你好，这是一条测试。' : 'Hello, this is a test.' }
    },
    aiState: async () => aiState(),
    aiSaveConnection: async (request) => {
      if (!request.name.trim() || !/^https?:\/\/[^/\s]+/.test(request.baseUrl)) throw new MailxClientError({ code: 'validation', message: '配置参数无效。', field: 'baseUrl' })
      if (request.id !== null && !aiConnections.some((connection) => connection.id === request.id)) throw aiFailure('aiNotConfigured')
      if (request.verify) { await aiDelay(); aiCheckKey(request.id, request.apiKey) }
      const id = request.id ?? randomUuid()
      const existing = aiConnections.find((connection) => connection.id === id)
      const headerNames = request.headers !== undefined ? request.headers.map((entry) => entry.name.trim()).filter(Boolean) : existing?.headerNames ?? []
      const saved = {
        id,
        providerId: request.providerId,
        name: request.name.trim(),
        protocol: request.protocol,
        baseUrl: request.baseUrl.replace(/\/+$/, ''),
        useProxy: request.useProxy,
        headerNames,
        models: existing?.models ?? [],
      }
      aiConnections = request.id === null ? [...aiConnections, saved] : aiConnections.map((connection) => connection.id === id ? saved : connection)
      if (request.apiKey === '') aiKeys.delete(id)
      else if (request.apiKey !== null) aiKeys.set(id, request.apiKey)
      if (request.verify) aiCachedModels.set(id, { fetchedAt: new Date().toISOString(), models: clone(MOCK_AI_MODELS) })
      return { state: aiState(), connectionId: id, models: request.verify ? clone(MOCK_AI_MODELS) : null }
    },
    aiRemoveConnection: async (id) => {
      aiConnections = aiConnections.filter((connection) => connection.id !== id)
      aiKeys.delete(id)
      aiCachedModels.delete(id)
      if (aiDefault?.connectionId === id) aiDefault = null
      if (aiTranslation?.connectionId === id) aiTranslation = null
      return aiState()
    },
    aiSaveModel: async (request) => {
      const idx = aiConnections.findIndex((connection) => connection.id === request.connectionId)
      if (idx === -1) throw aiFailure('aiNotConfigured')
      const current = aiConnections[idx]
      const list = current.models ?? []
      const models = list.some((m) => m.id === request.model.id)
        ? list.map((m) => m.id === request.model.id ? request.model : m)
        : [...list, request.model]
      aiConnections = aiConnections.map((connection, i) => i === idx ? { ...connection, models } : connection)
      return aiState()
    },
    aiRemoveModel: async (connectionId, modelId) => {
      const idx = aiConnections.findIndex((connection) => connection.id === connectionId)
      if (idx === -1) throw aiFailure('aiNotConfigured')
      aiConnections = aiConnections.map((connection, i) => i === idx ? { ...connection, models: (connection.models ?? []).filter((m) => m.id !== modelId) } : connection)
      return aiState()
    },
    aiSetDefaultModel: async (model) => {
      if (model && !aiConnections.some((connection) => connection.id === model.connectionId)) throw aiFailure('aiNotConfigured')
      aiDefault = model
      return aiState()
    },
    aiSetTranslationModel: async (model) => {
      if (model && !aiConnections.some((connection) => connection.id === model.connectionId)) throw aiFailure('aiNotConfigured')
      aiTranslation = model
      return aiState()
    },
    aiSetRoute: async (route) => { aiRoute = route; return aiState() },
    aiSetProxyPassword: async (password) => {
      if (!password || /\p{Cc}/u.test(password)) throw new MailxClientError({ code: 'validation', message: '配置参数无效。', field: 'password' })
      aiProxyPassword = password
      return aiState()
    },
    aiRemoveProxyPassword: async () => { aiProxyPassword = null; return aiState() },
    aiCatalog: async () => ({ providers: clone(MOCK_AI_PROVIDERS), updatedAt: new Date().toISOString(), stale: false, refreshError: null }),
    aiListModels: async (connectionId, source) => {
      const connection = aiConnections.find(({ id }) => id === connectionId)
      if (!connection) throw aiFailure('aiNotConfigured')
      const applyOverrides = (base: import('@/generated/accounts').AiModel[], includeCustom: boolean) => {
        const configured = connection.models ?? []
        const byId = new Map(configured.map((m) => [m.id, m]))
        const seen = new Set<string>()
        const mapped = base.map((entry) => {
          seen.add(entry.id)
          const cfg = byId.get(entry.id)
          if (!cfg) return entry
          return {
            ...entry,
            name: cfg.name ?? entry.name,
            contextLength: cfg.contextLength ?? entry.contextLength,
            outputLength: cfg.outputLength ?? entry.outputLength,
            toolCall: cfg.toolCall ?? entry.toolCall,
          }
        })
        if (!includeCustom) return mapped
        const custom = configured
          .filter((cfg) => !seen.has(cfg.id))
          .map((cfg): import('@/generated/accounts').AiModel => ({
            id: cfg.id,
            name: cfg.name ?? cfg.id,
            contextLength: cfg.contextLength ?? null,
            outputLength: cfg.outputLength ?? null,
            toolCall: cfg.toolCall ?? null,
            source: 'custom',
          }))
        return [...custom, ...mapped]
      }
      if (source === 'catalog') {
        const presets = connection.providerId === 'custom' ? [] : clone(MOCK_AI_PRESETS)
        return applyOverrides(presets, false)
      }
      if (source === 'local') {
        const cached = aiCachedModels.get(connectionId)?.models
        const base = cached ?? (connection.providerId === 'custom' ? [] : clone(MOCK_AI_PRESETS))
        return applyOverrides(clone(base), true)
      }
      if (source === 'custom') {
        return applyOverrides([], true)
      }
      await aiDelay()
      aiCheckKey(connectionId, null)
      aiCachedModels.set(connectionId, { fetchedAt: new Date().toISOString(), models: clone(MOCK_AI_MODELS) })
      return applyOverrides(clone(MOCK_AI_MODELS), (connection.models ?? []).length > 0)
    },
    aiTest: async (connectionId, modelId) => {
      await aiDelay()
      if (!aiConnections.some((connection) => connection.id === connectionId)) throw aiFailure('aiNotConfigured')
      aiCheckKey(connectionId, null)
      if (modelId.includes('missing')) throw aiFailure('aiModelNotFound')
      return { latencyMs: 1234 }
    },
    // Only the providers that are not bundled ask for an icon; a plain mark is enough to see the mask at work.
    aiProviderIcon: async (providerId) => providerId === 'groq' || providerId === 'mistral'
      ? { mimeType: 'image/svg+xml', data: btoa('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 2 22 20H2z"/></svg>') } : null,
    prepareBody: async (emailId, _images, translation) => {
      if (translation !== undefined && !translations.has(translationKey(emailId, translation))) throw notFound()
      return { documentToken: randomUuid() }
    },
    printEmails: async () => ({ printToken: randomUuid() }),
    prepareDraftBody: async (draftId, expectedRevision) => {
      const draft = requireDraft(draftId)
      if (draft.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '草稿已被修改，请重新加载后重试。', field: null })
      return { documentToken: randomUuid() }
    },
    releaseBody: async () => undefined,
    bodyDelivered: async () => true,
    imageStatus: async () => [],
    retryImages: async () => ({ documentToken: randomUuid() }),
    bodyLinks: async (_emailId, documentToken) => ({ documentToken, links: [] }),
    requestLink: async () => { throw notFound() },
    openLink: async () => { throw notFound() },
    copyLink: async () => ({ kind: 'web' }),
    openContextLink: async () => ({ mailto: null }),
    linkKind: async () => ({ kind: 'web' }),
    onLinkRequest: () => () => undefined,
    getCalendarItems: async () => [],
    listDocumentActions: async (_emailId, documentToken) => ({ documentToken, items: [] }),
    onActionItemRequest: () => () => undefined,
    setActionItemStatus: async () => undefined,
    openActionItemCalendar: async () => 'saved',
    saveActionItemIcs: async () => 'saved',
    copyActionItemText: async () => undefined,
    getActionItemCapabilities: async () => ({ calendarWrite: false, remindersWrite: false }),
    addActionItemNative: async () => 'unsupported',
    openCalendarPrivacySettings: async () => undefined,
    // A browser has no notification center or sound device to drive.
    testNotification: async () => undefined,
    previewSound: async () => undefined,
    onNotificationOpen: () => () => undefined,
    async createDraft(request) {
      const fixed = settings.settings.compose.defaultAccountId
      const lastSender = outbox.recentSenders().find((id) => accounts.some((a) => a.id === id))
      // Like the core: an address without an account picks the account that has it.
      const owner = request.accountId == null && request.senderAddress != null
        ? senderAccount(request.senderAddress)
        : undefined
      const accountId = request.accountId ?? owner ?? (accounts.some((a) => a.id === fixed) ? fixed : lastSender ?? accounts[0]?.id)
      if (!accountId || !accounts.some((a) => a.id === accountId)) throw notFound()
      const known = draftsByMutation.get(request.clientMutationId)
      if (known && drafts.has(known)) return clone(drafts.get(known)!)
      const given = mockDraftBody(request.bodyHtml)
      const hasBody = given.bodyText.trim() !== ''
      const senderAddress = draftSender(accountId, request.senderAddress)
      const template = startingTemplate(accountId, senderAddress, 'new', request.template, hasBody)
      const merged = mergeTemplateRecipients('new', request.to, request.cc, request.bcc, undefined, template)
      const values = variableValues(accountId, senderAddress, merged.to, null)
      const unsigned = template ? mockDraftBody(`${mockFillVariables(template.bodyHtml, values)}${hasBody ? given.bodyHtml : ''}`) : given
      const subject = request.subject.trim() || !template ? request.subject : mockFillSubject(template.subject, values)
      const signature = startingSignature(accountId, senderAddress, 'new', request.signature)
      const body = signature ? mockDraftBody(replaceSignatureBlock(unsigned.bodyHtml, signature)) : unsigned
      const draft = newDraft({
        accountId, senderAddress, kind: 'new', origin: 'user', sourceEmailId: null,
        to: merged.to, cc: merged.cc, bcc: merged.bcc, templateRecipients: merged.templateRecipients,
        subject, ...body, inReplyTo: null, references: null,
        templateId: template?.id ?? null,
      }, signature)
      placeTemplateFiles(draft, template)
      draft.untouchedFingerprint = hasBody || request.subject.trim()
        ? null
        : untouchedFingerprint(subject, body.bodyHtml, templateFiles(draft), activeTemplateRecipients(draft))
      draftsByMutation.set(request.clientMutationId, draft.id)
      return clone(draft)
    },
    async createDraftFrom(request) {
      const known = draftsByMutation.get(request.clientMutationId)
      if (known && drafts.has(known)) return clone(drafts.get(known)!)
      const email = emails.find((row) => row.summary.id === request.emailId)
      if (!email) throw notFound()
      // `new` here means "edit the message as a brand-new mail" (as in the core).
      const editAsNew = request.kind === 'new'
      const base = email.summary.subject.replace(/^(回复|转发)：/, '')
      const reply = !editAsNew && request.kind !== 'forward'
      const original = mockPlainToHtml(email.body?.text ?? '')
      const quoted = editAsNew
        ? original
        : reply
          ? `<p></p>${mockPlainToHtml(`${email.summary.from.name ?? email.summary.from.address} 写道：`)}<blockquote>${original}</blockquote>`
          : `<p></p>${mockPlainToHtml(`---------- 转发的邮件 ----------\n发件人：${email.summary.from.address}\n日期：${email.summary.receivedAt}\n主题：${email.summary.subject}\n收件人：${email.to.map((address) => address.address).join(', ')}`)}${original}`
      const subject = editAsNew ? email.summary.subject : `${reply ? '回复' : '转发'}：${base}`
      // The address the message came from or reached, else the account default.
      const own = currentIdentities().filter((identity) => identity.accountId === email.summary.accountId)
      const from = pickRecipientIdentity(own, email.summary.accountId, [email.summary.from.address])
      const followUp = from && (!from.identity.isWildcard || email.summary.localOnly
        || folders.some((folder) => folder.id === email.summary.folderId && folder.role === 'sent')
        || outbox.hasAcceptedSender(email.summary.accountId, email.summary.from.address))
      const reached = editAsNew
        ? (followUp ? from : null)
        : followUp ? from : pickRecipientIdentity(own, email.summary.accountId, recipientsOf(email))
      const senderAddress = draftSender(email.summary.accountId, request.senderAddress ?? reached?.address)
      const template = editAsNew && request.template === undefined
        ? null
        : startingTemplate(email.summary.accountId, senderAddress, request.kind, request.template, false)
      const signature = editAsNew && request.signature === undefined
        ? null
        : startingSignature(email.summary.accountId, senderAddress, request.kind, request.signature)
      const excluded = own.filter((identity) => !identity.isWildcard).map((identity) => identity.address)
      if (senderAddress) excluded.push(senderAddress)
      const seen = new Set<string>()
      const others = (list: MailAddress[]) => list.filter(({ address }) => {
        const key = address.toLowerCase()
        if (!isValidAddress(address) || seen.has(key) || excluded.some((own) => sameAddress(own, address) || sameAddress(own, withoutSenderTag(address)))) return false
        seen.add(key)
        return true
      })
      const to = editAsNew ? [...email.to] : reply ? others(email.replyTo.length ? email.replyTo : [email.summary.from]) : []
      if (reply && (request.kind === 'replyAll' || !to.length)) to.push(...others(email.to))
      const cc = editAsNew ? [...email.cc] : request.kind === 'replyAll' ? others(email.cc) : []
      const merged = mergeTemplateRecipients(request.kind, to, cc, [], undefined, template, excluded)
      const values = variableValues(email.summary.accountId, senderAddress, merged.to, email.summary.id)
      const intro = template ? mockFillVariables(template.bodyHtml, values) : ''
      const body = mockDraftBody(editAsNew
        ? `${intro}${signature ? replaceSignatureBlock(quoted, signature) : quoted}`
        : (signature ? replaceSignatureBlock(intro, signature) : intro) + quoted)
      const draft = newDraft({
        accountId: email.summary.accountId, senderAddress, kind: request.kind, origin: 'user', sourceEmailId: email.summary.id,
        ...(reply ? { sourceSubject: email.summary.subject } : {}),
        threadDetached: false,
        to: merged.to, cc: merged.cc, bcc: merged.bcc, templateRecipients: merged.templateRecipients,
        subject, ...body, inReplyTo: null, references: null,
        templateId: template?.id ?? null,
      }, signature)
      placeTemplateFiles(draft, template)
      draft.untouchedFingerprint = editAsNew ? null : untouchedFingerprint(subject, body.bodyHtml, templateFiles(draft), activeTemplateRecipients(draft))
      draftsByMutation.set(request.clientMutationId, draft.id)
      return clone(draft)
    },
    async listDrafts(accountId = null) {
      return [...drafts.values()].filter((d) => (!accountId || d.accountId === accountId) && !lockedDrafts.has(d.id))
        .filter((d) => hasUserRecipients(d)
          || d.attachments.some((a) => !a.inline && !a.fromTemplate)
          || ((d.to.length + d.cc.length + d.bcc.length > 0 || d.subject.trim() !== '' || d.bodyText.trim() !== '' || templateFiles(d) > 0)
            && !(d.kind === 'new' && draftIsUntouched(d.subject, d.bodyHtml, d.untouchedFingerprint, templateFiles(d), activeTemplateRecipients(d)))))
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt) || b.id.localeCompare(a.id)).map(summary)
    },
    async getDraft(id) { return clone(requireDraft(id)) },
    async updateDraft(request) {
      const draft = requireDraft(request.id)
      if (request.accountId && !accounts.some((account) => account.id === request.accountId)) throw notFound()
      if (lockedDrafts.has(draft.id)) throw new MailxClientError({ code: 'draftLocked', message: '草稿已进入发送队列，不能修改。', field: null })
      if (draft.revision !== request.expectedRevision) throw new MailxClientError({ code: 'conflict', message: '草稿已被修改，请重新加载后重试。', field: null })
      const { id: _id, expectedRevision: _revision, accountId, senderAddress: requested, detachThread, ...content } = request
      void _id; void _revision
      const nextThreadDetached = detachThread !== undefined
        ? Boolean(detachThread) && (draft.kind === 'reply' || draft.kind === 'replyAll')
        : Boolean(draft.threadDetached)
      const nextAccount = accountId ?? draft.accountId
      // `null` is the primary address; omitted keeps it, or takes the new account's default.
      const senderAddress = requested === null
        ? null
        : nextAccount === draft.accountId && requested && draft.senderAddress && sameAddress(draft.senderAddress, requested)
          ? draft.senderAddress
        : requested !== undefined || nextAccount !== draft.accountId
          ? draftSender(nextAccount, requested)
          : draft.senderAddress
      const prunedRecipients = pruneTemplateRecipients({ to: request.to, cc: request.cc, bcc: request.bcc, templateRecipients: draft.templateRecipients })
      const activeRecipCount = prunedRecipients ? prunedRecipients.to.length + prunedRecipients.cc.length + prunedRecipients.bcc.length : 0
      const untouchedBefore = draftIsUntouched(request.subject, request.bodyHtml, draft.untouchedFingerprint, templateFiles(draft), activeRecipCount)
      const bodyHtml = mockFillVariables(request.bodyHtml, variableValues(nextAccount, senderAddress, request.to, draft.sourceEmailId))
      Object.assign(draft, content, mockDraftBody(bodyHtml), { accountId: nextAccount, senderAddress, templateRecipients: prunedRecipients, threadDetached: nextThreadDetached, revision: draft.revision + 1, updatedAt: new Date().toISOString() })
      if (untouchedBefore && bodyHtml !== request.bodyHtml) draft.untouchedFingerprint = untouchedFingerprint(draft.subject, draft.bodyHtml, templateFiles(draft), activeRecipCount)
      announceDraft({ draftId: draft.id, accountId: draft.accountId, change: 'updated' })
      return clone(draft)
    },
    async deleteDraft(id, expectedRevision) {
      const draft = mutableDraft(id, expectedRevision)
      drafts.delete(draft.id)
      outbox.dropDead(draft.id)
      announceDraft({ draftId: draft.id, accountId: draft.accountId, change: 'deleted' })
    },
    // The preview has no file system: each "pick" attaches the next sample file, cycling through a few sizes.
    async addAttachments(draftId, expectedRevision) {
      const draft = mutableDraft(draftId, expectedRevision)
      const sample = MOCK_ATTACHMENT_SAMPLES[mockAttachmentCursor++ % MOCK_ATTACHMENT_SAMPLES.length]
      return addMockAttachment(draft, sample)
    },
    async addDroppedAttachments() { return null },
    async addClipboardAttachments() { return null },
    async addAttachmentBytes(draftId, expectedRevision, fileName, bytes) {
      const draft = mutableDraft(draftId, expectedRevision)
      return addMockAttachment(draft, [fileName || 'attachment', 'application/octet-stream', bytes.byteLength])
    },
    async addInlineImages(draftId, expectedRevision) {
      const draft = mutableDraft(draftId, expectedRevision)
      const inserted = [addMockInline(draft, 'image.png', MOCK_PIXEL)]
      return { draft: touchDraft(draft), inserted }
    },
    async addInlineImageBytes(draftId, expectedRevision, fileName, bytes) {
      const draft = mutableDraft(draftId, expectedRevision)
      const inserted = [addMockInline(draft, fileName || 'image.png', bytes)]
      return { draft: touchDraft(draft), inserted }
    },
    async inlineImagePreview(_draftId, attachmentId) {
      const bytes = inlineBytes.get(attachmentId)
      if (!bytes) throw notFound()
      return bytes.slice().buffer
    },
    async listIdentities() { return currentIdentities() },
    async saveIdentityPrimary(request) {
      if (!accounts.some((account) => account.id === request.accountId)) throw notFound()
      const previous = primarySettings.get(request.accountId)
      primarySettings.set(request.accountId, {
        replyTo: request.replyTo === undefined ? previous?.replyTo ?? null : cleanReplyTo(request.replyTo),
        bcc: request.bcc == null ? previous?.bcc ?? [] : cleanBcc(request.bcc),
        sentFolder: sentFolder(request.accountId, request.sentFolder, previous?.sentFolder ?? null),
      })
      return emitIdentities()
    },
    async listIdentitySuggestions() { return suggestions() },
    async dismissIdentitySuggestion(accountId, value) {
      if (!accounts.some((account) => account.id === accountId)) throw notFound()
      const address = value.trim().toLowerCase()
      if (address.startsWith('*@') || !isValidAddress(address)) throw invalidIdentity('address')
      const dismissed = dismissedSuggestions.get(accountId) ?? new Set<string>()
      dismissed.add(address)
      dismissedSuggestions.set(accountId, dismissed)
      return suggestions()
    },
    async saveIdentity(request) {
      const account = accounts.find((row) => row.id === request.accountId)
      if (!account) throw notFound()
      const address = request.address.trim()
      if (!isValidIdentityAddress(address) || sameAddress(address, account.emailAddress)
        || aliases.some((alias) => alias.accountId === account.id && alias.id !== request.id && sameAddress(alias.address, address))) {
        throw invalidIdentity('address')
      }
      const replyTo = cleanReplyTo(request.replyTo)
      const existing = aliases.find((alias) => alias.id === request.id && alias.accountId === account.id)
      if (request.id && !existing) throw notFound()
      if (existing?.isDefault && address.startsWith('*@')) throw invalidIdentity('address')
      const senderName = request.senderName?.trim() || null
      if (senderName && ([...senderName].length > 128 || /\p{Cc}/u.test(senderName))) throw invalidIdentity('senderName')
      const fields = {
        address, senderName, replyTo, bcc: request.bcc == null ? existing?.bcc ?? [] : cleanBcc(request.bcc), isWildcard: address.startsWith('*@'),
        sentFolder: sentFolder(request.accountId, request.sentFolder, existing?.sentFolder ?? null),
        signature: request.signature ?? { mode: 'followAccount' as const },
        replySignature: request.replySignature ?? existing?.replySignature ?? { mode: 'auto' as const },
        hidden: request.hidden ?? false,
        template: request.template ?? existing?.template ?? [],
      }
      if (existing) {
        Object.assign(existing, fields)
      } else {
        if (aliases.filter((alias) => alias.accountId === account.id).length >= 100) throw invalidIdentity('address')
        aliases.push({ id: randomUuid(), accountId: account.id, smtp: null, isPrimary: false, isDefault: false, ...fields })
      }
      return emitIdentities()
    },
    async saveIdentitySmtp(request) {
      const alias = smtpAlias(request)
      const { smtp, password } = request
      const host = smtp.host.trim().toLowerCase().replace(/\.+$/, '')
      // URL checks the IPv6 syntax; unbracketed IPs are stored like account endpoints.
      const ipv6 = host.includes(':') && /^[a-f0-9:.]+$/.test(host) && URL.canParse('http://[' + host + ']')
      if (!ipv6 && (host.length > 253 || !host.split('.').every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label)))) throw invalidIdentity('smtp.host')
      if (!Number.isInteger(smtp.port) || smtp.port < 1 || smtp.port > 65535) throw invalidIdentity('smtp.port')
      const username = smtp.username.replace(/^[\s\u0085]+|[\s\u0085]+$/g, '') || alias.address
      if ([...username].length > 320 || /\p{Cc}/u.test(username)) throw invalidIdentity('smtp.username')
      const previous = alias.smtp
      const pin = smtp.trustedCertificate
      if (pin !== undefined && (!/^[0-9a-f]{64}$/.test(pin) || smtp.tls === 'none' ||
        (previous?.trustedCertificate === pin && (previous.host !== host || previous.tls !== smtp.tls || previous.port !== smtp.port)))) throw invalidIdentity('smtp.trustedCertificate')
      // The preview never retains the user's password; it only simulates its endpoint binding.
      const endpoint = JSON.stringify([host, smtp.port, smtp.tls, username])
      if (password.action === 'replace') {
        if (!password.value.trim() || password.value.includes('\0') || /^[*•]+$/.test(password.value) || new TextEncoder().encode(password.value).length > 16_384) throw invalidIdentity('password')
        trustedSmtpEndpoints.set(alias, endpoint)
      } else if (!previous?.passwordConfigured) throw invalidIdentity('password')
      alias.smtp = { host, port: smtp.port, tls: smtp.tls, username, ...(pin && { trustedCertificate: pin }),
        passwordConfigured: true, trust: trustedSmtpEndpoints.get(alias) === endpoint ? 'trusted' : 'needsConfirmation' }
      return emitIdentities()
    },
    async removeIdentitySmtp(target) {
      const alias = smtpAlias(target)
      alias.smtp = null
      trustedSmtpEndpoints.delete(alias)
      return emitIdentities()
    },
    async verifyIdentitySmtp(target, signal) {
      if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
      const smtp = smtpAlias(target).smtp
      if (!smtp) throw notFound()
      return verifyCredential(smtp.passwordConfigured, smtp.trust)
    },
    async deleteIdentity(id) {
      const index = aliases.findIndex((alias) => alias.id === id)
      if (index < 0) throw notFound()
      aliases.splice(index, 1)
      return emitIdentities()
    },
    async setDefaultIdentity({ accountId, identityId }) {
      if (!accounts.some((row) => row.id === accountId)) throw notFound()
      if (identityId && !aliases.some((alias) => alias.id === identityId && alias.accountId === accountId)) throw notFound()
      if (aliases.some((alias) => alias.id === identityId && alias.isWildcard)) throw invalidIdentity('identityId')
      for (const alias of aliases) if (alias.accountId === accountId) alias.isDefault = alias.id === identityId
      return emitIdentities()
    },
    onIdentitiesChanged(listener) {
      identityListeners.add(listener)
      return () => { identityListeners.delete(listener) }
    },
    openPgpState: openPgp.openPgpState,
    previewOpenPgpImport: openPgp.previewOpenPgpImport,
    importOpenPgpKeys: openPgp.importOpenPgpKeys,
    deleteOpenPgpKey: openPgp.deleteOpenPgpKey,
    exportOpenPgpPublicKey: openPgp.exportOpenPgpPublicKey,
    setOpenPgpSenderKey: openPgp.setOpenPgpSenderKey,
    decryptOpenPgpMessage: async () => ({ status: 'notEncrypted' as const }),
    saveOpenPgpAttachment: async () => ({ status: 'downloaded' as const }),
    prepareOpenPgpBody: async () => { throw new MailxClientError({ code: 'notFound', message: '账号不存在。', field: null }) },
    generateOpenPgpKey: openPgp.generateOpenPgpKey,
    setOpenPgpExpiry: openPgp.setOpenPgpExpiry,
    revokeOpenPgpKey: openPgp.revokeOpenPgpKey,
    setOpenPgpSenderDefaults: openPgp.setOpenPgpSenderDefaults,
    lookupOpenPgpKey: openPgp.lookupOpenPgpKey,
    saveOpenPgpSecretKeyBackup: openPgp.saveOpenPgpSecretKeyBackup,
    openPgpComposeStatus: openPgp.openPgpComposeStatus,
    async listSignatures() { return currentSignaturesState() },
    async saveSignature(request) {
      const name = request.name.trim()
      if (!name) throw new MailxClientError({ code: 'validation', message: '请输入签名名称。', field: 'signature.name' })
      const nowIso = new Date().toISOString()
      const id = request.id ?? randomUuid()
      const existing = request.id ? signatures.get(request.id) : undefined
      if (request.id && !existing) throw notFound()
      // Resolve the mode first: an omitted mode keeps the stored one (or starts visual), and the
      // same mode must clean the body, otherwise the mock could store HTML the core would never
      // produce for that editor mode.
      const editorMode = request.editorMode ?? existing?.editorMode ?? 'visual'
      // A source signature is saved as a fragment; its tables and inline styles are its own profile.
      const body = mockDraftBody(request.bodyHtml, { sourceSignature: editorMode === 'source', allowTables: editorMode === 'source' })
      const images = [
        ...(existing?.images ?? []),
        ...(request.stagedImages ?? []).map((img) => ({
          id: img.id,
          fileName: img.fileName,
          mediaType: img.mediaType,
          size: img.size,
          contentId: img.contentId,
        })),
      ].filter((img) => body.bodyHtml.includes(`cid:${img.contentId}`))
      signatures.set(id, {
        id,
        name,
        bodyHtml: body.bodyHtml,
        bodyText: body.bodyText,
        editorMode,
        images,
        isDefault: existing?.isDefault ?? false,
        createdAt: existing?.createdAt ?? nowIso,
        updatedAt: nowIso,
      })
      emitSignatures()
      return currentSignaturesState()
    },
    async deleteSignature(id) {
      if (!signatures.delete(id)) throw notFound()
      if (globalReplySignature.mode === 'specific' && globalReplySignature.signatureId === id) {
        globalReplySignature = { mode: 'followNew' }
      }
      for (const [accId, mode] of accountSignatures.entries()) {
        if (mode.mode === 'specific' && mode.signatureId === id) accountSignatures.delete(accId)
      }
      for (const [accId, mode] of accountReplySignatures.entries()) {
        if (mode.mode === 'specific' && mode.signatureId === id) accountReplySignatures.delete(accId)
      }
      for (const alias of aliases) {
        if (alias.signature.mode === 'specific' && alias.signature.signatureId === id) alias.signature = { mode: 'followAccount' }
        if (alias.replySignature.mode === 'specific' && alias.replySignature.signatureId === id) alias.replySignature = { mode: 'auto' }
      }
      emitSignatures()
      return currentSignaturesState()
    },
    async setDefaultSignature({ signatureId, replySelection }) {
      if (replySelection) {
        if (replySelection.mode === 'specific' && !signatures.has(replySelection.signatureId)) throw notFound()
        globalReplySignature = clone(replySelection)
      } else {
        const nextId = signatureId ?? null
        if (nextId && !signatures.has(nextId)) throw notFound()
        for (const sig of signatures.values()) {
          sig.isDefault = sig.id === nextId
        }
      }
      emitSignatures()
      return currentSignaturesState()
    },
    async setAccountDefaultSignature({ accountId, selection, replySelection }) {
      if (!accounts.some((a) => a.id === accountId)) throw notFound()
      if (selection) {
        if (selection.mode === 'followDefault') {
          accountSignatures.delete(accountId)
        } else if (selection.mode === 'none') {
          accountSignatures.set(accountId, { mode: 'none' })
        } else {
          if (!signatures.has(selection.signatureId)) throw notFound()
          accountSignatures.set(accountId, { mode: 'specific', signatureId: selection.signatureId })
        }
      }
      if (replySelection) {
        if (replySelection.mode === 'auto') {
          accountReplySignatures.delete(accountId)
        } else if (replySelection.mode === 'specific') {
          if (!signatures.has(replySelection.signatureId)) throw notFound()
          accountReplySignatures.set(accountId, { mode: 'specific', signatureId: replySelection.signatureId })
        } else {
          accountReplySignatures.set(accountId, clone(replySelection))
        }
      }
      emitSignatures()
      return currentSignaturesState()
    },
    async addSignatureImages() {
      const id = randomUuid()
      const contentId = `${id.replaceAll('-', '')}@signature.mailx.local`
      signatureImageBytes.set(id, MOCK_PIXEL)
      const staged: StagedSignatureImage = { id, fileName: 'signature.png', mediaType: 'image/png', size: MOCK_PIXEL.byteLength, contentId, blobHash: id }
      return [staged]
    },
    async addSignatureImageBytes(fileName, bytes) {
      const id = randomUuid()
      const contentId = `${id.replaceAll('-', '')}@signature.mailx.local`
      signatureImageBytes.set(id, bytes)
      return { id, fileName: fileName || 'image.png', mediaType: 'image/png', size: bytes.byteLength, contentId, blobHash: id }
    },
    async signatureImagePreview(_signatureId, imageId) {
      const bytes = signatureImageBytes.get(imageId)
      if (!bytes) throw notFound()
      return bytes.slice().buffer
    },
    onSignaturesChanged(listener) {
      signatureListeners.add(listener)
      return () => { signatureListeners.delete(listener) }
    },
    async applyDraftSignature({ draftId, expectedRevision, signatureId }) {
      const draft = mutableDraft(draftId, expectedRevision)
      const sig = signatureId ? signatures.get(signatureId) ?? null : null
      if (signatureId && !sig) throw notFound()
      const next = mockDraftBody(replaceSignatureBlock(draft.bodyHtml, sig))
      draft.bodyHtml = next.bodyHtml
      draft.bodyText = next.bodyText
      return touchDraft(draft)
    },
    async listTemplates() { return currentTemplatesState() },
    async saveTemplate(request) {
      const name = request.name.trim()
      if (!name) throw new MailxClientError({ code: 'validation', message: '请输入模板名称。', field: 'template.name' })
      const nowIso = new Date().toISOString()
      const id = request.id ?? randomUuid()
      const existing = request.id ? templates.get(request.id) : undefined
      if (request.id && !existing) throw notFound()
      const body = mockDraftBody(request.bodyHtml)
      const images = [...(existing?.images ?? []), ...(request.stagedImages ?? []).map(({ id, fileName, mediaType, size, contentId }) => ({ id, fileName, mediaType, size, contentId }))]
        .filter((img) => body.bodyHtml.includes(`cid:${img.contentId}`))
      const subject = (request.subject ?? '').trim()
      const recipients = cleanTemplateRecipients(request.to, request.cc, request.bcc)
      const kept = (existing?.attachments ?? []).filter((file) => !request.keptAttachments || request.keptAttachments.includes(file.id))
      const added = (request.stagedAttachments ?? []).map(({ id: fileId, fileName, mediaType, size }) => ({ id: fileId, fileName, mediaType, size }))
      templates.set(id, {
        id, name, subject, ...recipients, bodyHtml: body.bodyHtml, bodyText: body.bodyText, images, attachments: [...kept, ...added],
        variables: mockTemplateVariables(subject, body.bodyHtml), createdAt: existing?.createdAt ?? nowIso, updatedAt: nowIso,
      })
      emitTemplates()
      return currentTemplatesState()
    },
    async addTemplateAttachments() {
      const id = randomUuid()
      return [{ id, fileName: '周报模板.xlsx', mediaType: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', size: 48_213, blobHash: id }]
    },
    async saveTemplateFromDraft({ draftId, name, includeAttachments, includeRecipients }) {
      const draft = requireDraft(draftId)
      if (!name.trim()) throw new MailxClientError({ code: 'validation', message: '请输入模板名称。', field: 'template.name' })
      const id = randomUuid()
      const nowIso = new Date().toISOString()
      const body = mockDraftBody(mockToTemplate(mockUserRegion(draft.bodyHtml, draft.kind)))
      const recipients = includeRecipients ? cleanTemplateRecipients(draft.to, draft.cc, draft.bcc) : { to: [], cc: [], bcc: [] }
      templates.set(id, {
        id, name: name.trim(), subject: draft.kind === 'new' ? draft.subject.trim() : '', ...recipients, bodyHtml: body.bodyHtml, bodyText: body.bodyText, images: [],
        attachments: includeAttachments ? draft.attachments.filter((file) => !file.inline && file.origin !== 'forwarded').map(({ fileName, mediaType, size }) => ({ id: randomUuid(), fileName, mediaType, size })) : [],
        variables: mockTemplateVariables('', body.bodyHtml), createdAt: nowIso, updatedAt: nowIso,
      })
      emitTemplates()
      return currentTemplatesState()
    },
    async deleteTemplate(id) {
      if (!templates.delete(id)) throw notFound()
      for (const [kind, templateId] of templateDefaults.entries()) if (templateId === id) templateDefaults.delete(kind)
      for (const [key, item] of accountTemplates.entries()) if (item.selection.mode === 'specific' && item.selection.templateId === id) accountTemplates.delete(key)
      for (const draft of drafts.values()) if (draft.templateId === id) draft.templateId = null
      emitTemplates()
      return currentTemplatesState()
    },
    async setDefaultTemplate({ kind, templateId }) {
      if (kind === 'replyAll') throw new MailxClientError({ code: 'validation', message: '回复全部跟随回复。', field: 'kind' })
      if (templateId && !templates.has(templateId)) throw notFound()
      if (templateId) templateDefaults.set(kind, templateId)
      else templateDefaults.delete(kind)
      emitTemplates()
      return currentTemplatesState()
    },
    async setAccountDefaultTemplate({ accountId, kind, selection }) {
      if (!accounts.some((a) => a.id === accountId)) throw notFound()
      if (selection.mode === 'specific' && !templates.has(selection.templateId)) throw notFound()
      const key = `${accountId}:${kind}`
      if (selection.mode === 'followDefault') accountTemplates.delete(key)
      else accountTemplates.set(key, { accountId, kind, selection })
      emitTemplates()
      return currentTemplatesState()
    },
    async templateImagePreview(_templateId, imageId) {
      const bytes = signatureImageBytes.get(imageId)
      if (!bytes) throw notFound()
      return bytes.slice().buffer
    },
    onTemplatesChanged(listener) {
      templateListeners.add(listener)
      return () => { templateListeners.delete(listener) }
    },
    async applyDraftTemplate({ draftId, expectedRevision, templateId }) {
      const draft = mutableDraft(draftId, expectedRevision)
      const template = templateId ? templates.get(templateId) ?? null : null
      if (templateId && !template) throw notFound()
      const untouched = draftIsUntouched(draft.subject, draft.bodyHtml, draft.untouchedFingerprint, templateFiles(draft), activeTemplateRecipients(draft))
      const own = draft.kind === 'new'
        ? []
        : [
          ...currentIdentities().filter((identity) => identity.accountId === draft.accountId && !identity.isWildcard).map((identity) => identity.address),
          ...(draft.senderAddress ? [draft.senderAddress] : []),
        ]
      placeTemplateRecipients(draft, template, own)
      const values = variableValues(draft.accountId, draft.senderAddress, draft.to, draft.sourceEmailId)
      // An untouched draft's subject is still the one the app set (the fingerprint covers it), as in the core.
      if (draft.kind === 'new' && (!draft.subject.trim() || (untouched && draft.templateId))) {
        draft.subject = template ? mockFillSubject(template.subject, values) : ''
      }
      const next = mockDraftBody(mockReplaceUserRegion(draft.bodyHtml, template ? mockFillVariables(template.bodyHtml, values) : null, draft.kind))
      draft.bodyHtml = next.bodyHtml
      draft.bodyText = next.bodyText
      draft.templateId = template?.id ?? null
      placeTemplateFiles(draft, template)
      draft.untouchedFingerprint = untouchedFingerprint(draft.subject, draft.bodyHtml, templateFiles(draft), activeTemplateRecipients(draft))
      return touchDraft(draft)
    },
    async removeAttachment({ draftId, attachmentId, expectedRevision }) {
      const draft = mutableDraft(draftId, expectedRevision)
      if (!draft.attachments.some((a) => a.id === attachmentId)) throw notFound()
      draft.attachments = draft.attachments.filter((a) => a.id !== attachmentId)
      return touchDraft(draft)
    },
    async attachmentPolicy() { return { maxTotalBytes: MOCK_ATTACHMENT_LIMIT, maxCount: 20, serverLimitMb: 10 } },
    onFilesDropped: () => () => undefined,
    async queueSend({ draftId, expectedRevision, clientMutationId, scheduledAt }) {
      const draft = requireDraft(draftId)
      const again = outbox.byMutation(clientMutationId)
      if (again) return clone(again)
      if (lockedDrafts.has(draftId)) throw new MailxClientError({ code: 'draftLocked', message: '草稿已进入发送队列，不能修改。', field: null })
      if (draft.revision !== expectedRevision) throw new MailxClientError({ code: 'conflict', message: '草稿已被修改，请重新加载后重试。', field: null })
      if (scheduledAt != null) {
        const ts = Date.parse(scheduledAt)
        if (Number.isNaN(ts) || ts <= Date.now()) {
          throw new MailxClientError({ code: 'validation', message: '定时发送时间必须在当前时间之后。', field: 'scheduledAt' })
        }
      }
      if (draft.attachments.reduce((sum, a) => sum + a.size, 0) > MOCK_ATTACHMENT_LIMIT) throw new MailxClientError({ code: 'attachmentTooLarge', message: '附件总大小超过 20 MB。', field: null })
      if (draft.attachments.length > 20) throw new MailxClientError({ code: 'tooManyAttachments', message: '附件最多 20 个。', field: null })
      const recipients = [...new Map([...draft.to, ...draft.cc, ...draft.bcc].map((entry) => [entry.address.toLowerCase(), entry])).values()]
      if (recipients.length === 0) throw new MailxClientError({ code: 'validation', message: '请至少填写一个收件人。', field: 'draft.recipients' })
      const sender = resolveSenderIdentity(currentIdentities(), draft.accountId, draft.senderAddress)
      if (!sender) throw senderUnavailable()
      const address = sender.isWildcard ? draft.senderAddress! : sender.address
      const account = accounts.find((a) => a.id === draft.accountId)
      const writeCopy = account && !('ews' in account) && !('backend' in account && account.backend === 'graph') && (sender.sentFolder || sender.smtp)
      lockedDrafts.add(draftId)
      announceDraft({ draftId, accountId: draft.accountId, change: 'locked' })
      return clone(outbox.queue({
        clientMutationId, draftId, accountId: draft.accountId, senderEmailAddress: address, fromWildcard: sender.isWildcard, subject: draft.subject,
        recipients: recipients.slice(0, 3).map((r) => r.address), recipientCount: recipients.length,
        copyFolder: writeCopy ? sender.sentFolder ?? defaultSentFolder(draft.accountId) : undefined,
        undoMs: settings.settings.compose.undoSendSeconds * 1000,
        scheduledAt: scheduledAt ?? null,
        simulate: simulatedOutcome(recipients.map((r) => r.address)),
      }))
    },
    listOutbox: async ({ accountId = null, includeAll = false } = {}) => clone(outbox.list(accountId, includeAll)),
    async getOutbox(id) { return clone(outbox.require(id)) },
    async cancelOutbox(id) { return clone(outbox.cancel(id)) },
    async deleteFailedOutbox(id) {
      const item = outbox.require(id)
      if (item.state !== 'failed') throw new MailxClientError({ code: 'conflict', message: '只能删除发送失败的邮件。', field: null })
      if (item.draftId && lockedDrafts.has(item.draftId)) throw new MailxClientError({ code: 'draftLocked', message: '草稿已进入发送队列，不能修改。', field: null })
      const draft = item.draftId ? drafts.get(item.draftId) : undefined
      if (!draft) { outbox.remove(id); return }
      drafts.delete(draft.id)
      outbox.dropDead(draft.id)
      announceDraft({ draftId: draft.id, accountId: draft.accountId, change: 'deleted' })
    },
    async deleteOutbox(id) {
      const item = outbox.require(id)
      if (item.state === 'sending') throw new MailxClientError({ code: 'alreadySending', message: '已经开始发送，无法删除。', field: null })
      if (item.state === 'queued') {
        outbox.cancelSilent(id)
        if (item.draftId) lockedDrafts.delete(item.draftId)
      } else if (item.state !== 'failed') throw new MailxClientError({ code: 'conflict', message: '当前状态不能删除。', field: null })
      if (item.draftId && lockedDrafts.has(item.draftId)) throw new MailxClientError({ code: 'draftLocked', message: '草稿已进入发送队列，不能修改。', field: null })
      const draft = item.draftId ? drafts.get(item.draftId) : undefined
      if (!draft) { outbox.remove(id); return }
      drafts.delete(draft.id)
      outbox.dropDead(draft.id)
      announceDraft({ draftId: draft.id, accountId: draft.accountId, change: 'deleted' })
    },
    async sendOutboxNow(id) { return clone(outbox.sendNow(id)) },
    async removeLocalCopy(emailId) {
      const index = emails.findIndex((row) => row.summary.id === emailId)
      if (index < 0) throw notFound()
      if (!emails[index].summary.localOnly) throw new MailxClientError({ code: 'validation', message: '只能移除仅在本机的副本。', field: null })
      const [{ summary }] = emails.splice(index, 1)
      sentCopiesListeners.forEach((listener) => listener({ accountId: summary.accountId }))
    },
    async retryOutboxNow(id) { return clone(outbox.retryNow(id)) },
    async retrySentCopy(id) { return clone(outbox.retryCopy(id)) },
    async resolveUnknown(request) { return clone(outbox.resolve(request.id, request.resolution)) },
    async openComposer(draftId, fresh = false, scheduledAt = null) {
      const draft = clone(requireDraft(draftId))
      options.onOpenComposer?.(draft, fresh, scheduledAt)
    },
    // The preview's composer tabs cannot be brought forward, so none counts as open.
    async focusComposer() { return false },
    // The preview has no agent tools to keep away from the inline draft.
    setInlineComposer: async () => undefined,
    closeComposer: async () => undefined,
    cancelComposerClose: async () => undefined,
    onOutbox: (listener) => outbox.subscribe(listener),
    onSentCopiesChanged(listener) { sentCopiesListeners.add(listener); return () => { sentCopiesListeners.delete(listener) } },
    onDrafts(listener) { draftListeners.add(listener); return () => { draftListeners.delete(listener) } },
    onAppClosing: () => () => undefined,
    onAppCloseCancelled: () => () => undefined,
    onComposerCloseRequested: () => () => undefined,
    // The browser preview has no updater: it announces a version but cannot install one.
    getUpdateState: async () => ({ canInstall: false, phase: 'available', version: PREVIEW_UPDATE.version, current: PREVIEW_UPDATE.current, notes: PREVIEW_UPDATE.notes, date: PREVIEW_UPDATE.date }),
    acknowledgeUpdateInstalled: async () => undefined,
    checkForUpdates: async () => ({ canInstall: false, phase: 'available', version: PREVIEW_UPDATE.version, current: PREVIEW_UPDATE.current, notes: PREVIEW_UPDATE.notes, date: PREVIEW_UPDATE.date }),
    downloadUpdate: async () => ({ canInstall: false, phase: 'available', version: PREVIEW_UPDATE.version, current: PREVIEW_UPDATE.current, notes: PREVIEW_UPDATE.notes, date: PREVIEW_UPDATE.date }),
    cancelUpdate: async () => ({ canInstall: false, phase: 'available', version: PREVIEW_UPDATE.version, current: PREVIEW_UPDATE.current, notes: PREVIEW_UPDATE.notes, date: PREVIEW_UPDATE.date }),
    restartToUpdate: async () => { throw new MailxClientError({ code: 'unsupported', message: '当前版本尚不支持此认证方式。', field: null }) },
    openExternalLink: async (url) => { window.open(url, '_blank', 'noopener,noreferrer') },
    onUpdateState: () => () => undefined,
    // The browser preview has no host: the switch only changes an in-memory status.
    assistantStart: async (request) => { const snapshot = await assistant.start(request); history.begin(request, snapshot); return snapshot },
    assistantCancel: (runId) => assistant.cancel(runId),
    assistantSnapshot: (runId) => assistant.snapshot(runId),
    assistantRespond: async (runId, requestId, approved) => { await assistant.respond(runId, requestId, approved); history.answered(runId, requestId, approved) },
    // Like the core, a consent change is a settings change: a new revision and the usual event.
    assistantGrantConsent: async () => { const consent = await assistant.grantConsent(); consentChanged(); return consent },
    assistantRevokeConsent: async () => { await assistant.revokeConsent(); consentChanged() },
    onAssistantEvent: (listener) => assistant.onEvent(listener),
    assistantListConversations: (page) => history.list(page),
    assistantGetConversation: (conversationId) => history.get(conversationId),
    assistantDeleteConversation: (conversationId) => history.remove(conversationId),
    assistantClearConversations: () => history.clear(),
    assistantEmailSummary: (emailId) => assistant.emailSummary(emailId),
    assistantEmailActionItems: async () => null,
    assistantClearEmailSummaries: () => assistant.clearEmailSummaries(),
    async composeAssistState() {
      const binding = settings.settings.assistant.enabled ? assistantBinding() : null
      const consent = assistant.consent()
      const connection = binding && aiConnections.find((item) => item.id === binding.connectionId)
      return { usable: Boolean(binding), consented: Boolean(binding && consent && consent.connectionId === binding.connectionId && consent.baseUrl === binding.baseUrl), service: connection?.name ?? '' }
    },
    composeAssistGrantConsent: async () => { const consent = await assistant.grantConsent(); consentChanged(); return consent },
    composeAssistStart: (draftId, task) => assistant.start({ kind: { type: 'composeAssist', draftId, task } }),
    composeAssistCancel: (runId) => assistant.cancel(runId),
    composeAssistSnapshot: (runId) => assistant.snapshot(runId),
    onAssistantConversationsChanged: (listener) => history.onChanged(listener),
    getMcpStatus: async () => structuredClone(mcpStatus),
    getAutostart: async () => ({ enabled: false, available: false }),
    setAutostart: async () => { throw new MailxClientError({ code: 'hostUnavailable', message: '', field: null }) },
    getDefaultMailClient: async () => ({ isDefault: false, available: false, opensSystemSettings: false }),
    setDefaultMailClient: async () => { throw new MailxClientError({ code: 'hostUnavailable', message: '', field: null }) },
    getStorageLocation: async () => ({
      mode: 'default',
      currentDir: '~/Library/Application Support/MailX',
      defaultDir: '~/Library/Application Support/MailX',
      defaultDirHasDatabase: true,
      canChange: true,
      canRestoreDefault: false,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    }),
    pickStorageDirectory: async () => null,
    applyStorageLocation: async () => undefined,
    cancelStorageMigration: async () => undefined,
    restoreDefaultStorageLocation: async () => undefined,
    cleanupPreviousStorageLocation: async () => ({
      mode: 'default',
      currentDir: '~/Library/Application Support/MailX',
      defaultDir: '~/Library/Application Support/MailX',
      defaultDirHasDatabase: true,
      canChange: true,
      canRestoreDefault: false,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    }),
    revealStorageDirectory: async () => undefined,
    repairStorageDatabase: async () => ({ backupDir: '', salvagedRows: 0, skippedCorruptTables: 0 }),
    onStorageMigration: () => () => undefined,
    async setMcpEnabled(enabled) {
      settings = {
        ...settings,
        revision: settings.revision + 1,
        settings: {
          ...settings.settings,
          mcp: { ...settings.settings.mcp, enabled, ...(enabled ? {} : { allowTrash: false, readHtml: false }) },
        },
      }
      mcpStatus = enabled ? { state: 'running', clients: [] } : { state: 'off' }
      for (const listener of mcpListeners) listener(structuredClone(mcpStatus))
      return structuredClone(mcpStatus)
    },
    async setMcpAllowTrash(allowTrash) {
      if (allowTrash && !settings.settings.mcp.enabled) {
        throw new MailxClientError({ code: 'conflict', message: '', field: null })
      }
      settings = { ...settings, revision: settings.revision + 1, settings: { ...settings.settings, mcp: { ...settings.settings.mcp, allowTrash } } }
      return structuredClone(mcpStatus)
    },
    async setMcpReadHtml(readHtml) {
      if (readHtml && !settings.settings.mcp.enabled) {
        throw new MailxClientError({ code: 'conflict', message: '', field: null })
      }
      settings = { ...settings, revision: settings.revision + 1, settings: { ...settings.settings, mcp: { ...settings.settings.mcp, readHtml } } }
      return structuredClone(mcpStatus)
    },
    async setMcpMaxConnections(maxConnections) {
      if (!Number.isInteger(maxConnections) || maxConnections < 4 || maxConnections > 64) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'mcp.maxConnections' })
      }
      settings = { ...settings, revision: settings.revision + 1, settings: { ...settings.settings, mcp: { ...settings.settings.mcp, maxConnections } } }
      return structuredClone(mcpStatus)
    },
    async setMcpExcludedAccounts(excludedAccounts) {
      settings = { ...settings, revision: settings.revision + 1, settings: { ...settings.settings, mcp: { ...settings.settings.mcp, excludedAccounts: [...new Set(excludedAccounts)] } } }
      return structuredClone(mcpStatus)
    },
    getMcpActivity: async () => [],
    getMcpClientConfig: async () => structuredClone(mcpConfig),
    getMcpAgents: async () => structuredClone(mcpAgents),
    async setupMcpAgent(id, replace = false) {
      const agent = mcpAgents.find((item) => item.id === id)!
      if (!agent.available) return { state: 'unavailable', agent: structuredClone(agent) }
      if (agent.method === 'deeplink') return { state: 'handoff', agent: structuredClone(agent) }
      if (agent.configuration === 'conflict' && !replace) return { state: 'conflict', agent: structuredClone(agent) }
      const state = agent.configuration === 'configured' ? 'unchanged' : 'configured'
      mcpAgents = mcpAgents.map((item) => item.id === id ? { ...item, configuration: 'configured' } : item)
      return { state, agent: structuredClone(mcpAgents.find((item) => item.id === id)!) }
    },
    async removeMcpAgent(id) {
      mcpAgents = mcpAgents.map((item) => item.id === id ? { ...item, configuration: 'missing' } : item)
      return { state: 'removed', agent: structuredClone(mcpAgents.find((item) => item.id === id)!) }
    },
    reportUiFailure: async () => undefined,
    getDiagnosticsOverview: async () => ({
      fileCount: 1,
      totalBytes: 642,
      entryCount: 3,
      errorCount: 1,
      lastRecordedAt: '2026-12-16T10:00:03.000Z',
      lastErrorAt: '2026-12-16T10:00:02.000Z',
      recentErrors: [
        { timestamp: '2026-12-16T10:00:02.000Z', event: 'sync_failure', detail: 'network' },
      ],
    }),
    exportDiagnostics: async () => 'saved',
    diagnoseMcp: async () => mcpStatus.state === 'running' ? { ok: true, code: 'ready', toolCount: 25 } : { ok: false, code: 'disabled' },
    onMcpStatus(listener) { mcpListeners.add(listener); return () => { mcpListeners.delete(listener) } },
    e2eeSyncStatus: async () => structuredClone(e2eeSyncStatusState),
    async e2eeSyncSaveConfig(request) {
      let backend: E2eeBackendSummary | null = null
      if (request.backend) {
        const prev = e2eeSyncStatusState.backend
        if (request.backend.kind === 'webdav') {
          const prevCred = prev?.kind === 'webdav' ? prev.credentialConfigured : false
          backend = {
            kind: 'webdav',
            url: request.backend.url,
            remotePath: request.backend.remotePath,
            username: request.backend.username,
            credentialConfigured: request.backend.password.action === 'replace' ? request.backend.password.value.length > 0 : prevCred,
            allowInsecureHttp: request.backend.allowInsecureHttp,
            trustedCertificate: request.backend.trustedCertificate,
          }
        } else if (request.backend.kind === 's3') {
          const prevCred = prev?.kind === 's3' ? prev.credentialConfigured : false
          backend = {
            kind: 's3',
            endpoint: request.backend.endpoint,
            region: request.backend.region,
            bucket: request.backend.bucket,
            prefix: request.backend.prefix,
            accessKeyId: request.backend.accessKeyId,
            credentialConfigured: request.backend.secretAccessKey.action === 'replace' ? request.backend.secretAccessKey.value.length > 0 : prevCred,
            pathStyle: request.backend.pathStyle,
            allowInsecureHttp: request.backend.allowInsecureHttp,
            trustedCertificate: request.backend.trustedCertificate,
          }
        } else if (request.backend.kind === 'githubGist') {
          const prevCred = prev?.kind === 'githubGist' ? prev.credentialConfigured : false
          backend = {
            kind: 'githubGist',
            gistId: request.backend.gistId,
            filename: request.backend.filename || 'mailx-sync.v1.json',
            apiUrl: request.backend.apiUrl,
            credentialConfigured: request.backend.token.action === 'replace' ? request.backend.token.value.length > 0 : prevCred,
            allowInsecureHttp: request.backend.allowInsecureHttp,
            trustedCertificate: request.backend.trustedCertificate,
          }
        } else if (request.backend.kind === 'gitee') {
          const prevCred = prev?.kind === 'gitee' ? prev.credentialConfigured : false
          backend = {
            kind: 'gitee',
            gistId: request.backend.gistId,
            filename: request.backend.filename || 'mailx-sync.v1.json',
            apiUrl: request.backend.apiUrl,
            credentialConfigured: request.backend.token.action === 'replace' ? request.backend.token.value.length > 0 : prevCred,
            allowInsecureHttp: request.backend.allowInsecureHttp,
            trustedCertificate: request.backend.trustedCertificate,
          }
        } else {
          const kind = request.backend.kind
          const prevCred = prev?.kind === kind ? prev.credentialConfigured : false
          backend = {
            kind,
            serverUrl: request.backend.serverUrl,
            repo: request.backend.repo,
            filePath: request.backend.filePath || 'mailx/mailx-sync.v1.json',
            credentialConfigured: request.backend.token.action === 'replace' ? request.backend.token.value.length > 0 : prevCred,
            allowInsecureHttp: request.backend.allowInsecureHttp,
            trustedCertificate: request.backend.trustedCertificate,
          }
        }
      }
      const prevBackend = e2eeSyncStatusState.backend
      const backendLocationChanged =
        (prevBackend?.kind ?? null) !== (backend?.kind ?? null)
      if (backendLocationChanged) {
        e2eeSyncPassphrase = null
      }
      const nextVaultId = backendLocationChanged ? null : e2eeSyncStatusState.vaultId
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        backend,
        vaultId: nextVaultId,
        categories: structuredClone(request.categories),
        autoSync: request.autoSync,
        route: structuredClone(request.route),
        routePasswordConfigured: request.routePassword.action === 'replace'
          ? request.routePassword.value.length > 0
          : e2eeSyncStatusState.routePasswordConfigured,
        phase: !backend ? 'unconfigured' : nextVaultId ? e2eeSyncStatusState.phase : 'locked',
      }
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    async e2eeSyncTestConnection(request) {
      if (request.backend.kind === 'webdav' && !request.backend.url.trim()) {
        return {
          reachable: false,
          remoteVaultExists: false,
          remoteVaultId: null,
          remoteAppVersion: null,
          remoteIncompatibleFormat: false,
          certificateRejected: null,
          error: { code: 'validation', message: '请填写 WebDAV 地址。', field: 'url' },
        }
      }
      const exists = Boolean(e2eeSyncStatusState.vaultId)
      return {
        reachable: true,
        remoteVaultExists: exists,
        remoteVaultId: e2eeSyncStatusState.vaultId,
        remoteFormatVersion: exists ? 1 : undefined,
        remoteAppVersion: exists ? (e2eeSyncStatusState.remoteAppVersion ?? '0.8.0') : null,
        remoteUpdatedAtMs: exists ? (e2eeSyncStatusState.remoteUpdatedAtMs ?? Date.now()) : undefined,
        remoteIncompatibleFormat: false,
        certificateRejected: null,
        error: null,
      }
    },
    async e2eeSyncSetupOrUnlock(request) {
      if (request.recoveryKey !== undefined) {
        if (!request.recoveryKey.trim()) {
          throw new MailxClientError({ code: 'syncRecoveryKeyInvalid', message: '恢复密钥不正确。', field: null })
        }
        if (!request.passphrase) {
          throw new MailxClientError({ code: 'syncPassphraseInvalid', message: '同步密码错误。', field: 'passphrase' })
        }
        e2eeSyncPassphrase = request.passphrase
        const nowMs = Date.now()
        e2eeSyncStatusState = {
          ...e2eeSyncStatusState,
          vaultId: e2eeSyncStatusState.vaultId ?? 'mock-vault-0001',
          remoteAppVersion: '0.8.0',
          remoteUpdatedByDevice: e2eeSyncStatusState.deviceId,
          remoteUpdatedAtMs: nowMs,
          phase: 'idle',
          lastSyncAt: new Date(nowMs).toISOString(),
          lastError: null,
        }
        emitE2eeSync(0)
        return {
          state: 'ready',
          status: structuredClone(e2eeSyncStatusState),
          createdNewVault: false,
        }
      }
      if (!request.passphrase) {
        throw new MailxClientError({ code: 'syncPassphraseInvalid', message: '同步密码错误。', field: 'passphrase' })
      }
      if (e2eeSyncPassphrase && request.passphrase !== e2eeSyncPassphrase) {
        throw new MailxClientError({ code: 'syncPassphraseInvalid', message: '同步密码错误。', field: 'passphrase' })
      }
      e2eeSyncPassphrase = request.passphrase
      const createdNewVault = !e2eeSyncStatusState.vaultId
      const nowMs = Date.now()
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        vaultId: e2eeSyncStatusState.vaultId ?? 'mock-vault-0001',
        remoteAppVersion: '0.8.0',
        remoteUpdatedByDevice: e2eeSyncStatusState.deviceId,
        remoteUpdatedAtMs: nowMs,
        phase: 'idle',
        lastSyncAt: new Date(nowMs).toISOString(),
        lastError: null,
      }
      emitE2eeSync(0)
      return {
        state: 'ready',
        status: structuredClone(e2eeSyncStatusState),
        createdNewVault,
        ...(createdNewVault
          ? {
              recoveryKey: {
                words: [
                  'abandon', 'ability', 'able', 'about', 'above', 'absent',
                  'absorb', 'abstract', 'absurd', 'abuse', 'access', 'accident',
                  'account', 'accuse', 'achieve', 'acid', 'acoustic', 'acquire',
                  'across', 'act', 'action', 'actor', 'actress', 'actual',
                ],
              },
            }
          : {}),
      }
    },
    async e2eeSyncRunNow() {
      if (!e2eeSyncStatusState.backend) {
        throw new MailxClientError({ code: 'syncNotConfigured', message: '尚未配置云端同步。', field: null })
      }
      if (e2eeSyncStatusState.phase === 'locked') {
        throw new MailxClientError({ code: 'syncLocked', message: '请先输入同步密码解锁。', field: null })
      }
      e2eeSyncStatusState = { ...e2eeSyncStatusState, phase: 'syncing', lastError: null }
      emitE2eeSync(0)
      if (!IS_TEST_ENV) {
        await new Promise((resolve) => setTimeout(resolve, 600))
      }
      const nowMs = Date.now()
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        phase: 'idle',
        pendingChanges: 0,
        remoteAppVersion: '0.8.0',
        remoteUpdatedByDevice: e2eeSyncStatusState.deviceId,
        remoteUpdatedAtMs: nowMs,
        lastSyncAt: new Date(nowMs).toISOString(),
        lastError: null,
      }
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    async e2eeSyncRestoreFromRemote() {
      if (!e2eeSyncStatusState.backend) {
        throw new MailxClientError({ code: 'syncNotConfigured', message: '尚未配置云端同步。', field: null })
      }
      if (e2eeSyncStatusState.phase === 'locked') {
        throw new MailxClientError({ code: 'syncLocked', message: '请先输入同步密码解锁。', field: null })
      }
      e2eeSyncStatusState = { ...e2eeSyncStatusState, phase: 'syncing', lastError: null }
      emitE2eeSync(0)
      if (!IS_TEST_ENV) {
        await new Promise((resolve) => setTimeout(resolve, 600))
      }
      const nowMs = Date.now()
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        phase: 'idle',
        pendingChanges: 0,
        remoteAppVersion: e2eeSyncStatusState.remoteAppVersion ?? '0.8.0',
        remoteUpdatedByDevice: e2eeSyncStatusState.remoteUpdatedByDevice ?? e2eeSyncStatusState.deviceId,
        remoteUpdatedAtMs: e2eeSyncStatusState.remoteUpdatedAtMs ?? nowMs,
        lastSyncAt: new Date(nowMs).toISOString(),
        lastError: null,
      }
      emitE2eeSync(2)
      return structuredClone(e2eeSyncStatusState)
    },
    async e2eeSyncLock() {
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        phase: e2eeSyncStatusState.backend ? 'locked' : 'unconfigured',
      }
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    async e2eeSyncDisconnect() {
      e2eeSyncPassphrase = null
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        phase: 'unconfigured',
        autoSync: false,
        backend: null,
        vaultId: null,
        remoteAppVersion: null,
        remoteUpdatedByDevice: null,
        remoteUpdatedAtMs: undefined,
        pendingChanges: 0,
        lastSyncAt: null,
        lastError: null,
      }
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    async e2eeSyncChangePassphrase(request) {
      if (!request.newPassphrase) {
        throw new MailxClientError({ code: 'validation', message: '新密码不能为空。', field: 'newPassphrase' })
      }
      e2eeSyncPassphrase = request.newPassphrase
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    async e2eeSyncRecoveryKey(request) {
      if (!request.passphrase) {
        throw new MailxClientError({ code: 'syncPassphraseInvalid', message: '同步口令不正确。', field: null })
      }
      return {
        words: [
          'abandon', 'ability', 'able', 'about', 'above', 'absent',
          'absorb', 'abstract', 'absurd', 'abuse', 'access', 'accident',
          'account', 'accuse', 'achieve', 'acid', 'acoustic', 'acquire',
          'across', 'act', 'action', 'actor', 'actress', 'actual',
        ],
      }
    },
    async e2eeSyncResetPassphrase(request) {
      if (!request.recoveryKey.trim() || !request.newPassphrase) {
        throw new MailxClientError({ code: 'syncRecoveryKeyInvalid', message: '恢复密钥不正确。', field: null })
      }
      e2eeSyncPassphrase = request.newPassphrase
      // A reset leaves this device unlocked, exactly like the real core.
      const nowMs = Date.now()
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        vaultId: e2eeSyncStatusState.vaultId ?? 'mock-vault-0001',
        phase: 'idle',
        lastSyncAt: new Date(nowMs).toISOString(),
        lastError: null,
      }
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    saveSyncRecoveryKey: async () => 'saved',
    async e2eeSyncClearRemoteSecrets() {
      e2eeSyncStatusState = {
        ...e2eeSyncStatusState,
        categories: { ...e2eeSyncStatusState.categories, secrets: false },
      }
      emitE2eeSync(0)
      return structuredClone(e2eeSyncStatusState)
    },
    onE2eeSync(listener) {
      e2eeSyncListeners.add(listener)
      return () => { e2eeSyncListeners.delete(listener) }
    },
    e2eeBackupExport: async () => 'saved',
    e2eeBackupPick: async () => ({
      backupToken: 'mock-backup-token-1',
      fileName: 'mailx-backup-demo.mailxbak',
      sizeBytes: 4096,
    }),
    async e2eeBackupPreview(request) {
      if (!request.passphrase && !request.recoveryKey) {
        throw new MailxClientError({ code: 'syncPassphraseInvalid', message: '备份密码错误。', field: 'passphrase' })
      }
      const nowMs = Date.now()
      return {
        vaultId: 'mock-backup-vault',
        formatVersion: 1,
        appVersion: '0.8.0',
        sourceKind: 'manualBackup',
        createdAtMs: nowMs,
        updatedAtMs: nowMs,
        updatedByDevice: 'dev_mock0001',
        remoteAccountCount: accounts.filter((a) => a.authentication.kind !== 'local').length,
        remoteSignatureCount: 1,
        remoteTemplateCount: 1,
        remoteTagCount: 2,
        remoteRuleCount: 1,
        remoteContactCount: 3,
        remoteOpenpgpKeyCount: 0,
        hasRemotePreferences: true,
        hasRemoteSecrets: false,
        passthroughRecordCount: 0,
        duplicateAccountEmails: [],
        staleDeviceWarning: false,
      }
    },
    async e2eeBackupImport(request) {
      if (!request.passphrase) {
        throw new MailxClientError({ code: 'syncPassphraseInvalid', message: '备份密码错误。', field: 'passphrase' })
      }
      return {
        appliedRecords: 5,
        accountsNeedingOauth: [],
        accountsNeedingOauthIds: [],
        accountsNeedingSecurityConfirmation: [],
      }
    },
    // The consent is the assistant's own (granted by `assistantGrantConsent`), never part of a settings write.
    getSettings: async () => { readStoredSettings(); return structuredClone({ ...settings, settings: { ...settings.settings, assistant: { ...settings.settings.assistant, consented: assistant.consent() } } }) },
    listSystemFonts: async () => [
      { family: 'Georgia', label: 'Georgia' },
      { family: 'Menlo', label: 'Menlo' },
      { family: 'Noto Serif SC', label: 'Noto Serif SC' },
      { family: 'PingFang SC', label: '苹方-简' },
    ],
    async onSettingsChanged(listener) {
      const own = (event: Event) => listener({ revision: (event as CustomEvent<number>).detail })
      const storage = (event: StorageEvent) => {
        if (event.key !== 'mailx.mock.settings' || !event.newValue) return
        try {
          const next = JSON.parse(event.newValue) as typeof settings
          if (typeof next.revision === 'number' && next.revision > settings.revision &&
              ['zh-CN', 'en', 'zh-TW', 'ja'].includes(next.effectiveLocale) && next.settings?.general) {
            settings = { ...next, settings: { ...next.settings, network: next.settings.network ?? { route: { kind: 'system' } }, profiles: mergeMockProfiles(next.settings.profiles), mail: normalizeMockMailSettings(next.settings.mail), notifications: { ...DEFAULT_NOTIFICATIONS, ...next.settings.notifications, scope: next.settings.notifications?.scope ?? (next.settings.notifications?.priorityOnly ? 'priorityOnly' : 'all') }, badge: { ...DEFAULT_BADGE, ...next.settings.badge }, now: { ...DEFAULT_NOW, ...next.settings.now }, layout: { ...DEFAULT_LAYOUT, ...next.settings.layout, sidebar: normalizeSidebarSettings(next.settings.layout?.sidebar) } } }
            listener({ revision: settings.revision })
          }
        } catch { /* Ignore an invalid preview cache. */ }
      }
      window.addEventListener('mailx:mock-settings', own)
      window.addEventListener('storage', storage)
      return () => {
        window.removeEventListener('mailx:mock-settings', own)
        window.removeEventListener('storage', storage)
      }
    },
    async updateSettings(next) {
      const save = async () => {
      readStoredSettings()
      if (next.general && !['system', 'zh-CN', 'en', 'zh-TW', 'ja'].includes(next.general.language)) {
        throw new MailxClientError({ code: 'validation', field: 'general.language', message: '配置参数无效。' })
      }
      if (next.translation?.alwaysTranslate.some((code) => next.translation?.neverSuggest.includes(code))) {
        throw new MailxClientError({ code: 'validation', field: 'translation.alwaysTranslate', message: '配置参数无效。' })
      }
      if (next.now) next = { ...next, now: { ...next.now, order: normalizedModuleIds(next.now.order), hidden: normalizedModuleIds(next.now.hidden) } }
      if (next.security) {
        const trustedImageSenders = [...new Set((next.security.trustedImageSenders ?? []).map((s) => s.trim().toLowerCase()).filter(Boolean))].sort()
        const trustedImageDomains = [...new Set((next.security.trustedImageDomains ?? []).map((d) => d.trim().replace(/^@/, '').toLowerCase()).filter(Boolean))].sort()
        next = { ...next, security: { ...next.security, trustedImageSenders, trustedImageDomains } }
      }
      if (next.notifications) {
        const scope = next.notifications.scope ?? (next.notifications.priorityOnly ? 'priorityOnly' : 'all')
        next = { ...next, notifications: { ...next.notifications, scope, priorityOnly: scope === 'priorityOnly' } }
      }
      const appearance = next.appearance ?? settings.settings.appearance
      if (appearance.appIcon !== 'dark' && appearance.appIcon !== 'light') {
        throw new MailxClientError({ code: 'validation', field: 'appearance.appIcon', message: '配置参数无效。' })
      }
      if (appearance.conversationMode !== 'readerOnly' && appearance.conversationMode !== 'listAndReader' && appearance.conversationMode !== 'off') {
        throw new MailxClientError({ code: 'validation', field: 'appearance.conversationMode', message: '配置参数无效。' })
      }
      if (appearance.sidebarMotion !== 'full' && appearance.sidebarMotion !== 'selection' && appearance.sidebarMotion !== 'off') {
        throw new MailxClientError({ code: 'validation', field: 'appearance.sidebarMotion', message: '配置参数无效。' })
      }
      if (appearance.sidebarFolderStyle !== 'standard' && appearance.sidebarFolderStyle !== 'compact') {
        throw new MailxClientError({ code: 'validation', field: 'appearance.sidebarFolderStyle', message: '配置参数无效。' })
      }
      if (next.mail && next.mail.subjectChangeThreading !== undefined && next.mail.subjectChangeThreading !== 'keep' && next.mail.subjectChangeThreading !== 'split') {
        throw new MailxClientError({ code: 'validation', field: 'mail.subjectChangeThreading', message: '配置参数无效。' })
      }
      if (next.mail && next.mail.conversationDeleteSent !== undefined && next.mail.conversationDeleteSent !== 'ask' && next.mail.conversationDeleteSent !== 'keepSent' && next.mail.conversationDeleteSent !== 'includeSent') {
        throw new MailxClientError({ code: 'validation', field: 'mail.conversationDeleteSent', message: '配置参数无效。' })
      }
      if (next.mail && next.mail.autoMarkAsReadDelaySeconds !== undefined && !(AUTO_MARK_AS_READ_DELAY_SECONDS as readonly number[]).includes(next.mail.autoMarkAsReadDelaySeconds)) {
        throw new MailxClientError({ code: 'validation', field: 'mail.autoMarkAsReadDelaySeconds', message: '配置参数无效。' })
      }
      if (!Number.isInteger(appearance.interfaceFontSize) || appearance.interfaceFontSize < INTERFACE_FONT_SIZE_MIN || appearance.interfaceFontSize > INTERFACE_FONT_SIZE_MAX) {
        throw new MailxClientError({ code: 'validation', field: 'appearance.interfaceFontSize', message: '配置参数无效。' })
      }
      if (!Number.isInteger(appearance.mailFontSize) || appearance.mailFontSize < MAIL_FONT_SIZE_MIN || appearance.mailFontSize > MAIL_FONT_SIZE_MAX) {
        throw new MailxClientError({ code: 'validation', field: 'appearance.mailFontSize', message: '配置参数无效。' })
      }
      const interfaceFont = parseFontFamilies(appearance.interfaceFont).join(', ')
      const mailFont = parseFontFamilies(appearance.mailFont).join(', ')
      const general = next.general
        ? { ...next.general, downloadDirectory: settings.settings.general.downloadDirectory }
        : settings.settings.general
      const layout = { ...settings.settings.layout, ...next.layout }
      if (layout.readingMode !== 'split' && layout.readingMode !== 'single') {
        throw new MailxClientError({ code: 'validation', field: 'layout.readingMode', message: '配置参数无效。' })
      }
      const order = normalizedAccountOrder(layout.accountOrder)
      if (!order) throw new MailxClientError({ code: 'validation', field: 'layout.accountOrder', message: '配置参数无效。' })
      layout.accountOrder = order
      const accountGroups = normalizedAccountGroups(layout.accountGroups ?? [])
      if (!accountGroups) throw new MailxClientError({ code: 'validation', field: 'layout.accountGroups', message: '配置参数无效。' })
      layout.accountGroups = accountGroups
      const accountTreeOrder = normalizedAccountTreeOrder(layout.accountTreeOrder ?? [], accountGroups)
      if (!accountTreeOrder) throw new MailxClientError({ code: 'validation', field: 'layout.accountTreeOrder', message: '配置参数无效。' })
      layout.accountTreeOrder = accountTreeOrder
      layout.sidebar = normalizeSidebarSettings(layout.sidebar)
      const prevMainListOnly = settings.settings.mail.unreadCountsMainListOnly === true
      settings = { revision: settings.revision + 1,
        effectiveLocale: general.language === 'system' ? systemLocale() : general.language,
        settings: { ...settings.settings, ...next, profiles: mergeMockProfiles(settings.settings.profiles, next.profiles), general, layout, appearance: { ...appearance, interfaceFont, mailFont } }, stored: true, recovered: false }
      if ((settings.settings.mail.unreadCountsMainListOnly === true) !== prevMainListOnly) {
        for (const folder of folders) {
          if (folder.role === 'inbox') recomputeFolderUnreadCounts(folder.id)
        }
      }
      settings.settings.assistant = { ...settings.settings.assistant, consented: null }
      try { localStorage.setItem('mailx.mock.settings', JSON.stringify(settings)) } catch { /* Optional preview cache. */ }
      window.dispatchEvent(new CustomEvent('mailx:mock-settings', { detail: settings.revision }))
      return structuredClone({ ...settings, settings: { ...settings.settings, assistant: { ...settings.settings.assistant, consented: assistant.consent() } } })
      }
      // Browser tabs share a preview store, just as WebViews share the host store.
      if (next.network) defaultRouteRevision += 1
      return navigator.locks ? navigator.locks.request('mailx.mock.settings', save) : save()
    },
    async networkProxyPassword() {
      return { configured: networkProxyPasswordValue !== null }
    },
    async setNetworkProxyPassword(password) {
      if (!password || /\p{Cc}/u.test(password)) {
        throw new MailxClientError({ code: 'validation', field: 'network.route.password', message: '配置参数无效。' })
      }
      networkProxyPasswordValue = password
      defaultRouteRevision += 1
      return { configured: true }
    },
    async removeNetworkProxyPassword() {
      networkProxyPasswordValue = null
      defaultRouteRevision += 1
      return { configured: false }
    },
    async testNetworkRoute(request) {
      if (request.kind === 'system') {
        return {
          ok: true,
          targetHost: 'github.com',
          targetPort: 443,
          checkedSystemProxy: true,
          detectedSystemProxy: null,
          steps: [
            {
              step: 'targetConnect',
              status: 'passed',
              durationMs: 42,
              failure: null,
              httpStatus: null,
            },
          ],
        }
      }
      return {
        ok: true,
        targetHost: 'github.com',
        targetPort: 443,
        checkedSystemProxy: false,
        detectedSystemProxy: null,
        steps: [
          {
            step: 'proxyConnect',
            status: 'passed',
            durationMs: 4,
            failure: null,
            httpStatus: null,
          },
          {
            step: 'targetConnect',
            status: 'passed',
            durationMs: 118,
            failure: null,
            httpStatus: null,
          },
        ],
      }
    },
    async pickDownloadDirectory() {
      readStoredSettings()
      const hadDirectory = Boolean(settings.settings.general.downloadDirectory)
      settings = {
        ...settings,
        revision: settings.revision + 1,
        settings: {
          ...settings.settings,
          general: {
            ...settings.settings.general,
            downloadDirectory: '/Users/preview/Downloads/MailX',
            askDownloadLocation: hadDirectory ? settings.settings.general.askDownloadLocation : false,
          },
        },
        stored: true,
        recovered: false,
      }
      try { localStorage.setItem('mailx.mock.settings', JSON.stringify(settings)) } catch { /* Optional preview cache. */ }
      window.dispatchEvent(new CustomEvent('mailx:mock-settings', { detail: settings.revision }))
      return structuredClone(settings)
    },
    async clearDownloadDirectory() {
      readStoredSettings()
      settings = {
        ...settings,
        revision: settings.revision + 1,
        settings: {
          ...settings.settings,
          general: {
            ...settings.settings.general,
            downloadDirectory: null,
            askDownloadLocation: true,
          },
        },
        stored: true,
        recovered: false,
      }
      try { localStorage.setItem('mailx.mock.settings', JSON.stringify(settings)) } catch { /* Optional preview cache. */ }
      window.dispatchEvent(new CustomEvent('mailx:mock-settings', { detail: settings.revision }))
      return structuredClone(settings)
    },
  }
  return new Proxy(client, {
    get(target, prop, receiver) {
      if (Reflect.has(target, prop)) {
        return Reflect.get(target, prop, receiver)
      }
      if (typeof prop !== 'string' || prop === 'then' || prop === 'toJSON') {
        return undefined
      }
      if (/^on[A-Z]/.test(prop)) {
        return () => () => undefined
      }
      return async () => {
        throw new MailxClientError({
          code: 'unsupported',
          message: `Mock client does not implement ${prop}`,
          field: null,
        })
      }
    },
  })
}

/** Preview-only release notes, shaped like a real `latest.json` section. */
const PREVIEW_UPDATE = {
  // A made-up newer version, so the sample stays valid whatever the app version is.
  version: '99.0.0',
  current: __APP_VERSION__,
  date: Math.floor(Date.parse('2026-11-01T08:00:00Z') / 1000),
  notes: [
    '### 🚀 Feature',
    '',
    '- Show release notes in your current interface language inside the desktop update dialog. / 在桌面端更新弹窗中根据当前界面语言展示对应更新说明。 ([#1](https://github.com/GuqierMcl/MailX/pull/1))',
    '- Support **composer attachments** and **local sent copies** in the workbench. / 工作台支持**写信附件**与**已发送副本**列表展示。 ([#2](https://github.com/GuqierMcl/MailX/pull/2))',
    '',
    '### 🩹 Fixed',
    '',
    '- Fix unnamed attachments showing as blank rows in message previews. / 修复未命名附件在预览中显示为空白的问题。 ([#3](https://github.com/GuqierMcl/MailX/pull/3))',
    '',
    '> 预览页面只展示说明，不能安装更新。 / The preview page only displays release notes and cannot install updates.',
  ].join('\n'),
} as const

/** A rough guess from the script and common words; the real core detects on the device the same way, only better. */
function detectLanguage(text: string): string | null {
  const sample = text.slice(0, 600)
  if (sample.replace(/\s/g, '').length < 12) return null
  if (/[\u3040-\u30ff]/.test(sample)) return 'ja'
  if (/[\uac00-\ud7af]/.test(sample)) return 'ko'
  if (/[\u4e00-\u9fff]/.test(sample)) return 'zh'
  const words = sample.toLowerCase().match(/[a-zäöüßéèàçñ]+/g) ?? []
  const score = (list: string[]) => words.filter((word) => list.includes(word)).length
  const candidates: [string, number][] = [
    ['de', score(['der', 'die', 'das', 'und', 'ist', 'nicht', 'wir', 'ich', 'für', 'mit'])],
    ['fr', score(['le', 'la', 'les', 'des', 'est', 'nous', 'vous', 'pour', 'avec', 'une'])],
    ['es', score(['el', 'los', 'las', 'una', 'para', 'con', 'que', 'por', 'es', 'nos'])],
    ['en', score(['the', 'and', 'is', 'are', 'to', 'of', 'we', 'you', 'for', 'with', 'this', 'on'])],
  ]
  const best = candidates.sort((a, b) => b[1] - a[1])[0]
  return best[1] >= 2 ? best[0] : null
}

const missing = { code: 'notFound', message: '内容不存在。', field: null } as const

const WORK = '11111111-1111-4111-8111-111111111111'
const PERSONAL = '22222222-2222-4222-8222-222222222222'

const OAUTH_PROVIDER_IDS = ['microsoft-personal', 'microsoft-work', 'gmail']
/** How long the mock "browser sign-in" takes before it comes back. */
const OAUTH_DELAY_MS = IS_TEST_ENV ? 15 : 600
/** Typed mailbox addresses a mock session accepts trying, as in the host. */
const MOCK_MAILBOX_ATTEMPTS = 5

/**
 * The address the mock sign-in "returns". The page never asks for one first.
 * To exercise the other paths in the browser preview, set
 * `localStorage['mailx.mock.oauthAddress']`: `alias…` or `refused…` makes the
 * mail server refuse it (the page then asks for an address; `refused…` also
 * fails every typed address starting with `refused`), `denied…` makes the user
 * decline access.
 */
function mockSignInAddress(providerId: string): string {
  const preset = typeof localStorage === 'undefined' ? null : localStorage.getItem('mailx.mock.oauthAddress')
  return (preset?.trim() || (providerId === 'gmail' ? 'lin@gmail.com' : providerId === 'microsoft-personal' ? 'lin@outlook.com' : 'lin@contoso.com')).toLowerCase()
}

type CreateSession = {
  kind: 'create'
  providerId: string
  cloud?: 'global' | 'china21Vianet'
  authority?: string
  route: RouteInput
  customClientId?: string
  importedToken?: { protocol: 'graph' | 'imapSmtp'; canWrite: boolean; canSend: boolean }
  /** What the sign-in names; tried first. */
  hint: string
  /** The address the mock mail server accepted, once there is one. */
  mailbox: string | null
  attempts: number
}
type OAuthSession = CreateSession | { kind: 'reauthorize'; providerId: string; accountId: string; customClientId?: string }

/**
 * Stands in for the host's sign-in sessions. Waiting for the browser takes a
 * moment; cancel makes a pending wait fail with `oauthSessionExpired`, as the
 * host does, and drops the session with its "tokens".
 */
function createOAuthSessions() {
  const sessions = new Map<string, { session: OAuthSession; abort: () => void }>()
  const expired = () => new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null })
  return {
    begin(session: OAuthSession): OAuthSessionHandle {
      const sessionId = randomUuid()
      sessions.set(sessionId, { session, abort: () => undefined })
      return { sessionId }
    },
    wait<K extends OAuthSession['kind']>(sessionId: string, kind: K): Promise<Extract<OAuthSession, { kind: K }>> {
      const entry = sessions.get(sessionId)
      if (!entry || entry.session.kind !== kind) return Promise.reject(expired())
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => resolve(entry.session as Extract<OAuthSession, { kind: K }>), OAUTH_DELAY_MS)
        entry.abort = () => {
          clearTimeout(timer)
          reject(expired())
        }
      })
    },
    /** A session whose browser already returned. */
    signedIn(sessionId: string): CreateSession {
      const entry = sessions.get(sessionId)
      if (!entry || entry.session.kind !== 'create') throw expired()
      return entry.session
    },
    cancel(sessionId: string) {
      const entry = sessions.get(sessionId)
      sessions.delete(sessionId)
      entry?.abort()
    },
  }
}

/** Builds the account like the host: address, backend and route from the session, the rest from the profile. */
function oauthAccountFromSession(id: string, session: CreateSession, profile: Pick<AccountConfigInput, 'displayName' | 'color' | 'senderName' | 'useProviderIcon'> & { syncWindow?: AccountConfigInput['syncWindow']; syncInterval?: AccountConfigInput['syncInterval']; offlineWindow?: AccountConfigInput['offlineWindow'] }): Account {
  const endpoint = (suffix: string) => ({ id: `${id}-${suffix}`, generation: 1, credentialConfigured: true, trust: 'trusted' as const })
  const address = session.mailbox ?? ''
  const { providerId } = session
  const placeholder = { issuer: '', clientRegistrationId: '', authorizationSubject: null, targetMailboxResource: null }
  if (providerId === 'gmail') {
    return {
      ...accountFromConfig(id, 1, {
        ...profile, syncWindow: profile.syncWindow ?? null, syncInterval: profile.syncInterval ?? null, offlineWindow: profile.offlineWindow ?? null, emailAddress: address, providerId, route: session.route,
        imap: { host: 'imap.gmail.com', port: 993, tls: 'implicit', username: address },
        smtp: { host: 'smtp.gmail.com', port: 465, tls: 'implicit', username: address },
        authentication: { kind: 'oauth2', configuration: { providerId, ...placeholder } },
      }),
      authentication: {
        kind: 'oauth2',
        configuration: {
          providerId,
          issuer: 'https://accounts.google.com',
          clientRegistrationId: 'gmail-custom-v1-mock',
          ...(session.customClientId ? { customClientId: session.customClientId } : {}),
          authorizationSubject: '109876543210987654321',
          targetMailboxResource: address,
        },
        state: 'connected',
        imap: endpoint('imap'),
        smtp: endpoint('smtp'),
      },
    }
  }
  if (session.importedToken) {
    const { protocol, canWrite, canSend } = session.importedToken
    const isChina = session.cloud === 'china21Vianet'
    const authority = session.authority ?? (providerId === 'microsoft-personal' ? 'consumers' : 'organizations')
    const config = {
      providerId,
      issuer: isChina
        ? `https://login.partner.microsoftonline.cn/${authority}/v2.0`
        : `https://login.microsoftonline.com/${authority}/v2.0`,
      clientRegistrationId: isChina
        ? `ms-token-cn-v1:work:${protocol === 'graph' ? 'g-rws' : 'i-rws'}:pub:${authority}:0000000000000000`
        : `ms-token-v1:${providerId === 'microsoft-personal' ? 'personal' : 'work'}:${protocol === 'graph' ? 'g-rws' : 'i-rws'}:pub:${authority}:0000000000000000`,
      ...(session.customClientId ? { customClientId: session.customClientId } : {}),
      authorizationSubject: protocol === 'graph' ? `graph-inbox:mock-${id}` : `imap-mailbox:${address.toLowerCase()}`,
      targetMailboxResource: address,
      reauthorization: 'importedToken' as const,
      canSend,
      canWrite,
    }
    if (protocol === 'imapSmtp') {
      return {
        ...accountFromConfig(id, 1, {
          ...profile, syncWindow: profile.syncWindow ?? null, syncInterval: profile.syncInterval ?? null, offlineWindow: profile.offlineWindow ?? null, emailAddress: address, providerId, route: session.route,
          imap: { host: isChina ? 'partner.outlook.cn' : 'outlook.office365.com', port: 993, tls: 'implicit', username: address },
          smtp: { host: isChina ? 'smtp.partner.outlook.cn' : providerId === 'microsoft-personal' ? 'smtp-mail.outlook.com' : 'smtp.office365.com', port: 587, tls: 'startTls', username: address },
          authentication: { kind: 'oauth2', configuration: config },
        }),
        authentication: {
          kind: 'oauth2',
          configuration: config,
          state: 'connected',
          imap: endpoint('imap'),
          smtp: endpoint('smtp'),
        },
      }
    }
    return {
      ...accountFromConfig(id, 1, {
        ...profile, syncWindow: profile.syncWindow ?? null, syncInterval: profile.syncInterval ?? null, offlineWindow: profile.offlineWindow ?? null, emailAddress: address, providerId, route: session.route,
        backend: 'graph',
        authentication: { kind: 'oauth2', configuration: config },
      }),
      authentication: {
        kind: 'oauth2',
        configuration: config,
        state: 'connected',
        imap: endpoint('graph'),
        smtp: endpoint('graph'),
      },
    }
  }
  const isChinaByo = session.cloud === 'china21Vianet'
  const chinaAuthority = session.authority ?? 'organizations'
  return {
    ...accountFromConfig(id, 1, {
      ...profile, syncWindow: profile.syncWindow ?? null, syncInterval: profile.syncInterval ?? null, offlineWindow: profile.offlineWindow ?? null, emailAddress: address, providerId, route: session.route,
      backend: 'graph',
      authentication: { kind: 'oauth2', configuration: { providerId, ...placeholder } },
    }),
    authentication: {
      kind: 'oauth2',
      configuration: {
        providerId,
        issuer: isChinaByo
          ? 'https://login.partner.microsoftonline.cn/00000000-0000-0000-0000-000000000000/v2.0'
          : 'https://login.microsoftonline.com/00000000-0000-0000-0000-000000000000/v2.0',
        clientRegistrationId: isChinaByo
          ? `ms-cn-byo-v1:pub:${chinaAuthority}:0000000000000000`
          : `${providerId}-graph-v1`,
        ...(isChinaByo && session.customClientId ? { customClientId: session.customClientId } : {}),
        authorizationSubject: '00000000-0000-0000-0000-000000000000/00000000-0000-0000-0000-000000000001',
        targetMailboxResource: address,
      },
      state: 'connected',
      imap: endpoint('graph'),
      smtp: endpoint('graph'),
    },
  }
}

function accountFromConfig(id: string, revision: number, config: AccountConfigInput): Account {
  const now = new Date().toISOString()
  const route: RouteConfig =
    config.route.kind === 'custom'
      ? {
          ...config.route,
          authentication: config.route.authentication && {
            username: config.route.authentication.username,
            passwordConfigured: true,
            trust: 'trusted',
          },
        }
      : config.route
  const separate = config.authentication.kind === 'password' && config.authentication.mode === 'separate'
  const auth = (suffix: string) => ({ id: `${id}-${suffix}`, generation: 1, passwordConfigured: true, trust: 'trusted' as const })
  const protocolAuth = (suffix: string) => ({ id: `${id}-${suffix}`, generation: 1, credentialConfigured: true, trust: 'trusted' as const })
  const pop3 = 'pop3' in config
    ? {
        kind: 'pop3' as const,
        pop3: protocolAuth('pop3'),
        ...(config.smtp ? { smtp: protocolAuth('smtp') } : {}),
      }
    : null
  return {
    id,
    revision,
    displayName: config.displayName,
    color: config.color ?? null,
    useProviderIcon: config.useProviderIcon ?? true,
    syncWindow: config.syncWindow ?? null,
    syncInterval: config.syncInterval ?? null,
    offlineWindow: config.offlineWindow ?? null,
    senderName: config.senderName?.trim() || null,
    emailAddress: config.emailAddress,
    providerId: config.providerId,
    mailboxSourceId: `mock-${id}`,
    ...('ews' in config ? { backend: 'ews' as const, ews: config.ews } : 'pop3' in config
      ? { backend: 'pop3' as const, pop3: config.pop3, ...(config.smtp ? { smtp: config.smtp } : {}) }
      : 'backend' in config && config.backend === 'graph' ? { backend: 'graph' as const }
      : 'imap' in config ? { imap: config.imap, smtp: config.smtp } : { backend: 'local' as const }),
    authentication: 'ews' in config ? { kind: 'ewsNtlm', credential: auth('ews') } : pop3 ? pop3 : 'imap' in config ? (separate
      ? { kind: 'password', mode: 'separate', imap: auth('imap'), smtp: auth('smtp') }
      : { kind: 'password', mode: 'shared', imap: auth('shared'), smtp: auth('shared') }) : { kind: 'local' },
    route,
    routeRevision: 1,
    defaultRouteRevision: null,
    connectionStatus: 'unverified',
    createdAt: now,
    updatedAt: now,
  }
}

const DEFAULT_ACCOUNTS: Account[] = [
  accountFromConfig(WORK, 1, {
    displayName: '工作邮箱',
    useProviderIcon: true,
    syncWindow: null,
    syncInterval: null,
    offlineWindow: null,
    color: '#2563eb',
    senderName: null,
    emailAddress: 'lin.wei@example.com',
    providerId: null,
    imap: { host: 'imap.example.com', port: 993, tls: 'implicit', username: 'lin.wei@example.com' },
    smtp: { host: 'smtp.example.com', port: 465, tls: 'implicit', username: 'lin.wei@example.com' },
    authentication: { kind: 'password', mode: 'shared', password: { action: 'keep' } },
    route: { kind: 'direct' },
  }),
  accountFromConfig(PERSONAL, 1, {
    displayName: '个人邮箱',
    useProviderIcon: true,
    syncWindow: null,
    syncInterval: null,
    offlineWindow: null,
    color: '#16a34a',
    senderName: null,
    emailAddress: 'linwei.home@example.org',
    providerId: null,
    imap: { host: 'imap.example.org', port: 993, tls: 'implicit', username: 'linwei.home@example.org' },
    smtp: { host: 'smtp.example.org', port: 587, tls: 'startTls', username: 'linwei.home@example.org' },
    authentication: { kind: 'password', mode: 'shared', password: { action: 'keep' } },
    route: { kind: 'direct' },
  }),
]

const FOLDER_NAMES: [FolderRole, string][] = [
  ['inbox', '收件箱'],
  ['drafts', '草稿'],
  ['sent', '已发送'],
  ['archive', '归档'],
  ['junk', '垃圾邮件'],
  ['trash', '已删除'],
]

const folderId = (accountId: string, role: FolderRole) => `${accountId}:${role}`

/** User folders by account: `[path, name, parent path, selectable]`; `selectable: false` mimics IMAP `\\Noselect`. */
const DEFAULT_CUSTOM_FOLDERS: CustomFolders = {
  [WORK]: [
    ['projects', '项目', null, true],
    ['projects/mailx', 'MailX', 'projects', true],
    ['projects/q3', '第三季度', 'projects', true],
    ['clients', '客户', null, false],
    ['clients/east', '华东区', 'clients', true],
  ],
  [PERSONAL]: [['travel', '旅行', null, true]],
}

function normalizedSubject(subject: string): string {
  let rest = subject.trim()
  for (;;) {
    const next = rest.replace(/^(re|fwd|fw|回复|答复|转发)\s*[:：]\s*/i, '')
    if (next === rest) return rest.trim().toLowerCase()
    rest = next
  }
}

function buildFolders(accountId: string, emails: EmailDetail[], customFolders: CustomFolders): Folder[] {
  const custom = (customFolders[accountId] ?? []).map(
    ([path, name, parent, selectable]) => [`${accountId}:${path}`, name, 'other', parent && `${accountId}:${parent}`, selectable] as const,
  )
  const system = FOLDER_NAMES.map(([role, name]) => [folderId(accountId, role), name, role, null, true] as const)
  return [...system, ...custom].map(([id, name, role, parentId, selectable]) => {
    const inFolder = emails.filter((email) => email.summary.folderId === id)
    return {
      id,
      accountId,
      parentId,
      name,
      role,
      selectable,
      countsKnown: true,
      unreadCount: inFolder.filter((email) => !email.summary.isRead && !email.summary.archived).length,
      totalCount: inFolder.length,
      archivedCount: inFolder.filter((email) => email.summary.archived).length,
      origin: 'remote',
      archivedUnreadCount: inFolder.filter((email) => email.summary.archived && !email.summary.isRead).length,
      ...(selectable && role === 'archive' ? { serverArchiveTarget: true } : {}),
    }
  })
}

export type CustomFolders = Record<string, [string, string, string | null, boolean][]>

export type Seed = {
  account: string
  role?: FolderRole
  /** Path of a user folder from `CUSTOM_FOLDERS`; overrides `role`. */
  folder?: string
  from: MailAddress
  subject: string
  text: string
  hoursAgo: number
  /** A sent copy kept only on this device (`local-sent:` id), like the core's pending server copy. */
  localOnly?: boolean
  /** Recipients of a sent row; defaults to the team address. */
  to?: MailAddress[]
  read?: boolean
  starred?: boolean
  unsubscribe?: EmailUnsubscribe
  attachments?: [string, string, number][]
  /** The body has an HTML document, so it can be translated. */
  html?: boolean
  /** What the subject reads once translated; defaults to a bracketed copy. */
  translatedSubject?: string
  /** A known synthetic recognition result for browser UI previews. */
  verificationCode?: string
  /** Header only, like mail that just arrived: no preview and no body until something fetches it. */
  unfetched?: boolean
}

const ME_WORK = { name: '林伟', address: 'lin.wei@example.com' }
const ME_HOME = { name: '林伟', address: 'linwei.home@example.org' }

const DEFAULT_SEEDS: Seed[] = [
  {
    account: WORK,
    from: { name: '陈晓', address: 'chen.xiao@example.com' },
    subject: '第三季度产品路线图评审',
    text: '大家好，\n\n周四下午 3 点在 5 楼会议室评审第三季度路线图，请提前看一下附件里的草稿，重点关注同步模块的排期。\n\n如果时间冲突请回复我。\n\n陈晓',
    hoursAgo: 0.4,
    attachments: [['Q3 路线图草稿.pdf', 'application/pdf', 1_284_000]],
  },
  {
    account: WORK,
    from: { name: 'GitHub', address: 'notifications@github.example' },
    subject: '[MailX] Pull request #1: feat(desktop): add native-feeling custom title bar',
    text: '有新的评论等待你回复。\n\n> 在 Windows 上关闭按钮的悬停颜色看起来正确，Linux 还需要测试。',
    hoursAgo: 1.5,
  },
  // Three unread from one sender, so the Now page offers "Clean up".
  {
    account: WORK,
    from: { name: 'GitHub', address: 'notifications@github.example' },
    subject: '[MailX] Issue #14: sync stalls after wake',
    text: '有人在 Issue #14 下留言。',
    hoursAgo: 2.2,
  },
  {
    account: WORK,
    from: { name: 'GitHub', address: 'notifications@github.example' },
    subject: '[MailX] Pull request #2: fix(sync): resume after sleep',
    text: '有新的提交推送到这个拉取请求。',
    hoursAgo: 4.1,
  },
  {
    account: WORK,
    from: { name: '王芳', address: 'wang.fang@example.com' },
    subject: '回复：发票报销流程变更',
    text: '收到，我下周一前把十月份的发票整理好交给财务。新流程里电子发票是不是不需要再打印纸质版了？',
    hoursAgo: 3,
    read: true,
    starred: true,
  },
  {
    account: WORK,
    from: { name: '运维通知', address: 'ops@example.com' },
    subject: '周六凌晨数据库维护窗口',
    text: '本周六 02:00–04:00 将对主数据库进行版本升级，期间内部系统只读。请提前安排好需要写入的任务。',
    hoursAgo: 9,
    read: true,
  },
  {
    account: WORK,
    from: { name: '李娜', address: 'li.na@example.com' },
    folder: 'projects/mailx',
    subject: '设计稿：邮件列表的紧凑模式',
    text: '附上紧凑模式的两版设计，A 版本每行显示两行摘要，B 版本只显示主题。你更倾向哪一版？',
    hoursAgo: 26,
    attachments: [
      ['紧凑模式-A.png', 'image/png', 412_000],
      ['紧凑模式-B.png', 'image/png', 398_000],
    ],
  },
  {
    account: WORK,
    from: { name: '张强', address: 'zhang.qiang@example.com' },
    folder: 'projects/mailx',
    subject: '关于 IMAP IDLE 的兼容性测试结果',
    text: '测试了 6 家服务商，其中 2 家在空闲 29 分钟后会主动断开 IDLE，需要我们提前重连。详细表格见附件。',
    hoursAgo: 50,
    read: true,
    attachments: [['IDLE 兼容性.xlsx', 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet', 86_000]],
  },
  {
    account: WORK,
    role: 'sent',
    from: ME_WORK,
    subject: '回复：第二季度复盘',
    text: '谢谢大家，复盘纪要已经整理到共享文档，行动项负责人请在周五前更新进度。',
    hoursAgo: 75,
    read: true,
  },
  {
    account: WORK,
    role: 'sent',
    from: ME_WORK,
    to: [{ name: null, address: 'chen.yu@example.com' }, { name: null, address: 'zhao@example.com' }, { name: null, address: 'qian@example.com' }],
    subject: '周五评审安排',
    text: '各位好，周五下午三点评审，会议室已订好，请提前阅读附上的方案。',
    hoursAgo: 0.2,
    read: true,
    localOnly: true,
  },
  {
    account: WORK,
    role: 'drafts',
    from: ME_WORK,
    subject: '（无主题）',
    text: '关于下个版本的发布计划，我想先确认一下……',
    hoursAgo: 4,
    read: true,
  },
  {
    account: WORK,
    role: 'archive',
    from: { name: '人力资源部', address: 'hr@example.com' },
    subject: '年度体检预约通知',
    text: '年度体检预约通道已开放，请在 11 月 15 日前完成预约。',
    hoursAgo: 240,
    read: true,
  },
  {
    account: PERSONAL,
    from: { name: '中国国际航空', address: 'service@airline.example' },
    folder: 'travel',
    subject: '您的行程单：北京 — 上海 11月2日',
    text: '尊敬的旅客，您的航班 CA1501 将于 11 月 2 日 08:00 起飞，请提前 90 分钟到达机场办理值机。',
    hoursAgo: 2,
    attachments: [['电子行程单.pdf', 'application/pdf', 152_000]],
  },
  {
    account: WORK,
    folder: 'clients/east',
    from: { name: '赵敏', address: 'zhao.min@client.example' },
    subject: '合同续签的几点意见',
    text: '附件是我们法务对续签合同的修改意见，主要集中在服务等级和数据存放地两条，方便的话周三电话沟通。',
    hoursAgo: 20,
  },
  {
    account: PERSONAL,
    from: { name: '妈妈', address: 'mom@example.net' },
    subject: '周末回家吃饭吗',
    text: '周末有空回来吃饭吧，你爸买了条鱼。记得带上上次说的那本书。',
    hoursAgo: 6,
  },
  {
    account: PERSONAL,
    from: { name: '读书会', address: 'club@example.org' },
    subject: '十一月书单投票',
    text: '本月候选书目：《三体》《置身事内》《人类简史》。点击下面的链接投票，周日截止。',
    hoursAgo: 30,
    read: true,
  },
  {
    account: PERSONAL,
    role: 'junk',
    from: { name: '中奖通知', address: 'winner@prize.example' },
    subject: '恭喜您获得 iPhone 一部！！！',
    text: '点击链接领取奖品。',
    hoursAgo: 12,
  },
  {
    account: PERSONAL,
    from: { name: '物业服务中心', address: 'service@property.example' },
    subject: '停水通知',
    text: '因管道检修，11 月 1 日 9:00–15:00 小区 3、4 号楼停水，请提前储水。',
    hoursAgo: 80,
    read: true,
    starred: true,
  },
  // A conversation in the work account: two messages from the owner sit among the replies.
  {
    account: WORK,
    from: { name: '周明', address: 'zhou.ming@example.com' },
    subject: '十二月团建地点',
    text: '大家好，十二月团建想去郊外住一晚，目前有两个备选：莫干山和安吉。大家有偏好的话请回复我。\n\n周明',
    hoursAgo: 52,
    read: true,
  },
  {
    account: WORK,
    role: 'sent',
    from: ME_WORK,
    to: [{ name: '周明', address: 'zhou.ming@example.com' }],
    subject: 'Re: 十二月团建地点',
    text: '我倾向安吉，交通更方便，周五晚上出发也来得及。预算大概多少？',
    hoursAgo: 50,
    read: true,
  },
  {
    account: WORK,
    from: { name: '周明', address: 'zhou.ming@example.com' },
    subject: '回复：十二月团建地点',
    text: '人均 800 左右，含住宿和两顿饭。那就先按安吉来，我去问问民宿还有没有空位。',
    hoursAgo: 26,
    read: true,
  },
  {
    account: WORK,
    from: { name: '王芳', address: 'wang.fang@example.com' },
    subject: 'Re: 十二月团建地点',
    text: '好啊，周末可以。我问了两家民宿，12 月 13 日那个周末都有空位，需要的话我先帮大家占房。',
    hoursAgo: 2,
  },
  {
    account: WORK,
    role: 'sent',
    from: ME_WORK,
    to: [{ name: '王芳', address: 'wang.fang@example.com' }],
    subject: 'Re: Re: 十二月团建地点',
    text: '麻烦你先占房，我下午把名单发给你。',
    hoursAgo: 1,
    read: true,
  },
  {
    account: PERSONAL,
    from: { name: '东方航空', address: 'service@airline.example' },
    subject: '您的电子登机牌',
    text: '林伟先生，您好：\n\n您预订的航班电子登机牌见附件，请在登机前准备好身份证件。',
    hoursAgo: 5,
    attachments: [['电子登机牌.pdf', 'application/pdf', 96_000]],
  },
  {
    account: PERSONAL,
    from: { name: '云存储', address: 'no-reply@cloud.example' },
    subject: '登录验证码',
    text: '你的验证码是 482913，10 分钟内有效。如果不是你本人操作，请忽略这封邮件。',
    verificationCode: '482913',
    hoursAgo: 0.1,
  },
  // Just arrived: no preview and no body yet, so the Now page only learns of its code from the recognizer.
  {
    account: WORK,
    from: { name: '开发者平台', address: 'security@devplatform.example' },
    subject: '你的登录验证码',
    text: '你的登录验证码是 706152，5 分钟内有效。',
    verificationCode: '706152',
    unfetched: true,
    hoursAgo: 0.2,
  },
  // Older mail over the last two weeks, so the Now page has a believable
  // activity chart and a few people you write to.
  ...olderSeeds(),
]

/** Received and sent mail spread over the last two weeks, all read. */
function olderSeeds(): Seed[] {
  const chen = { name: '陈晓', address: 'chen.xiao@example.com' }
  const wang = { name: '王芳', address: 'wang.fang@example.com' }
  const github = { name: 'GitHub', address: 'notifications@github.example' }
  const mom = { name: '妈妈', address: 'mom@example.net' }
  const received = (account: string, from: MailAddress, subject: string, hoursAgo: number): Seed =>
    ({ account, from, subject, text: `${subject}。`, hoursAgo, read: true })
  const sent = (account: string, to: MailAddress, subject: string, hoursAgo: number): Seed =>
    ({ account, role: 'sent', from: account === WORK ? ME_WORK : ME_HOME, to: [to], subject, text: `${subject}。`, hoursAgo, read: true })
  return [
    received(WORK, chen, '同步模块排期调整', 40),
    sent(WORK, chen, '回复：同步模块排期调整', 44),
    received(WORK, chen, '本周站会纪要', 98),
    received(WORK, chen, '上线检查清单', 150),
    sent(WORK, chen, '回复：上线检查清单', 152),
    received(WORK, chen, '第二季度复盘材料', 230),
    sent(WORK, wang, '十月报销单据', 70),
    received(WORK, wang, '回复：十月报销单据', 72),
    received(WORK, wang, '财务系统切换说明', 190),
    sent(WORK, wang, '回复：财务系统切换说明', 260),
    received(WORK, github, '[MailX] Issue #12: IDLE reconnect', 20),
    received(WORK, github, '[MailX] Release v0.2.0', 64),
    received(WORK, github, '[MailX] Pull request #9 merged', 120),
    received(WORK, github, '[MailX] Issue #7 closed', 175),
    received(WORK, github, '[MailX] Workflow run failed', 210),
    received(WORK, github, '[MailX] Discussion #3', 300),
    received(PERSONAL, mom, '天冷了多穿点', 110),
    sent(PERSONAL, mom, '回复：天冷了多穿点', 112),
    received(PERSONAL, mom, '国庆的照片', 280),
  ]
}

type MockDataset = {
  accounts: Account[]
  seeds: Seed[]
  customFolders: CustomFolders
  /** The address each account's mail is delivered to. */
  me: Record<string, MailAddress>
  /** Whether the first seed has an HTML body (the browser preview shows a fixed document for it). */
  htmlFirst: boolean
  /** Whether some previews start unfetched, as for headers synced but not yet scrolled into view. */
  lazyPreviews: boolean
}

const DEFAULT_DATASET: MockDataset = {
  accounts: DEFAULT_ACCOUNTS,
  seeds: DEFAULT_SEEDS,
  customFolders: DEFAULT_CUSTOM_FOLDERS,
  me: { [WORK]: ME_WORK, [PERSONAL]: ME_HOME },
  htmlFirst: true,
  lazyPreviews: true,
}

/** Fictitious data for README screenshots, selected with `?seed=showcase` (or `VITE_MAILX_SEED=showcase` in the desktop dev build); see `mock-showcase.ts`. */
function showcaseDataset(): MockDataset {
  return {
    accounts: SHOWCASE_DATASET.accounts.map((account) => 'config' in account
      ? accountFromConfig(account.id, 1, account.config)
      : oauthAccountFromSession(account.id, {
        kind: 'create', providerId: account.oauth.providerId, route: { kind: 'direct' },
        hint: account.oauth.address, mailbox: account.oauth.address, attempts: 0,
      }, account.oauth.profile)),
    seeds: SHOWCASE_DATASET.seeds,
    customFolders: SHOWCASE_DATASET.customFolders,
    me: SHOWCASE_DATASET.me,
    htmlFirst: false,
    lazyPreviews: false,
  }
}

// Relative to load time so the list always looks recent.
const BASE_TIME = Date.now()

function buildEmails({ seeds, me: addresses, htmlFirst, lazyPreviews }: MockDataset): EmailDetail[] {
  return seeds.map((seed, index) => {
    const id = `mock-email-${index + 1}`
    const me = addresses[seed.account]
    const sent = seed.role === 'sent' || seed.role === 'drafts'
    const lazy = lazyPreviews && index % 2 === 1
    const recipients = seed.to ?? (sent ? [{ name: '团队', address: 'team@example.com' }] : [me])
    const summary: EmailSummary = {
      id: seed.localOnly ? `local-sent:${id}` : id,
      accountId: seed.account,
      folderId: seed.folder ? `${seed.account}:${seed.folder}` : folderId(seed.account, seed.role ?? 'inbox'),
      subject: seed.subject,
      from: seed.from,
      to: { addresses: recipients.slice(0, 3), total: recipients.length },
      localOnly: seed.localOnly ?? false,
      archived: false,
      preview: lazy || seed.unfetched ? '' : seed.text.replace(/\s+/g, ' ').slice(0, 120),
      receivedAt: new Date(BASE_TIME - seed.hoursAgo * 3_600_000).toISOString(),
      isRead: seed.read ?? false,
      isStarred: seed.starred ?? false,
      hasAttachment: (seed.attachments?.length ?? 0) > 0,
      // Lazy rows look like synced headers: no body or preview yet.
      bodyState: lazy || seed.unfetched ? 'missing' : 'ready',
      previewState: lazy || seed.unfetched ? 'missing' : 'ready',
      offlineState: lazy || seed.unfetched ? 'headersOnly' : 'offlineReady',
      pendingChanges: false,
      matchSnippet: null,
      senderGroup: null,
      isPriority: false,
      isBlocked: false,
    }
    return {
      summary,
      to: recipients,
      cc: [],
      replyTo: [],
      body: { text: seed.text, hasHtml: (htmlFirst && index === 0) || seed.html === true, truncated: false, remoteImagesBlocked: htmlFirst && index === 0 ? 1 : 0 },
      bodyFailure: null,
      receivedAs: null,
      attachments: (seed.attachments ?? []).map(([filename, mimeType, size], position) => ({
        id: `${id}-attachment-${position + 1}`,
        filename,
        mimeType,
        size,
        isInline: false,
      })),
      ...(seed.unsubscribe ? { unsubscribe: seed.unsubscribe } : {}),
    }
  })
}

/**
 * The overview's sender groups with the core's rules (storage/messages/overview.rs):
 * by lowercased address, `min` messages at least, most first, then the most recent,
 * at most five; the name is the newest non-empty one among the counted messages.
 */
function mockSenders(mails: EmailDetail[], min: number): OverviewSender[] {
  const groups = new Map<string, { count: number; last: string; name: { at: string; value: string } | null }>()
  for (const { summary } of mails) {
    const address = summary.from.address.toLowerCase()
    if (!address) continue
    const group = groups.get(address) ?? { count: 0, last: '', name: null }
    group.count += 1
    if (group.last < summary.receivedAt) group.last = summary.receivedAt
    const name = summary.from.name?.trim()
    if (name && (group.name === null || group.name.at < summary.receivedAt)) group.name = { at: summary.receivedAt, value: name }
    groups.set(address, group)
  }
  return [...groups]
    .filter(([, group]) => group.count >= min)
    .sort(([a, x], [b, y]) => y.count - x.count || y.last.localeCompare(x.last) || a.localeCompare(b))
    .slice(0, 5)
    .map(([address, group]) => ({ address, name: group.name?.value ?? null, count: group.count }))
}

/**
 * The overview's activity section with the core's rules (app/overview/activity.rs):
 * inbox mail per local day (archived included), the Sent view per week (the
 * mock keeps one row per sent message, so nothing needs merging), today's
 * inbox as listed, and the three addresses you corresponded with most that
 * you have written to at least once, never your own.
 */
function mockActivity(
  emails: EmailDetail[],
  role: (email: EmailDetail) => FolderRole | null | undefined,
  own: Set<string>,
  dayStarts: string[],
  now: number,
): OverviewActivity {
  const invalid = () => new MailxClientError({ code: 'validation', field: 'dayStarts', message: '配置参数无效。' })
  const starts = dayStarts.map((start) => Date.parse(start))
  if (starts.length !== 14 || starts.some(Number.isNaN)) throw invalid()
  if (starts.some((start, index) => index > 0 && start <= starts[index - 1]) || starts[13] > now) throw invalid()
  const time = (email: EmailDetail) => Date.parse(email.summary.receivedAt)
  // Half-open ranges; the last one ends at `now` inclusive, as in the core.
  const end = now + 1
  const between = (email: EmailDetail, from: number, to: number) => time(email) >= from && time(email) < to
  const inbox = emails.filter((email) => role(email) === 'inbox')
  const sent = emails.filter((email) => role(email) === 'sent')
  const bounds = [...starts, end]
  const received = starts.map((_, index) => inbox.filter((email) => between(email, bounds[index], bounds[index + 1])).length)
  const sum = (counts: number[]) => counts.reduce((total, count) => total + count, 0)
  const recipients = (email: EmailDetail) => [...new Set([...email.to, ...email.cc].map((row) => row.address.toLowerCase()))]
  const writtenTo = new Set(sent.flatMap(recipients))
  type Tally = { count: number, last: number, name: { at: number, value: string } | null }
  const tally = new Map<string, Tally>()
  const mention = (address: string, at: number, name: string | null | undefined) => {
    const row = tally.get(address) ?? { count: 0, last: 0, name: null }
    row.count += 1
    row.last = Math.max(row.last, at)
    const value = name?.trim()
    if (value && (!row.name || row.name.at < at)) row.name = { at, value }
    tally.set(address, row)
  }
  for (const email of inbox.filter((row) => between(row, starts[7], end))) {
    mention(email.summary.from.address.toLowerCase(), time(email), email.summary.from.name)
  }
  for (const email of sent.filter((row) => between(row, starts[7], end))) {
    for (const address of recipients(email)) {
      mention(address, time(email), [...email.to, ...email.cc].find((row) => row.address.toLowerCase() === address && row.name)?.name)
    }
  }
  const topContacts = [...tally]
    .filter(([address]) => writtenTo.has(address) && !own.has(address))
    .sort(([a, x], [b, y]) => y.count - x.count || y.last - x.last || a.localeCompare(b))
    .slice(0, 3)
    .map(([address, row]) => ({ address, name: row.name?.value ?? null, count: row.count }))
  const today = inbox.filter((email) => !email.summary.archived && between(email, starts[13], end))
  return {
    days: starts.map((start, index) => ({ start: new Date(start).toISOString(), received: received[index] })),
    receivedLastWeek: sum(received.slice(7)),
    receivedPreviousWeek: sum(received.slice(0, 7)),
    sentLastWeek: sent.filter((email) => between(email, starts[7], end)).length,
    sentPreviousWeek: sent.filter((email) => between(email, starts[0], starts[7])).length,
    // The mock holds every message it will ever show.
    previousWeekComplete: true,
    topContacts,
    today: { received: today.length, unread: today.filter((email) => !email.summary.isRead).length },
  }
}

const NO_REPLY = ['noreply', 'no-reply', 'donotreply', 'do-not-reply', 'mailer-daemon', 'postmaster']

/** The core's matching for `contacts_suggest` (accounts/contacts.rs); `wanted` is lowercased. */
function contactMatches(wanted: string, address: string, name: string | null): boolean {
  const domain = address.includes('@') ? address.slice(address.lastIndexOf('@') + 1) : null
  if (address.startsWith(wanted) || domain?.startsWith(wanted)) return true
  if (!name) return false
  return matchNameRange(name, wanted) !== null
}

/**
 * Recipient suggestions with the core's rules (sending.md 17.4): senders outside junk and
 * trash plus recipients of sent mail, never your own or no-reply addresses; people you wrote
 * to first, then sent × 3 + received, the newest exchange and the address.
 */
function mockContactSuggestions(
  emails: EmailDetail[],
  role: (email: EmailDetail) => FolderRole | null | undefined,
  own: Set<string>,
  query: string,
  limit = 8,
): ContactSuggestion[] {
  if (!Number.isInteger(limit) || limit < 1 || limit > 20) throw new MailxClientError({ code: 'validation', field: 'limit', message: '配置参数无效。' })
  const trimmed = query.trim()
  if ([...trimmed].length > 320) throw new MailxClientError({ code: 'validation', field: 'query', message: '配置参数无效。' })
  if (!trimmed) return []
  const wanted = trimmed.toLowerCase()
  type Person = { sent: number, received: number, last: string, name: { at: string, value: string } | null }
  const people = new Map<string, Person>()
  const mention = (rawAddress: string, at: string, name: string | null | undefined, sent: boolean) => {
    const address = rawAddress.toLowerCase()
    const local = address.includes('@') ? address.slice(0, address.lastIndexOf('@')) : address
    if (!address || own.has(address) || NO_REPLY.some((pattern) => local.includes(pattern))) return
    const row = people.get(address) ?? { sent: 0, received: 0, last: '', name: null }
    if (sent) row.sent += 1
    else row.received += 1
    if (row.last < at) row.last = at
    const value = name?.trim()
    if (value && (!row.name || row.name.at < at)) row.name = { at, value }
    people.set(address, row)
  }
  for (const email of emails) {
    const folder = role(email)
    if (folder === 'junk' || folder === 'trash') continue
    const at = email.summary.receivedAt
    if (folder === 'sent') {
      const recipients = new Map<string, string | null>()
      for (const row of [...email.to, ...email.cc]) {
        const key = row.address.toLowerCase()
        if (!recipients.get(key)) recipients.set(key, row.name ?? null)
      }
      for (const [address, name] of recipients) mention(address, at, name, true)
    }
    mention(email.summary.from.address, at, email.summary.from.name, false)
  }
  return [...people]
    .filter(([address, row]) => contactMatches(wanted, address, row.name?.value ?? null))
    .sort(([a, x], [b, y]) => Number(y.sent > 0) - Number(x.sent > 0)
      || (y.sent * 3 + y.received) - (x.sent * 3 + x.received)
      || y.last.localeCompare(x.last)
      || (a < b ? -1 : a > b ? 1 : 0))
    .slice(0, limit)
    .map(([address, row]) => {
      const name = row.name?.value ?? null
      const nameMatch = name ? matchNameRange(name, wanted) : null
      return { name, ...(nameMatch ? { nameMatch } : {}), address }
    })
}

/** Browser preview only (`?seed=outbox`): one rich draft plus sends that end failed, unknown and retrying. */
export async function seedPreviewOutbox(client: MailxClient) {
  const make = async (to: string, subject: string, bodyText: string) => {
    const draft = await client.createDraft({
      accountId: null, to: [{ name: null, address: to }], cc: [], bcc: [], subject, bodyHtml: mockPlainToHtml(bodyText), clientMutationId: randomUuid(),
    })
    return draft
  }
  const preview = await client.createDraft({
    accountId: null, to: [{ name: null, address: 'team@example.com' }], cc: [], bcc: [], subject: '周会纪要（草稿）', clientMutationId: randomUuid(),
    bodyHtml: '<h2>本周进展</h2><p>各位好，</p><p>本周已完成 <strong>邮件卡片优化</strong> 和 <span data-color="blue">草稿富文本预览</span>。</p><p><br></p><ul><li><p>状态点与常用操作保持紧凑</p></li><li><p>阅读时保留标题、列表和引用</p></li></ul><p><br></p><blockquote><p>下周重点：<mark data-highlight="yellow">完善阅读体验</mark></p></blockquote><p><br></p><p data-align="right"><em>林伟</em></p>',
  })
  await client.addAttachments(preview.id, preview.revision)
  for (const [to, subject] of [['fail@example.com', '报价单'], ['unknown@example.com', '合同终稿'], ['retry@example.com', '会议邀请']] as const) {
    const draft = await make(to, subject, '正文')
    await client.queueSend({ draftId: draft.id, expectedRevision: draft.revision, clientMutationId: randomUuid() })
  }
}

/**
 * Browser-mode only, never a product feature: the recipients decide how the simulated
 * send ends so the failure UI can be exercised without a server.
 *   fail@...     the server rejects that recipient (state `failed`)
 *   unknown@...  no final reply arrives (state `unknown`)
 *   retry@...    the first attempt fails before any data and is retried after 30 s
 *                (state stays `queued` with a next attempt; "立即重试" then succeeds)
 *   copyfail@... the send is accepted, but a requested server copy fails until retried
 * Anything else is accepted.
 */
type Simulated = { kind: 'accept' } | { kind: 'fail'; address: string } | { kind: 'unknown' } | { kind: 'retry' } | { kind: 'copyFailed' }
function simulatedOutcome(addresses: string[]): Simulated {
  const find = (prefix: string) => addresses.find((address) => address.toLowerCase().startsWith(prefix))
  const failing = find('fail@')
  if (failing) return { kind: 'fail', address: failing }
  if (find('unknown@')) return { kind: 'unknown' }
  if (find('retry@')) return { kind: 'retry' }
  if (find('copyfail@')) return { kind: 'copyFailed' }
  return { kind: 'accept' }
}

type QueueInput = {
  clientMutationId: string
  draftId: string
  accountId: string
  senderEmailAddress: string
  fromWildcard: boolean
  subject: string
  recipients: string[]
  recipientCount: number
  undoMs: number
  scheduledAt?: string | null
  simulate?: Simulated
  /** Omitted when no IMAP write is needed; null when the Sent folder was missing. */
  copyFolder?: string | null
}

/**
 * The browser-mode send queue: queued -> sending -> accepted on timers. It only
 * imitates the core's state machine for designing the UI. Nothing is sent, and
 * the replies and message ids are visibly synthetic.
 */
function createMockOutbox(stepMs: number, senderIssue: (item: OutboxItem) => string | null,
  defaultSentFolder: (accountId: string) => string | null, copyChanged: (accountId: string) => void) {
  const items = new Map<string, OutboxItem>()
  const byMutation = new Map<string, string>()
  const listeners = new Set<(change: OutboxChanged) => void>()
  const timers = new Map<string, ReturnType<typeof setTimeout>>()
  const plans = new Map<string, Simulated>()
  const copyFolders = new Map<string, string | null>()
  const wildcardItems = new Set<string>()
  const api = {
    onAccepted: undefined as ((item: OutboxItem) => void) | undefined,
    onCanceled: undefined as ((item: OutboxItem) => void) | undefined,
    onFailed: undefined as ((item: OutboxItem) => void) | undefined,
    acceptedWildcardAddresses: () => [...items.values()].filter((item) => item.state === 'accepted' && wildcardItems.has(item.id)).map((item) => item.senderEmailAddress),
    hasAcceptedSender: (accountId: string, address: string) => [...items.values()].some((item) =>
      item.accountId === accountId && item.state === 'accepted' && address.toLowerCase() === item.senderEmailAddress.toLowerCase()),
    byMutation: (id: string) => (byMutation.has(id) ? items.get(byMutation.get(id)!) : undefined),
    /** Accounts that have sent (not undone), the most recent first, as the core picks a sender. */
    recentSenders: () => [...new Set([...items.values()].filter((item) => item.state !== 'canceled').map((item) => item.accountId).reverse())],
    require(id: string) {
      const item = items.get(id)
      if (!item) throw new MailxClientError(missing)
      return item
    },
    queue(input: QueueInput) {
      const now = new Date()
      const id = randomUuid()
      const scheduledAt = input.scheduledAt ? new Date(input.scheduledAt).toISOString() : null
      const delayMs = scheduledAt ? Math.max(0, Date.parse(scheduledAt) - now.getTime()) : input.undoMs
      const item: OutboxItem = {
        id, draftId: input.draftId, accountId: input.accountId, senderEmailAddress: input.senderEmailAddress, messageId: `<mock-${id}@mock.invalid>`, subject: input.subject,
        recipients: input.recipients, recipientCount: input.recipientCount, state: 'queued',
        notBefore: scheduledAt ?? new Date(now.getTime() + input.undoMs).toISOString(), scheduledAt, dataStartedAt: null, attempts: 0, nextAttemptAt: null,
        firstQueuedAt: now.toISOString(), error: null, acceptedAt: null, serverReply: null, serverCopyMessageId: null, copyStatus: 'notNeeded', copyError: null,
        resolution: null, supersededBy: null, createdAt: now.toISOString(), updatedAt: now.toISOString(),
      }
      items.set(id, item)
      if (input.copyFolder !== undefined) {
        copyFolders.set(id, input.copyFolder)
        item.copyStatus = input.copyFolder === null ? 'failed' : 'pending'
        item.copyError = input.copyFolder === null ? 'noFolder' : null
      }
      if (input.fromWildcard) wildcardItems.add(id)
      plans.set(id, input.simulate ?? { kind: 'accept' })
      byMutation.set(input.clientMutationId, id)
      announce(item)
      // Cap browser setTimeout delay so long schedules don't overflow 32-bit timer limits in preview mode.
      const MAX_TIMEOUT = 2_147_483_000
      timers.set(id, setTimeout(() => begin(id), Math.min(delayMs + stepMs, MAX_TIMEOUT)))
      return item
    },
    list(accountId: string | null, includeAll: boolean) {
      return [...items.values()]
        .filter((item) => (!accountId || item.accountId === accountId) &&
          (includeAll || item.state === 'queued' || item.state === 'sending' || item.state === 'failed' || (item.state === 'unknown' && !item.resolution)
            || (item.state === 'accepted' && (item.copyStatus === 'failed' || item.copyStatus === 'pending'))))
        .sort((a, b) => b.createdAt.localeCompare(a.createdAt) || b.id.localeCompare(a.id))
    },
    cancel(id: string) {
      const item = api.require(id)
      if (item.state === 'sending') throw new MailxClientError({ code: 'alreadySending', message: '已经开始发送，无法撤销。', field: null })
      if (item.state !== 'queued') throw new MailxClientError({ code: 'conflict', message: '当前状态不能撤销。', field: null })
      clearTimeout(timers.get(id))
      set(item, 'canceled')
      api.onCanceled?.(item)
      return item
    },
    cancelSilent(id: string) {
      const item = api.require(id)
      clearTimeout(timers.get(id))
      timers.delete(id)
      item.state = 'canceled'
      item.nextAttemptAt = null
      item.updatedAt = new Date().toISOString()
    },
    /** A draft's failed and canceled items go with the draft, as in the core. */
    dropDead(draftId: string) {
      for (const item of [...items.values()]) {
        if (item.draftId === draftId && (item.state === 'failed' || item.state === 'canceled')) api.remove(item.id)
      }
    },
    remove(id: string) {
      clearTimeout(timers.get(id))
      timers.delete(id)
      plans.delete(id)
      copyFolders.delete(id)
      items.delete(id)
      for (const [mutation, itemId] of byMutation) if (itemId === id) byMutation.delete(mutation)
    },
    retryNow(id: string) {
      const item = api.require(id)
      if (item.state !== 'queued' || !item.nextAttemptAt) throw new MailxClientError({ code: 'conflict', message: '当前状态不能重试。', field: null })
      clearTimeout(timers.get(id))
      begin(id)
      return item
    },
    sendNow(id: string) {
      const item = api.require(id)
      if (item.state === 'sending') throw new MailxClientError({ code: 'alreadySending', message: '已经开始发送。', field: null })
      if (item.state !== 'queued') throw new MailxClientError({ code: 'conflict', message: '当前状态不能立即发送。', field: null })
      clearTimeout(timers.get(id))
      const now = new Date().toISOString()
      item.notBefore = now
      item.scheduledAt = null
      item.nextAttemptAt = null
      item.updatedAt = now
      announce(item)
      timers.set(id, setTimeout(() => begin(id), stepMs))
      return item
    },
    retryCopy(id: string) {
      const item = api.require(id)
      if (item.state !== 'accepted' || item.copyStatus !== 'failed') throw new MailxClientError({ code: 'conflict', message: '', field: null })
      if (!copyFolders.get(id)) copyFolders.set(id, defaultSentFolder(item.accountId))
      item.copyStatus = 'pending'
      item.copyError = null
      item.updatedAt = new Date().toISOString()
      copyChanged(item.accountId)
      scheduleCopy(item, false)
      return item
    },
    resolve(id: string, resolution: 'markSent' | 'resend') {
      const item = api.require(id)
      if (item.state !== 'unknown' || item.resolution) throw new MailxClientError({ code: 'conflict', message: '当前状态不需要确认。', field: null })
      if (resolution === 'markSent') {
        item.resolution = 'markedSent'
        item.acceptedAt = new Date().toISOString()
        set(item, 'accepted')
        api.onAccepted?.(item)
        scheduleCopy(item, false)
        return item
      }
      item.resolution = 'resent'
      const next = api.queue({
        clientMutationId: randomUuid(), draftId: item.draftId ?? '', accountId: item.accountId, senderEmailAddress: item.senderEmailAddress, subject: item.subject,
        recipients: item.recipients, recipientCount: item.recipientCount, fromWildcard: wildcardItems.has(item.id), undoMs: 0, simulate: { kind: 'accept' },
        copyFolder: copyFolders.get(id),
      })
      next.messageId = item.messageId
      item.supersededBy = next.id
      return next
    },
    subscribe(listener: (change: OutboxChanged) => void) {
      listeners.add(listener)
      return () => { listeners.delete(listener) }
    },
    removeAccount(accountId: string) {
      const affected = [...items.values()].filter((item) => item.accountId === accountId)
      if (affected.some((item) => item.state === 'sending')) throw new MailxClientError({ code: 'alreadySending', message: '', field: null })
      for (const item of affected) {
        clearTimeout(timers.get(item.id))
        timers.delete(item.id)
        plans.delete(item.id)
        copyFolders.delete(item.id)
        items.delete(item.id)
        wildcardItems.delete(item.id)
      }
      for (const [mutation, itemId] of byMutation) if (!items.has(itemId)) byMutation.delete(mutation)
    },
  }

  function scheduleCopy(item: OutboxItem, simulateFailure: boolean) {
    if (item.copyStatus !== 'pending') return
    timers.set(item.id, setTimeout(() => {
      item.copyError = !copyFolders.get(item.id) ? 'noFolder' : simulateFailure ? 'serverRejected' : null
      item.copyStatus = item.copyError ? 'failed' : 'written'
      item.updatedAt = new Date().toISOString()
      copyChanged(item.accountId)
    }, stepMs))
  }
  function announce(item: OutboxItem) {
    const change: OutboxChanged = {
      accountId: item.accountId, outboxId: item.id, draftId: item.draftId, state: item.state, attempts: item.attempts,
      nextAttemptAt: item.nextAttemptAt, errorReason: item.error?.reason ?? null,
    }
    listeners.forEach((listener) => listener(change))
  }
  function set(item: OutboxItem, state: OutboxState) {
    item.state = state
    item.updatedAt = new Date().toISOString()
    announce(item)
  }
  function begin(id: string) {
    const item = items.get(id)
    if (!item || item.state !== 'queued') return
    const reason = senderIssue(item)
    if (reason) {
      item.error = { reason, smtpCode: null, text: null, rejected: [] }
      set(item, 'failed')
      api.onFailed?.(item)
      return
    }
    item.attempts += 1
    item.nextAttemptAt = null
    const plan = plans.get(id) ?? { kind: 'accept' }
    if (plan.kind === 'retry' && item.attempts === 1) {
      // Before any data: back to the queue with a retry scheduled, like a refused connection.
      item.error = { reason: 'connect', smtpCode: null, text: 'mock: connection refused (simulated)', rejected: [] }
      item.nextAttemptAt = new Date(Date.now() + 30_000).toISOString()
      set(item, 'queued')
      timers.set(id, setTimeout(() => begin(id), 30_000))
      return
    }
    item.dataStartedAt = new Date().toISOString()
    set(item, 'sending')
    timers.set(id, setTimeout(() => {
      if (plan.kind === 'fail') {
        item.error = { reason: 'recipientsRejected', smtpCode: 550, text: null, rejected: [{ address: plan.address, code: 550, text: 'mock: mailbox unavailable (simulated)' }] }
        item.dataStartedAt = null
        set(item, 'failed')
        api.onFailed?.(item)
        return
      }
      if (plan.kind === 'unknown') {
        item.error = { reason: 'unknown', smtpCode: null, text: 'connectionLost', rejected: [] }
        set(item, 'unknown')
        return
      }
      item.error = null
      item.acceptedAt = new Date().toISOString()
      item.serverReply = { code: 250, text: 'mock: accepted (simulated, nothing was sent)' }
      set(item, 'accepted')
      api.onAccepted?.(item)
      scheduleCopy(item, plan.kind === 'copyFailed')
    }, stepMs))
  }
  return api
}
