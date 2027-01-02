import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useMemo, useRef, useState, type ClipboardEvent, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  AlertCircleIcon,
  ArrowRight01Icon,
  CheckmarkCircle02Icon,
  Copy01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type {
  Account,
  MailProfile,
  MicrosoftCloud,
  OAuthTokenProtocolPreference,
  ResolvedOAuthMailProtocol,
} from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Field, FieldDescription, FieldLabel, FieldSet } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/toast'
import { SETTINGS_CARD_CLASS, SettingsPage } from '@/features/settings/settings-layout'
import { useSettings } from '@/features/settings/settings-queries'
import { writeClipboardText } from '@/lib/clipboard'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { randomUuid } from '@/lib/uuid'
import { nextAccountColor } from './account-color'
import { changeDraft, draftToRoute, initialDraft, type AccountDraft } from './account-draft'
import { RouteFields } from './connection-form'
import {
  MAX_BATCH_FILE_BYTES,
  MAX_BATCH_IMPORT_ACCOUNTS,
  parseBatchMicrosoftTokenText,
  sanitizeBatchText,
  type BatchParseInvalidReason,
} from './microsoft-oauth-token-parser'
import type { MailProvider } from './providers'

const BATCH_CONCURRENCY = 2
const PROFILE_NONE = '__none__'
const PROFILE_CREATE_NEW = '__create_new__'

const RETRYABLE_FAILURE_CODES = new Set<string>([
  'oauthNetwork',
  'oauthMailboxNetwork',
  'oauthProxy',
  'oauthMailboxProxy',
  'oauthTls',
  'oauthMailboxTls',
  'oauthTimeout',
  'oauthMailboxTimeout',
  'oauthRateLimited',
  'oauthServerUnavailable',
  'transport',
])

type BatchRowState = {
  id: string
  requestId: string
  lineNumber: number
  emailAddress: string
  clientId: string
  refreshToken: string
  status: 'queued' | 'running' | 'succeeded' | 'failed' | 'stopped'
  protocol?: ResolvedOAuthMailProtocol
  canWrite?: boolean
  canSend?: boolean
  failure?: ClientFailure
  account?: Account
}

type Stage = 'input' | 'running' | 'summary'

type MicrosoftBatchImportStepProps = {
  client: MailxClient
  provider: MailProvider
  microsoftCloud?: MicrosoftCloud
  headerSlot?: ReactNode
  accounts: Account[]
  initialText?: string
  onBack(): void
  onBusyChange(busy: boolean): void
  onDirtyChange(dirty: boolean): void
  onCreatedAccountsChange(accounts: Account[]): void
  onFinished(accounts: Account[]): void
}

function invalidReasonText(reason: BatchParseInvalidReason): string {
  switch (reason) {
    case 'missingEmail': return t('accounts:msBatchInvalidMissingEmail')
    case 'missingClientId': return t('accounts:msBatchInvalidMissingClientId')
    case 'ambiguousClientId': return t('accounts:msBatchInvalidAmbiguousClientId')
    case 'missingRefreshToken': return t('accounts:msBatchInvalidMissingRefreshToken')
    default: return t('accounts:msBatchInvalidFormat')
  }
}

