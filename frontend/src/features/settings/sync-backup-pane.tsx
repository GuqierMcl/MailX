import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, CheckmarkCircle02Icon, Download04Icon, FolderExportIcon, RefreshIcon, Shield01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import type {
  E2eeBackendConfigInput,
  E2eeBackendKind,
  E2eeBackendSummary,
  E2eeBackupImportOutcome,
  E2eeConnectionTestResult,
  E2eeMergePreview,
  E2eeMergeStrategy,
  E2eePickedBackup,
  E2eeSyncCategories,
  E2eeSyncPhase,
  E2eeSyncStatus,
  SecretUpdate,
  ServiceRoute,
} from '@/generated/accounts'
import { errorDetail, errorText } from '@/i18n/errors'
import { supports } from '@/lib/host/capabilities'
import type { MailxClient } from '@/lib/mailx-client'
import { e2eeSyncKeys, invalidateSyncedCaches } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { ProxyPasswordFields, ProxyRows } from './proxy-rows'
import {
  SettingsDisclosure,
  SettingsGroup,
  SettingsLoadError,
  SettingsPage,
  SettingsRow,
  SettingsSegmentedControl,
} from './settings-layout'

type BackendFormState = {
  kind: E2eeBackendKind
  // WebDAV
  webdavUrl: string
  webdavRemotePath: string
  webdavUsername: string
  webdavPassword: string
  webdavPasswordDirty: boolean
  webdavAllowInsecureHttp: boolean
  webdavTrustedCert: string
  // S3
  s3Endpoint: string
  s3Region: string
  s3Bucket: string
  s3Prefix: string
  s3AccessKeyId: string
  s3SecretAccessKey: string
  s3SecretDirty: boolean
  s3PathStyle: boolean
  s3AllowInsecureHttp: boolean
  s3TrustedCert: string
  // GitHub Gist / Gitee
  gistId: string
  gistFilename: string
  gistToken: string
  gistTokenDirty: boolean
}

function emptyBackendForm(summary: E2eeBackendSummary | null): BackendFormState {
  const base: BackendFormState = {
    kind: summary?.kind ?? 'webdav',
    webdavUrl: '',
    webdavRemotePath: 'mailx/mailx-sync.v1.json',
    webdavUsername: '',
    webdavPassword: '',
    webdavPasswordDirty: false,
    webdavAllowInsecureHttp: false,
    webdavTrustedCert: '',
    s3Endpoint: '',
    s3Region: 'auto',
    s3Bucket: '',
    s3Prefix: 'mailx',
    s3AccessKeyId: '',
    s3SecretAccessKey: '',
    s3SecretDirty: false,
    s3PathStyle: false,
    s3AllowInsecureHttp: false,
    s3TrustedCert: '',
    gistId: '',
    gistFilename: 'mailx-sync.v1.json',
    gistToken: '',
    gistTokenDirty: false,
  }
  if (!summary) return base
  if (summary.kind === 'webdav') {
    return {
      ...base,
      kind: 'webdav',
      webdavUrl: summary.url,
      webdavRemotePath: summary.remotePath,
      webdavUsername: summary.username,
      webdavAllowInsecureHttp: summary.allowInsecureHttp,
      webdavTrustedCert: summary.trustedCertificate ?? '',
    }
  }
  if (summary.kind === 's3') {
    return {
      ...base,
      kind: 's3',
      s3Endpoint: summary.endpoint,
      s3Region: summary.region,
      s3Bucket: summary.bucket,
      s3Prefix: summary.prefix,
      s3AccessKeyId: summary.accessKeyId,
      s3PathStyle: summary.pathStyle,
      s3AllowInsecureHttp: summary.allowInsecureHttp,
      s3TrustedCert: summary.trustedCertificate ?? '',
    }
  }
  return {
    ...base,
    kind: summary.kind,
    gistId: summary.gistId,
    gistFilename: summary.filename || 'mailx-sync.v1.json',
  }
}

function toBackendInput(form: BackendFormState): E2eeBackendConfigInput {
  const secretOf = (value: string, dirty: boolean): SecretUpdate =>
    dirty ? { action: 'replace', value } : { action: 'keep' }

  if (form.kind === 'webdav') {
    const cert = form.webdavTrustedCert.trim().toLowerCase()
    return {
      kind: 'webdav',
      url: form.webdavUrl.trim(),
      remotePath: form.webdavRemotePath.trim(),
      username: form.webdavUsername.trim(),
      password: secretOf(form.webdavPassword, form.webdavPasswordDirty),
      allowInsecureHttp: form.webdavAllowInsecureHttp,
      trustedCertificate: cert || null,
    }
  }
  if (form.kind === 's3') {
    const cert = form.s3TrustedCert.trim().toLowerCase()
    return {
      kind: 's3',
      endpoint: form.s3Endpoint.trim(),
      region: form.s3Region.trim(),
      bucket: form.s3Bucket.trim(),
      prefix: form.s3Prefix.trim(),
      accessKeyId: form.s3AccessKeyId.trim(),
      secretAccessKey: secretOf(form.s3SecretAccessKey, form.s3SecretDirty),
      pathStyle: form.s3PathStyle,
      allowInsecureHttp: form.s3AllowInsecureHttp,
      trustedCertificate: cert || null,
    }
  }
  if (form.kind === 'githubGist') {
    return {
      kind: 'githubGist',
      gistId: form.gistId.trim(),
      filename: form.gistFilename.trim() || 'mailx-sync.v1.json',
      token: secretOf(form.gistToken, form.gistTokenDirty),
    }
  }
  return {
    kind: 'gitee',
    gistId: form.gistId.trim(),
    filename: form.gistFilename.trim() || 'mailx-sync.v1.json',
    token: secretOf(form.gistToken, form.gistTokenDirty),
  }
}

function phaseBadgeStyle(phase: E2eeSyncPhase): string {
  switch (phase) {
    case 'syncing':
      return 'bg-cyan-500/15 text-cyan-700 dark:text-cyan-300'
    case 'idle':
      return 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-300'
    case 'debouncing':
      return 'bg-amber-500/15 text-amber-700 dark:text-amber-300'
    case 'locked':
      return 'bg-amber-500/15 text-amber-700 dark:text-amber-300'
    case 'error':
      return 'bg-destructive/15 text-destructive'
    default:
      return 'bg-muted text-muted-foreground'
  }
}

function formatSyncTime(iso: string | null): string | null {
  if (!iso) return null
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return iso
  return date.toLocaleString()
}

function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

function formatEpochMs(ms: number | null | undefined): string | null {
  if (ms == null || !Number.isFinite(ms) || ms <= 0) return null
  return formatSyncTime(new Date(ms).toISOString())
}

