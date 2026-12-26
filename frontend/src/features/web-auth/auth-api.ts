export interface WebAuthUser {
  id: string
  email: string
  displayName: string
  role: string
  provider: string
  totpEnabled: boolean
}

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

export interface WebInstanceSecurity {
  remoteMcpEnabled: boolean
  mcpOAuthMode: 'disabled' | 'builtin' | 'external_oidc'
  mcpOAuthDcrEnabled: boolean
  mcpOAuthDcrAllowedHosts: string[]
  allowPrivateOutbound: boolean
  allowedPrivateHosts: string[]
  allowCustomProxies: boolean
  branding?: WebBrandingMetadata | null
}

export interface AuthSessionResponse extends WebInstanceSecurity {
  authenticated: boolean
  authMode: string
  oidcEnabled: boolean
  oidcProviderName?: string | null
  localEnabled: boolean
  setupRequired: boolean
  bodyOrigin: string
  csrfToken: string | null
  expiresAt: number | null
  user: WebAuthUser | null
}

export interface PreparedTotp {
  prepareToken: string
  totpSecret: string
  otpauthUri: string
}

export interface PreparedLocalSetup extends PreparedTotp {
  email: string
  displayName: string
}

interface LocalAdminCredentials {
  email: string
  displayName: string
  password: string
}

export interface RecoveryCodesResult {
  recoveryCodes: string[]
  recoveryCodesVersion?: string | null
}

export interface LocalSetupResult extends RecoveryCodesResult {
  session: AuthSessionResponse
  totpSecret: string | null
  otpauthUri: string | null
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

  constructor(code: string, message: string) {
    super(message)
    this.name = 'WebAuthApiError'
    this.code = code
  }
}

export type SessionCheck = 'refresh' | 'unauthenticated'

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
  setActiveCsrfToken(session?.csrfToken ?? null)
  setActiveWebBodyOrigin(session?.bodyOrigin ?? null)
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

async function authRequest<T>(path: string, init?: RequestInit): Promise<T> {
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

  let response: Response
  try {
    response = await fetch(path, {
      ...init,
      method,
      headers,
      credentials: 'same-origin',
    })
  } catch {
    throw new WebAuthApiError('transport', 'Network request failed')
  }

  let body: ApiEnvelope<T> | null
  try {
    body = (await response.json()) as ApiEnvelope<T>
  } catch {
    body = null
  }

  if (!response.ok || !body || body.ok === false) {
    const code = body?.error?.code ?? 'request_failed'
    if (requestToken && path !== '/api/v1/auth/session') {
      handleWebSessionError(code, requestToken)
    }
    const message = body?.error?.message ?? `HTTP ${response.status}`
    throw new WebAuthApiError(code, message)
  }

  return body.data as T
}

export function fetchAuthSession(signal?: AbortSignal): Promise<AuthSessionResponse> {
  return authRequest<AuthSessionResponse>('/api/v1/auth/session', { cache: 'no-store', signal })
}

function authPost<T>(path: string, input: object): Promise<T> {
  return authRequest<T>(`/api/v1/auth/${path}`, {
    method: 'POST',
    body: JSON.stringify(input),
  })
}

async function sessionPost<T extends AuthSessionResponse | { session: AuthSessionResponse }>(
  path: string,
  input: object,
): Promise<T> {
  const requestToken = activeCsrfToken
  sessionWrites++
  try {
    const result = await authPost<T>(path, input)
    // Publish the new token before releasing deferred requests or returning
    // to React. Old responses must never invalidate this session.
    applySessionMetadata('session' in result ? result.session : result)
    deferredCheck = null
    return result
  } finally {
    sessionWrites--
    if (!sessionWrites && deferredCheck) {
      const reason = deferredCheck
      deferredCheck = null
      if (reason === 'unauthenticated') handleWebSessionError(reason, requestToken)
      else requestWebSessionRefresh()
    }
  }
}

export function prepareLocalAdminSetup(input: LocalAdminCredentials): Promise<PreparedLocalSetup> {
  return authPost('local/setup/prepare', input)
}

export function completeLocalAdminSetup(input: {
  prepareToken: string
  totpCode: string
}): Promise<LocalSetupResult> {
  return sessionPost('local/setup/complete', input)
}

export function setupLocalAdmin(input: LocalAdminCredentials & { enableTotp: false }): Promise<LocalSetupResult> {
  return sessionPost('local/setup', input)
}

export function loginLocalAccount(input: {
  email: string
  password: string
  rememberMe: boolean
  totpCode?: string
}): Promise<AuthSessionResponse> {
  return sessionPost('local/login', input)
}

export async function logoutWebSession(): Promise<void> {
  await authPost('logout', {})
  applySessionMetadata(null)
}

export function fetchTotpStatus(signal?: AbortSignal): Promise<TotpStatusResponse> {
  return authRequest<TotpStatusResponse>('/api/v1/auth/totp/status', { cache: 'no-store', signal })
}

export function prepareTotpEnable(input: { password: string }): Promise<PreparedTotp> {
  return authPost('totp/enable/prepare', input)
}

export function completeTotpEnable(input: {
  prepareToken: string
  totpCode: string
}): Promise<RecoveryCodesResult & { session: AuthSessionResponse }> {
  return sessionPost('totp/enable/complete', input)
}

interface TotpCredentials {
  password: string
  totpCode: string
}

export function disableTotp(input: TotpCredentials): Promise<{ session: AuthSessionResponse }> {
  return sessionPost('totp/disable', input)
}

export function regenerateTotpRecoveryCodes(input: TotpCredentials): Promise<RecoveryCodesResult> {
  return authPost('totp/recovery-codes/regenerate', input)
}

export function revokeOtherSessions(input: {
  password: string
  totpCode?: string
}): Promise<{ revokedCount: number }> {
  return authPost('sessions/revoke-others', input)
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
  userEmail: string
  userDisplayName: string
}

export interface McpOAuthAuthorizeDecisionInput {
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
  )
}

export async function submitMcpOAuthAuthorizeDecision(
  input: McpOAuthAuthorizeDecisionInput,
): Promise<{ redirectTo: string }> {
  return authRequest<{ redirectTo: string }>('/api/v1/mcp/oauth/authorize-decision', {
    method: 'POST',
    body: JSON.stringify(input),
  })
}