export function MicrosoftBatchImportStep({
  client,
  provider,
  microsoftCloud = 'global',
  headerSlot,
  accounts,
  initialText = '',
  onBack,
  onBusyChange,
  onDirtyChange,
  onCreatedAccountsChange,
  onFinished,
}: MicrosoftBatchImportStepProps) {
  useTranslation()
  const isChina21Vianet = provider.id === 'microsoft-work' && microsoftCloud === 'china21Vianet'
  const errorContext = { providerId: provider.id, cloud: isChina21Vianet ? ('china21Vianet' as const) : ('global' as const) }
  const settings = useSettings(client)
  const existingProfiles = settings.data?.settings.profiles.profiles ?? []

  const [stage, setStage] = useState<Stage>('input')
  const [rawText, setRawText] = useState(() => sanitizeBatchText(initialText).text)
  const [fileError, setFileError] = useState<string | null>(null)
  const [protocol, setProtocol] = useState<OAuthTokenProtocolPreference>('auto')
  const [routeDraft, setRouteDraft] = useState<AccountDraft>(() => initialDraft(null, provider))
  const [routeError, setRouteError] = useState<ClientFailure | null>(null)
  const [advanced, setAdvanced] = useState(false)
  const [profileChoice, setProfileChoice] = useState<string>(PROFILE_NONE)
  const [newProfileName, setNewProfileName] = useState('')
  const [rows, setRows] = useState<BatchRowState[]>([])
  const [skippedCounts, setSkippedCounts] = useState({ existing: 0, duplicate: 0, invalid: 0 })
  const [stopping, setStopping] = useState(false)
  const [copiedFailures, setCopiedFailures] = useState(false)
  const [profileAssignedName, setProfileAssignedName] = useState<string | null>(null)

  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const stopRequestedRef = useRef(false)
  const aliveRef = useRef(true)
  const createdAccountsRef = useRef<Account[]>([])
  const newProfileIdRef = useRef<string | null>(null)
  const assignedAccountIdsRef = useRef<Set<string>>(new Set())

  useEffect(() => {
    aliveRef.current = true
    return () => {
      aliveRef.current = false
      stopRequestedRef.current = true
      onBusyChange(false)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps -- unmount cleanup only
  }, [])

  const liveExistingEmails = useMemo(
    () => new Set(accounts.map((account) => account.emailAddress.trim().toLowerCase())),
    [accounts],
  )

  const parsed = useMemo(
    () => parseBatchMicrosoftTokenText(rawText, liveExistingEmails),
    [rawText, liveExistingEmails],
  )

  const invalidRows = useMemo(
    () => parsed.rows.filter((row) => row.kind === 'invalid'),
    [parsed.rows],
  )

  function updateRoute<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    setRouteDraft((current) => changeDraft(current, key, value))
    setRouteError(null)
    onDirtyChange(true)
  }

  function handleTextChange(next: string) {
    setRawText(next)
    setFileError(null)
    onDirtyChange(next.trim().length > 0)
  }

  function handlePaste(event: ClipboardEvent<HTMLTextAreaElement>) {
    const pasted = event.clipboardData?.getData('text')
    if (!pasted) return
    const sanitized = sanitizeBatchText(pasted)
    if (sanitized.strippedCount === 0) return
    event.preventDefault()
    const target = event.currentTarget
    const start = target.selectionStart ?? rawText.length
    const end = target.selectionEnd ?? rawText.length
    const merged = `${rawText.slice(0, start)}${sanitized.text}${rawText.slice(end)}`
    setRawText(merged)
    setFileError(null)
    onDirtyChange(merged.trim().length > 0)
    toast.info(t('accounts:msBatchPasswordsStripped', { count: sanitized.strippedCount }))
  }

  async function handleFileSelected(file: File | undefined) {
    if (!file) return
    if (file.size > MAX_BATCH_FILE_BYTES) {
      setFileError(t('accounts:msBatchFileTooLarge'))
      return
    }
    try {
      const content = await file.text()
      if (!aliveRef.current) return
      const sanitized = sanitizeBatchText(content)
      setRawText(sanitized.text)
      setFileError(null)
      onDirtyChange(sanitized.text.trim().length > 0)
      if (sanitized.strippedCount > 0) {
        toast.info(t('accounts:msBatchPasswordsStripped', { count: sanitized.strippedCount }))
      }
    } catch {
      if (aliveRef.current) setFileError(t('accounts:msBatchFileReadFailed'))
    }
  }

  async function assignCreatedAccountsToProfile(created: Account[]) {
    if (profileChoice === PROFILE_NONE || created.length === 0) return
    const newlyCreatedIds = created
      .map((account) => account.id)
      .filter((id) => !assignedAccountIdsRef.current.has(id))
    if (newlyCreatedIds.length === 0) return

    try {
      const fresh = await client.getSettings()
      if (!aliveRef.current) return
      const currentProfiles = fresh.settings.profiles.profiles
      let nextProfiles: MailProfile[]
      let assignedName: string

      if (profileChoice === PROFILE_CREATE_NEW) {
        const trimmedName = newProfileName.trim()
        if (!trimmedName) return
        const targetId = newProfileIdRef.current ?? randomUuid()
        newProfileIdRef.current = targetId
        const existingIndex = currentProfiles.findIndex((p) => p.id === targetId)
        if (existingIndex >= 0) {
          const existing = currentProfiles[existingIndex]
          const mergedIds = Array.from(new Set([...existing.accountIds, ...newlyCreatedIds]))
          nextProfiles = currentProfiles.map((p, i) => (i === existingIndex ? { ...p, accountIds: mergedIds } : p))
          assignedName = existing.name
        } else {
          const color = nextAccountColor(accounts) ?? '#3b82f6'
          const createdProfile: MailProfile = {
            id: targetId,
            name: trimmedName,
            color,
            accountIds: newlyCreatedIds,
            defaultSenderAccountId: null,
          }
          nextProfiles = [...currentProfiles, createdProfile]
          assignedName = trimmedName
        }
      } else {
        const target = currentProfiles.find((p) => p.id === profileChoice)
        if (!target) return
        const mergedIds = Array.from(new Set([...target.accountIds, ...newlyCreatedIds]))
        nextProfiles = currentProfiles.map((p) => (p.id === target.id ? { ...p, accountIds: mergedIds } : p))
        assignedName = target.name
      }

      await client.updateSettings({ profiles: { profiles: nextProfiles } })
      for (const id of newlyCreatedIds) assignedAccountIdsRef.current.add(id)
      if (aliveRef.current) setProfileAssignedName(assignedName)
    } catch (cause) {
      if (aliveRef.current) {
        toast.error(t('accounts:msBatchProfileAssignFailed'), { description: errorText(cause) })
      }
    }
  }

  async function runRows(targetRows: BatchRowState[], initialCreated: Account[], route: ReturnType<typeof draftToRoute>) {
    stopRequestedRef.current = false
    setStopping(false)
    setStage('running')
    onBusyChange(true)

    const runningRows = targetRows.map((row) => ({ ...row }))
    const accumulatedAccounts: Account[] = [...accounts, ...initialCreated]
    const createdList: Account[] = [...initialCreated]
    const queueIndices = runningRows
      .map((row, index) => (row.status === 'queued' ? index : -1))
      .filter((index) => index >= 0)

    let cursor = 0

    const worker = async () => {
      while (aliveRef.current) {
        if (stopRequestedRef.current) break
        const slot = cursor
        cursor += 1
        if (slot >= queueIndices.length) break
        const rowIndex = queueIndices[slot]
        const row = runningRows[rowIndex]

        runningRows[rowIndex] = { ...row, status: 'running', failure: undefined }
        setRows([...runningRows])

        const color = nextAccountColor(accumulatedAccounts)
        try {
          const outcome = await client.createOAuthTokenAccount({
            requestId: row.requestId,
            providerId: provider.id ?? 'microsoft-personal',
            ...(isChina21Vianet ? { cloud: 'china21Vianet' as const } : {}),
            emailAddress: row.emailAddress,
            clientId: row.clientId,
            refreshToken: row.refreshToken,
            protocol,
            route,
            profile: {
              displayName: row.emailAddress,
              color,
              senderName: null,
              useProviderIcon: true,
              syncWindow: null,
              syncInterval: null,
              offlineWindow: null,
            },
          })
          accumulatedAccounts.push(outcome.account)
          createdList.push(outcome.account)
          createdAccountsRef.current = [...createdList]
          onCreatedAccountsChange([...createdList])
          runningRows[rowIndex] = {
            ...row,
            refreshToken: '',
            status: 'succeeded',
            protocol: outcome.protocol,
            canWrite: outcome.canWrite,
            canSend: outcome.canSend,
            account: outcome.account,
            failure: undefined,
          }
        } catch (cause) {
          const failure = clientFailure(cause)
          const retryable = RETRYABLE_FAILURE_CODES.has(failure.code)
          runningRows[rowIndex] = {
            ...row,
            refreshToken: retryable ? row.refreshToken : '',
            status: 'failed',
            failure,
          }
        }
        if (aliveRef.current) setRows([...runningRows])
      }
    }

    const workers = Array.from({ length: Math.min(BATCH_CONCURRENCY, queueIndices.length) }, () => worker())
    await Promise.all(workers)

    if (!aliveRef.current) return

    for (let i = 0; i < runningRows.length; i += 1) {
      if (runningRows[i].status === 'queued') {
        runningRows[i] = { ...runningRows[i], refreshToken: '', status: 'stopped' }
      }
    }
    setRows([...runningRows])
    setStopping(false)
    onBusyChange(false)
    onDirtyChange(false)
    await assignCreatedAccountsToProfile(createdList)
    if (aliveRef.current) setStage('summary')
  }

  async function startBatch() {
    if (parsed.readyCount === 0 || parsed.readyCount > MAX_BATCH_IMPORT_ACCOUNTS) return
    if (profileChoice === PROFILE_CREATE_NEW && !newProfileName.trim()) return

    let route
    try {
      route = draftToRoute(routeDraft)
    } catch (cause) {
      setAdvanced(true)
      setRouteError(clientFailure(cause))
      return
    }

    // Snapshot existingEmails & ready rows at run start so background account
    // refreshes mid-run cannot alter the active batch list.
    const snapshot = parseBatchMicrosoftTokenText(rawText, new Set(liveExistingEmails))
    setSkippedCounts({
      existing: snapshot.existingCount,
      duplicate: snapshot.duplicateCount,
      invalid: snapshot.invalidCount,
    })
    const initialRows: BatchRowState[] = snapshot.rows
      .filter((row): row is Extract<typeof row, { kind: 'ready' }> => row.kind === 'ready')
      .map((row) => ({
        id: randomUuid(),
        requestId: randomUuid(),
        lineNumber: row.lineNumber,
        emailAddress: row.emailAddress,
        clientId: row.clientId,
        refreshToken: row.refreshToken,
        status: 'queued',
      }))

    if (initialRows.length === 0) return
    setRows(initialRows)
    setRawText('')
    createdAccountsRef.current = []
    await runRows(initialRows, [], route)
  }

  async function retryNetworkFailures() {
    let route
    try {
      route = draftToRoute(routeDraft)
    } catch (cause) {
      setRouteError(clientFailure(cause))
      return
    }
    const nextRows = rows.map((row) => (
      row.status === 'failed' && row.failure && RETRYABLE_FAILURE_CODES.has(row.failure.code)
        ? { ...row, status: 'queued' as const, failure: undefined }
        : row
    ))
    setRows(nextRows)
    await runRows(nextRows, createdAccountsRef.current, route)
  }

  function stopRemaining() {
    stopRequestedRef.current = true
    setStopping(true)
  }

  async function copyFailureList() {
    const failedLines = rows
      .filter((row) => row.status === 'failed' || row.status === 'stopped')
      .map((row) => {
        const reason = row.status === 'stopped'
          ? t('accounts:msBatchStatusStopped')
          : row.failure
            ? errorText(row.failure, errorContext)
            : t('accounts:msBatchStatusFailed')
        return `${row.emailAddress}\t${reason}`
      })
    if (failedLines.length === 0) return
    const ok = await writeClipboardText(failedLines.join('\n'))
    if (!aliveRef.current) return
    if (!ok) {
      toast.error(t('common:copyFailed'))
      return
    }
    setCopiedFailures(true)
    window.setTimeout(() => {
      if (aliveRef.current) setCopiedFailures(false)
    }, 2000)
  }

  const succeededCount = rows.filter((r) => r.status === 'succeeded').length
  const failedCount = rows.filter((r) => r.status === 'failed').length
  const stoppedCount = rows.filter((r) => r.status === 'stopped').length
  const processedCount = succeededCount + failedCount + stoppedCount
  const retryableCount = rows.filter((r) => r.status === 'failed' && r.failure && RETRYABLE_FAILURE_CODES.has(r.failure.code)).length
  const overLimit = parsed.readyCount > MAX_BATCH_IMPORT_ACCOUNTS
  const canStart = parsed.readyCount > 0
    && !overLimit
    && client.available
    && (profileChoice !== PROFILE_CREATE_NEW || newProfileName.trim().length > 0)
  const protocolItems: Record<OAuthTokenProtocolPreference, string> = {
    auto: t('accounts:msTokenProtocolAuto'),
    graph: t('accounts:msTokenProtocolGraph'),
    imapSmtp: t('accounts:msTokenProtocolImap'),
  }
  const profileItems: Record<string, string> = {
    [PROFILE_NONE]: t('accounts:msBatchProfileNone'),
    ...Object.fromEntries(existingProfiles.map((p) => [p.id, p.name])),
    [PROFILE_CREATE_NEW]: t('accounts:msBatchProfileCreateNew'),
  }

  if (stage === 'input') {
    return (
      <SettingsPage
        footerNotice={
          fileError
            ? <ErrorNotice message={fileError} />
            : overLimit
              ? <ErrorNotice message={t('accounts:msBatchOverLimit', { count: parsed.readyCount, max: MAX_BATCH_IMPORT_ACCOUNTS })} />
              : routeError && <ErrorNotice message={errorText(routeError, errorContext)} />
        }
        footer={<>
          <FieldDescription>{t('accounts:msBatchPasswordIgnoredNote')}</FieldDescription>
          <div className="flex shrink-0 gap-2">
            <Button variant="outline" onClick={onBack}>{t('accounts:back')}</Button>
            <Button onClick={() => void startBatch()} disabled={!canStart}>
              {t('accounts:msBatchStartAction', { count: parsed.readyCount })}
            </Button>
          </div>
        </>}
      >
        {headerSlot}
        <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3.5 p-4')}>
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="flex min-w-0 flex-1 flex-col gap-0.5">
              <p className="text-sm font-medium">{t('accounts:msBatchTitle')}</p>
              <p className="text-xs leading-relaxed text-muted-foreground">
                {t('accounts:msBatchDescription', { max: MAX_BATCH_IMPORT_ACCOUNTS })}
              </p>
            </div>
            <input
              ref={fileInputRef}
              type="file"
              accept=".txt,text/plain"
              className="sr-only"
              aria-label={t('accounts:msBatchLoadFile')}
              onChange={(event) => {
                const file = event.currentTarget.files?.[0]
                event.currentTarget.value = ''
                void handleFileSelected(file)
              }}
            />
            <Button type="button" variant="outline" size="sm" onClick={() => fileInputRef.current?.click()}>
              {t('accounts:msBatchLoadFile')}
            </Button>
          </div>

          <Textarea
            id="ms-batch-input"
            rows={7}
            value={rawText}
            onChange={(event) => handleTextChange(event.target.value)}
            onPaste={handlePaste}
            placeholder={t('accounts:msBatchPlaceholder')}
            spellCheck={false}
            autoComplete="off"
            autoCorrect="off"
            autoCapitalize="none"
            data-gramm="false"
            aria-label={t('accounts:msBatchTitle')}
            className="min-h-36 resize-y font-mono text-xs leading-relaxed"
          />

          <div role="status" className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
            <span className={cn('font-medium', parsed.readyCount > 0 && !overLimit ? 'text-foreground' : undefined)}>
              {t('accounts:msBatchStatReady', { count: parsed.readyCount })}
            </span>
            {parsed.existingCount > 0 && (
              <span>{t('accounts:msBatchStatExisting', { count: parsed.existingCount })}</span>
            )}
            {parsed.duplicateCount > 0 && (
              <span>{t('accounts:msBatchStatDuplicate', { count: parsed.duplicateCount })}</span>
            )}
            {parsed.invalidCount > 0 && (
              <span className="text-amber-600 dark:text-amber-400">
                {t('accounts:msBatchStatInvalid', { count: parsed.invalidCount })}
              </span>
            )}
          </div>

          {invalidRows.length > 0 && (
            <details className="rounded-lg bg-foreground/[0.025] px-3 py-2 text-xs">
              <summary className="cursor-pointer font-medium text-foreground">
                {t('accounts:msBatchInvalidDetailsSummary', { count: invalidRows.length })}
              </summary>
              <ul className="mt-2 flex max-h-28 flex-col gap-1 overflow-y-auto text-muted-foreground">
                {invalidRows.slice(0, 20).map((row) => (
                  <li key={row.lineNumber}>
                    {t('accounts:msBatchInvalidLineItem', {
                      line: row.lineNumber,
                      reason: invalidReasonText(row.reason),
                    })}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>

        <div className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-3 p-4')}>
          <Field>
            <FieldLabel htmlFor="ms-batch-profile" className="text-sm leading-snug font-medium">
              {t('accounts:msBatchProfileLabel')}
            </FieldLabel>
            <Select
              value={profileChoice}
              items={profileItems}
              onValueChange={(value) => {
                if (typeof value === 'string') setProfileChoice(value)
              }}
            >
              <SelectTrigger id="ms-batch-profile" className="h-8 w-full">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={PROFILE_NONE}>{profileItems[PROFILE_NONE]}</SelectItem>
                {existingProfiles.map((profile) => (
                  <SelectItem key={profile.id} value={profile.id}>{profile.name}</SelectItem>
                ))}
                <SelectItem value={PROFILE_CREATE_NEW}>{profileItems[PROFILE_CREATE_NEW]}</SelectItem>
              </SelectContent>
            </Select>
            <FieldDescription>{t('accounts:msBatchProfileHint')}</FieldDescription>
          </Field>

          {profileChoice === PROFILE_CREATE_NEW && (
            <Field>
              <FieldLabel htmlFor="ms-batch-new-profile-name" className="text-sm leading-snug font-medium">
                {t('accounts:msBatchNewProfileNameLabel')}
              </FieldLabel>
              <Input
                id="ms-batch-new-profile-name"
                value={newProfileName}
                onChange={(event) => setNewProfileName(event.target.value)}
                placeholder={t('accounts:msBatchNewProfileNamePlaceholder')}
                maxLength={40}
                className="h-8"
              />
            </Field>
          )}
        </div>

        <FieldSet className="gap-5">
          <details open={advanced} onToggle={(event) => setAdvanced(event.currentTarget.open)} className="group/advanced">
            <summary className={cn(SETTINGS_CARD_CLASS, 'flex cursor-pointer list-none items-center gap-2 px-4 py-3.5 text-sm font-medium outline-none transition-colors hover:bg-foreground/[0.025] focus-visible:ring-2 focus-visible:ring-ring/30 [&::-webkit-details-marker]:hidden')}>
              <span>{t('accounts:advancedSettings')}</span>
              <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
                className="ml-auto size-4 shrink-0 text-muted-foreground transition-transform group-open/advanced:rotate-90" />
            </summary>
            <div className="flex flex-col gap-4 pt-4">
              <div className={cn(SETTINGS_CARD_CLASS, 'p-4')}>
                <Field>
                  <FieldLabel htmlFor="ms-batch-protocol" className="text-sm leading-snug font-medium">
                    {t('accounts:msTokenProtocolLabel')}
                  </FieldLabel>
                  <Select
                    value={protocol}
                    items={protocolItems}
                    onValueChange={(value) => {
                      if (value === 'auto' || value === 'graph' || value === 'imapSmtp') {
                        setProtocol(value)
                      }
                    }}
                  >
                    <SelectTrigger id="ms-batch-protocol" className="h-8 w-full">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="auto">{protocolItems.auto}</SelectItem>
                      <SelectItem value="graph">{protocolItems.graph}</SelectItem>
                      <SelectItem value="imapSmtp">{protocolItems.imapSmtp}</SelectItem>
                    </SelectContent>
                  </Select>
                </Field>
              </div>
              <RouteFields draft={routeDraft} change={updateRoute} error={routeError} oldProxyAuth={null} />
            </div>
          </details>
        </FieldSet>
      </SettingsPage>
    )
  }

  return (
    <SettingsPage
      footer={stage === 'running' ? <>
        <FieldDescription className="tabular-nums">
          {t('accounts:msBatchProgress', { done: processedCount, total: rows.length })}
        </FieldDescription>
        <Button variant="outline" onClick={stopRemaining} disabled={stopping}>
          {stopping ? t('accounts:msBatchStopping') : t('accounts:msBatchStopRemaining')}
        </Button>
      </> : <>
        <div className="flex flex-wrap items-center gap-2">
          {retryableCount > 0 && (
            <Button variant="outline" size="sm" onClick={() => void retryNetworkFailures()}>
              {t('accounts:msBatchRetryNetworkFailures', { count: retryableCount })}
            </Button>
          )}
          {(failedCount + stoppedCount) > 0 && (
            <Button variant="outline" size="sm" onClick={() => void copyFailureList()}>
              <HugeiconsIcon icon={copiedFailures ? Tick02Icon : Copy01Icon} className="size-3.5" aria-hidden />
              {copiedFailures ? t('accounts:msBatchCopiedFailures') : t('accounts:msBatchCopyFailureList')}
            </Button>
          )}
        </div>
        <Button onClick={() => {
          setRows((current) => current.map((row) => (row.refreshToken ? { ...row, refreshToken: '' } : row)))
          onFinished(createdAccountsRef.current)
        }}>
          {t('accounts:finish')}
        </Button>
      </>}
    >
      <div role="status" className={cn(SETTINGS_CARD_CLASS, 'flex flex-col gap-1 px-4 py-3.5')}>
        <p className="text-sm font-medium">
          {stage === 'running'
            ? t('accounts:msBatchRunningTitle')
            : t('accounts:msBatchSummaryTitle', {
                succeeded: succeededCount,
                skipped: skippedCounts.existing + skippedCounts.duplicate,
                failed: failedCount + stoppedCount,
              })}
        </p>
        {profileAssignedName && stage === 'summary' && (
          <p className="text-xs text-muted-foreground">
            {t('accounts:msBatchProfileAssigned', { name: profileAssignedName })}
          </p>
        )}
      </div>

      <div className={cn(SETTINGS_CARD_CLASS, 'divide-y divide-(--settings-divider) p-1.5')}>
        {rows.map((row) => (
          <div key={row.id} className="flex items-start justify-between gap-3 px-3 py-2.5 text-xs">
            <div className="min-w-0 flex-1">
              <p className="truncate font-medium text-foreground select-text">{row.emailAddress}</p>
              {row.status === 'failed' && row.failure && (
                <p className="mt-0.5 text-destructive">{errorText(row.failure, errorContext)}</p>
              )}
              {row.status === 'succeeded' && (row.canSend === false || row.canWrite === false) && (
                <p className="mt-0.5 text-amber-600 dark:text-amber-400">
                  {row.canWrite === false && row.canSend !== false
                    ? t('accounts:msTokenReadSendNoticeShort')
                    : row.canWrite === false
                      ? t('accounts:msTokenReadOnlyNoticeShort')
                      : t('accounts:msTokenNoSendNoticeShort')}
                </p>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-1.5 whitespace-nowrap">
              {row.status === 'queued' && (
                <span className="text-muted-foreground">{t('accounts:msBatchStatusQueued')}</span>
              )}
              {row.status === 'running' && (
                <span className="text-primary">{t('accounts:msBatchStatusVerifying')}</span>
              )}
              {row.status === 'stopped' && (
                <span className="text-muted-foreground">{t('accounts:msBatchStatusStopped')}</span>
              )}
              {row.status === 'succeeded' && (
                <span className="inline-flex items-center gap-1 font-medium text-emerald-600 dark:text-emerald-400">
                  <HugeiconsIcon icon={CheckmarkCircle02Icon} className="size-3.5" aria-hidden />
                  {row.protocol === 'imapSmtp'
                    ? t('accounts:msBatchStatusAddedImap')
                    : t('accounts:msBatchStatusAddedGraph')}
                </span>
              )}
              {row.status === 'failed' && (
                <span className="inline-flex items-center gap-1 font-medium text-destructive">
                  <HugeiconsIcon icon={AlertCircleIcon} className="size-3.5" aria-hidden />
                  {t('accounts:msBatchStatusFailed')}
                </span>
              )}
            </div>
          </div>
        ))}
      </div>
    </SettingsPage>
  )
}
