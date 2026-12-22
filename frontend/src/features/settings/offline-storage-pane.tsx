import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Delete02Icon, HardDriveDownloadIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { toast } from '@/components/ui/toast'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { formatSize } from '@/features/mail/format'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys, settingsKeys } from '@/lib/query-client'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow } from './settings-layout'

const offlineStorageKey = ['settings', 'offline-storage'] as const

/**
 * Offline cache usage across folders: total and per-folder bytes, plus an
 * explicit "clear all" action. Clearing also turns off keep-offline so nothing
 * is silently downloaded again.
 */
export function OfflineStoragePane({ client }: { client: MailxClient }) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()
  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<unknown>(null)
  const storage = useQuery({
    queryKey: offlineStorageKey,
    queryFn: () => client.getOfflineStorage(),
  })
  const refreshTimer = useRef<number | null>(null)
  useEffect(() => {
    const unlisten = client.onOfflineDownload(() => {
      if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current)
      refreshTimer.current = window.setTimeout(() => {
        refreshTimer.current = null
        void queryClient.invalidateQueries({ queryKey: offlineStorageKey })
      }, 1000)
    })
    return () => {
      unlisten()
      if (refreshTimer.current !== null) window.clearTimeout(refreshTimer.current)
    }
  }, [client, queryClient])

  if (storage.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  }
  if (storage.isError) {
    return (
      <SettingsLoadError
        message={t('settings:offlineStorageReadFailed')}
        error={storage.error}
        onRetry={() => void storage.refetch()}
        disabled={storage.isFetching}
      />
    )
  }
  const data = storage.data
  const hasFolders = data.folders.length > 0

  const clearAll = async (): Promise<boolean> => {
    if (busy) return false
    setBusy(true)
    setProblem(null)
    try {
      const summary = await client.clearAllOfflineCache()
      queryClient.setQueryData(offlineStorageKey, summary)
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: mailKeys.all }),
        queryClient.invalidateQueries({ queryKey: settingsKeys.all, exact: true }),
      ])
      toast.success(t('settings:offlineStorageClearedToast'))
      return true
    } catch (cause) {
      setProblem(cause)
      return false
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingsPage>
      <SettingsGroup title={t('settings:offlineStorageTitle')} description={t('settings:offlineStorageDescription')}>
        <SettingsRow
          label={t('settings:offlineStorageTotal')}
          description={t('settings:offlineStorageMessages', { count: data.totalMessages })}
        >
          <span className="text-sm tabular-nums">{formatSize(data.totalBytes)}</span>
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title={t('settings:offlineStorageFolders')}>
        {!hasFolders ? (
          <p className="py-2 text-sm text-muted-foreground">{t('settings:offlineStorageEmpty')}</p>
        ) : (
          <ul className="flex flex-col gap-1">
            {data.folders.map((folder) => (
              <li key={folder.folderId} className="-mx-2 flex items-center gap-2 rounded-lg px-2 py-2 transition-colors hover:bg-foreground/5">
                <HugeiconsIcon icon={HardDriveDownloadIcon} className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 flex-1 truncate text-sm">
                  {folder.accountName ? `${folder.accountName} · ${folder.folderName}` : folder.folderName}
                </span>
                {folder.keepOffline && (
                  <span className="shrink-0 rounded-full bg-primary/10 px-2 py-0.5 text-[10px] text-primary">
                    {t('settings:offlineStorageKeepBadge')}
                  </span>
                )}
                <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                  {t('settings:offlineStorageFolderSummary', {
                    size: formatSize(folder.bytes),
                    count: folder.messages,
                  })}
                </span>
              </li>
            ))}
          </ul>
        )}
        <div className="flex items-center justify-between gap-3 py-1">
          <p className="text-xs text-muted-foreground">{t('settings:offlineStorageClearAllHint')}</p>
          <Button
            variant="destructive"
            size="sm"
            disabled={!hasFolders || busy}
            onClick={() => { setProblem(null); setConfirming(true) }}
          >
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
            {t('settings:offlineStorageClearAll')}
          </Button>
        </div>
        {problem != null && <ErrorNotice message={t('settings:offlineStorageClearFailed')} detail={errorText(problem)} />}
      </SettingsGroup>

      {confirming && (
        <Dialog open onOpenChange={(next) => { if (!next && !busy) setConfirming(false) }}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{t('settings:offlineStorageClearConfirmTitle')}</DialogTitle>
              <DialogDescription>{t('settings:offlineStorageClearConfirmDescription')}</DialogDescription>
            </DialogHeader>
            {problem != null && <ErrorNotice message={t('settings:offlineStorageClearFailed')} detail={errorText(problem)} />}
            <DialogFooter>
              <Button type="button" variant="ghost" onClick={() => setConfirming(false)} disabled={busy}>{t('mail:cancel')}</Button>
              <Button
                type="button"
                variant="destructive"
                disabled={busy}
                onClick={() => void clearAll().then((cleared) => { if (cleared) setConfirming(false) })}
              >
                {t('settings:offlineStorageClearConfirm')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </SettingsPage>
  )
}
