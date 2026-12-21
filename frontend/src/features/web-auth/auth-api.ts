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
  user: WebAuthUser | null
}

export interface PreparedLocalSetup {
  prepareToken: string
  email: string
  displayName: string
  totpSecret: string
  otpauthUri: string
}

export interface LocalSetupResult {
  session: AuthSessionResponse
  totpSecret: string
  otpauthUri: string
  recoveryCodes: string[]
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

let activeCsrfToken: string | null = null
let activeBodyOrigin: string | null = null
const unauthorizedListeners = new Set<() => void>()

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

export function notifyWebSessionExpired(): void {
  activeCsrfToken = null
  unauthorizedListeners.forEach((fn) => fn())
}

export function subscribeWebSessionExpired(listener: () => void): () => void {
  unauthorizedListeners.add(listener)
  return () => {
    unauthorizedListeners.delete(listener)
  }
}

async function authRequest<T>(path: string, init?: RequestInit): Promise<T> {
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
    const code = body?.error?.code ?? (response.status === 401 ? 'unauthenticated' : 'request_failed')
    const message = body?.error?.message ?? `HTTP ${response.status}`
    throw new WebAuthApiError(code, message)
  }

  return body.data as T
}

export async function fetchAuthSession(): Promise<AuthSessionResponse> {
  const session = await authRequest<AuthSessionResponse>('/api/v1/auth/session')
  applySessionMetadata(session)
  return session
}

export async function prepareLocalAdminSetup(input: {
  setupToken: string
  email: string
  displayName: string
  password: string
}): Promise<PreparedLocalSetup> {
  return authRequest<PreparedLocalSetup>('/api/v1/auth/local/setup/prepare', {
    method: 'POST',
    body: JSON.stringify(input),
  })
}

export async function completeLocalAdminSetup(input: {
  prepareToken: string
  totpCode: string
}): Promise<LocalSetupResult> {
  const result = await authRequest<LocalSetupResult>('/api/v1/auth/local/setup/complete', {
    method: 'POST',
    body: JSON.stringify(input),
  })
  applySessionMetadata(result.session)
  return result
}

export async function setupLocalAdmin(input: {
  setupToken: string
  email: string
  displayName: string
  password: string
}): Promise<LocalSetupResult> {
  const result = await authRequest<LocalSetupResult>('/api/v1/auth/local/setup', {
    method: 'POST',
    body: JSON.stringify(input),
  })
  applySessionMetadata(result.session)
  return result
}

export async function loginLocalAccount(input: {
  email: string
  password: string
  totpCode?: string
}): Promise<AuthSessionResponse> {
  const session = await authRequest<AuthSessionResponse>('/api/v1/auth/local/login', {
    method: 'POST',
    body: JSON.stringify(input),
  })
  applySessionMetadata(session)
  return session
}

export async function logoutWebSession(): Promise<void> {
  await authRequest<{ loggedOut: boolean }>('/api/v1/auth/logout', {
    method: 'POST',
    body: '{}',
  })
  activeCsrfToken = null
}

export async function fetchTotpStatus(): Promise<TotpStatusResponse> {
  return authRequest<TotpStatusResponse>('/api/v1/auth/totp/status')
}

export async function regenerateTotpRecoveryCodes(): Promise<string[]> {
  const res = await authRequest<{ recoveryCodes: string[] }>(
    '/api/v1/auth/totp/recovery-codes/regenerate',
    { method: 'POST', body: '{}' },
  )
  return res.recoveryCodes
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
