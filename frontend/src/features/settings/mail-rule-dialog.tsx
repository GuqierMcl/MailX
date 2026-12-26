import { useMemo, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Cancel01Icon,
  Delete02Icon,
  PlayIcon,
  Tag01Icon,
} from '@hugeicons/core-free-icons'
import type {
  Account,
  Folder,
  MailCategory,
  MailRule,
  MailRuleCondition,
  MailRuleMatchMode,
  MailRuleTextOp,
  MailTag,
  RunMailRuleRequest,
  UpsertMailRuleRequest,
} from '@/generated/accounts'
import { Badge } from '@/components/ui/badge'
import { randomUuid } from '@/lib/uuid'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { ErrorNotice } from '@/components/error-notice'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { categoryDisplayName } from '@/features/mail/category-utils'
import { formatListTime } from '@/features/mail/format'
import { removeAsUser } from '@/features/mail/own-removals'
import { TagDot } from '@/features/mail/tag-badge'
import { nextTagColor } from '@/features/mail/tag-utils'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys, ruleKeys, tagKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import {
  isLocalContainerAccount,
  isPop3Account,
  type MailRulePrefill,
} from './mail-rule-utils'

type ConditionField = MailRuleCondition['field']
type DispositionMode = 'none' | 'moveToFolder' | 'moveToTrash'
type CategoryChoice = 'none' | MailCategory

interface ConditionDraft {
  uid: string
  field: ConditionField
  op: MailRuleTextOp
  values: string[]
  pendingText: string
  hasAttachment: boolean
}

const ALL_ACCOUNTS_VALUE = '__all__'
const TEXT_OPS: MailRuleTextOp[] = ['contains', 'notContains', 'equals', 'domainEquals', 'startsWith', 'endsWith']
const CONDITION_FIELDS: ConditionField[] = ['from', 'recipient', 'subject', 'attachment']

function splitKeywords(raw: string): string[] {
  return raw
    .split(/[,，;\n]+/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0)
}

function mergeKeywords(existing: string[], additions: string[]): string[] {
  const seen = new Set(existing.map((item) => item.toLowerCase()))
  const next = [...existing]
  for (const item of additions) {
    const key = item.toLowerCase()
    if (!seen.has(key)) {
      seen.add(key)
      next.push(item)
    }
  }
  return next
}

function makeUid(): string {
  return randomUuid()
}

function conditionToDraft(condition: MailRuleCondition): ConditionDraft {
  if (condition.field === 'attachment') {
    return {
      uid: makeUid(),
      field: 'attachment',
      op: 'contains',
      values: [],
      pendingText: '',
      hasAttachment: condition.hasAttachment,
    }
  }
  return {
    uid: makeUid(),
    field: condition.field,
    op: condition.op,
    values: [...condition.values],
    pendingText: '',
    hasAttachment: true,
  }
}

function draftToCondition(draft: ConditionDraft): MailRuleCondition {
  if (draft.field === 'attachment') {
    return { field: 'attachment', hasAttachment: draft.hasAttachment }
  }
  const values = mergeKeywords(draft.values, splitKeywords(draft.pendingText))
  return {
    field: draft.field,
    op: draft.op,
    values,
  }
}

function hasLocationAction(skipInbox: boolean, disposition: DispositionMode): boolean {
  return skipInbox || disposition === 'moveToFolder' || disposition === 'moveToTrash'
}

function buildFolderPathLabel(folder: Folder, byId: Map<string, Folder>): string {
  const parts: string[] = [folder.name]
  let current = folder.parentId ? byId.get(folder.parentId) : undefined
  let guard = 0
  while (current && guard < 12) {
    parts.unshift(current.name)
    current = current.parentId ? byId.get(current.parentId) : undefined
    guard += 1
  }
  return parts.join(' / ')
}

function filterFilingFolders(folders: Folder[], pop3LocalOnly: boolean): Folder[] {
  return folders.filter((folder) => {
    if (!folder.selectable) return false
    if (pop3LocalOnly) {
      return folder.origin === 'local' && folder.role === 'other'
    }
    return folder.origin === 'remote'
      && folder.role !== 'inbox'
      && folder.role !== 'drafts'
      && folder.role !== 'sent'
      && folder.role !== 'trash'
      && folder.role !== 'junk'
  })
}

