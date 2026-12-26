import type { MailxClient } from '@/lib/mailx-client'

/**
 * How long a body document stays reusable after its reader closes. Coming back
 * to a message within this window skips preparing a new document.
 */
export const BODY_TOKEN_GRACE_MS = 30_000
/** A document older than this is never reused; the host keeps one for 30 minutes. */
export const BODY_TOKEN_MAX_AGE_MS = 10 * 60_000
/** Parked documents kept per client; the oldest is released first. */
const MAX_PARKED = 8

type Parked = {
  emailId: string
  token: string
  issuedAt: number
  csrfToken?: string
  hydrateImages?: boolean
  legacyWebviewVersion?: string
  timer: ReturnType<typeof setTimeout>
}

const parkedByClient = new WeakMap<MailxClient, Map<string, Parked>>()

function parkedFor(client: MailxClient) {
  let parked = parkedByClient.get(client)
  if (!parked) {
    parked = new Map()
    parkedByClient.set(client, parked)
  }
  return parked
}

function release(client: MailxClient, entry: Pick<Parked, 'emailId' | 'token' | 'timer'>) {
  clearTimeout(entry.timer)
  void client.releaseBody(entry.emailId, entry.token).catch(() => undefined)
}

/**
 * Identifies one prepared variant of a message: the same message, remote image
 * decision, translation and reader generation. A new generation (an explicit
 * reload, or a body downloaded again) never reuses an older document.
 */
export function bodyTokenKey(emailId: string, allowImages: boolean, translation: string | undefined, generation: string) {
  return JSON.stringify([emailId, allowImages, translation ?? null, generation])
}

/**
 * Takes a fresh document for this variant and its issuing Web session.
 * It belongs to the caller from then on; nobody else can claim it.
 */
export function claimBodyToken(client: MailxClient, key: string, csrfToken?: string): {
  token: string
  issuedAt: number
  hydrateImages?: boolean
  legacyWebviewVersion?: string
} | null {
  const parked = parkedByClient.get(client)
  const entry = parked?.get(key)
  if (!parked || !entry) return null
  parked.delete(key)
  if (entry.csrfToken !== csrfToken || Date.now() - entry.issuedAt >= BODY_TOKEN_MAX_AGE_MS) {
    release(client, entry)
    return null
  }
  clearTimeout(entry.timer)
  return {
    token: entry.token,
    issuedAt: entry.issuedAt,
    ...(entry.hydrateImages ? { hydrateImages: entry.hydrateImages } : {}),
    ...(entry.legacyWebviewVersion ? { legacyWebviewVersion: entry.legacyWebviewVersion } : {}),
  }
}

/**
 * Keeps a document that was shown successfully for a short while instead of
 * releasing it at once. It is released when the grace period ends, when a
 * newer document of the same variant is parked, or when too many are parked.
 */
export function parkBodyToken(
  client: MailxClient,
  key: string,
  emailId: string,
  token: string,
  issuedAt: number,
  meta?: { csrfToken?: string; hydrateImages?: boolean; legacyWebviewVersion?: string },
) {
  const parked = parkedFor(client)
  const previous = parked.get(key)
  if (previous) {
    parked.delete(key)
    if (previous.token === token) clearTimeout(previous.timer)
    else release(client, previous)
  }
  if (Date.now() - issuedAt >= BODY_TOKEN_MAX_AGE_MS) {
    void client.releaseBody(emailId, token).catch(() => undefined)
    return
  }
  const timer = setTimeout(() => {
    const current = parked.get(key)
    if (current?.token !== token) return
    parked.delete(key)
    release(client, current)
  }, BODY_TOKEN_GRACE_MS)
  parked.set(key, {
    emailId,
    token,
    issuedAt,
    csrfToken: meta?.csrfToken,
    ...(meta?.hydrateImages ? { hydrateImages: meta.hydrateImages } : {}),
    ...(meta?.legacyWebviewVersion ? { legacyWebviewVersion: meta.legacyWebviewVersion } : {}),
    timer,
  })
  while (parked.size > MAX_PARKED) {
    const oldestKey = parked.keys().next().value
    if (oldestKey === undefined) break
    const oldest = parked.get(oldestKey)
    parked.delete(oldestKey)
    if (oldest) release(client, oldest)
  }
}

/** Releases the parked document of this variant now, so a retry always prepares afresh. */
export function dropBodyToken(client: MailxClient, key: string) {
  const parked = parkedByClient.get(client)
  const entry = parked?.get(key)
  if (!parked || !entry) return
  parked.delete(key)
  release(client, entry)
}
