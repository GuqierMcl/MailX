import { useCallback, useLayoutEffect, useRef } from 'react'
import type { EmailSummary, SelectedEmail } from '@/generated/accounts'
import { rowMembers } from './use-list-selection'

type Membership = { accountId: string; folderId: string; sentIn?: string; picked: boolean; listed: boolean }
export type CaptureTargets = (ids: string[]) => () => boolean

/** A removed member never regains the identity of a pending confirmation.
 * Unloaded picks from select-all and independent reader targets remain valid. */
export function useMailTargets(scope: string, suspended: boolean, rows: EmailSummary[], picks: SelectedEmail[]) {
  const view = useRef({ scope, suspended, generation: 0, members: new Map<string, Membership>() })
  useLayoutEffect(() => {
    const previous = view.current
    const changed = scope !== previous.scope || suspended !== previous.suspended
    const members = new Map<string, Membership>()
    const selected = new Set(picks.map((item) => item.id))
    const remember = (item: SelectedEmail, listed: boolean, sentIn?: string) => {
      const old = previous.members.get(item.id)
      const picked = selected.has(item.id)
      const same = old && old.accountId === item.accountId && old.folderId === item.folderId
        && old.sentIn === sentIn && old.picked === picked && old.listed === listed
      members.set(item.id, same ? old : { accountId: item.accountId, folderId: item.folderId, listed, picked, sentIn })
    }
    for (const row of rows) {
      if (row.senderGroup || row.categoryGroup) continue
      for (const item of rowMembers(row)) remember(item, true)
      // A collapsed row can additionally delete replies outside the list.
      // Their conversation and position must survive until confirmation.
      for (const item of row.threadGroup?.sentMembers ?? []) remember(item, true, row.threadGroup?.conversationId)
    }
    for (const item of picks) if (!members.has(item.id)) remember(item, false)
    view.current = { scope, suspended, generation: previous.generation + Number(changed), members }
  }, [scope, suspended, rows, picks])
  useLayoutEffect(() => () => { view.current.generation++ }, [])
  return useCallback<CaptureTargets>((ids) => {
    const { generation, members } = view.current
    const targets = ids.map((id) => [id, members.get(id)] as const)
    return () => !view.current.suspended && generation === view.current.generation
      && targets.every(([id, member]) => !member || view.current.members.get(id) === member)
  }, [])
}

/** Cancel through the dialog's usual path so a waiting batch also settles. */
export function useCancelStaleTargets<T>(request: T | null, ids: (request: T) => string[], capture: CaptureTargets | undefined, cancel: () => void) {
  const pending = useRef<{ request: T; valid: () => boolean } | null>(null)
  useLayoutEffect(() => {
    if (!request || !capture) {
      pending.current = null
      return
    }
    if (pending.current?.request !== request) pending.current = { request, valid: capture(ids(request)) }
    if (!pending.current.valid()) cancel()
  })
  // Folder creation may finish after the dialog closed or was replaced.
  return () => !capture || (pending.current?.request === request && pending.current.valid())
}
