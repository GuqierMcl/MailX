import { DefaultWindow } from '@/features/mail-backup/cache'
import { clearImpact, mirror, useReadingCacheAvailable } from '@/features/mail-backup/cache-impact'
import { BackupTour } from '@/features/mail-backup/tour'
import { useGuide } from '@/features/mail-backup/tour-state'
import { BackupManager } from '@/features/mail-backup/manager'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Delete02Icon, Folder01Icon, HardDriveDownloadIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { toast } from '@/components/ui/toast'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { formatSize } from '@/features/mail/format'
import type { E2eeSyncStatus } from '@/generated/accounts'
import { supports } from '@/lib/host'
import { MailxClientError, type MailxClient, type RestoreDefaultMode, type StorageLocationMode, type StorageTargetInspection } from '@/lib/mailx-client'
import { e2eeSyncKeys, mailKeys, settingsKeys } from '@/lib/query-client'
import { backendSummaryToInput } from './route-summary'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow } from './settings-layout'
import type { SettingsSection } from './settings-dialog'

const offlineStorageKey = ['settings', 'offline-storage'] as const
const storageLocationKey = ['settings', 'storage-location'] as const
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

function modeBadgeLabel(mode: StorageLocationMode): string {
  switch (mode) {
    case 'default':
      return t('settings:storageLocationModeDefault')
    case 'custom':
      return t('settings:storageLocationModeCustom')
    case 'portable':
      return t('settings:storageLocationModePortable')
    case 'envOverride':
      return t('settings:storageLocationModeEnvOverride')
  }
}

/**
 * Desktop data storage location management (when supported by host) plus
 * offline cache usage across folders with an explicit "clear all" action.
 */
