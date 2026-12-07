import type {
  Account,
  AccountBackfillTask,
  AccountRemoval,
  AccountSyncState,
  ActionItemExportInput,
  ActionItemStatus,
  AiCatalog,
  AiConsent,
  AiModel,
  AiModelRef,
  AiProviderIcon,
  AiState,
  AiTestResult,
  ApiResult,
  ApplyDraftSignatureRequest,
  ApplyDraftTemplateRequest,
  ArchiveOutcome,
  AssistantEvent,
  AttachmentPolicy,
  AvatarImage,
  BackfillControlAction,
  BeginOAuthAccount,
  BeginOAuthReauthorization,
  CachedEmailActionItems,
  CachedEmailSummary,
  ComposeAssistState,
  ComposeTask,
  ConfirmOAuthMailbox,
  ConnectionInput,
  ContactAggregation,
  ContactSuggestion,
  ConversationDetail,
  ConversationList,
  ConversationPage,
  ConversationsChanged,
  CreateAccountRequest,
  CreateDraftFromRequest,
  CreateDraftRequest,
  CreateOAuthAccount,
  DetectedActionItem,
  Draft,
  DraftChanged,
  DraftConnectionVerification,
  DraftSummary,
  EmailDeletion,
  EmailDetail,
  EmailListQuery,
  EmailMove,
  EmailPage,
  EmailPreviews,
  EmailSelection,
  EwsSettingsDiscovery,
  FlagBatchOutcome,
  FlagWriteBack,
  Folder,
  IdentitySmtpTarget,
  IdentitySuggestion,
  InlineImage,
  MailOverview,
  MailOverviewQuery,
  MailStateChanged,
  MarkReadScope,
  MarkScopeReadOutcome,
  MessagesDeleted,
  MessagesMoved,
  OAuthSignInResult,
  OutboxChanged,
  OutboxItem,
  QueueSendRequest,
  RemoteImageStatus,
  RemoveAccountRequest,
  RemoveAttachmentRequest,
  ResolveUnknownRequest,
  RunSnapshot,
  SaveAiConnection,
  SaveIdentityRequest,
  SaveIdentitySmtpRequest,
  SavePrimaryIdentityRequest,
  SaveSignatureRequest,
  SaveTemplateFromDraftRequest,
  SaveTemplateRequest,
  SavedAiConnection,
  SenderIdentity,
  SentCopiesChanged,
  ServiceRoute,
  SetAccountSignatureRequest,
  SetAccountTemplateRequest,
  SetDefaultIdentityRequest,
  SetDefaultSignatureRequest,
  SetDefaultTemplateRequest,
  SettingsPatch,
  SettingsSnapshot,
  SignaturesState,
  SnoozeDue,
  SnoozeOutcome,
  StagedSignatureImage,
  StagedTemplateAttachment,
  StartRun,
  SystemFont,
  TemplatesState,
  TranslationCacheStats,
  TranslationKeyState,
  TranslationProviderId,
  TranslationProxyPasswordState,
  TranslationStatus,
  TranslationTest,
  UpdateConnectionRequest,
  UpdateDraftRequest,
  UpdateProfileRequest,
  VerificationCodeCopyOutcome,
  VerificationCodeStatus,
} from '@/generated/accounts'
import type { StartupStatus } from '@/generated/startup'
import type {
  McpAgent,
  McpAgentId,
  McpClientConfig,
  McpDiagnostic,
  McpSetupResult,
  McpStatus,
} from '@/features/mcp/types'
import { IDLE_UPDATE, type UpdateSnapshot } from '@/features/updater/types'
import {
  getActiveCsrfToken,
  notifyWebSessionExpired,
} from '@/features/web-auth/auth-api'
import {
  HOST_EVENTS,
  MailxClientError,
  type AttachmentSaveOutcome,
  type AutostartSnapshot,
  type BodyActionItemRequest,
  type BodyLinkIdentity,
  type BodyLinkKind,
  type BodyLinkKindOutcome,
  type BodyLinkOpenOutcome,
  type BodyLinkRequest,
  type BodyLinks,
  type ClientFailure,
  type DocumentActions,
  type DroppedFilesAdded,
  type MailxClient,
  type NativeAddOutcome,
  type NativeCalendarCapabilities,
  type NotificationOpen,
  type OAuthDeviceCodePrompt,
  type OAuthSessionStart,
} from './mailx-client'

export type WebComposerModalState = {
  draftId: string
  fresh: boolean
  scheduledAt?: string | null
} | null

let webComposerState: WebComposerModalState = null
const webComposerListeners = new Set<(state: WebComposerModalState) => void>()
const closeRequestListeners = new Set<(request: { generation: number }) => void>()
let closeGeneration = 0

export function getWebComposerState(): WebComposerModalState {
  return webComposerState
}

export function setWebComposerState(next: WebComposerModalState): void {
  webComposerState = next
  webComposerListeners.forEach((fn) => fn(next))
}

export function requestWebComposerClose(): void {
  if (!webComposerState) return
  if (closeRequestListeners.size === 0) {
    setWebComposerState(null)
    return
  }
  closeGeneration += 1
  const genNum = closeGeneration
  closeRequestListeners.forEach((fn) => fn({ generation: genNum }))
}

export function subscribeWebComposer(listener: (state: WebComposerModalState) => void): () => void {
  webComposerListeners.add(listener)
  return () => {
    webComposerListeners.delete(listener)
  }
}

function transportError(message = '与服务器的网络连接中断，请稍后重试。'): ClientFailure {
  return { code: 'transport', message, field: null }
}

function unsupportedInWeb<T>(): Promise<T> {
  return Promise.reject(new MailxClientError({ code: 'unsupported', message: '', field: null }))
}

function parseContentDispositionFilename(headerVal: string | null, fallback: string): string {
  if (!headerVal) return fallback
  const utf8Match = /filename\*=UTF-8''([^;\s]+)/i.exec(headerVal)
  if (utf8Match?.[1]) {
    try {
      return decodeURIComponent(utf8Match[1])
    } catch {
      // fall through
    }
  }
  const quotedMatch = /filename="([^"]+)"/i.exec(headerVal)
  if (quotedMatch?.[1]) return quotedMatch[1]
  return fallback
}

function triggerBrowserDownload(blob: Blob, filename: string): void {
  const objectUrl = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = objectUrl
  link.download = filename
  link.rel = 'noopener'
  link.style.display = 'none'
  document.body.appendChild(link)
  link.click()
  document.body.removeChild(link)
  window.setTimeout(() => URL.revokeObjectURL(objectUrl), 10_000)
}

