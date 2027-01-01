/**
 * Echo bookkeeping for flag edits this window made itself.
 *
 * A flag edit (read / starred) updates every cached list, detail and conversation
 * at once (`patchManyEverywhere`), then the core announces the same committed
 * change back through `mail-state-changed`. Running the full invalidation fan-out
 * for that echo would re-read every loaded list page for nothing, so the edit
 * records its email ids here just before the call and the change handler consumes
 * the echo when it arrives. Records expire quickly, so a refused call or a dropped
 * event can never swallow an unrelated later change.
 */
const ECHO_TTL_MS = 5_000

const pending = new Map<string, number>()

function pruneExpired(now: number): void {
  for (const [id, expiresAt] of pending) {
    if (expiresAt <= now) pending.delete(id)
  }
}

/** Records that this window's flag edit for `emailIds` is about to emit a change. */
export function noteLocalFlagEcho(emailIds: readonly string[]): void {
  if (emailIds.length === 0) return
  const now = Date.now()
  pruneExpired(now)
  const expiresAt = now + ECHO_TTL_MS
  for (const id of emailIds) pending.set(id, expiresAt)
}

/** Drops recorded ids after a refused call, so no echo is expected for them. */
export function forgetLocalFlagEcho(emailIds: readonly string[]): void {
  for (const id of emailIds) pending.delete(id)
}

/**
 * True only when the change is exactly the echo of our own flag edit: every
 * changed message is one this window just changed, and the id list is complete
 * (`changedCount` is never larger than the sampled ids for this check). Consuming
 * the echo forgets those ids, so one recorded edit covers at most one event.
 */
export function takeLocalFlagEcho(emailIds: readonly string[], changedCount: number): boolean {
  if (emailIds.length === 0 || emailIds.length !== changedCount) return false
  const now = Date.now()
  pruneExpired(now)
  for (const id of emailIds) {
    const expiresAt = pending.get(id)
    if (expiresAt === undefined || expiresAt <= now) return false
  }
  for (const id of emailIds) pending.delete(id)
  return true
}

/** Test hook: forget every recorded echo. */
export function resetLocalFlagEchoes(): void {
  pending.clear()
}