export function OfflineStoragePane({
  client, focus,
  onNavigate,
}: {
  client: MailxClient
  focus?: { accountId: string; folderId?: string }
  onNavigate?: (section: SettingsSection) => void
}) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()
  const guide = useGuide()
  const showStorageLocation = supports('storageLocation')

  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<unknown>(null)

  const [locationBusy, setLocationBusy] = useState(false)
  const [locationProblem, setLocationProblem] = useState<unknown>(null)
  const [locationProblemSource, setLocationProblemSource] = useState<'pick' | 'other'>('other')
  const [inspection, setInspection] = useState<StorageTargetInspection | null>(null)
  const [restoreOpen, setRestoreOpen] = useState(false)
  const [cleanupConfirmOpen, setCleanupConfirmOpen] = useState(false)

  const storage = useQuery({
    queryKey: offlineStorageKey,
    queryFn: () => client.getOfflineStorage(),
  })
  const location = useQuery({
    queryKey: storageLocationKey,
    queryFn: () => client.getStorageLocation(),
    enabled: showStorageLocation,
  })

  const [outcome, setOutcome] = useState('')
  const showCache = useReadingCacheAvailable(client)
  const preview = useQuery({ queryKey: ['settings', 'clear-impact'], queryFn: () => clearImpact(client),
    enabled: !!client.backups && confirming, staleTime: 0, gcTime: 0 })
  const refreshTimer = useRef<number | null>(null)
  useEffect(() => {
    if (client.backups) {
      const refresh = () => void queryClient.invalidateQueries({ queryKey: offlineStorageKey }, { cancelRefetch: false })
      const unsubscribe = client.backups.subscribe(refresh)
      const resync = client.onResync(refresh)
      return () => { unsubscribe(); resync() }
    }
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
    return <><Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>{guide && <BackupTour status="loading" />}</>
  }
  if (storage.isError) {
    return (
      <>{guide && <BackupTour status="error" />}
      <SettingsLoadError
        message={t('settings:offlineStorageReadFailed')}
        error={storage.error}
        onRetry={() => void storage.refetch()}
        disabled={storage.isFetching}
      /></>
    )
  }
  const data = storage.data
  const hasFolders = data.folders.length > 0
  const loc = location.data

  const pickDirectory = async () => {
    if (locationBusy) return
    setLocationBusy(true)
    setLocationProblem(null)
    setLocationProblemSource('other')
    try {
      const picked = await client.pickStorageDirectory()
      if (picked) setInspection(picked)
    } catch (cause) {
      setLocationProblemSource('pick')
      setLocationProblem(cause)
    } finally {
      setLocationBusy(false)
    }
  }

  const applyPickedLocation = async () => {
    if (!inspection || locationBusy) return
    setLocationBusy(true)
    setLocationProblem(null)
    setLocationProblemSource('other')
    try {
      await client.applyStorageLocation(inspection.pickToken)
      setInspection(null)
    } catch (cause) {
      setLocationProblem(cause)
    } finally {
      setLocationBusy(false)
    }
  }

  const restoreDefault = async (mode: RestoreDefaultMode) => {
    if (locationBusy) return
    setLocationBusy(true)
    setLocationProblem(null)
    setLocationProblemSource('other')
    try {
      await client.restoreDefaultStorageLocation(mode)
      setRestoreOpen(false)
    } catch (cause) {
      setLocationProblem(cause)
    } finally {
      setLocationBusy(false)
    }
  }

  const cleanupPrevious = async (dismissOnly: boolean) => {
    if (locationBusy) return
    setLocationBusy(true)
    setLocationProblem(null)
    setLocationProblemSource('other')
    try {
      const next = await client.cleanupPreviousStorageLocation(dismissOnly)
      queryClient.setQueryData(storageLocationKey, next)
      setCleanupConfirmOpen(false)
      if (!dismissOnly) toast.success(t('settings:storageLocationCleanupSuccess'))
    } catch (cause) {
      setLocationProblem(cause)
    } finally {
      setLocationBusy(false)
    }
  }

  const revealFolder = async () => {
    setLocationProblem(null)
    setLocationProblemSource('other')
    try {
      await client.revealStorageDirectory('current')
    } catch (cause) {
      setLocationProblem(cause)
    }
  }

  const clearAll = async (): Promise<boolean> => {
    if (busy) return false
    setBusy(true)
    setProblem(null)
    const before = preview.data
    try {
      const summary = await client.clearAllOfflineCache()
      queryClient.setQueryData(offlineStorageKey, summary)
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: mailKeys.all }),
        queryClient.invalidateQueries({ queryKey: settingsKeys.all, exact: true }),
      ])
      if (!client.backups) toast.success(t('settings:offlineStorageClearedToast'))
      return true
    } catch (cause) {
      setProblem(cause)
      return false
    } finally {
      if (client.backups && before) {
        // Preferences may commit even when the subsequent cache deletion fails.
        const [settings, accounts, storage] = await Promise.allSettled([
          client.getSettings(), client.listAccounts(), client.getOfflineStorage(),
        ])
        const unknown = t('mail:backup.unknown')
        setOutcome(t('mail:backup.cleared', {
          before: before.messages, after: storage.status === 'fulfilled' ? storage.value.totalMessages : unknown,
          accounts: accounts.status === 'fulfilled' ? accounts.value.filter(a => mirror(a) && a.offlineWindow && a.offlineWindow !== 'off').length : unknown,
          window: settings.status === 'fulfilled' ? t(`settings:offlineWindowOption.${settings.value.settings.mail.offlineWindow ?? 'off'}`) : unknown,
        }))
        await Promise.all([queryClient.invalidateQueries({ queryKey: ['mail-backup'] }),
          queryClient.invalidateQueries({ queryKey: settingsKeys.all }), queryClient.invalidateQueries({ queryKey: mailKeys.all })])
      }
      setBusy(false)
    }
  }

  return (
    <SettingsPage>
      {client.backups && <BackupManager client={client} api={client.backups} focus={focus} />}
      {showStorageLocation && (
        <SettingsGroup
          title={t('settings:storageLocationTitle')}
          description={t('settings:storageLocationDescription')}
          anchor="offlineStorage.location"
        >
          {location.isError ? (
            <ErrorNotice message={t('settings:storageLocationReadFailed')} detail={errorText(location.error)} />
          ) : loc ? (
            <div className="flex flex-col gap-3 py-1">
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1 space-y-1">
                  <div className="flex items-center gap-2">
                    <span className="text-sm font-medium">{t('settings:storageLocationCurrent')}</span>
                    <span className="rounded-full bg-primary/10 px-2 py-0.5 text-[11px] font-medium text-primary">
                      {modeBadgeLabel(loc.mode)}
                    </span>
                  </div>
                  <p className="select-text break-all font-mono text-xs text-muted-foreground">
                    {loc.currentDir}
                  </p>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  {supports('revealInFileManager') && (
                    <Button variant="outline" size="sm" disabled={locationBusy} onClick={() => void revealFolder()}>
                      <HugeiconsIcon icon={Folder01Icon} strokeWidth={2} />
                      {t('settings:storageLocationOpenFolder')}
                    </Button>
                  )}
                  {loc.canChange && (
                    <Button size="sm" disabled={locationBusy} onClick={() => void pickDirectory()}>
                      {t('settings:storageLocationChange')}
                    </Button>
                  )}
                  {loc.canRestoreDefault && (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={locationBusy}
                      onClick={() => { setLocationProblem(null); setRestoreOpen(true) }}
                    >
                      {t('settings:storageLocationRestoreDefault')}
                    </Button>
                  )}
                </div>
              </div>

              {loc.mode === 'portable' && (
                <p className="text-xs text-muted-foreground">{t('settings:storageLocationPortableHint')}</p>
              )}
              {loc.mode === 'envOverride' && (
                <p className="text-xs text-muted-foreground">{t('settings:storageLocationEnvHint')}</p>
              )}
              {loc.lastMigrationError && (
                <ErrorNotice
                  message={t('settings:storageLocationLastMigrationFailed')}
                  detail={errorText(loc.lastMigrationError)}
                />
              )}
              {loc.pendingCleanup && (
                <div className="flex flex-col gap-2 rounded-lg bg-muted/50 px-3 py-2.5 text-xs">
                  <p className="font-medium text-foreground">{t('settings:storageLocationCleanupTitle')}</p>
                  <p className="break-all text-muted-foreground">
                    {t('settings:storageLocationCleanupDescription', {
                      path: loc.pendingCleanup.path,
                      size: formatSize(loc.pendingCleanup.bytes),
                    })}
                  </p>
                  <div className="flex flex-wrap items-center gap-2 pt-0.5">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={locationBusy}
                      onClick={() => { setLocationProblem(null); setCleanupConfirmOpen(true) }}
                    >
                      {t('settings:storageLocationCleanupAction')}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={locationBusy}
                      onClick={() => void cleanupPrevious(true)}
                    >
                      {t('settings:storageLocationCleanupDismiss')}
                    </Button>
                  </div>
                </div>
              )}
              {loc.mcpAgentsNeedRefresh && (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-muted/50 px-3 py-2 text-xs">
                  <span className="text-muted-foreground">{t('settings:storageLocationMcpRefreshHint')}</span>
                  {onNavigate && (
                    <Button size="sm" variant="outline" onClick={() => onNavigate('mcp')}>
                      {t('settings:storageLocationMcpRefreshAction')}
                    </Button>
                  )}
                </div>
              )}
              {locationProblem != null && (() => {
                const failure: unknown = locationProblem instanceof MailxClientError ? locationProblem.failure : locationProblem
                const rejected = (
                  locationProblemSource === 'pick'
                  && failure && typeof failure === 'object'
                  && 'field' in failure && typeof failure.field === 'string' && STORAGE_PICK_TARGET_FIELDS.has(failure.field)
                  && 'message' in failure && typeof failure.message === 'string'
                ) ? failure.message : ''
                return (
                  <ErrorNotice
                    message={rejected ? t('common:storageRescuePickRejectedTitle') : t('settings:storageLocationActionFailed')}
                    detail={rejected ? `${rejected} — ${errorText(locationProblem)}` : errorText(locationProblem)}
                  />
                )
              })()}
            </div>
          ) : null}
        </SettingsGroup>
      )}

      {showCache && <>
      <SettingsGroup title={t(client.backups ? 'mail:backup.cache' : 'settings:offlineStorageTitle')}
        description={t(client.backups ? 'mail:backup.cacheHint' : 'settings:offlineStorageDescription')}>
        {client.backups && <div ref={guide?.anchors.cache} data-settings-anchor="offlineStorage.reading"><DefaultWindow client={client} /></div>}
        <SettingsRow
          label={t('settings:offlineStorageTotal')}
          anchor="offlineStorage.total"
          description={t('settings:offlineStorageMessages', { count: data.totalMessages })}
        >
          <span className="text-sm tabular-nums">{formatSize(data.totalBytes)}</span>
        </SettingsRow>
      </SettingsGroup>

      <SettingsGroup title={t('settings:offlineStorageFolders')} anchor="offlineStorage.folders">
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
        <div ref={guide?.anchors.clear} className="flex items-center justify-between gap-3 py-1">
          <p className="text-xs text-muted-foreground">{t(client.backups ? 'mail:backup.clearHint' : 'settings:offlineStorageClearAllHint')}</p>
          <Button
            variant="destructive"
            size="sm"
            disabled={!!guide || (!client.backups && !hasFolders) || busy}
            onClick={() => { setOutcome(''); setProblem(null); setConfirming(true) }}
          >
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={2} />
            {t('settings:offlineStorageClearAll')}
          </Button>
        </div>
        {problem != null && <ErrorNotice message={t('settings:offlineStorageClearFailed')} detail={errorText(problem)} />}
      </SettingsGroup>

      {outcome && !confirming && <p role="status" className="text-xs">{outcome}</p>}
      </>}
      <OfflineCacheCrossDeviceSyncSection client={client} />

      {inspection && (
        <Dialog open onOpenChange={(next) => { if (!next && !locationBusy) { setInspection(null); setLocationProblem(null); setLocationProblemSource('other') } }}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>
                {inspection.action === 'switchToExisting'
                  ? t('settings:storageLocationConfirmSwitchTitle')
                  : t('settings:storageLocationConfirmMigrateTitle')}
              </DialogTitle>
              <DialogDescription>
                {inspection.action === 'switchToExisting'
                  ? t('settings:storageLocationConfirmSwitchDescription')
                  : t('settings:storageLocationConfirmMigrateDescription')}
              </DialogDescription>
            </DialogHeader>
            <div className="space-y-2 text-xs">
              <p className="select-text break-all rounded-md bg-muted px-3 py-2 font-mono text-foreground">
                {inspection.resolvedDir}
              </p>
              {inspection.action === 'migrateToEmpty' && inspection.availableBytes != null && (
                <p className="text-muted-foreground">
                  {t('settings:storageLocationConfirmMigrateSpace', {
                    size: formatSize(inspection.sourceBytes),
                    available: formatSize(inspection.availableBytes),
                  })}
                </p>
              )}
              {inspection.action === 'switchToExisting' && (
                <p className="text-muted-foreground">{t('settings:storageLocationConfirmSwitchCredNote')}</p>
              )}
              {inspection.cloudSyncWarning && (
                <Alert>
                  <AlertTitle>{t('common:storageCloudSyncWarningTitle')}</AlertTitle>
                  <AlertDescription>{t('common:storageCloudSyncWarningDescription')}</AlertDescription>
                </Alert>
              )}
            </div>
            {locationProblem != null && (
              <ErrorNotice message={t('settings:storageLocationActionFailed')} detail={errorText(locationProblem)} />
            )}
            <DialogFooter>
              <Button type="button" variant="ghost" onClick={() => { setInspection(null); setLocationProblem(null); setLocationProblemSource('other') }} disabled={locationBusy}>
                {t('mail:cancel')}
              </Button>
              <Button type="button" disabled={locationBusy} onClick={() => void applyPickedLocation()}>
                {inspection.action === 'switchToExisting'
                  ? t('settings:storageLocationConfirmSwitchConfirm')
                  : t('settings:storageLocationConfirmMigrateConfirm')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}

      {restoreOpen && loc && (
        <Dialog open onOpenChange={(next) => { if (!next && !locationBusy) setRestoreOpen(false) }}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{t('settings:storageLocationRestoreTitle')}</DialogTitle>
              <DialogDescription>
                {t('settings:storageLocationRestoreDescription', { defaultDir: loc.defaultDir })}
              </DialogDescription>
            </DialogHeader>
            {loc.defaultDirHasDatabase && (
              <p className="text-xs text-muted-foreground">{t('settings:storageLocationRestoreExistingHint')}</p>
            )}
            {locationProblem != null && (
              <ErrorNotice message={t('settings:storageLocationActionFailed')} detail={errorText(locationProblem)} />
            )}
            <DialogFooter className="flex-wrap gap-2">
              <Button type="button" variant="ghost" onClick={() => setRestoreOpen(false)} disabled={locationBusy}>
                {t('mail:cancel')}
              </Button>
              {loc.defaultDirHasDatabase && (
                <Button
                  type="button"
                  variant="outline"
                  disabled={locationBusy}
                  onClick={() => void restoreDefault('switchOnly')}
                >
                  {t('settings:storageLocationRestoreSwitchOnly')}
                </Button>
              )}
              <Button type="button" disabled={locationBusy} onClick={() => void restoreDefault('migrate')}>
                {t('settings:storageLocationRestoreMigrate')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}

      {cleanupConfirmOpen && loc?.pendingCleanup && (
        <Dialog open onOpenChange={(next) => { if (!next && !locationBusy) setCleanupConfirmOpen(false) }}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{t('settings:storageLocationCleanupConfirmTitle')}</DialogTitle>
              <DialogDescription>
                {t('settings:storageLocationCleanupConfirmDescription', { path: loc.pendingCleanup.path })}
              </DialogDescription>
            </DialogHeader>
            {locationProblem != null && (
              <ErrorNotice message={t('settings:storageLocationActionFailed')} detail={errorText(locationProblem)} />
            )}
            <DialogFooter>
              <Button type="button" variant="ghost" onClick={() => setCleanupConfirmOpen(false)} disabled={locationBusy}>
                {t('mail:cancel')}
              </Button>
              <Button type="button" variant="destructive" disabled={locationBusy} onClick={() => void cleanupPrevious(false)}>
                {t('settings:storageLocationCleanupConfirm')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}

      {confirming && (
        <Dialog open onOpenChange={(next) => { if (!next && !busy) setConfirming(false) }}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>{t('settings:offlineStorageClearConfirmTitle')}</DialogTitle>
              <DialogDescription>{t(client.backups ? 'mail:backup.clearHint' : 'settings:offlineStorageClearConfirmDescription')} {t('mail:movePinsKept')}</DialogDescription>
            </DialogHeader>
            {client.backups && (preview.isError ? <p role="alert">{t('mail:backup.refreshNeeded')}</p>
              : preview.data ? <div className="space-y-1 text-sm wrap-anywhere">
                <p>{t('mail:backup.clearPreview', { window: t(`settings:offlineWindowOption.${preview.data.window}`),
                  accounts: preview.data.accounts.join(' · ') || t('mail:backup.none') })}</p>
                <p>{t(preview.data.sync ? 'mail:backup.syncOn' : 'mail:backup.syncOff')}</p>
              </div> : <p role="status">{t('mail:backup.loading')}</p>)}
            {outcome && <p role="status" className="text-xs">{outcome}</p>}
            {problem != null && <ErrorNotice message={t('settings:offlineStorageClearFailed')} detail={errorText(problem)} />}
            <DialogFooter>
              <Button type="button" variant="ghost" onClick={() => setConfirming(false)} disabled={busy}>{t('mail:cancel')}</Button>
              <Button
                type="button"
                variant="destructive"
                disabled={busy || (!!client.backups && (!preview.data || preview.isError || preview.isFetching))}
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

function OfflineCacheCrossDeviceSyncSection({ client }: { client: MailxClient }) {
  const guide = useGuide()
  useTranslation('settings')
  const queryClient = useQueryClient()
  const statusQuery = useQuery({
    queryKey: e2eeSyncKeys.status(),
    queryFn: () => client.e2eeSyncStatus(),
  })
  const [saveError, setSaveError] = useState<string | null>(null)
  const toggleMutation = useMutation({
    mutationFn: async (checked: boolean) => {
      const current = statusQuery.data
      if (!current) return current
      return client.e2eeSyncSaveConfig({
        autoSync: current.autoSync,
        categories: { ...current.categories, offlineCache: checked },
        backend: backendSummaryToInput(current.backend),
        route: current.route,
        routePassword: { action: 'keep' },
      })
    },
    onSuccess: (next: E2eeSyncStatus | undefined) => {
      setSaveError(null)
      if (next) queryClient.setQueryData(e2eeSyncKeys.status(), next)
    },
    onError: (error: unknown) => {
      setSaveError(errorText(error))
    },
  })

  const status = statusQuery.data
  const configured = Boolean(status && status.phase !== 'unconfigured')

  return (
    <SettingsGroup title={t('settings:networkCrossDeviceTitle')}>
      <SettingsRow
        label={t('settings:syncBackup.catOfflineCache')}
        description={
          configured
            ? t('settings:syncBackup.catOfflineCacheDesc')
            : t('settings:offlineStorageCrossDeviceUnconfigured')
        }
        htmlFor="offlineStorage.syncOfflineCache"
        anchor="offlineStorage.syncOfflineCache"
      >
        <Switch
          id="offlineStorage.syncOfflineCache"
          checked={status?.categories.offlineCache ?? false}
          disabled={!!guide || !configured || toggleMutation.isPending}
          onCheckedChange={(checked) => toggleMutation.mutate(checked)}
        />
      </SettingsRow>
      {saveError && (
        <ErrorNotice message={t('settings:saveFailedTitle')} detail={saveError} />
      )}
    </SettingsGroup>
  )
}
