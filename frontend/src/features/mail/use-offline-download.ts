import { useEffect, useState } from 'react'
import type { FolderOfflineStatus } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'

/** Tracks per-folder offline download status across initial load and live events. */
export function useOfflineDownload(client?: MailxClient) {
  const [statuses, setStatuses] = useState<Record<string, FolderOfflineStatus>>({})
  useEffect(() => {
    if (!client) return
    let active = true
    const emittedAccounts = new Set<string>()
    const unlisten = client.onOfflineDownload((progress) => {
      if (!active) return
      emittedAccounts.add(progress.accountId)
      setStatuses((current) => {
        const next = { ...current }
        for (const [folderId, status] of Object.entries(next)) {
          if (status.accountId === progress.accountId) delete next[folderId]
        }
        for (const folder of progress.folders) next[folder.folderId] = folder
        return next
      })
    })
    void client.listFolderOfflineStatus().then((initial) => {
      if (!active) return
      setStatuses((current) => {
        const next: Record<string, FolderOfflineStatus> = {}
        // Accounts that emitted while the snapshot was in flight already have
        // their authoritative live state in `current`; never re-add folders
        // that a live event removed.
        for (const folder of initial) {
          if (!emittedAccounts.has(folder.accountId)) next[folder.folderId] = folder
        }
        for (const [folderId, status] of Object.entries(current)) next[folderId] = status
        return next
      })
    }, () => undefined)
    return () => {
      active = false
      unlisten()
    }
  }, [client])
  return statuses
}
