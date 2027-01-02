import { useCallback, useEffect, useMemo, useState } from 'react'
import { Cancel01Icon, HardDriveDownloadIcon, PauseIcon, PlayIcon, RefreshIcon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { useTranslation } from 'react-i18next'
import type {
  Account,
  AccountBackfillTask,
  BackfillControlAction,
  Folder,
  FolderOfflineStatus,
  OfflinePauseReason,
} from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { TitleBarActions } from '@/features/window-chrome/title-bar'
import { errorText } from '@/i18n/errors'
import { transport } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { MoveRecoveryDialog } from './move-recovery-dialog'
import { useMoveHistory } from './move-history'
import { formatSize } from './format'
import type { BackfillUpdate } from './use-backfill-tasks'

const QUIET_SHOW_DELAY_MS = 1500
const RING_RADIUS = 8
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS

type OfflineAccountTask = {
  accountId: string
  phase: 'downloading' | 'paused'
  pauseReason: OfflinePauseReason | null
  done: number
  total: number
  bytes: number
  estimatedBytes: number
  folderCount: number
  singleFolderName: string | null
}

function groupOfflineTasks(
  offlineStatuses: Record<string, FolderOfflineStatus> | undefined,
  foldersById: ReadonlyMap<string, Folder>,
): OfflineAccountTask[] {
  if (!offlineStatuses) return []
  const byAccount = new Map<string, FolderOfflineStatus[]>()
  for (const status of Object.values(offlineStatuses)) {
    if (status.phase !== 'downloading' && status.phase !== 'paused') continue
    const list = byAccount.get(status.accountId)
    if (list) list.push(status)
    else byAccount.set(status.accountId, [status])
  }
  const tasks: OfflineAccountTask[] = []
  for (const [accountId, entries] of byAccount) {
    let done = 0
    let total = 0
    let bytes = 0
    let estimatedBytes = 0
    let downloading = false
    let pauseReason: OfflinePauseReason | null = null
    for (const entry of entries) {
      done += entry.done
      total += entry.total
      bytes += entry.bytes
      estimatedBytes += entry.estimatedBytes
      if (entry.phase === 'downloading') downloading = true
      if (entry.pauseReason && (!pauseReason || (pauseReason === 'syncPaused' && entry.pauseReason !== 'syncPaused'))) {
        pauseReason = entry.pauseReason
      }
    }
    const singleFolderName = entries.length === 1
      ? foldersById.get(entries[0].folderId)?.name ?? null
      : null
    tasks.push({
      accountId,
      phase: downloading ? 'downloading' : 'paused',
      pauseReason,
      done,
      total,
      bytes,
      estimatedBytes,
      folderCount: entries.length,
      singleFolderName,
    })
  }
  return tasks
}

function aggregateProgress(
  tasks: AccountBackfillTask[],
  offlineTasks: OfflineAccountTask[],
): number {
  const ratios: number[] = []
  for (const task of tasks) {
    if (task.total !== null && task.total > 0) {
      ratios.push(Math.min(1, task.fetched / task.total))
    }
  }
  for (const task of offlineTasks) {
    if (task.total > 0) {
      ratios.push(Math.min(1, task.done / task.total))
    }
  }
  if (ratios.length === 0) return 0.25
  const average = ratios.reduce((sum, r) => sum + r, 0) / ratios.length
  return Math.max(0.08, Math.min(1, average))
}

/**
 * Quiet title-bar button for background header backfill and offline message
 * downloads. Hidden when idle, delayed for quick running tasks, and rendered
 * with a static progress ring (never a spinning indicator).
 */
export function SyncTasksButton({
  client,
  accounts,
  folders = [],
  tasks,
  offlineStatuses,
  onTasksChange,
  onOpenOfflineStorage,
}: {
  client: MailxClient
  accounts: Account[]
  folders?: Folder[]
  tasks: AccountBackfillTask[]
  offlineStatuses?: Record<string, FolderOfflineStatus>
  onTasksChange: (update: BackfillUpdate) => void | Promise<void>
  onOpenOfflineStorage?: () => void
}) {
  const { t } = useTranslation('mail')
  const [open, setOpen] = useState(false)
  const [delayElapsed, setDelayElapsed] = useState(false)
  const [busyAccountId, setBusyAccountId] = useState<string | null>(null)
  const [busyOfflineAccountId, setBusyOfflineAccountId] = useState<string | null>(null)
  const [controlError, setControlError] = useState<string | null>(null)

  const foldersById = useMemo(
    () => new Map(folders.map((folder) => [folder.id, folder])),
    [folders],
  )
  const offlineTasks = useMemo(
    () => groupOfflineTasks(offlineStatuses, foldersById),
    [offlineStatuses, foldersById],
  )

  const [historyId, setHistoryId] = useState<string | null>(null)
  const history = useMoveHistory(client, accounts)
  const moves = history.map(({ account, batches }) => ({
    account,
    remaining: batches.reduce((sum, b) => sum + b.executing + b.pending + b.unresolved, 0),
  })).filter((entry) => entry.remaining > 0)
  const selected = history.find((entry) => entry.account.id === historyId)?.account
  const activeCount = tasks.length + offlineTasks.length + moves.length
  const hasFailed = tasks.some((task) => task.phase === 'failed')
  const hasPaused = tasks.some((task) => task.phase === 'paused')
    || offlineTasks.some((task) => task.phase === 'paused')
  const hasUrgent = hasFailed || hasPaused || moves.length > 0

  if (activeCount === 0) {
    if (open) setOpen(false)
    if (delayElapsed) setDelayElapsed(false)
    if (controlError !== null) setControlError(null)
  }

  useEffect(() => {
    if (activeCount === 0 || hasUrgent || open || delayElapsed) return
    const timer = setTimeout(() => {
      setDelayElapsed(true)
    }, QUIET_SHOW_DELAY_MS)
    return () => {
      clearTimeout(timer)
    }
  }, [activeCount, hasUrgent, open, delayElapsed])

  const control = useCallback(async (accountId: string, action: BackfillControlAction) => {
    setControlError(null)
    setBusyAccountId(accountId)
    const request = () => client.controlBackfill(accountId, action)
    try {
      if (transport === 'http') await onTasksChange(request)
      else onTasksChange(await request())
    } catch (error) {
      setControlError(errorText(error))
    } finally {
      setBusyAccountId((current) => (current === accountId ? null : current))
    }
  }, [client, onTasksChange])

  const retryOffline = useCallback(async (accountId: string) => {
    setControlError(null)
    setBusyOfflineAccountId(accountId)
    try {
      await client.retryAccountOffline(accountId)
    } catch (error) {
      setControlError(errorText(error))
    } finally {
      setBusyOfflineAccountId((current) => (current === accountId ? null : current))
    }
  }, [client])

  const visible = activeCount > 0 && (hasUrgent || open || delayElapsed)

  const dot = hasFailed ? 'bg-destructive' : hasPaused ? 'bg-amber-500' : null
  const fraction = aggregateProgress(tasks, offlineTasks)
  const offset = RING_CIRCUMFERENCE * (1 - fraction)
  const accountNames = new Map(accounts.map((account) => [account.id, account.displayName]))

  return (
    <>
    {selected && <MoveRecoveryDialog key={selected.mailboxSourceId} account={selected} client={client} folders={folders} onClose={() => setHistoryId(null)} />}
    <TitleBarActions side="trailing" order={-3} visible={visible}>
      <Popover open={open} onOpenChange={setOpen}>
        <Tooltip>
          <TooltipTrigger
            render={
              <PopoverTrigger
                render={
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t('syncTasks')}
                  />
                }
              />
            }
          >
            <span className="relative flex items-center justify-center">
              <svg viewBox="0 0 20 20" className="size-4" aria-hidden>
                <circle
                  cx={10}
                  cy={10}
                  r={RING_RADIUS}
                  fill="none"
                  strokeWidth={1.75}
                  className="stroke-muted-foreground/25"
                />
                <circle
                  data-testid="sync-tasks-ring-progress"
                  cx={10}
                  cy={10}
                  r={RING_RADIUS}
                  fill="none"
                  strokeWidth={1.75}
                  strokeLinecap="round"
                  strokeDasharray={RING_CIRCUMFERENCE}
                  strokeDashoffset={offset}
                  transform="rotate(-90 10 10)"
                  className="stroke-primary transition-[stroke-dashoffset] duration-300"
                />
                <path
                  d="M10 6.5v5m0 0-2-2m2 2 2-2"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth={1.6}
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              </svg>
              {dot && (
                <span
                  aria-hidden
                  data-testid="sync-tasks-dot"
                  className={`absolute -top-0.5 -right-0.5 size-1.5 rounded-full ring-2 ring-background ${dot}`}
                />
              )}
            </span>
          </TooltipTrigger>
          <TooltipContent side="bottom">{t('syncTasks')}</TooltipContent>
        </Tooltip>
        <PopoverContent align="end" className="w-72 gap-2 p-2.5">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-foreground">{t('syncTasksTitle')}</span>
          </div>
          {controlError && (
            <p role="alert" className="text-[11px] text-destructive">
              {controlError}
            </p>
          )}
          <div className="flex flex-col divide-y divide-border/50">
            {moves.map(({ account, remaining }) => (
              <Button key={account.id} variant="ghost" size="sm" className="justify-start" onClick={() => {
                setOpen(false)
                setHistoryId(account.id)
              }}>
                <span className="truncate">{t('moveTask', { account: account.displayName, remaining })}</span>
              </Button>
            ))}
            {tasks.map((task) => {
              const accountName = accountNames.get(task.accountId) ?? task.accountId
              const title = task.activeFolderName
                ? t('syncTaskFolder', { account: accountName, folder: task.activeFolderName })
                : accountName
              const coveredText = task.targetDate === 'all' && task.coveredSince === 'all'
                ? t('syncTaskCoveredAll')
                : task.coveredSince && task.coveredSince !== 'all'
                  ? t('syncTaskCovered', { date: task.coveredSince })
                  : null
              const progressText = task.total !== null
                ? t('syncTaskProgressCount', { fetched: task.fetched, total: task.total })
                : t('syncTaskProgressUnknown', { fetched: task.fetched })
              const ratio = task.total !== null && task.total > 0
                ? Math.min(100, Math.round((task.fetched / task.total) * 100))
                : null
              const busy = busyAccountId === task.accountId
              const primaryAction: BackfillControlAction = task.phase === 'running' ? 'pause' : 'resume'
              const primaryLabel = task.phase === 'running'
                ? t('syncTaskPause')
                : task.phase === 'failed'
                  ? t('syncTaskRetry')
                  : t('syncTaskResume')
              const primaryIcon = task.phase === 'running'
                ? PauseIcon
                : task.phase === 'failed'
                  ? RefreshIcon
                  : PlayIcon
              return (
                <div key={`backfill:${task.accountId}`} className="flex flex-col gap-1 py-1.5 first:pt-0 last:pb-0">
                  <div className="flex items-center justify-between gap-1.5">
                    <div className="flex min-w-0 flex-1 flex-col">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className="truncate text-xs font-medium text-foreground">{title}</span>
                        {task.phase === 'paused' && (
                          <span className="shrink-0 text-[11px] text-amber-600 dark:text-amber-400">
                            {t('syncTaskPaused')}
                          </span>
                        )}
                        {task.phase === 'failed' && (
                          <span className="shrink-0 text-[11px] text-destructive">
                            {t('syncTaskFailed')}
                          </span>
                        )}
                      </div>
                      <span className="text-[10px] leading-tight text-muted-foreground">
                        {t('syncTaskKindBackfill')}
                      </span>
                    </div>
                    <div className="flex shrink-0 items-center gap-0.5">
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon-sm"
                              aria-label={primaryLabel}
                              disabled={busy}
                              onClick={() => control(task.accountId, primaryAction)}
                            />
                          }
                        >
                          <HugeiconsIcon icon={primaryIcon} className="size-3.5" />
                        </TooltipTrigger>
                        <TooltipContent side="bottom">{primaryLabel}</TooltipContent>
                      </Tooltip>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon-sm"
                              aria-label={t('syncTaskCancel')}
                              disabled={busy}
                              onClick={() => control(task.accountId, 'cancel')}
                            />
                          }
                        >
                          <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
                        </TooltipTrigger>
                        <TooltipContent side="bottom">{t('syncTaskCancel')}</TooltipContent>
                      </Tooltip>
                    </div>
                  </div>
                  {ratio !== null && (
                    <div className="h-1 w-full overflow-hidden rounded-full bg-muted">
                      <div
                        className="h-full rounded-full bg-primary transition-[width] duration-300"
                        style={{ width: `${ratio}%` }}
                      />
                    </div>
                  )}
                  <div className="flex items-center justify-between gap-2 text-[11px] leading-tight text-muted-foreground tabular-nums">
                    <span className="truncate">{progressText}</span>
                    {coveredText && <span className="shrink-0">{coveredText}</span>}
                  </div>
                  {task.phase === 'failed' && task.failure && (
                    <p className="text-[11px] leading-snug text-destructive select-text">{errorText(task.failure)}</p>
                  )}
                </div>
              )
            })}
            {offlineTasks.map((task) => {
              const accountName = accountNames.get(task.accountId) ?? task.accountId
              const title = task.singleFolderName
                ? t('syncTaskFolder', { account: accountName, folder: task.singleFolderName })
                : accountName
              const ratio = task.total > 0
                ? Math.min(100, Math.round((task.done / task.total) * 100))
                : null
              const pauseText = (() => {
                switch (task.pauseReason) {
                  case 'syncPaused': return t('folderOfflinePausedSync')
                  case 'network': return t('folderOfflinePausedNetwork')
                  case 'authentication': return t('folderOfflinePausedAuth')
                  case 'providerPolicy': return t('folderOfflinePausedPolicy')
                  case 'protocol': return t('folderOfflinePausedProtocol')
                  case 'storage': return t('folderOfflinePausedStorage')
                  default: return null
                }
              })()
              const canRetryOffline = task.phase === 'paused' && task.pauseReason !== 'syncPaused'
              const offlineBusy = busyOfflineAccountId === task.accountId
              return (
                <div key={`offline:${task.accountId}`} className="flex flex-col gap-1 py-1.5 first:pt-0 last:pb-0">
                  <div className="flex items-center justify-between gap-1.5">
                    <div className="flex min-w-0 flex-1 flex-col">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <span className="truncate text-xs font-medium text-foreground">{title}</span>
                        {task.phase === 'paused' && (
                          <span className="shrink-0 text-[11px] text-amber-600 dark:text-amber-400">
                            {t('syncTaskPaused')}
                          </span>
                        )}
                      </div>
                      <span className="text-[10px] leading-tight text-muted-foreground">
                        {task.folderCount > 1
                          ? t('syncTaskKindOfflineFolders', { count: task.folderCount })
                          : t('syncTaskKindOffline')}
                      </span>
                    </div>
                    {canRetryOffline && (
                      <div className="flex shrink-0 items-center gap-0.5">
                        <Tooltip>
                          <TooltipTrigger
                            render={
                              <Button
                                type="button"
                                variant="ghost"
                                size="icon-sm"
                                aria-label={t('syncTaskRetry')}
                                disabled={offlineBusy}
                                onClick={() => void retryOffline(task.accountId)}
                              />
                            }
                          >
                            <HugeiconsIcon icon={RefreshIcon} className="size-3.5" />
                          </TooltipTrigger>
                          <TooltipContent side="bottom">{t('syncTaskRetry')}</TooltipContent>
                        </Tooltip>
                      </div>
                    )}
                  </div>
                  {ratio !== null && (
                    <div className="h-1 w-full overflow-hidden rounded-full bg-muted">
                      <div
                        className="h-full rounded-full bg-primary transition-[width] duration-300"
                        style={{ width: `${ratio}%` }}
                      />
                    </div>
                  )}
                  <div className="flex items-center justify-between gap-2 text-[11px] leading-tight text-muted-foreground tabular-nums">
                    <span className="truncate">
                      {t('syncTaskOfflineCount', { done: task.done, total: task.total })}
                    </span>
                    <span className="shrink-0">{formatSize(task.bytes)}</span>
                  </div>
                  {task.phase === 'paused' && pauseText && (
                    <p className="text-[11px] leading-snug text-amber-600 dark:text-amber-400">{pauseText}</p>
                  )}
                </div>
              )
            })}
          </div>
          <div className="flex items-center justify-between gap-2 border-t border-border/50 pt-1.5">
            {tasks.length > 0 ? (
              <p className="min-w-0 flex-1 text-[11px] leading-tight text-muted-foreground">
                {t('syncTaskCancelHint')}
              </p>
            ) : <span />}
            {onOpenOfflineStorage && offlineTasks.length > 0 && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-6 shrink-0 gap-1 px-2 text-[11px]"
                onClick={() => {
                  setOpen(false)
                  onOpenOfflineStorage()
                }}
              >
                <HugeiconsIcon icon={HardDriveDownloadIcon} className="size-3" />
                {t('syncTaskOpenOfflineStorage')}
              </Button>
            )}
          </div>
        </PopoverContent>
      </Popover>
    </TitleBarActions>
    </>
  )
}
