import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type {
  Folder,
  FolderBackupOutcome,
  FolderExportOutcome,
  FolderTransferProgress,
  OfflineFailureCount,
} from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { randomUuid } from '@/lib/uuid'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { formatSize } from './format'
import { folderLabel } from './mailbox'

export type FolderTransferRequest = {
  kind: 'export' | 'backup'
  folder: Folder
}

function formatSkipReasons(count: number, reasons?: OfflineFailureCount[] | null) {
  if (!reasons || reasons.length === 0) {
    return t('mail:folderTransferSkippedCount', { count })
  }
  const formatted = reasons.map((entry) => {
    const label = entry.code === 'tooLarge'
      ? t('mail:folderOfflineFailureTooLarge')
      : entry.code === 'corrupt'
        ? t('mail:folderOfflineFailureCorrupt')
        : entry.code === 'parse'
          ? t('mail:folderOfflineFailureParse')
          : entry.code === 'protocol'
            ? t('mail:folderOfflineFailureProtocol')
            : entry.code === 'stale'
              ? t('mail:folderOfflineFailureStale')
              : entry.code
    return t('mail:folderOfflineFailureReason', { label, count: entry.count })
  }).join(t('mail:folderOfflineFailureJoiner'))
  return t('mail:folderTransferSkippedWithReasons', { count, reasons: formatted })
}

function phaseLabel(kind: 'export' | 'backup', progress: FolderTransferProgress | null, cancelling: boolean) {
  if (cancelling) return t('mail:folderTransferCancelling')
  if (!progress || progress.phase === 'preparing') return t('mail:folderTransferPreparing')
  if (progress.phase === 'downloading') return t('mail:folderTransferDownloading')
  if (progress.phase === 'writing') {
    return kind === 'export'
      ? t('mail:folderTransferWritingExport')
      : t('mail:folderTransferWritingBackup')
  }
  return ''
}

function progressPercent(done: number, skipped: number, total: number) {
  if (total <= 0) return 0
  return Math.min(100, Math.round(((done + skipped) / total) * 100))
}

/**
 * Progress & cancellation dialog for remote folder `.mbox` export and
 * whole-folder backup into a newly created local folder.
 */
