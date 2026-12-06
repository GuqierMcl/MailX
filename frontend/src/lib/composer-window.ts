/**
 * Composer windows load the same bundle as the main window with
 * `?composer=<draftId>` (see docs/architecture/sending.md section 2). The
 * host fixes the window label to `composer-<draftId>` and only lets that
 * window touch its own draft; this helper just tells the page which role to render.
 */
const DRAFT_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/

export type WindowRole = { kind: 'main' } | { kind: 'composer'; draftId: string; fresh: boolean }

/** The draft id in `?composer=`; `null` for anything but a canonical lowercase UUID. */
export function composerDraftId(search: string): string | null {
  const value = new URLSearchParams(search).get('composer')
  return value !== null && DRAFT_ID.test(value) ? value : null
}

export function windowRole(search: string = globalThis.location?.search ?? ''): WindowRole {
  const draftId = composerDraftId(search)
  // `fresh=1`: the draft was created for this window (写邮件 / 回复 / 转发), not reopened from a list.
  return draftId ? { kind: 'composer', draftId, fresh: new URLSearchParams(search).get('fresh') === '1' } : { kind: 'main' }
}

/** Optional ISO timestamp carried when popping out an inline composer with a pending schedule. */
export function composerScheduledAt(search: string = globalThis.location?.search ?? ''): string | null {
  const value = new URLSearchParams(search).get('scheduledAt')
  if (!value) return null
  const ms = Date.parse(value)
  return Number.isNaN(ms) ? null : new Date(ms).toISOString()
}

/** The query string the host appends to `index.html` for a draft's window. */
export function composerSearch(draftId: string, fresh = false, scheduledAt?: string | null): string {
  const params = new URLSearchParams({ composer: draftId })
  if (fresh) params.set('fresh', '1')
  if (scheduledAt) params.set('scheduledAt', scheduledAt)
  return `?${params}`
}
