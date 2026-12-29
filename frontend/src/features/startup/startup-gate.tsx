import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useCallback, useContext, useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { ErrorNotice } from '@/components/error-notice'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { toast } from '@/components/ui/toast'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import type { StartupMigrationStatus, StartupStatus } from '@/generated/startup'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import { appLogoUrl, cachedAppearance } from '@/lib/appearance'
import { supports } from '@/lib/host'
import { subscribeWebStartupInterruption } from '@/lib/http-client'
import {
  MailxClientError,
  clientFailure,
  clientFailureCode,
  type ClientFailure,
  type MailxClient,
  type StorageLocationSnapshot,
  type StorageMigrationProgress,
  type StorageTargetInspection,
} from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { formatSize } from '@/features/mail/format'
import { loadMailTree } from '@/features/mail/mail-tree'
import { useExportSync } from '@/features/attachment-export/export-sync'
import { useInstanceSettingsSync } from '@/features/settings/instance-settings'
import { isAccessConfirmation } from '@/features/web-auth/access-confirmation'
import { dismissOidcReturn, oidcBindingReturn } from '@/features/web-auth/oidc-binding'
import { WebInstanceSecurityContext, WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import { WebServerPane } from '@/features/settings/web-server-pane'
import { WebStartupScreen } from './web-startup-screen'

const POLL_INTERVAL_MS = 500

type QueryFailure = ClientFailure

function isActiveStorageMigration(progress: StorageMigrationProgress | null | undefined): progress is StorageMigrationProgress {
  return Boolean(progress && (progress.phase === 'copying' || progress.phase === 'verifying' || progress.phase === 'switching'))
}

export function StartupGate({ client, children, preloadMail = true }: {
  client: MailxClient
  children: React.ReactNode
  preloadMail?: boolean
}) {
  const web = useContext(WebSessionContext) !== null
  const queryClient = useQueryClient()
  const [status, setStatus] = useState<StartupStatus | null>(null)
  const [primedClient, setPrimedClient] = useState<MailxClient | null>(null)
  const [queryFailure, setQueryFailure] = useState<QueryFailure | null>(null)
  const [retrying, setRetrying] = useState(false)
  const restricted = useContext(WebInstanceSecurityContext)?.confirmationOnly
  const [confirmAccess, setConfirmAccess] = useState(() => web && (restricted || isAccessConfirmation()))
  const [showServerSettings, setShowServerSettings] = useState(() => web && !confirmAccess && !!oidcBindingReturn())
  useInstanceSettingsSync(showServerSettings ? status : undefined)
  // The workspace can stay mounted while startup pauses its event stream.
  const settingsOpen = web && !confirmAccess && showServerSettings
  const streamReady = status?.state === 'ready' && !queryFailure
  const settingsSync = !streamReady ? 'startup' : primedClient === client ? 'off' : 'stream'
  useExportSync(client, settingsOpen ? settingsSync : 'off')
  const [storageMigration, setStorageMigration] = useState<StorageMigrationProgress | null>(null)
  const [cancellingMigration, setCancellingMigration] = useState(false)
  const treePrimed = !preloadMail || primedClient === client
  const revisionRef = useRef(-1)
  const generationRef = useRef(0)
  const inFlightRef = useRef(false)

  // Serialize reads and retries. A Web tab can outlive the process that issued
  // the previous revision, so a fresh HTTP snapshot can restart the counter.
  const queryStatus = useCallback(async (retry = false) => {
    if (!client.available || inFlightRef.current) return
    const generation = generationRef.current
    inFlightRef.current = true
    try {
      let next: StartupStatus | undefined
      if (retry) {
        try {
          next = await client.retryStartup()
        } catch {
          // A lost response can follow a successful retry. Check the snapshot once.
          if (generationRef.current !== generation) return
        }
      }
      next ??= await client.getStartupStatus()
      if (generationRef.current !== generation) return
      if (!web && next.revision < revisionRef.current) return
      revisionRef.current = next.revision
      setStatus(next)
      setQueryFailure(null)
    } catch (cause) {
      if (generationRef.current === generation) setQueryFailure(clientFailure(cause))
    } finally {
      if (generationRef.current === generation) {
        inFlightRef.current = false
        if (retry) setRetrying(false)
      }
    }
  }, [client, web])

  useEffect(() => {
    if (confirmAccess || !client.available) return
    void queryStatus()
    return () => {
      generationRef.current += 1
      inFlightRef.current = false
    }
  }, [client, confirmAccess, queryStatus])

  useEffect(() => {
    if (!client.available || queryFailure || status?.state !== 'initializing') return
    const timer = window.setTimeout(() => { void queryStatus() }, POLL_INTERVAL_MS)
    return () => window.clearTimeout(timer)
  }, [client.available, queryFailure, queryStatus, status])

  useEffect(() => {
    if (!web || !treePrimed || status?.state !== 'ready') return
    return subscribeWebStartupInterruption(client, setStatus)
  }, [client, status?.state, treePrimed, web])

  // Another tab may have retried, or the operator may have restarted the server.
  useEffect(() => {
    if (!web || (!queryFailure && status?.state !== 'failed')) return
    const refresh = () => {
      if (document.visibilityState === 'visible') void queryStatus()
    }
    window.addEventListener('focus', refresh)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      window.removeEventListener('focus', refresh)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [web, queryFailure, queryStatus, status?.state])

  // Subscribe to startup storage-migration progress only while initializing on desktop.
  useEffect(() => {
    if (web || !client.available || !supports('storageLocation') || status?.state !== 'initializing') {
      return
    }
    let active = true
    let receivedLiveEvent = false
    const unlisten = client.onStorageMigration((progress) => {
      if (!active) return
      receivedLiveEvent = true
      const next = isActiveStorageMigration(progress) ? progress : null
      setStorageMigration(next)
      if (!next || next.phase !== 'copying') {
        setCancellingMigration(false)
      }
    })
    void client.getStorageLocation().then((info) => {
      if (active && !receivedLiveEvent && isActiveStorageMigration(info.migration)) {
        setStorageMigration(info.migration)
      }
    }).catch(() => undefined)
    return () => {
      active = false
      unlisten()
    }
  }, [client, status?.state, web])

  useEffect(() => {
    if (showServerSettings || !client.available || queryFailure || status?.state !== 'ready' || treePrimed) return
    let cancelled = false
    let recheck: number | undefined
    const primeMail = async () => {
      try {
        await queryClient.fetchQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client) })
      } catch (cause) {
        // The server can restart between the ready snapshot and the first mail request.
        // Leave ordinary mailbox errors to the workbench's own recovery UI.
        if (!cancelled && web && clientFailureCode(cause) === 'coreNotReady') {
          recheck = window.setTimeout(() => { void queryStatus() }, POLL_INTERVAL_MS)
          return
        }
      }
      if (!cancelled) setPrimedClient(client)
    }
    void primeMail()
    return () => {
      cancelled = true
      window.clearTimeout(recheck)
    }
  }, [client, queryClient, queryFailure, queryStatus, showServerSettings, status, treePrimed, web])

  const cancelMigration = useCallback(async () => {
    if (cancellingMigration) return
    setCancellingMigration(true)
    try {
      await client.cancelStorageMigration()
    } catch {
      setCancellingMigration(false)
    }
  }, [cancellingMigration, client])

  const handleAction = () => {
    if (inFlightRef.current) return
    const retry = !queryFailure && status?.state === 'failed' && status.canRetry
    if (retry) setRetrying(true)
    void queryStatus(retry)
  }

  const ready = status?.state === 'ready' && treePrimed && !queryFailure
  if (web) {
    if (confirmAccess) return (
      <main className="app-canvas h-svh overflow-y-auto bg-(--settings-canvas) text-foreground">
        <div className="mx-auto max-w-2xl px-6 py-8">
          <WebServerPane onEnter={() => setConfirmAccess(false)} />
        </div>
      </main>
    )
    // The editor owns unsaved fields and its pending save. Only the session
    // boundary may discard a mounted workbench and its query cache.
    const mounted = primedClient === client
    // A successful retry from another tab must not discard an open settings form.
    const showWorkbench = ready && !showServerSettings
    if (!preloadMail && showWorkbench) return children
    return (
      <>
        {mounted && (
          <div className="contents" inert={!showWorkbench} aria-hidden={!showWorkbench || undefined}>
            {children}
          </div>
        )}
        {!showWorkbench && (
          <WebStartupScreen
            client={client}
            overlay={mounted}
            showSettings={showServerSettings}
            setShowSettings={(open) => {
              if (!open) dismissOidcReturn()
              setShowServerSettings(open)
            }}
            status={status}
            queryFailed={queryFailure !== null}
            retrying={retrying}
            onAction={handleAction}
          />
        )}
      </>
    )
  }
  if (ready) return children
  if (!client.available) return <UnavailableScreen />
  if (queryFailure) return <TransportFailureScreen failure={queryFailure} onRetry={handleAction} />
  if (status?.state === 'failed') {
    return (
      <StartupFailureScreen
        client={client}
        status={status}
        retrying={retrying}
        onRetry={handleAction}
        onRefreshStatus={() => { void queryStatus(false) }}
      />
    )
  }
  return (
    <StartupLoadingScreen
      migration={status?.state === 'initializing' ? status.migration : undefined}
      storageMigration={status?.state === 'initializing' ? storageMigration : null}
      cancellingMigration={status?.state === 'initializing' ? cancellingMigration : false}
      onCancelMigration={() => { void cancelMigration() }}
    />
  )
}

