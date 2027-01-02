import { useEffect, useState } from 'react'
import type { FolderOfflineStatus } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'

const emptyStatuses: Record<string, FolderOfflineStatus> = {}

/** Tracks per-folder offline download status across initial load and live events. */
export function useOfflineDownload(client?: MailxClient) {
  const [statuses, setStatuses] = useState<Record<string, FolderOfflineStatus>>({})
  useEffect(() => {
    if (!client || client.backups) return
    let active = true
    let pending: Set<string> | null = null
    const unlisten = client.onOfflineDownload((progress) => {
      if (!active) return
      pending?.add(progress.accountId)
      setStatuses((current) => {
        const next = { ...current }
        for (const [folderId, status] of Object.entries(next)) {
          if (status.accountId === progress.accountId) delete next[folderId]
        }
        for (const folder of progress.folders) next[folder.folderId] = folder
        return next
      })
    })
    const refresh = () => {
      const emittedAccounts = new Set<string>()
      pending = emittedAccounts
      void client.listFolderOfflineStatus().then((snapshot) => {
        if (!active || pending !== emittedAccounts) return
        pending = null
        setStatuses((current) => {
          const next: Record<string, FolderOfflineStatus> = {}
          // Preserve only accounts updated during this read. A missing folder
          // in either the snapshot or a newer live event has been removed.
          for (const folder of snapshot) {
            if (!emittedAccounts.has(folder.accountId)) next[folder.folderId] = folder
          }
          for (const folder of Object.values(current)) {
            if (emittedAccounts.has(folder.accountId)) next[folder.folderId] = folder
          }
          return next
        })
      }, () => { if (pending === emittedAccounts) pending = null })
    }
    const stopResync = client.onResync(refresh)
    refresh()
    return () => {
      active = false
      stopResync()
      unlisten()
    }
  }, [client])
  return client?.backups ? emptyStatuses : statuses
}
