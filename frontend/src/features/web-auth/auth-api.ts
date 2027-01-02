import type { StartupStatus } from '@/generated/startup'
import { setStorageInstance } from '@/lib/instance-storage'
import type { NotificationRequest } from './notification-api'
import type { WebPushRequest } from './web-push-api'

export interface WebOwner {
  email: string
  displayName: string
  totpEnabled: boolean
}

export type WebLoginMethod = 'local' | 'oidc'

export interface WebBrandingMetadata {
  appTitle?: string | null
  brandName?: string | null
  iconUrl?: string | null
  iconDarkUrl?: string | null
  appleTouchIconUrl?: string | null
}

export function resolveWebBrandName(branding?: WebBrandingMetadata | null): string {
  return branding?.brandName?.trim() || 'MailX'
}

export function resolveWebAppTitle(branding?: WebBrandingMetadata | null): string {
  return branding?.appTitle?.trim() || branding?.brandName?.trim() || 'MailX'
}

export interface InstanceAccess {
  publicOrigin: string
  additionalOrigins: string[]
  trustedProxies: string[]
}

export interface PendingAccess {
  id: string
  access: InstanceAccess
  confirmationOrigin: string
  expiresAt: number
  remainingMs: number
  canConfirm: boolean
}

export interface InstanceNetwork {
  allowPrivateOutbound: boolean
  allowedPrivateHosts: string[]
  allowCustomProxies: boolean
}

export interface OidcProvider {
  issuer: string
  clientId: string
  providerName: string
  scopes: string
}

export interface OidcIdentity extends OidcProvider {
  clientSecretSet: boolean
  subject: string
}

export type SecretOp = { action: 'keep' | 'clear' } | { action: 'replace'; value: string }

type McpWithoutSecrets = { mode: 'disabled' } | { mode: 'builtin'; dcrAllowedHosts: string[] | null }
type ExternalMcpMode = { mode: 'external_oidc'; introspectionClientId: string | null }
export type RemoteMcp = McpWithoutSecrets | ExternalMcpMode
export type RemoteMcpInput = McpWithoutSecrets | (ExternalMcpMode & { introspectionSecret: SecretOp })
export type McpUpdate = { command: 'instance_update_mcp'; input: { revision: number; remoteMcp: RemoteMcpInput } }

export type OidcUpdate =
  | { command: 'instance_begin_oidc'; input: { revision: number; config: OidcProvider & { clientSecret: SecretOp }; proof: LocalProof } }
  | { command: 'instance_confirm_oidc' | 'instance_cancel_oidc'; input: { revision: number; id: string } }
  | { command: 'instance_unbind_oidc'; input: { revision: number; proof: LocalProof } }

export interface InstanceSettings extends InstanceNetwork {
  revision: number
  access: InstanceAccess
  pendingAccess: PendingAccess | null
  oidcCallbackUrl: string | null
  oidc: (OidcIdentity & { verified: boolean }) | null
  pendingOidc: (OidcIdentity & { id: string; remainingMs: number }) | null
  updateCheckEnabled: boolean
  version: string
  externalMasterKey: boolean
  bodyOrigin: string
  startup: StartupStatus
  remoteMcp: RemoteMcp
}

export interface AuthSessionResponse {
  branding?: WebBrandingMetadata | null
  authenticated: boolean
  oidcEnabled: boolean
  confirmationOnly?: boolean
  oidcProviderName?: string | null
  setupRequired: boolean
  bodyOrigin?: string
  csrfToken: string | null
  expiresAt: number | null
  owner: WebOwner | null
  instanceId: string | null
  loginMethod: WebLoginMethod | null
}

export interface PreparedTotp {
  prepareToken: string
  totpSecret: string
  otpauthUri: string
}

interface LocalOwnerCredentials {
  email: string
  displayName?: string
  password: string
}

export interface RecoveryCodesResult {
  recoveryCodes: string[]
  recoveryCodesVersion?: string | null
}

export interface LocalSetupResult extends RecoveryCodesResult {
  session: AuthSessionResponse
  recoveryCodesVersion: string | null
}

export interface McpTokenSummary {
  id: string
  name: string
  tokenPrefix: string
  createdAt: number
  lastUsedAt: number | null
  expiresAt: number | null
  revokedAt: number | null
}

export interface CreatedMcpToken {
  token: string
  item: McpTokenSummary
}

export interface McpTokensListResponse {
  endpoint: string
  enabled: boolean
  tokens: McpTokenSummary[]
}