function StartupShell({ children }: { children: React.ReactNode }) {
  return (
    <div className="h-full overflow-auto">
      <Card className="flex min-h-full w-full max-w-none flex-col items-center justify-center rounded-none border-0 bg-transparent p-6 pb-16 shadow-none [&>*]:w-full [&>*]:max-w-md">
        {children}
      </Card>
    </div>
  )
}

const UPGRADE_HINT_DELAY_MS = 3000

function StartupLoadingScreen({
  migration,
  storageMigration,
  cancellingMigration,
  onCancelMigration,
}: {
  migration?: StartupMigrationStatus
  storageMigration?: StorageMigrationProgress | null
  cancellingMigration?: boolean
  onCancelMigration?: () => void
}) {
  useTranslation()
  const showUpgradeHint = useDelayedFlag(migration != null, UPGRADE_HINT_DELAY_MS)
  const total = migration ? Math.max(1, migration.toVersion - migration.fromVersion) : 1
  const current = migration
    ? Math.min(total, Math.max(1, migration.currentVersion - migration.fromVersion))
    : 1

  const percent = storageMigration && storageMigration.totalBytes > 0
    ? Math.min(100, Math.round((storageMigration.copiedBytes / storageMigration.totalBytes) * 100))
    : null

  const storageLabel = storageMigration
    ? storageMigration.phase === 'verifying'
      ? t('common:migratingStorageVerifying')
      : storageMigration.phase === 'switching'
        ? t('common:migratingStorageSwitching')
        : t('common:migratingStorageData')
    : null

  return (
    <div
      className="flex h-full w-full select-none flex-col items-center justify-center pb-10"
      role="status"
      aria-label={t('common:initializingData')}
    >
      <div className="relative flex items-center justify-center">
        <span
          aria-hidden="true"
          className="startup-logo-glow pointer-events-none absolute -inset-6 rounded-full bg-foreground/[0.07] blur-2xl dark:bg-white/[0.12]"
        />
        <img
          src={appLogoUrl(cachedAppearance().appIcon)}
          alt=""
          width={72}
          height={72}
          draggable={false}
          className="startup-logo-breathe relative size-[72px] drop-shadow-md"
        />
      </div>
      {storageMigration && storageLabel ? (
        <div className="mt-6 flex w-full max-w-sm flex-col items-center gap-2 px-6 text-center">
          <p className="text-sm font-medium text-foreground/85">{storageLabel}</p>
          <p className="w-full break-all font-mono text-[11px] text-muted-foreground">
            {storageMigration.targetDir}
          </p>
          {storageMigration.totalBytes > 0 && (
            <>
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full bg-primary transition-[width] duration-200"
                  style={{ width: `${percent ?? 0}%` }}
                />
              </div>
              <p className="text-xs text-muted-foreground tabular-nums">
                {t('common:migratingStorageProgress', {
                  copied: formatSize(storageMigration.copiedBytes),
                  total: formatSize(storageMigration.totalBytes),
                  copiedFiles: storageMigration.copiedFiles,
                  totalFiles: storageMigration.totalFiles,
                })}
              </p>
            </>
          )}
          {storageMigration.phase === 'copying' && onCancelMigration && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="mt-1"
              disabled={cancellingMigration}
              onClick={onCancelMigration}
            >
              {cancellingMigration ? t('common:migratingStorageCancelling') : t('common:migratingStorageCancel')}
            </Button>
          )}
        </div>
      ) : showUpgradeHint && migration ? (
        <div className="mt-6 flex max-w-xs flex-col items-center gap-1 text-center">
          <p className="text-sm font-medium text-foreground/85">
            {t('common:upgradingLocalData', { current, total })}
          </p>
          <p className="text-xs text-muted-foreground">
            {t('common:upgradingLocalDataHint')}
          </p>
        </div>
      ) : null}
    </div>
  )
}

