import { supports } from '@/lib/host'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { Folder, FolderOfflineEstimate } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { formatSize } from './format'
import { folderLabel } from './mailbox'

/**
 * Confirmation before saving a folder offline or starting a one-shot offline
 * download: shows the estimate from already-synced headers and remaining disk
 * space, and points to the existing backfill entry when history is incomplete.
 */
export function FolderOfflineDownloadDialog({
  mode,
  folder,
  estimate,
  onLoadOlder,
  onClose,
  onConfirm,
}: {
  mode: 'keepOffline' | 'download'
  folder: Folder
  estimate: FolderOfflineEstimate
  onLoadOlder?: () => Promise<void>
  onClose: () => void
  onConfirm: () => Promise<void>
}) {
  useTranslation(['mail', 'common'])
  const [busy, setBusy] = useState(false)
  const [loadingOlder, setLoadingOlder] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const name = folderLabel(folder)

  const confirm = async () => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onConfirm()
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  const loadOlder = async () => {
    if (!onLoadOlder || loadingOlder) return
    setLoadingOlder(true)
    setError(null)
    try {
      await onLoadOlder()
    } catch (cause) {
      setError(cause)
    } finally {
      setLoadingOlder(false)
    }
  }

  const unknown = estimate.unknownSizeRequests ?? 0
  const requests = estimate.networkRequests
  const downloadSize = requests === 0
    ? t(estimate.failed > 0 ? 'mail:folderOfflineCannotFetch' : 'mail:folderOfflineNoDownload')
    : unknown > 0 && unknown === requests
      ? t('mail:folderOfflineUnknown')
      : unknown > 0
        ? t('mail:folderOfflineMixed', { size: formatSize(estimate.estimatedBytes), count: unknown })
        : formatSize(estimate.estimatedBytes)
  const progress = estimate.total > 0 ? Math.round((estimate.ready / estimate.total) * 100) : 0

  return (
    <Dialog open onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {mode === 'keepOffline'
              ? t('mail:folderOfflineEnableTitle', { name })
              : t('mail:folderOfflineDownloadTitle', { name })}
          </DialogTitle>
          <DialogDescription>
            {mode === 'keepOffline'
              ? t('mail:folderOfflineEnableDescription')
              : t('mail:folderOfflineDownloadDescription')}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3 text-sm">
          <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1.5 rounded-lg bg-muted/50 px-3 py-2.5">
            <dt className="text-muted-foreground">{t('mail:folderOfflineKnownCount')}</dt>
            <dd className="text-right tabular-nums">{t('mail:folderOfflineCount', { count: estimate.total })}</dd>
            <dt className="text-muted-foreground">{t('mail:folderOfflineReadyCount')}</dt>
            <dd className="text-right tabular-nums">{t('mail:folderOfflineCount', { count: estimate.ready })}</dd>
            <dt className="text-muted-foreground">{t('mail:folderOfflinePendingCount')}</dt>
            <dd className="text-right tabular-nums">{t('mail:folderOfflineCount', { count: estimate.pending })}</dd>
            {estimate.failed > 0 && (
              <>
                <dt className="text-muted-foreground">{t('mail:folderOfflineFailedCount')}</dt>
                <dd className="text-right tabular-nums">{t('mail:folderOfflineCount', { count: estimate.failed })}</dd>
              </>
            )}
            {requests !== undefined && requests > 0 && (
              <>
                <dt className="text-muted-foreground">{t('mail:folderOfflineRequests')}</dt>
                <dd className="text-right tabular-nums">{t('mail:folderOfflineRequestCount', { messages: estimate.fetchPositions, count: requests })}</dd>
              </>
            )}
            <dt className="text-muted-foreground">{t('mail:folderOfflineEstimatedSize')}</dt>
            <dd className="text-right tabular-nums">{downloadSize}</dd>
            {estimate.diskFreeBytes !== null && (
              <>
                <dt className="text-muted-foreground">{t('mail:folderOfflineDiskFree')}</dt>
                <dd className="text-right tabular-nums">{formatSize(estimate.diskFreeBytes)}</dd>
              </>
            )}
            {estimate.total > 0 && (
              <>
                <dt className="text-muted-foreground">{t('mail:folderOfflineCurrentProgress')}</dt>
                <dd className="text-right tabular-nums">{progress}%</dd>
              </>
            )}
          </dl>
          {!estimate.historyComplete && (
            <div className="flex flex-col items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2.5 text-xs">
              <p>{t('mail:folderOfflineHistoryIncomplete')}</p>
              {onLoadOlder && (
                <Button type="button" variant="outline" size="sm" disabled={loadingOlder || busy} onClick={() => void loadOlder()}>
                  {loadingOlder ? t('mail:syncingFolders') : t('mail:folderOfflineLoadOlder')}
                </Button>
              )}
            </div>
          )}
          {error != null && <ErrorNotice message={t('mail:folderOperationFailed')} detail={errorText(error)} />}
        </div>
        <DialogFooter>
          <Button type="button" variant="ghost" onClick={onClose} disabled={busy}>{t('mail:cancel')}</Button>
          <Button type="button" onClick={() => void confirm()} disabled={busy || loadingOlder}>
            {mode === 'keepOffline' ? t('mail:folderOfflineEnableConfirm') : t('mail:folderOfflineDownloadConfirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** Confirms deleting pinned offline bodies for one folder. */
export function ClearFolderOfflineDialog({
  folder,
  globalOfflineActive = false,
  onClose,
  onConfirm,
}: {
  folder: Folder
  globalOfflineActive?: boolean
  onClose: () => void
  onConfirm: () => Promise<void>
}) {
  useTranslation(['mail', 'common'])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<unknown>(null)
  const name = folderLabel(folder)

  const confirm = async () => {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await onConfirm()
      onClose()
    } catch (cause) {
      setError(cause)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog open onOpenChange={(next) => { if (!next && !busy) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t('mail:folderOfflineClearTitle', { name })}</DialogTitle>
          <DialogDescription>
            {supports('mailBackups') ? t('mail:backup.clearFolderHint') : globalOfflineActive
              ? t('mail:folderOfflineClearDescriptionWithGlobal')
              : t('mail:folderOfflineClearDescription')}
            {' '}{t('mail:movePinsKept')}
          </DialogDescription>
        </DialogHeader>
        {error != null && <ErrorNotice message={t('mail:folderOperationFailed')} detail={errorText(error)} />}
        <DialogFooter>
          <Button type="button" variant="ghost" onClick={onClose} disabled={busy}>{t('mail:cancel')}</Button>
          <Button type="button" variant="destructive" onClick={() => void confirm()} disabled={busy}>
            {t('mail:folderOfflineClearConfirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