export interface TotpStatusResponse {
  totpEnabled: boolean
  remainingRecoveryCodes: number
  recoveryCodesVersion?: string | null
}

interface ApiEnvelope<T> {
  ok: boolean
  requestId?: string
  data?: T
  error?: {
    code: string
    message: string
    field?: string | null
  }
}

export class WebAuthApiError extends Error {
  readonly code: string
  readonly field: string | null

  constructor(code: string, message: string, field: string | null = null) {
    super(message)
    this.name = 'WebAuthApiError'
    this.code = code
    this.field = field
  }
}

export type SessionCheck = 'refresh' | 'unauthenticated'

export const SESSION_WRITE_TIMEOUT_MS = 5_000

let activeCsrfToken: string | null = null
let activeBodyOrigin: string | null = null
const unauthorizedListeners = new Set<() => void>()
const refreshListeners = new Set<(reason: SessionCheck) => void>()
let sessionWrites = 0
let deferredCheck: SessionCheck | null = null

export function getActiveCsrfToken(): string | null {
  return activeCsrfToken
}

export function setActiveCsrfToken(token: string | null): void {
  activeCsrfToken = token
}

export function getActiveWebBodyOrigin(): string | null {
  return activeBodyOrigin
}

export function setActiveWebBodyOrigin(origin: string | null): void {
  if (!origin) {
    activeBodyOrigin = null
    return
  }
  activeBodyOrigin = origin.replace(/\/+$/, '')
}

export function applySessionMetadata(session: AuthSessionResponse | null): void {
  setStorageInstance(session?.authenticated ? session.instanceId : null)
  setActiveCsrfToken(session?.csrfToken ?? null)
  setActiveWebBodyOrigin(session?.authenticated ? session.bodyOrigin ?? null : null)
}

// A response can arrive after the server replaced the cookie but before the
// response carrying its new CSRF token reaches the gate.
export function deferSessionCheck(reason: SessionCheck = 'refresh'): boolean {
  if (!sessionWrites) return false
  if (deferredCheck !== 'unauthenticated') deferredCheck = reason
  return true
}

export function handleWebSessionError(code: string, requestToken: string | null): boolean {
  if (requestToken !== activeCsrfToken) return false
  if (code === 'csrf_invalid') requestWebSessionRefresh()
  if (code !== 'unauthenticated' || deferSessionCheck(code)) return false
  // A different tab can replace the cookie before this tab learns its new
  // token. Keep the stream alive until the gate confirms session loss.
  if (requestToken && refreshListeners.size) {
    requestWebSessionRefresh(code)
    return false
  }
  notifyWebSessionExpired()
  return true
}

export function notifyWebSessionExpired(): void {
  applySessionMetadata(null)
  unauthorizedListeners.forEach((fn) => fn())
}

function requestWebSessionRefresh(reason: SessionCheck = 'refresh'): void {
  refreshListeners.forEach((fn) => fn(reason))
}

export function subscribeWebSessionRefresh(listener: (reason: SessionCheck) => void): () => void {
  refreshListeners.add(listener)
  return () => { refreshListeners.delete(listener) }
}

export function subscribeWebSessionExpired(listener: () => void): () => void {
  unauthorizedListeners.add(listener)
  return () => {
    unauthorizedListeners.delete(listener)
  }
}

async function fetchEnvelope<T>(path: string, init: RequestInit) {
  let response: Response
  try {
    response = await fetch(path, init)
  } catch {
    throw new WebAuthApiError('transport', 'Network request failed')
  }

  let body: ApiEnvelope<T> | null
  try {
    body = (await response.json()) as ApiEnvelope<T>
  } catch {
    // The browser may already have applied Set-Cookie from a successful write.
    if (response.ok) {
      if (path === '/api/v1/auth/logout') requestWebSessionRefresh('unauthenticated')
      throw new WebAuthApiError('transport', 'Incomplete server response')
    }
    body = null
  }
  return { response, body }
}

// The same deadline covers both headers and the body. A late response must not
// change session state after the caller has moved on to a read-only check.
export async function withNotificationTimeout<T>(caller: AbortSignal | null | undefined,
  run: (signal: AbortSignal) => Promise<T>, timeoutMs = NOTIFICATION_TIMEOUT_MS) {
  if (caller?.aborted) throw new WebAuthApiError('transport', 'Request cancelled')
  const controller = new AbortController()
  const abort = () => controller.abort()
  caller?.addEventListener('abort', abort, { once: true })
  const timeout = window.setTimeout(abort, timeoutMs)
  try {
    const interrupted = new Promise<never>((_, reject) => {
      controller.signal.addEventListener('abort', () => reject(new WebAuthApiError('transport', 'Request interrupted')), { once: true })
    })
    return await Promise.race([run(controller.signal), interrupted])
  } finally {
    window.clearTimeout(timeout)
    caller?.removeEventListener('abort', abort)
  }
}