function UnavailableScreen() {
  useTranslation()
  return (
    <StartupShell>
      <CardHeader>
        <CardTitle>{t('common:desktopUnavailable')}</CardTitle>
        <CardDescription>{t('common:desktopOnlyHint')}</CardDescription>
      </CardHeader>
      <CardContent>
        <Alert>
          <AlertTitle>{t('common:openDesktopApp')}</AlertTitle>
          <AlertDescription>{t('common:hostDisconnectedHint')}</AlertDescription>
        </Alert>
      </CardContent>
    </StartupShell>
  )
}

function TransportFailureScreen({ failure, onRetry }: { failure: QueryFailure, onRetry: () => void }) {
  useTranslation()
  return (
    <StartupShell>
      <CardHeader className="text-center">
        <CardTitle>{t('common:startupStatusFailed')}</CardTitle>
        <CardDescription>{t('common:startupStatusMissing')}</CardDescription>
      </CardHeader>
      <CardContent>
        <ErrorNotice layout="centered" message={errorText(failure)} detail={t('common:startupStatusRetryHint')}
          actionLabel={t('common:queryAgain')} onAction={onRetry} />
      </CardContent>
    </StartupShell>
  )
}

const STORAGE_PICK_TARGET_FIELDS = new Set([
  'storageSameDirectory',
  'storageNestedDirectory',
  'storageInsideAppDirectory',
  'storageInsideTempDirectory',
  'storageDirectoryNotEmpty',
  'storageUnwritableDirectory',
  'storageInsufficientSpace',
  'storageInvalidDatabase',
])