function MergePreviewDetails({ preview }: { preview: E2eeMergePreview }) {
  const { t } = useTranslation('settings')
  const updatedTime = formatEpochMs(preview.updatedAtMs)
  const sourceLabel =
    preview.sourceKind === 'manualBackup'
      ? t('syncBackup.sourceManualBackup')
      : preview.sourceKind === 'safetySnapshot'
        ? t('syncBackup.sourceSafetySnapshot')
        : preview.sourceKind === 'cloudSync'
          ? t('syncBackup.sourceCloudSync')
          : null

  return (
    <div className="flex flex-col gap-2.5">
      <div
        data-testid="e2ee-preview-meta"
        className="flex flex-col gap-1 rounded-lg bg-muted/40 px-3 py-2 text-xs text-muted-foreground"
      >
        <div className="flex flex-wrap items-center gap-1.5">
          {sourceLabel && (
            <span className="inline-flex items-center rounded-md bg-background px-1.5 py-0.5 text-[11px] font-medium text-foreground ring-1 ring-border/60">
              {sourceLabel}
            </span>
          )}
          <span>
            {preview.appVersion
              ? t('syncBackup.previewSourceAppVersion', {
                  appVersion: preview.appVersion,
                  formatVersion: preview.formatVersion,
                })
              : t('syncBackup.previewSourceFormatOnly', {
                  formatVersion: preview.formatVersion,
                })}
          </span>
        </div>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px]">
          {updatedTime && <span>{t('syncBackup.previewUpdatedAt', { time: updatedTime })}</span>}
          {preview.updatedByDevice && (
            <span>{t('syncBackup.previewUpdatedByDevice', { device: preview.updatedByDevice })}</span>
          )}
        </div>
      </div>

      <ul className="space-y-1 rounded-lg bg-muted/50 px-3 py-2.5 text-xs">
        <li>{t('syncBackup.previewAccounts', { count: preview.remoteAccountCount })}</li>
        <li>{t('syncBackup.previewSignatures', { count: preview.remoteSignatureCount })}</li>
        <li>{t('syncBackup.previewTemplates', { count: preview.remoteTemplateCount })}</li>
        <li>{t('syncBackup.previewTags', { count: preview.remoteTagCount })}</li>
        <li>{t('syncBackup.previewRules', { count: preview.remoteRuleCount })}</li>
        {preview.hasRemoteSecrets && (
          <li className="text-amber-700 dark:text-amber-300">{t('syncBackup.previewHasSecrets')}</li>
        )}
      </ul>

      {preview.passthroughRecordCount > 0 && (
        <p className="rounded-lg bg-muted/60 px-3 py-2 text-xs text-muted-foreground">
          {t('syncBackup.previewPassthroughHint', { count: preview.passthroughRecordCount })}
        </p>
      )}
    </div>
  )
}

type PendingDangerConfirm =
  | { kind: 'http'; target: 'webdav' | 's3' }
  | { kind: 'cert'; target: 'webdav' | 's3'; fingerprint: string }