async function authRequest<T>(path: string, init?: RequestInit, confirmWrite?: (data: T | undefined) => boolean,
  timeoutMs?: number): Promise<T> {
  const requestToken = activeCsrfToken
  const method = (init?.method ?? 'GET').toUpperCase()
  const headers = new Headers(init?.headers)
  if (!headers.has('Accept')) {
    headers.set('Accept', 'application/json')
  }
  if (method !== 'GET' && method !== 'HEAD') {
    if (activeCsrfToken && !headers.has('X-CSRF-Token')) {
      headers.set('X-CSRF-Token', activeCsrfToken)
    }
    if (init?.body && typeof init.body === 'string' && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json')
    }
  }

  const request: RequestInit = { ...init, method, headers, credentials: 'same-origin' }
  const { response, body } = timeoutMs == null ? await fetchEnvelope<T>(path, request)
    : await withNotificationTimeout(request.signal, signal => fetchEnvelope<T>(path, { ...request, signal }), timeoutMs)

  // A gateway can return an error after a write commits. Only an explicit
  // failure or the expected confirmation establishes the outcome.
  if (confirmWrite) {
    const failed = body?.ok === false && typeof body.error?.code === 'string' && body.error.code.length > 0
    const confirmed = response.ok && body?.ok === true && confirmWrite(body.data)
    if (!failed && !confirmed) throw new WebAuthApiError('transport', 'Unconfirmed write')
  }

  if (!response.ok || !body || body.ok === false) {
    const code = body?.error?.code ?? 'request_failed'
    if (requestToken && path !== '/api/v1/auth/session') {
      handleWebSessionError(code, requestToken)
    }
    const message = body?.error?.message ?? `HTTP ${response.status}`
    throw new WebAuthApiError(code, message, body?.error?.field)
  }

  return body.data as T
}

export { authRequest, localCredentials }

export function fetchAuthSession(signal?: AbortSignal): Promise<AuthSessionResponse> {
  return authRequest<AuthSessionResponse>('/api/v1/auth/session', { cache: 'no-store', signal })
}

export type InstanceUpdate =
  | { command: 'instance_update_settings'; input: { revision: number; updateCheckEnabled: boolean } }
  | { command: 'instance_update_network'; input: InstanceNetwork & { revision: number } }
  | { command: 'instance_begin_access'; input: { revision: number; access: InstanceAccess } }
  | { command: 'instance_confirm_access' | 'instance_cancel_access'; input: { revision: number; id: string } }

// Tests also wait for the server to contact the destination. Keep deadlines
// exhaustive for notification RPCs without affecting other instance commands.
const NOTIFICATION_TIMEOUT_MS = 15_000
const NOTIFICATION_TEST_TIMEOUT_MS = 35_000
const notificationTimeouts = new Map(Object.entries({
  instance_list_notification_targets: NOTIFICATION_TIMEOUT_MS,
  instance_save_notification_target: NOTIFICATION_TIMEOUT_MS,
  instance_enable_notification_target: NOTIFICATION_TIMEOUT_MS,
  instance_disable_notification_target: NOTIFICATION_TIMEOUT_MS,
  instance_reconfirm_notification_target: NOTIFICATION_TIMEOUT_MS,
  instance_delete_notification_target: NOTIFICATION_TIMEOUT_MS,
  instance_test_notification_target: NOTIFICATION_TEST_TIMEOUT_MS,
  instance_get_web_push: NOTIFICATION_TIMEOUT_MS,
  instance_prepare_web_push: NOTIFICATION_TIMEOUT_MS,
  instance_register_web_push: NOTIFICATION_TIMEOUT_MS,
  instance_test_web_push: NOTIFICATION_TEST_TIMEOUT_MS,
  instance_revoke_web_push: NOTIFICATION_TIMEOUT_MS,
  instance_set_web_push_verification_mode: NOTIFICATION_TIMEOUT_MS,
  instance_reduce_web_push_verification_mode: NOTIFICATION_TIMEOUT_MS,
  instance_prepare_web_push_copy: NOTIFICATION_TIMEOUT_MS,
  instance_complete_web_push_copy: NOTIFICATION_TIMEOUT_MS,
  instance_ack_web_push_focus: NOTIFICATION_TIMEOUT_MS,
  instance_claim_web_notice: NOTIFICATION_TIMEOUT_MS,
  instance_resolve_web_push_click: NOTIFICATION_TIMEOUT_MS,
} satisfies Record<NotificationRequest['command'] | WebPushRequest['command'], number>))