function pickBrowserFiles(options: { accept?: string; multiple?: boolean }): Promise<File[] | null> {
  return new Promise((resolve) => {
    const input = document.createElement('input')
    input.type = 'file'
    input.multiple = options.multiple ?? true
    if (options.accept) input.accept = options.accept
    input.style.position = 'fixed'
    input.style.left = '-9999px'
    document.body.appendChild(input)

    let settled = false
    const finish = (files: File[] | null) => {
      if (settled) return
      settled = true
      window.removeEventListener('focus', onWindowFocus)
      input.remove()
      resolve(files && files.length > 0 ? files : null)
    }

    const onWindowFocus = () => {
      window.setTimeout(() => {
        if (!settled) {
          finish(input.files ? Array.from(input.files) : null)
        }
      }, 400)
    }

    input.addEventListener('change', () => {
      finish(input.files ? Array.from(input.files) : null)
    })
    input.addEventListener('cancel', () => finish(null))
    window.addEventListener('focus', onWindowFocus, { once: true })
    input.click()
  })
}

function openSafeExternalTab(urlText: string): void {
  let parsed: URL
  try {
    parsed = new URL(urlText)
  } catch {
    throw new MailxClientError({ code: 'validation', message: 'Invalid URL', field: 'url' })
  }
  if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:' && parsed.protocol !== 'mailto:') {
    throw new MailxClientError({ code: 'validation', message: 'Unsupported URL scheme', field: 'url' })
  }
  window.open(parsed.toString(), '_blank', 'noopener,noreferrer')
}

const SSE_RECONNECT_DELAYS_MS = [1_000, 2_000, 4_000, 8_000, 15_000, 30_000]

type SessionProbe = () => Promise<{ authenticated: boolean }>

export type SseHubOptions = {
  /** Answers whether the session is still valid after the stream closes; tests replace it. */
  probeSession?: SessionProbe
}

const SESSION_PROBE_TIMEOUT_MS = 5_000

/**
 * `/api/v1/auth/session` answers 200 with `authenticated: false` for an expired
 * cookie, so the status alone never says whether the session survived. Anything
 * unreadable counts as alive: a wrong "expired" would log the user out.
 */
async function fetchSessionVerdict(): Promise<{ authenticated: boolean }> {
  const response = await window.fetch('/api/v1/auth/session', {
    credentials: 'same-origin',
    signal: AbortSignal.timeout(SESSION_PROBE_TIMEOUT_MS),
  })
  if (response.status === 401) return { authenticated: false }
  if (!response.ok) return { authenticated: true }
  const envelope = (await response.json()) as { ok?: boolean; data?: { authenticated?: unknown } }
  if (envelope.ok === false) return { authenticated: true }
  return { authenticated: envelope.data?.authenticated !== false }
}

export class SseHub {
  private source: EventSource | null = null
  private listeners = new Map<string, Set<(payload: unknown) => void>>()
  private totalSubscribers = 0
  private reconnectAttempt = 0
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private stopped = false
  /** Some connection has opened, so there is a session whose validity can be checked. */
  private everOpened = false
  /** The stream was closed with subscribers still gone; events may have passed. */
  private missedWhileClosed = false
  private probingSession = false
  /** Bumped whenever a connection starts or the hub closes, so a slow probe cannot act on a newer stream. */
  private generation = 0
  private readonly probeSession: SessionProbe

  constructor(options: SseHubOptions = {}) {
    this.probeSession = options.probeSession ?? fetchSessionVerdict
  }

  subscribe<T>(event: string, listener: (payload: T) => void): () => void {
    let set = this.listeners.get(event)
    if (!set) {
      set = new Set()
      this.listeners.set(event, set)
    }
    const wrapped = (payload: unknown) => listener(payload as T)
    set.add(wrapped)
    this.totalSubscribers += 1
    this.stopped = false
    this.ensureConnected()

    return () => {
      const currentSet = this.listeners.get(event)
      if (currentSet?.delete(wrapped)) {
        this.totalSubscribers = Math.max(0, this.totalSubscribers - 1)
      }
      if (this.totalSubscribers === 0) {
        // Ordinary component churn, not a logout: the next subscriber reopens the
        // stream, and whatever happened in between has to be re-read.
        if (this.everOpened) this.missedWhileClosed = true
        this.close()
      }
    }
  }

  private ensureConnected(): void {
    if (this.source || this.stopped || typeof EventSource === 'undefined') return
    this.generation += 1
    const es = new EventSource('/api/v1/events', { withCredentials: true })
    es.addEventListener('mailx-state', (ev: MessageEvent) => {
      try {
        const parsed = JSON.parse(String(ev.data)) as { event?: string; payload?: unknown }
        if (parsed.event) {
          this.dispatch(parsed.event, parsed.payload)
        }
      } catch {
        // Ignore malformed frame.
      }
    })
    // The server reports whether this connection resumed a stream that had a
    // gap; otherwise its broadcast buffer may have dropped events while we
    // were away, so cached mail has to be re-read.
    es.addEventListener('ready', (ev: MessageEvent) => {
      try {
        const parsed = JSON.parse(String(ev.data)) as { reconnected?: unknown }
        if (parsed.reconnected === true) this.dispatchResync()
      } catch {
        // Ignore malformed frame.
      }
    })
    // A lagged broadcast means events were dropped; nothing for this tab can be
    // trusted until it re-reads state.
    es.addEventListener('resync', () => this.dispatchResync())
    es.addEventListener('open', () => {
      this.everOpened = true
      // Our own reconnect creates a fresh stream without `Last-Event-ID`, so the
      // server cannot tell us it was a resume. Treat it as one — and likewise a
      // stream reopened after every subscriber went away, which has the same gap.
      const resumed = this.reconnectAttempt > 0 || this.missedWhileClosed
      this.reconnectAttempt = 0
      this.missedWhileClosed = false
      if (resumed) this.dispatchResync()
    })
    let reportedClosed = false
    es.addEventListener('error', () => {
      // While CONNECTING the browser retries on its own (and resumes with
      // Last-Event-ID). CLOSED means it gave up — a 401, a proxy error, or a
      // server restart — and nothing would ever reconnect without help.
      if (es.readyState !== EventSource.CLOSED) return
      if (reportedClosed) return
      reportedClosed = true
      if (this.source === es) this.source = null
      void this.handleClosed()
    })
    this.source = es
  }

