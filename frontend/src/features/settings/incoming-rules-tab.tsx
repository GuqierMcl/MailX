import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Alert02Icon,
  ArrowDown01Icon,
  ArrowUp01Icon,
  Delete02Icon,
  Edit02Icon,
  FilterHorizontalIcon,
  PlayIcon,
} from '@hugeicons/core-free-icons'
import type { Account, MailCategoryDef, MailRule, MailRuleCondition, MailRuleTextOp, MailTag } from '@/generated/accounts'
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
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { formatListTime } from '@/features/mail/format'
import { categoryDisplayName } from '@/features/mail/category-utils'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import { useMailTags } from '@/features/mail/use-mail-tags'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { ruleKeys } from '@/lib/query-client'
import { MailRuleDialog, MailRulePreviewDialog } from './mail-rule-dialog'
import { isLocalContainerAccount, type MailRulePrefill } from './mail-rule-utils'
import { SettingsGroup, SettingsLoadError } from './settings-layout'

function summarizeCondition(cond: MailRuleCondition): string {
  if (cond.field === 'attachment') {
    return cond.hasAttachment
      ? t('settings:mailRulesSummaryHasAttachment')
      : t('settings:mailRulesSummaryNoAttachment')
  }
  const fieldLabel: Record<'from' | 'recipient' | 'subject', string> = {
    from: t('settings:mailRulesFieldFrom'),
    recipient: t('settings:mailRulesFieldRecipient'),
    subject: t('settings:mailRulesFieldSubject'),
  }
  const opLabel: Record<MailRuleTextOp, string> = {
    contains: t('settings:mailRulesOpContains'),
    notContains: t('settings:mailRulesOpNotContains'),
    equals: t('settings:mailRulesOpEquals'),
    domainEquals: t('settings:mailRulesOpDomainEquals'),
    startsWith: t('settings:mailRulesOpStartsWith'),
    endsWith: t('settings:mailRulesOpEndsWith'),
  }
  return `${fieldLabel[cond.field]} ${opLabel[cond.op]} ${cond.values.join(' / ')}`
}

function summarizeActions(
  rule: MailRule,
  tagsById: Map<string, MailTag>,
  categoriesById: ReadonlyMap<string, MailCategoryDef>,
): string[] {
  const parts: string[] = []
  const tagNames = rule.actions.tagIds
    .map((id) => tagsById.get(id)?.name)
    .filter((name): name is string => Boolean(name))
  if (tagNames.length > 0) {
    parts.push(t('settings:mailRulesSummaryTags', { names: tagNames.join(', ') }))
  }
  if (rule.actions.skipInbox) parts.push(t('settings:mailRulesActionSkipInbox'))
  if (rule.actions.moveToTrash) {
    parts.push(t('settings:mailRulesDispositionTrash'))
  } else if (rule.actions.moveToFolderId) {
    parts.push(t('settings:mailRulesSummaryMoveFolder'))
  }
  if (rule.actions.setCategory) {
    parts.push(t('settings:mailRulesSummaryCategory', {
      category: categoryDisplayName(rule.actions.setCategory, categoriesById),
    }))
  }
  if (rule.actions.markRead) parts.push(t('settings:mailRulesActionMarkRead'))
  if (rule.actions.markStarred) parts.push(t('settings:mailRulesActionMarkStarred'))
  if (rule.actions.muteNotification) parts.push(t('settings:mailRulesActionMuteNotification'))
  if (rule.stopProcessing) parts.push(t('settings:mailRulesSummaryStop'))
  return parts
}

