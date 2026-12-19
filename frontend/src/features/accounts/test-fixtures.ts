import { mergeMockProfiles } from '@/lib/mock-profiles'
import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { vi } from 'vitest'
import type { Account, AccountSyncState, FolderSyncState } from '@/generated/accounts'
import type { StartupStatus } from '@/generated/startup'
import { DEFAULT_APPEARANCE } from '@/lib/appearance'
import { MailxClientError, type MailxClient } from '@/lib/mailx-client'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { DEFAULT_LAYOUT } from '@/features/shell/layout-defaults'
import { mockMcpAgents } from '@/features/mcp/mock-agents'

export function exampleAccount(): Account & { imap: import('@/generated/accounts').ConnectionConfig; smtp: import('@/generated/accounts').ConnectionConfig; authentication: Extract<Account['authentication'], { kind: 'password' }> }
export function exampleAccount(overrides: Partial<Account>): Account & { imap: import('@/generated/accounts').ConnectionConfig; smtp: import('@/generated/accounts').ConnectionConfig }
export function exampleAccount(overrides: Partial<Account> = {}): Account {
  return {
    id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', revision: 3,
    displayName: '工作邮箱', color: null, senderName: null, useProviderIcon: true, syncWindow: null, emailAddress: 'work@example.com', providerId: null,
    mailboxSourceId: 'source-a', imap: { host: 'imap.example.com', port: 993, tls: 'implicit', username: 'receive@example.com' },
    smtp: { host: 'smtp.example.com', port: 465, tls: 'implicit', username: 'send@example.com' },
    authentication: { kind: 'password', mode: 'shared', imap: { id: 'auth-a', generation: 1, passwordConfigured: true, trust: 'trusted' }, smtp: { id: 'auth-a', generation: 1, passwordConfigured: true, trust: 'trusted' } },
    route: { kind: 'direct' }, routeRevision: 1, defaultRouteRevision: null, connectionStatus: 'unverified',
    createdAt: '2026-10-16T00:00:00Z', updatedAt: '2026-10-16T00:00:00Z', ...overrides,
  }
}

/** Use the same account identity with an Exchange-only connection. */
export function exampleEwsAccount(base: ReturnType<typeof exampleAccount>): Account {
  const { imap, smtp, ...common } = base
  void smtp
  return {
    ...common, backend: 'ews', ews: { url: 'https://example.invalid/EWS/Exchange.asmx', username: imap.username },
    authentication: { kind: 'ewsNtlm', credential: exampleAccount().authentication.imap },
  }
}

export function exampleFolderSyncState(folderId: string, overrides: Partial<FolderSyncState> = {}): FolderSyncState {
  return { folderId, phase: 'idle', lastSyncedAt: '2026-10-18T08:00:00.000Z', failure: null, failureSince: null, dataRevision: 0, ...overrides }
}

/** A POP3 mailbox: `smtp` present makes it a sender, absent keeps it receive-only. */
export function examplePop3Account(overrides: Partial<Extract<Account, { backend: 'pop3' }>> = {}): Extract<Account, { backend: 'pop3' }> {
  const base: Account = {
    id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', revision: 4,
    displayName: '旧邮箱', color: null, senderName: null, useProviderIcon: false, syncWindow: null,
    emailAddress: 'me@pop3.example.com', providerId: 'pop3', mailboxSourceId: 'source-p',
    backend: 'pop3',
    pop3: {
      host: 'pop3.example.com', port: 995, tls: 'implicit', username: 'me',
      leaveOnServer: 'keepForever', deleteOnServerWhenDeletedLocally: false, supportsUidl: true,
      markHistoryReadOnFirstSync: false,
    },
    authentication: { kind: 'pop3', pop3: { id: 'auth-p', generation: 1, credentialConfigured: true, trust: 'trusted' } },
    route: { kind: 'direct' }, routeRevision: 1, defaultRouteRevision: null,
    connectionStatus: 'unverified', createdAt: '2026-11-01T00:00:00Z', updatedAt: '2026-11-01T00:00:00Z',
  }
  return { ...base, ...overrides } as Extract<Account, { backend: 'pop3' }>
}

export function exampleSyncState(overrides: Partial<AccountSyncState> = {}): AccountSyncState {
  return {
    accountId: exampleAccount().id, mailboxSourceId: 'source-a', generation: 1, sequence: 1, folderRevision: 0,
    phase: 'idle', lastSyncedAt: '2026-10-18T08:00:00.000Z', failure: null, failureSince: null, folders: [], ...overrides,
  }
}

