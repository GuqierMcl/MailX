import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { ErrorNotice } from '@/components/error-notice'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import type { StartupMigrationStatus, StartupStatus } from '@/generated/startup'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import { appLogoUrl, cachedAppearance } from '@/lib/appearance'
import { supports } from '@/lib/host'
import {
  clientFailure,
  type ClientFailure,
  type MailxClient,
  type StorageLocationSnapshot,
  type StorageMigrationProgress,
  type StorageTargetInspection,
} from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { formatSize } from '@/features/mail/format'
import { loadMailTree } from '@/features/mail/mail-tree'
import { Workbench } from '@/features/mail/workbench'
import { WebSignOutButton } from '@/features/web-auth/web-account-security'

const POLL_INTERVAL_MS = 500

type QueryFailure = ClientFailure

function isActiveStorageMigration(progress: StorageMigrationProgress | null | undefined): progress is StorageMigrationProgress {
  return Boolean(progress && (progress.phase === 'copying' || progress.phase === 'verifying' || progress.phase === 'switching'))
}

export function StartupGate({ client, children }: { client: MailxClient; children?: React.ReactNode }) {
  const queryClient = useQueryClient()
  const [status, setStatus] = useState<StartupStatus | null>(null)
  const [primedClient, setPrimedClient] = useState<MailxClient | null>(null)
  const [queryFailure, setQueryFailure] = useState<QueryFailure | null>(null)
  const [retrying, setRetrying] = useState(false)
  const [storageMigration, setStorageMigration] = useState<StorageMigrationProgress | null>(null)
  const [cancellingMigration, setCancellingMigration] = useState(false)
  const treePrimed = primedClient === client
  const revisionRef = useRef(-1)
  const generationRef = useRef(0)
  const requestSerialRef = useRef(0)
  const inFlightRef = useRef(false)
  const mountedRef = useRef(false)

  const acceptStatus = useCallback((next: StartupStatus) => {
    if (next.revision < revisionRef.current) return false
    revisionRef.current = next.revision
    setStatus(next)
    setQueryFailure(null)
    return true
  }, [])

  const queryStatus = useCallback(async () => {
    if (!client.available || !mountedRef.current || inFlightRef.current) return
    const generation = generationRef.current
    const serial = ++requestSerialRef.current
    inFlightRef.current = true
    try {
      const next = await client.getStartupStatus()
      if (generationRef.current !== generation || !mountedRef.current) return
      acceptStatus(next)
    } catch (cause) {
      if (generationRef.current === generation && mountedRef.current) {
        setQueryFailure(clientFailure(cause))
      }
    } finally {
      if (generationRef.current === generation && requestSerialRef.current === serial) {
        inFlightRef.current = false
      }
    }
  }, [acceptStatus, client])

  useEffect(() => {
    if (!client.available) return
    mountedRef.current = true
    generationRef.current += 1
    void queryStatus()
    return () => {
      mountedRef.current = false
      generationRef.current += 1
      requestSerialRef.current += 1
      inFlightRef.current = false
    }
  }, [client, queryStatus])

  useEffect(() => {
    if (!client.available || queryFailure || status?.state !== 'initializing') return
    const timer = window.setTimeout(() => { void queryStatus() }, POLL_INTERVAL_MS)
    return () => window.clearTimeout(timer)
  }, [client.available, queryFailure, queryStatus, status])

  // Subscribe to startup storage-migration progress only while initializing on desktop.
  useEffect(() => {
    if (!client.available || !supports('storageLocation') || status?.state !== 'initializing') {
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
  }, [client, status?.state])

  useEffect(() => {
    if (!client.available || status?.state !== 'ready' || treePrimed) return
    let cancelled = false
    void queryClient
      .fetchQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client) })
      .catch(() => undefined)
      .finally(() => {
        if (!cancelled) setPrimedClient(client)
      })
    return () => {
      cancelled = true
    }
  }, [client, queryClient, status?.state, treePrimed])

  const retryStartup = useCallback(async () => {
    if (retrying || status?.state !== 'failed' || !status.canRetry) return
    setRetrying(true)
    setQueryFailure(null)
    try {
      const next = await client.retryStartup()
      acceptStatus(next)
    } catch {
      // A lost retry response does not prove that a retry failed. Read the
      // authoritative snapshot before offering another retry.
      await queryStatus()
    } finally {
      setRetrying(false)
    }
  }, [acceptStatus, client, queryStatus, retrying, status])

  const cancelMigration = useCallback(async () => {
    if (cancellingMigration) return
    setCancellingMigration(true)
    try {
      await client.cancelStorageMigration()
    } catch {
      setCancellingMigration(false)
    }
  }, [cancellingMigration, client])

  if (!client.available) return <UnavailableScreen />
  if (queryFailure) return <TransportFailureScreen failure={queryFailure} onRetry={() => { void queryStatus() }} />
  if (status?.state === 'ready' && treePrimed) return <><Workbench client={client} />{children}</>
  if (status?.state === 'failed') {
    return (
      <StartupFailureScreen
        client={client}
        status={status}
        retrying={retrying}
        onRetry={() => { void retryStartup() }}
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
        <div className="flex justify-center empty:hidden">
          <WebSignOutButton />
        </div>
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

function StartupFailureScreen({
  client,
  status,
  retrying,
  onRetry,
}: {
  client: MailxClient
  status: Extract<StartupStatus, { state: 'failed' }>
  retrying: boolean
  onRetry: () => void
}) {
  useTranslation()
  const field = status.error.field
  const isPortableBlock = field === 'portableTempDir' || field === 'portableUnwritableDir'
  const isCustomStorageError = field === 'customStorageMissing' || field === 'customStorageCorrupt'
  const canQueryStorage = supports('storageLocation')

  const [storageInfo, setStorageInfo] = useState<StorageLocationSnapshot | null>(null)
  const [rescueBusy, setRescueBusy] = useState(false)
  const [rescueError, setRescueError] = useState<unknown>(null)
  const [picked, setPicked] = useState<StorageTargetInspection | null>(null)
  const [restoreConfirmOpen, setRestoreConfirmOpen] = useState(false)

  useEffect(() => {
    if (!canQueryStorage) return
    let active = true
    void client.getStorageLocation().then((info) => {
      if (active) setStorageInfo(info)
    }).catch(() => undefined)
    return () => { active = false }
  }, [canQueryStorage, client, status.revision])

  const showStorageRescue = supports('storageLocation')
    && !isPortableBlock
    && (isCustomStorageError || Boolean(storageInfo?.canRestoreDefault))

  const chooseFolder = async () => {
    if (rescueBusy) return
    setRescueBusy(true)
    setRescueError(null)
    try {
      const next = await client.pickStorageDirectory()
      if (next) setPicked(next)
    } catch (cause) {
      setRescueError(cause)
    } finally {
      setRescueBusy(false)
    }
  }

  const confirmSwitch = async () => {
    if (!picked || rescueBusy) return
    setRescueBusy(true)
    setRescueError(null)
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
    if (rescueBusy) return
    setRescueBusy(true)
    setRescueError(null)
    try {
      await client.restoreDefaultStorageLocation('switchOnly')
      setRestoreConfirmOpen(false)
    } catch (cause) {
      setRescueError(cause)
    } finally {
      setRescueBusy(false)
    }
  }

  const displayPath = storageInfo?.currentDir || status.error.message || ''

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
          actionDisabled={retrying || rescueBusy}
        />

        {(showStorageRescue || isPortableBlock) && displayPath && (
          <div className="rounded-lg bg-muted/60 px-3 py-2 text-center text-xs">
            <p className="text-muted-foreground">{t('common:storageRescuePathLabel')}</p>
            <p className="mt-1 select-text break-all font-mono text-foreground">{displayPath}</p>
          </div>
        )}

        {showStorageRescue && (
          <div className="flex flex-wrap items-center justify-center gap-2">
            <Button type="button" variant="outline" size="sm" disabled={rescueBusy} onClick={() => void chooseFolder()}>
              {t('common:storageRescueChooseFolder')}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={rescueBusy}
              onClick={() => { setRescueError(null); setRestoreConfirmOpen(true) }}
            >
              {t('common:storageRescueRestoreDefault')}
            </Button>
          </div>
        )}

        {!picked && !restoreConfirmOpen && rescueError != null && (
          <ErrorNotice layout="centered" message={errorText(rescueError)} />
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