function KeywordChipInput({
  values,
  pendingText,
  placeholder,
  ariaLabel,
  onChange,
}: {
  values: string[]
  pendingText: string
  placeholder: string
  ariaLabel: string
  onChange: (nextValues: string[], nextPending: string) => void
}) {
  const commit = (raw: string) => {
    const added = splitKeywords(raw)
    if (added.length === 0) {
      if (raw !== '') onChange(values, '')
      return
    }
    onChange(mergeKeywords(values, added), '')
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return
    if (event.key === 'Enter' || event.key === ',' || event.key === '，' || event.key === ';') {
      if (pendingText.trim()) {
        event.preventDefault()
        commit(pendingText)
      }
    } else if (event.key === 'Backspace' && pendingText === '' && values.length > 0) {
      event.preventDefault()
      onChange(values.slice(0, -1), '')
    }
  }

  return (
    <div className="flex min-h-9 flex-1 flex-wrap items-center gap-1.5 rounded-lg border border-input bg-background px-2 py-1 text-sm focus-within:ring-2 focus-within:ring-ring/50">
      {values.map((chip) => (
        <Badge key={chip} variant="secondary" className="gap-1 py-0.5 pr-1 pl-2 text-xs font-normal">
          <span className="max-w-44 truncate">{chip}</span>
          <button
            type="button"
            aria-label={t('settings:mailRulesRemoveKeyword', { value: chip })}
            onClick={() => onChange(values.filter((item) => item !== chip), pendingText)}
            className="rounded-sm p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground"
          >
            <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
          </button>
        </Badge>
      ))}
      <input
        type="text"
        value={pendingText}
        aria-label={ariaLabel}
        placeholder={values.length === 0 ? placeholder : t('settings:mailRulesKeywordAddMore')}
        onChange={(event) => onChange(values, event.target.value)}
        onKeyDown={handleKeyDown}
        onBlur={() => { if (pendingText.trim()) commit(pendingText) }}
        onPaste={(event) => {
          const text = event.clipboardData.getData('text')
          if (/[,，;\n]/.test(text)) {
            event.preventDefault()
            commit(`${pendingText},${text}`)
          }
        }}
        className="min-w-28 flex-1 bg-transparent py-0.5 text-sm outline-none placeholder:text-muted-foreground"
      />
    </div>
  )
}