export function testClient(rows: Account[] = [], startup: StartupStatus = { state: 'ready', revision: 1 }) {
  let preferences: import('@/generated/accounts').AppSettings = { profiles: { profiles: [], activeProfileId: null, shortcutSlots: [] }, general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true }, network: { route: { kind: 'system' } }, mail: DEFAULT_MAIL_SETTINGS, appearance: DEFAULT_APPEARANCE, security: { remoteImages: 'ask', senderAvatars: false, trustedImageSenders: [], trustedImageDomains: [] }, layout: DEFAULT_LAYOUT, notifications: DEFAULT_NOTIFICATIONS, badge: DEFAULT_BADGE, now: DEFAULT_NOW, compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window' }, mcp: { enabled: false, allowTrash: false }, assistant: { enabled: true, model: null, consented: null, excludedAccounts: [], organize: 'direct' as const, aiDrafts: 'direct' as const, send: 'confirm' as const, instructions: '', saveHistory: true, readHtml: false, summary: { auto: false, senders: [], style: 'brief' as const, language: { mode: 'interface' as const }, collapsed: false }, actionItems: { autoExtract: false, promptDismissed: false } }, translation: { provider: null, microsoftRegion: '', route: { kind: 'inherit' }, targetLanguage: 'auto', suggest: true, neverSuggest: [], alwaysTranslate: [], includeQuotes: false, comparisonLayout: 'inline', comparisonStyle: 'quote', consentedProvider: null, consentedAi: null } }
  let networkProxyPasswordConfigured = false
  let settingsRevision = 0
  let autostart = { enabled: false, available: true }
  let defaultMailClient = { isDefault: false, available: true, opensSystemSettings: false }
  const settingsSnapshot = () => ({ settings: preferences, effectiveLocale: preferences.general.language === 'en' ? 'en' as const : 'zh-CN' as const, revision: settingsRevision, stored: true, recovered: false })
  let mcpAgents = mockMcpAgents({ command: '/opt/MailX/mailx-mcp', args: ['--discovery', '/data/mcp-discovery.json'], display: { command: '/opt/MailX/mailx-mcp', discovery: '~/data/mcp-discovery.json' } })
  return {
    available: true,
    getAutostart: vi.fn<MailxClient['getAutostart']>().mockImplementation(async () => ({ ...autostart })),
    setAutostart: vi.fn<MailxClient['setAutostart']>().mockImplementation(async (enabled) => (autostart = { enabled, available: true })),
    getDefaultMailClient: vi.fn<MailxClient['getDefaultMailClient']>().mockImplementation(async () => ({ ...defaultMailClient })),
    setDefaultMailClient: vi.fn<MailxClient['setDefaultMailClient']>().mockImplementation(async () => (defaultMailClient = { ...defaultMailClient, isDefault: true })),
    getStartupStatus: vi.fn<MailxClient['getStartupStatus']>().mockResolvedValue(startup),
    retryStartup: vi.fn<MailxClient['retryStartup']>().mockResolvedValue(startup),
    listAccounts: vi.fn<MailxClient['listAccounts']>().mockResolvedValue(rows),
    discoverEwsSettings: vi.fn<MailxClient['discoverEwsSettings']>().mockResolvedValue({ status: 'notFound', endpoint: null, source: null, targetGrant: null }),
    getAccount: vi.fn<MailxClient['getAccount']>().mockImplementation(async (id) => rows.find((row) => row.id === id) ?? exampleAccount()),
    createAccount: vi.fn<MailxClient['createAccount']>().mockImplementation(async ({ config }) => exampleAccount({ useProviderIcon: config.useProviderIcon ?? true, syncWindow: config.syncWindow ?? null })),
    beginOAuthAccount: vi.fn<MailxClient['beginOAuthAccount']>().mockResolvedValue({ sessionId: 'dddddddd-dddd-4ddd-8ddd-dddddddddddd' }),
    finishOAuthAccount: vi.fn<MailxClient['finishOAuthAccount']>().mockResolvedValue({ kind: 'verified', emailAddress: 'lin@outlook.com' }),
    confirmOAuthMailbox: vi.fn<MailxClient['confirmOAuthMailbox']>().mockImplementation(async ({ emailAddress }) => ({ kind: 'verified', emailAddress })),
    createOAuthAccount: vi.fn<MailxClient['createOAuthAccount']>().mockImplementation(async ({ profile }) => exampleAccount({ useProviderIcon: profile.useProviderIcon, syncWindow: profile.syncWindow ?? null })),
    finishOAuthReauthorization: vi.fn<MailxClient['finishOAuthReauthorization']>().mockImplementation(async () => exampleAccount()),
    cancelOAuthAccount: vi.fn<MailxClient['cancelOAuthAccount']>().mockResolvedValue(undefined),
    reauthorizeOAuthAccount: vi.fn<MailxClient['reauthorizeOAuthAccount']>().mockResolvedValue({ sessionId: 'dddddddd-dddd-4ddd-8ddd-dddddddddddd' }),
    updateConnection: vi.fn<MailxClient['updateConnection']>().mockImplementation(async ({ accountId, expectedRevision }) => ({ ...(rows.find((row) => row.id === accountId) ?? exampleAccount()), revision: expectedRevision + 1 })),
    updateProfile: vi.fn<MailxClient['updateProfile']>().mockImplementation(async ({ accountId, profile }) => ({ ...(rows.find((row) => row.id === accountId) ?? exampleAccount()), ...profile, useProviderIcon: profile.useProviderIcon ?? true, syncWindow: profile.syncWindow ?? null })),
    updateAccountRoute: vi.fn<MailxClient['updateAccountRoute']>().mockImplementation(async ({ accountId, expectedRevision, route }) => {
      const base = rows.find((row) => row.id === accountId) ?? exampleAccount()
      const nextRoute: Account['route'] = route.kind === 'custom'
        ? {
            kind: 'custom',
            proxyKind: route.proxyKind,
            host: route.host,
            port: route.port,
            dns: route.dns,
            imageProxyDns: Boolean(route.imageProxyDns && route.confirmImageProxyDns),
            authentication: route.authentication ? { username: route.authentication.username, passwordConfigured: true, trust: 'trusted' } : null,
          }
        : { kind: route.kind }
      return { ...base, revision: expectedRevision + 1, route: nextRoute, routeRevision: base.routeRevision + 1 }
    }),
    removeAccount: vi.fn<MailxClient['removeAccount']>().mockImplementation(async ({ accountId }) => ({ accountId, draftIds: [], credentialsPending: false })),
    onAccountRemoved: vi.fn<MailxClient['onAccountRemoved']>().mockReturnValue(() => undefined),
    verifyAccountConnection: vi.fn<MailxClient['verifyAccountConnection']>().mockImplementation(async (accountId, revision) => ({
      accountId, revision,
      imap: { status: 'verified', stage: 'complete', code: null },
      smtp: { status: 'verified', stage: 'complete', code: null },
    })),
    verifyDraftConnection: vi.fn<MailxClient['verifyDraftConnection']>().mockResolvedValue({
      verificationId: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc',
      imap: { status: 'verified', stage: 'complete', code: null },
      smtp: { status: 'verified', stage: 'complete', code: null },
    }),
    openProviderHelp: vi.fn<MailxClient['openProviderHelp']>().mockResolvedValue(undefined),
    listFolders: vi.fn<MailxClient['listFolders']>().mockResolvedValue([]),
    createFolder: vi.fn<MailxClient['createFolder']>().mockImplementation(async (accountId, name, parentId = null) => ({ id: 'new-folder', accountId, parentId, name: name.trim(), role: 'other', origin: accountId === 'local' ? 'local' : 'remote', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 })),
    renameFolder: vi.fn<MailxClient['renameFolder']>().mockImplementation(async (folderId, name) => ({ id: folderId, accountId: 'account-1', parentId: null, name: name.trim(), role: 'other', origin: 'remote', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 })),
    deleteFolder: vi.fn<MailxClient['deleteFolder']>().mockImplementation(async (folderId, strategy) => ({ folderId, deletedFolderIds: [folderId], movedMessages: 0, trashFolderId: strategy === 'moveToTrash' ? 'trash-1' : null })),
    emptyFolder: vi.fn<MailxClient['emptyFolder']>().mockImplementation(async (folderId) => ({ folderId, deletedCount: 0 })),
    getFolderRoleOverrides: vi.fn<MailxClient['getFolderRoleOverrides']>().mockImplementation(async (accountId) => ({
      accountId,
      roles: (['archive', 'sent', 'drafts', 'junk', 'trash'] as const).map((role) => ({
        role,
        effectiveFolderId: null,
        detectedFolderId: null,
        overrideFolderId: null,
      })),
    })),
    setFolderRoleOverride: vi.fn<MailxClient['setFolderRoleOverride']>().mockImplementation(async (accountId, role, folderId = null) => ({
      accountId,
      roles: (['archive', 'sent', 'drafts', 'junk', 'trash'] as const).map((entryRole) => ({
        role: entryRole,
        effectiveFolderId: entryRole === role ? folderId : null,
        detectedFolderId: null,
        overrideFolderId: entryRole === role ? folderId : null,
      })),
    })),
    setFolderPreferences: vi.fn<MailxClient['setFolderPreferences']>().mockImplementation(async (patch) => ({
      id: patch.folderId,
      accountId: 'acct-1',
      parentId: null,
      name: 'Folder',
      role: 'other',
      origin: 'remote',
      selectable: true,
      countsKnown: true,
      unreadCount: 0,
      totalCount: 0,
      archivedCount: 0,
      archivedUnreadCount: 0,
      ...(patch.pinned ? { pinnedPosition: 0 } : {}),
      ...(patch.pinnedAlias ? { pinnedAlias: patch.pinnedAlias } : {}),
      ...(patch.hidden ? { hidden: true } : {}),
      ...(patch.syncPaused ? { syncPaused: true } : {}),
      ...(patch.keepOffline ? { keepOffline: true } : {}),
    })),
    listFolderOfflineStatus: vi.fn<MailxClient['listFolderOfflineStatus']>().mockResolvedValue([]),
    estimateFolderOffline: vi.fn<MailxClient['estimateFolderOffline']>().mockImplementation(async (folderId) => ({
      folderId,
      accountId: 'acct-1',
      keepOffline: false,
      total: 0,
      ready: 0,
      pending: 0,
      failed: 0,
      estimatedBytes: 0,
      diskFreeBytes: null,
      historyComplete: true,
    })),
    downloadFolderOffline: vi.fn<MailxClient['downloadFolderOffline']>().mockImplementation(async (folderId) => ({
      folderId,
      accountId: 'acct-1',
      keepOffline: false,
      total: 0,
      ready: 0,
      pending: 0,
      failed: 0,
      estimatedBytes: 0,
      diskFreeBytes: null,
      historyComplete: true,
    })),
    clearFolderOfflineCache: vi.fn<MailxClient['clearFolderOfflineCache']>().mockImplementation(async (folderId) => ({
      id: folderId,
      accountId: 'acct-1',
      parentId: null,
      name: 'Folder',
      role: 'other',
      origin: 'remote',
      selectable: true,
      countsKnown: true,
      unreadCount: 0,
      totalCount: 0,
      archivedCount: 0,
      archivedUnreadCount: 0,
    })),
    clearAllOfflineCache: vi.fn<MailxClient['clearAllOfflineCache']>().mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] }),
    getOfflineStorage: vi.fn<MailxClient['getOfflineStorage']>().mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] }),
    onOfflineDownload: vi.fn<MailxClient['onOfflineDownload']>().mockReturnValue(() => undefined),
    reorderPinnedFolders: vi.fn<MailxClient['reorderPinnedFolders']>().mockResolvedValue(undefined),
    reorderFolders: vi.fn<MailxClient['reorderFolders']>().mockResolvedValue(undefined),
    resetFolderOrder: vi.fn<MailxClient['resetFolderOrder']>().mockResolvedValue(undefined),
    createLocalFolder: vi.fn<MailxClient['createLocalFolder']>().mockImplementation(async (name, parentId = null) => ({ id: 'local-folder', accountId: 'local', parentId, name: name.trim(), role: 'other', origin: 'local', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 })),
    renameLocalFolder: vi.fn<MailxClient['renameLocalFolder']>().mockImplementation(async (folderId, name) => ({ id: folderId, accountId: 'local', parentId: null, name, role: 'other', origin: 'local', selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, archivedUnreadCount: 0 })),
    deleteLocalFolder: vi.fn<MailxClient['deleteLocalFolder']>().mockImplementation(async (folderId) => ({ folderId, movedMessages: 0, trashFolderId: 'local-trash' })),
    saveEmailsToLocal: vi.fn<MailxClient['saveEmailsToLocal']>().mockImplementation(async (emailIds) => ({ copiedIds: emailIds.map(() => 'local-copy'), deletion: null })),
    importLocalMessages: vi.fn<MailxClient['importLocalMessages']>().mockResolvedValue(null),
    undoLocalImport: vi.fn<MailxClient['undoLocalImport']>().mockResolvedValue(0),
    exportLocalMessage: vi.fn<MailxClient['exportLocalMessage']>().mockResolvedValue('cancelled'),
    exportLocalFolder: vi.fn<MailxClient['exportLocalFolder']>().mockResolvedValue('cancelled'),
    exportFolderMbox: vi.fn<MailxClient['exportFolderMbox']>().mockResolvedValue({
      status: 'cancelled',
      filename: 'folder.mbox',
      totalCount: 0,
      exportedCount: 0,
      skippedCount: 0,
      bytesWritten: 0,
    }),
    backupFolderToLocal: vi.fn<MailxClient['backupFolderToLocal']>().mockResolvedValue({
      status: 'complete',
      targetFolder: {
        id: 'local-backup-1',
        accountId: 'local',
        parentId: null,
        name: 'Backup',
        role: 'other',
        origin: 'local',
        selectable: true,
        countsKnown: true,
        unreadCount: 0,
        totalCount: 0,
        archivedCount: 0,
        archivedUnreadCount: 0,
      },
      totalCount: 0,
      backedUpCount: 0,
      skippedCount: 0,
    }),
    cancelFolderTransfer: vi.fn<MailxClient['cancelFolderTransfer']>().mockResolvedValue(true),
    onFolderTransfer: vi.fn<MailxClient['onFolderTransfer']>().mockReturnValue(() => undefined),
    listSyncStates: vi.fn<MailxClient['listSyncStates']>().mockResolvedValue(rows.map((account) => exampleSyncState({ accountId: account.id, mailboxSourceId: account.mailboxSourceId }))),
    setFlag: vi.fn<MailxClient['setFlag']>().mockResolvedValue('queued'),
    onFlagWriteBack: vi.fn<MailxClient['onFlagWriteBack']>().mockReturnValue(() => undefined),
    deleteEmails: vi.fn<MailxClient['deleteEmails']>().mockResolvedValue({ batchId: 'batch-1', undoUntil: '2099-01-01T00:00:00.000Z', permanent: false, skippedIds: [] }),
    undoDelete: vi.fn<MailxClient['undoDelete']>().mockResolvedValue(undefined),
    moveEmails: vi.fn<MailxClient['moveEmails']>().mockResolvedValue({ batchId: 'move-1', undoUntil: '2099-01-01T00:00:00.000Z', undoable: true, serverCopiesGone: 0, skippedIds: [] }),
    undoMove: vi.fn<MailxClient['undoMove']>().mockResolvedValue(undefined),
    getVerificationCode: vi.fn<MailxClient['getVerificationCode']>().mockImplementation(async (emailId) => ({ emailId, state: 'notFound', code: null, recognitionId: null })),
    copyVerificationCode: vi.fn<MailxClient['copyVerificationCode']>().mockImplementation(async (emailId) => ({ emailId, accountId: rows[0]?.id ?? 'account', cleanup: 'disabled', deletion: null })),
    undoVerificationCodeDelete: vi.fn<MailxClient['undoVerificationCodeDelete']>().mockResolvedValue(undefined),
    onVerificationCodeCopied: vi.fn<MailxClient['onVerificationCodeCopied']>().mockReturnValue(() => undefined),
    onVerificationCodeChanged: vi.fn<MailxClient['onVerificationCodeChanged']>().mockReturnValue(() => undefined),
    archiveEmails: vi.fn<MailxClient['archiveEmails']>().mockResolvedValue({ processedCount: 1, changedCount: 1, undoToken: 'archive-1', skippedIds: [] }),
    archiveInboxCategory: vi.fn<MailxClient['archiveInboxCategory']>().mockResolvedValue({ processedCount: 0, changedCount: 0, undoToken: null, skippedIds: [] }),
    unarchiveEmails: vi.fn<MailxClient['unarchiveEmails']>().mockResolvedValue({ processedCount: 1, changedCount: 1, undoToken: 'unarchive-1', skippedIds: [] }),
    setFlags: vi.fn<MailxClient['setFlags']>().mockImplementation(async (emailIds) => ({ results: emailIds.map((emailId) => ({ emailId, outcome: 'queued' as const, code: null })) })),
    markScopeRead: vi.fn<MailxClient['markScopeRead']>().mockResolvedValue({ changedCount: 0 }),
    selectEmails: vi.fn<MailxClient['selectEmails']>().mockResolvedValue({ items: [], truncated: false }),
    listContacts: vi.fn<MailxClient['listContacts']>().mockResolvedValue([]),
    upsertContact: vi.fn<MailxClient['upsertContact']>().mockImplementation(async (request) => ({
      id: request.id ?? 'contact-1',
      bookId: 'local-default',
      displayName: request.displayName,
      emails: request.emails.map((e, idx) => ({
        address: e.address.trim().toLowerCase(),
        label: e.label ?? '',
        isPrimary: e.isPrimary ?? idx === 0,
      })),
      company: request.company ?? '',
      title: request.title ?? '',
      phone: request.phone ?? '',
      notes: request.notes ?? '',
      isStarred: request.isStarred ?? false,
      source: 'manual' as const,
      groupIds: request.groupIds ?? [],
      createdAt: '2026-12-17T00:00:00.000Z',
      updatedAt: '2026-12-17T00:00:00.000Z',
    })),
    deleteContact: vi.fn<MailxClient['deleteContact']>().mockResolvedValue(true),
    listContactGroups: vi.fn<MailxClient['listContactGroups']>().mockResolvedValue([]),
    upsertContactGroup: vi.fn<MailxClient['upsertContactGroup']>().mockImplementation(async (request) => ({
      id: request.id ?? 'group-1',
      bookId: 'local-default',
      name: request.name,
      sortOrder: 0,
      memberCount: request.memberContactIds?.length ?? 0,
      memberContactIds: request.memberContactIds ?? [],
      createdAt: '2026-12-17T00:00:00.000Z',
      updatedAt: '2026-12-17T00:00:00.000Z',
    })),
    deleteContactGroup: vi.fn<MailxClient['deleteContactGroup']>().mockResolvedValue(true),
    listCollectedContacts: vi.fn<MailxClient['listCollectedContacts']>().mockResolvedValue([]),
    listSuppressedSuggestions: vi.fn<MailxClient['listSuppressedSuggestions']>().mockResolvedValue([]),
    setSuggestionSuppression: vi.fn<MailxClient['setSuggestionSuppression']>().mockResolvedValue(undefined),
    importContactsVcard: vi.fn<MailxClient['importContactsVcard']>().mockResolvedValue({ imported: 0, updated: 0, skipped: 0 }),
    exportContactsVcard: vi.fn<MailxClient['exportContactsVcard']>().mockResolvedValue({ vcardText: '', count: 0 }),
    saveContactsVcardFile: vi.fn<NonNullable<MailxClient['saveContactsVcardFile']>>().mockResolvedValue({ status: 'saved', count: 0 }),
    setContactAutoSavePreference: vi.fn<MailxClient['setContactAutoSavePreference']>().mockImplementation(async (options) => {
      settingsRevision += 1
      preferences = {
        ...preferences,
        compose: {
          ...preferences.compose,
          ...(options.autoSaveContacts !== undefined ? { autoSaveContacts: options.autoSaveContacts } : {}),
          ...(options.autoSaveContactsPromptDismissed !== undefined ? { autoSaveContactsPromptDismissed: options.autoSaveContactsPromptDismissed } : {}),
        },
      }
      return settingsSnapshot()
    }),
    listSenderRules: vi.fn<MailxClient['listSenderRules']>().mockResolvedValue({ rules: [], ownAddresses: [] }),
    setSenderRule: vi.fn<MailxClient['setSenderRule']>().mockResolvedValue({ isPriority: false, isBlocked: false }),
    listContactAggregations: vi.fn<MailxClient['listContactAggregations']>().mockResolvedValue([]),
    setContactAggregation: vi.fn<MailxClient['setContactAggregation']>().mockResolvedValue([]),
    renameContactAggregation: vi.fn<MailxClient['renameContactAggregation']>().mockImplementation(async (address, customName, senderName) => ({
      address: address.trim().toLowerCase(),
      name: senderName?.trim() || null,
      senderName: senderName?.trim() || undefined,
      customName: customName?.trim() || undefined,
      displayName: customName?.trim() || senderName?.trim() || address.trim().toLowerCase(),
      multiSenderAddress: false,
      messageCount: 0,
      latestReceivedAt: null,
      createdAt: '2026-10-18T00:00:00.000Z',
    })),
    inspectContactAggregation: vi.fn<MailxClient['inspectContactAggregation']>().mockImplementation(async (address) => ({
      address: address.trim().toLowerCase(),
      distinctSenderNames: [],
      distinctSenderCount: 0,
      isSharedAddress: false,
      existingSubRuleCount: 0,
      hasAddressRule: false,
    })),
    suggestContacts: vi.fn<MailxClient['suggestContacts']>().mockResolvedValue([]),
    undoArchive: vi.fn<MailxClient['undoArchive']>().mockResolvedValue(undefined),
    snoozeEmails: vi.fn<MailxClient['snoozeEmails']>().mockResolvedValue({ processedCount: 1, changedCount: 1, undoToken: 'snooze-1', skippedIds: [] }),
    unsnoozeEmails: vi.fn<MailxClient['unsnoozeEmails']>().mockResolvedValue({ processedCount: 1, changedCount: 1, undoToken: 'unsnooze-1', skippedIds: [] }),
    undoSnooze: vi.fn<MailxClient['undoSnooze']>().mockResolvedValue(undefined),
    acknowledgeSnooze: vi.fn<MailxClient['acknowledgeSnooze']>().mockResolvedValue(undefined),
    onSnoozeDue: vi.fn<MailxClient['onSnoozeDue']>().mockReturnValue(() => undefined),
    onMailStateChanged: vi.fn<MailxClient['onMailStateChanged']>().mockReturnValue(() => undefined),
    onDeletions: vi.fn<MailxClient['onDeletions']>().mockReturnValue(() => undefined),
    onMoves: vi.fn<MailxClient['onMoves']>().mockReturnValue(() => undefined),
    refreshSync: vi.fn<MailxClient['refreshSync']>().mockResolvedValue(undefined),
    listBackfillTasks: vi.fn<MailxClient['listBackfillTasks']>().mockResolvedValue([]),
    loadOlderFolder: vi.fn<MailxClient['loadOlderFolder']>().mockResolvedValue([]),
    controlBackfill: vi.fn<MailxClient['controlBackfill']>().mockResolvedValue([]),
    onBackfill: vi.fn<MailxClient['onBackfill']>().mockReturnValue(() => undefined),
    getAvatar: vi.fn<MailxClient['getAvatar']>().mockResolvedValue(null),
    saveAttachmentArchive: vi.fn<MailxClient['saveAttachmentArchive']>().mockResolvedValue({
      status: 'saved',
      revealToken: 'reveal-archive-1',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    }),
    saveAttachment: vi.fn<MailxClient['saveAttachment']>().mockResolvedValue({
      status: 'saved',
      revealToken: 'reveal-file-1',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    }),
    attachmentImagePreview: vi.fn<NonNullable<MailxClient['attachmentImagePreview']>>().mockResolvedValue(
      new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]).buffer,
    ),
    bodyImagePreview: vi.fn<NonNullable<MailxClient['bodyImagePreview']>>().mockResolvedValue(
      new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]).buffer,
    ),
    copyBodyImage: vi.fn<NonNullable<MailxClient['copyBodyImage']>>().mockResolvedValue(undefined),
    saveBodyImage: vi.fn<NonNullable<MailxClient['saveBodyImage']>>().mockResolvedValue({
      status: 'saved',
      revealToken: 'reveal-body-image',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    }),
    copyBodyImageUrl: vi.fn<NonNullable<MailxClient['copyBodyImageUrl']>>().mockResolvedValue(undefined),
    revealSavedAttachment: vi.fn<MailxClient['revealSavedAttachment']>().mockResolvedValue(undefined),
    clearImageCache: vi.fn<MailxClient['clearImageCache']>().mockResolvedValue(undefined),
    translationStatus: vi.fn<MailxClient['translationStatus']>().mockImplementation(async (emailId) => ({ emailId, targetLanguage: 'en', detectedLanguage: null, detectionReliable: false, suggested: false, autoTranslate: false, translation: null })),
    translateEmail: vi.fn<MailxClient['translateEmail']>().mockRejectedValue(new Error('not configured')),
    cancelTranslation: vi.fn<MailxClient['cancelTranslation']>().mockResolvedValue(undefined),
    clearTranslation: vi.fn<MailxClient['clearTranslation']>().mockResolvedValue(undefined),
    clearTranslations: vi.fn<MailxClient['clearTranslations']>().mockResolvedValue(undefined),
    translationCacheStats: vi.fn<MailxClient['translationCacheStats']>().mockResolvedValue({ count: 0, bytes: 0 }),
    translationKeys: vi.fn<MailxClient['translationKeys']>().mockResolvedValue([]),
    setTranslationKey: vi.fn<MailxClient['setTranslationKey']>().mockResolvedValue([]),
    removeTranslationKey: vi.fn<MailxClient['removeTranslationKey']>().mockResolvedValue([]),
    translationProxyPassword: vi.fn<MailxClient['translationProxyPassword']>().mockResolvedValue({ configured: false }),
    setTranslationProxyPassword: vi.fn<MailxClient['setTranslationProxyPassword']>().mockResolvedValue({ configured: true }),
    removeTranslationProxyPassword: vi.fn<MailxClient['removeTranslationProxyPassword']>().mockResolvedValue({ configured: false }),
    testTranslation: vi.fn<MailxClient['testTranslation']>().mockRejectedValue(new Error('not configured')),
    aiState: vi.fn<MailxClient['aiState']>().mockResolvedValue({ connections: [], defaultModel: null, translationModel: null, route: { kind: 'direct' }, proxyPasswordSet: false }),
    aiSaveConnection: vi.fn<MailxClient['aiSaveConnection']>().mockRejectedValue(new Error('not configured')),
    aiRemoveConnection: vi.fn<MailxClient['aiRemoveConnection']>().mockRejectedValue(new Error('not configured')),
    aiSaveModel: vi.fn<MailxClient['aiSaveModel']>().mockRejectedValue(new Error('not configured')),
    aiRemoveModel: vi.fn<MailxClient['aiRemoveModel']>().mockRejectedValue(new Error('not configured')),
    aiSetDefaultModel: vi.fn<MailxClient['aiSetDefaultModel']>().mockRejectedValue(new Error('not configured')),
    aiSetTranslationModel: vi.fn<MailxClient['aiSetTranslationModel']>().mockRejectedValue(new Error('not configured')),
    aiSetRoute: vi.fn<MailxClient['aiSetRoute']>().mockRejectedValue(new Error('not configured')),
    aiSetProxyPassword: vi.fn<MailxClient['aiSetProxyPassword']>().mockRejectedValue(new Error('not configured')),
    aiRemoveProxyPassword: vi.fn<MailxClient['aiRemoveProxyPassword']>().mockRejectedValue(new Error('not configured')),
    aiCatalog: vi.fn<MailxClient['aiCatalog']>().mockResolvedValue({ providers: [], updatedAt: null, stale: false, refreshError: null }),
    aiListModels: vi.fn<MailxClient['aiListModels']>().mockResolvedValue([]),
    aiTest: vi.fn<MailxClient['aiTest']>().mockRejectedValue(new Error('not configured')),
    aiProviderIcon: vi.fn<MailxClient['aiProviderIcon']>().mockResolvedValue(null),
    onSyncState: vi.fn<MailxClient['onSyncState']>().mockReturnValue(() => undefined),
    onResync: vi.fn<MailxClient['onResync']>().mockReturnValue(() => undefined),
    listEmails: vi.fn<MailxClient['listEmails']>().mockResolvedValue({ items: [], nextCursor: null, coverage: { headersComplete: true, bodiesComplete: true, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false } }),
    listMailTags: vi.fn<MailxClient['listMailTags']>().mockResolvedValue([]),
    createMailTag: vi.fn<MailxClient['createMailTag']>().mockImplementation(async (request) => ({
      id: 'tag-1',
      name: request.name,
      color: request.color,
      sortOrder: 0,
      unreadCount: 0,
      totalCount: 0,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    })),
    updateMailTag: vi.fn<MailxClient['updateMailTag']>().mockImplementation(async (request) => ({
      id: request.id,
      name: request.name ?? 'Tag',
      color: request.color ?? '#2563eb',
      sortOrder: 0,
      unreadCount: 0,
      totalCount: 0,
      createdAt: '2026-01-01T00:00:00Z',
      updatedAt: '2026-01-01T00:00:00Z',
    })),
    deleteMailTag: vi.fn<MailxClient['deleteMailTag']>().mockResolvedValue(undefined),
    reorderMailTags: vi.fn<MailxClient['reorderMailTags']>().mockResolvedValue([]),
    setEmailTags: vi.fn<MailxClient['setEmailTags']>().mockImplementation(async (request) => ({
      changedCount: request.emailIds.length,
      processedCount: request.emailIds.length,
      skippedIds: [],
    })),
    getMailOverview: vi.fn<MailxClient['getMailOverview']>().mockResolvedValue({ newMail: { total: 0, accounts: [], latest: [], senders: [] }, starredUnread: 0, unreadSenders: [], verificationCodes: [], codeCandidates: [], recentAttachments: [], generatedAt: new Date(0).toISOString() }),
    getEmail: vi.fn<MailxClient['getEmail']>().mockRejectedValue(new Error('not found')),
    getConversation: vi.fn<MailxClient['getConversation']>().mockRejectedValue(new Error('not found')),
    fetchBody: vi.fn<MailxClient['fetchBody']>().mockRejectedValue(new Error('unavailable')),
    requestPreviews: vi.fn<MailxClient['requestPreviews']>().mockResolvedValue(undefined),
    onEmailPreviews: vi.fn<MailxClient['onEmailPreviews']>().mockReturnValue(() => undefined),
    prepareBody: vi.fn<MailxClient['prepareBody']>().mockResolvedValue({ documentToken: 'test-document' }),
    releaseBody: vi.fn<MailxClient['releaseBody']>().mockResolvedValue(undefined),
    bodyDelivered: vi.fn<MailxClient['bodyDelivered']>().mockResolvedValue(true),
    imageStatus: vi.fn<MailxClient['imageStatus']>().mockResolvedValue([]),
    retryImages: vi.fn<MailxClient['retryImages']>().mockResolvedValue({ documentToken: 'retry-document' }),
    bodyLinks: vi.fn<MailxClient['bodyLinks']>().mockImplementation(async (_id, documentToken) => ({ documentToken, links: [] })),
    requestLink: vi.fn<MailxClient['requestLink']>().mockResolvedValue(undefined),
    openLink: vi.fn<MailxClient['openLink']>().mockResolvedValue({ mailto: null }),
    copyLink: vi.fn<NonNullable<MailxClient['copyLink']>>().mockResolvedValue({ kind: 'web' }),
    openContextLink: vi.fn<NonNullable<MailxClient['openContextLink']>>().mockResolvedValue({ mailto: null }),
    linkKind: vi.fn<NonNullable<MailxClient['linkKind']>>().mockResolvedValue({ kind: 'web' }),
    onLinkRequest: vi.fn<MailxClient['onLinkRequest']>().mockReturnValue(() => undefined),
    getCalendarItems: vi.fn<MailxClient['getCalendarItems']>().mockResolvedValue([]),
    listDocumentActions: vi.fn<MailxClient['listDocumentActions']>().mockImplementation(async (_id, documentToken) => ({ documentToken, items: [] })),
    onActionItemRequest: vi.fn<MailxClient['onActionItemRequest']>().mockReturnValue(() => undefined),
    setActionItemStatus: vi.fn<MailxClient['setActionItemStatus']>().mockResolvedValue(undefined),
    openActionItemCalendar: vi.fn<MailxClient['openActionItemCalendar']>().mockResolvedValue('saved'),
    saveActionItemIcs: vi.fn<MailxClient['saveActionItemIcs']>().mockResolvedValue('saved'),
    copyActionItemText: vi.fn<MailxClient['copyActionItemText']>().mockResolvedValue(undefined),
    getActionItemCapabilities: vi.fn<MailxClient['getActionItemCapabilities']>().mockResolvedValue({ calendarWrite: false, remindersWrite: false }),
    addActionItemNative: vi.fn<MailxClient['addActionItemNative']>().mockResolvedValue('unsupported'),
    openCalendarPrivacySettings: vi.fn<MailxClient['openCalendarPrivacySettings']>().mockResolvedValue(undefined),
    getSettings: vi.fn<MailxClient['getSettings']>().mockImplementation(async () => settingsSnapshot()),
    listSystemFonts: vi.fn<MailxClient['listSystemFonts']>().mockResolvedValue([
      { family: 'Georgia', label: 'Georgia' },
      { family: 'Menlo', label: 'Menlo' },
      { family: 'Noto Serif SC', label: 'Noto Serif SC' },
      { family: 'PingFang SC', label: '苹方-简' },
    ]),
    updateSettings: vi.fn<MailxClient['updateSettings']>().mockImplementation(async (patch) => {
      preferences = {
        ...preferences,
        ...patch,
        general: patch.general ? { ...patch.general, downloadDirectory: preferences.general.downloadDirectory } : preferences.general,
        layout: { ...preferences.layout, ...patch.layout },
        profiles: mergeMockProfiles(preferences.profiles, patch.profiles),
      }
      settingsRevision += 1
      return settingsSnapshot()
    }),
    networkProxyPassword: vi.fn<MailxClient['networkProxyPassword']>().mockImplementation(async () => ({ configured: networkProxyPasswordConfigured })),
    setNetworkProxyPassword: vi.fn<MailxClient['setNetworkProxyPassword']>().mockImplementation(async () => {
      networkProxyPasswordConfigured = true
      return { configured: true }
    }),
    removeNetworkProxyPassword: vi.fn<MailxClient['removeNetworkProxyPassword']>().mockImplementation(async () => {
      networkProxyPasswordConfigured = false
      return { configured: false }
    }),
    testNetworkRoute: vi.fn<MailxClient['testNetworkRoute']>().mockImplementation(async (request) => ({
      ok: true,
      targetHost: 'github.com',
      targetPort: 443,
      checkedSystemProxy: request.kind === 'system',
      detectedSystemProxy: null,
      steps: request.kind === 'system'
        ? [{ step: 'targetConnect', status: 'passed', durationMs: 36, failure: null, httpStatus: null }]
        : [
            { step: 'proxyConnect', status: 'passed', durationMs: 3, failure: null, httpStatus: null },
            { step: 'targetConnect', status: 'passed', durationMs: 95, failure: null, httpStatus: null },
          ],
    })),
    pickDownloadDirectory: vi.fn<MailxClient['pickDownloadDirectory']>().mockImplementation(async () => {
      const hadDirectory = Boolean(preferences.general.downloadDirectory)
      preferences = {
        ...preferences,
        general: {
          ...preferences.general,
          downloadDirectory: '/Users/test/Downloads',
          askDownloadLocation: hadDirectory ? preferences.general.askDownloadLocation : false,
        },
      }
      settingsRevision += 1
      return settingsSnapshot()
    }),
    clearDownloadDirectory: vi.fn<MailxClient['clearDownloadDirectory']>().mockImplementation(async () => {
      preferences = {
        ...preferences,
        general: {
          ...preferences.general,
          downloadDirectory: null,
          askDownloadLocation: true,
        },
      }
      settingsRevision += 1
      return settingsSnapshot()
    }),
    onSettingsChanged: vi.fn<MailxClient['onSettingsChanged']>().mockImplementation(async () => () => undefined),
    testNotification: vi.fn<MailxClient['testNotification']>().mockResolvedValue(undefined),
    previewSound: vi.fn<MailxClient['previewSound']>().mockResolvedValue(undefined),
    onNotificationOpen: vi.fn<MailxClient['onNotificationOpen']>().mockReturnValue(() => undefined),
    createDraft: vi.fn<MailxClient['createDraft']>().mockRejectedValue(new Error('unused')),
    createDraftFrom: vi.fn<MailxClient['createDraftFrom']>().mockRejectedValue(new Error('unused')),
    listDrafts: vi.fn<MailxClient['listDrafts']>().mockResolvedValue([]),
    getDraft: vi.fn<MailxClient['getDraft']>().mockRejectedValue(new Error('unused')),
    prepareDraftBody: vi.fn<MailxClient['prepareDraftBody']>().mockResolvedValue({ documentToken: 'test-draft-document' }),
    updateDraft: vi.fn<MailxClient['updateDraft']>().mockRejectedValue(new Error('unused')),
    deleteDraft: vi.fn<MailxClient['deleteDraft']>().mockResolvedValue(undefined),
    addAttachments: vi.fn<MailxClient['addAttachments']>().mockResolvedValue(null),
    addDroppedAttachments: vi.fn<MailxClient['addDroppedAttachments']>().mockResolvedValue(null),
    addInlineImages: vi.fn<MailxClient['addInlineImages']>().mockResolvedValue(null),
    addInlineImageBytes: vi.fn<MailxClient['addInlineImageBytes']>().mockRejectedValue(new Error('unused')),
    inlineImagePreview: vi.fn<MailxClient['inlineImagePreview']>().mockRejectedValue(new Error('unused')),
    listIdentities: vi.fn<MailxClient['listIdentities']>().mockResolvedValue([]),
    saveIdentity: vi.fn<MailxClient['saveIdentity']>().mockResolvedValue([]),
    saveIdentitySmtp: vi.fn<MailxClient['saveIdentitySmtp']>().mockResolvedValue([]),
    removeIdentitySmtp: vi.fn<MailxClient['removeIdentitySmtp']>().mockResolvedValue([]),
    verifyIdentitySmtp: vi.fn<MailxClient['verifyIdentitySmtp']>().mockResolvedValue({ status: 'verified', stage: 'complete', code: null }),
    saveIdentityPrimary: vi.fn<MailxClient['saveIdentityPrimary']>().mockResolvedValue([]),
    listIdentitySuggestions: vi.fn<MailxClient['listIdentitySuggestions']>().mockResolvedValue([]),
    dismissIdentitySuggestion: vi.fn<MailxClient['dismissIdentitySuggestion']>().mockResolvedValue([]),
    deleteIdentity: vi.fn<MailxClient['deleteIdentity']>().mockResolvedValue([]),
    setDefaultIdentity: vi.fn<MailxClient['setDefaultIdentity']>().mockResolvedValue([]),
    onIdentitiesChanged: vi.fn<MailxClient['onIdentitiesChanged']>().mockReturnValue(() => undefined),
    openPgpState: vi.fn<MailxClient['openPgpState']>().mockResolvedValue({ keys: [], ownAddresses: [], senderKeys: [] }),
    previewOpenPgpImport: vi.fn<MailxClient['previewOpenPgpImport']>().mockResolvedValue({ candidates: [], skipped: 0 }),
    importOpenPgpKeys: vi.fn<MailxClient['importOpenPgpKeys']>().mockResolvedValue({ outcomes: [], state: { keys: [], ownAddresses: [], senderKeys: [] } }),
    deleteOpenPgpKey: vi.fn<MailxClient['deleteOpenPgpKey']>().mockResolvedValue({ keys: [], ownAddresses: [], senderKeys: [] }),
    exportOpenPgpPublicKey: vi.fn<MailxClient['exportOpenPgpPublicKey']>().mockResolvedValue(''),
    decryptOpenPgpMessage: vi.fn<MailxClient['decryptOpenPgpMessage']>().mockResolvedValue({ status: 'notEncrypted' }),
    prepareOpenPgpBody: vi.fn<MailxClient['prepareOpenPgpBody']>().mockResolvedValue({ documentToken: 'openpgp-token' }),
    generateOpenPgpKey: vi.fn<MailxClient['generateOpenPgpKey']>().mockResolvedValue({ fingerprint: '', state: { keys: [], ownAddresses: [], senderKeys: [] } }),
    setOpenPgpExpiry: vi.fn<MailxClient['setOpenPgpExpiry']>().mockResolvedValue({ keys: [], ownAddresses: [], senderKeys: [] }),
    revokeOpenPgpKey: vi.fn<MailxClient['revokeOpenPgpKey']>().mockResolvedValue({ keys: [], ownAddresses: [], senderKeys: [] }),
    setOpenPgpSenderDefaults: vi.fn<MailxClient['setOpenPgpSenderDefaults']>().mockResolvedValue({ keys: [], ownAddresses: [], senderKeys: [] }),
    lookupOpenPgpKey: vi.fn<MailxClient['lookupOpenPgpKey']>().mockResolvedValue({ status: 'notFound' }),
    saveOpenPgpSecretKeyBackup: vi.fn<MailxClient['saveOpenPgpSecretKeyBackup']>().mockResolvedValue({ status: 'downloaded' }),
    openPgpComposeStatus: vi.fn<MailxClient['openPgpComposeStatus']>().mockResolvedValue({ senderKey: null, encryptByDefault: false, signByDefault: false, recipients: [] }),
    saveOpenPgpAttachment: vi.fn<MailxClient['saveOpenPgpAttachment']>().mockResolvedValue({
      status: 'saved',
      revealToken: 'reveal-decrypted-1',
      usedDefaultDirectory: false,
      fallbackFromMissingDirectory: false,
    }),
    setOpenPgpSenderKey: vi.fn<MailxClient['setOpenPgpSenderKey']>().mockResolvedValue({ keys: [], ownAddresses: [], senderKeys: [] }),
    listSignatures: vi.fn<MailxClient['listSignatures']>().mockResolvedValue({ signatures: [], accountDefaults: [] }),
    saveSignature: vi.fn<MailxClient['saveSignature']>().mockResolvedValue({ signatures: [], accountDefaults: [] }),
    deleteSignature: vi.fn<MailxClient['deleteSignature']>().mockResolvedValue({ signatures: [], accountDefaults: [] }),
    setDefaultSignature: vi.fn<MailxClient['setDefaultSignature']>().mockResolvedValue({ signatures: [], accountDefaults: [] }),
    setAccountDefaultSignature: vi.fn<MailxClient['setAccountDefaultSignature']>().mockResolvedValue({ signatures: [], accountDefaults: [] }),
    addSignatureImages: vi.fn<MailxClient['addSignatureImages']>().mockResolvedValue(null),
    addSignatureImageBytes: vi.fn<MailxClient['addSignatureImageBytes']>().mockRejectedValue(new Error('unused')),
    signatureImagePreview: vi.fn<MailxClient['signatureImagePreview']>().mockRejectedValue(new Error('unused')),
    onSignaturesChanged: vi.fn<MailxClient['onSignaturesChanged']>().mockReturnValue(() => undefined),
    applyDraftSignature: vi.fn<MailxClient['applyDraftSignature']>().mockRejectedValue(new Error('unused')),
    listTemplates: vi.fn<MailxClient['listTemplates']>().mockResolvedValue({ templates: [], defaults: [], accountDefaults: [] }),
    saveTemplate: vi.fn<MailxClient['saveTemplate']>().mockResolvedValue({ templates: [], defaults: [], accountDefaults: [] }),
    saveTemplateFromDraft: vi.fn<MailxClient['saveTemplateFromDraft']>().mockResolvedValue({ templates: [], defaults: [], accountDefaults: [] }),
    deleteTemplate: vi.fn<MailxClient['deleteTemplate']>().mockResolvedValue({ templates: [], defaults: [], accountDefaults: [] }),
    setDefaultTemplate: vi.fn<MailxClient['setDefaultTemplate']>().mockResolvedValue({ templates: [], defaults: [], accountDefaults: [] }),
    setAccountDefaultTemplate: vi.fn<MailxClient['setAccountDefaultTemplate']>().mockResolvedValue({ templates: [], defaults: [], accountDefaults: [] }),
    templateImagePreview: vi.fn<MailxClient['templateImagePreview']>().mockRejectedValue(new Error('unused')),
    addTemplateAttachments: vi.fn<MailxClient['addTemplateAttachments']>().mockResolvedValue(null),
    onTemplatesChanged: vi.fn<MailxClient['onTemplatesChanged']>().mockReturnValue(() => undefined),
    applyDraftTemplate: vi.fn<MailxClient['applyDraftTemplate']>().mockRejectedValue(new Error('unused')),
    removeAttachment: vi.fn<MailxClient['removeAttachment']>().mockRejectedValue(new Error('unused')),
    attachmentPolicy: vi.fn<MailxClient['attachmentPolicy']>().mockResolvedValue({ maxTotalBytes: 20 * 1024 * 1024, maxCount: 20, serverLimitMb: null }),
    onFilesDropped: vi.fn<MailxClient['onFilesDropped']>().mockReturnValue(() => undefined),
    queueSend: vi.fn<MailxClient['queueSend']>().mockRejectedValue(new Error('unused')),
    listOutbox: vi.fn<MailxClient['listOutbox']>().mockResolvedValue([]),
    getOutbox: vi.fn<MailxClient['getOutbox']>().mockRejectedValue(new Error('unused')),
    cancelOutbox: vi.fn<MailxClient['cancelOutbox']>().mockRejectedValue(new Error('unused')),
    deleteFailedOutbox: vi.fn<MailxClient['deleteFailedOutbox']>().mockRejectedValue(new Error('unused')),
    deleteOutbox: vi.fn<MailxClient['deleteOutbox']>().mockRejectedValue(new Error('unused')),
    sendOutboxNow: vi.fn<MailxClient['sendOutboxNow']>().mockRejectedValue(new Error('unused')),
    retryOutboxNow: vi.fn<MailxClient['retryOutboxNow']>().mockRejectedValue(new Error('unused')),
    retrySentCopy: vi.fn<MailxClient['retrySentCopy']>().mockRejectedValue(new Error('unused')),
    removeLocalCopy: vi.fn<MailxClient['removeLocalCopy']>().mockRejectedValue(new Error('unused')),
    resolveUnknown: vi.fn<MailxClient['resolveUnknown']>().mockRejectedValue(new Error('unused')),
    openComposer: vi.fn<MailxClient['openComposer']>().mockResolvedValue(undefined),
    focusComposer: vi.fn<MailxClient['focusComposer']>().mockResolvedValue(false),
    setInlineComposer: vi.fn<MailxClient['setInlineComposer']>().mockResolvedValue(undefined),
    closeComposer: vi.fn<MailxClient['closeComposer']>().mockResolvedValue(undefined),
    cancelComposerClose: vi.fn<MailxClient['cancelComposerClose']>().mockResolvedValue(undefined),
    onOutbox: vi.fn<MailxClient['onOutbox']>().mockReturnValue(() => undefined),
    onSentCopiesChanged: vi.fn<MailxClient['onSentCopiesChanged']>().mockReturnValue(() => undefined),
    onDrafts: vi.fn<MailxClient['onDrafts']>().mockReturnValue(() => undefined),
    onAppClosing: vi.fn<MailxClient['onAppClosing']>().mockReturnValue(() => undefined),
    onAppCloseCancelled: vi.fn<MailxClient['onAppCloseCancelled']>().mockReturnValue(() => undefined),
    onComposerCloseRequested: vi.fn<MailxClient['onComposerCloseRequested']>().mockReturnValue(() => undefined),
    getUpdateState: vi.fn<MailxClient['getUpdateState']>().mockResolvedValue({ canInstall: true, phase: 'idle' }),
    acknowledgeUpdateInstalled: vi.fn<MailxClient['acknowledgeUpdateInstalled']>().mockResolvedValue(undefined),
    checkForUpdates: vi.fn<MailxClient['checkForUpdates']>().mockResolvedValue({ canInstall: true, phase: 'idle' }),
    downloadUpdate: vi.fn<MailxClient['downloadUpdate']>().mockResolvedValue({ canInstall: true, phase: 'idle' }),
    cancelUpdate: vi.fn<MailxClient['cancelUpdate']>().mockResolvedValue({ canInstall: true, phase: 'available', version: '0.2.0', current: '0.1.0', notes: null, date: null }),
    restartToUpdate: vi.fn<MailxClient['restartToUpdate']>().mockResolvedValue({ canInstall: true, phase: 'ready', version: '0.2.0', current: '0.1.0', notes: null, date: null }),
    openExternalLink: vi.fn<MailxClient['openExternalLink']>().mockResolvedValue(undefined),
    getMcpStatus: vi.fn<MailxClient['getMcpStatus']>().mockResolvedValue({ state: 'off' }),
    setMcpEnabled: vi.fn<MailxClient['setMcpEnabled']>().mockImplementation(async (enabled) => {
      preferences = {
        ...preferences,
        mcp: { ...preferences.mcp, enabled, ...(enabled ? {} : { allowTrash: false }) },
      }
      settingsRevision += 1
      return enabled ? { state: 'running', clients: [] } : { state: 'off' }
    }),
    setMcpAllowTrash: vi.fn<MailxClient['setMcpAllowTrash']>().mockImplementation(async (allowTrash) => {
      if (allowTrash && !preferences.mcp.enabled) {
        throw new MailxClientError({ code: 'conflict', message: '', field: null })
      }
      preferences = { ...preferences, mcp: { ...preferences.mcp, allowTrash } }
      settingsRevision += 1
      return preferences.mcp.enabled ? { state: 'running', clients: [] } : { state: 'off' }
    }),
    getMcpClientConfig: vi.fn<MailxClient['getMcpClientConfig']>().mockResolvedValue({ command: '/opt/MailX/mailx-mcp', args: ['--discovery', '/data/mcp-discovery.json'], display: { command: '/opt/MailX/mailx-mcp', discovery: '~/data/mcp-discovery.json' } }),
    getMcpAgents: vi.fn<MailxClient['getMcpAgents']>().mockImplementation(async () => structuredClone(mcpAgents)),
    setupMcpAgent: vi.fn<MailxClient['setupMcpAgent']>().mockImplementation(async (id, replace = false) => {
      const agent = mcpAgents.find((item) => item.id === id)!
      if (!agent.available) return { state: 'unavailable', agent: structuredClone(agent) }
      if (agent.method === 'deeplink') return { state: 'handoff', agent: structuredClone(agent) }
      if (agent.configuration === 'conflict' && !replace) return { state: 'conflict', agent: structuredClone(agent) }
      const state = agent.configuration === 'configured' ? 'unchanged' : 'configured'
      mcpAgents = mcpAgents.map((item) => item.id === id ? { ...item, configuration: 'configured' } : item)
      return { state, agent: structuredClone(mcpAgents.find((item) => item.id === id)!) }
    }),
    removeMcpAgent: vi.fn<MailxClient['removeMcpAgent']>().mockImplementation(async (id) => {
      mcpAgents = mcpAgents.map((item) => item.id === id ? { ...item, configuration: 'missing' } : item)
      return { state: 'removed', agent: structuredClone(mcpAgents.find((item) => item.id === id)!) }
    }),
    diagnoseMcp: vi.fn<MailxClient['diagnoseMcp']>().mockResolvedValue({ ok: true, code: 'ready', toolCount: 25 }),
    reportUiFailure: vi.fn<MailxClient['reportUiFailure']>().mockResolvedValue(undefined),
    getDiagnosticsOverview: vi.fn<MailxClient['getDiagnosticsOverview']>().mockResolvedValue({
      fileCount: 0, totalBytes: 0, entryCount: 0, errorCount: 0,
      lastRecordedAt: null, lastErrorAt: null, recentErrors: [],
    }),
    exportDiagnostics: vi.fn<MailxClient['exportDiagnostics']>().mockResolvedValue('saved'),
    onMcpStatus: vi.fn<MailxClient['onMcpStatus']>().mockReturnValue(() => undefined),
    assistantStart: vi.fn<MailxClient['assistantStart']>(),
    assistantCancel: vi.fn<MailxClient['assistantCancel']>().mockResolvedValue(undefined),
    assistantSnapshot: vi.fn<MailxClient['assistantSnapshot']>(),
    assistantRespond: vi.fn<MailxClient['assistantRespond']>().mockResolvedValue(undefined),
    assistantGrantConsent: vi.fn<MailxClient['assistantGrantConsent']>().mockResolvedValue({ connectionId: '00000000-0000-4000-8000-0000000000a1', baseUrl: 'https://api.example.test/v1' }),
    assistantRevokeConsent: vi.fn<MailxClient['assistantRevokeConsent']>().mockResolvedValue(undefined),
    onAssistantEvent: vi.fn<MailxClient['onAssistantEvent']>().mockReturnValue(() => undefined),
    assistantListConversations: vi.fn<MailxClient['assistantListConversations']>().mockResolvedValue({ items: [], nextCursor: null }),
    assistantGetConversation: vi.fn<MailxClient['assistantGetConversation']>().mockRejectedValue(new Error('no conversation')),
    assistantDeleteConversation: vi.fn<MailxClient['assistantDeleteConversation']>().mockResolvedValue(undefined),
    assistantClearConversations: vi.fn<MailxClient['assistantClearConversations']>().mockResolvedValue(undefined),
    assistantEmailSummary: vi.fn<MailxClient['assistantEmailSummary']>().mockResolvedValue(null),
    assistantEmailActionItems: vi.fn<MailxClient['assistantEmailActionItems']>().mockResolvedValue(null),
    assistantClearEmailSummaries: vi.fn<MailxClient['assistantClearEmailSummaries']>().mockResolvedValue(0),
    composeAssistState: vi.fn<MailxClient['composeAssistState']>().mockResolvedValue({ usable: false, consented: false, service: '' }),
    composeAssistGrantConsent: vi.fn<MailxClient['composeAssistGrantConsent']>().mockResolvedValue({ connectionId: 'c1', baseUrl: 'https://api.example.test/v1' }),
    composeAssistStart: vi.fn<MailxClient['composeAssistStart']>().mockRejectedValue(new Error('no compose run')),
    composeAssistCancel: vi.fn<MailxClient['composeAssistCancel']>().mockResolvedValue(undefined),
    composeAssistSnapshot: vi.fn<MailxClient['composeAssistSnapshot']>().mockRejectedValue(new Error('no compose run')),
    onAssistantConversationsChanged: vi.fn<MailxClient['onAssistantConversationsChanged']>().mockReturnValue(() => undefined),
    onUpdateState: vi.fn<MailxClient['onUpdateState']>().mockReturnValue(() => undefined),
    e2eeSyncStatus: vi.fn<MailxClient['e2eeSyncStatus']>().mockResolvedValue({
      phase: 'unconfigured',
      autoSync: true,
      categories: { accounts: true, secrets: false, composeAssets: true, organize: true, preferences: true, networkRoutes: false },
      backend: null,
      route: { kind: 'inherit' },
      routePasswordConfigured: false,
      deviceId: null,
      vaultId: null,
      remoteAppVersion: null,
      remoteUpdatedByDevice: null,
      pendingChanges: 0,
      lastSyncAt: null,
      lastError: null,
      accountsNeedingOauth: [],
      accountsNeedingSecurityConfirmation: [],
      skippedAttachmentsCount: 0,
    }),
    e2eeSyncSaveConfig: vi.fn<MailxClient['e2eeSyncSaveConfig']>(),
    e2eeSyncTestConnection: vi.fn<MailxClient['e2eeSyncTestConnection']>(),
    e2eeSyncSetupOrUnlock: vi.fn<MailxClient['e2eeSyncSetupOrUnlock']>(),
    e2eeSyncRunNow: vi.fn<MailxClient['e2eeSyncRunNow']>(),
    e2eeSyncRestoreFromRemote: vi.fn<MailxClient['e2eeSyncRestoreFromRemote']>(),
    e2eeSyncLock: vi.fn<MailxClient['e2eeSyncLock']>(),
    e2eeSyncDisconnect: vi.fn<MailxClient['e2eeSyncDisconnect']>(),
    e2eeSyncChangePassphrase: vi.fn<MailxClient['e2eeSyncChangePassphrase']>(),
    e2eeSyncRecoveryKey: vi.fn<MailxClient['e2eeSyncRecoveryKey']>(),
    e2eeSyncResetPassphrase: vi.fn<MailxClient['e2eeSyncResetPassphrase']>(),
    e2eeSyncClearRemoteSecrets: vi.fn<MailxClient['e2eeSyncClearRemoteSecrets']>(),
    onE2eeSync: vi.fn<MailxClient['onE2eeSync']>().mockReturnValue(() => undefined),
    e2eeBackupExport: vi.fn<MailxClient['e2eeBackupExport']>().mockResolvedValue('saved'),
    e2eeBackupPick: vi.fn<MailxClient['e2eeBackupPick']>().mockResolvedValue(null),
    e2eeBackupPreview: vi.fn<MailxClient['e2eeBackupPreview']>(),
    e2eeBackupImport: vi.fn<MailxClient['e2eeBackupImport']>(),
    saveSyncRecoveryKey: vi.fn<MailxClient['saveSyncRecoveryKey']>().mockResolvedValue('saved'),
  }
}
