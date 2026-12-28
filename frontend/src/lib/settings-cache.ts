import type { QueryClient } from '@tanstack/react-query'
import type { AppSettings, SettingsSnapshot } from '@/generated/accounts'
import { settingsKeys } from './query-client'

type Edit = { section: keyof AppSettings; change?: object }
type State = {
  epoch: number
  committed?: SettingsSnapshot
  edits: Map<symbol, Edit>
  needsBaseline?: boolean
}

/** A pending edit together with the session that started it. */
export type SettingsEdit = { epoch: number; token: symbol }

const states = new WeakMap<QueryClient, State>()
const sessions = new WeakMap<QueryClient, number>()
let sessionCounter = 0

/**
 * The number a write must quote to reach the current session. Requests capture
 * it before they start, so one that resolves after a reset can be rejected.
 */
export function settingsSession(client: QueryClient): number {
  let epoch = sessions.get(client)
  if (epoch === undefined) {
    sessionCounter += 1
    epoch = sessionCounter
    sessions.set(client, epoch)
  }
  return epoch
}

/**
 * Drops the committed snapshot and pending edits. A new session (a different
 * user, or the same user after logout) must never inherit the previous one:
 * revision numbers start over, so a stale snapshot would otherwise win. The
 * session number moves on as well, which rejects a request of the old session
 * that is still in flight and would otherwise write its snapshot back.
 */
export function resetSettingsCache(client: QueryClient): void {
  sessionCounter += 1
  sessions.set(client, sessionCounter)
  states.delete(client)
}

function stateFor(client: QueryClient): State {
  let state = states.get(client)
  if (!state) {
    state = { epoch: settingsSession(client), committed: client.getQueryData(settingsKeys.all), edits: new Map() }
    states.set(client, state)
  }
  return state
}

/** Keep the visible settings and pending edits while the new process establishes its revision. */
export function beginSettingsResync(client: QueryClient): void {
  const state = stateFor(client)
  state.epoch = ++sessionCounter
  sessions.set(client, state.epoch)
  state.needsBaseline = true
  // Even a first read with no data must be replaced on the next invalidation.
  void client.cancelQueries({ queryKey: settingsKeys.all })
}

export function settingsNeedBaseline(client: QueryClient): boolean {
  return states.get(client)?.needsBaseline === true
}

function project(state: State): SettingsSnapshot | undefined {
  if (!state.committed) return undefined
  const settings = { ...state.committed.settings }
  for (const { section, change } of state.edits.values()) {
    if (change) Object.assign(settings, { [section]: { ...settings[section], ...change } })
  }
  return { ...state.committed, settings }
}

function publish(client: QueryClient, state: State): SettingsSnapshot | undefined {
  if (state.epoch !== settingsSession(client)) return undefined
  const snapshot = project(state)
  if (snapshot) client.setQueryData(settingsKeys.all, snapshot)
  return snapshot
}

/** Recheck at TanStack's final cache write, after the query promise settles. */
export function latestSettingsSnapshot(client: QueryClient): SettingsSnapshot | undefined {
  return project(stateFor(client))
}

/**
 * Accept authoritative state before reapplying only edits still awaiting a result.
 * A result requested by a session that has since been reset is dropped, and the
 * current snapshot is returned instead of recreating the query.
 *
 * `epoch` is required: a caller that captured it *before* its request is the
 * only way this can tell an answer from the current session from a late one.
 */
export function acceptSettingsSnapshot(client: QueryClient, snapshot: SettingsSnapshot, epoch: number): SettingsSnapshot {
  if (epoch !== settingsSession(client)) return latestSettingsSnapshot(client) ?? snapshot
  const state = stateFor(client)
  if (state.needsBaseline || !state.committed || snapshot.revision > state.committed.revision) {
    state.committed = snapshot
    state.needsBaseline = false
  }
  return publish(client, state) ?? snapshot
}

export function beginSettingsEdit(client: QueryClient, section: keyof AppSettings, change?: object): SettingsEdit {
  const token = Symbol(section)
  const epoch = settingsSession(client)
  const state = stateFor(client)
  state.edits.set(token, { section, change })
  if (change) publish(client, state)
  return { epoch, token }
}

/** Pending UI edits must never be included in a different save request. */
export function committedSettings(client: QueryClient): AppSettings | undefined {
  const state = stateFor(client)
  return state.needsBaseline ? undefined : state.committed?.settings
}

export async function finishSettingsEdit(
  client: QueryClient, edit: SettingsEdit, snapshot?: SettingsSnapshot, reread?: () => Promise<SettingsSnapshot>,
) {
  const state = states.get(client)
  if (!state?.edits.has(edit.token)) return
  const epoch = state.epoch
  if (snapshot && edit.epoch !== epoch) {
    // A disconnect can span a successful save. A later edit cancels background
    // queries, so keep this confirmation inside the same serialized write.
    snapshot = await reread?.().catch(() => undefined)
    // Even a successful reconnect read may predate this write. Invalidate its
    // baseline on failure, including any reads already in flight before it.
    if (!snapshot && epoch === settingsSession(client)) beginSettingsResync(client)
  }
  state.edits.delete(edit.token)
  if (snapshot && epoch === state.epoch) acceptSettingsSnapshot(client, snapshot, epoch)
  else publish(client, state)
}