  private async handleClosed(): Promise<void> {
    if (this.stopped || this.totalSubscribers === 0) return
    if (!this.everOpened) {
      // The signed-out first load never opens; probing it would repeat on every
      // retry without telling us anything new.
      this.scheduleReconnect()
      return
    }
    if (this.probingSession) return
    this.probingSession = true
    const generation = this.generation
    try {
      const verdict = await this.probeSession()
      // A probe that answers after the tab reconnected or the user signed in
      // again describes a session that has already been replaced.
      if (this.stopped || generation !== this.generation) return
      if (!verdict.authenticated) {
        // The session is gone: cached mail belongs to the previous session.
        notifyWebSessionExpired()
        this.close()
        return
      }
    } catch {
      // A failed probe is just another transient failure.
    } finally {
      this.probingSession = false
    }
    if (generation === this.generation) this.scheduleReconnect()
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer !== null || this.stopped || this.totalSubscribers === 0) return
    const delay = SSE_RECONNECT_DELAYS_MS[Math.min(this.reconnectAttempt, SSE_RECONNECT_DELAYS_MS.length - 1)]
    this.reconnectAttempt += 1
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null
      this.ensureConnected()
    }, delay)
  }

  private dispatchResync(): void {
    this.dispatch(HOST_EVENTS.resync, undefined)
  }

  private dispatch(event: string, payload: unknown): void {
    const set = this.listeners.get(event)
    if (!set) return
    set.forEach((fn) => fn(payload))
  }

  close(): void {
    this.stopped = true
    this.generation += 1
    this.reconnectAttempt = 0
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    if (this.source) {
      this.source.close()
      this.source = null
    }
  }
}