/** Dry-run preview and manual execution dialog for either a saved rule or an unsaved draft. */
export function MailRulePreviewDialog({
  open,
  onOpenChange,
  client,
  ruleName,
  ruleId,
  draft,
  onApplied,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  client: MailxClient
  ruleName: string
  ruleId: string | null
  draft: UpsertMailRuleRequest | null
  onApplied?: () => void
}) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()
  const [includeArchived, setIncludeArchived] = useState(false)
  const [running, setRunning] = useState(false)
  const [runError, setRunError] = useState<unknown>(null)

  const request: RunMailRuleRequest = useMemo(() => ({
    ruleId,
    draft,
    includeArchived,
  }), [ruleId, draft, includeArchived])

  const preview = useQuery({
    queryKey: ['mail-rules', 'preview', ruleId, draft, includeArchived],
    queryFn: () => client.previewMailRule(request),
    enabled: open && (ruleId !== null || draft !== null),
  })

  const handleRun = async () => {
    if (running) return
    setRunning(true)
    setRunError(null)
    try {
      // A rule can move any message to Trash, including the one open behind this dialog.
      const outcome = await removeAsUser(client, () => true, () => client.runMailRule(request), ({ appliedCount }) => appliedCount > 0)
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
      toast.success(
        outcome.capped
          ? t('settings:mailRulesRunSuccessCapped', {
              applied: outcome.appliedCount,
              matched: outcome.matchedCount,
            })
          : t('settings:mailRulesRunSuccess', { applied: outcome.appliedCount }),
      )
      onApplied?.()
      onOpenChange(false)
    } catch (error) {
      setRunError(error)
    } finally {
      setRunning(false)
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-[520px]">
        <DialogHeader>
          <DialogTitle>{t('settings:mailRulesPreviewTitle')}</DialogTitle>
          <DialogDescription>
            {t('settings:mailRulesPreviewDescription', { name: ruleName || t('settings:mailRulesUntitled') })}
          </DialogDescription>
        </DialogHeader>

        <div className="flex min-w-0 flex-col gap-3">
          <label className="flex cursor-pointer items-center gap-2 text-sm">
            <Checkbox
              checked={includeArchived}
              onCheckedChange={(checked) => setIncludeArchived(checked === true)}
            />
            <span>{t('settings:mailRulesPreviewIncludeArchived')}</span>
          </label>

          {preview.isPending ? (
            <div className="flex items-center justify-center gap-2 py-6 text-sm text-muted-foreground">
              <Spinner className="size-4" />
              <span>{t('settings:mailRulesPreviewLoading')}</span>
            </div>
          ) : preview.isError ? (
            <ErrorNotice
              message={t('settings:mailRulesPreviewFailed')}
              detail={errorText(preview.error)}
              actionLabel={t('settings:retry')}
              onAction={() => void preview.refetch()}
            />
          ) : preview.data ? (
            <div className="flex min-w-0 flex-col gap-2.5">
              <div className="rounded-lg bg-muted/40 px-3 py-2.5 text-sm">
                {preview.data.totalMatched === 0 ? (
                  <p className="text-muted-foreground">{t('settings:mailRulesPreviewNoMatches')}</p>
                ) : (
                  <div className="flex flex-col gap-1">
                    <p className="font-medium">
                      {t('settings:mailRulesPreviewMatchedSummary', {
                        total: preview.data.totalMatched,
                        actionable: preview.data.actionableCount,
                      })}
                    </p>
                    {preview.data.capped && (
                      <p className="text-xs text-amber-700 dark:text-amber-400">
                        {t('settings:mailRulesPreviewCappedNotice', { limit: preview.data.actionableCount })}
                      </p>
                    )}
                  </div>
                )}
              </div>

              {preview.data.samples.length > 0 && (
                <div className="flex min-w-0 flex-col gap-1.5">
                  <p className="text-xs font-medium text-muted-foreground">
                    {t('settings:mailRulesPreviewSamplesTitle', { count: preview.data.samples.length })}
                  </p>
                  <ul className="flex min-w-0 flex-col divide-y divide-border/50 overflow-hidden rounded-lg border border-border/60">
                    {preview.data.samples.map((sample) => (
                      <li key={sample.id} className="flex min-w-0 flex-col gap-0.5 px-3 py-2 text-xs">
                        <div className="flex min-w-0 items-center justify-between gap-2">
                          <span className="min-w-0 truncate font-medium text-foreground">
                            {sample.from.name?.trim() || sample.from.address}
                          </span>
                          <span className="shrink-0 text-muted-foreground tabular-nums">
                            {formatListTime(sample.receivedAt)}
                          </span>
                        </div>
                        <span className="block truncate text-muted-foreground">
                          {sample.subject || t('mail:noSubject')}
                        </span>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          ) : null}

          {runError != null && (
            <ErrorNotice message={t('settings:mailRulesRunFailed')} detail={errorText(runError)} />
          )}
        </div>

        <DialogFooter>
          <Button type="button" variant="outline" onClick={() => onOpenChange(false)} disabled={running}>
            {t('settings:mailRulesCancel')}
          </Button>
          <Button
            type="button"
            disabled={running || preview.isPending || !preview.data || preview.data.actionableCount === 0}
            onClick={() => void handleRun()}
          >
            <HugeiconsIcon icon={PlayIcon} className="size-3.5" />
            {running
              ? t('settings:mailRulesRunning')
              : t('settings:mailRulesRunApply', { count: preview.data?.actionableCount ?? 0 })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** Create or edit dialog for an incoming mail automation rule. */
export function MailRuleDialog({
  open,
  onOpenChange,
  client,
  rule,
  prefill,
  accounts,
  tags,
  onSaved,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  client: MailxClient
  rule?: MailRule | null
  prefill?: MailRulePrefill | null
  accounts: Account[]
  tags: MailTag[]
  onSaved?: (saved: MailRule) => void
}) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()
  const { categories, enabledCategories, categoriesById } = useMailCategories(client, open)

  const selectableAccounts = useMemo(
    () => accounts.filter((acct) => !isLocalContainerAccount(acct)),
    [accounts],
  )
  const localContainerAccount = useMemo(
    () => accounts.find((acct) => isLocalContainerAccount(acct)) ?? null,
    [accounts],
  )

  const initialDisposition: DispositionMode = rule?.actions.moveToTrash
    ? 'moveToTrash'
    : rule?.actions.moveToFolderId
      ? 'moveToFolder'
      : 'none'

  const [name, setName] = useState<string>(() => (
    rule?.name
      ?? (prefill ? (prefill.nameSuggestion?.trim() || prefill.senderName?.trim() || prefill.senderAddress || '') : '')
  ))
  const [enabled, setEnabled] = useState<boolean>(() => rule?.enabled ?? true)
  const [accountId, setAccountId] = useState<string | null>(() => {
    if (rule) return rule.accountId
    if (!prefill?.accountId) return null
    const matched = accounts.find((a) => a.id === prefill.accountId)
    if (matched && isLocalContainerAccount(matched)) return null
    return prefill.accountId
  })
  const effectiveAccountId = accountId && localContainerAccount?.id === accountId ? null : accountId
  const [matchMode, setMatchMode] = useState<MailRuleMatchMode>(() => rule?.matchMode ?? 'all')
  const [conditions, setConditions] = useState<ConditionDraft[]>(() => {
    if (rule && rule.conditions.length > 0) {
      return rule.conditions.map(conditionToDraft)
    }
    if (prefill?.senderAddress) {
      return [{
        uid: makeUid(),
        field: 'from',
        op: 'equals',
        values: [prefill.senderAddress.trim().toLowerCase()],
        pendingText: '',
        hasAttachment: true,
      }]
    }
    return [{
      uid: makeUid(),
      field: 'from',
      op: 'contains',
      values: [],
      pendingText: '',
      hasAttachment: true,
    }]
  })

  const [selectedTagIds, setSelectedTagIds] = useState<string[]>(() => rule?.actions.tagIds ?? prefill?.addTagIds ?? [])
  const [skipInbox, setSkipInbox] = useState<boolean>(() => rule?.actions.skipInbox ?? false)
  const [disposition, setDisposition] = useState<DispositionMode>(() => initialDisposition)
  const [moveToFolderId, setMoveToFolderId] = useState<string | null>(() => rule?.actions.moveToFolderId ?? null)
  const [keepUnresolvedFolder, setKeepUnresolvedFolder] = useState<boolean>(() => Boolean(rule?.unresolvedFolderName))
  const [markRead, setMarkRead] = useState<boolean>(() => rule?.actions.markRead ?? false)
  const [markStarred, setMarkStarred] = useState<boolean>(() => rule?.actions.markStarred ?? false)
  const [muteNotification, setMuteNotification] = useState<boolean>(() => rule?.actions.muteNotification ?? false)
  const [setCategory, setSetCategory] = useState<CategoryChoice>(() => rule?.actions.setCategory ?? 'none')
  const [stopProcessing, setStopProcessing] = useState<boolean>(() => rule?.stopProcessing ?? false)
  const [stopProcessingTouched, setStopProcessingTouched] = useState<boolean>(() => Boolean(rule))

  const [quickTagName, setQuickTagName] = useState('')
  const [creatingTag, setCreatingTag] = useState(false)
  const [saving, setSaving] = useState(false)
  const [formError, setFormError] = useState<string | null>(null)
  const [saveError, setSaveError] = useState<unknown>(null)
  const [previewDraft, setPreviewDraft] = useState<UpsertMailRuleRequest | null>(null)

  const selectedAccount = useMemo(
    () => (effectiveAccountId ? selectableAccounts.find((a) => a.id === effectiveAccountId) ?? null : null),
    [effectiveAccountId, selectableAccounts],
  )
  const selectedIsPop3 = selectedAccount ? isPop3Account(selectedAccount) : false
  const folderQueryAccountId = selectedIsPop3 ? (localContainerAccount?.id ?? null) : effectiveAccountId

  const foldersQuery = useQuery({
    queryKey: ['mail-rules', 'folders', folderQueryAccountId],
    queryFn: () => client.listFolders(folderQueryAccountId!),
    enabled: open && folderQueryAccountId !== null,
  })

  const filingFolders = useMemo(() => {
    const raw = foldersQuery.data ?? []
    const byId = new Map(raw.map((folder) => [folder.id, folder]))
    return filterFilingFolders(raw, selectedIsPop3)
      .map((folder) => ({ id: folder.id, label: buildFolderPathLabel(folder, byId) }))
      .sort((a, b) => a.label.localeCompare(b.label))
  }, [foldersQuery.data, selectedIsPop3])

  const syncSmartStopDefault = (nextSkip: boolean, nextDisposition: DispositionMode) => {
    if (!stopProcessingTouched) {
      setStopProcessing(hasLocationAction(nextSkip, nextDisposition))
    }
  }

  const handleAccountChange = (value: string | null) => {
    const nextAccountId = !value || value === ALL_ACCOUNTS_VALUE ? null : value
    setAccountId(nextAccountId)
    setMoveToFolderId(null)
    setKeepUnresolvedFolder(false)
    if (nextAccountId === null && disposition === 'moveToFolder') {
      setDisposition('none')
      syncSmartStopDefault(skipInbox, 'none')
    }
  }

  const handleSkipInboxChange = (checked: boolean) => {
    setSkipInbox(checked)
    syncSmartStopDefault(checked, disposition)
  }

  const handleDispositionChange = (next: DispositionMode) => {
    setDisposition(next)
    setKeepUnresolvedFolder(false)
    if (next !== 'moveToFolder') {
      setMoveToFolderId(null)
    }
    if (next === 'moveToTrash' || next === 'moveToFolder') {
      setSkipInbox(false)
      syncSmartStopDefault(false, next)
    } else {
      syncSmartStopDefault(skipInbox, next)
    }
  }

  const toggleTag = (tagId: string) => {
    setSelectedTagIds((prev) => (
      prev.includes(tagId) ? prev.filter((id) => id !== tagId) : [...prev, tagId]
    ))
  }

  const handleQuickCreateTag = async () => {
    const trimmed = quickTagName.trim()
    if (!trimmed || creatingTag) return
    setCreatingTag(true)
    setSaveError(null)
    try {
      const created = await client.createMailTag({
        name: trimmed,
        color: nextTagColor(tags),
      })
      void queryClient.invalidateQueries({ queryKey: tagKeys.all })
      setSelectedTagIds((prev) => (prev.includes(created.id) ? prev : [...prev, created.id]))
      setQuickTagName('')
    } catch (error) {
      setSaveError(error)
    } finally {
      setCreatingTag(false)
    }
  }

  const buildPayload = (): UpsertMailRuleRequest | null => {
    const trimmedName = name.trim()
    if (!trimmedName) {
      setFormError(t('settings:mailRulesErrorNameRequired'))
      return null
    }
    const builtConditions = conditions.map(draftToCondition)
    if (builtConditions.length === 0) {
      setFormError(t('settings:mailRulesErrorConditionRequired'))
      return null
    }
    for (const cond of builtConditions) {
      if (cond.field !== 'attachment' && cond.values.length === 0) {
        setFormError(t('settings:mailRulesErrorKeywordRequired'))
        return null
      }
    }
    if (disposition === 'moveToFolder') {
      if (!effectiveAccountId) {
        setFormError(t('settings:mailRulesErrorFolderRequiresAccount'))
        return null
      }
      if (!moveToFolderId) {
        setFormError(t('settings:mailRulesErrorFolderRequired'))
        return null
      }
    }
    const effectiveSkipInbox = disposition === 'moveToTrash' || disposition === 'moveToFolder' ? false : skipInbox
    const preservePendingFolder = keepUnresolvedFolder && disposition === 'none' && Boolean(rule?.unresolvedFolderName)
    const hasAnyAction = selectedTagIds.length > 0
      || effectiveSkipInbox
      || disposition === 'moveToFolder'
      || disposition === 'moveToTrash'
      || preservePendingFolder
      || markRead
      || markStarred
      || muteNotification
      || setCategory !== 'none'
    if (!hasAnyAction) {
      setFormError(t('settings:mailRulesErrorActionRequired'))
      return null
    }
    setFormError(null)
    return {
      id: rule?.id ?? null,
      name: trimmedName,
      enabled,
      accountId: effectiveAccountId,
      matchMode,
      conditions: builtConditions,
      actions: {
        tagIds: selectedTagIds,
        skipInbox: effectiveSkipInbox,
        moveToFolderId: disposition === 'moveToFolder' ? moveToFolderId : null,
        markRead,
        markStarred,
        muteNotification,
        moveToTrash: disposition === 'moveToTrash',
        setCategory: setCategory === 'none' ? null : setCategory,
      },
      stopProcessing,
      ...(preservePendingFolder ? { keepUnresolvedFolder: true } : {}),
    }
  }

  const handleSave = async () => {
    if (saving) return
    const payload = buildPayload()
    if (!payload) return
    setSaving(true)
    setSaveError(null)
    try {
      const saved = await client.upsertMailRule(payload)
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
      toast.success(rule ? t('settings:mailRulesUpdated') : t('settings:mailRulesCreated'))
      onSaved?.(saved)
      onOpenChange(false)
    } catch (error) {
      setSaveError(error)
    } finally {
      setSaving(false)
    }
  }

  const handleOpenPreview = () => {
    const payload = buildPayload()
    if (!payload) return
    setPreviewDraft(payload)
  }

  const canSuggestSubject = Boolean(
    !rule
    && prefill?.subjectSuggestion?.trim()
    && !conditions.some((cond) => cond.field === 'subject'),
  )

  const fieldLabels: Record<ConditionField, string> = {
    from: t('settings:mailRulesFieldFrom'),
    recipient: t('settings:mailRulesFieldRecipient'),
    subject: t('settings:mailRulesFieldSubject'),
    attachment: t('settings:mailRulesFieldAttachment'),
  }
  const opLabels: Record<MailRuleTextOp, string> = {
    contains: t('settings:mailRulesOpContains'),
    notContains: t('settings:mailRulesOpNotContains'),
    equals: t('settings:mailRulesOpEquals'),
    domainEquals: t('settings:mailRulesOpDomainEquals'),
    startsWith: t('settings:mailRulesOpStartsWith'),
    endsWith: t('settings:mailRulesOpEndsWith'),
  }
  const matchModeLabels: Record<MailRuleMatchMode, string> = {
    all: t('settings:mailRulesMatchAll'),
    any: t('settings:mailRulesMatchAny'),
  }
  const accountItems: Record<string, string> = {
    [ALL_ACCOUNTS_VALUE]: t('settings:mailRulesScopeAll'),
    ...Object.fromEntries(selectableAccounts.map((acct) => [
      acct.id,
      acct.displayName && acct.displayName !== acct.emailAddress
        ? `${acct.displayName} (${acct.emailAddress})`
        : acct.emailAddress,
    ])),
  }
  const categoryItems: Record<string, string> = {
    none: t('settings:mailRulesCategoryKeepAuto'),
    ...Object.fromEntries(categories.map((cat) => [cat.id, categoryDisplayName(cat)])),
    ...(setCategory !== 'none' && !categoriesById.has(setCategory)
      ? { [setCategory]: categoryDisplayName(setCategory, categoriesById) }
      : {}),
  }
  const dispositionItems: Record<DispositionMode, string> = {
    none: t('settings:mailRulesDispositionNone'),
    moveToFolder: selectedIsPop3
      ? t('settings:mailRulesDispositionMoveLocal')
      : t('settings:mailRulesDispositionMoveRemote'),
    moveToTrash: t('settings:mailRulesDispositionTrash'),
  }
  const folderItems = Object.fromEntries(filingFolders.map((item) => [item.id, item.label]))

  return (
    <>
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent className="flex max-h-[min(86dvh,740px)] flex-col gap-0 overflow-hidden p-0 sm:max-w-[660px]">
          <DialogHeader className="shrink-0 border-b px-6 py-4">
            <DialogTitle>
              {rule ? t('settings:mailRulesEditTitle') : t('settings:mailRulesCreateTitle')}
            </DialogTitle>
            <DialogDescription>{t('settings:mailRulesDialogDescription')}</DialogDescription>
          </DialogHeader>

          <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto px-6 py-4">
            {/* Basics: name, enabled, account scope */}
            <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_auto]">
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="mail-rule-name">{t('settings:mailRulesNameLabel')}</Label>
                <Input
                  id="mail-rule-name"
                  value={name}
                  onChange={(event) => {
                    setName(event.target.value)
                    if (formError) setFormError(null)
                  }}
                  placeholder={t('settings:mailRulesNamePlaceholder')}
                  maxLength={80}
                />
              </div>
              <div className="flex items-end pb-1.5">
                <label className="flex cursor-pointer items-center gap-2 text-sm">
                  <Switch checked={enabled} onCheckedChange={setEnabled} />
                  <span>{t('settings:mailRulesEnabledLabel')}</span>
                </label>
              </div>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label>{t('settings:mailRulesScopeLabel')}</Label>
              <Select
                value={effectiveAccountId ?? ALL_ACCOUNTS_VALUE}
                items={accountItems}
                onValueChange={handleAccountChange}
              >
                <SelectTrigger aria-label={t('settings:mailRulesScopeLabel')} className="w-full min-w-0">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value={ALL_ACCOUNTS_VALUE}>{t('settings:mailRulesScopeAll')}</SelectItem>
                  {selectableAccounts.map((acct) => (
                    <SelectItem key={acct.id} value={acct.id}>
                      {accountItems[acct.id]}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <p className="text-xs text-muted-foreground">
                {effectiveAccountId === null
                  ? t('settings:mailRulesScopeAllHint')
                  : selectedIsPop3
                    ? t('settings:mailRulesScopePop3Hint')
                    : t('settings:mailRulesScopeRemoteHint')}
              </p>
            </div>

            {/* Conditions */}
            <section className="flex flex-col gap-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label>{t('settings:mailRulesConditionsTitle')}</Label>
                <div className="flex items-center gap-2">
                  <Select
                    value={matchMode}
                    items={matchModeLabels}
                    onValueChange={(value) => { if (value) setMatchMode(value as MailRuleMatchMode) }}
                  >
                    <SelectTrigger aria-label={t('settings:mailRulesMatchModeLabel')} className="h-8 w-44 text-xs">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="all">{matchModeLabels.all}</SelectItem>
                      <SelectItem value="any">{matchModeLabels.any}</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              </div>

              <div className="flex flex-col gap-2">
                {conditions.map((cond, index) => (
                  <div key={cond.uid} className="flex flex-wrap items-start gap-2 rounded-lg bg-muted/30 p-2.5">
                    <Select
                      value={cond.field}
                      items={fieldLabels}
                      onValueChange={(value) => {
                        if (!value) return
                        const nextField = value as ConditionField
                        setConditions((prev) => prev.map((item) => (
                          item.uid === cond.uid
                            ? {
                                ...item,
                                field: nextField,
                                op: nextField === 'subject' && item.op === 'domainEquals' ? 'contains' : item.op,
                              }
                            : item
                        )))
                      }}
                    >
                      <SelectTrigger
                        aria-label={t('settings:mailRulesConditionFieldAria', { index: index + 1 })}
                        className="h-9 w-28 shrink-0"
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {CONDITION_FIELDS.map((f) => (
                          <SelectItem key={f} value={f}>{fieldLabels[f]}</SelectItem>
                        ))}
                      </SelectContent>
                    </Select>

                    {cond.field === 'attachment' ? (
                      <Select
                        value={cond.hasAttachment ? 'yes' : 'no'}
                        items={{
                          yes: t('settings:mailRulesAttachmentHas'),
                          no: t('settings:mailRulesAttachmentNone'),
                        }}
                        onValueChange={(value) => {
                          setConditions((prev) => prev.map((item) => (
                            item.uid === cond.uid ? { ...item, hasAttachment: value !== 'no' } : item
                          )))
                        }}
                      >
                        <SelectTrigger className="h-9 flex-1">
                          <SelectValue />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="yes">{t('settings:mailRulesAttachmentHas')}</SelectItem>
                          <SelectItem value="no">{t('settings:mailRulesAttachmentNone')}</SelectItem>
                        </SelectContent>
                      </Select>
                    ) : (
                      <>
                        <Select
                          value={cond.op}
                          items={opLabels}
                          onValueChange={(value) => {
                            if (!value) return
                            const nextOp = value as MailRuleTextOp
                            setConditions((prev) => prev.map((item) => (
                              item.uid === cond.uid ? { ...item, op: nextOp } : item
                            )))
                          }}
                        >
                          <SelectTrigger
                            aria-label={t('settings:mailRulesConditionOpAria', { index: index + 1 })}
                            className="h-9 w-28 shrink-0"
                          >
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            {(cond.field === 'subject' ? TEXT_OPS.filter((op) => op !== 'domainEquals') : TEXT_OPS).map((op) => (
                              <SelectItem key={op} value={op}>{opLabels[op]}</SelectItem>
                            ))}
                          </SelectContent>
                        </Select>

                        <KeywordChipInput
                          values={cond.values}
                          pendingText={cond.pendingText}
                          ariaLabel={t('settings:mailRulesConditionValuesAria', { index: index + 1 })}
                          placeholder={cond.op === 'domainEquals'
                            ? t('settings:mailRulesDomainPlaceholder')
                            : t('settings:mailRulesKeywordPlaceholder')}
                          onChange={(nextValues, nextPending) => {
                            setConditions((prev) => prev.map((item) => (
                              item.uid === cond.uid
                                ? { ...item, values: nextValues, pendingText: nextPending }
                                : item
                            )))
                            if (formError) setFormError(null)
                          }}
                        />
                      </>
                    )}

                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={conditions.length <= 1}
                      aria-label={t('settings:mailRulesRemoveCondition')}
                      onClick={() => setConditions((prev) => prev.filter((item) => item.uid !== cond.uid))}
                      className="mt-0.5 shrink-0 text-muted-foreground hover:text-destructive"
                    >
                      <HugeiconsIcon icon={Delete02Icon} className="size-4" />
                    </Button>
                  </div>
                ))}
              </div>

              <div className="flex flex-wrap items-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={conditions.length >= 10}
                  onClick={() => setConditions((prev) => ([
                    ...prev,
                    {
                      uid: makeUid(),
                      field: 'subject',
                      op: 'contains',
                      values: [],
                      pendingText: '',
                      hasAttachment: true,
                    },
                  ]))}
                >
                  <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
                  {t('settings:mailRulesAddCondition')}
                </Button>
                {canSuggestSubject && prefill?.subjectSuggestion && (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    onClick={() => setConditions((prev) => ([
                      ...prev,
                      {
                        uid: makeUid(),
                        field: 'subject',
                        op: 'contains',
                        values: [prefill.subjectSuggestion!.trim()],
                        pendingText: '',
                        hasAttachment: true,
                      },
                    ]))}
                  >
                    <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
                    {t('settings:mailRulesAddSubjectSuggestion')}
                  </Button>
                )}
              </div>
              <p className="text-xs text-muted-foreground">{t('settings:mailRulesKeywordsHint')}</p>
            </section>

            {/* Actions */}
            <section className="flex flex-col gap-3">
              <Label>{t('settings:mailRulesActionsTitle')}</Label>

              {/* Tags */}
              <div className="flex flex-col gap-2 rounded-lg bg-muted/30 p-3">
                <div className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
                  <HugeiconsIcon icon={Tag01Icon} className="size-3.5" />
                  <span>{t('settings:mailRulesActionTags')}</span>
                </div>
                {tags.length > 0 && (
                  <div className="flex flex-wrap gap-1.5">
                    {tags.map((tag) => {
                      const active = selectedTagIds.includes(tag.id)
                      return (
                        <button
                          key={tag.id}
                          type="button"
                          onClick={() => toggleTag(tag.id)}
                          aria-pressed={active}
                          className={cn(
                            'inline-flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-xs transition-colors',
                            active
                              ? 'border-primary bg-primary/10 font-medium text-foreground'
                              : 'border-border bg-background text-muted-foreground hover:text-foreground',
                          )}
                        >
                          <TagDot color={tag.color} />
                          <span>{tag.name}</span>
                        </button>
                      )
                    })}
                  </div>
                )}
                <div className="flex items-center gap-2">
                  <Input
                    value={quickTagName}
                    onChange={(event) => setQuickTagName(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === 'Enter') {
                        event.preventDefault()
                        void handleQuickCreateTag()
                      }
                    }}
                    placeholder={t('settings:mailRulesQuickTagPlaceholder')}
                    className="h-8 text-xs"
                  />
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={creatingTag || !quickTagName.trim()}
                    onClick={() => void handleQuickCreateTag()}
                  >
                    {t('settings:mailRulesQuickTagCreate')}
                  </Button>
                </div>
              </div>

              {/* Filing / disposition */}
              <div className="flex flex-col gap-2.5 rounded-lg bg-muted/30 p-3">
                <div className="grid gap-2.5 sm:grid-cols-2">
                  <div className="flex min-w-0 flex-col gap-1.5">
                    <Label className="text-xs text-muted-foreground">{t('settings:mailRulesDispositionLabel')}</Label>
                    <Select
                      value={disposition}
                      items={dispositionItems}
                      onValueChange={(value) => { if (value) handleDispositionChange(value as DispositionMode) }}
                    >
                      <SelectTrigger aria-label={t('settings:mailRulesDispositionLabel')} className="h-9 w-full min-w-0">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="none">{dispositionItems.none}</SelectItem>
                        <SelectItem value="moveToFolder" disabled={effectiveAccountId === null}>
                          {dispositionItems.moveToFolder}
                        </SelectItem>
                        <SelectItem value="moveToTrash">{dispositionItems.moveToTrash}</SelectItem>
                      </SelectContent>
                    </Select>
                  </div>

                  <div className="flex min-w-0 flex-col gap-1.5">
                    <Label className="text-xs text-muted-foreground">{t('settings:mailRulesCategoryLabel')}</Label>
                    <Select
                      value={setCategory}
                      items={categoryItems}
                      onValueChange={(value) => { if (value) setSetCategory(value as CategoryChoice) }}
                    >
                      <SelectTrigger aria-label={t('settings:mailRulesCategoryLabel')} className="h-9 w-full min-w-0">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="none">{categoryItems.none}</SelectItem>
                        {enabledCategories.map((cat) => (
                          <SelectItem key={cat.id} value={cat.id}>{categoryDisplayName(cat)}</SelectItem>
                        ))}
                        {setCategory !== 'none' && !enabledCategories.some((cat) => cat.id === setCategory) && (
                          <SelectItem value={setCategory}>{categoryDisplayName(setCategory, categoriesById)}</SelectItem>
                        )}
                      </SelectContent>
                    </Select>
                  </div>
                </div>

                {keepUnresolvedFolder && rule?.unresolvedFolderName && disposition === 'none' && (
                  <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-800 dark:text-amber-300">
                    <span>{t('settings:mailRulesUnresolvedFolderBanner', { name: rule.unresolvedFolderName })}</span>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="h-6 px-2 text-xs"
                      onClick={() => setKeepUnresolvedFolder(false)}
                    >
                      {t('settings:mailRulesClearUnresolvedFolder')}
                    </Button>
                  </div>
                )}

                {disposition === 'moveToFolder' && effectiveAccountId !== null && (
                  <div className="flex flex-col gap-1.5">
                    <Label className="text-xs text-muted-foreground">{t('settings:mailRulesTargetFolderLabel')}</Label>
                    {foldersQuery.isPending ? (
                      <div className="flex items-center gap-2 py-1 text-xs text-muted-foreground">
                        <Spinner className="size-3.5" />
                        <span>{t('settings:mailRulesLoadingFolders')}</span>
                      </div>
                    ) : foldersQuery.isError ? (
                      <ErrorNotice
                        message={t('settings:mailRulesLoadFoldersFailed')}
                        detail={errorText(foldersQuery.error)}
                        actionLabel={t('settings:retry')}
                        onAction={() => void foldersQuery.refetch()}
                      />
                    ) : filingFolders.length === 0 ? (
                      <p className="text-xs text-muted-foreground">
                        {selectedIsPop3
                          ? t('settings:mailRulesNoLocalFolders')
                          : t('settings:mailRulesNoRemoteFolders')}
                      </p>
                    ) : (
                      <Select
                        value={moveToFolderId ?? ''}
                        items={folderItems}
                        onValueChange={(value) => { if (value) setMoveToFolderId(value) }}
                      >
                        <SelectTrigger aria-label={t('settings:mailRulesTargetFolderLabel')} className="h-9 w-full min-w-0">
                          <SelectValue placeholder={t('settings:mailRulesSelectFolderPlaceholder')} />
                        </SelectTrigger>
                        <SelectContent>
                          {filingFolders.map((folder) => (
                            <SelectItem key={folder.id} value={folder.id}>{folder.label}</SelectItem>
                          ))}
                        </SelectContent>
                      </Select>
                    )}
                  </div>
                )}

                {effectiveAccountId === null && (
                  <p className="text-xs text-muted-foreground">{t('settings:mailRulesAllAccountsMoveHint')}</p>
                )}
              </div>

              {/* Boolean action switches */}
              <div className="grid gap-2.5 rounded-lg bg-muted/30 p-3 sm:grid-cols-2">
                <label className={cn(
                  'flex cursor-pointer items-center gap-2 text-sm',
                  (disposition === 'moveToTrash' || disposition === 'moveToFolder') && 'cursor-not-allowed opacity-50',
                )}>
                  <Checkbox
                    checked={disposition === 'moveToTrash' || disposition === 'moveToFolder' ? false : skipInbox}
                    disabled={disposition === 'moveToTrash' || disposition === 'moveToFolder'}
                    onCheckedChange={(checked) => handleSkipInboxChange(checked === true)}
                  />
                  <span>{t('settings:mailRulesActionSkipInbox')}</span>
                </label>
                <label className="flex cursor-pointer items-center gap-2 text-sm">
                  <Checkbox
                    checked={markRead}
                    onCheckedChange={(checked) => setMarkRead(checked === true)}
                  />
                  <span>{t('settings:mailRulesActionMarkRead')}</span>
                </label>
                <label className="flex cursor-pointer items-center gap-2 text-sm">
                  <Checkbox
                    checked={markStarred}
                    onCheckedChange={(checked) => setMarkStarred(checked === true)}
                  />
                  <span>{t('settings:mailRulesActionMarkStarred')}</span>
                </label>
                <label className="flex cursor-pointer items-center gap-2 text-sm">
                  <Checkbox
                    checked={muteNotification}
                    onCheckedChange={(checked) => setMuteNotification(checked === true)}
                  />
                  <span>{t('settings:mailRulesActionMuteNotification')}</span>
                </label>
              </div>

              {/* Cascade / Stop processing */}
              <div className="flex items-start justify-between gap-3 rounded-lg border border-border/60 px-3 py-2.5">
                <div className="flex flex-col gap-0.5">
                  <span className="text-sm font-medium">{t('settings:mailRulesStopProcessingLabel')}</span>
                  <span className="text-xs text-muted-foreground">{t('settings:mailRulesStopProcessingHint')}</span>
                </div>
                <Switch
                  checked={stopProcessing}
                  aria-label={t('settings:mailRulesStopProcessingLabel')}
                  onCheckedChange={(checked) => {
                    setStopProcessingTouched(true)
                    setStopProcessing(checked)
                  }}
                />
              </div>
            </section>

            {formError && <ErrorNotice message={formError} />}
            {saveError != null && (
              <ErrorNotice message={t('settings:mailRulesSaveFailed')} detail={errorText(saveError)} />
            )}
          </div>

          <DialogFooter className="shrink-0 flex-wrap items-center justify-between gap-2 border-t px-6 py-3.5 sm:justify-between">
            <Button type="button" variant="outline" size="sm" onClick={handleOpenPreview} disabled={saving}>
              <HugeiconsIcon icon={PlayIcon} className="size-3.5" />
              {t('settings:mailRulesPreviewButton')}
            </Button>
            <div className="flex items-center gap-2">
              <Button type="button" variant="ghost" onClick={() => onOpenChange(false)} disabled={saving}>
                {t('settings:mailRulesCancel')}
              </Button>
              <Button type="button" onClick={() => void handleSave()} disabled={saving}>
                {saving ? t('settings:mailRulesSaving') : t('settings:mailRulesSave')}
              </Button>
            </div>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {previewDraft && (
        <MailRulePreviewDialog
          open={previewDraft !== null}
          onOpenChange={(next) => { if (!next) setPreviewDraft(null) }}
          client={client}
          ruleName={previewDraft.name}
          ruleId={null}
          draft={previewDraft}
        />
      )}
    </>
  )
}
