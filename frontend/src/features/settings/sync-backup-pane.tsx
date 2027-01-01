import { useEffect, useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Alert02Icon,
  CheckmarkCircle02Icon,
  CloudSyncIcon,
  Copy01Icon,
  Edit02Icon,
  Shield01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Button } from '@/components/ui/button'
import { writeClipboardText } from '@/lib/clipboard'
import { Checkbox } from '@/components/ui/checkbox'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import type {
  Account,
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
import { normalizeRecoveryKeyInput, recoveryKeyText } from '@/lib/recovery-key'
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

/** Resolve a synced account ID to its display name; fall back to address, then the raw ID. */
function accountLabel(accounts: Account[] | undefined, accountId: string): string {
  const account = accounts?.find((item) => item.id === accountId)
  if (!account) return accountId
  const displayName = account.displayName.trim()
  return displayName || account.emailAddress || accountId
}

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
        {preview.remoteContactCount > 0 && (
          <li>{t('syncBackup.previewContacts', { count: preview.remoteContactCount })}</li>
        )}
        <li>{t('syncBackup.previewSignatures', { count: preview.remoteSignatureCount })}</li>
        <li>{t('syncBackup.previewTemplates', { count: preview.remoteTemplateCount })}</li>
        <li>{t('syncBackup.previewTags', { count: preview.remoteTagCount })}</li>
        <li>{t('syncBackup.previewRules', { count: preview.remoteRuleCount })}</li>
        {preview.remoteOpenpgpKeyCount > 0 && (
          <li>{t('syncBackup.previewOpenpgpKeys', { count: preview.remoteOpenpgpKeyCount })}</li>
        )}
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

function SyncCategoryRow({
  id,
  anchor,
  label,
  checked,
  disabled,
  items,
  note,
  extraControl,
  onCheckedChange,
}: {
  id: string
  anchor: string
  label: string
  checked: boolean
  disabled: boolean
  items: string[]
  note?: string
  extraControl?: React.ReactNode
  onCheckedChange: (checked: boolean) => void
}) {
  return (
    <div
      data-settings-row=""
      data-settings-anchor={anchor}
      data-sync-active={checked ? 'true' : 'false'}
      className="flex items-start justify-between gap-4 py-3"
    >
      <div className="flex min-w-0 flex-1 flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <span
            aria-hidden="true"
            className={cn(
              'size-1.5 shrink-0 rounded-full transition-colors',
              checked ? 'bg-primary' : 'border border-muted-foreground/45 bg-transparent',
            )}
          />
          <label
            htmlFor={id}
            className={cn(
              'cursor-pointer text-sm leading-snug font-medium transition-colors',
              checked ? 'text-foreground' : 'text-muted-foreground',
            )}
          >
            {label}
          </label>
        </div>
        <div className="flex flex-wrap items-center gap-1.5 pl-3.5">
          {items.map((item) => (
            <span
              key={item}
              className={cn(
                'inline-flex items-center rounded-md px-2 py-0.5 text-[11px] leading-tight transition-colors',
                checked
                  ? 'bg-primary/8 text-foreground/85 dark:bg-primary/15'
                  : 'bg-muted/65 text-muted-foreground/75',
              )}
            >
              {item}
            </span>
          ))}
        </div>
        {note && (
          <p className="pl-3.5 text-[11px] leading-relaxed text-muted-foreground">{note}</p>
        )}
      </div>
      <div className="flex shrink-0 items-center gap-2 pt-0.5">
        {extraControl}
        <Switch
          id={id}
          checked={checked}
          disabled={disabled}
          onCheckedChange={onCheckedChange}
        />
      </div>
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
  const accountsQuery = useQuery({
    queryKey: ['accounts'],
    queryFn: () => client.listAccounts(),
  })
  const accounts = accountsQuery.data
  const accountsSettled = !accountsQuery.isPending

  useEffect(() => {
    return client.onE2eeSync((changed) => {
      queryClient.setQueryData(e2eeSyncKeys.status(), changed.status)
    })
  }, [client, queryClient])

  const status = statusQuery.data
  const [actionError, setActionError] = useState<unknown>(null)
  const [noticeText, setNoticeText] = useState<string | null>(null)
  const [locationCopyState, setLocationCopyState] = useState<'idle' | 'copied'>('idle')
  const copyTimerRef = useRef<number | null>(null)

  // Destructive confirmation dialogs
  const [disconnectConfirmOpen, setDisconnectConfirmOpen] = useState(false)
  const [clearSecretsConfirmOpen, setClearSecretsConfirmOpen] = useState(false)

  // One-step provider setup modal state
  const [providerModalKind, setProviderModalKind] = useState<E2eeBackendKind | null>(null)
  const [modalForm, setModalForm] = useState<BackendFormState>(() => emptyBackendForm(null))
  const [modalRoute, setModalRoute] = useState<ServiceRoute>({ kind: 'inherit' })
  const [modalRoutePassword, setModalRoutePassword] = useState<SecretUpdate>({ action: 'keep' })
  const [modalRoutePwVersion, setModalRoutePwVersion] = useState(0)
  const [modalVaultMode, setModalVaultMode] = useState<'create' | 'existing'>('create')
  const [modalExistingAuthMode, setModalExistingAuthMode] = useState<'passphrase' | 'recoveryKey'>('passphrase')
  const [modalRecoveryKey, setModalRecoveryKey] = useState('')
  const [modalPassphrase, setModalPassphrase] = useState('')
  const [modalPassphraseConfirm, setModalPassphraseConfirm] = useState('')
  const [modalAutoSync, setModalAutoSync] = useState(true)
  const [modalSyncSecrets, setModalSyncSecrets] = useState(false)
  const [modalError, setModalError] = useState<unknown>(null)
  const [modalValidationMessage, setModalValidationMessage] = useState<string | null>(null)
  const [modalTestResult, setModalTestResult] = useState<E2eeConnectionTestResult | null>(null)

  const webdavUrlInputRef = useRef<HTMLInputElement | null>(null)
  const s3EndpointInputRef = useRef<HTMLInputElement | null>(null)
  const s3BucketInputRef = useRef<HTMLInputElement | null>(null)
  const repoSlugInputRef = useRef<HTMLInputElement | null>(null)
  const modalRecoveryKeyInputRef = useRef<HTMLTextAreaElement | null>(null)
  const modalPassphraseInputRef = useRef<HTMLInputElement | null>(null)
  const modalConfirmPassphraseInputRef = useRef<HTMLInputElement | null>(null)
  const modalTestSeqRef = useRef(0)

  const invalidateModalTest = () => {
    modalTestSeqRef.current += 1
    setModalTestResult(null)
    setModalValidationMessage(null)
    setModalError(null)
  }

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
    }
  }, [])

  // Dangerous connection confirmation dialog (WebDAV/S3 only)
  const [dangerConfirm, setDangerConfirm] = useState<PendingDangerConfirm | null>(null)
  const [certDraft, setCertDraft] = useState('')

  // Unlock & first-join merge preview dialogs
  const [unlockDialogOpen, setUnlockDialogOpen] = useState(false)
  const [unlockPassphrase, setUnlockPassphrase] = useState('')
  const [unlockError, setUnlockError] = useState<unknown>(null)
  const [mergePreview, setMergePreview] = useState<E2eeMergePreview | null>(null)
  const [mergeStrategy, setMergeStrategy] = useState<E2eeMergeStrategy>('merge')
  const [mergeEnableSecrets, setMergeEnableSecrets] = useState(false)
  const [pendingUnlockPassphrase, setPendingUnlockPassphrase] = useState('')
  const [pendingUnlockRecoveryKey, setPendingUnlockRecoveryKey] = useState('')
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
    mutationFn: async () => {
      const seq = ++modalTestSeqRef.current
      const result = await client.e2eeSyncTestConnection({
        backend: toBackendInput(modalForm),
        route: modalRoute,
        routePassword: modalRoutePassword,
      })
      return { seq, result }
    },
    onSuccess: ({ seq, result }) => {
      if (seq !== modalTestSeqRef.current) return
      setModalError(null)
      setModalValidationMessage(null)
      setModalTestResult(result)
      if (result.reachable && !result.remoteIncompatibleFormat) {
        if (result.remoteVaultExists) {
          setModalVaultMode('existing')
          if (modalExistingAuthMode === 'passphrase') {
            setModalPassphraseConfirm('')
          }
        } else {
          setModalExistingAuthMode('passphrase')
          setModalRecoveryKey('')
          setModalVaultMode((prev) => {
            if (prev !== 'create') {
              queueMicrotask(() => modalConfirmPassphraseInputRef.current?.focus())
            }
            return 'create'
          })
        }
      }
      if (result.certificateRejected) {
        setCertDraft(result.certificateRejected.sha256)
      }
    },
    onError: (err) => {
      if (providerModalKind === null) return
      setModalTestResult(null)
      setModalValidationMessage(null)
      setModalError(err)
    },
  })

  const saveProviderMutation = useMutation({
    mutationFn: async ({
      editingSameUnlocked,
      vaultMode,
      existingAuthMode,
      recoveryKey,
      autoSync,
      syncSecrets,
      hasVerifiedExistingVault,
    }: {
      editingSameUnlocked: boolean
      vaultMode: 'create' | 'existing'
      existingAuthMode: 'passphrase' | 'recoveryKey'
      recoveryKey?: string
      autoSync: boolean
      syncSecrets: boolean
      hasVerifiedExistingVault: boolean
    }) => {
      if (!status) throw new Error('status not loaded')
      if (!editingSameUnlocked && vaultMode === 'existing' && !hasVerifiedExistingVault) {
        const probe = await client.e2eeSyncTestConnection({
          backend: toBackendInput(modalForm),
          route: modalRoute,
          routePassword: modalRoutePassword,
        })
        if (!probe.reachable) {
          return { kind: 'probeFailed' as const, probe }
        }
        if (probe.remoteIncompatibleFormat) {
          return { kind: 'probeIncompatible' as const, probe }
        }
        if (!probe.remoteVaultExists) {
          return { kind: 'needsCreateConfirm' as const, probe }
        }
      }

      const wasUnconfigured = status.phase === 'unconfigured' || !status.backend
      const previousCategories = status.categories
      const previousRoute = status.route
      const nextCategories = editingSameUnlocked
        ? status.categories
        : { ...status.categories, secrets: syncSecrets }
      const nextAutoSync = editingSameUnlocked ? status.autoSync : autoSync
      const savedStatus = await client.e2eeSyncSaveConfig({
        backend: toBackendInput(modalForm),
        categories: nextCategories,
        autoSync: nextAutoSync,
        route: modalRoute,
        routePassword: modalRoutePassword,
      })
      updateCachedStatus(savedStatus)

      const shouldUnlock = modalPassphrase.length > 0 || !editingSameUnlocked
      if (!shouldUnlock) {
        return { kind: 'savedOnly' as const, status: savedStatus }
      }
      const usingRecoveryKey = !editingSameUnlocked && vaultMode === 'existing' && existingAuthMode === 'recoveryKey'
      try {
        const outcome = await client.e2eeSyncSetupOrUnlock({
          passphrase: modalPassphrase,
          ...(usingRecoveryKey && recoveryKey ? { recoveryKey } : {}),
          confirmMerge: null,
        })
        return {
          kind: 'unlocked' as const,
          outcome,
          passphrase: modalPassphrase,
          recoveryKey: usingRecoveryKey ? recoveryKey : undefined,
        }
      } catch (err) {
        if (wasUnconfigured) {
          // Roll back half-saved uninitialized config (including categories and route) so closing
          // the modal never strands a first-time user in Locked or retains partial edits.
          try {
            let reverted = await client.e2eeSyncDisconnect()
            reverted = await client.e2eeSyncSaveConfig({
              backend: null,
              categories: previousCategories,
              autoSync: false,
              route: previousRoute,
              routePassword: { action: 'keep' },
            })
            updateCachedStatus(reverted)
          } catch {
            // Preserve the original setup error.
          }
        }
        throw err
      }
    },
    onSuccess: (result) => {
      if (result.kind === 'probeFailed' || result.kind === 'probeIncompatible') {
        setModalError(null)
        setModalValidationMessage(null)
        setModalTestResult(result.probe)
        if (result.probe.certificateRejected) {
          setCertDraft(result.probe.certificateRejected.sha256)
        }
        return
      }
      if (result.kind === 'needsCreateConfirm') {
        setModalError(null)
        setModalTestResult(result.probe)
        setModalVaultMode('create')
        setModalExistingAuthMode('passphrase')
        setModalRecoveryKey('')
        setModalPassphraseConfirm('')
        setModalValidationMessage(t('syncBackup.probeEmptyRequiresConfirm'))
        queueMicrotask(() => modalConfirmPassphraseInputRef.current?.focus())
        return
      }
      setModalError(null)
      setModalValidationMessage(null)
      setActionError(null)
      setProviderModalKind(null)
      setModalExistingAuthMode('passphrase')
      setModalRecoveryKey('')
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
        setPendingUnlockRecoveryKey(result.recoveryKey ?? '')
        setMergeStrategy('merge')
        setMergeEnableSecrets(false)
        setMergeError(null)
        setMergePreview(result.outcome.preview)
      } else {
        setNoticeText(
          result.recoveryKey
            ? t('syncBackup.passphraseResetNotice')
            : t('syncBackup.unlockedNotice'),
        )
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
      setModalValidationMessage(null)
      setModalError(err)
    },
  })

  const setupUnlockMutation = useMutation({
    mutationFn: async ({
      pass,
      recoveryKey,
      strategy,
      enableSecrets,
    }: {
      pass: string
      recoveryKey?: string
      strategy: E2eeMergeStrategy | null
      enableSecrets?: boolean
    }) => {
      const enabledSecretsBeforeMerge = Boolean(
        enableSecrets && status && status.backend && !status.categories.secrets,
      )
      const previousCategories = status?.categories
      if (enabledSecretsBeforeMerge && status?.backend) {
        const updated = await client.e2eeSyncSaveConfig({
          backend: toBackendInput(emptyBackendForm(status.backend)),
          categories: { ...status.categories, secrets: true },
          autoSync: status.autoSync,
          route: status.route,
          routePassword: { action: 'keep' },
        })
        updateCachedStatus(updated)
      }
      try {
        return await client.e2eeSyncSetupOrUnlock({
          passphrase: pass,
          ...(recoveryKey ? { recoveryKey } : {}),
          confirmMerge: strategy,
        })
      } catch (err) {
        if (enabledSecretsBeforeMerge && status?.backend && previousCategories) {
          try {
            const reverted = await client.e2eeSyncSaveConfig({
              backend: toBackendInput(emptyBackendForm(status.backend)),
              categories: previousCategories,
              autoSync: status.autoSync,
              route: status.route,
              routePassword: { action: 'keep' },
            })
            updateCachedStatus(reverted)
          } catch {
            // Preserve the original merge error.
          }
        }
        throw err
      }
    },
    onSuccess: (outcome, vars) => {
      setActionError(null)
      setUnlockError(null)
      setMergeError(null)
      if (outcome.state === 'needsMergeConfirmation') {
        setUnlockDialogOpen(false)
        setUnlockPassphrase('')
        setPendingUnlockPassphrase(vars.pass)
        setPendingUnlockRecoveryKey(vars.recoveryKey ?? '')
        setMergeStrategy('merge')
        setMergeEnableSecrets(false)
        setMergePreview(outcome.preview)
      } else {
        setUnlockDialogOpen(false)
        setUnlockPassphrase('')
        setMergePreview(null)
        setMergeEnableSecrets(false)
        setPendingUnlockPassphrase('')
        setPendingUnlockRecoveryKey('')
        setNoticeText(
          vars.recoveryKey
            ? t('syncBackup.passphraseResetNotice')
            : t('syncBackup.unlockedNotice'),
        )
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
      setDisconnectConfirmOpen(false)
      setNoticeText(t('syncBackup.disconnectedNotice'))
      updateCachedStatus(next)
    },
    onError: (err) => {
      setDisconnectConfirmOpen(false)
      setActionError(err)
    },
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
    mutationFn: async () => {
      const normalizedKey = normalizeRecoveryKeyInput(resetRecoveryKey)
      // When this device has not bound a vault yet (e.g. saved backend while holding local
      // accounts), route through `setup_or_unlock` so a merge preview can confirm before joining.
      if (!status?.vaultId) {
        const outcome = await client.e2eeSyncSetupOrUnlock({
          passphrase: resetNextPass,
          recoveryKey: normalizedKey,
          confirmMerge: null,
        })
        return {
          kind: 'setupOutcome' as const,
          outcome,
          passphrase: resetNextPass,
          recoveryKey: normalizedKey,
        }
      }
      const next = await client.e2eeSyncResetPassphrase({
        recoveryKey: normalizedKey,
        newPassphrase: resetNextPass,
      })
      return { kind: 'resetDone' as const, status: next }
    },
    onSuccess: (result) => {
      setResetPassError(null)
      setActionError(null)
      setResetPassOpen(false)
      setResetRecoveryKey('')
      setResetNextPass('')
      setResetNextPassConfirm('')
      if (result.kind === 'setupOutcome') {
        if (result.outcome.state === 'needsMergeConfirmation') {
          setPendingUnlockPassphrase(result.passphrase)
          setPendingUnlockRecoveryKey(result.recoveryKey)
          setMergeStrategy('merge')
          setMergeEnableSecrets(false)
          setMergeError(null)
          setMergePreview(result.outcome.preview)
          return
        }
        setNoticeText(t('syncBackup.passphraseResetNotice'))
        updateCachedStatus(result.outcome.status)
        invalidateSyncedCaches(queryClient)
        return
      }
      setNoticeText(t('syncBackup.passphraseResetNotice'))
      updateCachedStatus(result.status)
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
      setClearSecretsConfirmOpen(false)
      setNoticeText(t('syncBackup.remoteSecretsClearedNotice'))
      updateCachedStatus(next)
    },
    onError: (err) => {
      setClearSecretsConfirmOpen(false)
      setActionError(err)
    },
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
      ? { recoveryKey: normalizeRecoveryKeyInput(importRecoveryKey) }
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
    if (!status.backend || status.backend.kind !== modalForm.kind || !isUnlocked) {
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
    modalTestSeqRef.current += 1
    setModalForm(emptyBackendForm(existingSame, kind))
    setModalRoute(status.route)
    setModalRoutePassword({ action: 'keep' })
    setModalPassphrase('')
    setModalPassphraseConfirm('')
    setModalRecoveryKey('')
    setModalExistingAuthMode('passphrase')
    setModalVaultMode(existingSame && status.vaultId ? 'existing' : 'create')
    setModalAutoSync(existingSame && isUnlocked ? status.autoSync : true)
    setModalSyncSecrets(status.categories.secrets)
    setModalError(null)
    setModalValidationMessage(null)
    setModalTestResult(null)
    setProviderModalKind(kind)
  }

  const closeProviderModal = () => {
    modalTestSeqRef.current += 1
    setProviderModalKind(null)
    setModalExistingAuthMode('passphrase')
    setModalRecoveryKey('')
    setModalPassphrase('')
    setModalPassphraseConfirm('')
    setModalError(null)
    setModalValidationMessage(null)
    setModalTestResult(null)
  }

  const switchModalProvider = (kind: E2eeBackendKind) => {
    if (kind === modalForm.kind) return
    const existingSame = status.backend?.kind === kind ? status.backend : null
    invalidateModalTest()
    setModalForm(emptyBackendForm(existingSame, kind))
    setModalPassphrase('')
    setModalPassphraseConfirm('')
    setModalRecoveryKey('')
    setModalExistingAuthMode('passphrase')
    setModalVaultMode(existingSame && status.vaultId ? 'existing' : 'create')
    setProviderModalKind(kind)
  }

  const modalCreatingNewVault = !isEditingSameUnlockedBackend && modalVaultMode === 'create'
  const modalUsingRecoveryKey =
    !isEditingSameUnlockedBackend &&
    modalVaultMode === 'existing' &&
    modalExistingAuthMode === 'recoveryKey'
  const modalNeedsPassphraseConfirm = modalCreatingNewVault || modalUsingRecoveryKey
  const modalPassphraseMismatch =
    modalNeedsPassphraseConfirm &&
    modalPassphraseConfirm.length > 0 &&
    modalPassphrase !== modalPassphraseConfirm
  const modalIsJianguoyun =
    modalForm.kind === 'webdav' && modalForm.webdavUrl.toLowerCase().includes('jianguoyun.com')

  const validateConnectionFields = (): boolean => {
    if (modalForm.kind === 'webdav' && modalForm.webdavUrl.trim().length === 0) {
      setModalError(null)
      setModalValidationMessage(t('syncBackup.validationWebdavUrlRequired'))
      webdavUrlInputRef.current?.focus()
      return false
    }
    if (modalForm.kind === 's3') {
      if (modalForm.s3Endpoint.trim().length === 0) {
        setModalError(null)
        setModalValidationMessage(t('syncBackup.validationS3EndpointRequired'))
        s3EndpointInputRef.current?.focus()
        return false
      }
      if (modalForm.s3Bucket.trim().length === 0) {
        setModalError(null)
        setModalValidationMessage(t('syncBackup.validationS3BucketRequired'))
        s3BucketInputRef.current?.focus()
        return false
      }
    }
    if (modalIsRepoKind && modalForm.repoSlug.trim().length === 0) {
      setModalError(null)
      setModalValidationMessage(t('syncBackup.validationRepoRequired'))
      repoSlugInputRef.current?.focus()
      return false
    }
    setModalValidationMessage(null)
    return true
  }

  const handleModalTestClick = () => {
    if (!validateConnectionFields()) return
    setModalError(null)
    modalTestMutation.mutate()
  }

  const handleModalSaveClick = () => {
    if (!validateConnectionFields()) return
    let normalizedRecoveryKey: string | undefined
    if (!isEditingSameUnlockedBackend) {
      if (
        modalVaultMode === 'existing' &&
        modalTestResult?.reachable &&
        !modalTestResult.remoteIncompatibleFormat &&
        !modalTestResult.remoteVaultExists
      ) {
        setModalError(null)
        setModalVaultMode('create')
        setModalExistingAuthMode('passphrase')
        setModalRecoveryKey('')
        setModalPassphraseConfirm('')
        setModalValidationMessage(t('syncBackup.probeEmptyRequiresConfirm'))
        queueMicrotask(() => modalConfirmPassphraseInputRef.current?.focus())
        return
      }
      if (modalUsingRecoveryKey) {
        normalizedRecoveryKey = normalizeRecoveryKeyInput(modalRecoveryKey)
        if (normalizedRecoveryKey.length === 0) {
          setModalError(null)
          setModalValidationMessage(t('syncBackup.validationRecoveryKeyRequired'))
          modalRecoveryKeyInputRef.current?.focus()
          return
        }
      }
      if (modalPassphrase.length === 0) {
        setModalError(null)
        setModalValidationMessage(t('syncBackup.validationPassphraseRequired'))
        modalPassphraseInputRef.current?.focus()
        return
      }
      if (modalNeedsPassphraseConfirm) {
        if (modalPassphraseConfirm.length === 0) {
          setModalError(null)
          setModalValidationMessage(t('syncBackup.validationConfirmPassphraseRequired'))
          modalConfirmPassphraseInputRef.current?.focus()
          return
        }
        if (modalPassphrase !== modalPassphraseConfirm) {
          setModalError(null)
          setModalValidationMessage(t('syncBackup.validationPassphraseMismatch'))
          modalConfirmPassphraseInputRef.current?.focus()
          return
        }
      }
    }
    const hasVerifiedExistingVault = Boolean(
      modalTestResult?.reachable &&
        !modalTestResult.remoteIncompatibleFormat &&
        modalTestResult.remoteVaultExists,
    )
    setModalError(null)
    setModalValidationMessage(null)
    saveProviderMutation.mutate({
      editingSameUnlocked: isEditingSameUnlockedBackend,
      vaultMode: modalVaultMode,
      existingAuthMode: modalExistingAuthMode,
      recoveryKey: normalizedRecoveryKey,
      autoSync: modalAutoSync,
      syncSecrets: modalSyncSecrets,
      hasVerifiedExistingVault,
    })
  }

  const applyDangerConfirm = () => {
    if (!dangerConfirm) return
    invalidateModalTest()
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
        copyText: b.url.trim() || null,
      }
    }
    if (b.kind === 's3') {
      const loc = `${b.bucket}${b.prefix ? `/${b.prefix}` : ''}`
      return {
        provider: 'S3',
        location: loc,
        copyText: loc.trim() || null,
      }
    }
    if (b.kind === 'githubGist' || b.kind === 'gitee') {
      const provider =
        b.kind === 'githubGist'
          ? !b.credentialConfigured && githubCliSupported
            ? 'GitHub Gist (gh)'
            : 'GitHub Gist'
          : 'Gitee'
      const rawId = b.gistId.trim()
      const idText = rawId || t('syncBackup.serverAutoCreateGist')
      const location = b.filename ? `${idText} (${b.filename})` : idText
      return { provider, location, copyText: rawId || null }
    }
    const provider = b.kind === 'gitea' ? 'Gitea' : b.kind === 'gitlab' ? 'GitLab' : 'CNB'
    const filePath = b.filePath || DEFAULT_REPO_FILE_PATH
    return {
      provider,
      location: `${b.repo} (${filePath})`,
      copyText: b.repo.trim() || null,
    }
  })()

  const handleCopyLocation = async () => {
    const text = serverSummaryLines?.copyText
    if (!text) return
    try {
      const ok = await writeClipboardText(text)
      if (!ok) return
      setLocationCopyState('copied')
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current)
      }
      copyTimerRef.current = window.setTimeout(() => {
        setLocationCopyState('idle')
        copyTimerRef.current = null
      }, 2000)
    } catch {
      // Clipboard write is best-effort for location copy.
    }
  }

  const isManualOnlyIdle = status.phase === 'idle' && !status.autoSync
  const phaseBadgeText = isManualOnlyIdle
    ? t('syncBackup.phase_manualOnly')
    : t(`syncBackup.phase_${status.phase}`)
  const phaseBadgeClass = isManualOnlyIdle
    ? 'bg-amber-500/12 text-amber-700 dark:text-amber-300'
    : phaseBadgeStyle(status.phase)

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
    modalForm.kind === 'webdav'
      ? t('syncBackup.modalWebdavTitle')
      : modalForm.kind === 's3'
        ? t('syncBackup.modalS3Title')
        : modalForm.kind === 'githubGist'
          ? t('syncBackup.modalGithubTitle')
          : modalForm.kind === 'gitee'
            ? t('syncBackup.modalGiteeTitle')
            : modalForm.kind === 'gitea'
              ? t('syncBackup.modalGiteaTitle')
              : modalForm.kind === 'gitlab'
                ? t('syncBackup.modalGitlabTitle')
                : t('syncBackup.modalCnbTitle')

  const modalDesc =
    modalForm.kind === 'webdav'
      ? t('syncBackup.modalWebdavDesc')
      : modalForm.kind === 's3'
        ? t('syncBackup.modalS3Desc')
        : modalForm.kind === 'githubGist'
          ? githubCliSupported
            ? t('syncBackup.modalGithubDescWithGhCli')
            : t('syncBackup.modalGithubDesc')
          : modalForm.kind === 'gitee'
            ? t('syncBackup.modalGiteeDesc')
            : modalForm.kind === 'gitea'
              ? t('syncBackup.modalGiteaDesc')
              : modalForm.kind === 'gitlab'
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

      {/* Card 1: Cloud Sync */}
      <SettingsGroup
        title={t('syncBackup.cloudSyncSection')}
        anchor="syncBackup.cloudSync"
        badge={
          <span
            data-testid="e2ee-sync-phase-badge"
            className={cn(
              'inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium',
              phaseBadgeClass,
            )}
          >
            {phaseBadgeText}
          </span>
        }
      >
        {/* Row 1: Bound storage card (configured) or 7-provider selector (unconfigured) */}
        <div
          data-settings-row=""
          data-settings-anchor="syncBackup.server"
          className="flex flex-col gap-3"
        >
          <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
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
                  <div className="flex flex-wrap items-center gap-1.5">
                    <p className="break-all font-mono text-[11px] leading-relaxed text-muted-foreground/90 select-text">
                      {serverSummaryLines.location}
                    </p>
                    {serverSummaryLines.copyText && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="xs"
                        className="h-5 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
                        aria-label={t('syncBackup.copyLocation')}
                        onClick={() => void handleCopyLocation()}
                      >
                        <HugeiconsIcon
                          icon={locationCopyState === 'copied' ? Tick02Icon : Copy01Icon}
                          strokeWidth={2}
                          className="size-3"
                        />
                        <span>
                          {locationCopyState === 'copied'
                            ? t('syncBackup.copiedLocation')
                            : t('syncBackup.recoveryKeyCopy')}
                        </span>
                      </Button>
                    )}
                  </div>
                </>
              ) : (
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t('syncBackup.serverUnconfiguredDesc')}
                </p>
              )}
            </div>

            {status.backend && (
              <div className="flex shrink-0 items-center gap-1.5">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={() => openProviderModal(status.backend!.kind)}
                >
                  <HugeiconsIcon icon={Edit02Icon} strokeWidth={1.75} className="size-3.5" />
                  <span>{t('syncBackup.editConnection')}</span>
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  className="text-destructive hover:bg-destructive/10 hover:text-destructive"
                  onClick={() => setDisconnectConfirmOpen(true)}
                >
                  {t('syncBackup.disconnectShort')}
                </Button>
              </div>
            )}
          </div>

          {!status.backend && (
            <div className="flex flex-col gap-2">
              <div className="flex flex-wrap items-center gap-1.5">
                {PROVIDER_BUTTONS.map(({ kind, key }) => (
                  <Button
                    key={kind}
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => openProviderModal(kind)}
                  >
                    {t(`syncBackup.${key}`)}
                  </Button>
                ))}
              </div>
              <p
                data-settings-anchor="syncBackup.security"
                className="text-[11px] leading-relaxed text-muted-foreground"
              >
                {t('syncBackup.unconfiguredRecoveryHint')}
              </p>
            </div>
          )}
        </div>

        {/* Locked guidance banner when configured but awaiting passphrase */}
        {status.backend && !isUnlocked && (
          <div
            data-settings-row=""
            data-settings-anchor="syncBackup.security"
            data-testid="e2ee-locked-banner"
            className="flex flex-wrap items-center justify-between gap-3 rounded-lg bg-amber-500/10 px-3.5 py-3"
          >
            <div className="flex min-w-0 flex-1 items-start gap-2.5">
              <HugeiconsIcon
                icon={Alert02Icon}
                strokeWidth={2}
                className="mt-0.5 size-4 shrink-0 text-amber-700 dark:text-amber-300"
              />
              <div className="flex min-w-0 flex-col gap-0.5">
                <span className="text-xs font-medium text-amber-900 dark:text-amber-100">
                  {t('syncBackup.lockedBannerTitle')}
                </span>
                <span className="text-xs leading-relaxed text-amber-800/90 dark:text-amber-200/90">
                  {t('syncBackup.lockedBannerDesc')}
                </span>
              </div>
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => {
                  setResetPassError(null)
                  setResetPassOpen(true)
                }}
              >
                {t('syncBackup.resetWithRecoveryShort')}
              </Button>
              <Button
                type="button"
                variant="default"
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
            </div>
          </div>
        )}

        {/* Row 2: Auto sync (always rendered so Settings Search anchor `syncBackup.autoSync` stays reachable) */}
        <SettingsRow
          label={t('syncBackup.autoSyncShortLabel')}
          description={
            status.backend && !status.autoSync ? (
              <span className="flex flex-col gap-1">
                <span>{t('syncBackup.autoSyncShortDesc')}</span>
                <span
                  data-testid="e2ee-autosync-off-reminder"
                  className="text-amber-700 dark:text-amber-300"
                >
                  {status.pendingChanges > 0
                    ? t('syncBackup.autoSyncOffPendingReminder', { count: status.pendingChanges })
                    : t('syncBackup.autoSyncOffReminder')}
                </span>
              </span>
            ) : (
              t('syncBackup.autoSyncShortDesc')
            )
          }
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

        {/* Prominent credentials-sync shortcut banner when connected but secrets sync is still off */}
        {status.backend && !status.categories.secrets && (
          <div
            data-settings-row=""
            data-testid="e2ee-secrets-off-banner"
            className="flex flex-wrap items-center justify-between gap-3 py-3"
          >
            <div className="flex min-w-0 flex-1 items-start gap-2.5">
              <HugeiconsIcon
                icon={Shield01Icon}
                strokeWidth={1.75}
                className="mt-0.5 size-4 shrink-0 text-amber-700 dark:text-amber-300"
              />
              <div className="flex min-w-0 flex-col gap-0.5">
                <span className="text-xs font-medium text-foreground">
                  {t('syncBackup.secretsOffBannerTitle')}
                </span>
                <span className="text-xs leading-relaxed text-muted-foreground">
                  {t('syncBackup.secretsOffBannerDesc')}
                </span>
              </div>
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => toggleCategory('secrets', true)}
            >
              {t('syncBackup.secretsOffEnableButton')}
            </Button>
          </div>
        )}

        {/* Row 3: Sync actions (Sync now & Restore from remote stay top-level when unlocked) */}
        {status.backend && isUnlocked && (
          <SettingsRow
            label={t('syncBackup.syncRowLabel')}
            description={syncRowDescription}
            anchor="syncBackup.syncActions"
          >
            <div className="flex flex-wrap items-center justify-end gap-2">
              <Button
                type="button"
                variant="default"
                size="sm"
                disabled={busy || status.phase === 'syncing'}
                onClick={() => runNowMutation.mutate()}
              >
                <HugeiconsIcon
                  icon={CloudSyncIcon}
                  strokeWidth={1.75}
                  className={cn(
                    'size-3.5',
                    status.phase === 'syncing' && 'animate-pulse motion-reduce:animate-none',
                  )}
                />
                <span>{t('syncBackup.syncNow')}</span>
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy || status.phase === 'syncing'}
                onClick={() => {
                  setRestoreRemoteError(null)
                  setRestoreRemoteOpen(true)
                }}
              >
                {t('syncBackup.restoreFromRemoteButton')}
              </Button>
            </div>
          </SettingsRow>
        )}

        {/* Row 4: Encryption key & device security controls (only when unlocked) */}
        {status.backend && isUnlocked && (
          <SettingsRow
            label={t('syncBackup.securityRowLabel')}
            description={t('syncBackup.securityRowDesc')}
            anchor="syncBackup.security"
            wideControl
          >
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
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
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => {
                  setChangePassError(null)
                  setChangePassOpen(true)
                }}
              >
                {t('syncBackup.changePassphrase')}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => {
                  setResetPassError(null)
                  setResetPassOpen(true)
                }}
              >
                {t('syncBackup.resetWithRecoveryShort')}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => lockMutation.mutate()}
              >
                {t('syncBackup.lockDevice')}
              </Button>
            </div>
          </SettingsRow>
        )}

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
            {accountsSettled && status.accountsNeedingOauth.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                <HugeiconsIcon icon={Alert02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span className="select-text">
                  {t('syncBackup.oauthAttention', {
                    accounts: status.accountsNeedingOauth.map((accountId) => accountLabel(accounts, accountId)).join('、'),
                  })}
                </span>
              </div>
            )}
            {accountsSettled && status.accountsNeedingSecurityConfirmation.length > 0 && (
              <div className="flex items-start gap-2 rounded-lg bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-200">
                <HugeiconsIcon icon={Shield01Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                <span className="select-text">
                  {t('syncBackup.securityAttention', {
                    accounts: status.accountsNeedingSecurityConfirmation
                      .map((accountId) => accountLabel(accounts, accountId))
                      .join('、'),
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

      {/* Card 2: What to Sync (Grouped, chip-annotated for instant ON/OFF scanning) */}
      {(() => {
        const categoryFlags = [
          status.categories.accounts,
          status.categories.contacts,
          status.categories.organize,
          status.categories.composeAssets,
          status.categories.preferences,
          status.categories.openpgp,
          status.categories.secrets,
          status.categories.networkRoutes,
          status.categories.offlineCache,
        ]
        const enabledCount = categoryFlags.filter(Boolean).length
        const totalCount = categoryFlags.length
        return (
          <SettingsGroup
            title={t('syncBackup.categoriesSection')}
            anchor="syncBackup.categories"
            badge={
              <span
                data-testid="e2ee-categories-count-badge"
                className={cn(
                  'inline-flex items-center rounded-full px-2 py-0.5 text-[11px] font-medium',
                  enabledCount > 0
                    ? 'bg-primary/10 text-primary'
                    : 'bg-muted text-muted-foreground',
                )}
              >
                {t('syncBackup.categoriesEnabledBadge', {
                  enabled: enabledCount,
                  total: totalCount,
                })}
              </span>
            }
          >
            <p className="py-3 text-xs leading-relaxed text-muted-foreground">
              {t('syncBackup.categoriesBoundaryNote')}
            </p>

            <div
              data-settings-notice=""
              className="pt-2 pb-1 text-[11px] font-medium tracking-wide text-muted-foreground"
            >
              {t('syncBackup.categoriesRegularGroup')}
            </div>

            <SyncCategoryRow
              id="e2ee-cat-accounts"
              anchor="syncBackup.catAccounts"
              label={t('syncBackup.catAccounts')}
              checked={status.categories.accounts}
              disabled={busy}
              items={[
                t('syncBackup.chipAccountsConnections'),
                t('syncBackup.chipSenderAliases'),
                t('syncBackup.chipAccountOrder'),
                t('syncBackup.chipFolderRoles'),
                t('syncBackup.chipFolderPinsAndOrder'),
              ]}
              note={t('syncBackup.catAccountsNote')}
              onCheckedChange={(checked) => toggleCategory('accounts', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-contacts"
              anchor="syncBackup.catContacts"
              label={t('syncBackup.catContacts')}
              checked={status.categories.contacts}
              disabled={busy}
              items={[
                t('syncBackup.chipSavedContacts'),
                t('syncBackup.chipContactGroups'),
                t('syncBackup.chipSenderAggregations'),
                t('syncBackup.chipSuggestionSuppressions'),
              ]}
              onCheckedChange={(checked) => toggleCategory('contacts', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-organize"
              anchor="syncBackup.catOrganize"
              label={t('syncBackup.catOrganize')}
              checked={status.categories.organize}
              disabled={busy}
              items={[
                t('syncBackup.chipMailCategories'),
                t('syncBackup.chipTagsAndMessageTags'),
                t('syncBackup.chipSenderRules'),
                t('syncBackup.chipMailRules'),
              ]}
              onCheckedChange={(checked) => toggleCategory('organize', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-compose"
              anchor="syncBackup.catComposeAssets"
              label={t('syncBackup.catComposeAssets')}
              checked={status.categories.composeAssets}
              disabled={busy}
              items={[
                t('syncBackup.chipSignatures'),
                t('syncBackup.chipTemplates'),
                t('syncBackup.chipDefaultBindings'),
              ]}
              onCheckedChange={(checked) => toggleCategory('composeAssets', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-preferences"
              anchor="syncBackup.catPreferences"
              label={t('syncBackup.catPreferences')}
              checked={status.categories.preferences}
              disabled={busy}
              items={[
                t('syncBackup.chipReadingComposePrefs'),
                t('syncBackup.chipProfiles'),
                t('syncBackup.chipSidebarLayout'),
                t('syncBackup.chipNowAndAiModels'),
                t('syncBackup.chipAlertMutes'),
              ]}
              onCheckedChange={(checked) => toggleCategory('preferences', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-openpgp"
              anchor="syncBackup.catOpenpgp"
              label={t('syncBackup.catOpenpgp')}
              checked={status.categories.openpgp}
              disabled={busy}
              items={[
                t('syncBackup.chipOpenpgpPublicKeys'),
                t('syncBackup.chipOpenpgpSenderDefaults'),
              ]}
              note={t('syncBackup.catOpenpgpNote')}
              onCheckedChange={(checked) => toggleCategory('openpgp', checked)}
            />

            <div
              data-settings-notice=""
              className="pt-4 pb-1 text-[11px] font-medium tracking-wide text-muted-foreground"
            >
              {t('syncBackup.categoriesOptInGroup')}
            </div>

            <SyncCategoryRow
              id="e2ee-cat-secrets"
              anchor="syncBackup.catSecrets"
              label={t('syncBackup.catSecrets')}
              checked={status.categories.secrets}
              disabled={busy}
              items={[
                t('syncBackup.chipMailboxPasswords'),
                t('syncBackup.chipApiKeys'),
                t('syncBackup.chipOpenpgpSecretKeys'),
                t('syncBackup.chipProxyPasswords'),
              ]}
              note={t('syncBackup.catSecretsNote')}
              extraControl={
                isUnlocked ? (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => setClearSecretsConfirmOpen(true)}
                  >
                    {t('syncBackup.clearRemoteSecrets')}
                  </Button>
                ) : undefined
              }
              onCheckedChange={(checked) => toggleCategory('secrets', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-network-routes"
              anchor="syncBackup.catNetworkRoutes"
              label={t('syncBackup.catNetworkRoutes')}
              checked={status.categories.networkRoutes}
              disabled={busy}
              items={[
                t('syncBackup.chipDefaultRoute'),
                t('syncBackup.chipFeatureProxies'),
              ]}
              note={t('syncBackup.catNetworkRoutesNote')}
              onCheckedChange={(checked) => toggleCategory('networkRoutes', checked)}
            />

            <SyncCategoryRow
              id="e2ee-cat-offline-cache"
              anchor="syncBackup.catOfflineCache"
              label={t('syncBackup.catOfflineCache')}
              checked={status.categories.offlineCache}
              disabled={busy}
              items={[
                t('syncBackup.chipGlobalOfflineWindow'),
                t('syncBackup.chipAccountOfflineWindow'),
              ]}
              note={t('syncBackup.catOfflineCacheNote')}
              onCheckedChange={(checked) => toggleCategory('offlineCache', checked)}
            />

            <div data-settings-notice="" className="pt-2">
              <div
                data-testid="e2ee-local-only-strip"
                className="flex flex-col gap-1.5 rounded-lg bg-muted/40 px-3 py-2.5"
              >
                <span className="text-[11px] font-medium text-muted-foreground">
                  {t('syncBackup.localOnlyTitle')}
                </span>
                <div className="flex flex-wrap items-center gap-1.5">
                  {[
                    t('syncBackup.localOnlyMailBodies'),
                    t('syncBackup.localOnlyArchives'),
                    t('syncBackup.localOnlyOauthTokens'),
                    t('syncBackup.localOnlyAiHistory'),
                    t('syncBackup.localOnlyWindowAndPaths'),
                    t('syncBackup.localOnlyMcpAndStartup'),
                  ].map((item) => (
                    <span
                      key={item}
                      className="inline-flex items-center rounded-md bg-background/70 px-2 py-0.5 text-[11px] leading-tight text-muted-foreground"
                    >
                      {item}
                    </span>
                  ))}
                </div>
              </div>
            </div>
          </SettingsGroup>
        )
      })()}

      {/* Card 3: Encrypted `.mailxbak` Backup File (Desktop native dialogs / Web browser download & upload) */}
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

      {/* One-Step Cloud Provider Setup Modal */}
      <Dialog
        open={providerModalKind !== null}
        onOpenChange={(open) => {
          if (!open && !saveProviderMutation.isPending) {
            closeProviderModal()
          }
        }}
      >
        <DialogContent className="flex max-h-[min(88vh,780px)] flex-col gap-0 overflow-hidden p-0 wrap-anywhere sm:max-w-lg">
          <DialogHeader className="shrink-0 border-b border-border/60 px-5 pt-5 pb-3.5 pr-10">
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

          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            <div className="flex flex-col gap-3.5">
              {/* Compact provider switcher inside the modal so users can switch storage backends cleanly */}
              <div data-testid="e2ee-modal-provider-switcher" className="flex flex-col gap-1.5">
                <span className="text-xs font-medium text-foreground">
                  {t('syncBackup.backendKindLabel')}
                </span>
                <div className="flex flex-wrap items-center gap-1.5">
                  {PROVIDER_BUTTONS.map(({ kind, key }) => {
                    const active = modalForm.kind === kind
                    return (
                      <Button
                        key={kind}
                        type="button"
                        variant={active ? 'secondary' : 'outline'}
                        size="xs"
                        disabled={saveProviderMutation.isPending || modalTestMutation.isPending}
                        aria-pressed={active}
                        className={cn(active && 'ring-1 ring-primary/35')}
                        onClick={() => switchModalProvider(kind)}
                      >
                        {t(`syncBackup.${key}`)}
                      </Button>
                    )
                  })}
                </div>
                {status.backend && modalForm.kind !== status.backend.kind && (
                  <p className="text-[11px] leading-relaxed text-muted-foreground">
                    {t('syncBackup.switchProviderHint')}
                  </p>
                )}
              </div>

            {modalForm.kind === 'webdav' && (
              <>
                <ModalField id="e2ee-webdav-url" label={t('syncBackup.webdavUrlLabel')}>
                  <Input
                    ref={webdavUrlInputRef}
                    id="e2ee-webdav-url"
                    value={modalForm.webdavUrl}
                    placeholder="https://dav.example.com/dav/"
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      const nextUrl = e.target.value
                      setModalTestResult(null)
                      setModalValidationMessage(null)
                      setModalError(null)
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
                      onChange={(e) => {
                        invalidateModalTest()
                        setModalForm((prev) => ({
                          ...prev,
                          webdavPassword: e.target.value,
                          webdavPasswordDirty: true,
                        }))
                      }}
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
                    ref={s3EndpointInputRef}
                    id="e2ee-s3-endpoint"
                    value={modalForm.s3Endpoint}
                    placeholder="https://s3.example.com"
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      const nextUrl = e.target.value
                      setModalTestResult(null)
                      setModalValidationMessage(null)
                      setModalError(null)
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
                      ref={s3BucketInputRef}
                      id="e2ee-s3-bucket"
                      value={modalForm.s3Bucket}
                      autoComplete="off"
                      spellCheck={false}
                      onChange={(e) => {
                        setModalTestResult(null)
                        setModalValidationMessage(null)
                        setModalError(null)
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
                      onChange={(e) => {
                        invalidateModalTest()
                        setModalForm((prev) => ({ ...prev, s3AccessKeyId: e.target.value }))
                      }}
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
                      onChange={(e) => {
                        invalidateModalTest()
                        setModalForm((prev) => ({
                          ...prev,
                          s3SecretAccessKey: e.target.value,
                          s3SecretDirty: true,
                        }))
                      }}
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
                    onCheckedChange={(checked) => {
                      invalidateModalTest()
                      setModalForm((prev) => ({ ...prev, s3PathStyle: checked }))
                    }}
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
                    onChange={(e) => {
                      invalidateModalTest()
                      setModalForm((prev) => ({
                        ...prev,
                        gistToken: e.target.value,
                        gistTokenDirty: true,
                      }))
                    }}
                  />
                  {modalForm.kind === 'githubGist' &&
                    githubCliSupported &&
                    modalCredentialConfigured &&
                    !modalForm.gistTokenDirty && (
                      <div className="flex justify-end">
                        <button
                          type="button"
                          className="text-[11px] text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline"
                          onClick={() => {
                            invalidateModalTest()
                            setModalForm((prev) => ({
                              ...prev,
                              gistToken: '',
                              gistTokenDirty: true,
                            }))
                          }}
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
                    onChange={(e) => {
                      invalidateModalTest()
                      setModalForm((prev) => ({
                        ...prev,
                        repoToken: e.target.value,
                        repoTokenDirty: true,
                      }))
                    }}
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
                    ref={repoSlugInputRef}
                    id="e2ee-repo-slug"
                    value={modalForm.repoSlug}
                    placeholder={t('syncBackup.repoPlaceholder')}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => {
                      setModalTestResult(null)
                      setModalValidationMessage(null)
                      setModalError(null)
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
                      invalidateModalTest()
                      setModalForm((prev) => ({ ...prev, allowInsecureHttp: false }))
                    }
                  }}
                />
              </div>
            )}

            {/* Active pinned certificate stays prominently visible when enabled (per dangerous-option rules) */}
            {modalIsSelfHosted && !modalIsHttpUrl && modalCertPin.length > 0 && (
              <div className="flex items-center justify-between gap-3 rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2.5">
                <div className="min-w-0 flex-1">
                  <p className="text-xs font-medium text-foreground">{t('syncBackup.trustedCertLabel')}</p>
                  <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                    {t('syncBackup.trustedCertActive', { fingerprint: `${modalCertPin.slice(0, 16)}…` })}
                  </p>
                </div>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    invalidateModalTest()
                    setModalForm((prev) => ({ ...prev, trustedCert: '' }))
                  }}
                >
                  {t('syncBackup.clearTrustedCert')}
                </Button>
              </div>
            )}

            {/* Sync Passphrase — explicit create vs existing vault mode, with 24-word recovery key entry */}
            {!isEditingSameUnlockedBackend && (
              <div className="flex flex-col gap-1.5">
                <span className="text-xs font-medium text-foreground">
                  {t('syncBackup.vaultModeLabel')}
                </span>
                <SettingsSegmentedControl
                  ariaLabel={t('syncBackup.vaultModeLabel')}
                  value={modalVaultMode}
                  options={[
                    { value: 'create', label: t('syncBackup.vaultModeCreate') },
                    { value: 'existing', label: t('syncBackup.vaultModeExisting') },
                  ]}
                  onChange={(nextMode) => {
                    setModalVaultMode(nextMode)
                    setModalValidationMessage(null)
                    setModalError(null)
                    if (nextMode === 'create') {
                      setModalExistingAuthMode('passphrase')
                      setModalRecoveryKey('')
                    } else if (modalExistingAuthMode === 'passphrase') {
                      setModalPassphraseConfirm('')
                    }
                  }}
                />
              </div>
            )}

            {!isEditingSameUnlockedBackend && modalVaultMode === 'existing' && (
              <div className="flex flex-col gap-1.5">
                <span className="text-xs font-medium text-foreground">
                  {t('syncBackup.existingAuthModeLabel')}
                </span>
                <SettingsSegmentedControl
                  ariaLabel={t('syncBackup.existingAuthModeLabel')}
                  value={modalExistingAuthMode}
                  options={[
                    { value: 'passphrase', label: t('syncBackup.existingAuthPassphrase') },
                    { value: 'recoveryKey', label: t('syncBackup.existingAuthRecoveryKey') },
                  ]}
                  onChange={(nextAuth) => {
                    setModalExistingAuthMode(nextAuth)
                    setModalValidationMessage(null)
                    setModalError(null)
                    if (nextAuth === 'passphrase') {
                      setModalRecoveryKey('')
                      setModalPassphraseConfirm('')
                    }
                  }}
                />
              </div>
            )}

            {modalUsingRecoveryKey && (
              <ModalField
                id="e2ee-modal-recovery-key"
                label={t('syncBackup.recoveryKey')}
                hint={t('syncBackup.resetPassphraseOriginHint')}
              >
                <textarea
                  ref={modalRecoveryKeyInputRef}
                  id="e2ee-modal-recovery-key"
                  value={modalRecoveryKey}
                  placeholder={t('syncBackup.recoveryKeyPlaceholder')}
                  autoComplete="off"
                  spellCheck={false}
                  rows={3}
                  className="w-full resize-none rounded-lg border border-input bg-transparent px-3 py-2 font-mono text-[13px] leading-relaxed outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
                  onChange={(e) => {
                    setModalRecoveryKey(e.target.value)
                    setModalValidationMessage(null)
                    setModalError(null)
                  }}
                />
              </ModalField>
            )}

            <ModalField
              id="e2ee-modal-passphrase"
              label={
                modalCreatingNewVault
                  ? t('syncBackup.modalPassphraseNewLabel')
                  : modalUsingRecoveryKey
                    ? t('syncBackup.newPassphraseLabel')
                    : t('syncBackup.passphraseLabel')
              }
              hint={
                isEditingSameUnlockedBackend
                  ? t('syncBackup.modalPassphraseOptionalHint')
                  : modalCreatingNewVault
                    ? t('syncBackup.modalPassphraseNewHint')
                    : modalUsingRecoveryKey
                      ? t('syncBackup.modalPassphraseRecoveryHint')
                      : t('syncBackup.modalPassphraseExistingHint')
              }
            >
              <Input
                ref={modalPassphraseInputRef}
                id="e2ee-modal-passphrase"
                type="password"
                value={modalPassphrase}
                placeholder={
                  isEditingSameUnlockedBackend
                    ? t('syncBackup.modalPassphraseOptionalPlaceholder')
                    : modalUsingRecoveryKey
                      ? t('syncBackup.newPassphrasePlaceholder')
                      : t('syncBackup.passphrasePlaceholder')
                }
                autoComplete="off"
                onChange={(e) => {
                  setModalPassphrase(e.target.value)
                  setModalValidationMessage(null)
                  setModalError(null)
                }}
              />
              {!isEditingSameUnlockedBackend &&
                modalVaultMode === 'existing' &&
                !modalUsingRecoveryKey && (
                  <button
                    type="button"
                    className="self-start text-[11px] text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline"
                    onClick={() => {
                      setModalExistingAuthMode('recoveryKey')
                      setModalValidationMessage(null)
                      setModalError(null)
                      queueMicrotask(() => modalRecoveryKeyInputRef.current?.focus())
                    }}
                  >
                    {t('syncBackup.useRecoveryKeyInstead')}
                  </button>
                )}
            </ModalField>
            {modalNeedsPassphraseConfirm && (
              <ModalField
                id="e2ee-modal-passphrase-confirm"
                label={
                  modalUsingRecoveryKey
                    ? t('syncBackup.confirmNewPassphraseLabel')
                    : t('syncBackup.confirmPassphraseLabel')
                }
              >
                <Input
                  ref={modalConfirmPassphraseInputRef}
                  id="e2ee-modal-passphrase-confirm"
                  type="password"
                  value={modalPassphraseConfirm}
                  placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
                  autoComplete="off"
                  onChange={(e) => {
                    setModalPassphraseConfirm(e.target.value)
                    setModalValidationMessage(null)
                    setModalError(null)
                  }}
                />
                {modalPassphraseMismatch ? (
                  <p role="alert" className="text-[11px] text-destructive">
                    {t('syncBackup.passphraseMismatchHint')}
                  </p>
                ) : modalPassphrase.length > 0 && modalPassphraseConfirm.length === 0 ? (
                  <p className="text-[11px] text-muted-foreground">
                    {t('syncBackup.confirmPassphraseRequiredHint')}
                  </p>
                ) : null}
              </ModalField>
            )}

            {/* Built-in sync options inside setup/switch modal so users never forget Auto Sync or Secrets */}
            {!isEditingSameUnlockedBackend && (
              <div
                data-testid="e2ee-modal-sync-options"
                className="flex flex-col gap-3 rounded-xl border border-border/60 bg-muted/30 px-3.5 py-3"
              >
                <span className="text-xs font-medium text-foreground">
                  {t('syncBackup.modalOptionsSectionLabel')}
                </span>
                <div className="flex items-start justify-between gap-3">
                  <div className="min-w-0 flex-1">
                    <label htmlFor="e2ee-modal-auto-sync" className="text-xs font-medium text-foreground">
                      {t('syncBackup.modalAutoSyncLabel')}
                    </label>
                    <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                      {t('syncBackup.modalAutoSyncHint')}
                    </p>
                  </div>
                  <Switch
                    id="e2ee-modal-auto-sync"
                    checked={modalAutoSync}
                    onCheckedChange={setModalAutoSync}
                  />
                </div>
                <div className="flex items-start justify-between gap-3 border-t border-border/50 pt-3">
                  <div className="min-w-0 flex-1">
                    <label htmlFor="e2ee-modal-sync-secrets" className="text-xs font-medium text-foreground">
                      {t('syncBackup.modalSecretsLabel')}
                    </label>
                    <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                      {t('syncBackup.modalSecretsHint')}
                    </p>
                  </div>
                  <Switch
                    id="e2ee-modal-sync-secrets"
                    checked={modalSyncSecrets}
                    onCheckedChange={setModalSyncSecrets}
                  />
                </div>
              </div>
            )}

            {/* Collapsed Sync-Dedicated Proxy & Optional Self-Signed Certificate Configuration */}
            <SettingsDisclosure
              title={t('syncBackup.networkDisclosureTitle')}
              anchor="syncBackup.route"
              summary={formatServiceRouteSummary(modalRoute, settings.data?.settings.network.route)}
            >
              <ProxyRows
                idPrefix="e2eeSync"
                route={modalRoute}
                networkDescription={t('syncBackup.networkDescription')}
                onRouteChange={(nextRoute) => {
                  invalidateModalTest()
                  setModalRoute(nextRoute)
                }}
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
                      invalidateModalTest()
                      setModalRoutePassword({ action: 'replace', value })
                      setModalRoutePwVersion((version) => version + 1)
                    }}
                    onRemove={async () => {
                      invalidateModalTest()
                      setModalRoutePassword({ action: 'replace', value: '' })
                      setModalRoutePwVersion((version) => version + 1)
                    }}
                  />
                )}
              />
              {modalIsSelfHosted && !modalIsHttpUrl && modalCertPin.length === 0 && (
                <SettingsRow
                  label={t('syncBackup.trustedCertLabel')}
                  description={t('syncBackup.trustedCertDescription')}
                >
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
                </SettingsRow>
              )}
            </SettingsDisclosure>
            </div>
          </div>

          {/* Pinned Footer: status/error feedback always visible right above action buttons */}
          <div className="flex shrink-0 flex-col gap-3 border-t border-border/60 bg-popover px-5 py-3.5">
            {(modalValidationMessage !== null || modalError != null) ? (
              <div data-testid="e2ee-modal-error-banner">
                <ErrorNotice
                  message={
                    modalValidationMessage !== null
                      ? modalValidationMessage
                      : errorText(modalError)
                  }
                />
              </div>
            ) : modalTestResult ? (
              <div data-testid="e2ee-modal-test-banner" className="text-xs">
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
                    <div className="flex items-start gap-2 rounded-lg bg-emerald-500/10 px-3 py-2 text-emerald-700 dark:text-emerald-300">
                      <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={2} className="mt-0.5 size-4 shrink-0" />
                      <span>
                        {modalTestResult.remoteVaultExists
                          ? isEditingSameUnlockedBackend
                            ? modalTestResult.remoteAppVersion
                              ? t('syncBackup.testReachableExistingWithMeta', {
                                  version: modalTestResult.remoteAppVersion,
                                  time: formatEpochMs(modalTestResult.remoteUpdatedAtMs) ?? '—',
                                })
                              : t('syncBackup.testReachableExisting')
                            : modalTestResult.remoteAppVersion
                              ? t('syncBackup.testReachableExistingWithMetaGuide', {
                                  version: modalTestResult.remoteAppVersion,
                                  time: formatEpochMs(modalTestResult.remoteUpdatedAtMs) ?? '—',
                                })
                              : t('syncBackup.testReachableExistingGuide')
                          : isEditingSameUnlockedBackend
                            ? t('syncBackup.testReachableEmpty')
                            : modalPassphrase.length > 0 && modalPassphrase === modalPassphraseConfirm
                              ? t('syncBackup.testReachableEmptyReady')
                              : t('syncBackup.testReachableEmptyGuide')}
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
            ) : null}

            <DialogFooter className="sm:justify-between">
              <Button
                type="button"
                variant="outline"
                disabled={modalTestMutation.isPending || saveProviderMutation.isPending}
                onClick={handleModalTestClick}
              >
                {modalTestMutation.isPending ? t('syncBackup.testing') : t('syncBackup.testConnection')}
              </Button>
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  disabled={saveProviderMutation.isPending}
                  onClick={closeProviderModal}
                >
                  {t('syncBackup.cancel')}
                </Button>
                <Button
                  type="button"
                  disabled={saveProviderMutation.isPending || modalTestMutation.isPending}
                  onClick={handleModalSaveClick}
                >
                  {saveProviderMutation.isPending ? t('syncBackup.saving') : t('syncBackup.modalSaveButton')}
                </Button>
              </div>
            </DialogFooter>
          </div>
        </DialogContent>
      </Dialog>

      {/* Dangerous Connection Option Confirmation Dialog (WebDAV/S3 only) */}
      <Dialog open={dangerConfirm !== null} onOpenChange={(open) => !open && setDangerConfirm(null)}>
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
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
            setMergeEnableSecrets(false)
            setPendingUnlockPassphrase('')
            setPendingUnlockRecoveryKey('')
            setMergeError(null)
          }
        }}
      >
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.mergePreviewTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.mergePreviewDesc')}</DialogDescription>
          </DialogHeader>
          {mergePreview && (
            <div className="flex flex-col gap-3 text-sm">
              {mergeError != null && <ErrorNotice message={errorText(mergeError)} />}
              <MergePreviewDetails preview={mergePreview} />
              {mergePreview.hasRemoteSecrets && !status.categories.secrets && (
                <div
                  data-testid="e2ee-merge-enable-secrets"
                  className="flex items-start justify-between gap-3 rounded-lg border border-amber-500/30 bg-amber-500/5 px-3 py-2.5"
                >
                  <div className="min-w-0 flex-1">
                    <label
                      htmlFor="e2ee-merge-secrets-switch"
                      className="text-xs font-medium text-foreground"
                    >
                      {t('syncBackup.mergeEnableSecretsLabel')}
                    </label>
                    <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                      {t('syncBackup.mergeEnableSecretsDesc')}
                    </p>
                  </div>
                  <Switch
                    id="e2ee-merge-secrets-switch"
                    checked={mergeEnableSecrets}
                    onCheckedChange={setMergeEnableSecrets}
                  />
                </div>
              )}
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
                setMergeEnableSecrets(false)
                setPendingUnlockPassphrase('')
                setPendingUnlockRecoveryKey('')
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
                  recoveryKey: pendingUnlockRecoveryKey || undefined,
                  strategy: mergeStrategy,
                  enableSecrets: mergeEnableSecrets,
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.changePassphrase')}</DialogTitle>
            <DialogDescription>{t('syncBackup.changePassphraseDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {changePassError != null && <ErrorNotice message={errorText(changePassError)} />}
            <ModalField id="e2ee-change-current-pass" label={t('syncBackup.currentPassphraseLabel')}>
              <Input
                id="e2ee-change-current-pass"
                type="password"
                value={currentPass}
                placeholder={t('syncBackup.currentPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setCurrentPass(e.target.value)}
              />
            </ModalField>
            <ModalField id="e2ee-change-next-pass" label={t('syncBackup.newPassphraseLabel')}>
              <Input
                id="e2ee-change-next-pass"
                type="password"
                value={nextPass}
                placeholder={t('syncBackup.newPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setNextPass(e.target.value)}
              />
            </ModalField>
            <ModalField id="e2ee-change-next-confirm" label={t('syncBackup.confirmNewPassphraseLabel')}>
              <Input
                id="e2ee-change-next-confirm"
                type="password"
                value={nextPassConfirm}
                placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setNextPassConfirm(e.target.value)}
              />
              {nextPassConfirm.length > 0 && nextPass !== nextPassConfirm && (
                <p role="alert" className="text-[11px] text-destructive">
                  {t('syncBackup.passphraseMismatchHint')}
                </p>
              )}
            </ModalField>
            <button
              type="button"
              className="self-start text-xs text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline"
              onClick={() => {
                setChangePassOpen(false)
                setCurrentPass('')
                setNextPass('')
                setNextPassConfirm('')
                setChangePassError(null)
                setResetPassError(null)
                setResetPassOpen(true)
              }}
            >
              {t('syncBackup.useRecoveryKeyInstead')}
            </button>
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-lg">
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
                <ol
                  data-testid="e2ee-recovery-words"
                  className="grid max-h-60 grid-cols-2 gap-1.5 overflow-y-auto rounded-lg bg-muted/50 p-2.5 font-mono text-[13px] select-all sm:grid-cols-4"
                >
                  {recoveryWords.map((word, idx) => (
                    <li
                      key={`${idx}-${word}`}
                      data-index={idx + 1}
                      className="flex items-baseline gap-1.5 rounded-md bg-background/80 px-2 py-1 text-foreground ring-1 ring-border/50 before:font-sans before:text-[10px] before:text-muted-foreground before:content-[attr(data-index)_'.']"
                    >
                      <span>{word}</span>
                      {idx < recoveryWords.length - 1 ? <span className="sr-only">{' '}</span> : null}
                    </li>
                  ))}
                </ol>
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.resetPassphraseTitle')}</DialogTitle>
            <DialogDescription>{t('syncBackup.resetPassphraseDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {resetPassError != null && <ErrorNotice message={errorText(resetPassError)} />}
            <ModalField
              id="e2ee-reset-recovery-key"
              label={t('syncBackup.recoveryKey')}
              hint={t('syncBackup.resetPassphraseOriginHint')}
            >
              <textarea
                id="e2ee-reset-recovery-key"
                value={resetRecoveryKey}
                placeholder={t('syncBackup.recoveryKeyPlaceholder')}
                autoComplete="off"
                spellCheck={false}
                rows={3}
                className="w-full resize-none rounded-lg border border-input bg-transparent px-3 py-2 font-mono text-[13px] leading-relaxed outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
                onChange={(e) => setResetRecoveryKey(e.target.value)}
              />
            </ModalField>
            <ModalField id="e2ee-reset-next-pass" label={t('syncBackup.newPassphraseLabel')}>
              <Input
                id="e2ee-reset-next-pass"
                type="password"
                value={resetNextPass}
                placeholder={t('syncBackup.newPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setResetNextPass(e.target.value)}
              />
            </ModalField>
            <ModalField id="e2ee-reset-next-confirm" label={t('syncBackup.confirmNewPassphraseLabel')}>
              <Input
                id="e2ee-reset-next-confirm"
                type="password"
                value={resetNextPassConfirm}
                placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setResetNextPassConfirm(e.target.value)}
              />
              {resetNextPassConfirm.length > 0 && resetNextPass !== resetNextPassConfirm && (
                <p role="alert" className="text-[11px] text-destructive">
                  {t('syncBackup.passphraseMismatchHint')}
                </p>
              )}
            </ModalField>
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
                normalizeRecoveryKeyInput(resetRecoveryKey).length === 0 ||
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
          <DialogHeader>
            <DialogTitle>{t('syncBackup.exportBackupLabel')}</DialogTitle>
            <DialogDescription>{t('syncBackup.exportDialogDesc')}</DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3">
            {exportError != null && <ErrorNotice message={errorText(exportError)} />}
            <ModalField id="e2ee-export-pass" label={t('syncBackup.backupPassphraseLabel')}>
              <Input
                id="e2ee-export-pass"
                type="password"
                value={exportPass}
                placeholder={t('syncBackup.backupPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setExportPass(e.target.value)}
              />
            </ModalField>
            <ModalField id="e2ee-export-confirm" label={t('syncBackup.confirmBackupPassphraseLabel')}>
              <Input
                id="e2ee-export-confirm"
                type="password"
                value={exportPassConfirm}
                placeholder={t('syncBackup.confirmPassphrasePlaceholder')}
                autoComplete="off"
                onChange={(e) => setExportPassConfirm(e.target.value)}
              />
              {exportPassConfirm.length > 0 && exportPass !== exportPassConfirm && (
                <p role="alert" className="text-[11px] text-destructive">
                  {t('syncBackup.passphraseMismatchHint')}
                </p>
              )}
            </ModalField>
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
        <DialogContent className="max-h-[88vh] overflow-y-auto wrap-anywhere sm:max-w-md">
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

      {/* Disconnect Cloud Sync Confirmation */}
      <AlertDialog
        open={disconnectConfirmOpen}
        onOpenChange={(open) => !open && !disconnectMutation.isPending && setDisconnectConfirmOpen(false)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('syncBackup.disconnectConfirmTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('syncBackup.disconnectConfirmDesc')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={disconnectMutation.isPending}>
              {t('syncBackup.cancel')}
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={disconnectMutation.isPending}
              onClick={() => disconnectMutation.mutate()}
            >
              {t('syncBackup.disconnectConfirmButton')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Clear Cloud Secrets Confirmation */}
      <AlertDialog
        open={clearSecretsConfirmOpen}
        onOpenChange={(open) => !open && !clearRemoteSecretsMutation.isPending && setClearSecretsConfirmOpen(false)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('syncBackup.clearRemoteSecretsConfirmTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('syncBackup.clearRemoteSecretsConfirmDesc')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={clearRemoteSecretsMutation.isPending}>
              {t('syncBackup.cancel')}
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={clearRemoteSecretsMutation.isPending}
              onClick={() => clearRemoteSecretsMutation.mutate()}
            >
              {t('syncBackup.clearRemoteSecretsConfirmButton')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}