export function createHttpClient(): MailxClient {
  const sse = new SseHub()
  const canceledOAuthSessions = new Set<string>()

  async function requestJson<T>(path: string, init?: RequestInit): Promise<T> {
    const method = (init?.method ?? 'GET').toUpperCase()
    const headers = new Headers(init?.headers)
    if (!headers.has('Accept')) {
      headers.set('Accept', 'application/json')
    }
    if (method !== 'GET' && method !== 'HEAD') {
      const csrf = getActiveCsrfToken()
      if (csrf && !headers.has('X-CSRF-Token')) {
        headers.set('X-CSRF-Token', csrf)
      }
      if (typeof init?.body === 'string' && !headers.has('Content-Type')) {
        headers.set('Content-Type', 'application/json')
      }
    }

    let response: Response
    try {
      response = await fetch(path, {
        ...init,
        method,
        headers,
        credentials: 'same-origin',
      })
    } catch {
      throw new MailxClientError(transportError())
    }

    if (response.status === 401) {
      sse.close()
      notifyWebSessionExpired()
      throw new MailxClientError({ code: 'transport', message: '登录状态已过期，请重新登录。', field: null })
    }

    let envelope: ApiResult<T>
    try {
      envelope = (await response.json()) as ApiResult<T>
    } catch {
      throw new MailxClientError(transportError())
    }
    if (envelope.ok === false) {
      throw new MailxClientError(envelope.error)
    }
    return envelope.data
  }

  async function requestBinary(path: string, init?: RequestInit): Promise<{ blob: Blob; filename: string }> {
    const method = (init?.method ?? 'GET').toUpperCase()
    const headers = new Headers(init?.headers)
    if (method !== 'GET' && method !== 'HEAD') {
      const csrf = getActiveCsrfToken()
      if (csrf && !headers.has('X-CSRF-Token')) {
        headers.set('X-CSRF-Token', csrf)
      }
    }
    let response: Response
    try {
      response = await fetch(path, {
        ...init,
        method,
        headers,
        credentials: 'same-origin',
      })
    } catch {
      throw new MailxClientError(transportError())
    }
    if (response.status === 401) {
      sse.close()
      notifyWebSessionExpired()
      throw new MailxClientError(transportError('登录状态已过期，请重新登录。'))
    }
    if (!response.ok) {
      try {
        const errEnv = (await response.json()) as ApiResult<unknown>
        if (errEnv.ok === false) throw new MailxClientError(errEnv.error)
      } catch (inner) {
        if (inner instanceof MailxClientError) throw inner
      }
      throw new MailxClientError(transportError())
    }
    const blob = await response.blob()
    const filename = parseContentDispositionFilename(
      response.headers.get('content-disposition'),
      'download.bin',
    )
    return { blob, filename }
  }

  function rpc<T>(command: string, args?: Record<string, unknown>, signal?: AbortSignal): Promise<T> {
    return requestJson<T>(`/api/v1/rpc/${encodeURIComponent(command)}`, {
      method: 'POST',
      body: JSON.stringify(args ?? {}),
      signal,
    })
  }

  async function verifySaved<T>(
    command: string,
    request: IdentitySmtpTarget | { accountId: string; expectedRevision: number },
    signal?: AbortSignal,
  ): Promise<T> {
    if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
    const verificationId = crypto.randomUUID()
    const abort = () => {
      void rpc<void>('accounts_cancel_verification', {
        request: { accountId: request.accountId, verificationId },
      }).catch(() => undefined)
    }
    signal?.addEventListener('abort', abort, { once: true })
    try {
      const result = await rpc<T>(command, { request: { ...request, verificationId } }, signal)
      if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
      return result
    } finally {
      signal?.removeEventListener('abort', abort)
    }
  }

  return {
    available: true,
    getStartupStatus: () => requestJson<StartupStatus>('/api/v1/startup'),
    retryStartup: () => requestJson<StartupStatus>('/api/v1/startup/retry', { method: 'POST', body: '{}' }),
    listAccounts: () => requestJson<Account[]>('/api/v1/accounts'),
    getAccount: (accountId) => rpc<Account>('accounts_get', { accountId }),
    discoverEwsSettings: (request) => rpc<EwsSettingsDiscovery>('accounts_discover_ews_settings', { request }),
    verifyAccountConnection: (accountId, expectedRevision, signal) =>
      verifySaved('accounts_verify_connection', { accountId, expectedRevision }, signal),
    async verifyDraftConnection(connection: ConnectionInput, signal?: AbortSignal) {
      if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
      const verificationId = crypto.randomUUID()
      const abort = () => {
        void rpc<void>('accounts_cancel_draft_verification', { request: { verificationId } }).catch(() => undefined)
      }
      signal?.addEventListener('abort', abort, { once: true })
      try {
        const result = await rpc<DraftConnectionVerification>(
          'accounts_verify_draft_connection',
          { request: { verificationId, connection } },
          signal,
        )
        if (signal?.aborted) throw new DOMException('Aborted', 'AbortError')
        return result
      } finally {
        signal?.removeEventListener('abort', abort)
      }
    },
    async openProviderHelp(providerId) {
      const res = await rpc<{ url: string }>('accounts_open_provider_help', { providerId })
      openSafeExternalTab(res.url)
    },
    createAccount: (request: CreateAccountRequest) =>
      requestJson<Account>('/api/v1/accounts', { method: 'POST', body: JSON.stringify(request) }),
    async beginOAuthAccount(request: BeginOAuthAccount): Promise<OAuthSessionStart> {
      const started = await rpc<{
        sessionId: string
        authorizationUrl: string
        deviceCode?: OAuthDeviceCodePrompt
      }>('accounts_oauth_begin', { request })
      if (started.deviceCode) {
        return { sessionId: started.sessionId, deviceCode: started.deviceCode }
      }
      openSafeExternalTab(started.authorizationUrl)
      return { sessionId: started.sessionId }
    },
    finishOAuthAccount: async (sessionId) => {
      try {
        while (!canceledOAuthSessions.has(sessionId)) {
          const polled = await rpc<{ status: 'pending' } | { status: 'complete'; result: OAuthSignInResult }>(
            'accounts_oauth_poll',
            { request: { sessionId } },
          )
          if (canceledOAuthSessions.has(sessionId)) break
          if (polled.status === 'complete') return polled.result
        }
        throw new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null })
      } finally {
        canceledOAuthSessions.delete(sessionId)
      }
    },
    confirmOAuthMailbox: (request: ConfirmOAuthMailbox) =>
      rpc<OAuthSignInResult>('accounts_oauth_confirm_mailbox', { request }),
    createOAuthAccount: (request: CreateOAuthAccount) => rpc<Account>('accounts_oauth_create', { request }),
    cancelOAuthAccount: (sessionId) => {
      if (canceledOAuthSessions.size > 64) canceledOAuthSessions.clear()
      canceledOAuthSessions.add(sessionId)
      return rpc<void>('accounts_oauth_cancel', { request: { sessionId } })
    },
    async reauthorizeOAuthAccount(request: BeginOAuthReauthorization): Promise<OAuthSessionStart> {
      const started = await rpc<{
        sessionId: string
        authorizationUrl: string
        deviceCode?: OAuthDeviceCodePrompt
      }>('accounts_oauth_reauthorize', { request })
      if (started.deviceCode) {
        return { sessionId: started.sessionId, deviceCode: started.deviceCode }
      }
      openSafeExternalTab(started.authorizationUrl)
      return { sessionId: started.sessionId }
    },
    finishOAuthReauthorization: async (sessionId) => {
      try {
        while (!canceledOAuthSessions.has(sessionId)) {
          const polled = await rpc<{ status: 'pending' } | { status: 'complete'; result: Account }>(
            'accounts_oauth_reauthorize_poll',
            { request: { sessionId } },
          )
          if (canceledOAuthSessions.has(sessionId)) break
          if (polled.status === 'complete') return polled.result
        }
        throw new MailxClientError({ code: 'oauthSessionExpired', message: '', field: null })
      } finally {
        canceledOAuthSessions.delete(sessionId)
      }
    },
    updateConnection: (request: UpdateConnectionRequest) => rpc<Account>('accounts_update_connection', { request }),
    updateProfile: (request: UpdateProfileRequest) => rpc<Account>('accounts_update_profile', { request }),
    removeAccount: (request: RemoveAccountRequest) => rpc<AccountRemoval>('accounts_remove', { request }),
    onAccountRemoved: (listener) => sse.subscribe<AccountRemoval>(HOST_EVENTS.accountRemoved, listener),
    listFolders: (accountId) => rpc<Folder[]>('folders_list', { accountId }),
    createLocalFolder: () => unsupportedInWeb(),
    renameLocalFolder: () => unsupportedInWeb(),
    deleteLocalFolder: () => unsupportedInWeb(),
    saveEmailsToLocal: () => unsupportedInWeb(),
    importLocalMessages: () => unsupportedInWeb(),
    undoLocalImport: () => unsupportedInWeb(),
    exportLocalMessage: () => unsupportedInWeb(),
    exportLocalFolder: () => unsupportedInWeb(),
    listSyncStates: () => rpc<AccountSyncState[]>('sync_states'),
    setFlag: (emailId, flag, wanted) => rpc('emails_set_flag', { emailId, flag, wanted }),
    onFlagWriteBack: (listener) => sse.subscribe<FlagWriteBack>(HOST_EVENTS.flags, listener),
    deleteEmails: (emailIds, confirmedPermanent, partial = false) =>
      rpc<EmailDeletion>('emails_delete', { emailIds, confirmedPermanent, partial }),
    undoDelete: (batchId) => rpc<void>('emails_undo_delete', { batchId }),
    moveEmails: (emailIds, targetFolderId, partial = false) =>
      rpc<EmailMove>('emails_move', { emailIds, targetFolderId, partial }),
    undoMove: (batchId) => rpc<void>('emails_undo_move', { batchId }),
    getVerificationCode: (emailId, allowFetch) =>
      rpc<VerificationCodeStatus>('emails_verification_code_status', { emailId, allowFetch }),
    async copyVerificationCode(emailId, recognitionId): Promise<VerificationCodeCopyOutcome> {
      const status = await rpc<VerificationCodeStatus>('emails_verification_code_status', {
        emailId,
        allowFetch: false,
      })
      if (status.code) {
        await navigator.clipboard.writeText(status.code)
      }
      return rpc<VerificationCodeCopyOutcome>('emails_copy_verification_code', { emailId, recognitionId })
    },
    undoVerificationCodeDelete: (batchId) => rpc<void>('emails_undo_verification_code_delete', { batchId }),
    onVerificationCodeCopied: (listener) =>
      sse.subscribe<VerificationCodeCopyOutcome>(HOST_EVENTS.verificationCodeCopied, listener),
    onVerificationCodeChanged: (listener) =>
      sse.subscribe<{ emailIds: string[] }>(HOST_EVENTS.verificationCodeChanged, listener),
    archiveEmails: (emailIds, partial = false) => rpc<ArchiveOutcome>('emails_archive', { emailIds, partial }),
    unarchiveEmails: (emailIds, partial = false) => rpc<ArchiveOutcome>('emails_unarchive', { emailIds, partial }),
    setFlags: (emailIds, flag, wanted) => rpc<FlagBatchOutcome>('emails_set_flags', { emailIds, flag, wanted }),
    markScopeRead: (scope: MarkReadScope) => rpc<MarkScopeReadOutcome>('emails_mark_scope_read', { scope }),
    selectEmails: (query) => rpc<EmailSelection>('emails_select', { query }),
    listContactAggregations: () => rpc<ContactAggregation[]>('contacts_list_aggregations'),
    setContactAggregation: (address, aggregated) => rpc<void>('contacts_set_aggregation', { address, aggregated }),
    suggestContacts: (query, limit) =>
      rpc<ContactSuggestion[]>('contacts_suggest', limit === undefined ? { query } : { query, limit }),
    undoArchive: (undoToken) => rpc<void>('emails_undo_archive', { undoToken }),
    snoozeEmails: (emailIds, snoozedUntil, partial = false) =>
      rpc<SnoozeOutcome>('emails_snooze', { emailIds, snoozedUntil, partial }),
    unsnoozeEmails: (emailIds, partial = false) =>
      rpc<SnoozeOutcome>('emails_unsnooze', { emailIds, partial }),
    undoSnooze: (undoToken) => rpc<void>('emails_undo_snooze', { undoToken }),
    acknowledgeSnooze: (emailIds) => rpc<void>('emails_acknowledge_snooze', { emailIds }),
    onSnoozeDue: (listener) => sse.subscribe<SnoozeDue>(HOST_EVENTS.snoozeDue, listener),
    onMailStateChanged: (listener) => sse.subscribe<MailStateChanged>(HOST_EVENTS.mailStateChanged, listener),
    onDeletions: (listener) => sse.subscribe<MessagesDeleted>(HOST_EVENTS.deletions, listener),
    onMoves: (listener) => sse.subscribe<MessagesMoved>(HOST_EVENTS.moves, listener),
    refreshSync: (accountId) => rpc<void>('sync_refresh', { accountId }),
    listBackfillTasks: () => rpc<AccountBackfillTask[]>('sync_backfill_tasks'),
    loadOlderFolder: (folderId) => rpc<AccountBackfillTask[]>('sync_load_older_folder', { folderId }),
    controlBackfill: (accountId, action: BackfillControlAction) =>
      rpc<AccountBackfillTask[]>('sync_control_backfill', { accountId, action }),
    onBackfill: (listener) => sse.subscribe<AccountBackfillTask[]>(HOST_EVENTS.backfill, listener),
    getAvatar: (accountId, address) => rpc<AvatarImage | null>('avatars_get', { accountId, address }),
    async saveAttachmentArchive(emailId, attachmentIds): Promise<AttachmentSaveOutcome> {
      const { blob, filename } = await requestBinary(
        `/api/v1/emails/${encodeURIComponent(emailId)}/attachments/archive`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ attachmentIds }),
        },
      )
      triggerBrowserDownload(blob, filename === 'download.bin' ? 'attachments.zip' : filename)
      // The browser starts a download from wherever its own setting points; this
      // client neither chooses the directory nor learns where the file landed.
      return {
        status: 'saved',
        usedDefaultDirectory: false,
        fallbackFromMissingDirectory: false,
      }
    },
    async saveAttachment(emailId, attachmentId): Promise<AttachmentSaveOutcome> {
      const { blob, filename } = await requestBinary(
        `/api/v1/emails/${encodeURIComponent(emailId)}/attachments/${encodeURIComponent(attachmentId)}/download`,
      )
      triggerBrowserDownload(blob, filename)
      // As above: the outcome only means the browser accepted the download.
      return {
        status: 'saved',
        usedDefaultDirectory: false,
        fallbackFromMissingDirectory: false,
      }
    },
    revealSavedAttachment: async () => undefined,
    clearImageCache: () => rpc<void>('image_cache_clear'),
    translationStatus: (emailId) => rpc<TranslationStatus>('translation_status', { emailId }),
    translateEmail: (emailId, targetLanguage) =>
      rpc<TranslationStatus>('translation_translate', targetLanguage ? { emailId, targetLanguage } : { emailId }),
    cancelTranslation: (emailId) => rpc<void>('translation_cancel', { emailId }),
    clearTranslation: (emailId) => rpc<void>('translation_clear', { emailId }),
    clearTranslations: () => rpc<void>('translation_clear_all'),
    translationCacheStats: () => rpc<TranslationCacheStats>('translation_cache_stats'),
    translationKeys: () => rpc<TranslationKeyState[]>('translation_keys'),
    setTranslationKey: (provider: TranslationProviderId, key: string) =>
      rpc<TranslationKeyState[]>('translation_set_key', { provider, key }),
    removeTranslationKey: (provider: TranslationProviderId) =>
      rpc<TranslationKeyState[]>('translation_remove_key', { provider }),
    translationProxyPassword: () => rpc<TranslationProxyPasswordState>('translation_proxy_password'),
    setTranslationProxyPassword: (password) =>
      rpc<TranslationProxyPasswordState>('translation_set_proxy_password', { password }),
    removeTranslationProxyPassword: () => rpc<TranslationProxyPasswordState>('translation_remove_proxy_password'),
    testTranslation: () => rpc<TranslationTest>('translation_test'),
    aiState: () => rpc<AiState>('ai_state'),
    aiSaveConnection: (request: SaveAiConnection) => rpc<SavedAiConnection>('ai_save_connection', { request }),
    aiRemoveConnection: (id) => rpc<AiState>('ai_remove_connection', { id }),
    aiSetDefaultModel: (model: AiModelRef | null) => rpc<AiState>('ai_set_default_model', { model }),
    aiSetTranslationModel: (model: AiModelRef | null) => rpc<AiState>('ai_set_translation_model', { model }),
    aiSetRoute: (route: ServiceRoute) => rpc<AiState>('ai_set_route', { route }),
    aiSetProxyPassword: (password) => rpc<AiState>('ai_set_proxy_password', { password }),
    aiRemoveProxyPassword: () => rpc<AiState>('ai_remove_proxy_password'),
    aiCatalog: (refresh) => rpc<AiCatalog>('ai_catalog', { refresh }),
    aiListModels: (connectionId, source: AiModel['source']) =>
      rpc<AiModel[] | null>('ai_list_models', { connectionId, source }),
    aiTest: (connectionId, modelId) => rpc<AiTestResult>('ai_test', { connectionId, modelId }),
    aiProviderIcon: (providerId) => rpc<AiProviderIcon | null>('ai_provider_icon', { providerId }),
    onSyncState: (listener) => sse.subscribe<AccountSyncState>(HOST_EVENTS.syncState, listener),
    onResync: (listener) => sse.subscribe<unknown>(HOST_EVENTS.resync, () => listener()),
    listEmails: (query: EmailListQuery) =>
      requestJson<EmailPage>('/api/v1/emails/query', { method: 'POST', body: JSON.stringify(query) }),
    getMailOverview: (query: MailOverviewQuery) => rpc<MailOverview>('emails_overview', { query }),
    getEmail: (emailId) => requestJson<EmailDetail>(`/api/v1/emails/${encodeURIComponent(emailId)}`),
    getConversation: (emailId) => rpc<ConversationPage>('emails_get_conversation', { emailId }),
    fetchBody: (emailId) => rpc<EmailDetail>('emails_fetch_body', { emailId }),
    requestPreviews: (emailIds) => rpc<void>('emails_request_previews', { emailIds }),
    onEmailPreviews: (listener) => sse.subscribe<EmailPreviews>(HOST_EVENTS.emailPreviews, listener),
    prepareBody: (emailId, loadRemoteImages = false, translation) =>
      requestJson<{ documentToken: string }>(`/api/v1/emails/${encodeURIComponent(emailId)}/body/prepare`, {
        method: 'POST',
        body: JSON.stringify(translation ? { loadRemoteImages, translation } : { loadRemoteImages }),
      }),
    releaseBody: (emailId, documentToken) =>
      requestJson<void>(`/api/v1/emails/${encodeURIComponent(emailId)}/body/release`, {
        method: 'POST',
        body: JSON.stringify({ documentToken }),
      }),
    bodyDelivered: (emailId, documentToken) => rpc<boolean>('emails_body_delivered', { emailId, documentToken }),
    imageStatus: (emailId, documentToken) => rpc<RemoteImageStatus[]>('emails_image_status', { emailId, documentToken }),
    retryImages: (emailId, documentToken) =>
      rpc<{ documentToken: string }>('emails_retry_images', { emailId, documentToken }),
    bodyLinks: (emailId, documentToken) => rpc<BodyLinks>('emails_body_links', { emailId, documentToken }),
    requestLink: ({ emailId, index, documentToken }: BodyLinkIdentity) =>
      rpc<void>('links_request', { emailId, index, documentToken }),
    async openLink({ emailId, index, documentToken, requestId }: BodyLinkIdentity & { requestId: string }) {
      const res = await rpc<{ url: string }>('links_open', { emailId, index, documentToken, requestId })
      if (/^mailto:/i.test(res.url)) return { mailto: res.url }
      openSafeExternalTab(res.url)
      return { mailto: null }
    },
    onLinkRequest: (listener) => sse.subscribe<BodyLinkRequest>(HOST_EVENTS.linkRequest, listener),
    // The menu's three actions. The server resolves the real address behind the
    // bound slot and re-checks it against core's link table, so nothing internal
    // (the body origin, the document token) ever reaches the clipboard or a tab.
    async copyLink({ emailId, index, documentToken }: BodyLinkIdentity): Promise<BodyLinkKindOutcome> {
      const res = await rpc<{ kind: BodyLinkKind; target: string }>('links_copy', { emailId, index, documentToken })
      await navigator.clipboard.writeText(res.target)
      return { kind: res.kind }
    },
    async openContextLink({ emailId, index, documentToken }: BodyLinkIdentity): Promise<BodyLinkOpenOutcome> {
      const res = await rpc<{ url: string }>('links_open_context', { emailId, index, documentToken })
      if (/^mailto:/i.test(res.url)) return { mailto: res.url }
      openSafeExternalTab(res.url)
      return { mailto: null }
    },
    linkKind: ({ emailId, index, documentToken }) =>
      rpc<BodyLinkKindOutcome>('links_kind', { emailId, index, documentToken }),
    getCalendarItems: (emailId) => rpc<DetectedActionItem[]>('mail_get_calendar_items', { emailId }),
    listDocumentActions: (emailId, documentToken) =>
      rpc<DocumentActions>('mail_list_document_actions', { emailId, documentToken }),
    onActionItemRequest: (listener) =>
      sse.subscribe<BodyActionItemRequest>(HOST_EVENTS.actionItemRequest, listener),
    setActionItemStatus: (emailId, itemId, status: ActionItemStatus) =>
      rpc<void>('mail_set_action_item_status', { emailId, itemId, status }),
    // In the browser both actions hand the same `.ics` download to the browser;
    // "open in calendar" only differs by what the user does with the file.
    async openActionItemCalendar(input: ActionItemExportInput): Promise<'saved' | 'cancelled'> {
      const { blob, filename } = await requestBinary('/api/v1/action-items/ics', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ input }),
      })
      triggerBrowserDownload(blob, filename.endsWith('.ics') ? filename : 'event.ics')
      return 'saved'
    },
    async saveActionItemIcs(input: ActionItemExportInput): Promise<'saved' | 'cancelled'> {
      const { blob, filename } = await requestBinary('/api/v1/action-items/ics', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ input }),
      })
      triggerBrowserDownload(blob, filename.endsWith('.ics') ? filename : 'event.ics')
      return 'saved'
    },
    async copyActionItemText(input: ActionItemExportInput): Promise<void> {
      const res = await rpc<{ text: string }>('mail_copy_action_item_text', { input })
      await navigator.clipboard.writeText(res.text)
    },
    getActionItemCapabilities: async (): Promise<NativeCalendarCapabilities> => ({
      calendarWrite: false,
      remindersWrite: false,
    }),
    addActionItemNative: async (): Promise<NativeAddOutcome> => 'unsupported',
    openCalendarPrivacySettings: async () => undefined,
    getSettings: () => requestJson<SettingsSnapshot>('/api/v1/settings'),
    listSystemFonts: async (): Promise<SystemFont[]> => [],
    updateSettings: (settings: SettingsPatch) =>
      requestJson<SettingsSnapshot>('/api/v1/settings', { method: 'PATCH', body: JSON.stringify(settings) }),
    pickDownloadDirectory: async () => null,
    clearDownloadDirectory: () => rpc<SettingsSnapshot>('settings_clear_download_directory'),
    // `available: false` is the whole answer: a browser cannot register autostart.
    getAutostart: async (): Promise<AutostartSnapshot> => ({ enabled: false, available: false }),
    setAutostart: async (): Promise<AutostartSnapshot> => ({ enabled: false, available: false }),
    onSettingsChanged: async (listener) => sse.subscribe<{ revision: number }>(HOST_EVENTS.settingsChanged, listener),
    // The browser shows no notifications of its own, so both fail rather than
    // let the settings pane report a sample that was never delivered.
    testNotification: () => unsupportedInWeb<void>(),
    previewSound: () => unsupportedInWeb<void>(),
    onNotificationOpen: (_listener: (request: NotificationOpen) => void, onReady?: () => void) => {
      onReady?.()
      return () => undefined
    },
    createDraft: (request: CreateDraftRequest) =>
      requestJson<Draft>('/api/v1/drafts', { method: 'POST', body: JSON.stringify(request) }),
    createDraftFrom: (request: CreateDraftFromRequest) => rpc<Draft>('drafts_create_from', { request }),
    listDrafts: (accountId = null) =>
      requestJson<DraftSummary[]>(
        accountId ? `/api/v1/drafts?accountId=${encodeURIComponent(accountId)}` : '/api/v1/drafts',
      ),
    getDraft: (id) => requestJson<Draft>(`/api/v1/drafts/${encodeURIComponent(id)}`),
    prepareDraftBody: (draftId, expectedRevision) =>
      requestJson<{ documentToken: string }>(`/api/v1/emails/${encodeURIComponent(draftId)}/body/prepare`, {
        method: 'POST',
        body: JSON.stringify({ expectedRevision }),
      }),
    updateDraft: (request: UpdateDraftRequest) =>
      requestJson<Draft>(`/api/v1/drafts/${encodeURIComponent(request.id)}`, {
        method: 'PATCH',
        body: JSON.stringify(request),
      }),
    deleteDraft: (id) =>
      requestJson<void>(`/api/v1/drafts/${encodeURIComponent(id)}`, { method: 'DELETE' }),
    async addAttachments(draftId, expectedRevision): Promise<Draft | null> {
      const files = await pickBrowserFiles({ multiple: true })
      if (!files) return null
      const form = new FormData()
      for (const file of files) {
        form.append('files', file, file.name)
      }
      return requestJson<Draft>(
        `/api/v1/drafts/${encodeURIComponent(draftId)}/attachments?expectedRevision=${expectedRevision}`,
        { method: 'POST', body: form },
      )
    },
    addDroppedAttachments: async (): Promise<DroppedFilesAdded | null> => null,
    async addInlineImages(draftId, expectedRevision): Promise<{ draft: Draft; inserted: InlineImage[] } | null> {
      const files = await pickBrowserFiles({ accept: 'image/png,image/jpeg,image/gif,image/webp', multiple: true })
      if (!files) return null
      const form = new FormData()
      for (const file of files) {
        form.append('files', file, file.name)
      }
      return requestJson<{ draft: Draft; inserted: InlineImage[] }>(
        `/api/v1/drafts/${encodeURIComponent(draftId)}/inline-images?expectedRevision=${expectedRevision}`,
        { method: 'POST', body: form },
      )
    },
    async addInlineImageBytes(draftId, expectedRevision, fileName, bytes) {
      return requestJson<{ draft: Draft; inserted: InlineImage[] }>(
        `/api/v1/drafts/${encodeURIComponent(draftId)}/inline-images?expectedRevision=${expectedRevision}`,
        {
          method: 'POST',
          headers: {
            'Content-Type': 'application/octet-stream',
            'x-mailx-file-name': encodeURIComponent(fileName),
          },
          body: new Blob([Uint8Array.from(bytes)]),
        },
      )
    },
    async inlineImagePreview(draftId, attachmentId): Promise<ArrayBuffer> {
      const { blob } = await requestBinary(
        `/api/v1/drafts/${encodeURIComponent(draftId)}/inline-images/${encodeURIComponent(attachmentId)}`,
      )
      return blob.arrayBuffer()
    },
    listIdentities: () => rpc<SenderIdentity[]>('identities_list'),
    saveIdentity: (request: SaveIdentityRequest) => rpc<SenderIdentity[]>('identities_save', { request }),
    saveIdentitySmtp: (request: SaveIdentitySmtpRequest) => rpc<SenderIdentity[]>('identities_save_smtp', { request }),
    removeIdentitySmtp: (request: IdentitySmtpTarget) => rpc<SenderIdentity[]>('identities_remove_smtp', { request }),
    verifyIdentitySmtp: (target, signal) => verifySaved('identities_verify_smtp', target, signal),
    saveIdentityPrimary: (request: SavePrimaryIdentityRequest) =>
      rpc<SenderIdentity[]>('identities_save_primary', { request }),
    listIdentitySuggestions: () => rpc<IdentitySuggestion[]>('identities_suggestions'),
    dismissIdentitySuggestion: (accountId, address) =>
      rpc<IdentitySuggestion[]>('identities_dismiss_suggestion', { accountId, address }),
    deleteIdentity: (id) => rpc<SenderIdentity[]>('identities_delete', { id }),
    setDefaultIdentity: (request: SetDefaultIdentityRequest) =>
      rpc<SenderIdentity[]>('identities_set_default', { request }),
    onIdentitiesChanged: (listener) => sse.subscribe<SenderIdentity[]>(HOST_EVENTS.identitiesChanged, listener),
    listSignatures: () => rpc<SignaturesState>('signatures_list'),
    saveSignature: (request: SaveSignatureRequest) => rpc<SignaturesState>('signatures_save', { request }),
    deleteSignature: (id) => rpc<SignaturesState>('signatures_delete', { id }),
    setDefaultSignature: (request: SetDefaultSignatureRequest) =>
      rpc<SignaturesState>('signatures_set_default', { request }),
    setAccountDefaultSignature: (request: SetAccountSignatureRequest) =>
      rpc<SignaturesState>('signatures_set_account_default', { request }),
    async addSignatureImages(): Promise<StagedSignatureImage[] | null> {
      const files = await pickBrowserFiles({ accept: 'image/png,image/jpeg,image/gif,image/webp', multiple: true })
      if (!files) return null
      const form = new FormData()
      for (const file of files) {
        form.append('files', file, file.name)
      }
      return requestJson<StagedSignatureImage[]>('/api/v1/signatures/images', { method: 'POST', body: form })
    },
    async addSignatureImageBytes(fileName, bytes): Promise<StagedSignatureImage> {
      return requestJson<StagedSignatureImage>('/api/v1/signatures/images', {
        method: 'POST',
        headers: {
          'Content-Type': 'application/octet-stream',
          'x-mailx-file-name': encodeURIComponent(fileName),
        },
        body: new Blob([Uint8Array.from(bytes)]),
      })
    },
    async signatureImagePreview(signatureId, imageId): Promise<ArrayBuffer> {
      const query = signatureId ? `?signatureId=${encodeURIComponent(signatureId)}` : ''
      const { blob } = await requestBinary(`/api/v1/signatures/images/${encodeURIComponent(imageId)}${query}`)
      return blob.arrayBuffer()
    },
    onSignaturesChanged: (listener) => sse.subscribe<SignaturesState>(HOST_EVENTS.signaturesChanged, listener),
    applyDraftSignature: (request: ApplyDraftSignatureRequest) =>
      rpc<Draft>('drafts_apply_signature', { request }),
    listTemplates: () => rpc<TemplatesState>('templates_list'),
    saveTemplate: (request: SaveTemplateRequest) => rpc<TemplatesState>('templates_save', { request }),
    saveTemplateFromDraft: (request: SaveTemplateFromDraftRequest) =>
      rpc<TemplatesState>('templates_save_from_draft', { request }),
    deleteTemplate: (id) => rpc<TemplatesState>('templates_delete', { id }),
    setDefaultTemplate: (request: SetDefaultTemplateRequest) =>
      rpc<TemplatesState>('templates_set_default', { request }),
    setAccountDefaultTemplate: (request: SetAccountTemplateRequest) =>
      rpc<TemplatesState>('templates_set_account_default', { request }),
    async addTemplateAttachments(): Promise<StagedTemplateAttachment[] | null> {
      const files = await pickBrowserFiles({ multiple: true })
      if (!files) return null
      const form = new FormData()
      for (const file of files) {
        form.append('files', file, file.name)
      }
      return requestJson<StagedTemplateAttachment[]>('/api/v1/templates/attachments', { method: 'POST', body: form })
    },
    async templateImagePreview(templateId, imageId): Promise<ArrayBuffer> {
      const query = templateId ? `?templateId=${encodeURIComponent(templateId)}` : ''
      const { blob } = await requestBinary(`/api/v1/templates/images/${encodeURIComponent(imageId)}${query}`)
      return blob.arrayBuffer()
    },
    onTemplatesChanged: (listener) => sse.subscribe<TemplatesState>(HOST_EVENTS.templatesChanged, listener),
    applyDraftTemplate: (request: ApplyDraftTemplateRequest) =>
      rpc<Draft>('drafts_apply_template', { request }),
    removeAttachment: (request: RemoveAttachmentRequest) => rpc<Draft>('attachments_remove', { request }),
    attachmentPolicy: (accountId) => rpc<AttachmentPolicy>('attachments_policy', { accountId }),
    onFilesDropped: () => () => undefined,
    queueSend: ({ draftId, expectedRevision, clientMutationId, scheduledAt }: QueueSendRequest) =>
      rpc<OutboxItem>(
        'outbox_queue_send',
        scheduledAt
          ? { draftId, expectedRevision, clientMutationId, scheduledAt }
          : { draftId, expectedRevision, clientMutationId },
      ),
    listOutbox: ({ accountId = null, includeAll = false } = {}) =>
      rpc<OutboxItem[]>('outbox_list', { accountId, includeAll }),
    getOutbox: (id) => rpc<OutboxItem>('outbox_get', { id }),
    cancelOutbox: (id) => rpc<OutboxItem>('outbox_cancel', { id }),
    deleteFailedOutbox: (id) => rpc<void>('outbox_delete_failed', { id }),
    deleteOutbox: (id) => rpc<void>('outbox_delete', { id }),
    sendOutboxNow: (id) => rpc<OutboxItem>('outbox_send_now', { id }),
    retryOutboxNow: (id) => rpc<OutboxItem>('outbox_retry_now', { id }),
    retrySentCopy: (id) => rpc<OutboxItem>('outbox_retry_sent_copy', { id }),
    removeLocalCopy: (emailId) => rpc<void>('outbox_remove_local_copy', { emailId }),
    resolveUnknown: ({ id, resolution, clientMutationId }: ResolveUnknownRequest) =>
      rpc<OutboxItem>('outbox_resolve_unknown', { id, choice: resolution, clientMutationId }),
    async openComposer(draftId, fresh = false, scheduledAt = null) {
      setWebComposerState({ draftId, fresh, scheduledAt })
    },
    async focusComposer(draftId) {
      if (webComposerState?.draftId === draftId) return true
      return false
    },
    setInlineComposer: (draftId) => rpc<void>('composer_set_inline', { draftId }),
    async closeComposer() {
      setWebComposerState(null)
    },
    async cancelComposerClose() {
      // No-op in browser modal mode; state remains open.
    },
    onOutbox: (listener) => sse.subscribe<OutboxChanged>(HOST_EVENTS.outbox, listener),
    onSentCopiesChanged: (listener) => sse.subscribe<SentCopiesChanged>(HOST_EVENTS.sentCopies, listener),
    onDrafts: (listener) => sse.subscribe<DraftChanged>(HOST_EVENTS.drafts, listener),
    onAppClosing: () => () => undefined,
    onComposerCloseRequested(listener) {
      closeRequestListeners.add(listener)
      return () => {
        closeRequestListeners.delete(listener)
      }
    },
    onAppCloseCancelled: () => () => undefined,
    assistantStart: (request: StartRun) => rpc<RunSnapshot>('assistant_start', { request }),
    assistantCancel: (runId) => rpc<void>('assistant_cancel', { runId }),
    assistantSnapshot: (runId) => rpc<RunSnapshot>('assistant_snapshot', { runId }),
    assistantRespond: (runId, requestId, approved) =>
      rpc<void>('assistant_respond', { runId, requestId, approved }),
    assistantGrantConsent: () => rpc<AiConsent>('assistant_grant_consent'),
    assistantRevokeConsent: () => rpc<void>('assistant_revoke_consent'),
    onAssistantEvent: (listener) => sse.subscribe<AssistantEvent>(HOST_EVENTS.assistant, listener),
    assistantListConversations: (page) =>
      rpc<ConversationList>('assistant_list_conversations', { limit: page?.limit, cursor: page?.cursor }),
    assistantGetConversation: (conversationId) =>
      rpc<ConversationDetail>('assistant_get_conversation', { conversationId }),
    assistantDeleteConversation: (conversationId) =>
      rpc<void>('assistant_delete_conversation', { conversationId }),
    assistantClearConversations: () => rpc<void>('assistant_clear_conversations'),
    assistantEmailSummary: (emailId) => rpc<CachedEmailSummary | null>('assistant_email_summary', { emailId }),
    assistantEmailActionItems: (emailId, timeZone) =>
      rpc<CachedEmailActionItems | null>(
        'assistant_email_action_items',
        timeZone ? { emailId, timeZone } : { emailId },
      ),
    assistantClearEmailSummaries: () => rpc<number>('assistant_clear_email_summaries'),
    composeAssistState: () => rpc<ComposeAssistState>('compose_assist_state'),
    composeAssistGrantConsent: () => rpc<AiConsent>('compose_assist_grant_consent'),
    composeAssistStart: (draftId, task: ComposeTask) =>
      rpc<RunSnapshot>('compose_assist_start', { request: { draftId, task } }),
    composeAssistCancel: (runId) => rpc<void>('compose_assist_cancel', { runId }),
    composeAssistSnapshot: (runId) => rpc<RunSnapshot>('compose_assist_snapshot', { runId }),
    onAssistantConversationsChanged: (listener) =>
      sse.subscribe<ConversationsChanged>(HOST_EVENTS.assistantConversations, listener),
    getUpdateState: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    acknowledgeUpdateInstalled: async () => undefined,
    checkForUpdates: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    downloadUpdate: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    cancelUpdate: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    restartToUpdate: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    async openExternalLink(url) {
      openSafeExternalTab(url)
    },
    getMcpStatus: () => rpc<McpStatus>('mcp_get_status'),
    setMcpEnabled: (enabled) => rpc<McpStatus>('mcp_set_enabled', { enabled }),
    setMcpAllowTrash: (allowTrash) => rpc<McpStatus>('mcp_set_allow_trash', { allowTrash }),
    getMcpClientConfig: () => rpc<McpClientConfig>('mcp_client_config'),
    getMcpAgents: async (): Promise<McpAgent[]> => [],
    async setupMcpAgent(id: McpAgentId): Promise<McpSetupResult> {
      return {
        state: 'unavailable',
        agent: {
          id,
          name: id,
          method: 'manual',
          configuration: 'unavailable',
          available: false,
          snippet: '',
          docsUrl: '',
        },
      }
    },
    async removeMcpAgent(id: McpAgentId): Promise<McpSetupResult> {
      return {
        state: 'unavailable',
        agent: {
          id,
          name: id,
          method: 'manual',
          configuration: 'unavailable',
          available: false,
          snippet: '',
          docsUrl: '',
        },
      }
    },
    diagnoseMcp: () => rpc<McpDiagnostic>('mcp_diagnose'),
    reportUiFailure: () => Promise.resolve(),
    onMcpStatus: (listener) => sse.subscribe<McpStatus>(HOST_EVENTS.mcp, listener),
    onUpdateState: () => () => undefined,
  }
}