// These host commands also work while the mail core is unavailable.
export async function instanceRpc<T>(
  csrfToken: string,
  update?: InstanceUpdate | OidcUpdate | McpUpdate | NotificationRequest | WebPushRequest,
  signal?: AbortSignal,
  confirmWrite?: (data: T | undefined) => boolean,
) {
  if (!csrfToken || csrfToken !== activeCsrfToken) throw new WebAuthApiError('csrf_invalid', 'Session changed')
  const command = update?.command ?? 'instance_get_settings'
  const input = update?.input
  const result = await authRequest<T>('/api/v1/rpc/' + command, {
    method: 'POST', cache: 'no-store', redirect: 'error', signal,
    body: JSON.stringify(input && 'proof' in input && input.proof ? { ...input, proof: localCredentials(input.proof) } : input ?? {}),
  }, confirmWrite, notificationTimeouts.get(command))
  if (csrfToken !== activeCsrfToken) throw new WebAuthApiError('csrf_invalid', 'Session changed')
  return result
}

export function requestInstanceSettings(csrfToken: string, update?: InstanceUpdate | McpUpdate, signal?: AbortSignal) {
  return instanceRpc<InstanceSettings>(csrfToken, update, signal)
}

export function oidcUrl(value: string) {
  if (!/^https?:\/\//.test(value) || /[\s\\#]/.test(value)) return null
  try {
    const url = new URL(value)
    const loopback = url.hostname === 'localhost' || url.hostname === '[::1]' || /^127(?:\.\d+){3}$/.test(url.hostname)
    if (url.protocol !== 'https:' && !(url.protocol === 'http:' && loopback)) return null
    if (url.username || url.password) return null
    return url
  } catch {
    return null
  }
}

// Proof, client secrets and the single-use redirect stay out of the query and mutation caches.
export async function requestOidcUpdate(csrfToken: string, update: OidcUpdate, signal: AbortSignal) {
  // Let a completed write reach the instance cache even if the settings page closes.
  if (update.command !== 'instance_begin_oidc') return instanceRpc<InstanceSettings>(csrfToken, update)
  const result = await instanceRpc<{ authorizationUrl: string }>(csrfToken, update, signal)
  const target = oidcUrl(result.authorizationUrl)
  if (!target) throw new WebAuthApiError('oidc_unavailable', 'Invalid authorization endpoint')
  if (!signal.aborted) window.location.assign(target.href)
}

function authPost<T>(path: string, input: object, signal?: AbortSignal): Promise<T> {
  return authRequest<T>(`/api/v1/auth/${path}`, {
    method: 'POST',
    cache: 'no-store',
    signal,
    body: JSON.stringify(input),
  })
}

async function sessionPost<T extends AuthSessionResponse | { session: AuthSessionResponse }>(
  path: string,
  input: object,
): Promise<T> {
  const requestToken = activeCsrfToken
  const controller = new AbortController()
  const timeout = window.setTimeout(() => controller.abort(), SESSION_WRITE_TIMEOUT_MS)
  sessionWrites++
  try {
    const result = await authPost<T>(path, input, controller.signal)
    if (controller.signal.aborted) throw new WebAuthApiError('transport', 'Request timed out')
    // Publish the new token before releasing deferred requests or returning
    // to React. Old responses must never invalidate this session.
    applySessionMetadata('session' in result ? result.session : result)
    deferredCheck = null
    return result
  } catch (error) {
    // The cookie can change even if the response body never reaches this tab.
    if (controller.signal.aborted || (error instanceof WebAuthApiError && error.code === 'transport')) {
      deferredCheck ??= 'refresh'
    }
    throw error
  } finally {
    window.clearTimeout(timeout)
    sessionWrites--
    if (!sessionWrites && deferredCheck) {
      const reason = deferredCheck
      deferredCheck = null
      if (reason === 'unauthenticated') handleWebSessionError(reason, requestToken)
      else requestWebSessionRefresh()
    }
  }
}

// Rust uses Unicode White_Space plus U+FEFF. JS \s already includes U+FEFF.
export function trimLocalPassword(value: string) {
  return value.replace(/^[\s\u0085]+|[\s\u0085]+$/g, '')
}

function localCredentials<T extends LocalProof>(input: T) {
  return { ...input, password: trimLocalPassword(input.password) }
}

export function prepareLocalOwnerSetup(input: LocalOwnerCredentials): Promise<PreparedTotp> {
  return authPost('local/setup/prepare', localCredentials(input))
}

export function completeLocalOwnerSetup(input: {
  prepareToken: string
  totpCode: string
}): Promise<LocalSetupResult> {
  return sessionPost('local/setup/complete', input)
}

export function setupLocalOwner(input: LocalOwnerCredentials): Promise<LocalSetupResult> {
  return sessionPost('local/setup', localCredentials(input))
}

export function loginLocalAccount(input: {
  email: string
  password: string
  rememberMe: boolean
  totpCode?: string
}): Promise<AuthSessionResponse> {
  return sessionPost('local/login', localCredentials(input))
}

export async function logoutWebSession(): Promise<void> {
  await authPost('logout', {})
  applySessionMetadata(null)
}

export function fetchTotpStatus(signal?: AbortSignal): Promise<TotpStatusResponse> {
  return authRequest<TotpStatusResponse>('/api/v1/auth/totp/status', { cache: 'no-store', signal })
}

export function prepareTotpEnable(input: { password: string }): Promise<PreparedTotp> {
  return authPost('totp/enable/prepare', localCredentials(input))
}

export function completeTotpEnable(input: {
  prepareToken: string
  totpCode: string
}): Promise<RecoveryCodesResult & { session: AuthSessionResponse }> {
  return sessionPost('totp/enable/complete', input)
}

export interface LocalProof {
  password: string
  totpCode?: string
}

export function changeLocalPassword(input: LocalProof & { newPassword: string }): Promise<{ session: AuthSessionResponse }> {
  return sessionPost('local/password', { ...localCredentials(input), newPassword: trimLocalPassword(input.newPassword) })
}

type TotpCredentials = Required<LocalProof>

export function disableTotp(input: TotpCredentials): Promise<{ session: AuthSessionResponse }> {
  return sessionPost('totp/disable', localCredentials(input))
}

export function regenerateTotpRecoveryCodes(input: TotpCredentials): Promise<RecoveryCodesResult> {
  return authPost('totp/recovery-codes/regenerate', localCredentials(input))
}

export async function listMcpTokens(): Promise<McpTokensListResponse> {
  return authRequest<McpTokensListResponse>('/api/v1/auth/mcp-tokens')
}

export async function createMcpToken(input: {
  name: string
  ttlDays?: number
}): Promise<CreatedMcpToken> {
  return authRequest<CreatedMcpToken>('/api/v1/auth/mcp-tokens', {
    method: 'POST',
    body: JSON.stringify(input),
  })
}

export async function revokeMcpToken(tokenId: string): Promise<boolean> {
  const res = await authRequest<{ revoked: boolean }>(
    `/api/v1/auth/mcp-tokens/${encodeURIComponent(tokenId)}`,
    { method: 'DELETE' },
  )
  return res.revoked
}

export interface McpOAuthClientSummary {
  clientId: string
  name: string
  redirectUris: string[]
  tokenEndpointAuthMethod: string
  registrationSource: string
  clientSecretPrefix: string | null
  createdAt: number
  lastUsedAt: number | null
  activeTokenCount: number
}

export interface CreatedMcpOAuthClient {
  clientId: string
  clientSecret: string
  item: McpOAuthClientSummary
}

export interface McpOAuthClientsListResponse {
  endpoint: string
  authorizationServerUrl: string
  enabled: boolean
  oauthMode: string
  dcrEnabled: boolean
  clients: McpOAuthClientSummary[]
}

export interface McpOAuthAuthorizeContext {
  consentRevision: string
  clientId: string
  clientName: string
  registrationSource: string
  redirectUri: string
  redirectHost: string
  scope: string
  scopes: string[]
  state: string | null
  codeChallenge: string | null
  codeChallengeMethod: string | null
  resource: string | null
  mcpEnabled: boolean
}

export interface McpOAuthAuthorizeDecisionInput {
  consentRevision: string
  approve: boolean
  enableMcp?: boolean
  clientId: string
  redirectUri: string
  responseType: string
  scope?: string | null
  state?: string | null
  codeChallenge?: string | null
  codeChallengeMethod?: string | null
  resource?: string | null
}

export async function listMcpOAuthClients(): Promise<McpOAuthClientsListResponse> {
  return authRequest<McpOAuthClientsListResponse>('/api/v1/auth/mcp-oauth/clients')
}

export async function createMcpOAuthClient(input: {
  name: string
  redirectUris: string[]
}): Promise<CreatedMcpOAuthClient> {
  return authRequest<CreatedMcpOAuthClient>('/api/v1/auth/mcp-oauth/clients', {
    method: 'POST',
    body: JSON.stringify(input),
  })
}

export async function revokeMcpOAuthClient(clientId: string): Promise<boolean> {
  const res = await authRequest<{ revoked: boolean }>(
    `/api/v1/auth/mcp-oauth/clients/${encodeURIComponent(clientId)}`,
    { method: 'DELETE' },
  )
  return res.revoked
}

export async function fetchMcpOAuthAuthorizeContext(
  search: string,
): Promise<McpOAuthAuthorizeContext> {
  const normalizedQuery =
    search === '' ? '' : search.startsWith('?') ? search : `?${search}`
  return authRequest<McpOAuthAuthorizeContext>(
    `/api/v1/mcp/oauth/authorize-context${normalizedQuery}`,
    { cache: 'no-store', redirect: 'error' },
  )
}

export async function submitMcpOAuthAuthorizeDecision(
  input: McpOAuthAuthorizeDecisionInput,
): Promise<{ redirectTo: string }> {
  return authRequest<{ redirectTo: string }>('/api/v1/mcp/oauth/authorize-decision', {
    method: 'POST',
    cache: 'no-store',
    redirect: 'error',
    body: JSON.stringify(input),
  })
}

export interface BrowserSource {
  browser: string | null
  os: string | null
  deviceType: string | null
  loginIp: string | null
}

export interface BrowserSession extends BrowserSource {
  id: string
  current: boolean
  label: string | null
  loginMethod: WebLoginMethod
  loginAt: number
  lastSeenAt: number
  expiresAt: number
}

export function listSessions(signal: AbortSignal) {
  return authRequest<{ sessions: BrowserSession[]; serverTime: number }>('/api/v1/auth/sessions', { cache: 'no-store', signal })
}

export function renameSession(id: string, label: string, signal: AbortSignal) {
  return authRequest<{ saved: boolean }>('/api/v1/auth/sessions/' + encodeURIComponent(id), {
    method: 'PATCH', body: JSON.stringify({ label }), signal,
  }, data => data?.saved === true)
}

function postRevocation(path: string, proof: LocalProof, signal: AbortSignal) {
  return authRequest<{ revokedCount: number }>('/api/v1/auth/sessions/' + path, {
    method: 'POST', cache: 'no-store', signal, body: JSON.stringify(localCredentials(proof)),
  }, data => !!data && Number.isSafeInteger(data.revokedCount) && data.revokedCount >= 0)
}

export function revokeSession(id: string, proof: LocalProof, signal: AbortSignal) {
  return postRevocation(encodeURIComponent(id) + '/revoke', proof, signal)
}

export function revokeOtherSessions(proof: LocalProof, signal: AbortSignal) {
  return postRevocation('revoke-others', proof, signal)
}

export interface LoginEvent extends Pick<BrowserSource, 'browser' | 'os' | 'loginIp'> {
  id: string
  loginMethod: WebLoginMethod
  at: number
  firstAt: number
  count: number
  kind: 'success' | 'failure' | 'limited' | 'ended'
  reason: string
  label: string | null
}

export interface LoginPage {
  events: LoginEvent[]
  lastLoginAt: number | null
  failedLastWeek: number
  nextCursor: string | null
}

export function loginHistory(query: Record<string, string>, signal: AbortSignal) {
  const search = new URLSearchParams(query)
  return authRequest<LoginPage>('/api/v1/auth/login-history?' + search, { cache: 'no-store', signal })
}

export interface LoginAlert extends Pick<LoginEvent, 'id' | 'at' | 'loginMethod' | 'count' | 'browser' | 'os' | 'loginIp'> {
  claimId: string
}

export function claimLoginAlert(signal: AbortSignal) {
  return authPost<{ alert: LoginAlert | null; retryAfter?: number }>('login-alerts/claim', {}, signal)
}

export function acknowledgeLoginAlert(claimId: string, signal: AbortSignal) {
  return authPost<{ acknowledged: boolean }>('login-alerts/ack', { claimId }, signal)
}
