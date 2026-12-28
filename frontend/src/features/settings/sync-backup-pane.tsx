import { useEffect, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, CheckmarkCircle02Icon, CloudSyncIcon, Shield01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { writeClipboardText } from '@/lib/clipboard'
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
import { errorText } from '@/i18n/errors'
import { supports } from '@/lib/host/capabilities'
import type { MailxClient } from '@/lib/mailx-client'
import { e2eeSyncKeys, invalidateSyncedCaches } from '@/lib/query-client'
import { recoveryKeyText } from '@/lib/recovery-key'
import { cn } from '@/lib/utils'
import { ProxyPasswordFields, ProxyRows } from './proxy-rows'
import { formatServiceRouteSummary } from './route-summary'
import { useSettings } from './settings-queries'
import {
  SettingsDisclosure,
  SettingsGroup,
  SettingsLoadError,
  SettingsPage,
  SettingsRow,
  SettingsSegmentedControl,
} from './settings-layout'

const DEFAULT_GIST_FILENAME = 'mailx-sync.v1.json'
const DEFAULT_REPO_FILE_PATH = 'mailx/mailx-sync.v1.json'

function isOfficialManagedUrl(kind: E2eeBackendKind, rawUrl: string): boolean {
  if (kind === 'webdav' || kind === 's3') return false
  const trimmed = rawUrl.trim()
  if (!trimmed) return true
  let host: string
  try {
    host = new URL(trimmed).hostname.toLowerCase()
  } catch {
    return false
  }
  const matches = (domain: string) => host === domain || host.endsWith(`.${domain}`)
  if (kind === 'githubGist') return matches('github.com')
  if (kind === 'gitee') return matches('gitee.com')
  if (kind === 'gitea') return matches('gitea.com')
  if (kind === 'gitlab') return matches('gitlab.com')
  return matches('cnb.cool') || matches('cnb.build')
}

function defaultManagedUrl(kind: E2eeBackendKind): string {
  if (kind === 'githubGist') return 'https://api.github.com'
  if (kind === 'gitee') return 'https://gitee.com/api/v5'
  if (kind === 'gitea') return 'https://gitea.com'
  if (kind === 'gitlab') return 'https://gitlab.com'
  if (kind === 'cnb') return 'https://cnb.cool'
  return ''
}

type BackendFormState = {
  kind: E2eeBackendKind
  // Shared self-hosted dangerous options (only valid for non-official hosts)
  allowInsecureHttp: boolean
  trustedCert: string
  // WebDAV
  webdavUrl: string
  webdavRemotePath: string
  webdavUsername: string
  webdavPassword: string
  webdavPasswordDirty: boolean
  // S3
  s3Endpoint: string
  s3Region: string
  s3Bucket: string
  s3Prefix: string
  s3AccessKeyId: string
  s3SecretAccessKey: string
  s3SecretDirty: boolean
  s3PathStyle: boolean
  // GitHub Gist / Gitee
  gistId: string
  gistFilename: string
  gistApiUrl: string
  gistToken: string
  gistTokenDirty: boolean
  // Gitea / GitLab / CNB repositories
  repoServerUrl: string
  repoSlug: string
  repoFilePath: string
  repoToken: string
  repoTokenDirty: boolean
}

function emptyBackendForm(summary: E2eeBackendSummary | null, fallbackKind: E2eeBackendKind = 'webdav'): BackendFormState {
  const base: BackendFormState = {
    kind: summary?.kind ?? fallbackKind,
    allowInsecureHttp: false,
    trustedCert: '',
    webdavUrl: '',
    webdavRemotePath: DEFAULT_REPO_FILE_PATH,
    webdavUsername: '',
    webdavPassword: '',
    webdavPasswordDirty: false,
    s3Endpoint: '',
    s3Region: '',
    s3Bucket: '',
    s3Prefix: 'mailx',
    s3AccessKeyId: '',
    s3SecretAccessKey: '',
    s3SecretDirty: false,
    s3PathStyle: true,
    gistId: '',
    gistFilename: DEFAULT_GIST_FILENAME,
    gistApiUrl: '',
    gistToken: '',
    gistTokenDirty: false,
    repoServerUrl: '',
    repoSlug: '',
    repoFilePath: DEFAULT_REPO_FILE_PATH,
    repoToken: '',
    repoTokenDirty: false,
  }
  if (!summary) return base
  if (summary.kind === 'webdav') {
    return {
      ...base,
      kind: 'webdav',
      webdavUrl: summary.url,
      webdavRemotePath: summary.remotePath,
      webdavUsername: summary.username,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCert: summary.trustedCertificate ?? '',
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
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCert: summary.trustedCertificate ?? '',
    }
  }
  if (summary.kind === 'githubGist' || summary.kind === 'gitee') {
    return {
      ...base,
      kind: summary.kind,
      gistId: summary.gistId,
      gistFilename: summary.filename || DEFAULT_GIST_FILENAME,
      gistApiUrl: summary.apiUrl,
      allowInsecureHttp: summary.allowInsecureHttp,
      trustedCert: summary.trustedCertificate ?? '',
    }
  }
  return {
    ...base,
    kind: summary.kind,
    repoServerUrl: summary.serverUrl,
    repoSlug: summary.repo,
    repoFilePath: summary.filePath || DEFAULT_REPO_FILE_PATH,
    allowInsecureHttp: summary.allowInsecureHttp,
    trustedCert: summary.trustedCertificate ?? '',
  }
}

function toBackendInput(form: BackendFormState): E2eeBackendConfigInput {
  const secretOf = (value: string, dirty: boolean): SecretUpdate =>
    dirty ? { action: 'replace', value } : { action: 'keep' }
  const normalizedCert = form.trustedCert.trim().toLowerCase() || null

  if (form.kind === 'webdav') {
    return {
      kind: 'webdav',
      url: form.webdavUrl.trim(),
      remotePath: form.webdavRemotePath.trim(),
      username: form.webdavUsername.trim(),
      password: secretOf(form.webdavPassword, form.webdavPasswordDirty),
      allowInsecureHttp: form.allowInsecureHttp,
      trustedCertificate: normalizedCert,
    }
  }
  if (form.kind === 's3') {
    return {
      kind: 's3',
      endpoint: form.s3Endpoint.trim(),
      region: form.s3Region.trim(),
      bucket: form.s3Bucket.trim(),
      prefix: form.s3Prefix.trim(),
      accessKeyId: form.s3AccessKeyId.trim(),
      secretAccessKey: secretOf(form.s3SecretAccessKey, form.s3SecretDirty),
      pathStyle: form.s3PathStyle,
      allowInsecureHttp: form.allowInsecureHttp,
      trustedCertificate: normalizedCert,
    }
  }
  if (form.kind === 'githubGist' || form.kind === 'gitee') {
    const official = isOfficialManagedUrl(form.kind, form.gistApiUrl)
    return {
      kind: form.kind,
      gistId: form.gistId.trim(),
      filename: form.gistFilename.trim() || DEFAULT_GIST_FILENAME,
      apiUrl: form.gistApiUrl.trim(),
      token: secretOf(form.gistToken, form.gistTokenDirty),
      allowInsecureHttp: official ? false : form.allowInsecureHttp,
      trustedCertificate: official ? null : normalizedCert,
    }
  }
  const official = isOfficialManagedUrl(form.kind, form.repoServerUrl)
  return {
    kind: form.kind,
    serverUrl: form.repoServerUrl.trim(),
    repo: form.repoSlug.trim(),
    filePath: form.repoFilePath.trim() || DEFAULT_REPO_FILE_PATH,
    token: secretOf(form.repoToken, form.repoTokenDirty),
    allowInsecureHttp: official ? false : form.allowInsecureHttp,
    trustedCertificate: official ? null : normalizedCert,
  }
}

function backendHasDangerousOption(summary: E2eeBackendSummary | null): boolean {
  if (!summary) return false
  return summary.allowInsecureHttp || Boolean(summary.trustedCertificate?.trim())
}

function phaseBadgeStyle(phase: E2eeSyncPhase): string {
  switch (phase) {
    case 'syncing':
      return 'bg-sky-500/12 text-sky-700 dark:text-sky-300'
    case 'idle':
      return 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300'
    case 'debouncing':
    case 'locked':
      return 'bg-amber-500/12 text-amber-700 dark:text-amber-300'
    case 'error':
      return 'bg-destructive/12 text-destructive'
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

function ModalField({
  id,
  label,
  hint,
  children,
}: {
  id: string
  label: string
  hint?: string
  children: React.ReactNode
}) {
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="text-xs font-medium text-foreground">
        {label}
      </label>
      {children}
      {hint && <p className="text-[11px] leading-relaxed text-muted-foreground">{hint}</p>}
    </div>
  )
}

type PendingDangerConfirm =
  | { kind: 'http' }
  | { kind: 'cert'; fingerprint: string }

const PROVIDER_BUTTONS: {
  kind: E2eeBackendKind
  key:
    | 'providerWebdavShort'
    | 'providerS3Short'
    | 'providerGithubShort'
    | 'providerGiteeShort'
    | 'providerGiteaShort'
    | 'providerGitlabShort'
    | 'providerCnbShort'
}[] = [
  { kind: 'webdav', key: 'providerWebdavShort' },
  { kind: 's3', key: 'providerS3Short' },
  { kind: 'githubGist', key: 'providerGithubShort' },
  { kind: 'gitee', key: 'providerGiteeShort' },
  { kind: 'gitea', key: 'providerGiteaShort' },
  { kind: 'gitlab', key: 'providerGitlabShort' },
  { kind: 'cnb', key: 'providerCnbShort' },
]

export function SyncBackupPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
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
  const [actionError, setActionError] = useState<unknown>(null)
  const [noticeText, setNoticeText] = useState<string | null>(null)

  // One-step provider setup modal state
  const [providerModalKind, setProviderModalKind] = useState<E2eeBackendKind | null>(null)
  const [modalForm, setModalForm] = useState<BackendFormState>(() => emptyBackendForm(null))
  const [modalRoute, setModalRoute] = useState<ServiceRoute>({ kind: 'inherit' })
  const [modalRoutePassword, setModalRoutePassword] = useState<SecretUpdate>({ action: 'keep' })
  const [modalRoutePwVersion, setModalRoutePwVersion] = useState(0)
  const [modalPassphrase, setModalPassphrase] = useState('')
  const [modalPassphraseConfirm, setModalPassphraseConfirm] = useState('')
  const [modalError, setModalError] = useState<unknown>(null)
  const [modalTestResult, setModalTestResult] = useState<E2eeConnectionTestResult | null>(null)

  // Dangerous connection confirmation dialog (WebDAV/S3 only)
  const [dangerConfirm, setDangerConfirm] = useState<PendingDangerConfirm | null>(null)
  const [certDraft, setCertDraft] = useState('')

  // Unlock & first-join merge preview dialogs
  const [unlockDialogOpen, setUnlockDialogOpen] = useState(false)
  const [unlockPassphrase, setUnlockPassphrase] = useState('')
  const [unlockError, setUnlockError] = useState<unknown>(null)
  const [mergePreview, setMergePreview] = useState<E2eeMergePreview | null>(null)
  const [mergeStrategy, setMergeStrategy] = useState<E2eeMergeStrategy>('merge')
  const [pendingUnlockPassphrase, setPendingUnlockPassphrase] = useState('')
  const [mergeError, setMergeError] = useState<unknown>(null)

  // Restore from remote confirmation dialog
  const [restoreRemoteOpen, setRestoreRemoteOpen] = useState(false)
  const [restoreRemoteError, setRestoreRemoteError] = useState<unknown>(null)

  // Change passphrase dialog
  const [changePassOpen, setChangePassOpen] = useState(false)
  const [currentPass, setCurrentPass] = useState('')
  const [nextPass, setNextPass] = useState('')
  const [nextPassConfirm, setNextPassConfirm] = useState('')
  const [changePassError, setChangePassError] = useState<unknown>(null)

  // Recovery key: viewing it (passphrase first) and resetting a forgotten passphrase
  const [recoveryOpen, setRecoveryOpen] = useState(false)
  const [recoveryIsFirstSetup, setRecoveryIsFirstSetup] = useState(false)
  const [recoveryPass, setRecoveryPass] = useState('')
  const [recoveryWords, setRecoveryWords] = useState<string[] | null>(null)
  const [recoveryCopyState, setRecoveryCopyState] = useState<'idle' | 'copied' | 'failed'>('idle')
  const [recoverySaved, setRecoverySaved] = useState(false)
  const [recoveryError, setRecoveryError] = useState<unknown>(null)
  const [resetPassOpen, setResetPassOpen] = useState(false)
  const [resetRecoveryKey, setResetRecoveryKey] = useState('')
  const [resetNextPass, setResetNextPass] = useState('')
  const [resetNextPassConfirm, setResetNextPassConfirm] = useState('')
  const [resetPassError, setResetPassError] = useState<unknown>(null)

  // Local `.mailxbak` backup dialogs
  const [exportDialogOpen, setExportDialogOpen] = useState(false)
  const [exportPass, setExportPass] = useState('')
  const [exportPassConfirm, setExportPassConfirm] = useState('')
  const [exportIncludeSecrets, setExportIncludeSecrets] = useState(false)
  const [exportError, setExportError] = useState<unknown>(null)
  const [pickedBackup, setPickedBackup] = useState<E2eePickedBackup | null>(null)
  // `.mailxbak` archives open with either their passphrase or their recovery key.
  const [importUnlockMode, setImportUnlockMode] = useState<'passphrase' | 'recoveryKey'>('passphrase')
  const [importPass, setImportPass] = useState('')
  const [importRecoveryKey, setImportRecoveryKey] = useState('')
  const [importPreview, setImportPreview] = useState<E2eeMergePreview | null>(null)
  const [importStrategy, setImportStrategy] = useState<E2eeMergeStrategy>('merge')
  const [importOutcome, setImportOutcome] = useState<E2eeBackupImportOutcome | null>(null)
  const [importError, setImportError] = useState<unknown>(null)

  const updateCachedStatus = (next: E2eeSyncStatus) => {
    queryClient.setQueryData(e2eeSyncKeys.status(), next)
  }

  const saveQuickSettingsMutation = useMutation({
    mutationFn: async (overrides: { categories?: E2eeSyncCategories; autoSync?: boolean }) => {
      if (!status) throw new Error('status not loaded')
      return client.e2eeSyncSaveConfig({
        backend: status.backend ? toBackendInput(emptyBackendForm(status.backend)) : null,
        categories: overrides.categories ?? status.categories,
        autoSync: overrides.autoSync ?? status.autoSync,
        route: status.route,
        routePassword: { action: 'keep' },
      })
    },
    onSuccess: (next) => {
      setActionError(null)
      updateCachedStatus(next)
    },
    onError: (err) => {
      setNoticeText(null)
      setActionError(err)
    },
  })

  const modalTestMutation = useMutation({
    mutationFn: () =>
      client.e2eeSyncTestConnection({
        backend: toBackendInput(modalForm),
        route: modalRoute,
        routePassword: modalRoutePassword,
      }),
    onSuccess: (result) => {
      setModalError(null)
      setModalTestResult(result)
      if (result.remoteVaultExists) {
        setModalPassphraseConfirm('')
      }
      if (result.certificateRejected) {
        setCertDraft(result.certificateRejected.sha256)
      }
    },
    onError: (err) => {
      setModalTestResult(null)
      setModalError(err)
    },
  })

  const saveProviderMutation = useMutation({
    mutationFn: async ({
      editingSameUnlocked,
    }: {
      editingSameUnlocked: boolean
    }) => {
      if (!status) throw new Error('status not loaded')
      const wasUnconfigured = status.phase === 'unconfigured' || !status.backend
      const savedStatus = await client.e2eeSyncSaveConfig({
        backend: toBackendInput(modalForm),
        categories: status.categories,
        autoSync: status.autoSync,
        route: modalRoute,
        routePassword: modalRoutePassword,
      })
      updateCachedStatus(savedStatus)

      const shouldUnlock = modalPassphrase.length > 0 || !editingSameUnlocked
      if (!shouldUnlock) {
        return { kind: 'savedOnly' as const, status: savedStatus }
      }
      try {
        const outcome = await client.e2eeSyncSetupOrUnlock({
          passphrase: modalPassphrase,
          confirmMerge: null,
        })
        return { kind: 'unlocked' as const, outcome, passphrase: modalPassphrase }
      } catch (err) {
        if (wasUnconfigured) {
          // Roll back half-saved uninitialized config so closing the modal does not
          // strand a first-time user in the confusing Locked state for a nonexistent vault.
          try {
            const reverted = await client.e2eeSyncDisconnect()
            updateCachedStatus(reverted)
          } catch {
            // Preserve the original setup error.
          }
        }
        throw err
      }
    },
    onSuccess: (result) => {
      setModalError(null)
      setActionError(null)
      setProviderModalKind(null)
      setModalPassphrase('')
      setModalPassphraseConfirm('')
      setModalTestResult(null)
      if (result.kind === 'savedOnly') {
        setNoticeText(t('syncBackup.savedNotice'))
        updateCachedStatus(result.status)
        return
      }
      if (result.outcome.state === 'needsMergeConfirmation') {
        setPendingUnlockPassphrase(result.passphrase)
        setMergeStrategy('merge')
        setMergeError(null)
        setMergePreview(result.outcome.preview)
      } else {
        setNoticeText(t('syncBackup.unlockedNotice'))
        updateCachedStatus(result.outcome.status)
        invalidateSyncedCaches(queryClient)
        if (result.outcome.createdNewVault && result.outcome.recoveryKey) {
          setRecoveryIsFirstSetup(true)
          setRecoveryPass('')
          setRecoveryError(null)
          setRecoverySaved(false)
          setRecoveryCopyState('idle')
          setRecoveryWords(result.outcome.recoveryKey.words)
          setRecoveryOpen(true)
        }
      }
    },
    onError: (err) => {
      setModalError(err)
    },
  })

  const setupUnlockMutation = useMutation({
    mutationFn: async ({ pass, strategy }: { pass: string; strategy: E2eeMergeStrategy | null }) =>
      client.e2eeSyncSetupOrUnlock({ passphrase: pass, confirmMerge: strategy }),
    onSuccess: (outcome, vars) => {
      setActionError(null)
      setUnlockError(null)
      setMergeError(null)
      if (outcome.state === 'needsMergeConfirmation') {
        setUnlockDialogOpen(false)
        setUnlockPassphrase('')
        setPendingUnlockPassphrase(vars.pass)
        setMergeStrategy('merge')
        setMergePreview(outcome.preview)
      } else {
        setUnlockDialogOpen(false)
        setUnlockPassphrase('')
        setMergePreview(null)
        setPendingUnlockPassphrase('')
        setNoticeText(t('syncBackup.unlockedNotice'))
        updateCachedStatus(outcome.status)
        invalidateSyncedCaches(queryClient)
        if (outcome.createdNewVault && outcome.recoveryKey) {
          setRecoveryIsFirstSetup(true)
          setRecoveryPass('')
          setRecoveryError(null)
          setRecoverySaved(false)
          setRecoveryCopyState('idle')
          setRecoveryWords(outcome.recoveryKey.words)
          setRecoveryOpen(true)
        }
      }
    },
    onError: (err) => {
      if (unlockDialogOpen) {
        setUnlockError(err)
      } else if (mergePreview !== null) {
        setMergeError(err)
      } else {
        setActionError(err)
      }
    },
  })

  const runNowMutation = useMutation({
    mutationFn: () => client.e2eeSyncRunNow(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.syncedNotice'))
      updateCachedStatus(next)
      invalidateSyncedCaches(queryClient)
    },
    onError: (err) => setActionError(err),
  })

  const restoreRemoteMutation = useMutation({
    mutationFn: () => client.e2eeSyncRestoreFromRemote(),
    onSuccess: (next) => {
      setRestoreRemoteError(null)
      setActionError(null)
      setRestoreRemoteOpen(false)
      setNoticeText(t('syncBackup.restoredFromRemoteNotice'))
      updateCachedStatus(next)
      invalidateSyncedCaches(queryClient)
    },
    onError: (err) => setRestoreRemoteError(err),
  })

  const lockMutation = useMutation({
    mutationFn: () => client.e2eeSyncLock(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.lockedNotice'))
      updateCachedStatus(next)
    },
    onError: (err) => setActionError(err),
  })

  const disconnectMutation = useMutation({
    mutationFn: () => client.e2eeSyncDisconnect(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.disconnectedNotice'))
      updateCachedStatus(next)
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
      setChangePassError(null)
      setActionError(null)
      setChangePassOpen(false)
      setCurrentPass('')
      setNextPass('')
      setNextPassConfirm('')
      setNoticeText(t('syncBackup.passphraseChangedNotice'))
      updateCachedStatus(next)
    },
    onError: (err) => setChangePassError(err),
  })

  const recoveryKeyMutation = useMutation({
    mutationFn: () => client.e2eeSyncRecoveryKey({ passphrase: recoveryPass }),
    onSuccess: (result) => {
      setRecoveryError(null)
      setRecoveryCopyState('idle')
      setRecoveryWords(result.words)
    },
    onError: (err) => {
      setRecoveryWords(null)
      setRecoveryError(err)
    },
  })

  const resetPassMutation = useMutation({
    mutationFn: () =>
      client.e2eeSyncResetPassphrase({
        recoveryKey: resetRecoveryKey,
        newPassphrase: resetNextPass,
      }),
    onSuccess: (next) => {
      setResetPassError(null)
      setActionError(null)
      setResetPassOpen(false)
      setResetRecoveryKey('')
      setResetNextPass('')
      setResetNextPassConfirm('')
      setNoticeText(t('syncBackup.passphraseResetNotice'))
      updateCachedStatus(next)
      invalidateSyncedCaches(queryClient)
    },
    onError: (err) => {
      // A rejected push leaves the core on the old passphrase; re-read the real
      // phase so the page never shows a state the backend does not have.
      setResetPassError(err)
      void queryClient.invalidateQueries({ queryKey: e2eeSyncKeys.status() })
    },
  })

  const saveRecoveryKeyMutation = useMutation({
    mutationFn: (text: string) => client.saveSyncRecoveryKey(text),
    onSuccess: (outcome) => {
      // The page-level notice sits behind the modal, so confirm inside it too.
      setRecoverySaved(outcome === 'saved')
    },
    onError: (err) => setRecoveryError(err),
  })

  const clearRemoteSecretsMutation = useMutation({
    mutationFn: () => client.e2eeSyncClearRemoteSecrets(),
    onSuccess: (next) => {
      setActionError(null)
      setNoticeText(t('syncBackup.remoteSecretsClearedNotice'))
      updateCachedStatus(next)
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
      setExportError(null)
      setActionError(null)
      if (outcome === 'saved') {
        setExportDialogOpen(false)
        setExportPass('')
        setExportPassConfirm('')
        setExportIncludeSecrets(false)
        setNoticeText(t('syncBackup.backupExportedNotice'))
      }
    },
    onError: (err) => setExportError(err),
  })

  const pickBackupMutation = useMutation({
    mutationFn: () => client.e2eeBackupPick(),
    onSuccess: (picked) => {
      setActionError(null)
      if (picked) {
        setPickedBackup(picked)
        // A second archive must not inherit the first one's unlock material.
        setImportUnlockMode('passphrase')
        setImportPass('')
        setImportRecoveryKey('')
        setImportPreview(null)
        setImportStrategy('merge')
        setImportOutcome(null)
        setImportError(null)
      }
    },
    onError: (err) => setActionError(err),
  })

  const importUnlock =
    importUnlockMode === 'recoveryKey'
      ? { recoveryKey: importRecoveryKey }
      : { passphrase: importPass }

  const previewBackupMutation = useMutation({
    mutationFn: () => {
      if (!pickedBackup) throw new Error('no backup selected')
      return client.e2eeBackupPreview({
        backupToken: pickedBackup.backupToken,
        ...importUnlock,
      })
    },
    onSuccess: (preview) => {
      setImportError(null)
      setActionError(null)
      setImportPreview(preview)
    },
    onError: (err) => setImportError(err),
  })

  const importBackupMutation = useMutation({
    mutationFn: () => {
      if (!pickedBackup) throw new Error('no backup selected')
      return client.e2eeBackupImport({
        backupToken: pickedBackup.backupToken,
        ...importUnlock,
        strategy: importStrategy,
      })
    },
    onSuccess: (outcome) => {
      setImportError(null)
      setActionError(null)
      setImportOutcome(outcome)
      setPickedBackup(null)
      setImportPreview(null)
      setImportUnlockMode('passphrase')
      setImportPass('')
      setImportRecoveryKey('')
      setNoticeText(t('syncBackup.backupImportedNotice', { count: outcome.appliedRecords }))
      invalidateSyncedCaches(queryClient)
      void queryClient.invalidateQueries({ queryKey: e2eeSyncKeys.status() })
    },
    onError: (err) => setImportError(err),
  })

  if (statusQuery.isError) {
    return <SettingsLoadError error={statusQuery.error} onRetry={() => void statusQuery.refetch()} />
  }
  if (!status) {
    return (
      <SettingsPage>
        <p className="py-8 text-center text-sm text-muted-foreground">{t('syncBackup.loading')}</p>
      </SettingsPage>
    )
  }

  const busy =
    status.phase === 'syncing' ||
    saveQuickSettingsMutation.isPending ||
    saveProviderMutation.isPending ||
    modalTestMutation.isPending ||
    setupUnlockMutation.isPending ||
    runNowMutation.isPending ||
    restoreRemoteMutation.isPending ||
    lockMutation.isPending ||
    disconnectMutation.isPending ||
    changePassMutation.isPending ||
    clearRemoteSecretsMutation.isPending

  const isUnlocked =
    status.phase === 'idle' ||
    status.phase === 'debouncing' ||
    status.phase === 'syncing' ||
    (status.phase === 'error' && Boolean(status.vaultId))

  const savedDangerousActive = backendHasDangerousOption(status.backend)

  // Modal derived flags
  const normalizeRelPath = (value: string) => value.trim().replace(/^\/+|\/+$/g, '')
  const normalizeBaseUrl = (value: string, fallback: string) =>
    value.trim().replace(/\/+$/g, '') || fallback
  const isEditingSameUnlockedBackend = (() => {
    if (!providerModalKind || !status.backend || status.backend.kind !== providerModalKind || !isUnlocked) {
      return false
    }
    const saved = status.backend
    if (saved.kind === 'webdav') {
      return (
        saved.url.trim() === modalForm.webdavUrl.trim() &&
        normalizeRelPath(saved.remotePath) === normalizeRelPath(modalForm.webdavRemotePath) &&
        saved.username.trim() === modalForm.webdavUsername.trim()
      )
    }
    if (saved.kind === 's3') {
      return (
        saved.endpoint.trim() === modalForm.s3Endpoint.trim() &&
        saved.region.trim() === modalForm.s3Region.trim() &&
        saved.bucket.trim() === modalForm.s3Bucket.trim() &&
        normalizeRelPath(saved.prefix) === normalizeRelPath(modalForm.s3Prefix) &&
        saved.pathStyle === modalForm.s3PathStyle
      )
    }
    if (saved.kind === 'githubGist' || saved.kind === 'gitee') {
      const defUrl = defaultManagedUrl(saved.kind)
      const savedFilename = saved.filename.trim() || DEFAULT_GIST_FILENAME
      const formFilename = modalForm.gistFilename.trim() || DEFAULT_GIST_FILENAME
      return (
        normalizeBaseUrl(saved.apiUrl, defUrl) === normalizeBaseUrl(modalForm.gistApiUrl, defUrl) &&
        saved.gistId.trim() === modalForm.gistId.trim() &&
        savedFilename === formFilename
      )
    }
    const defUrl = defaultManagedUrl(saved.kind)
    return (
      normalizeBaseUrl(saved.serverUrl, defUrl) === normalizeBaseUrl(modalForm.repoServerUrl, defUrl) &&
      normalizeRelPath(saved.repo) === normalizeRelPath(modalForm.repoSlug) &&
      (normalizeRelPath(saved.filePath) || DEFAULT_REPO_FILE_PATH) ===
        (normalizeRelPath(modalForm.repoFilePath) || DEFAULT_REPO_FILE_PATH)
    )
  })()
  const modalIsRepoKind =
    modalForm.kind === 'gitea' || modalForm.kind === 'gitlab' || modalForm.kind === 'cnb'
  const modalCurrentUrl =
    modalForm.kind === 'webdav'
      ? modalForm.webdavUrl
      : modalForm.kind === 's3'
        ? modalForm.s3Endpoint
        : modalForm.kind === 'githubGist' || modalForm.kind === 'gitee'
          ? modalForm.gistApiUrl
          : modalForm.repoServerUrl
  const modalIsSelfHosted = !isOfficialManagedUrl(modalForm.kind, modalCurrentUrl)
  const modalIsHttpUrl = modalCurrentUrl.trim().toLowerCase().startsWith('http://')
  const modalAllowHttp = modalIsSelfHosted && modalForm.allowInsecureHttp
  const modalCertPin = modalIsSelfHosted ? modalForm.trustedCert.trim() : ''
  const modalHasDangerousActive = modalIsSelfHosted && (modalAllowHttp || modalCertPin.length > 0)
  const modalCredentialConfigured = status.backend?.kind === modalForm.kind ? status.backend.credentialConfigured : false
  const githubCliSupported = supports('githubCliAuth')

  const openProviderModal = (kind: E2eeBackendKind) => {
    const existingSame = status.backend?.kind === kind ? status.backend : null
    setModalForm(emptyBackendForm(existingSame, kind))
    setModalRoute(status.route)
    setModalRoutePassword({ action: 'keep' })
    setModalPassphrase('')
    setModalPassphraseConfirm('')
    setModalError(null)
    setModalTestResult(null)
    setProviderModalKind(kind)
  }

  const modalCreatingNewVault =
    !isEditingSameUnlockedBackend && Boolean(modalTestResult?.reachable && !modalTestResult.remoteVaultExists)
  const modalJoiningExistingVault =
    !isEditingSameUnlockedBackend && Boolean(modalTestResult?.reachable && modalTestResult.remoteVaultExists)
  const modalPassphraseMismatch =
    modalCreatingNewVault &&
    modalPassphraseConfirm.length > 0 &&
    modalPassphrase !== modalPassphraseConfirm
  const modalIsJianguoyun =
    modalForm.kind === 'webdav' && modalForm.webdavUrl.toLowerCase().includes('jianguoyun.com')

  const applyDangerConfirm = () => {
    if (!dangerConfirm) return
    if (dangerConfirm.kind === 'http') {
      setModalForm((prev) => ({ ...prev, allowInsecureHttp: true, trustedCert: '' }))
    } else {
      const normalized = dangerConfirm.fingerprint.trim().toLowerCase()
      setModalForm((prev) => ({ ...prev, trustedCert: normalized, allowInsecureHttp: false }))
    }
    setDangerConfirm(null)
  }

  const toggleCategory = (key: keyof E2eeSyncCategories, checked: boolean) => {
    saveQuickSettingsMutation.mutate({ categories: { ...status.categories, [key]: checked } })
  }

  const toggleAutoSync = (checked: boolean) => {
    saveQuickSettingsMutation.mutate({ autoSync: checked })
  }

  const lastSyncFormatted = formatSyncTime(status.lastSyncAt)

  const serverSummaryLines = (() => {
    const b = status.backend
    if (!b) return null
    if (b.kind === 'webdav') {
      return {
        provider: 'WebDAV',
        location: `${b.url}${b.remotePath ? ` (${b.remotePath})` : ''}`,
      }
    }
    if (b.kind === 's3') {
      return {
        provider: 'S3',
        location: `${b.bucket}${b.prefix ? `/${b.prefix}` : ''}`,
      }
    }
    if (b.kind === 'githubGist' || b.kind === 'gitee') {
      const provider =
        b.kind === 'githubGist'
          ? !b.credentialConfigured && githubCliSupported
            ? 'GitHub Gist (gh)'
            : 'GitHub Gist'
          : 'Gitee'
      const idText = b.gistId.trim() || t('syncBackup.serverAutoCreateGist')
      const location = b.filename ? `${idText} (${b.filename})` : idText
      return { provider, location }
    }
    const provider = b.kind === 'gitea' ? 'Gitea' : b.kind === 'gitlab' ? 'GitLab' : 'CNB'
    const filePath = b.filePath || DEFAULT_REPO_FILE_PATH
    return {
      provider,
      location: `${b.repo} (${filePath})`,
    }
  })()

  const syncRowDescription = !status.backend
    ? t('syncBackup.syncRowUnconfigured')
    : !isUnlocked
      ? t('syncBackup.syncRowLockedHint')
      : status.phase === 'syncing'
        ? t('syncBackup.syncRowSyncing')
        : status.pendingChanges > 0
          ? t('syncBackup.syncRowPending', { count: status.pendingChanges })
          : lastSyncFormatted
            ? t('syncBackup.syncRowLastAt', { time: lastSyncFormatted })
            : t('syncBackup.syncRowNever')

  const modalTitle =
    providerModalKind === 'webdav'
      ? t('syncBackup.modalWebdavTitle')
      : providerModalKind === 's3'
        ? t('syncBackup.modalS3Title')
        : providerModalKind === 'githubGist'
          ? t('syncBackup.modalGithubTitle')
          : providerModalKind === 'gitee'
            ? t('syncBackup.modalGiteeTitle')
            : providerModalKind === 'gitea'
              ? t('syncBackup.modalGiteaTitle')
              : providerModalKind === 'gitlab'
                ? t('syncBackup.modalGitlabTitle')
                : t('syncBackup.modalCnbTitle')

  const modalDesc =
    providerModalKind === 'webdav'
      ? t('syncBackup.modalWebdavDesc')
      : providerModalKind === 's3'
        ? t('syncBackup.modalS3Desc')
        : providerModalKind === 'githubGist'
          ? githubCliSupported
            ? t('syncBackup.modalGithubDescWithGhCli')
            : t('syncBackup.modalGithubDesc')
          : providerModalKind === 'gitee'
            ? t('syncBackup.modalGiteeDesc')
            : providerModalKind === 'gitea'
              ? t('syncBackup.modalGiteaDesc')
              : providerModalKind === 'gitlab'
                ? t('syncBackup.modalGitlabDesc')
                : t('syncBackup.modalCnbDesc')

  return (
    <SettingsPage>
      {actionError != null && <ErrorNotice message={errorText(actionError)} />}
      {noticeText && (
        <div
          role="status"
          className="flex items-center gap-2 rounded-xl bg-emerald-500/10 px-4 py-2.5 text-xs text-emerald-700 dark:text-emerald-300"
        >
          <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={2} className="size-4 shrink-0" />
          <span>{noticeText}</span>
        </div>
      )}

      {/* Card 1: Encrypted `.mailxbak` Backup File (Desktop native dialogs / Web browser download & upload) */}
      <SettingsGroup title={t('syncBackup.backupFileSection')}>
        <SettingsRow
          label={t('syncBackup.backupAllLabel')}
          description={t('syncBackup.backupAllDesc')}
          anchor="syncBackup.backupAll"
        >
          <div className="flex items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={exportBackupMutation.isPending}
              onClick={() => {
                setExportError(null)
                setExportDialogOpen(true)
              }}
            >
              {t('syncBackup.exportShortButton')}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={pickBackupMutation.isPending}
              onClick={() => pickBackupMutation.mutate()}
            >
              {t('syncBackup.restoreShortButton')}
            </Button>
          </div>
        </SettingsRow>
      </SettingsGroup>

      {/* Card 2: Cloud Sync (Server + Auto Sync + Sync / Restore from Remote) */}
      <SettingsGroup
        title={t('syncBackup.cloudSyncSection')}
        anchor="syncBackup.cloudSync"
        badge={
          <span
            data-testid="e2ee-sync-phase-badge"
            className={cn(
              'inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium',
              phaseBadgeStyle(status.phase),
            )}
          >
            {t(`syncBackup.phase_${status.phase}`)}
          </span>
        }
      >
        {/* Row 1: Server (stacked so full vault location & actions never fight the 7 provider buttons) */}
        <div data-settings-row="" className="flex flex-col gap-3">
          <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-1.5">
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <div className="flex flex-wrap items-center gap-2">
                <div className="text-sm leading-snug font-medium">{t('syncBackup.serverLabel')}</div>
                {savedDangerousActive && (
                  <span
                    data-testid="e2ee-dangerous-badge"
                    className="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300"
                  >
                    <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="size-3" />
                    {t('syncBackup.dangerousActiveBadge')}
                  </span>
                )}
              </div>
              {serverSummaryLines ? (
                <>
                  <p className="text-xs leading-relaxed text-muted-foreground">
                    {t('syncBackup.serverSavedIn', { provider: serverSummaryLines.provider })}
                  </p>
                  <p className="break-all font-mono text-[11px] leading-relaxed text-muted-foreground/90 select-text">
                    {serverSummaryLines.location}
                  </p>
                </>
              ) : (
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t('syncBackup.serverUnconfiguredDesc')}
                </p>
              )}
            </div>
            {serverSummaryLines && (
              <div className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1 pt-0.5 text-xs">
                {isUnlocked && (
                  <button
                    type="button"
                    disabled={busy}
                    className="text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline disabled:opacity-50"
                    onClick={() => {
                      setChangePassError(null)
                      setChangePassOpen(true)
                    }}
                  >
                    {t('syncBackup.changePassphrase')}
                  </button>
                )}
                {isUnlocked && (
                  <button
                    type="button"
                    disabled={busy}
                    className="text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline disabled:opacity-50"
                    onClick={() => {
                      setRecoveryIsFirstSetup(false)
                      setRecoveryError(null)
                      setRecoveryPass('')
                      setRecoveryWords(null)
                      setRecoveryCopyState('idle')
                      setRecoverySaved(false)
                      setRecoveryOpen(true)
                    }}
                  >
                    {t('syncBackup.recoveryKeyOpen')}
                  </button>
                )}
                {isUnlocked && (
                  <button
                    type="button"
                    disabled={busy}
                    className="text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline disabled:opacity-50"
                    onClick={() => lockMutation.mutate()}
                  >
                    {t('syncBackup.lockDevice')}
                  </button>
                )}
                <button
                  type="button"
                  disabled={busy}
                  className="text-muted-foreground underline-offset-4 transition-colors hover:text-destructive hover:underline disabled:opacity-50"
                  onClick={() => disconnectMutation.mutate()}
                >
                  {t('syncBackup.disconnect')}
                </button>
              </div>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {PROVIDER_BUTTONS.map(({ kind, key }) => {
              const active = status.backend?.kind === kind
              return (
                <Button
                  key={kind}
                  type="button"
                  variant={active ? 'secondary' : 'outline'}
                  size="sm"
                  disabled={busy}
                  aria-pressed={active}
                  className={cn(active && 'ring-1 ring-primary/35')}
                  onClick={() => openProviderModal(kind)}
                >
                  {t(`syncBackup.${key}`)}
                </Button>
              )
            })}
          </div>
        </div>

        {/* Row 2: Auto sync */}
        <SettingsRow
          label={t('syncBackup.autoSyncShortLabel')}
          description={t('syncBackup.autoSyncShortDesc')}
          htmlFor="e2ee-auto-sync"
          anchor="syncBackup.autoSync"
        >
          <Switch
            id="e2ee-auto-sync"
            checked={status.autoSync}
            disabled={busy}
            onCheckedChange={toggleAutoSync}
          />
        </SettingsRow>

        {/* Row 3: Sync actions (Sync now / Restore from remote, or Unlock when locked) */}
        <SettingsRow
          label={t('syncBackup.syncRowLabel')}
          description={syncRowDescription}
        >
          <div className="flex flex-wrap items-center justify-end gap-2">
            {status.backend && !isUnlocked ? (
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => {
                  setUnlockError(null)
                  setUnlockPassphrase('')
                  setUnlockDialogOpen(true)
                }}
              >
                {t('syncBackup.unlockShortButton')}
              </Button>
            ) : (
              <>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={!isUnlocked || busy || status.phase === 'syncing'}
                  onClick={() => runNowMutation.mutate()}
                >
                  <HugeiconsIcon
                    icon={CloudSyncIcon}
                    strokeWidth={1.75}
                    className={cn(
                      'size-3.5',
                      status.phase === 'syncing' && 'animate-pulse text-sky-600 motion-reduce:animate-none dark:text-sky-400',
                    )}
                  />
                  <span>{t('syncBackup.syncNow')}</span>
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={!isUnlocked || busy || status.phase === 'syncing'}
                  onClick={() => {
                    setRestoreRemoteError(null)
                    setRestoreRemoteOpen(true)
                  }}
                >
                  {t('syncBackup.restoreFromRemoteButton')}
                </Button>
              </>
            )}
          </div>
        </SettingsRow>

        {(status.deviceId || status.vaultId || status.remoteUpdatedByDevice || status.remoteAppVersion) && (
          <div
            data-testid="e2ee-status-diagnostics"
            className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2 text-[11px] text-muted-foreground select-text"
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
            <ErrorNotice message={errorText(status.lastError)} />
          </div>
        )}

        {(status.accountsNeedingOauth.length > 0 ||
          status.accountsNeedingSecurityConfirmation.length > 0 ||
          status.skippedAttachmentsCount > 0 ||
          (importOutcome &&
            (importOutcome.accountsNeedingOauth.length > 0 ||
              importOutcome.accountsNeedingSecurityConfirmation.length > 0))) && (
          <div className="flex flex-col gap-2 py-3 text-xs">
            {status.accountsNeedingOauth.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span className="select-text">{t('syncBackup.oauthAttention', { accounts: status.accountsNeedingOauth.join('、') })}</span>
              </div>
            )}
            {status.accountsNeedingSecurityConfirmation.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                <HugeiconsIcon icon={Shield01Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span className="select-text">
                  {t('syncBackup.securityAttention', {
                    accounts: status.accountsNeedingSecurityConfirmation.join('、'),
                  })}
                </span>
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

      {/* Card 3: What to Sync (5 Categories) */}
      <SettingsGroup title={t('syncBackup.categoriesSection')} anchor="syncBackup.categories">
        <p className="py-3 text-xs leading-relaxed text-muted-foreground">
          {t('syncBackup.categoriesBoundaryNote')}
        </p>

        <SettingsRow
          label={t('syncBackup.catAccounts')}
          description={t('syncBackup.catAccountsDesc')}
          htmlFor="e2ee-cat-accounts"
          anchor="syncBackup.catAccounts"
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
          anchor="syncBackup.catSecrets"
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
          anchor="syncBackup.catComposeAssets"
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
          anchor="syncBackup.catOrganize"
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
          anchor="syncBackup.catPreferences"
        >
          <Switch
            id="e2ee-cat-preferences"
            checked={status.categories.preferences}
            disabled={busy}
            onCheckedChange={(checked) => toggleCategory('preferences', checked)}
          />
        </SettingsRow>

        <SettingsRow
          label={t('syncBackup.catNetworkRoutes')}
          description={t('syncBackup.catNetworkRoutesDesc')}
          htmlFor="e2ee-cat-network-routes"
          anchor="syncBackup.catNetworkRoutes"
        >
          <Switch
            id="e2ee-cat-network-routes"
            checked={status.categories.networkRoutes}
            disabled={busy}
            onCheckedChange={(checked) => toggleCategory('networkRoutes', checked)}
          />
        </SettingsRow>
      </SettingsGroup>

      {/* One-Step Cloud Provider Setup Modal */}
      <Dialog
        open={providerModalKind !== null}
        onOpenChange={(open) => !open && !saveProviderMutation.isPending && setProviderModalKind(null)}
      >
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <div className="flex flex-wrap items-center gap-2">
              <DialogTitle>{modalTitle}</DialogTitle>
              {modalHasDangerousActive && (
                <span
                  data-testid="e2ee-dangerous-badge"
                  className="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-700 dark:text-amber-300"
                >
                  <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="size-3" />
                  {t('syncBackup.dangerousActiveBadge')}
                </span>
              )}
            </div>
            <DialogDescription>{modalDesc}</DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-3.5">
            {modalError != null && <ErrorNotice message={errorText(modalError)} />}

            {modalForm.kind === 'webdav' && (
              <>
                <ModalField id="e2ee-webdav-url" label={t('syncBackup.webdavUrlLabel')}>
                  <Input
                    id="e2ee-webdav-url"
                    value={modalForm.webdavUrl}
                    placeholder="https://dav.example.com/dav/"
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      const nextUrl = e.target.value
                      setModalTestResult(null)
                      setModalForm((prev) => ({
                        ...prev,
                        webdavUrl: nextUrl,
                        allowInsecureHttp: nextUrl.trim().toLowerCase().startsWith('http://')
                          ? prev.allowInsecureHttp
                          : false,
                      }))
                    }}
                  />
                </ModalField>
                <ModalField id="e2ee-webdav-path" label={t('syncBackup.webdavPathLabel')}>
                  <Input
                    id="e2ee-webdav-path"
                    value={modalForm.webdavRemotePath}
                    placeholder="mailx/mailx-sync.v1.json"
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalForm((prev) => ({ ...prev, webdavRemotePath: e.target.value }))
                    }}
                  />
                </ModalField>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <ModalField id="e2ee-webdav-user" label={t('syncBackup.usernameLabel')}>
                    <Input
                      id="e2ee-webdav-user"
                      value={modalForm.webdavUsername}
                      autoComplete="off"
                      spellCheck={false}
                      onChange={(e) => {
                        setModalTestResult(null)
                        setModalForm((prev) => ({ ...prev, webdavUsername: e.target.value }))
                      }}
                    />
                  </ModalField>
                  <ModalField
                    id="e2ee-webdav-password"
                    label={t('syncBackup.passwordLabel')}
                    hint={modalCredentialConfigured ? t('syncBackup.credentialSavedHint') : undefined}
                  >
                    <Input
                      id="e2ee-webdav-password"
                      type="password"
                      value={modalForm.webdavPassword}
                      placeholder={
                        modalCredentialConfigured
                          ? t('syncBackup.credentialPlaceholderSaved')
                          : t('syncBackup.credentialPlaceholder')
                      }
                      autoComplete="off"
                      onChange={(e) =>
                        setModalForm((prev) => ({
                          ...prev,
                          webdavPassword: e.target.value,
                          webdavPasswordDirty: true,
                        }))
                      }
                    />
                  </ModalField>
                </div>
                {modalIsJianguoyun && (
                  <p
                    data-testid="e2ee-webdav-jianguoyun-hint"
                    className="rounded-lg bg-amber-500/10 px-3 py-2 text-[11px] leading-relaxed text-amber-800 dark:text-amber-200"
                  >
                    {t('syncBackup.webdavJianguoyunHint')}
                  </p>
                )}
              </>
            )}

            {modalForm.kind === 's3' && (
              <>
                <ModalField id="e2ee-s3-endpoint" label={t('syncBackup.s3EndpointLabel')}>
                  <Input
                    id="e2ee-s3-endpoint"
                    value={modalForm.s3Endpoint}
                    placeholder="https://s3.example.com"
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      const nextUrl = e.target.value
                      setModalTestResult(null)
                      setModalForm((prev) => ({
                        ...prev,
                        s3Endpoint: nextUrl,
                        allowInsecureHttp: nextUrl.trim().toLowerCase().startsWith('http://')
                          ? prev.allowInsecureHttp
                          : false,
                      }))
                    }}
                  />
                </ModalField>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <ModalField
                    id="e2ee-s3-region"
                    label={t('syncBackup.s3RegionLabel')}
                    hint={t('syncBackup.s3RegionHint')}
                  >
                    <Input
                      id="e2ee-s3-region"
                      value={modalForm.s3Region}
                      placeholder="us-east-1"
                      autoComplete="off"
                      spellCheck={false}
                      onChange={(e) => {
                        setModalTestResult(null)
                        setModalForm((prev) => ({ ...prev, s3Region: e.target.value }))
                      }}
                    />
                  </ModalField>
                  <ModalField id="e2ee-s3-bucket" label={t('syncBackup.s3BucketLabel')}>
                    <Input
                      id="e2ee-s3-bucket"
                      value={modalForm.s3Bucket}
                      autoComplete="off"
                      spellCheck={false}
                      onChange={(e) => {
                        setModalTestResult(null)
                        setModalForm((prev) => ({ ...prev, s3Bucket: e.target.value }))
                      }}
                    />
                  </ModalField>
                </div>
                <ModalField id="e2ee-s3-prefix" label={t('syncBackup.s3PrefixLabel')}>
                  <Input
                    id="e2ee-s3-prefix"
                    value={modalForm.s3Prefix}
                    placeholder="mailx"
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalForm((prev) => ({ ...prev, s3Prefix: e.target.value }))
                    }}
                  />
                </ModalField>
                <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                  <ModalField id="e2ee-s3-ak" label={t('syncBackup.s3AccessKeyLabel')}>
                    <Input
                      id="e2ee-s3-ak"
                      value={modalForm.s3AccessKeyId}
                      autoComplete="off"
                      spellCheck={false}
                      onChange={(e) => setModalForm((prev) => ({ ...prev, s3AccessKeyId: e.target.value }))}
                    />
                  </ModalField>
                  <ModalField
                    id="e2ee-s3-sk"
                    label={t('syncBackup.s3SecretKeyLabel')}
                    hint={modalCredentialConfigured ? t('syncBackup.credentialSavedHint') : undefined}
                  >
                    <Input
                      id="e2ee-s3-sk"
                      type="password"
                      value={modalForm.s3SecretAccessKey}
                      placeholder={
                        modalCredentialConfigured
                          ? t('syncBackup.credentialPlaceholderSaved')
                          : t('syncBackup.credentialPlaceholder')
                      }
                      autoComplete="off"
                      onChange={(e) =>
                        setModalForm((prev) => ({
                          ...prev,
                          s3SecretAccessKey: e.target.value,
                          s3SecretDirty: true,
                        }))
                      }
                    />
                  </ModalField>
                </div>
                <div className="flex items-center justify-between gap-3 rounded-lg bg-muted/40 px-3 py-2">
                  <label htmlFor="e2ee-s3-path-style" className="text-xs font-medium text-foreground">
                    {t('syncBackup.s3PathStyleLabel')}
                  </label>
                  <Switch
                    id="e2ee-s3-path-style"
                    checked={modalForm.s3PathStyle}
                    onCheckedChange={(checked) => setModalForm((prev) => ({ ...prev, s3PathStyle: checked }))}
                  />
                </div>
              </>
            )}

            {(modalForm.kind === 'githubGist' || modalForm.kind === 'gitee') && (
              <>
                <ModalField
                  id="e2ee-gist-token"
                  label={t('syncBackup.gistTokenLabel')}
                  hint={
                    modalCredentialConfigured && !modalForm.gistTokenDirty
                      ? t('syncBackup.credentialSavedHint')
                      : modalForm.kind === 'githubGist' && githubCliSupported
                        ? t('syncBackup.githubTokenHintGhCli')
                        : t('syncBackup.gistTokenHint')
                  }
                >
                  <Input
                    id="e2ee-gist-token"
                    type="password"
                    value={modalForm.gistToken}
                    placeholder={
                      modalCredentialConfigured && !modalForm.gistTokenDirty
                        ? t('syncBackup.credentialPlaceholderSaved')
                        : modalForm.kind === 'githubGist' && githubCliSupported
                          ? t('syncBackup.githubTokenPlaceholderGhCli')
                          : t('syncBackup.credentialPlaceholder')
                    }
                    autoComplete="off"
                    onChange={(e) =>
                      setModalForm((prev) => ({
                        ...prev,
                        gistToken: e.target.value,
                        gistTokenDirty: true,
                      }))
                    }
                  />
                  {modalForm.kind === 'githubGist' &&
                    githubCliSupported &&
                    modalCredentialConfigured &&
                    !modalForm.gistTokenDirty && (
                      <div className="flex justify-end">
                        <button
                          type="button"
                          className="text-[11px] text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline"
                          onClick={() =>
                            setModalForm((prev) => ({
                              ...prev,
                              gistToken: '',
                              gistTokenDirty: true,
                            }))
                          }
                        >
                          {t('syncBackup.useGithubCliClearSavedToken')}
                        </button>
                      </div>
                    )}
                </ModalField>
                <ModalField
                  id="e2ee-gist-id"
                  label={
                    modalForm.kind === 'githubGist'
                      ? t('syncBackup.gistIdOptionalLabel')
                      : t('syncBackup.giteeIdOptionalLabel')
                  }
                  hint={t('syncBackup.gistIdHint')}
                >
                  <Input
                    id="e2ee-gist-id"
                    value={modalForm.gistId}
                    placeholder={t('syncBackup.gistIdPlaceholder')}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalForm((prev) => ({ ...prev, gistId: e.target.value }))
                    }}
                  />
                </ModalField>
                <ModalField id="e2ee-gist-filename" label={t('syncBackup.gistFilenameLabel')}>
                  <Input
                    id="e2ee-gist-filename"
                    value={modalForm.gistFilename}
                    placeholder={DEFAULT_GIST_FILENAME}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalForm((prev) => ({ ...prev, gistFilename: e.target.value }))
                    }}
                  />
                </ModalField>
                <ModalField id="e2ee-gist-api-url" label={t('syncBackup.apiUrlOptionalLabel')}>
                  <Input
                    id="e2ee-gist-api-url"
                    value={modalForm.gistApiUrl}
                    placeholder={defaultManagedUrl(modalForm.kind)}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      const nextUrl = e.target.value
                      const official = isOfficialManagedUrl(modalForm.kind, nextUrl)
                      setModalTestResult(null)
                      setModalForm((prev) => ({
                        ...prev,
                        gistApiUrl: nextUrl,
                        allowInsecureHttp:
                          !official && nextUrl.trim().toLowerCase().startsWith('http://')
                            ? prev.allowInsecureHttp
                            : false,
                        trustedCert: official ? '' : prev.trustedCert,
                      }))
                    }}
                  />
                </ModalField>
              </>
            )}

            {modalIsRepoKind && (
              <>
                <ModalField
                  id="e2ee-repo-token"
                  label={t('syncBackup.gistTokenLabel')}
                  hint={
                    modalCredentialConfigured && !modalForm.repoTokenDirty
                      ? t('syncBackup.credentialSavedHint')
                      : modalForm.kind === 'gitea'
                        ? t('syncBackup.giteaTokenHint')
                        : modalForm.kind === 'gitlab'
                          ? t('syncBackup.gitlabTokenHint')
                          : t('syncBackup.cnbTokenHint')
                  }
                >
                  <Input
                    id="e2ee-repo-token"
                    type="password"
                    value={modalForm.repoToken}
                    placeholder={
                      modalCredentialConfigured && !modalForm.repoTokenDirty
                        ? t('syncBackup.credentialPlaceholderSaved')
                        : t('syncBackup.credentialPlaceholder')
                    }
                    autoComplete="off"
                    onChange={(e) =>
                      setModalForm((prev) => ({
                        ...prev,
                        repoToken: e.target.value,
                        repoTokenDirty: true,
                      }))
                    }
                  />
                </ModalField>
                <ModalField id="e2ee-repo-server-url" label={t('syncBackup.serverUrlOptionalLabel')}>
                  <Input
                    id="e2ee-repo-server-url"
                    value={modalForm.repoServerUrl}
                    placeholder={defaultManagedUrl(modalForm.kind)}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      const nextUrl = e.target.value
                      const official = isOfficialManagedUrl(modalForm.kind, nextUrl)
                      setModalTestResult(null)
                      setModalForm((prev) => ({
                        ...prev,
                        repoServerUrl: nextUrl,
                        allowInsecureHttp:
                          !official && nextUrl.trim().toLowerCase().startsWith('http://')
                            ? prev.allowInsecureHttp
                            : false,
                        trustedCert: official ? '' : prev.trustedCert,
                      }))
                    }}
                  />
                </ModalField>
                <ModalField id="e2ee-repo-slug" label={t('syncBackup.repoLabel')}>
                  <Input
                    id="e2ee-repo-slug"
                    value={modalForm.repoSlug}
                    placeholder={t('syncBackup.repoPlaceholder')}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalForm((prev) => ({ ...prev, repoSlug: e.target.value }))
                    }}
                  />
                </ModalField>
                <ModalField id="e2ee-repo-file-path" label={t('syncBackup.repoFilePathLabel')}>
                  <Input
                    id="e2ee-repo-file-path"
                    value={modalForm.repoFilePath}
                    placeholder={DEFAULT_REPO_FILE_PATH}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalForm((prev) => ({ ...prev, repoFilePath: e.target.value }))
                    }}
                  />
                </ModalField>
              </>
            )}

            {/* Dangerous Options — strictly self-hosted endpoints (never shown for official managed hosts) */}
            {modalIsSelfHosted && modalIsHttpUrl && (
              <div className="flex items-start justify-between gap-3 rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2.5">
                <div className="min-w-0 flex-1">
                  <label htmlFor="e2ee-allow-http" className="text-xs font-medium text-foreground">
                    {t('syncBackup.allowHttpLabel')}
                  </label>
                  <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                    {t('syncBackup.allowHttpDescription')}
                  </p>
                </div>
                <Switch
                  id="e2ee-allow-http"
                  checked={modalAllowHttp}
                  onCheckedChange={(checked) => {
                    if (checked) {
                      setDangerConfirm({ kind: 'http' })
                    } else {
                      setModalForm((prev) => ({ ...prev, allowInsecureHttp: false }))
                    }
                  }}
                />
              </div>
            )}

            {modalIsSelfHosted && !modalIsHttpUrl && (
              <div className="flex items-center justify-between gap-3 rounded-lg bg-muted/40 px-3 py-2.5">
                <div className="min-w-0 flex-1">
                  <p className="text-xs font-medium text-foreground">{t('syncBackup.trustedCertLabel')}</p>
                  <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                    {modalCertPin
                      ? t('syncBackup.trustedCertActive', { fingerprint: `${modalCertPin.slice(0, 16)}…` })
                      : t('syncBackup.trustedCertDescription')}
                  </p>
                </div>
                {modalCertPin ? (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => setModalForm((prev) => ({ ...prev, trustedCert: '' }))}
                  >
                    {t('syncBackup.clearTrustedCert')}
                  </Button>
                ) : (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => {
                      const fp = modalTestResult?.certificateRejected?.sha256 ?? ''
                      setCertDraft(fp)
                      setDangerConfirm({ kind: 'cert', fingerprint: fp })
                    }}
                  >
                    {t('syncBackup.configureTrustedCert')}
                  </Button>
                )}
              </div>
            )}

            {/* Sync Passphrase — completed right inside the provider setup modal */}
            <ModalField
              id="e2ee-modal-passphrase"
              label={
                modalCreatingNewVault
                  ? t('syncBackup.modalPassphraseNewLabel')
                  : t('syncBackup.passphraseLabel')
              }
              hint={
                modalCreatingNewVault
                  ? t('syncBackup.modalPassphraseNewHint')
                  : modalJoiningExistingVault
                    ? t('syncBackup.modalPassphraseExistingHint')
                    : t('syncBackup.modalPassphraseHint')
              }
            >
              <Input
                id="e2ee-modal-passphrase"
                type="password"
                value={modalPassphrase}
                placeholder={
                  isEditingSameUnlockedBackend
                    ? t('syncBackup.modalPassphraseOptionalPlaceholder')
                    : t('syncBackup.passphrasePlaceholder')
                }
                autoComplete="off"
                onChange={(e) => setModalPassphrase(e.target.value)}
              />
            </ModalField>
            {modalCreatingNewVault && (
              <ModalField
                id="e2ee-modal-passphrase-confirm"
                label={t('syncBackup.confirmPassphraseLabel')}
              >
                <Input
                  id="e2ee-modal-passphrase-confirm"
                  type="password"
                  value={modalPassphraseConfirm}
                  placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
                  autoComplete="off"
                  onChange={(e) => setModalPassphraseConfirm(e.target.value)}
                />
                {modalPassphraseMismatch && (
                  <p className="text-[11px] text-destructive">
                    {t('syncBackup.passphraseMismatchHint')}
                  </p>
                )}
              </ModalField>
            )}

            {/* Collapsed Sync-Dedicated Proxy Configuration */}
            <SettingsDisclosure
              title={t('syncBackup.networkDisclosureTitle')}
              anchor="syncBackup.route"
              summary={formatServiceRouteSummary(modalRoute, settings.data?.settings.network.route)}
            >
              <ProxyRows
                idPrefix="e2eeSync"
                route={modalRoute}
                networkDescription={t('syncBackup.networkDescription')}
                onRouteChange={(nextRoute) => setModalRoute(nextRoute)}
                testResetKey={`${modalRoutePwVersion}`}
                onTestProxy={(draft) =>
                  client.testNetworkRoute({
                    kind: 'proxy',
                    proxyKind: draft.proxyKind,
                    host: draft.host,
                    port: draft.port,
                    username: draft.username,
                    password: !draft.username
                      ? { kind: 'none' }
                      : modalRoutePassword.action === 'replace'
                        ? { kind: 'inline', value: modalRoutePassword.value }
                        : { kind: 'stored', scope: 'e2eeSync' },
                  })
                }
                password={(hasUsername) => (
                  <ProxyPasswordFields
                    id="e2eeSync.proxyPassword"
                    hasUsername={hasUsername}
                    configured={status.routePasswordConfigured}
                    onSave={async (value) => {
                      setModalRoutePassword({ action: 'replace', value })
                      setModalRoutePwVersion((version) => version + 1)
                    }}
                    onRemove={async () => {
                      setModalRoutePassword({ action: 'replace', value: '' })
                      setModalRoutePwVersion((version) => version + 1)
                    }}
                  />
                )}
              />
            </SettingsDisclosure>

            {/* Connection Test Result */}
            {modalTestResult && (
              <div className="text-xs">
                {modalTestResult.reachable ? (
                  modalTestResult.remoteIncompatibleFormat ? (
                    <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                      <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                      <span>
                        {t('syncBackup.testRemoteIncompatible', {
                          formatVersion: modalTestResult.remoteFormatVersion ?? 0,
                          appVersion: modalTestResult.remoteAppVersion ?? '—',
                        })}
                      </span>
                    </div>
                  ) : (
                    <div className="flex items-center gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-emerald-700 dark:text-emerald-300">
                      <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={2} className="size-4 shrink-0" />
                      <span>
                        {modalTestResult.remoteVaultExists
                          ? modalTestResult.remoteAppVersion
                            ? t('syncBackup.testReachableExistingWithMeta', {
                                version: modalTestResult.remoteAppVersion,
                                time: formatEpochMs(modalTestResult.remoteUpdatedAtMs) ?? '—',
                              })
                            : t('syncBackup.testReachableExisting')
                          : t('syncBackup.testReachableEmpty')}
                      </span>
                    </div>
                  )
                ) : (
                  <div className="flex flex-col gap-2">
                    <ErrorNotice
                      message={modalTestResult.error ? errorText(modalTestResult.error) : t('syncBackup.testFailed')}
                      detail={
                        modalTestResult.certificateRejected
                          ? `SHA-256: ${modalTestResult.certificateRejected.sha256}`
                          : undefined
                      }
                    />
                    {modalTestResult.certificateRejected && modalIsSelfHosted && (
                      <div className="flex justify-end">
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            const fp = modalTestResult.certificateRejected!.sha256
                            setCertDraft(fp)
                            setDangerConfirm({ kind: 'cert', fingerprint: fp })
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
          </div>

          <DialogFooter className="sm:justify-between">
            <Button
              type="button"
              variant="outline"
              disabled={modalTestMutation.isPending || saveProviderMutation.isPending}
              onClick={() => modalTestMutation.mutate()}
            >
              {modalTestMutation.isPending ? t('syncBackup.testing') : t('syncBackup.testConnection')}
            </Button>
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="ghost"
                disabled={saveProviderMutation.isPending}
                onClick={() => setProviderModalKind(null)}
              >
                {t('syncBackup.cancel')}
              </Button>
              <Button
                type="button"
                disabled={
                  saveProviderMutation.isPending ||
                  modalTestMutation.isPending ||
                  (modalIsRepoKind && modalForm.repoSlug.trim().length === 0) ||
                  (!isEditingSameUnlockedBackend && modalPassphrase.length === 0) ||
                  (modalCreatingNewVault && modalPassphrase !== modalPassphraseConfirm)
                }
                onClick={() =>
                  saveProviderMutation.mutate({ editingSameUnlocked: isEditingSameUnlockedBackend })
                }
              >
                {saveProviderMutation.isPending ? t('syncBackup.saving') : t('syncBackup.modalSaveButton')}
              </Button>
            </div>
          </DialogFooter>
        </DialogContent>
      </Dialog>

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

      {/* Unlock Sync Vault Dialog */}
      <Dialog
        open={unlockDialogOpen}
        onOpenChange={(open) => !open && !setupUnlockMutation.isPending && setUnlockDialogOpen(false)}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.unlockDialogTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.unlockDialogDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {unlockError != null && <ErrorNotice message={errorText(unlockError)} />}
            <ModalField id="e2ee-passphrase" label={t('syncBackup.passphraseLabel')}>
              <Input
                id="e2ee-passphrase"
                type="password"
                value={unlockPassphrase}
                placeholder={t('syncBackup.passphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setUnlockPassphrase(e.target.value)}
              />
            </ModalField>
            <button
              type="button"
              className="self-start text-xs text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline"
              onClick={() => {
                setUnlockDialogOpen(false)
                setResetPassError(null)
                setResetPassOpen(true)
              }}
            >
              {t('syncBackup.recoveryKeyForgot')}
            </button>
          </div>
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              disabled={setupUnlockMutation.isPending}
              onClick={() => setUnlockDialogOpen(false)}
            >
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              disabled={setupUnlockMutation.isPending || unlockPassphrase.length === 0}
              onClick={() => setupUnlockMutation.mutate({ pass: unlockPassphrase, strategy: null })}
            >
              {setupUnlockMutation.isPending ? t('syncBackup.phase_syncing') : t('syncBackup.unlockButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* First-Join Merge Preview Confirmation Dialog */}
      <Dialog
        open={mergePreview !== null}
        onOpenChange={(open) => {
          if (!open && !setupUnlockMutation.isPending) {
            setMergePreview(null)
            setPendingUnlockPassphrase('')
            setMergeError(null)
          }
        }}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.mergePreviewTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.mergePreviewDesc')}</DialogDescription>
          </DialogHeader>
          {mergePreview && (
            <div className="flex flex-col gap-3 text-sm">
              {mergeError != null && <ErrorNotice message={errorText(mergeError)} />}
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
              onClick={() => {
                setMergePreview(null)
                setPendingUnlockPassphrase('')
                setMergeError(null)
              }}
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

      {/* Restore from Remote Confirmation Dialog */}
      <Dialog
        open={restoreRemoteOpen}
        onOpenChange={(open) => !open && !restoreRemoteMutation.isPending && setRestoreRemoteOpen(false)}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.restoreRemoteDialogTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.restoreRemoteDialogDesc')}</DialogDescription>
          </DialogHeader>
          {restoreRemoteError != null && <ErrorNotice message={errorText(restoreRemoteError)} />}
          {(status.remoteUpdatedByDevice || status.remoteAppVersion) && (
            <p className="rounded-lg bg-muted/50 px-3 py-2 text-xs text-muted-foreground">
              {status.remoteAppVersion
                ? t('syncBackup.statusRemoteWriterWithVersion', {
                    device: status.remoteUpdatedByDevice ?? '—',
                    version: status.remoteAppVersion,
                  })
                : t('syncBackup.statusRemoteWriter', {
                    device: status.remoteUpdatedByDevice ?? '—',
                  })}
            </p>
          )}
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              disabled={restoreRemoteMutation.isPending}
              onClick={() => setRestoreRemoteOpen(false)}
            >
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              disabled={restoreRemoteMutation.isPending}
              onClick={() => restoreRemoteMutation.mutate()}
            >
              {restoreRemoteMutation.isPending
                ? t('syncBackup.phase_syncing')
                : t('syncBackup.restoreRemoteConfirmButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Change Passphrase Dialog */}
      <Dialog
        open={changePassOpen}
        onOpenChange={(open) => {
          if (!open && !changePassMutation.isPending) {
            setChangePassOpen(false)
            setCurrentPass('')
            setNextPass('')
            setNextPassConfirm('')
            setChangePassError(null)
          }
        }}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.changePassphrase')}</DialogTitle>
            <DialogDescription>{t('syncBackup.changePassphraseDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {changePassError != null && <ErrorNotice message={errorText(changePassError)} />}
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
            <Button
              type="button"
              variant="ghost"
              disabled={changePassMutation.isPending}
              onClick={() => {
                setChangePassOpen(false)
                setCurrentPass('')
                setNextPass('')
                setNextPassConfirm('')
                setChangePassError(null)
              }}
            >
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

      {/* Recovery Key Dialog: the passphrase gates it, then the words appear */}
      <Dialog
        open={recoveryOpen}
        onOpenChange={(open) => {
          if (!open && !recoveryKeyMutation.isPending) {
            setRecoveryOpen(false)
            setRecoveryIsFirstSetup(false)
            setRecoveryPass('')
            setRecoveryWords(null)
            setRecoveryCopyState('idle')
            setRecoverySaved(false)
            setRecoveryError(null)
          }
        }}
      >
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>
              {recoveryIsFirstSetup
                ? t('syncBackup.recoveryKeyFirstSetupTitle')
                : t('syncBackup.recoveryKeyDialogTitle')}
            </DialogTitle>
            <DialogDescription>
              {recoveryIsFirstSetup
                ? t('syncBackup.recoveryKeyFirstSetupDesc')
                : t('syncBackup.recoveryKeyDialogDesc')}
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {recoveryError != null && <ErrorNotice message={errorText(recoveryError)} />}
            {recoveryWords === null ? (
              <>
                <p className="text-xs text-muted-foreground">{t('syncBackup.recoveryKeyPassphraseHint')}</p>
                <Input
                  id="e2ee-recovery-passphrase"
                  type="password"
                  value={recoveryPass}
                  aria-label={t('syncBackup.recoveryKeyPassphraseLabel')}
                  placeholder={t('syncBackup.passphrasePlaceholder')}
                  autoComplete="off"
                  onChange={(e) => setRecoveryPass(e.target.value)}
                />
              </>
            ) : (
              <>
                <p className="rounded-lg bg-amber-500/10 px-3 py-2 text-xs leading-relaxed text-amber-800 dark:text-amber-200">
                  {t('syncBackup.recoveryKeyWarning')}
                </p>
                <div
                  data-testid="e2ee-recovery-words"
                  className="max-h-56 overflow-y-auto rounded-lg bg-muted/50 px-3 py-2.5 font-mono text-[13px] leading-relaxed break-words select-all"
                >
                  {recoveryWords.join(' ')}
                </div>
                <p className="text-xs text-muted-foreground">
                  {t('syncBackup.recoveryKeyWordCount', { count: recoveryWords.length })}
                </p>
              </>
            )}
          </div>
          <DialogFooter>
            {recoveryWords === null ? (
              <>
                <Button
                  type="button"
                  variant="ghost"
                  disabled={recoveryKeyMutation.isPending}
                  onClick={() => {
                    setRecoveryOpen(false)
                    setRecoveryPass('')
                    setRecoveryError(null)
                  }}
                >
                  {t('syncBackup.cancel')}
                </Button>
                <Button
                  type="button"
                  disabled={recoveryKeyMutation.isPending || recoveryPass.length === 0}
                  onClick={() => recoveryKeyMutation.mutate()}
                >
                  {recoveryKeyMutation.isPending
                    ? t('syncBackup.recoveryKeyShowing')
                    : t('syncBackup.recoveryKeyShowButton')}
                </Button>
              </>
            ) : (
              <>
                <Button
                  type="button"
                  variant="ghost"
                  onClick={() => {
                    setRecoveryOpen(false)
                    setRecoveryIsFirstSetup(false)
                    setRecoveryPass('')
                    setRecoveryWords(null)
                    setRecoveryCopyState('idle')
                    setRecoverySaved(false)
                  }}
                >
                  {t('syncBackup.recoveryKeyDone')}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  onClick={async () => {
                    try {
                      if (await writeClipboardText(recoveryWords.join(' '))) setRecoveryCopyState('copied')
                      else setRecoveryCopyState('failed')
                    } catch {
                      setRecoveryCopyState('failed')
                    }
                  }}
                >
                  {recoveryCopyState === 'copied'
                    ? t('syncBackup.recoveryKeyCopied')
                    : t('syncBackup.recoveryKeyCopy')}
                </Button>
                <Button
                  type="button"
                  onClick={() =>
                    saveRecoveryKeyMutation.mutate(recoveryKeyText(recoveryWords))
                  }
                  disabled={saveRecoveryKeyMutation.isPending}
                >
                  {saveRecoveryKeyMutation.isPending
                    ? t('syncBackup.recoveryKeySaving')
                    : t('syncBackup.recoveryKeySave')}
                </Button>
              </>
            )}
          </DialogFooter>
          {recoveryCopyState === 'failed' && (
            <p className="text-xs text-destructive">{t('syncBackup.recoveryKeyCopyFailed')}</p>
          )}
          {recoverySaved && (
            <p data-testid="e2ee-recovery-saved" className="text-xs text-emerald-700 dark:text-emerald-300">
              {t('syncBackup.recoveryKeySavedNotice')}
            </p>
          )}
          {recoveryWords !== null && (
            <p className="text-xs text-muted-foreground">{t('syncBackup.recoveryKeyFileHint')}</p>
          )}
        </DialogContent>
      </Dialog>

      {/* Reset Passphrase With Recovery Key Dialog */}
      <Dialog
        open={resetPassOpen}
        onOpenChange={(open) => {
          if (!open && !resetPassMutation.isPending) {
            setResetPassOpen(false)
            setResetRecoveryKey('')
            setResetNextPass('')
            setResetNextPassConfirm('')
            setResetPassError(null)
          }
        }}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.resetPassphraseTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.resetPassphraseDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {resetPassError != null && <ErrorNotice message={errorText(resetPassError)} />}
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t('syncBackup.resetPassphraseOriginHint')}
            </p>
            <textarea
              id="e2ee-reset-recovery-key"
              aria-label={t('syncBackup.recoveryKey')}
              value={resetRecoveryKey}
              placeholder={t('syncBackup.recoveryKeyPlaceholder')}
              autoComplete="off"
              spellCheck={false}
              rows={3}
              className="w-full resize-none rounded-lg border border-input bg-transparent px-3 py-2 font-mono text-[13px] leading-relaxed outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
              onChange={(e) => setResetRecoveryKey(e.target.value)}
            />
            <Input
              type="password"
              value={resetNextPass}
              aria-label={t('syncBackup.newPassphrasePlaceholder')}
              placeholder={t('syncBackup.newPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setResetNextPass(e.target.value)}
            />
            <Input
              type="password"
              value={resetNextPassConfirm}
              aria-label={t('syncBackup.confirmPassphrasePlaceholder')}
              placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
              autoComplete="off"
              onChange={(e) => setResetNextPassConfirm(e.target.value)}
            />
          </div>
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              disabled={resetPassMutation.isPending}
              onClick={() => {
                setResetPassOpen(false)
                setResetRecoveryKey('')
                setResetNextPass('')
                setResetNextPassConfirm('')
                setResetPassError(null)
              }}
            >
              {t('syncBackup.cancel')}
            </Button>
            <Button
              type="button"
              disabled={
                resetPassMutation.isPending ||
                resetRecoveryKey.trim().length === 0 ||
                resetNextPass.length === 0 ||
                resetNextPass !== resetNextPassConfirm
              }
              onClick={() => resetPassMutation.mutate()}
            >
              {t('syncBackup.resetPassphraseButton')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Export Local Encrypted Backup Dialog */}
      <Dialog
        open={exportDialogOpen}
        onOpenChange={(open) => {
          if (!open && !exportBackupMutation.isPending) {
            setExportDialogOpen(false)
            setExportPass('')
            setExportPassConfirm('')
            setExportIncludeSecrets(false)
            setExportError(null)
          }
        }}
      >
        <DialogContent className="sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.exportBackupLabel')}</DialogTitle>
            <DialogDescription>{t('syncBackup.exportDialogDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {exportError != null && <ErrorNotice message={errorText(exportError)} />}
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
            <Button
              type="button"
              variant="ghost"
              disabled={exportBackupMutation.isPending}
              onClick={() => {
                setExportDialogOpen(false)
                setExportPass('')
                setExportPassConfirm('')
                setExportIncludeSecrets(false)
                setExportError(null)
              }}
            >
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
      <Dialog
        open={pickedBackup !== null}
        onOpenChange={(open) => {
          if (!open && !previewBackupMutation.isPending && !importBackupMutation.isPending) {
            setPickedBackup(null)
            setImportUnlockMode('passphrase')
            setImportPass('')
            setImportRecoveryKey('')
            setImportPreview(null)
            setImportError(null)
          }
        }}
      >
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
          {importError != null && <ErrorNotice message={errorText(importError)} />}
          {!importPreview ? (
            <div className="flex flex-col gap-3">
              <SettingsSegmentedControl
                ariaLabel={t('syncBackup.unlockModeLabel')}
                value={importUnlockMode}
                options={[
                  { value: 'passphrase', label: t('syncBackup.passphraseLabel') },
                  { value: 'recoveryKey', label: t('syncBackup.recoveryKey') },
                ]}
                onChange={(mode) => {
                  setImportUnlockMode(mode)
                  setImportError(null)
                }}
              />
              {importUnlockMode === 'passphrase' ? (
                <Input
                  type="password"
                  value={importPass}
                  placeholder={t('syncBackup.backupPassphrasePlaceholder')}
                  autoComplete="off"
                  onChange={(e) => setImportPass(e.target.value)}
                />
              ) : (
                <textarea
                  aria-label={t('syncBackup.recoveryKey')}
                  value={importRecoveryKey}
                  placeholder={t('syncBackup.recoveryKeyPlaceholder')}
                  autoComplete="off"
                  spellCheck={false}
                  rows={3}
                  className="w-full resize-none rounded-lg border border-input bg-transparent px-3 py-2 font-mono text-[13px] leading-relaxed outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
                  onChange={(e) => setImportRecoveryKey(e.target.value)}
                />
              )}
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
            <Button
              type="button"
              variant="ghost"
              disabled={previewBackupMutation.isPending || importBackupMutation.isPending}
              onClick={() => {
                setPickedBackup(null)
                setImportUnlockMode('passphrase')
                setImportPass('')
                setImportRecoveryKey('')
                setImportPreview(null)
                setImportError(null)
              }}
            >
              {t('syncBackup.cancel')}
            </Button>
            {!importPreview ? (
              <Button
                type="button"
                disabled={
                  previewBackupMutation.isPending ||
                  (importUnlockMode === 'recoveryKey'
                    ? importRecoveryKey.trim().length === 0
                    : importPass.length === 0)
                }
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