/** Settings → Rules → Incoming rules tab: manages automated filing/tagging rules in priority order. */
export function IncomingRulesTab({
  client,
  pendingDraft,
  onDraftConsumed,
}: {
  client: MailxClient
  pendingDraft?: { draft: MailRulePrefill; nonce: number } | null
  onDraftConsumed?: () => void
}) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()

  const rulesQuery = useQuery({
    queryKey: ruleKeys.list(),
    queryFn: () => client.listMailRules(),
  })
  const accountsQuery = useQuery({
    queryKey: ['accounts'],
    queryFn: () => client.listAccounts(),
  })
  const mailTags = useMailTags(client)
  const { categoriesById } = useMailCategories(client)

  const [editorState, setEditorState] = useState<{
    mode: 'create' | 'edit'
    rule?: MailRule
    prefill?: MailRulePrefill
    key: number
  } | null>(null)
  const [appliedDraftNonce, setAppliedDraftNonce] = useState<number | null>(null)
  const [previewTarget, setPreviewTarget] = useState<MailRule | null>(null)
  const [deleteTarget, setDeleteTarget] = useState<MailRule | null>(null)

  if (pendingDraft && pendingDraft.nonce !== appliedDraftNonce) {
    setAppliedDraftNonce(pendingDraft.nonce)
    setEditorState({
      mode: 'create',
      prefill: pendingDraft.draft,
      key: pendingDraft.nonce,
    })
  }

  useEffect(() => {
    if (pendingDraft && pendingDraft.nonce === appliedDraftNonce) {
      onDraftConsumed?.()
    }
  }, [pendingDraft, appliedDraftNonce, onDraftConsumed])

  const toggleMutation = useMutation({
    mutationFn: (rule: MailRule) => client.upsertMailRule({
      id: rule.id,
      name: rule.name,
      enabled: !rule.enabled,
      accountId: rule.accountId,
      matchMode: rule.matchMode,
      conditions: rule.conditions,
      actions: rule.actions,
      stopProcessing: rule.stopProcessing,
      keepUnresolvedFolder: Boolean(rule.unresolvedFolderName),
    }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
    },
    onError: (error) => {
      toast.error(t('settings:mailRulesSaveFailed'), { description: errorText(error) })
    },
  })

  const reorderMutation = useMutation({
    mutationFn: (ruleIds: string[]) => client.reorderMailRules(ruleIds),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
    },
    onError: (error) => {
      toast.error(t('settings:mailRulesReorderFailed'), { description: errorText(error) })
    },
  })

  const deleteMutation = useMutation({
    mutationFn: (id: string) => client.deleteMailRule(id),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
      toast.success(t('settings:mailRulesDeleted'))
      setDeleteTarget(null)
    },
    onError: (error) => {
      toast.error(t('settings:mailRulesDeleteFailed'), { description: errorText(error) })
    },
  })

  const rules = rulesQuery.data ?? []
  const accounts: Account[] = useMemo(() => accountsQuery.data ?? [], [accountsQuery.data])
  const tags = mailTags.tags
  const tagsById = useMemo(() => new Map(tags.map((item) => [item.id, item])), [tags])
  const accountsById = useMemo(
    () => new Map(accounts.filter((a) => !isLocalContainerAccount(a)).map((a) => [a.id, a])),
    [accounts],
  )

  const moveRule = (index: number, delta: -1 | 1) => {
    const nextIndex = index + delta
    if (nextIndex < 0 || nextIndex >= rules.length) return
    const nextIds = rules.map((r) => r.id)
    const [moved] = nextIds.splice(index, 1)
    nextIds.splice(nextIndex, 0, moved)
    reorderMutation.mutate(nextIds)
  }

  const busy = toggleMutation.isPending || reorderMutation.isPending || deleteMutation.isPending

  return (
    <>
      <div className="mb-3 flex items-center justify-between gap-2">
        <p className="text-xs text-muted-foreground">{t('settings:mailRulesDescription')}</p>
        <Button
          type="button"
          size="sm"
          className="shrink-0"
          onClick={() => setEditorState({ mode: 'create', key: Date.now() })}
        >
          <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
          {t('settings:mailRulesNewButton')}
        </Button>
      </div>

      <SettingsGroup title={t('settings:mailRulesTitle')}>
        {rulesQuery.isPending ? (
          <Delayed>
            <div className="flex justify-center p-6">
              <Spinner className="size-5" />
            </div>
          </Delayed>
        ) : rulesQuery.isError ? (
          <SettingsLoadError
            message={t('settings:mailRulesLoadFailed')}
            error={rulesQuery.error}
            onRetry={() => void rulesQuery.refetch()}
          />
        ) : rules.length === 0 ? (
          <Empty className="gap-2.5 border-0 py-6">
            <EmptyHeader className="gap-1.5">
              <EmptyMedia variant="icon">
                <HugeiconsIcon icon={FilterHorizontalIcon} />
              </EmptyMedia>
              <EmptyTitle className="text-sm font-medium">{t('settings:mailRulesEmptyTitle')}</EmptyTitle>
              <EmptyDescription className="text-xs">{t('settings:mailRulesEmptyDescription')}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <ul className="-mx-2 flex flex-col divide-y divide-border/50">
            {rules.map((rule, index) => {
              const scopeAccount = rule.accountId ? accountsById.get(rule.accountId) : null
              const scopeLabel = rule.accountId === null
                ? t('settings:mailRulesScopeAll')
                : (scopeAccount?.displayName || scopeAccount?.emailAddress || t('settings:mailRulesScopeUnknown'))
              const condGlue = rule.matchMode === 'all' ? ' · ' : ` ${t('settings:mailRulesOrWord')} `
              const condSummary = rule.conditions.map(summarizeCondition).join(condGlue)
              const actionSummary = summarizeActions(rule, tagsById, categoriesById).join(' · ')

              return (
                <li
                  key={rule.id}
                  className="flex flex-col gap-2 rounded-lg px-2 py-3 sm:flex-row sm:items-start sm:justify-between"
                >
                  <div className="flex min-w-0 flex-1 flex-col gap-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="truncate text-sm font-medium text-foreground">
                        {rule.name}
                      </span>
                      <Badge variant="outline" className="text-[11px] font-normal">
                        {scopeLabel}
                      </Badge>
                      {rule.unresolvedFolderName && (
                        <Badge variant="secondary" className="gap-1 text-[11px] text-amber-700 dark:text-amber-400">
                          <HugeiconsIcon icon={Alert02Icon} className="size-3" />
                          <span>{t('settings:mailRulesUnresolvedFolder', { name: rule.unresolvedFolderName })}</span>
                        </Badge>
                      )}
                    </div>
                    <p className="truncate text-xs text-muted-foreground" title={condSummary}>
                      {condSummary}
                    </p>
                    {actionSummary && (
                      <p className="truncate text-xs text-foreground/80" title={actionSummary}>
                        {t('settings:mailRulesThenPrefix')} {actionSummary}
                      </p>
                    )}
                    {rule.hitCount > 0 && (
                      <p className="text-[11px] text-muted-foreground tabular-nums">
                        {rule.lastHitAt
                          ? t('settings:mailRulesHitStatsWithTime', {
                              count: rule.hitCount,
                              time: formatListTime(rule.lastHitAt),
                            })
                          : t('settings:mailRulesHitStats', { count: rule.hitCount })}
                      </p>
                    )}
                  </div>

                  <div className="flex shrink-0 items-center gap-1 self-end sm:self-center">
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy || index === 0}
                      aria-label={t('settings:mailRulesMoveUp', { name: rule.name })}
                      onClick={() => moveRule(index, -1)}
                    >
                      <HugeiconsIcon icon={ArrowUp01Icon} className="size-4" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy || index === rules.length - 1}
                      aria-label={t('settings:mailRulesMoveDown', { name: rule.name })}
                      onClick={() => moveRule(index, 1)}
                    >
                      <HugeiconsIcon icon={ArrowDown01Icon} className="size-4" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy}
                      aria-label={t('settings:mailRulesRunNowLabel', { name: rule.name })}
                      title={t('settings:mailRulesRunNowTooltip')}
                      onClick={() => setPreviewTarget(rule)}
                    >
                      <HugeiconsIcon icon={PlayIcon} className="size-3.5" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy}
                      aria-label={t('settings:mailRulesEditLabel', { name: rule.name })}
                      onClick={() => setEditorState({ mode: 'edit', rule, key: Date.now() })}
                    >
                      <HugeiconsIcon icon={Edit02Icon} className="size-4" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      disabled={busy}
                      aria-label={t('settings:mailRulesDeleteLabel', { name: rule.name })}
                      onClick={() => setDeleteTarget(rule)}
                      className="text-muted-foreground hover:text-destructive"
                    >
                      <HugeiconsIcon icon={Delete02Icon} className="size-4" />
                    </Button>
                    <Switch
                      checked={rule.enabled}
                      disabled={busy}
                      aria-label={t('settings:mailRulesToggleLabel', { name: rule.name })}
                      onCheckedChange={() => toggleMutation.mutate(rule)}
                      className="ml-1"
                    />
                  </div>
                </li>
              )
            })}
          </ul>
        )}
      </SettingsGroup>

      {editorState && (
        <MailRuleDialog
          key={editorState.key}
          open={true}
          onOpenChange={(open) => { if (!open) setEditorState(null) }}
          client={client}
          rule={editorState.mode === 'edit' ? editorState.rule : null}
          prefill={editorState.mode === 'create' ? editorState.prefill : null}
          accounts={accounts}
          tags={tags}
        />
      )}

      {previewTarget && (
        <MailRulePreviewDialog
          open={true}
          onOpenChange={(open) => { if (!open) setPreviewTarget(null) }}
          client={client}
          ruleName={previewTarget.name}
          ruleId={previewTarget.id}
          draft={null}
        />
      )}

      <AlertDialog open={deleteTarget !== null} onOpenChange={(open) => { if (!open) setDeleteTarget(null) }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('settings:mailRulesDeleteConfirmTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('settings:mailRulesDeleteConfirmDescription', { name: deleteTarget?.name ?? '' })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleteMutation.isPending}>{t('settings:mailRulesCancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={deleteMutation.isPending}
              onClick={() => { if (deleteTarget) deleteMutation.mutate(deleteTarget.id) }}
            >
              {t('settings:mailRulesDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