export function SyncBackupPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const queryClient = useQueryClient()
  const statusQuery = useQuery({
    queryKey: e2eeSyncKeys.status(),
    queryFn: () => client.e2eeSyncStatus(),
    retry: false,
  })

  useEffect(() => {
    return client.onE2eeSync((changed) => {
      queryClient.setQueryData(e2eeSyncKeys.status(), changed.status)
    })
  }, [client, queryClient])

  const status = statusQuery.data
  const [initializedStatus, setInitializedStatus] = useState<E2eeSyncStatus | null>(null)
  const [form, setForm] = useState<BackendFormState>(() => emptyBackendForm(null))
  const [route, setRoute] = useState<ServiceRoute>({ kind: 'direct' })
  if (status && initializedStatus === null) {
    setInitializedStatus(status)
    setForm(emptyBackendForm(status.backend))
    setRoute(status.route)
  }
  const [routePasswordUpdate, setRoutePasswordUpdate] = useState<SecretUpdate>({ action: 'keep' })
  const [actionError, setActionError] = useState<unknown>(null)
  const [noticeText, setNoticeText] = useState<string | null>(null)
  const [testResult, setTestResult] = useState<E2eeConnectionTestResult | null>(null)

  // Dangerous connection confirmation dialog (WebDAV/S3 only)
  const [dangerConfirm, setDangerConfirm] = useState<PendingDangerConfirm | null>(null)
  const [certDraft, setCertDraft] = useState('')

  // Passphrase / unlock / merge preview dialogs
  const [passphrase, setPassphrase] = useState('')
  const [confirmPassphrase, setConfirmPassphrase] = useState('')
  const [mergePreview, setMergePreview] = useState<E2eeMergePreview | null>(null)
  const [mergeStrategy, setMergeStrategy] = useState<E2eeMergeStrategy>('merge')
  const [pendingUnlockPassphrase, setPendingUnlockPassphrase] = useState('')

  // Change passphrase dialog
  const [changePassOpen, setChangePassOpen] = useState(false)
  const [currentPass, setCurrentPass] = useState('')
  const [nextPass, setNextPass] = useState('')
  const [nextPassConfirm, setNextPassConfirm] = useState('')

  // Local `.mailxbak` backup dialogs
  const [exportDialogOpen, setExportDialogOpen] = useState(false)
  const [exportPass, setExportPass] = useState('')
  const [exportPassConfirm, setExportPassConfirm] = useState('')
  const [exportIncludeSecrets, setExportIncludeSecrets] = useState(false)
  const [pickedBackup, setPickedBackup] = useState<E2eePickedBackup | null>(null)
  const [importPass, setImportPass] = useState('')
  const [importPreview, setImportPreview] = useState<E2eeMergePreview | null>(null)
  const [importStrategy, setImportStrategy] = useState<E2eeMergeStrategy>('merge')
  const [importOutcome, setImportOutcome] = useState<E2eeBackupImportOutcome | null>(null)

  const syncFromStatus = (next: E2eeSyncStatus) => {
    queryClient.setQueryData(e2eeSyncKeys.status(), next)
    setForm((prev) => ({
      ...emptyBackendForm(next.backend),
      kind: next.backend?.kind ?? prev.kind,
    }))
    setRoute(next.route)
    setRoutePasswordUpdate({ action: 'keep' })
  }

  const saveConfigMutation = useMutation({
    mutationFn: async (overrides?: {
      categories?: E2eeSyncCategories
      autoSync?: boolean
      backend?: E2eeBackendConfigInput | null
      nextRoute?: ServiceRoute
      nextRoutePassword?: SecretUpdate
    }) => {
      if (!status) throw new Error('status not loaded')
      return client.e2eeSyncSaveConfig({
        backend: overrides && 'backend' in overrides ? (overrides.backend ?? null) : toBackendInput(form),
        categories: overrides?.categories ?? status.categories,
        autoSync: overrides?.autoSync ?? status.autoSync,
        route: overrides?.nextRoute ?? route,
        routePassword: overrides?.nextRoutePassword ?? routePasswordUpdate,
      })
    },
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.savedNotice'))
      syncFromStatus(next)
    },
    onError: (err) => {
      setNoticeText(null)
      setActionError(err)
    },
  })

  const testMutation = useMutation({
    mutationFn: () =>
      client.e2eeSyncTestConnection({
        backend: toBackendInput(form),
        route,
        routePassword: routePasswordUpdate,
      }),
    onSuccess: (result) => {
      setActionError(null)
      setTestResult(result)
      if (result.certificateRejected) {
        setCertDraft(result.certificateRejected.sha256)
      }
    },
    onError: (err) => {
      setTestResult(null)
      setActionError(err)
    },
  })

  const setupUnlockMutation = useMutation({
    mutationFn: async ({ pass, strategy }: { pass: string; strategy: E2eeMergeStrategy | null }) =>
      client.e2eeSyncSetupOrUnlock({ passphrase: pass, confirmMerge: strategy }),
    onSuccess: (outcome, vars) => {
      setActionError(null)
      if (outcome.state === 'needsMergeConfirmation') {
        setPendingUnlockPassphrase(vars.pass)
        setMergeStrategy('merge')
        setMergePreview(outcome.preview)
      } else {
        setMergePreview(null)
        setPassphrase('')
        setConfirmPassphrase('')
        setPendingUnlockPassphrase('')
        setNoticeText(t('syncBackup.unlockedNotice'))
        syncFromStatus(outcome.status)
        invalidateSyncedCaches(queryClient)
      }
    },
    onError: (err) => setActionError(err),
  })

  const runNowMutation = useMutation({
    mutationFn: () => client.e2eeSyncRunNow(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.syncedNotice'))
      syncFromStatus(next)
      invalidateSyncedCaches(queryClient)
    },
    onError: (err) => setActionError(err),
  })

  const lockMutation = useMutation({
    mutationFn: () => client.e2eeSyncLock(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.lockedNotice'))
      syncFromStatus(next)
    },
    onError: (err) => setActionError(err),
  })

  const disconnectMutation = useMutation({
    mutationFn: () => client.e2eeSyncDisconnect(),
    onSuccess: (next) => {
      setActionError(null)
      setTestResult(null)
      setNoticeText(t('syncBackup.disconnectedNotice'))
      syncFromStatus(next)
    },
    onError: (err) => setActionError(err),
  })

  const changePassMutation = useMutation({
    mutationFn: () =>
      client.e2eeSyncChangePassphrase({
        ...(currentPass ? { currentPassphrase: currentPass } : {}),
        newPassphrase: nextPass,
      }),
    onSuccess: (next) => {
      setActionError(null)
      setChangePassOpen(false)
      setCurrentPass('')
      setNextPass('')
      setNextPassConfirm('')
      setNoticeText(t('syncBackup.passphraseChangedNotice'))
      syncFromStatus(next)
    },
    onError: (err) => setActionError(err),
  })

  const clearRemoteSecretsMutation = useMutation({
    mutationFn: () => client.e2eeSyncClearRemoteSecrets(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.remoteSecretsClearedNotice'))
      syncFromStatus(next)
    },
    onError: (err) => setActionError(err),
  })

  const exportBackupMutation = useMutation({
    mutationFn: () =>
      client.e2eeBackupExport({
        passphrase: exportPass,
        includeSecrets: exportIncludeSecrets,
      }),
    onSuccess: (outcome) => {
      setActionError(null)
      if (outcome === 'saved') {
        setExportDialogOpen(false)
        setExportPass('')
        setExportPassConfirm('')
        setExportIncludeSecrets(false)
        setNoticeText(t('syncBackup.backupExportedNotice'))
      }
    },
    onError: (err) => setActionError(err),
  })

  const pickBackupMutation = useMutation({
    mutationFn: () => client.e2eeBackupPick(),
    onSuccess: (picked) => {
      setActionError(null)
      if (picked) {
        setPickedBackup(picked)
        setImportPass('')
        setImportPreview(null)
        setImportStrategy('merge')
        setImportOutcome(null)
      }
    },
    onError: (err) => setActionError(err),
  })

  const previewBackupMutation = useMutation({
    mutationFn: () => {
      if (!pickedBackup) throw new Error('no backup selected')
      return client.e2eeBackupPreview({
        backupToken: pickedBackup.backupToken,
        passphrase: importPass,
      })
    },
    onSuccess: (preview) => {
      setActionError(null)
      setImportPreview(preview)
    },
    onError: (err) => setActionError(err),
  })

  const importBackupMutation = useMutation({
    mutationFn: () => {
      if (!pickedBackup) throw new Error('no backup selected')
      return client.e2eeBackupImport({
        backupToken: pickedBackup.backupToken,
        passphrase: importPass,
        strategy: importStrategy,
      })
    },
    onSuccess: (outcome) => {
      setActionError(null)
      setImportOutcome(outcome)
      setPickedBackup(null)
      setImportPreview(null)
      setImportPass('')
      setNoticeText(t('syncBackup.backupImportedNotice', { count: outcome.appliedRecords }))
      invalidateSyncedCaches(queryClient)
      void queryClient.invalidateQueries({ queryKey: e2eeSyncKeys.status() })
    },
    onError: (err) => setActionError(err),
  })

  if (statusQuery.isError) {
    return <SettingsLoadError error={statusQuery.error} onRetry={() => void statusQuery.refetch()} />
  }
  if (!status) {
    return <SettingsPage><p className="py-8 text-center text-sm text-muted-foreground">{t('syncBackup.loading')}</p></SettingsPage>
  }

  const busy =
    saveConfigMutation.isPending ||
    testMutation.isPending ||
    setupUnlockMutation.isPending ||
    runNowMutation.isPending ||
    lockMutation.isPending ||
    disconnectMutation.isPending ||
    changePassMutation.isPending ||
    clearRemoteSecretsMutation.isPending

  const isUnlocked = status.phase === 'idle' || status.phase === 'debouncing' || status.phase === 'syncing' || (status.phase === 'error' && Boolean(status.vaultId))
  const isSelfHostedBackend = form.kind === 'webdav' || form.kind === 's3'
  const currentUrl = form.kind === 'webdav' ? form.webdavUrl : form.kind === 's3' ? form.s3Endpoint : ''
  const isHttpUrl = currentUrl.trim().toLowerCase().startsWith('http://')
  const allowHttpEnabled = form.kind === 'webdav' ? form.webdavAllowInsecureHttp : form.kind === 's3' ? form.s3AllowInsecureHttp : false
  const activeCertPin = form.kind === 'webdav' ? form.webdavTrustedCert.trim() : form.kind === 's3' ? form.s3TrustedCert.trim() : ''
  const hasDangerousActive = isSelfHostedBackend && (allowHttpEnabled || activeCertPin.length > 0)
  const credentialConfigured = status.backend?.kind === form.kind ? status.backend.credentialConfigured : false

  const toggleCategory = (key: keyof E2eeSyncCategories, checked: boolean) => {
    const nextCategories: E2eeSyncCategories = { ...status.categories, [key]: checked }
    const backendInput = status.backend ? toBackendInput(emptyBackendForm(status.backend)) : null
    saveConfigMutation.mutate({ categories: nextCategories, backend: backendInput })
  }

  const toggleAutoSync = (checked: boolean) => {
    const backendInput = status.backend ? toBackendInput(emptyBackendForm(status.backend)) : null
    saveConfigMutation.mutate({ autoSync: checked, backend: backendInput })
  }

  const applyDangerConfirm = () => {
    if (!dangerConfirm) return
    if (dangerConfirm.kind === 'http') {
      setForm((prev) =>
        dangerConfirm.target === 'webdav'
          ? { ...prev, webdavAllowInsecureHttp: true }
          : { ...prev, s3AllowInsecureHttp: true },
      )
    } else {
      const normalized = dangerConfirm.fingerprint.trim().toLowerCase()
      setForm((prev) =>
        dangerConfirm.target === 'webdav'
          ? { ...prev, webdavTrustedCert: normalized }
          : { ...prev, s3TrustedCert: normalized },
      )
    }
    setDangerConfirm(null)
  }

  const backendOptions: { value: E2eeBackendKind; label: string }[] = [
    { value: 'webdav', label: 'WebDAV' },
    { value: 's3', label: 'S3' },
    { value: 'githubGist', label: 'GitHub Gist' },
    { value: 'gitee', label: 'Gitee' },
  ]

  const lastSyncFormatted = formatSyncTime(status.lastSyncAt)

  return (
    <SettingsPage>
      {actionError != null && (
        <ErrorNotice message={errorText(actionError)} detail={errorDetail(actionError)} />
      )}
      {noticeText && (
        <div role="status" className="flex items-center gap-2 rounded-xl bg-emerald-500/10 px-4 py-2.5 text-xs text-emerald-700 dark:text-emerald-300">
          <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={2} className="size-4 shrink-0" />
          <span>{noticeText}</span>
        </div>
      )}

      {/* Section 1: Sync Status & Quick Actions */}
      <SettingsGroup
        title={t('syncBackup.statusSection')}
        badge={
          <span
            data-testid="e2ee-sync-phase-badge"
            className={cn('inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium', phaseBadgeStyle(status.phase))}
          >
            {t(`syncBackup.phase_${status.phase}`)}
          </span>
        }
        description={t('syncBackup.statusDescription')}
      >
        <SettingsRow
          label={t('syncBackup.lastSyncLabel')}
          description={
            status.pendingChanges > 0
              ? t('syncBackup.pendingChangesHint', { count: status.pendingChanges })
              : lastSyncFormatted
                ? t('syncBackup.lastSyncAt', { time: lastSyncFormatted })
                : t('syncBackup.neverSynced')
          }
        >
          <div className="flex flex-wrap items-center gap-2">
            {isUnlocked && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy || status.phase === 'syncing'}
                onClick={() => runNowMutation.mutate()}
              >
                <HugeiconsIcon icon={RefreshIcon} strokeWidth={2} className={cn('size-3.5', status.phase === 'syncing' && 'animate-spin motion-reduce:animate-none')} />
                <span>{t('syncBackup.syncNow')}</span>
              </Button>
            )}
          </div>
        </SettingsRow>

        <SettingsRow
          label={t('syncBackup.autoSyncLabel')}
          description={t('syncBackup.autoSyncDescription')}
          htmlFor="e2ee-auto-sync"
        >
          <Switch
            id="e2ee-auto-sync"
            checked={status.autoSync}
            disabled={busy}
            onCheckedChange={toggleAutoSync}
          />
        </SettingsRow>

        {(status.deviceId || status.vaultId || status.remoteUpdatedByDevice || status.remoteAppVersion) && (
          <div
            data-testid="e2ee-status-diagnostics"
            className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2 text-[11px] text-muted-foreground"
          >
            {status.deviceId && (
              <span>{t('syncBackup.statusDeviceId', { device: status.deviceId })}</span>
            )}
            {status.vaultId && (
              <span>{t('syncBackup.statusVaultShortId', { vault: status.vaultId.slice(0, 8) })}</span>
            )}
            {(status.remoteUpdatedByDevice || status.remoteAppVersion) && (
              <span>
                {status.remoteAppVersion
                  ? t('syncBackup.statusRemoteWriterWithVersion', {
                      device: status.remoteUpdatedByDevice ?? '—',
                      version: status.remoteAppVersion,
                    })
                  : t('syncBackup.statusRemoteWriter', {
                      device: status.remoteUpdatedByDevice ?? '—',
                    })}
              </span>
            )}
          </div>
        )}

        {status.lastError && (
          <div className="py-2">
            <ErrorNotice message={status.lastError.message} detail={status.lastError.code} />
          </div>
        )}

        {(status.accountsNeedingOauth.length > 0 ||
          status.accountsNeedingSecurityConfirmation.length > 0 ||
          status.skippedAttachmentsCount > 0 ||
          (importOutcome && (importOutcome.accountsNeedingOauth.length > 0 || importOutcome.accountsNeedingSecurityConfirmation.length > 0))) && (
          <div className="flex flex-col gap-2 py-3 text-xs">
            {status.accountsNeedingOauth.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span>{t('syncBackup.oauthAttention', { accounts: status.accountsNeedingOauth.join('、') })}</span>
              </div>
            )}
            {status.accountsNeedingSecurityConfirmation.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                <HugeiconsIcon icon={Shield01Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span>{t('syncBackup.securityAttention', { accounts: status.accountsNeedingSecurityConfirmation.join('、') })}</span>
              </div>
            )}
            {status.skippedAttachmentsCount > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-muted px-3 py-2 text-muted-foreground">
                <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span>{t('syncBackup.skippedAttachments', { count: status.skippedAttachmentsCount })}</span>
              </div>
            )}
          </div>
        )}
      </SettingsGroup>

      {/* Section 2: Cloud Storage & Encryption Key */}
      <SettingsGroup
        title={t('syncBackup.storageSection')}
        description={t('syncBackup.storageDescription')}
        badge={
          hasDangerousActive ? (
            <span data-testid="e2ee-dangerous-badge" className="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300">
              <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="size-3" />
              {t('syncBackup.dangerousActiveBadge')}
            </span>
          ) : undefined
        }
      >
        <SettingsRow label={t('syncBackup.backendKindLabel')}>
          <SettingsSegmentedControl
            ariaLabel={t('syncBackup.backendKindLabel')}
            value={form.kind}
            options={backendOptions}
            disabled={busy}
            onChange={(nextKind) => {
              setTestResult(null)
              setForm((prev) => ({ ...prev, kind: nextKind }))
            }}
          />
        </SettingsRow>

        {form.kind === 'webdav' && (
          <>
            <SettingsRow label={t('syncBackup.webdavUrlLabel')} htmlFor="e2ee-webdav-url">
              <Input
                id="e2ee-webdav-url"
                className="w-64"
                value={form.webdavUrl}
                placeholder="https://dav.example.com/dav/"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => {
                  const nextUrl = e.target.value
                  setForm((prev) => ({
                    ...prev,
                    webdavUrl: nextUrl,
                    webdavAllowInsecureHttp: nextUrl.trim().toLowerCase().startsWith('http://') ? prev.webdavAllowInsecureHttp : false,
                  }))
                }}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.webdavPathLabel')} htmlFor="e2ee-webdav-path">
              <Input
                id="e2ee-webdav-path"
                className="w-64"
                value={form.webdavRemotePath}
                placeholder="mailx/mailx-sync.v1.json"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, webdavRemotePath: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.usernameLabel')} htmlFor="e2ee-webdav-user">
              <Input
                id="e2ee-webdav-user"
                className="w-56"
                value={form.webdavUsername}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, webdavUsername: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow
              label={t('syncBackup.passwordLabel')}
              htmlFor="e2ee-webdav-password"
              description={credentialConfigured ? t('syncBackup.credentialSavedHint') : undefined}
            >
              <Input
                id="e2ee-webdav-password"
                type="password"
                className="w-56"
                value={form.webdavPassword}
                placeholder={credentialConfigured ? t('syncBackup.credentialPlaceholderSaved') : t('syncBackup.credentialPlaceholder')}
                autoComplete="off"
                onChange={(e) =>
                  setForm((prev) => ({
                    ...prev,
                    webdavPassword: e.target.value,
                    webdavPasswordDirty: true,
                  }))
                }
              />
            </SettingsRow>
          </>
        )}

        {form.kind === 's3' && (
          <>
            <SettingsRow label={t('syncBackup.s3EndpointLabel')} htmlFor="e2ee-s3-endpoint">
              <Input
                id="e2ee-s3-endpoint"
                className="w-64"
                value={form.s3Endpoint}
                placeholder="https://s3.example.com"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => {
                  const nextUrl = e.target.value
                  setForm((prev) => ({
                    ...prev,
                    s3Endpoint: nextUrl,
                    s3AllowInsecureHttp: nextUrl.trim().toLowerCase().startsWith('http://') ? prev.s3AllowInsecureHttp : false,
                  }))
                }}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.s3RegionLabel')} htmlFor="e2ee-s3-region">
              <Input
                id="e2ee-s3-region"
                className="w-40"
                value={form.s3Region}
                placeholder="auto"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, s3Region: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.s3BucketLabel')} htmlFor="e2ee-s3-bucket">
              <Input
                id="e2ee-s3-bucket"
                className="w-56"
                value={form.s3Bucket}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, s3Bucket: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.s3PrefixLabel')} htmlFor="e2ee-s3-prefix">
              <Input
                id="e2ee-s3-prefix"
                className="w-56"
                value={form.s3Prefix}
                placeholder="mailx"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, s3Prefix: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.s3AccessKeyLabel')} htmlFor="e2ee-s3-ak">
              <Input
                id="e2ee-s3-ak"
                className="w-56"
                value={form.s3AccessKeyId}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, s3AccessKeyId: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow
              label={t('syncBackup.s3SecretKeyLabel')}
              htmlFor="e2ee-s3-sk"
              description={credentialConfigured ? t('syncBackup.credentialSavedHint') : undefined}
            >
              <Input
                id="e2ee-s3-sk"
                type="password"
                className="w-56"
                value={form.s3SecretAccessKey}
                placeholder={credentialConfigured ? t('syncBackup.credentialPlaceholderSaved') : t('syncBackup.credentialPlaceholder')}
                autoComplete="off"
                onChange={(e) =>
                  setForm((prev) => ({
                    ...prev,
                    s3SecretAccessKey: e.target.value,
                    s3SecretDirty: true,
                  }))
                }
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.s3PathStyleLabel')} htmlFor="e2ee-s3-path-style">
              <Switch
                id="e2ee-s3-path-style"
                checked={form.s3PathStyle}
                onCheckedChange={(checked) => setForm((prev) => ({ ...prev, s3PathStyle: checked }))}
              />
            </SettingsRow>
          </>
        )}

        {(form.kind === 'githubGist' || form.kind === 'gitee') && (
          <>
            <SettingsRow
              label={t('syncBackup.gistTokenLabel')}
              htmlFor="e2ee-gist-token"
              description={credentialConfigured ? t('syncBackup.credentialSavedHint') : t('syncBackup.gistTokenHint')}
            >
              <Input
                id="e2ee-gist-token"
                type="password"
                className="w-64"
                value={form.gistToken}
                placeholder={credentialConfigured ? t('syncBackup.credentialPlaceholderSaved') : t('syncBackup.credentialPlaceholder')}
                autoComplete="off"
                onChange={(e) =>
                  setForm((prev) => ({
                    ...prev,
                    gistToken: e.target.value,
                    gistTokenDirty: true,
                  }))
                }
              />
            </SettingsRow>
            <SettingsRow
              label={t('syncBackup.gistIdLabel')}
              htmlFor="e2ee-gist-id"
              description={t('syncBackup.gistIdHint')}
            >
              <Input
                id="e2ee-gist-id"
                className="w-64"
                value={form.gistId}
                placeholder={t('syncBackup.gistIdPlaceholder')}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, gistId: e.target.value }))}
              />
            </SettingsRow>
            <SettingsRow label={t('syncBackup.gistFilenameLabel')} htmlFor="e2ee-gist-filename">
              <Input
                id="e2ee-gist-filename"
                className="w-64"
                value={form.gistFilename}
                placeholder="mailx-sync.v1.json"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => setForm((prev) => ({ ...prev, gistFilename: e.target.value }))}
              />
            </SettingsRow>
          </>
        )}

        {/* Dangerous Options — strictly WebDAV & S3 self-hosted servers only */}
        {isSelfHostedBackend && isHttpUrl && (
          <SettingsRow
            label={t('syncBackup.allowHttpLabel')}
            description={t('syncBackup.allowHttpDescription')}
            htmlFor="e2ee-allow-http"
          >
            <Switch
              id="e2ee-allow-http"
              checked={allowHttpEnabled}
              onCheckedChange={(checked) => {
                if (checked) {
                  setDangerConfirm({ kind: 'http', target: form.kind === 'webdav' ? 'webdav' : 's3' })
                } else {
                  setForm((prev) =>
                    prev.kind === 'webdav'
                      ? { ...prev, webdavAllowInsecureHttp: false }
                      : { ...prev, s3AllowInsecureHttp: false },
                  )
                }
              }}
            />
          </SettingsRow>
        )}

        {isSelfHostedBackend && !isHttpUrl && (
          <SettingsRow
            label={t('syncBackup.trustedCertLabel')}
            description={
              activeCertPin
                ? t('syncBackup.trustedCertActive', { fingerprint: `${activeCertPin.slice(0, 16)}…` })
                : t('syncBackup.trustedCertDescription')
            }
          >
            <div className="flex items-center gap-2">
              {activeCertPin ? (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() =>
                    setForm((prev) =>
                      prev.kind === 'webdav'
                        ? { ...prev, webdavTrustedCert: '' }
                        : { ...prev, s3TrustedCert: '' },
                    )
                  }
                >
                  {t('syncBackup.clearTrustedCert')}
                </Button>
              ) : (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    setCertDraft(testResult?.certificateRejected?.sha256 ?? '')
                    setDangerConfirm({
                      kind: 'cert',
                      target: form.kind === 'webdav' ? 'webdav' : 's3',
                      fingerprint: testResult?.certificateRejected?.sha256 ?? '',
                    })
                  }}
                >
                  {t('syncBackup.configureTrustedCert')}
                </Button>
              )}
            </div>
          </SettingsRow>
        )}

        {/* Save & Test Connection */}
        <SettingsRow label={t('syncBackup.connectionActionsLabel')}>
          <div className="flex flex-wrap items-center gap-2">
            <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => testMutation.mutate()}>
              {testMutation.isPending ? t('syncBackup.testing') : t('syncBackup.testConnection')}
            </Button>
            <Button type="button" size="sm" disabled={busy} onClick={() => saveConfigMutation.mutate(undefined)}>
              {saveConfigMutation.isPending ? t('syncBackup.saving') : t('syncBackup.saveConfig')}
            </Button>
          </div>
        </SettingsRow>

        {testResult && (
          <div className="py-2 text-xs">
            {testResult.reachable ? (
              testResult.remoteIncompatibleFormat ? (
                <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                  <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                  <span>
                    {t('syncBackup.testRemoteIncompatible', {
                      formatVersion: testResult.remoteFormatVersion ?? 0,
                      appVersion: testResult.remoteAppVersion ?? '—',
                    })}
                  </span>
                </div>
              ) : (
                <div className="flex items-center gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-emerald-700 dark:text-emerald-300">
                  <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={2} className="size-4 shrink-0" />
                  <span>
                    {testResult.remoteVaultExists
                      ? testResult.remoteAppVersion
                        ? t('syncBackup.testReachableExistingWithMeta', {
                            version: testResult.remoteAppVersion,
                            time: formatEpochMs(testResult.remoteUpdatedAtMs) ?? '—',
                          })
                        : t('syncBackup.testReachableExisting')
                      : t('syncBackup.testReachableEmpty')}
                  </span>
                </div>
              )
            ) : (
              <div className="flex flex-col gap-2">
                <ErrorNotice
                  message={testResult.error?.message ?? t('syncBackup.testFailed')}
                  detail={testResult.certificateRejected ? `SHA-256: ${testResult.certificateRejected.sha256}` : testResult.error?.code}
                />
                {testResult.certificateRejected && isSelfHostedBackend && (
                  <div className="flex justify-end">
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => {
                        const fp = testResult.certificateRejected!.sha256
                        setCertDraft(fp)
                        setDangerConfirm({
                          kind: 'cert',
                          target: form.kind === 'webdav' ? 'webdav' : 's3',
                          fingerprint: fp,
                        })
                      }}
                    >
                      {t('syncBackup.trustThisCertificate')}
                    </Button>
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </SettingsGroup>

      {/* Independent Sync Network Route (Collapsible) */}
      <SettingsDisclosure
        title={t('syncBackup.networkDisclosureTitle')}
        summary={route.kind === 'direct' ? t('translationNetworkDirect') : `${route.proxyKind.toUpperCase()} ${route.host}:${route.port}`}
      >
        <ProxyRows
          idPrefix="e2eeSync"
          route={route}
          networkDescription={t('syncBackup.networkDescription')}
          onRouteChange={(nextRoute) => {
            setRoute(nextRoute)
            if (status.backend) {
              saveConfigMutation.mutate({ nextRoute, backend: toBackendInput(form) })
            }
          }}
          password={(hasUsername) => (
            <ProxyPasswordFields
              id="e2eeSync.proxyPassword"
              hasUsername={hasUsername}
              configured={status.routePasswordConfigured}
              onSave={async (value) => {
                const nextPw: SecretUpdate = { action: 'replace', value }
                setRoutePasswordUpdate(nextPw)
                await saveConfigMutation.mutateAsync({
                  nextRoute: route,
                  nextRoutePassword: nextPw,
                  backend: status.backend ? toBackendInput(form) : null,
                })
              }}
              onRemove={async () => {
                const nextPw: SecretUpdate = { action: 'replace', value: '' }
                setRoutePasswordUpdate(nextPw)
                await saveConfigMutation.mutateAsync({
                  nextRoute: route,
                  nextRoutePassword: nextPw,
                  backend: status.backend ? toBackendInput(form) : null,
                })
              }}
            />
          )}
        />
      </SettingsDisclosure>

      {/* Encryption Passphrase / Vault Lifecycle */}
      {status.backend && (
        <SettingsGroup
          title={t('syncBackup.vaultSection')}
          description={t('syncBackup.vaultDescription')}
        >
          {!isUnlocked ? (
            <>
              <SettingsRow label={t('syncBackup.passphraseLabel')} htmlFor="e2ee-passphrase">
                <Input
                  id="e2ee-passphrase"
                  type="password"
                  className="w-64"
                  value={passphrase}
                  placeholder={t('syncBackup.passphrasePlaceholder')}
                  autoComplete="off"
                  onChange={(e) => setPassphrase(e.target.value)}
                />
              </SettingsRow>
              {!status.vaultId && (
                <SettingsRow label={t('syncBackup.confirmPassphraseLabel')} htmlFor="e2ee-passphrase-confirm">
                  <Input
                    id="e2ee-passphrase-confirm"
                    type="password"
                    className="w-64"
                    value={confirmPassphrase}
                    placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
                    autoComplete="off"
                    onChange={(e) => setConfirmPassphrase(e.target.value)}
                  />
                </SettingsRow>
              )}
              <SettingsRow label={t('syncBackup.vaultActionLabel')}>
                <Button
                  type="button"
                  size="sm"
                  disabled={
                    busy ||
                    passphrase.length === 0 ||
                    (!status.vaultId && passphrase !== confirmPassphrase)
                  }
                  onClick={() => setupUnlockMutation.mutate({ pass: passphrase, strategy: null })}
                >
                  {status.vaultId ? t('syncBackup.unlockButton') : t('syncBackup.setupOrJoinButton')}
                </Button>
              </SettingsRow>
            </>
          ) : (
            <SettingsRow label={t('syncBackup.vaultReadyLabel')} description={t('syncBackup.vaultReadyDescription')}>
              <div className="flex flex-wrap items-center gap-2">
                <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => setChangePassOpen(true)}>
                  {t('syncBackup.changePassphrase')}
                </Button>
                <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => lockMutation.mutate()}>
                  {t('syncBackup.lockDevice')}
                </Button>
                <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => disconnectMutation.mutate()}>
                  {t('syncBackup.disconnect')}
                </Button>
              </div>
            </SettingsRow>
          )}
        </SettingsGroup>
      )}

      {/* Section 3: 5 Sync Scope Categories */}
      <SettingsGroup
        title={t('syncBackup.categoriesSection')}
        description={t('syncBackup.categoriesDescription')}
      >
        <SettingsRow
          label={t('syncBackup.catAccounts')}
          description={t('syncBackup.catAccountsDesc')}
          htmlFor="e2ee-cat-accounts"
        >
          <Switch
            id="e2ee-cat-accounts"
            checked={status.categories.accounts}
            disabled={busy}
            onCheckedChange={(checked) => toggleCategory('accounts', checked)}
          />
        </SettingsRow>

        <SettingsRow
          label={t('syncBackup.catSecrets')}
          description={t('syncBackup.catSecretsDesc')}
          htmlFor="e2ee-cat-secrets"
        >
          <div className="flex items-center gap-2">
            {isUnlocked && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => clearRemoteSecretsMutation.mutate()}
              >
                {t('syncBackup.clearRemoteSecrets')}
              </Button>
            )}
            <Switch
              id="e2ee-cat-secrets"
              checked={status.categories.secrets}
              disabled={busy}
              onCheckedChange={(checked) => toggleCategory('secrets', checked)}
            />
          </div>
        </SettingsRow>

        <SettingsRow
          label={t('syncBackup.catComposeAssets')}
          description={t('syncBackup.catComposeAssetsDesc')}
          htmlFor="e2ee-cat-compose"
        >
          <Switch
            id="e2ee-cat-compose"
            checked={status.categories.composeAssets}
            disabled={busy}
            onCheckedChange={(checked) => toggleCategory('composeAssets', checked)}
          />
        </SettingsRow>

        <SettingsRow
          label={t('syncBackup.catOrganize')}
          description={t('syncBackup.catOrganizeDesc')}
          htmlFor="e2ee-cat-organize"
        >
          <Switch
            id="e2ee-cat-organize"
            checked={status.categories.organize}
            disabled={busy}
            onCheckedChange={(checked) => toggleCategory('organize', checked)}
          />
        </SettingsRow>

        <SettingsRow
          label={t('syncBackup.catPreferences')}
          description={t('syncBackup.catPreferencesDesc')}
          htmlFor="e2ee-cat-preferences"
        >
          <Switch
            id="e2ee-cat-preferences"
            checked={status.categories.preferences}
            disabled={busy}
            onCheckedChange={(checked) => toggleCategory('preferences', checked)}
          />
        </SettingsRow>
      </SettingsGroup>

      {/* Section 4: Offline Encrypted `.mailxbak` Backup (Desktop Native Dialogs) */}
      {supports('nativeSaveDialog') && (
        <SettingsGroup
          title={t('syncBackup.backupSection')}
          description={t('syncBackup.backupDescription')}
        >
          <SettingsRow
            label={t('syncBackup.exportBackupLabel')}
            description={t('syncBackup.exportBackupDesc')}
          >
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={exportBackupMutation.isPending}
              onClick={() => setExportDialogOpen(true)}
            >
              <HugeiconsIcon icon={FolderExportIcon} strokeWidth={2} className="size-4" />
              <span>{t('syncBackup.exportBackupButton')}</span>
            </Button>
          </SettingsRow>

          <SettingsRow
            label={t('syncBackup.importBackupLabel')}
            description={t('syncBackup.importBackupDesc')}
          >
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={pickBackupMutation.isPending}
              onClick={() => pickBackupMutation.mutate()}
            >
              <HugeiconsIcon icon={Download04Icon} strokeWidth={2} className="size-4" />
              <span>{t('syncBackup.importBackupButton')}</span>
            </Button>
          </SettingsRow>
        </SettingsGroup>
      )}

      {/* Dangerous Connection Option Confirmation Dialog (WebDAV/S3 only) */}
      <Dialog open={dangerConfirm !== null} onOpenChange={(open) => !open && setDangerConfirm(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2 text-amber-600 dark:text-amber-400">
              <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="size-5" />
              <span>
                {dangerConfirm?.kind === 'http'
                  ? t('syncBackup.dangerHttpTitle')
                  : t('syncBackup.dangerCertTitle')}
              </span>
            </DialogTitle>
            <DialogDescription>
              {dangerConfirm?.kind === 'http'
                ? t('syncBackup.dangerHttpWarning')
                : t('syncBackup.dangerCertWarning')}
            </DialogDescription>
          </DialogHeader>
          {dangerConfirm?.kind === 'cert' && (
            <div className="flex flex-col gap-1.5">
              <label htmlFor="e2ee-cert-input" className="text-xs font-medium text-muted-foreground">
                {t('syncBackup.certFingerprintLabel')}
              </label>
              <Input
                id="e2ee-cert-input"
                value={certDraft}
                placeholder="64 位 SHA-256 十六进制指纹"
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => {
                  const val = e.target.value
                  setCertDraft(val)
                  setDangerConfirm({ ...dangerConfirm, fingerprint: val })
                }}
              />
            </div>
          )}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={() => setDangerConfirm(null)}>
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              disabled={dangerConfirm?.kind === 'cert' && !/^[0-9a-fA-F]{64}$/.test(certDraft.trim())}
              onClick={applyDangerConfirm}
            >
              {t('syncBackup.dangerConfirmButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* First-Join Merge Preview Confirmation Dialog */}
      <Dialog
        open={mergePreview !== null}
        onOpenChange={(open) => !open && !setupUnlockMutation.isPending && setMergePreview(null)}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.mergePreviewTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.mergePreviewDesc')}</DialogDescription>
          </DialogHeader>
          {mergePreview && (
            <div className="flex flex-col gap-3 text-sm">
              {actionError != null && (
                <ErrorNotice message={errorText(actionError)} detail={errorDetail(actionError)} />
              )}
              <MergePreviewDetails preview={mergePreview} />
              {mergePreview.duplicateAccountEmails.length > 0 && (
                <p className="rounded-lg bg-amber-500/10 px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                  {t('syncBackup.previewDuplicates', { emails: mergePreview.duplicateAccountEmails.join('、') })}
                </p>
              )}
              {mergePreview.staleDeviceWarning && (
                <p className="rounded-lg bg-amber-500/10 px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                  {t('syncBackup.previewStaleWarning')}
                </p>
              )}
              <SettingsSegmentedControl
                ariaLabel={t('syncBackup.mergeStrategyLabel')}
                value={mergeStrategy}
                options={[
                  { value: 'merge', label: t('syncBackup.strategyMerge') },
                  { value: 'preferRemote', label: t('syncBackup.strategyPreferRemote') },
                  { value: 'preferLocal', label: t('syncBackup.strategyPreferLocal') },
                ]}
                onChange={setMergeStrategy}
              />
            </div>
          )}
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              disabled={setupUnlockMutation.isPending}
              onClick={() => setMergePreview(null)}
            >
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              disabled={setupUnlockMutation.isPending}
              onClick={() =>
                setupUnlockMutation.mutate({
                  pass: pendingUnlockPassphrase,
                  strategy: mergeStrategy,
                })
              }
            >
              {setupUnlockMutation.isPending ? t('syncBackup.phase_syncing') : t('syncBackup.confirmMergeButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Change Passphrase Dialog */}
      <Dialog open={changePassOpen} onOpenChange={setChangePassOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.changePassphrase')}</DialogTitle>
            <DialogDescription>{t('syncBackup.changePassphraseDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            <Input
              type="password"
              value={currentPass}
              placeholder={t('syncBackup.currentPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setCurrentPass(e.target.value)}
            />
            <Input
              type="password"
              value={nextPass}
              placeholder={t('syncBackup.newPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setNextPass(e.target.value)}
            />
            <Input
              type="password"
              value={nextPassConfirm}
              placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setNextPassConfirm(e.target.value)}
            />
          </div>
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={() => setChangePassOpen(false)}>
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              disabled={changePassMutation.isPending || nextPass.length === 0 || nextPass !== nextPassConfirm}
              onClick={() => changePassMutation.mutate()}
            >
              {t('syncBackup.confirmButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Export Local Encrypted Backup Dialog */}
      <Dialog open={exportDialogOpen} onOpenChange={setExportDialogOpen}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.exportBackupLabel')}</DialogTitle>
            <DialogDescription>{t('syncBackup.exportDialogDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            <Input
              type="password"
              value={exportPass}
              placeholder={t('syncBackup.backupPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setExportPass(e.target.value)}
            />
            <Input
              type="password"
              value={exportPassConfirm}
              placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setExportPassConfirm(e.target.value)}
            />
            <label className="flex items-start gap-2 text-xs">
              <Checkbox
                checked={exportIncludeSecrets}
                onCheckedChange={(checked) => setExportIncludeSecrets(checked === true)}
              />
              <span className="leading-relaxed text-muted-foreground">
                {t('syncBackup.exportIncludeSecrets')}
              </span>
            </label>
          </div>
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={() => setExportDialogOpen(false)}>
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              disabled={exportBackupMutation.isPending || exportPass.length === 0 || exportPass !== exportPassConfirm}
              onClick={() => exportBackupMutation.mutate()}
            >
              {t('syncBackup.exportBackupButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Import Local Encrypted Backup Dialog */}
      <Dialog open={pickedBackup !== null} onOpenChange={(open) => !open && setPickedBackup(null)}>
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.importBackupLabel')}</DialogTitle>
            <DialogDescription>
              {pickedBackup
                ? t('syncBackup.importFileMeta', {
                    name: pickedBackup.fileName,
                    size: formatByteSize(pickedBackup.sizeBytes),
                  })
                : ''}
            </DialogDescription>
          </DialogHeader>
          {!importPreview ? (
            <div className="flex flex-col gap-3">
              <Input
                type="password"
                value={importPass}
                placeholder={t('syncBackup.backupPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setImportPass(e.target.value)}
              />
            </div>
          ) : (
            <div className="flex flex-col gap-3 text-sm">
              <MergePreviewDetails preview={importPreview} />
              <SettingsSegmentedControl
                ariaLabel={t('syncBackup.mergeStrategyLabel')}
                value={importStrategy}
                options={[
                  { value: 'merge', label: t('syncBackup.strategyMerge') },
                  { value: 'preferRemote', label: t('syncBackup.strategyPreferRemote') },
                  { value: 'preferLocal', label: t('syncBackup.strategyPreferLocal') },
                ]}
                onChange={setImportStrategy}
              />
            </div>
          )}
          <DialogFooter>
            <Button type="button" variant="ghost" onClick={() => setPickedBackup(null)}>
              {t('syncBackup.cancel')}
            </Button>
            {!importPreview ? (
              <Button
                type="button"
                disabled={previewBackupMutation.isPending || importPass.length === 0}
                onClick={() => previewBackupMutation.mutate()}
              >
                {t('syncBackup.decryptPreviewButton')}
              </Button>
            ) : (
              <Button
                type="button"
                disabled={importBackupMutation.isPending}
                onClick={() => importBackupMutation.mutate()}
              >
                {t('syncBackup.confirmImportButton')}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </SettingsPage>
  )
}
