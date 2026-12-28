import { useCallback, useEffect, useRef, useState } from 'react'
import type { AccountBackfillTask } from '@/generated/accounts'
import { transport } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'

export type BackfillUpdate = AccountBackfillTask[] | (() => Promise<AccountBackfillTask[]>)

/** Tracks historical backfill tasks across initial load and live host events. */
export function useBackfillTasks(client: MailxClient) {
  const [tasks, setSnapshot] = useState<AccountBackfillTask[]>([])
  const request = useRef(0)
  const retryTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined)
  // Claim the version before dispatching a request. An event or a newer read
  // supersedes the whole list, including any outstanding control response.
  const advanceVersion = useCallback(() => {
    clearTimeout(retryTimer.current)
    return ++request.current
  }, [])
  const setTasks = useCallback((update: BackfillUpdate) => {
    const ticket = advanceVersion()
    if (Array.isArray(update)) {
      setSnapshot(update)
      return
    }
    const apply = (next: AccountBackfillTask[]) => {
      if (ticket === request.current) setSnapshot(next)
    }
    // A failed command supersedes any earlier recovery. Its outcome may be
    // unknown, so recover the list under this ticket and never replay the command.
    function retrySnapshot(delay: number) {
      if (transport !== 'http' || ticket !== request.current) return
      retryTimer.current = setTimeout(() => {
        if (ticket !== request.current) return
        void client.listBackfillTasks().then(apply, () => retrySnapshot(Math.min(delay * 2, 30_000)))
      }, delay)
    }
    return update().then(apply, (cause) => {
      retrySnapshot(1_000)
      throw cause
    })
  }, [advanceVersion, client])
  useEffect(() => {
    const refresh = () => {
      void setTasks(() => client.listBackfillTasks())?.catch(() => undefined)
    }
    const unlisten = client.onBackfill(setTasks)
    const stopResync = client.onResync(refresh)
    refresh()
    return () => {
      advanceVersion()
      stopResync()
      unlisten()
    }
  }, [advanceVersion, client, setTasks])
  return { tasks, setTasks }
}