function rejectedStoragePath(error: unknown): string {
  const failure: unknown = error instanceof MailxClientError ? error.failure : error
  if (
    failure && typeof failure === 'object'
    && 'field' in failure && typeof failure.field === 'string' && STORAGE_PICK_TARGET_FIELDS.has(failure.field)
    && 'message' in failure && typeof failure.message === 'string' && failure.message.length > 0
  ) {
    return failure.message
  }
  return ''
}

function StartupFailureScreen({
  client,
  status,
  retrying,
  onRetry,
  onRefreshStatus,
}: {
  client: MailxClient
  status: Extract<StartupStatus, { state: 'failed' }>
  retrying: boolean
  onRetry: () => void
  onRefreshStatus: () => void
}) {
  useTranslation()
  const field = status.error.field
  const isPortableBlock = field === 'portableTempDir' || field === 'portableUnwritableDir'
  const isCustomStorageError = field === 'customStorageMissing' || field === 'customStorageCorrupt'
  const isStorageCorrupt = status.error.code === 'storageCorrupt'
  const canQueryStorage = supports('storageLocation')

  const [storageInfo, setStorageInfo] = useState<StorageLocationSnapshot | null>(null)
  const [rescueBusy, setRescueBusy] = useState(false)
  const [repairBusy, setRepairBusy] = useState(false)
  const [rescueError, setRescueError] = useState<unknown>(null)
  const [rescueErrorSource, setRescueErrorSource] = useState<'pick' | 'other'>('other')
  const [picked, setPicked] = useState<StorageTargetInspection | null>(null)
  const [restoreConfirmOpen, setRestoreConfirmOpen] = useState(false)
  const [repairConfirmOpen, setRepairConfirmOpen] = useState(false)
  const repairInFlightRef = useRef(false)

  useEffect(() => {
    if (!canQueryStorage) return
    let active = true
    void client.getStorageLocation().then((info) => {
      if (active) setStorageInfo(info)
    }).catch(() => undefined)
    return () => { active = false }
  }, [canQueryStorage, client, status.revision])

  const canChooseFolder = supports('storageLocation')
    && !isPortableBlock
    && (
      isCustomStorageError
      || Boolean(storageInfo?.canRestoreDefault)
      || (isStorageCorrupt && Boolean(storageInfo?.canChange))
    )
  const canRestoreDefault = supports('storageLocation')
    && !isPortableBlock
    && (isCustomStorageError || Boolean(storageInfo?.canRestoreDefault))
  const canRepairDatabase = supports('storageLocation')
    && isStorageCorrupt
    && !isCustomStorageError
    && !isPortableBlock
  const showStorageRescue = canChooseFolder || canRestoreDefault || canRepairDatabase

  const chooseFolder = async () => {
    if (rescueBusy || repairBusy) return
    setRescueBusy(true)
    setRescueError(null)
    setRescueErrorSource('other')
    try {
      const next = await client.pickStorageDirectory()
      if (next) setPicked(next)
    } catch (cause) {
      setRescueErrorSource('pick')
      setRescueError(cause)
    } finally {
      setRescueBusy(false)
    }
  }

  const confirmSwitch = async () => {
    if (!picked || rescueBusy || repairBusy) return
    setRescueBusy(true)
    setRescueError(null)
    setRescueErrorSource('other')
    try {
      await client.applyStorageLocation(picked.pickToken)
      setPicked(null)
    } catch (cause) {
      setRescueError(cause)
    } finally {
      setRescueBusy(false)
    }
  }

  const confirmRestoreDefault = async () => {
    if (rescueBusy || repairBusy) return
    setRescueBusy(true)
    setRescueError(null)
    setRescueErrorSource('other')
    try {
      await client.restoreDefaultStorageLocation('switchOnly')
      setRestoreConfirmOpen(false)
    } catch (cause) {
      setRescueError(cause)
    } finally {
      setRescueBusy(false)
    }
  }

  const confirmRepairDatabase = async () => {
    if (repairInFlightRef.current || rescueBusy || repairBusy) return
    repairInFlightRef.current = true
    setRepairBusy(true)
    setRescueError(null)
    setRescueErrorSource('other')
    try {
      const report = await client.repairStorageDatabase()
      setRepairConfirmOpen(false)
      if (report.backupDir) {
        if (report.skippedCorruptTables > 0) {
          toast.info(t('common:storageRescueRepairPartialDone', {
            count: report.skippedCorruptTables,
            path: report.backupDir,
          }))
        } else {
          toast.success(t('common:storageRescueRepairDone', {
            path: report.backupDir,
          }))
        }
      }
      onRefreshStatus()
    } catch (cause) {
      setRescueError(cause)
    } finally {
      repairInFlightRef.current = false
      setRepairBusy(false)
    }
  }

  const displayPath = storageInfo?.currentDir
    || (isCustomStorageError || isPortableBlock ? status.error.message : '')
    || ''
  const rejectedPath = rescueErrorSource === 'pick' ? rejectedStoragePath(rescueError) : ''

  return (
    <StartupShell>
      <CardHeader className="text-center">
        <CardTitle>{t('common:notReady')}</CardTitle>
        <CardDescription>{t('common:notReadyDescription')}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <ErrorNotice
          layout="centered"
          message={errorText(status.error)}
          detail={isPortableBlock ? undefined : t('common:initializationRetryHint')}
          actionLabel={isPortableBlock ? undefined : (retrying ? t('common:retrying') : t('common:retryInitialization'))}
          onAction={!isPortableBlock && status.canRetry ? onRetry : undefined}
          actionDisabled={retrying || rescueBusy || repairBusy}
        />

        {(showStorageRescue || isPortableBlock) && displayPath && (
          <div className="rounded-lg bg-muted/60 px-3 py-2 text-center text-xs">
            <p className="text-muted-foreground">{t('common:storageRescuePathLabel')}</p>
            <p className="mt-1 select-text break-all font-mono text-foreground">{displayPath}</p>
          </div>
        )}

        {showStorageRescue && (
          <div className="flex flex-wrap items-center justify-center gap-2">
            {canRepairDatabase && (
              <Button
                type="button"
                size="sm"
                disabled={rescueBusy || repairBusy || retrying}
                onClick={() => { setRescueError(null); setRescueErrorSource('other'); setRepairConfirmOpen(true) }}
              >
                {repairBusy ? t('common:storageRescueRepairing') : t('common:storageRescueRepairAction')}
              </Button>
            )}
            {canChooseFolder && (
              <Button type="button" variant="outline" size="sm" disabled={rescueBusy || repairBusy} onClick={() => void chooseFolder()}>
                {t('common:storageRescueChooseFolder')}
              </Button>
            )}
            {canRestoreDefault && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={rescueBusy || repairBusy}
                onClick={() => { setRescueError(null); setRescueErrorSource('other'); setRestoreConfirmOpen(true) }}
              >
                {t('common:storageRescueRestoreDefault')}
              </Button>
            )}
          </div>
        )}

        {!picked && !restoreConfirmOpen && !repairConfirmOpen && rescueError != null && (
          rescueErrorSource === 'pick' ? (
            <ErrorNotice
              layout="centered"
              message={t('common:storageRescuePickRejectedTitle')}
              detail={rejectedPath ? `${rejectedPath} — ${errorText(rescueError)}` : errorText(rescueError)}
            />
          ) : (
            <ErrorNotice layout="centered" message={errorText(rescueError)} />
          )
        )}

        {picked && (
          <Dialog open onOpenChange={(next) => { if (!next && !rescueBusy) { setPicked(null); setRescueError(null) } }}>
            <DialogContent>
              <DialogHeader>
                <DialogTitle>{t('common:storageRescueSwitchTitle')}</DialogTitle>
                <DialogDescription>
                  {picked.existingDatabase
                    ? t('common:storageRescueSwitchExisting', { path: picked.resolvedDir })
                    : t('common:storageRescueSwitchFresh', { path: picked.resolvedDir })}
                </DialogDescription>
              </DialogHeader>
              {picked.cloudSyncWarning && (
                <Alert>
                  <AlertTitle>{t('common:storageCloudSyncWarningTitle')}</AlertTitle>
                  <AlertDescription>{t('common:storageCloudSyncWarningDescription')}</AlertDescription>
                </Alert>
              )}
              {rescueError != null && <ErrorNotice message={errorText(rescueError)} />}
              <DialogFooter>
                <Button type="button" variant="ghost" disabled={rescueBusy} onClick={() => { setPicked(null); setRescueError(null) }}>
                  {t('common:storageRescueCancel')}
                </Button>
                <Button type="button" disabled={rescueBusy} onClick={() => void confirmSwitch()}>
                  {t('common:storageRescueSwitchConfirm')}
                </Button>
              </DialogFooter>
            </DialogContent>
          </Dialog>
        )}

        {repairConfirmOpen && (
          <Dialog open onOpenChange={(next) => { if (!next && !repairBusy) { setRepairConfirmOpen(false); setRescueError(null) } }}>
            <DialogContent>
              <DialogHeader>
                <DialogTitle>{t('common:storageRescueRepairTitle')}</DialogTitle>
                <DialogDescription>{t('common:storageRescueRepairDescription')}</DialogDescription>
              </DialogHeader>
              {rescueError != null && <ErrorNotice message={errorText(rescueError)} />}
              <DialogFooter>
                <Button type="button" variant="ghost" disabled={repairBusy} onClick={() => { setRepairConfirmOpen(false); setRescueError(null) }}>
                  {t('common:storageRescueCancel')}
                </Button>
                <Button type="button" disabled={repairBusy} onClick={() => void confirmRepairDatabase()}>
                  {repairBusy ? t('common:storageRescueRepairing') : t('common:storageRescueRepairConfirm')}
                </Button>
              </DialogFooter>
            </DialogContent>
          </Dialog>
        )}

        {restoreConfirmOpen && (
          <Dialog open onOpenChange={(next) => { if (!next && !rescueBusy) { setRestoreConfirmOpen(false); setRescueError(null) } }}>
            <DialogContent>
              <DialogHeader>
                <DialogTitle>{t('common:storageRescueRestoreTitle')}</DialogTitle>
                <DialogDescription>
                  {t('common:storageRescueRestoreDescription', { defaultDir: storageInfo?.defaultDir ?? '' })}
                </DialogDescription>
              </DialogHeader>
              {rescueError != null && <ErrorNotice message={errorText(rescueError)} />}
              <DialogFooter>
                <Button type="button" variant="ghost" disabled={rescueBusy} onClick={() => { setRestoreConfirmOpen(false); setRescueError(null) }}>
                  {t('common:storageRescueCancel')}
                </Button>
                <Button type="button" disabled={rescueBusy} onClick={() => void confirmRestoreDefault()}>
                  {t('common:storageRescueRestoreConfirm')}
                </Button>
              </DialogFooter>
            </DialogContent>
          </Dialog>
        )}
      </CardContent>
    </StartupShell>
  )
}
