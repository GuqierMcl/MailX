export const MAX_GOOGLE_CLIENT_JSON_BYTES = 65536
const GOOGLE_CLIENT_ID_PATTERN = /^[A-Za-z0-9_-]+\.apps\.googleusercontent\.com$/i

export type GoogleOAuthClientJsonResult =
  | { ok: true; clientId: string; clientSecret: string }
  | { ok: false; reason: 'webClient' | 'invalidFormat' }

export function isValidGoogleClientId(value: string): boolean {
  const trimmed = value.trim()
  return trimmed.length > 0 && trimmed.length <= 512 && GOOGLE_CLIENT_ID_PATTERN.test(trimmed)
}

export function isValidGoogleClientSecret(value: string): boolean {
  const trimmed = value.trim()
  return trimmed.length > 0 && trimmed.length <= 4096 && !/[\s\p{Cc}]/u.test(trimmed)
}

/**
 * Parses a Google Cloud Console OAuth 2.0 client credentials JSON file
 * (`client_secret_*.json`) strictly in browser memory. Only `"installed"`
 * (Desktop app) clients support arbitrary loopback ports (`http://127.0.0.1:{port}`).
 */
export function parseGoogleOAuthClientJson(raw: string): GoogleOAuthClientJsonResult {
  if (!raw || raw.length > MAX_GOOGLE_CLIENT_JSON_BYTES) {
    return { ok: false, reason: 'invalidFormat' }
  }
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return { ok: false, reason: 'invalidFormat' }
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    return { ok: false, reason: 'invalidFormat' }
  }
  const root = parsed as Record<string, unknown>
  if (root.installed && typeof root.installed === 'object' && !Array.isArray(root.installed)) {
    const installed = root.installed as Record<string, unknown>
    const clientId = typeof installed.client_id === 'string' ? installed.client_id.trim() : ''
    const clientSecret = typeof installed.client_secret === 'string' ? installed.client_secret.trim() : ''
    if (!isValidGoogleClientId(clientId) || !isValidGoogleClientSecret(clientSecret)) {
      return { ok: false, reason: 'invalidFormat' }
    }
    return { ok: true, clientId, clientSecret }
  }
  if (root.web && typeof root.web === 'object' && !Array.isArray(root.web)) {
    return { ok: false, reason: 'webClient' }
  }
  return { ok: false, reason: 'invalidFormat' }
}