export function FolderTransferDialog({
  client,
  request,
  onClose,
  onFoldersChanged,
  onOpenFolder,
}: {
  client: MailxClient
  request: FolderTransferRequest
  onClose: () => void
  onFoldersChanged?: () => void
  onOpenFolder?: (folder: Folder) => void
}) {
  useTranslation(['mail', 'common'])
  const [attempt, setAttempt] = useState(0)
  const [progress, setProgress] = useState<FolderTransferProgress | null>(null)
  const [exportOutcome, setExportOutcome] = useState<FolderExportOutcome | null>(null)
  const [backupOutcome, setBackupOutcome] = useState<FolderBackupOutcome | null>(null)
  const [error, setError] = useState<unknown>(null)
  const [cancelling, setCancelling] = useState(false)
  const jobIdRef = useRef<string>('')
  const startedRef = useRef<number>(-1)
  const mountedRef = useRef(true)
  const onFoldersChangedRef = useRef(onFoldersChanged)
  const name = folderLabel(request.folder)
  const running = exportOutcome === null && backupOutcome === null && error === null

  useEffect(() => {
    onFoldersChangedRef.current = onFoldersChanged
  }, [onFoldersChanged])

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])

  useEffect(() => client.onFolderTransfer((event) => {
    if (!mountedRef.current || !jobIdRef.current || event.jobId !== jobIdRef.current) return
    setProgress(event)
  }), [client])

  useEffect(() => {
    // React StrictMode re-runs effects in dev; guard each attempt number so we
    // never open duplicate native save dialogs or create two backup folders.
    if (startedRef.current === attempt) return
    startedRef.current = attempt

    const run = async () => {
      const nextJobId = randomUuid()
      jobIdRef.current = nextJobId
      if (request.kind === 'export') {
        const outcome = await client.exportFolderMbox(request.folder.id, nextJobId)
        if (!mountedRef.current) return
        setExportOutcome(outcome)
      } else {
        const outcome = await client.backupFolderToLocal(request.folder.id, nextJobId)
        if (!mountedRef.current) return
        setBackupOutcome(outcome)
        if (outcome.targetFolder) onFoldersChangedRef.current?.()
      }
      setCancelling(false)
    }

    void run().catch((cause) => {
      if (!mountedRef.current) return
      setError(cause)
      setCancelling(false)
      if (request.kind === 'backup' && jobIdRef.current) onFoldersChangedRef.current?.()
    })
  }, [attempt, client, request.folder.id, request.kind])

  const cancel = async () => {
    if (!running || cancelling) return
    setCancelling(true)
    try {
      await client.cancelFolderTransfer(jobIdRef.current)
    } catch {
      // If cancellation fails or the job just finished, let the active call settle.
    }
  }

  const retry = () => {
    jobIdRef.current = ''
    setProgress(null)
    setExportOutcome(null)
    setBackupOutcome(null)
    setError(null)
    setCancelling(false)
    setAttempt((current) => current + 1)
  }

  const title = request.kind === 'export'
    ? t('mail:folderExportTitle', { name })
    : t('mail:folderBackupTitle', { name })

  const activeDone = progress?.done ?? 0
  const activeSkipped = progress?.skipped ?? 0
  const activeTotal = progress?.total ?? request.folder.totalCount
  const percent = progressPercent(activeDone, activeSkipped, activeTotal)

  const summary = (() => {
    if (exportOutcome) {
      if (exportOutcome.status === 'cancelled') {
        return t('mail:folderTransferExportCancelled')
      }
      if (exportOutcome.totalCount === 0 && exportOutcome.exportedCount === 0) {
        return t('mail:folderTransferExportEmpty')
      }
      if (exportOutcome.status === 'ready') {
        return t('mail:folderTransferExportReady', { count: exportOutcome.exportedCount })
      }
      return t('mail:folderTransferExportSaved', {
        count: exportOutcome.exportedCount,
        size: formatSize(exportOutcome.bytesWritten),
      })
    }
    if (backupOutcome) {
      const targetName = backupOutcome.targetFolder?.name ?? name
      if (backupOutcome.status === 'cancelled') {
        return backupOutcome.targetFolder && backupOutcome.backedUpCount > 0
          ? t('mail:folderTransferBackupPartialCancelled', {
            count: backupOutcome.backedUpCount,
            name: targetName,
          })
          : t('mail:folderTransferBackupCancelled')
      }
      if (backupOutcome.totalCount === 0 && backupOutcome.backedUpCount === 0) {
        return t('mail:folderTransferBackupEmpty', { name: targetName })
      }
      return t('mail:folderTransferBackupComplete', {
        count: backupOutcome.backedUpCount,
        name: targetName,
      })
    }
    return ''
  })()

  const skippedCount = exportOutcome?.skippedCount ?? backupOutcome?.skippedCount ?? activeSkipped
  const failureReasons = exportOutcome?.failureReasons ?? backupOutcome?.failureReasons

  return (
    <Dialog open onOpenChange={(next) => { if (!next && !running) onClose() }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 text-sm">
          {running && (
            <div className="flex flex-col gap-2">
              <div className="flex items-center justify-between gap-3">
                <span className="text-muted-foreground">{phaseLabel(request.kind, progress, cancelling)}</span>
                {activeTotal > 0 && (
                  <span className="tabular-nums text-muted-foreground">{percent}%</span>
                )}
              </div>
              <div className="h-1.5 overflow-hidden rounded-full bg-muted" aria-hidden>
                <div
                  className="h-full rounded-full bg-primary transition-[width] duration-150 motion-reduce:transition-none"
                  style={{ width: `${activeTotal > 0 ? percent : 10}%` }}
                />
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground tabular-nums">
                <span>{t('mail:folderTransferProgressCount', { done: activeDone, total: activeTotal })}</span>
                {request.kind === 'export' && (progress?.bytes ?? 0) > 0 && (
                  <span>{formatSize(progress?.bytes ?? 0)}</span>
                )}
              </div>
              {activeSkipped > 0 && (
                <p className="text-xs text-amber-600 dark:text-amber-400">
                  {t('mail:folderTransferSkippedCount', { count: activeSkipped })}
                </p>
              )}
            </div>
          )}
          {!running && !error && (
            <div className="flex flex-col gap-2">
              <p>{summary}</p>
              {skippedCount > 0 && (
                <p className="text-xs text-amber-600 dark:text-amber-400">
                  {formatSkipReasons(skippedCount, failureReasons)}
                </p>
              )}
            </div>
          )}
          {error != null && (
            <ErrorNotice
              message={request.kind === 'export'
                ? t('mail:folderTransferExportFailed')
                : t('mail:folderTransferBackupFailed')}
              detail={errorText(error)}
            />
          )}
        </div>
        <DialogFooter>
          {running ? (
            <Button type="button" variant="outline" onClick={() => void cancel()} disabled={cancelling}>
              {cancelling ? t('mail:folderTransferCancelling') : t('mail:cancel')}
            </Button>
          ) : (
            <>
              {error != null && (
                <Button type="button" variant="outline" onClick={retry}>
                  {t('mail:retry')}
                </Button>
              )}
              {backupOutcome?.targetFolder && (backupOutcome.status === 'complete' || backupOutcome.backedUpCount > 0) && onOpenFolder && (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    const folder = backupOutcome.targetFolder
                    onClose()
                    if (folder) onOpenFolder(folder)
                  }}
                >
                  {t('mail:folderTransferBackupOpenFolder')}
                </Button>
              )}
              <Button type="button" onClick={onClose}>
                {t('common:close')}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
