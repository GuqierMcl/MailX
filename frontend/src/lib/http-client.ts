import type {
  ExportOpenPgpSecretKeyRequest,
  Account,
  ActionItemExportInput,
  ApiSuccess,
  BeginOAuthAccount,
  BeginOAuthReauthorization,
  ConfirmOAuthMailbox,
  CreateOAuthAccount,
  Draft,
  FolderExportOutcome,
  InlineImage,
  LocalImportReport,
  McpActivityEntry,
  NewMail,
  OAuthSignInResult,
  RemoteImageStatus,
  StagedSignatureImage,
  StagedTemplateAttachment,
  SystemFont,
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
import { browserNotificationHint, requestBrowserNotificationPermission } from '@/features/notifications/web-notification-model'
import {
  getActiveCsrfToken,
  handleWebSessionError,
  WebAuthApiError,
} from '@/features/web-auth/auth-api'
import { t } from '@/i18n'
import { createCoreRpcMethods } from './core-rpc-client'
import { writeClipboardText } from './clipboard'
import {
  HOST_EVENTS,
  MailxClientError,
  type AttachmentSaveOutcome,
  type AutostartSnapshot,
  type DefaultMailClientSnapshot,
  type DiagnosticsOverview,
  type BodyActionItemRequest,
  type BodyLinkIdentity,
  type BodyLinkRequest,
  type BodyLinks,
  type ClientFailure,
  type ClipboardFilesAdded,
  type DocumentActions,
  type DroppedFilesAdded,
  type LocalSaveOutcome,
  type MailxClient,
  type NativeAddOutcome,
  type NativeCalendarCapabilities,
  type NotificationOpen,
  type OAuthDeviceCodePrompt,
  type OAuthSessionStart,
} from './mailx-client'
import { RECOVERY_KEY_FILE_NAME } from './recovery-key'
import { randomUuid } from './uuid'

export type WebComposerOpenRequest = {
  draftId: string
  fresh: boolean
  scheduledAt?: string | null
}

const webComposerOpenListeners = new Set<(request: WebComposerOpenRequest) => void>()
const webNotificationOpenListeners = new Set<(request: NotificationOpen) => void>()
const httpClientSseHubs = new WeakMap<MailxClient, SseHub>()
const MAX_WEB_BACKUP_BYTES = 64 * 1024 * 1024

export function dispatchWebNotificationOpen(request: NotificationOpen): void {
  webNotificationOpenListeners.forEach((listener) => listener(request))
}

export function subscribeWebExports(client: MailxClient, listener: (event: { settings?: boolean; files?: boolean }) => void) {
  return httpClientSseHubs.get(client)?.subscribe<{ settings?: boolean; files?: boolean }>('attachment-export', listener)
}

export function subscribeWebNewMail(
  client: MailxClient,
  listener: (mail: NewMail) => void,
): () => void {
  const hub = httpClientSseHubs.get(client)
  if (!hub) return () => undefined
  return hub.subscribe<NewMail>('mailx://new-mail', listener)
}

/** Observe the mounted Web workspace without opening or keeping an event stream alive. */
export function subscribeWebStartupInterruption(client: MailxClient, listener: (status: StartupStatus) => void) {
  return httpClientSseHubs.get(client)?.onStartupInterruption(listener)
}

/** Recheck data preloaded before the first SSE subscription. Later gaps use MailxClient.onResync. */
export function subscribeWebInitialOpen(client: MailxClient, listener: () => void) {
  return httpClientSseHubs.get(client)?.onInitialOpen(listener)
}

export function subscribeWebSessionEvents(client: MailxClient, onLogin: () => void, onChange: () => void) {
  const hub = httpClientSseHubs.get(client)
  const login = hub?.subscribe('web-login-created', onLogin)
  const change = hub?.subscribe('web-session-changed', onChange)
  return () => {
    login?.()
    change?.()
  }
}

export function subscribeWebComposerOpen(listener: (request: WebComposerOpenRequest) => void): () => void {
  webComposerOpenListeners.add(listener)
  return () => {
    webComposerOpenListeners.delete(listener)
  }
}

type HttpFailure = ClientFailure
  | { code: 'unauthenticated'; message: string }
  | { code: 'csrf_invalid'; message: string }
type HttpResult<T> = ApiSuccess<T> | { ok: false; error: HttpFailure }

function transportError(): ClientFailure {
  return { code: 'transport', message: '与服务器的网络连接中断，请稍后重试。', field: null }
}

async function copyTextOrThrow(text: string): Promise<void> {
  if (!(await writeClipboardText(text))) {
    throw new MailxClientError({ code: 'internal', message: t('common:copyFailed'), field: 'clipboard.write' })
  }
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

function triggerBrowserStreamingDownload(path: string, filename: string): void {
  const link = document.createElement('a')
  link.href = path
  link.download = filename
  link.rel = 'noopener'
  link.style.display = 'none'
  document.body.appendChild(link)
  link.click()
  document.body.removeChild(link)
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
const SSE_HIDDEN_DISCONNECT_GRACE_MS = 60_000

type SessionVerdict = { authenticated: boolean; startup?: StartupStatus }
type SessionProbe = () => Promise<SessionVerdict>

export type SseHubOptions = {
  session?: AbortSignal
  /** The protected startup endpoint checks both the session and the core. */
  probeSession?: SessionProbe
  hiddenDisconnectGraceMs?: number
}

const SESSION_PROBE_TIMEOUT_MS = 5_000

// EventSource hides the HTTP error body. One protected read distinguishes a
// rejected cookie from a failed core without a second request on each reconnect.
async function fetchSessionVerdict(): Promise<SessionVerdict> {
  const response = await window.fetch('/api/v1/startup', {
    credentials: 'same-origin',
    signal: AbortSignal.timeout(SESSION_PROBE_TIMEOUT_MS),
  })
  const envelope = await response.json() as HttpResult<StartupStatus>
  if (envelope.ok === false) {
    const code = envelope.error?.code
    return { authenticated: code !== 'unauthenticated' && code !== 'csrf_invalid' }
  }
  return { authenticated: true, startup: response.ok && envelope.ok === true ? envelope.data : undefined }
}

function startupInterrupted(status: StartupStatus) {
  if (status.state === 'initializing') return true
  if (status.state !== 'failed' || !status.error?.code) return false
  // During shutdown the old process reports a non-retryable coreNotReady.
  // Leave the stream reconnecting until the next process answers.
  return status.canRetry || status.error.code !== 'coreNotReady'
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
  private readonly initialOpenListeners = new Set<() => void>()
  /** Bumped whenever a connection starts or the hub closes, so a slow probe cannot act on a newer stream. */
  private generation = 0
  private readonly probeSession: SessionProbe
  private probingGeneration: number | null = null
  private readonly startupListeners = new Set<(status: StartupStatus) => void>()
  private hiddenDisconnectTimer: ReturnType<typeof setTimeout> | null = null
  private pausedForHidden = false
  private pausedForStartup = false
  private needsResyncOnOpen = false
  private visibilityBound = false
  private readonly hiddenDisconnectGraceMs: number
  private readonly session?: AbortSignal

  constructor(options: SseHubOptions = {}) {
    this.session = options.session
    this.session?.addEventListener('abort', () => this.close(), { once: true })
    this.probeSession = options.probeSession ?? fetchSessionVerdict
    this.hiddenDisconnectGraceMs = options.hiddenDisconnectGraceMs ?? SSE_HIDDEN_DISCONNECT_GRACE_MS
  }

  onInitialOpen(listener: () => void) {
    if (this.everOpened || this.session?.aborted) return
    this.initialOpenListeners.add(listener)
    return () => { this.initialOpenListeners.delete(listener) }
  }

  onStartupInterruption(listener: (status: StartupStatus) => void): () => void {
    this.startupListeners.add(listener)
    // StartupGate subscribes only while ready. Its return resumes the same
    // subscribers, including the editor, and reconciles the gap once on open.
    if (this.pausedForStartup && !this.session?.aborted) {
      this.pausedForStartup = false
      if (typeof EventSource === 'undefined') this.dispatchResync()
      else if (this.totalSubscribers > 0) this.ensureConnected()
    }
    return () => { this.startupListeners.delete(listener) }
  }

  recheckStartup(): void {
    if (this.startupListeners.size > 0 && !this.pausedForStartup && !this.session?.aborted) void this.checkServer()
  }

  subscribe<T>(event: string, listener: (payload: T) => void): () => void {
    if (this.session?.aborted) return () => undefined
    let set = this.listeners.get(event)
    if (!set) {
      set = new Set()
      this.listeners.set(event, set)
    }
    const wrapped = (payload: unknown) => listener(payload as T)
    set.add(wrapped)
    this.totalSubscribers += 1
    this.stopped = false
    this.bindVisibilityListener()
    this.ensureConnected()
    if (typeof document !== 'undefined' && document.visibilityState === 'hidden') {
      this.onVisibilityChange()
    }

    return () => {
      const currentSet = this.listeners.get(event)
      if (currentSet?.delete(wrapped)) {
        this.totalSubscribers = Math.max(0, this.totalSubscribers - 1)
      }
      if (this.totalSubscribers === 0) {
        // Ordinary component churn, not a logout: the next subscriber reopens the
        // stream, and whatever happened in between has to be re-read.
        this.close()
        this.needsResyncOnOpen = this.everOpened
      }
    }
  }

  private pauseStream(): void {
    this.needsResyncOnOpen = true
    this.generation += 1
    this.reconnectAttempt = 0
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
    this.source?.close()
    this.source = null
  }

  private readonly onVisibilityChange = (): void => {
    if (this.stopped || this.totalSubscribers === 0 || typeof document === 'undefined') return
    if (document.visibilityState === 'hidden') {
      if (this.hiddenDisconnectTimer !== null || this.pausedForHidden) return
      this.hiddenDisconnectTimer = setTimeout(() => {
        this.hiddenDisconnectTimer = null
        if (this.stopped || this.totalSubscribers === 0) return
        if (typeof document !== 'undefined' && document.visibilityState !== 'hidden') return
        this.pausedForHidden = true
        this.pauseStream()
      }, this.hiddenDisconnectGraceMs)
      return
    }
    if (this.hiddenDisconnectTimer !== null) {
      clearTimeout(this.hiddenDisconnectTimer)
      this.hiddenDisconnectTimer = null
    }
    if (this.pausedForHidden) {
      this.pausedForHidden = false
      this.ensureConnected()
    }
  }

  private bindVisibilityListener(): void {
    if (this.visibilityBound || typeof document === 'undefined') return
    document.addEventListener('visibilitychange', this.onVisibilityChange)
    this.visibilityBound = true
  }

  private unbindVisibilityListener(): void {
    if (!this.visibilityBound || typeof document === 'undefined') return
    document.removeEventListener('visibilitychange', this.onVisibilityChange)
    this.visibilityBound = false
  }

  private ensureConnected(): void {
    if (this.source || this.stopped || this.pausedForHidden || this.pausedForStartup || typeof EventSource === 'undefined') return
    // A new subscriber joins the pending recovery. Starting a stream here would
    // supersede the probe's generation and bypass the reconnect delay.
    if (this.probingGeneration === this.generation || this.reconnectTimer !== null) return
    this.generation += 1
    const es = new EventSource('/api/v1/events', { withCredentials: true })
    this.source = es
    es.addEventListener('mailx-state', (ev: MessageEvent) => {
      if (this.source !== es) return
      try {
        const parsed = JSON.parse(String(ev.data)) as { event?: string; payload?: unknown }
        if (parsed.event) {
          this.dispatch(parsed.event, parsed.payload)
        }
      } catch {
        // Ignore malformed frame.
      }
    })
    // A browser reconnect can produce both an open event and a resumed ready
    // frame. Reconcile the gap once, even if there was no Last-Event-ID.
    let resyncedOnOpen = false
    es.addEventListener('ready', (ev: MessageEvent) => {
      if (this.source !== es || resyncedOnOpen) return
      try {
        const parsed = JSON.parse(String(ev.data)) as { reconnected?: unknown }
        if (parsed.reconnected === true) {
          resyncedOnOpen = true
          this.dispatchResync()
        }
      } catch {
        // Ignore malformed frame.
      }
    })
    // A lagged broadcast means events were dropped; nothing for this tab can be
    // trusted until it re-reads state.
    es.addEventListener('resync', () => {
      if (this.source === es) this.dispatchResync()
    })
    es.addEventListener('open', () => {
      if (this.source !== es) return
      // A native reconnect reuses the EventSource. Discard probes for the gap.
      this.generation += 1
      this.everOpened = true
      // A fresh EventSource carries no Last-Event-ID. Remember the gap locally,
      // including retries that failed before the first successful open.
      resyncedOnOpen = this.needsResyncOnOpen
      this.reconnectAttempt = 0
      this.needsResyncOnOpen = false
      if (resyncedOnOpen) this.dispatchResync()
      else this.initialOpenListeners.forEach((listener) => listener())
      this.initialOpenListeners.clear()
    })
    es.addEventListener('error', () => {
      if (this.source !== es) return
      this.needsResyncOnOpen = true
      if (es.readyState !== EventSource.CLOSED) {
        this.recheckStartup()
        return
      }
      this.source = null
      if (this.everOpened || this.startupListeners.size > 0) void this.checkServer()
      else this.scheduleReconnect()
    })
  }

  private async checkServer(): Promise<void> {
    const generation = this.generation
    if (this.probingGeneration === generation) return
    this.probingGeneration = generation
    const requestToken = getActiveCsrfToken()
    try {
      const verdict = await this.probeSession()
      // A probe that answers after the tab reconnected or the user signed in
      // again describes a session that has already been replaced.
      if (generation !== this.generation) return
      if (!verdict.authenticated && handleWebSessionError('unauthenticated', requestToken)) {
        this.close()
        return
      }
      const status = verdict.startup
      if (status && this.startupListeners.size > 0 && requestToken === getActiveCsrfToken() && startupInterrupted(status)) {
        this.pausedForStartup = true
        this.pauseStream()
        this.startupListeners.forEach((listener) => listener(status))
      }
    } catch {
      // A failed probe is just another transient failure.
    } finally {
      if (this.probingGeneration === generation) this.probingGeneration = null
    }
    if (generation === this.generation && !this.source) this.scheduleReconnect()
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer !== null || this.stopped || this.pausedForHidden || this.totalSubscribers === 0) return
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
    if (this.session?.aborted) return
    const set = this.listeners.get(event)
    if (!set) return
    set.forEach((fn) => fn(payload))
  }

  close(): void {
    this.stopped = true
    this.pausedForHidden = false
    this.pausedForStartup = false
    this.needsResyncOnOpen = false
    this.generation += 1
    this.reconnectAttempt = 0
    this.unbindVisibilityListener()
    if (this.hiddenDisconnectTimer !== null) {
      clearTimeout(this.hiddenDisconnectTimer)
      this.hiddenDisconnectTimer = null
    }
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

export function createHttpClient(session?: AbortSignal): MailxClient {
  const sse = new SseHub({ session })
  const editorId = randomUuid()
  let editorSequence = 0
  const canceledOAuthSessions = new Set<string>()
  const stagedBackups = new Map<string, File>()

  // Self-hosted update notice: the server checks on its own schedule, so the
  // page only reads `updater_get_state` at startup, on focus/visibility, and
  // on a slow interval. Nothing here polls while no listener is attached.
  const updateListeners = new Set<(snapshot: UpdateSnapshot) => void>()
  let lastUpdateSnapshot: UpdateSnapshot | null = null
  let updatePollTimer: number | null = null
  let updateFollowUpTimer: number | null = null
  let updatePollInFlight = false
  let updateManualCheckInFlight = false
  let updateGeneration = 0
  let lastUpdatePollAt = 0
  const UPDATE_POLL_INTERVAL_MS = 5 * 60 * 1000
  const UPDATE_FOCUS_POLL_GAP_MS = 30 * 1000
  const UPDATE_CHECKING_FOLLOW_UP_MS = 3 * 1000

  const scheduleUpdateFollowUp = (): void => {
    if (updateFollowUpTimer !== null || updateListeners.size === 0) return
    updateFollowUpTimer = window.setTimeout(() => {
      updateFollowUpTimer = null
      void pollUpdateState()
    }, UPDATE_CHECKING_FOLLOW_UP_MS)
  }

  const noteUpdateSnapshot = (snapshot: UpdateSnapshot): void => {
    lastUpdateSnapshot = snapshot
    if (snapshot.phase === 'checking') scheduleUpdateFollowUp()
  }

  const emitUpdateSnapshot = (snapshot: UpdateSnapshot): void => {
    noteUpdateSnapshot(snapshot)
    for (const listener of [...updateListeners]) listener(snapshot)
  }

  const pollUpdateState = async (): Promise<void> => {
    if (updatePollInFlight || updateManualCheckInFlight || updateListeners.size === 0) return
    const generation = updateGeneration
    updatePollInFlight = true
    lastUpdatePollAt = Date.now()
    try {
      const next = await rpc<UpdateSnapshot>('updater_get_state')
      if (generation !== updateGeneration || updateListeners.size === 0) return
      const changed = lastUpdateSnapshot === null
        || JSON.stringify(next) !== JSON.stringify(lastUpdateSnapshot)
      noteUpdateSnapshot(next)
      if (!changed) return
      for (const listener of [...updateListeners]) listener(next)
    } catch {
      // Background refresh is best-effort; the next focus or interval retries.
    } finally {
      if (generation === updateGeneration) updatePollInFlight = false
    }
  }

  const onUpdateVisibility = (): void => {
    if (document.visibilityState === 'visible') void pollUpdateState()
  }

  const onUpdateFocus = (): void => {
    if (Date.now() - lastUpdatePollAt >= UPDATE_FOCUS_POLL_GAP_MS) void pollUpdateState()
  }

  const startUpdatePolling = (): void => {
    if (updatePollTimer !== null) return
    updatePollTimer = window.setInterval(() => {
      if (document.visibilityState !== 'hidden') void pollUpdateState()
    }, UPDATE_POLL_INTERVAL_MS)
    document.addEventListener('visibilitychange', onUpdateVisibility)
    window.addEventListener('focus', onUpdateFocus)
  }

  const stopUpdatePolling = (): void => {
    // An old check can finish after the next enable. Its result belongs to the old subscription.
    updateGeneration += 1
    updatePollInFlight = false
    updateManualCheckInFlight = false
    lastUpdateSnapshot = null
    if (updatePollTimer !== null) {
      window.clearInterval(updatePollTimer)
      updatePollTimer = null
    }
    if (updateFollowUpTimer !== null) {
      window.clearTimeout(updateFollowUpTimer)
      updateFollowUpTimer = null
    }
    document.removeEventListener('visibilitychange', onUpdateVisibility)
    window.removeEventListener('focus', onUpdateFocus)
  }

  // A file picker, queued save or cleanup can resume after the active token
  // has changed owners. Check the session before reading that token.
  function requestSignal(signal?: AbortSignal | null) {
    session?.throwIfAborted()
    if (session && signal && AbortSignal.any) return AbortSignal.any([session, signal])
    return signal ?? session
  }

  function requestFailure(error: HttpFailure, status: number, requestToken: string | null) {
    if (error.code === 'unauthenticated' || error.code === 'csrf_invalid') {
      if (handleWebSessionError(error.code, requestToken)) sse.close()
      return new WebAuthApiError(error.code, error.message)
    }
    if (status === 503 && error.code === 'coreNotReady') sse.recheckStartup()
    return new MailxClientError(error)
  }

  async function readResponse<T>(pending: Promise<T>, signal?: AbortSignal | null): Promise<T> {
    let result: T
    try {
      result = await pending
    } catch (error) {
      session?.throwIfAborted()
      signal?.throwIfAborted()
      if (error instanceof Error && error.name === 'AbortError') throw error
      throw new MailxClientError(transportError())
    }
    session?.throwIfAborted()
    signal?.throwIfAborted()
    return result
  }

  async function requestJson<T>(path: string, init?: RequestInit): Promise<T> {
    const signal = requestSignal(init?.signal)
    const method = (init?.method ?? 'GET').toUpperCase()
    const csrf = getActiveCsrfToken()
    const headers = new Headers(init?.headers)
    if (!headers.has('Accept')) {
      headers.set('Accept', 'application/json')
    }
    if (method !== 'GET' && method !== 'HEAD') {
      if (csrf && !headers.has('X-CSRF-Token')) {
        headers.set('X-CSRF-Token', csrf)
      }
      if (typeof init?.body === 'string' && !headers.has('Content-Type')) {
        headers.set('Content-Type', 'application/json')
      }
    }

    const response = await readResponse(fetch(path, {
      ...init, signal, method, headers, credentials: 'same-origin',
    }), signal)
    const envelope = await readResponse<HttpResult<T>>(response.json(), signal)
    if (envelope.ok === false) {
      throw requestFailure(envelope.error, response.status, csrf)
    }
    if (!response.ok) throw new MailxClientError(transportError())
    return envelope.data
  }

  async function requestBinary(path: string, init?: RequestInit): Promise<{ blob: Blob; filename: string }> {
    const signal = requestSignal(init?.signal)
    const method = (init?.method ?? 'GET').toUpperCase()
    const csrf = getActiveCsrfToken()
    const headers = new Headers(init?.headers)
    if (method !== 'GET' && method !== 'HEAD') {
      if (csrf && !headers.has('X-CSRF-Token')) {
        headers.set('X-CSRF-Token', csrf)
      }
    }
    const response = await readResponse(fetch(path, {
      ...init, signal, method, headers, credentials: 'same-origin',
    }), signal)
    if (!response.ok) {
      const errEnv = await readResponse<HttpResult<unknown>>(response.json(), signal)
      if (errEnv?.ok === false) throw requestFailure(errEnv.error, response.status, csrf)
      throw new MailxClientError(transportError())
    }
    const blob = await readResponse(response.blob(), signal)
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

  function subscribe<T>(event: string, listener: (payload: T) => void): () => void {
    return sse.subscribe<T>(event, listener)
  }

  const core = createCoreRpcMethods({ call: rpc, subscribe })
  const client: MailxClient = {
    available: true,
    ...core,
    removeAccount: (request, backupConfirmation) => rpc('accounts_remove', { request, backupConfirmation }),
    updateConnection: (request, backupConfirmation) => rpc('accounts_update_connection', { request, backupConfirmation }),
    backups: {
      retention: () => rpc('mail_backup_retention', {}),
      previewRetention: choice => rpc('mail_backup_retention_preview', choice),
      confirmRetention: request => rpc('mail_backup_retention_confirm', request),
      previewCleanup: selection => rpc('mail_backup_cleanup_preview', selection),
      confirmCleanup: decision => rpc('mail_backup_cleanup_confirm', decision),
      batches: (before, id) => rpc('mail_backup_batches', { before, id }),
      restore: request => rpc('mail_backup_restore', request),
      choose: choice => rpc('mail_backup_choose', choice),
      policy: accountId => rpc('mail_backup_policy', { accountId }),
      updatePolicy: update => rpc('mail_backup_update_policy', update),
      updateWindow: update => rpc('mail_backup_update_window', update),
      readingCache: accountId => rpc('mail_backup_reading_cache', { accountId }),
      retry: runId => rpc('mail_backup_retry', { runId }),
      coverage: (selection, offset) => rpc('mail_backup_coverage', { selection, offset }),
      searchRemoved: (query, cursor) => rpc('mail_backup_search_removed', { ...query, cursor }),
      scope: accountId => rpc('mail_backup_scope', { accountId }),
      impact: (accountId, change) => rpc('mail_backup_impact', { accountId, change }),
      preview: selection => rpc('mail_backup_preview', selection),
      start: (requestId, selection) => rpc('mail_backup_start', { requestId, selection }),
      runs: (binding, before) => rpc('mail_backup_runs', { binding, before }),
      run: runId => rpc('mail_backup_run', { runId }),
      cancel: runId => rpc('mail_backup_cancel', { runId }),
      failures: (runId, after) => rpc('mail_backup_failures', { runId, after }),
      sources: () => rpc('mail_backup_sources'),
      library: (query, cursor) => rpc('mail_backup_library', { ...query, cursor }),
      read: (copy, decrypt) => rpc('mail_backup_read', { copy, decrypt }),
      status: requestId => rpc('mail_backup_export_status', { requestId }),
      subscribe: refresh => subscribe('mail-backup', refresh),
      async download(selection) {
        if (selection.kind === 'mbox') {
          const { requestId } = await rpc<{ requestId: string }>('mail_backup_prepare_mbox', selection.query)
          triggerBrowserStreamingDownload('/api/v1/mail-backups/mbox/' + encodeURIComponent(requestId), 'mail.mbox')
          return requestId
        }
        const requestId = randomUuid()
        const { blob, filename } = await requestBinary('/api/v1/mail-backups/download', {
          method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ selection, requestId }),
        })
        triggerBrowserDownload(blob, filename)
        return requestId
      },
    },

    // --- Startup & GET Read Endpoints ---
    getStartupStatus: () => requestJson<StartupStatus>('/api/v1/startup'),
    retryStartup: () => requestJson<StartupStatus>('/api/v1/startup/retry', { method: 'POST', body: '{}' }),
    // Keep GET `/api/v1/accounts` so unmutated reads omit `X-CSRF-Token`.
    listAccounts: () => requestJson<Account[]>('/api/v1/accounts'),

    // --- Provider Help & Web Device-Flow OAuth ---
    async openProviderHelp(providerId) {
      const res = await rpc<{ url: string }>('accounts_open_provider_help', { providerId })
      openSafeExternalTab(res.url)
    },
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
    // --- Local Folders ---
    // Folder management (`createLocalFolder`, `renameLocalFolder`, `deleteLocalFolder`,
    // `saveEmailsToLocal`, `undoLocalImport`) comes from `createCoreRpcMethods` above;
    // the browser host only adds multipart upload and browser-download helpers.
    async importLocalMessages(folderId): Promise<LocalImportReport | null> {
      const files = await pickBrowserFiles({
        accept: '.eml,.mbox,.mboxrd,.mbx',
        multiple: true,
      })
      if (!files) return null
      const form = new FormData()
      for (const file of files) {
        form.append('files', file, file.name)
      }
      return requestJson<LocalImportReport>(
        `/api/v1/folders/${encodeURIComponent(folderId)}/import`,
        { method: 'POST', body: form },
      )
    },
    async exportLocalMessage(emailId): Promise<LocalSaveOutcome> {
      const { blob, filename } = await requestBinary(
        `/api/v1/emails/${encodeURIComponent(emailId)}/export`,
      )
      triggerBrowserDownload(blob, filename === 'download.bin' ? 'mail.eml' : filename)
      return 'saved'
    },
    async exportLocalFolder(folderId): Promise<LocalSaveOutcome> {
      const { blob, filename } = await requestBinary(
        `/api/v1/folders/${encodeURIComponent(folderId)}/export`,
      )
      triggerBrowserDownload(blob, filename === 'download.bin' ? 'folder.mbox' : filename)
      return 'saved'
    },
    async exportFolderMbox(folderId, jobId): Promise<FolderExportOutcome> {
      const outcome = await rpc<FolderExportOutcome>(
        'folders_export_mbox',
        jobId ? { folderId, jobId } : { folderId },
      )
      if (outcome.status === 'ready') {
        triggerBrowserStreamingDownload(
          `/api/v1/folders/${encodeURIComponent(folderId)}/export`,
          outcome.filename || 'folder.mbox',
        )
      }
      return outcome
    },

    // --- Browser Clipboard Verification Code Copy & Attachment Downloads ---
    async copyVerificationCode(emailId, recognitionId): Promise<VerificationCodeCopyOutcome> {
      const status = await rpc<VerificationCodeStatus>('emails_verification_code_status', {
        emailId,
        allowFetch: false,
      })
      if (status.state !== 'ready' || !status.code || status.emailId !== emailId || status.recognitionId !== recognitionId) {
        throw new MailxClientError({ code: 'notFound', message: t('errors:notFound'), field: null })
      }
      await copyTextOrThrow(status.code)
      return rpc<VerificationCodeCopyOutcome>('emails_copy_verification_code', { emailId, recognitionId })
    },
    undoVerificationCodeDelete: (batchId) => rpc<void>('emails_undo_verification_code_delete', { batchId }),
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
      return { status: 'downloaded' }
    },
    async saveAttachment(emailId, attachmentId): Promise<AttachmentSaveOutcome> {
      const { blob, filename } = await requestBinary(
        `/api/v1/emails/${encodeURIComponent(emailId)}/attachments/${encodeURIComponent(attachmentId)}/download`,
      )
      triggerBrowserDownload(blob, filename)
      // As above: the outcome only means the browser accepted the download.
      return { status: 'downloaded' }
    },
    revealSavedAttachment: async () => undefined,

    // --- SSE Resync & Isolated Body Sandbox ---
    onResync: (listener) => sse.subscribe<unknown>(HOST_EVENTS.resync, () => listener()),
    onInboxBodiesCached: (listener) => sse.subscribe<string[]>('mailx://inbox-bodies-cached', listener),
    prepareBody: (emailId, loadRemoteImages = false, translation, moveBatch) =>
      requestJson<{ documentToken: string }>(`/api/v1/emails/${encodeURIComponent(emailId)}/body/prepare`, {
        method: 'POST',
        body: JSON.stringify(moveBatch ? { moveBatch } : { loadRemoteImages, translation }),
      }),
    printEmails: (items) => rpc<{ printToken: string }>('emails_print', { items }),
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

    // --- Document Action Items & Browser Export ---
    listDocumentActions: (emailId, documentToken) =>
      rpc<DocumentActions>('mail_list_document_actions', { emailId, documentToken }),
    onActionItemRequest: (listener) =>
      sse.subscribe<BodyActionItemRequest>(HOST_EVENTS.actionItemRequest, listener),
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
    async copyActionItemText(input: ActionItemExportInput): Promise<'added'> {
      const text = await core.formatActionItemText(input)
      await copyTextOrThrow(text)
      await core.setActionItemStatus(input.emailId, input.itemId, 'added')
      return 'added'
    },
    getActionItemCapabilities: async (): Promise<NativeCalendarCapabilities> => ({
      calendarWrite: false,
      remindersWrite: false,
    }),
    addActionItemNative: async (): Promise<NativeAddOutcome> => 'unsupported',
    openCalendarPrivacySettings: async () => undefined,

    // --- Desktop-Only Shell Settings & Notifications ---
    listSystemFonts: async (): Promise<SystemFont[]> => [],
    pickDownloadDirectory: async () => null,
    clearDownloadDirectory: () => unsupportedInWeb(),
    // `available: false` is the whole answer: a browser cannot register autostart.
    getAutostart: async (): Promise<AutostartSnapshot> => ({ enabled: false, available: false }),
    setAutostart: async (): Promise<AutostartSnapshot> => ({ enabled: false, available: false }),
    getDefaultMailClient: async (): Promise<DefaultMailClientSnapshot> => ({ isDefault: false, available: false, opensSystemSettings: false }),
    setDefaultMailClient: async (): Promise<DefaultMailClientSnapshot> => ({ isDefault: false, available: false, opensSystemSettings: false }),
    getStorageLocation: () => unsupportedInWeb(),
    pickStorageDirectory: async () => null,
    applyStorageLocation: () => unsupportedInWeb(),
    cancelStorageMigration: () => unsupportedInWeb(),
    restoreDefaultStorageLocation: () => unsupportedInWeb(),
    cleanupPreviousStorageLocation: () => unsupportedInWeb(),
    revealStorageDirectory: () => unsupportedInWeb(),
    repairStorageDatabase: () => unsupportedInWeb(),
    onStorageMigration: () => () => undefined,
    onSettingsChanged: async (listener) => sse.subscribe<{ revision: number }>(HOST_EVENTS.settingsChanged, listener),
    async testNotification(): Promise<void> {
      const permission = await requestBrowserNotificationPermission()
      if (permission !== 'granted') {
        throw new MailxClientError({
          code: permission === 'insecure' || permission === 'unsupported' ? 'unsupported' : 'forbidden',
          message: browserNotificationHint(permission),
          field: null,
        })
      }
      const notification = new window.Notification('MailX', {
        body: t('notifications:test'),
        icon: `${import.meta.env.BASE_URL}apple-touch-icon.png`,
        tag: 'mailx-test',
      })
      notification.onclick = () => {
        window.focus()
        notification.close()
      }
    },
    previewSound: () => unsupportedInWeb<void>(),
    onNotificationOpen: (listener: (request: NotificationOpen) => void, onReady?: () => void) => {
      webNotificationOpenListeners.add(listener)
      onReady?.()
      return () => {
        webNotificationOpenListeners.delete(listener)
      }
    },

    // --- Browser Multipart Uploads & Binary Previews ---
    prepareDraftBody: (draftId, expectedRevision) =>
      requestJson<{ documentToken: string }>(`/api/v1/emails/${encodeURIComponent(draftId)}/body/prepare`, {
        method: 'POST',
        body: JSON.stringify({ expectedRevision }),
      }),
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
    addClipboardAttachments: () => unsupportedInWeb<ClipboardFilesAdded | null>(),
    async addAttachmentBytes(draftId, expectedRevision, fileName, bytes): Promise<Draft> {
      const form = new FormData()
      const file = new File([Uint8Array.from(bytes)], fileName || 'attachment')
      form.append('files', file, file.name)
      return requestJson<Draft>(
        `/api/v1/drafts/${encodeURIComponent(draftId)}/attachments?expectedRevision=${expectedRevision}`,
        { method: 'POST', body: form },
      )
    },
    async addInlineImages(draftId, expectedRevision): Promise<{ draft: Draft; inserted: InlineImage[] } | null> {
      const files = await pickBrowserFiles({ accept: 'image/png,image/jpeg,image/gif,image/webp,image/avif,image/bmp,image/x-icon,image/vnd.microsoft.icon', multiple: true })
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
    async saveOpenPgpAttachment(emailId, index): Promise<AttachmentSaveOutcome> {
      const { blob, filename } = await requestBinary(
        `/api/v1/emails/${encodeURIComponent(emailId)}/openpgp/attachments/${encodeURIComponent(String(index))}/download`,
      )
      triggerBrowserDownload(blob, filename)
      return { status: 'downloaded' }
    },
    prepareOpenPgpBody: (emailId) => rpc<{ documentToken: string }>('openpgp_prepare_body', { emailId }),
    async saveOpenPgpSecretKeyBackup(request: ExportOpenPgpSecretKeyRequest): Promise<AttachmentSaveOutcome> {
      // POST, so the passphrase never appears in a URL.
      const { blob, filename } = await requestBinary('/api/v1/openpgp/keys/backup', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(request),
      })
      triggerBrowserDownload(blob, filename)
      return { status: 'downloaded' }
    },
    async addSignatureImages(): Promise<StagedSignatureImage[] | null> {
      const files = await pickBrowserFiles({ accept: 'image/png,image/jpeg,image/gif,image/webp,image/avif,image/bmp,image/x-icon,image/vnd.microsoft.icon', multiple: true })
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
    onFilesDropped: () => () => undefined,

    // --- Web Floating Composer Routing ---
    async openComposer(draftId, fresh = false, scheduledAt = null) {
      session?.throwIfAborted()
      webComposerOpenListeners.forEach((listener) => listener({ draftId, fresh, scheduledAt }))
    },
    async focusComposer() {
      return false
    },
    setInlineComposer(draftId) {
      // Allocate before dispatch so a late heartbeat cannot undo a newer release.
      editorSequence += 1
      return requestJson<void>('/api/v1/rpc/composer_set_inline', {
        method: 'POST',
        body: JSON.stringify({ editorId, sequence: editorSequence, draftId }),
        keepalive: draftId === null,
      })
    },
    async closeComposer() {
      // In-window composers close through Workbench state rather than a native window.
    },
    async cancelComposerClose() {
      // No-op on Web.
    },
    onAppClosing: () => () => undefined,
    onComposerCloseRequested: () => () => undefined,
    onAppCloseCancelled: () => () => undefined,

    // --- Updater (notify only on Web) & External Links ---
    async getUpdateState(): Promise<UpdateSnapshot> {
      const generation = updateGeneration
      const snapshot = await rpc<UpdateSnapshot>('updater_get_state')
      if (generation === updateGeneration) noteUpdateSnapshot(snapshot)
      return snapshot
    },
    acknowledgeUpdateInstalled: async () => undefined,
    async checkForUpdates(): Promise<UpdateSnapshot> {
      // The server RPC answers only when the check finishes; announce the
      // in-progress phase locally so the About page can show it and disable
      // its button, and keep background polls from racing this manual check.
      const generation = ++updateGeneration
      updatePollInFlight = false
      updateManualCheckInFlight = true
      if (updateFollowUpTimer !== null) {
        window.clearTimeout(updateFollowUpTimer)
        updateFollowUpTimer = null
      }
      emitUpdateSnapshot({ canInstall: false, phase: 'checking' })
      try {
        const snapshot = await rpc<UpdateSnapshot>('updater_check')
        if (generation === updateGeneration) emitUpdateSnapshot(snapshot)
        return snapshot
      } catch (error) {
        if (generation === updateGeneration) {
          emitUpdateSnapshot({ canInstall: false, phase: 'failed', stage: 'check', version: null })
        }
        throw error
      } finally {
        if (generation === updateGeneration) updateManualCheckInFlight = false
      }
    },
    downloadUpdate: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    cancelUpdate: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    restartToUpdate: async (): Promise<UpdateSnapshot> => IDLE_UPDATE,
    async openExternalLink(url) {
      openSafeExternalTab(url)
    },
    onUpdateState: (listener) => {
      updateListeners.add(listener)
      startUpdatePolling()
      return () => {
        updateListeners.delete(listener)
        if (updateListeners.size === 0) stopUpdatePolling()
      }
    },

    // --- Remote MCP & Browser Diagnostics ---
    getMcpStatus: () => rpc<McpStatus>('mcp_get_status'),
    setMcpEnabled: (enabled) => rpc<McpStatus>('mcp_set_enabled', { enabled }),
    setMcpAllowTrash: (allowTrash) => rpc<McpStatus>('mcp_set_allow_trash', { allowTrash }),
    setMcpReadHtml: (readHtml) => rpc<McpStatus>('mcp_set_read_html', { readHtml }),
    setMcpMaxConnections: (maxConnections) => rpc<McpStatus>('mcp_set_max_connections', { maxConnections }),
    setMcpExcludedAccounts: (excludedAccounts) => rpc<McpStatus>('mcp_set_excluded_accounts', { excludedAccounts }),
    getMcpActivity: () => rpc<McpActivityEntry[]>('mcp_get_activity'),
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
    diagnoseMcp: () => unsupportedInWeb<McpDiagnostic>(),
    reportUiFailure: () => Promise.resolve(),
    getDiagnosticsOverview: () => unsupportedInWeb<DiagnosticsOverview>(),
    exportDiagnostics: () => unsupportedInWeb<LocalSaveOutcome>(),
    onMcpStatus: (listener) => sse.subscribe<McpStatus>(HOST_EVENTS.mcp, listener),
    async e2eeBackupExport(request): Promise<LocalSaveOutcome> {
      const { blob, filename } = await requestBinary('/api/v1/e2ee/backup/export', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(request),
      })
      triggerBrowserDownload(blob, filename || 'mailx-backup.mailxbak')
      return 'saved'
    },
    async e2eeBackupPick() {
      const files = await pickBrowserFiles({ accept: '.mailxbak,application/octet-stream', multiple: false })
      const file = files?.[0]
      if (!file) return null
      if (file.size > MAX_WEB_BACKUP_BYTES) {
        throw new MailxClientError({ code: 'validation', message: '', field: 'backup' })
      }
      stagedBackups.clear()
      const backupToken = randomUuid()
      stagedBackups.set(backupToken, file)
      return {
        backupToken,
        fileName: file.name || 'backup.mailxbak',
        sizeBytes: file.size,
      }
    },
    async e2eeBackupPreview(request) {
      const file = stagedBackups.get(request.backupToken)
      if (!file) {
        throw new MailxClientError({ code: 'notFound', message: '', field: 'backupToken' })
      }
      const form = new FormData()
      form.append('file', file, file.name || 'backup.mailxbak')
      form.append('request', JSON.stringify({
        ...(request.passphrase !== undefined ? { passphrase: request.passphrase } : {}),
        ...(request.recoveryKey !== undefined ? { recoveryKey: request.recoveryKey } : {}),
      }))
      return requestJson('/api/v1/e2ee/backup/preview', { method: 'POST', body: form })
    },
    async e2eeBackupImport(request) {
      const file = stagedBackups.get(request.backupToken)
      if (!file) {
        throw new MailxClientError({ code: 'notFound', message: '', field: 'backupToken' })
      }
      const form = new FormData()
      form.append('file', file, file.name || 'backup.mailxbak')
      form.append('request', JSON.stringify({
        ...(request.passphrase !== undefined ? { passphrase: request.passphrase } : {}),
        ...(request.recoveryKey !== undefined ? { recoveryKey: request.recoveryKey } : {}),
        ...(request.strategy !== undefined ? { strategy: request.strategy } : {}),
      }))
      const outcome = await requestJson<Awaited<ReturnType<MailxClient['e2eeBackupImport']>>>(
        '/api/v1/e2ee/backup/import',
        { method: 'POST', body: form },
      )
      stagedBackups.delete(request.backupToken)
      return outcome
    },
    // The phrase never leaves the page here: it is already on screen, so the
    // browser writes the same text to a download the user keeps.
    async saveSyncRecoveryKey(text: string): Promise<LocalSaveOutcome> {
      triggerBrowserDownload(new Blob([text], { type: 'text/plain;charset=utf-8' }), RECOVERY_KEY_FILE_NAME)
      return 'saved'
    },
  }
  httpClientSseHubs.set(client, sse)
  return client
}
