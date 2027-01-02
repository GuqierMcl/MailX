import { useContext, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import type { ConfirmRuleActions, ConfirmationDetails, ConfirmationRequest, MailAddress } from '@/generated/accounts'
import { CATEGORY_ICON_LIST, builtinCategoryDefaultName } from '@/features/mail/category-utils'
import { formatFullTime, formatSize } from '@/features/mail/format'
import { summarizeRuleConditions } from '@/features/settings/rule-summary'
import { cn } from '@/lib/utils'
import { ChatEnvContext } from './chat-env'
import type { ConfirmStatus, SavedOutcome } from './chat-model'
import { extractToolUndo } from './tool-labels'
import { UndoButton } from './tool-parts'
import type { RunTool } from './use-assistant-run'

/** Which words the card uses: the action, narrowed by what exactly it changes. */
type ConfirmKind =
  | 'send'
  | 'retrySend'
  | 'cancelSend'
  | 'archive'
  | 'archiveCategory'
  | 'unarchive'
  | 'setAside'
  | 'unsetAside'
  | 'move'
  | 'saveToLocal'
  | 'folderCreate'
  | 'flags'
  | 'tags'
  | 'setCategory'
  | 'clearCategory'
  | 'snooze'
  | 'unsnooze'
  | 'watchReply'
  | 'unwatchReply'
  | 'dismissReminders'
  | 'actionItemStatus'
  | 'refresh'
  | 'draftCreate'
  | 'draftUpdate'
  | 'draftDelete'
  | 'ruleCreate'
  | 'ruleUpdate'
  | 'ruleDelete'
  | 'ruleRun'
  | 'categoryCreate'
  | 'categoryUpdate'
  | 'templateCreate'
  | 'templateUpdate'
  | 'templateFromDraft'

function confirmKind({ details }: ConfirmationRequest): ConfirmKind {
  switch (details.type) {
    case 'send': return 'send'
    case 'outbox': return details.retry ? 'retrySend' : 'cancelSend'
    case 'organize':
      if (details.change.type === 'snooze') return details.change.until ? 'snooze' : 'unsnooze'
      if (details.change.type === 'watchReply') return details.change.dueAt ? 'watchReply' : 'unwatchReply'
      if (details.change.type === 'createFolder') return 'folderCreate'
      if (details.change.type === 'setCategory') return details.change.categoryId ? 'setCategory' : 'clearCategory'
      return details.change.type
    case 'draft': return details.change.type === 'create' ? 'draftCreate' : details.change.type === 'delete' ? 'draftDelete' : 'draftUpdate'
    case 'rule': return details.change === 'create' ? 'ruleCreate' : details.change === 'update' ? 'ruleUpdate' : details.change === 'delete' ? 'ruleDelete' : 'ruleRun'
    case 'category': return details.change === 'create' ? 'categoryCreate' : 'categoryUpdate'
    case 'template': return details.change === 'create' ? 'templateCreate' : details.change === 'update' ? 'templateUpdate' : 'templateFromDraft'
  }
}

function localizedCategoryName(categoryId: string | null | undefined, categoryName: string | null | undefined): string {
  const isBuiltin = categoryId === 'personal' || categoryId === 'notifications' || categoryId === 'newsletters'
  const isDefaultFallbackName = !categoryName
    || (categoryId === 'personal' && categoryName === 'Personal')
    || (categoryId === 'notifications' && categoryName === 'Notifications')
    || (categoryId === 'newsletters' && categoryName === 'Newsletters')
  if (isBuiltin && isDefaultFallbackName && categoryId) {
    return builtinCategoryDefaultName(categoryId)
  }
  return categoryName ?? categoryId ?? ''
}

const address = (value: MailAddress) => value.name?.trim() ? `${value.name.trim()} <${value.address}>` : value.address

function formatRuleActions(actions: ConfirmRuleActions): string {
  const parts: string[] = []
  if (actions.tagNames.length > 0) {
    parts.push(t('settings:mailRulesSummaryTags', { names: actions.tagNames.join(', ') }))
  }
  if (actions.skipInbox) parts.push(t('settings:mailRulesActionSkipInbox'))
  if (actions.moveToTrash) {
    parts.push(t('settings:mailRulesDispositionTrash'))
  } else if (actions.folderName) {
    parts.push(t('ai:chat.confirm.ruleMoveToFolder', { folder: actions.folderName }))
  }
  if (actions.categoryId || actions.categoryName) {
    const isBuiltin = actions.categoryId === 'personal' || actions.categoryId === 'notifications' || actions.categoryId === 'newsletters'
    const isDefaultFallbackName = !actions.categoryName
      || (actions.categoryId === 'personal' && actions.categoryName === 'Personal')
      || (actions.categoryId === 'notifications' && actions.categoryName === 'Notifications')
      || (actions.categoryId === 'newsletters' && actions.categoryName === 'Newsletters')
    const categoryLabel = isBuiltin && isDefaultFallbackName && actions.categoryId
      ? builtinCategoryDefaultName(actions.categoryId)
      : (actions.categoryName ?? actions.categoryId ?? '')
    if (categoryLabel) {
      parts.push(t('settings:mailRulesSummaryCategory', { category: categoryLabel }))
    }
  }
  if (actions.markRead) parts.push(t('settings:mailRulesActionMarkRead'))
  if (actions.markStarred) parts.push(t('settings:mailRulesActionMarkStarred'))
  if (actions.muteNotification) parts.push(t('settings:mailRulesActionMuteNotification'))
  if (actions.stopProcessing) parts.push(t('settings:mailRulesSummaryStop'))
  return parts.join(' · ')
}

/** The facts of one request as label/value pairs, from the host's own data. */
function rows(details: ConfirmationDetails): { label: string; value: string; block?: boolean }[] {
  const field = (name: 'from' | 'to' | 'cc' | 'bcc' | 'subject' | 'body' | 'attachments' | 'scheduledAt' | 'remindAt' | 'emails' | 'reminders' | 'account' | 'folder' | 'targetFolder' | 'parentFolder' | 'folderName' | 'draft' | 'change' | 'rule' | 'scope' | 'conditions' | 'actions' | 'newTags' | 'matched' | 'category' | 'appearance' | 'behavior' | 'autoRuleSenders' | 'autoRuleKeywords' | 'template' | 'sourceDraft' | 'variables') => t(`ai:chat.confirm.field.${name}`)
  switch (details.type) {
    case 'send': return [
      { label: field('from'), value: details.accountName ? `${details.accountName} <${details.accountAddress}>` : details.accountAddress },
      { label: field('to'), value: details.to.map(address).join('、') },
      ...(details.cc.length > 0 ? [{ label: field('cc'), value: details.cc.map(address).join('、') }] : []),
      ...(details.bcc.length > 0 ? [{ label: field('bcc'), value: details.bcc.map(address).join('、') }] : []),
      { label: field('subject'), value: details.subject.trim() || t('ai:chat.confirm.noSubject') },
      ...(details.scheduledAt ? [{ label: field('scheduledAt'), value: formatFullTime(details.scheduledAt) }] : []),
      ...(details.bodyPreview.trim() ? [{ label: field('body'), value: details.bodyPreview.trim(), block: true }] : []),
      ...(details.attachments.length > 0 ? [{ label: field('attachments'), value: details.attachments.map((file) => `${file.fileName} (${formatSize(file.size)})`).join('\n'), block: true }] : []),
    ]
    case 'outbox': return [
      { label: field('from'), value: details.senderAddress },
      { label: field('to'), value: details.recipients.join('、') + (details.recipientCount > details.recipients.length ? ` ${t('ai:chat.confirm.andMore', { count: details.recipientCount })}` : '') },
      { label: field('subject'), value: details.subject.trim() || t('ai:chat.confirm.noSubject') },
    ]
    case 'organize': {
      if (details.change.type === 'createFolder') {
        const acctLabel = details.change.isLocal
          ? t('mail:localFolders')
          : details.change.accountName
            ? `${details.change.accountName} <${details.change.accountAddress}>`
            : details.change.accountAddress
        return [
          { label: field('account'), value: acctLabel },
          ...(details.change.parentFolder ? [{ label: field('parentFolder'), value: details.change.parentFolder }] : []),
          { label: field('folderName'), value: details.change.folderName },
        ]
      }
      const subjects = details.subjects.map((subject) => subject.trim() || t('ai:chat.confirm.noSubject'))
      const more = details.count > subjects.length
      const isDismissReminders = details.change.type === 'dismissReminders'
      const moveAccountLabel = details.change.type === 'move'
        ? (details.change.accountAddress
            ? (details.change.accountName ? `${details.change.accountName} <${details.change.accountAddress}>` : details.change.accountAddress)
            : t('mail:localFolders'))
        : null
      return [
        ...(moveAccountLabel ? [{ label: field('account'), value: moveAccountLabel }] : []),
        ...(details.change.type === 'archiveCategory' ? [{
          label: field('category'),
          value: localizedCategoryName(details.change.categoryId, details.change.categoryName),
        }] : []),
        {
          label: field(isDismissReminders ? 'reminders' : 'emails'),
          value: t(isDismissReminders ? 'ai:chat.confirm.reminderCount' : 'ai:chat.confirm.emailCount', { count: details.count }),
        },
        ...(subjects.length > 0 ? [{ label: '', value: subjects.join('\n') + (more ? '\n…' : ''), block: true }] : []),
        ...(details.change.type === 'move' ? [{ label: field('folder'), value: `${details.change.sourceFolder} → ${details.change.targetFolder}` }] : []),
        ...(details.change.type === 'saveToLocal' ? [
          { label: field('targetFolder'), value: `${t('mail:localFolders')} / ${details.change.targetFolder}` },
          { label: field('change'), value: t('ai:chat.confirm.change.saveToLocal') },
        ] : []),
        ...(details.change.type === 'flags' ? [{ label: field('change'), value: flagChange(details.change.isRead, details.change.isStarred) }] : []),
        ...(details.change.type === 'tags' ? [{ label: field('change'), value: tagChange(details.change.add, details.change.remove) }] : []),
        ...(details.change.type === 'setCategory' ? [{
          label: field('change'),
          value: details.change.categoryId
            ? t('ai:chat.confirm.change.setCategory', {
                category: localizedCategoryName(details.change.categoryId, details.change.categoryName),
              })
            : t('ai:chat.confirm.change.clearCategory'),
        }] : []),
        ...(details.change.type === 'snooze' && details.change.until ? [{ label: field('remindAt'), value: formatFullTime(details.change.until) }] : []),
        ...(details.change.type === 'watchReply' && details.change.dueAt ? [{ label: field('remindAt'), value: formatFullTime(details.change.dueAt) }] : []),
        ...(details.change.type === 'actionItemStatus' ? [{
          label: field('change'),
          value: t('ai:chat.confirm.change.actionItemStatus', {
            count: details.change.itemCount,
            status: t(`ai:chat.confirm.actionItemStatus.${details.change.status}`),
          }),
        }] : []),
      ]
    }
    case 'draft': return [
      { label: field('draft'), value: details.subject.trim() || t('ai:chat.confirm.noSubject') },
      ...(details.to && details.to.length > 0 ? [{ label: field('to'), value: details.to.join('、') }] : []),
      ...(details.cc && details.cc.length > 0 ? [{ label: field('cc'), value: details.cc.join('、') }] : []),
      ...(details.bcc && details.bcc.length > 0 ? [{ label: field('bcc'), value: details.bcc.join('、') }] : []),
      { label: field('change'), value: draftChange(details.change) },
    ]
    case 'rule': {
      const scope = details.scopeAccountAddress
        ? (details.scopeAccountName ? `${details.scopeAccountName} <${details.scopeAccountAddress}>` : details.scopeAccountAddress)
        : t('settings:mailRulesScopeAll')
      const condSummary = summarizeRuleConditions(details.conditions, details.matchMode ?? 'all')
      const actionSummary = formatRuleActions(details.actions)
      const subjects = details.previewSubjects.map((subject) => subject.trim() || t('ai:chat.confirm.noSubject'))
      const more = details.previewMatched > subjects.length
      const matchedSummary = details.previewMatched === 0
        ? t('ai:chat.confirm.rulePreviewEmpty')
        : details.previewCapped
          ? t('ai:chat.confirm.rulePreviewCapped', { total: details.previewMatched, actionable: details.previewActionable })
          : t('ai:chat.confirm.rulePreviewMatched', { count: details.previewMatched })
      return [
        { label: field('rule'), value: details.ruleName },
        { label: field('scope'), value: scope },
        ...(condSummary ? [{ label: field('conditions'), value: condSummary }] : []),
        ...(actionSummary ? [{ label: field('actions'), value: actionSummary }] : []),
        ...(details.actions.newTagNames.length > 0
          ? [{ label: field('newTags'), value: details.actions.newTagNames.map((name) => `#${name}`).join(t('ai:chat.confirm.change.separator')) }]
          : []),
        ...(details.change !== 'delete'
          ? [
              { label: field('matched'), value: matchedSummary },
              ...(subjects.length > 0 ? [{ label: '', value: subjects.join('\n') + (more ? '\n…' : ''), block: true }] : []),
            ]
          : []),
      ]
    }
    case 'category': {
      const sep = t('ai:chat.confirm.change.separator')
      const iconEntry = CATEGORY_ICON_LIST.find((item) => item.id === details.icon)
      const iconLabel = iconEntry ? t(iconEntry.labelKey as never) : details.icon
      const behaviorParts = [
        t(details.enabled ? 'ai:chat.confirm.categoryState.enabled' : 'ai:chat.confirm.categoryState.disabled'),
        ...(details.categoryId !== 'personal'
          ? [t(details.foldInFocused ? 'ai:chat.confirm.categoryState.folded' : 'ai:chat.confirm.categoryState.inMainList')]
          : []),
        ...(details.muteNotifications ? [t('ai:chat.confirm.categoryState.muted')] : []),
      ]
      const senders = details.autoRuleSenders ?? []
      const keywords = details.autoRuleKeywords ?? []
      const scopeAccounts = details.scopeAccounts ?? []
      return [
        { label: field('category'), value: localizedCategoryName(details.categoryId, details.name) },
        { label: field('appearance'), value: `${iconLabel} · ${details.color}` },
        { label: field('behavior'), value: behaviorParts.join(' · ') },
        ...(details.categoryId !== 'personal' && (senders.length > 0 || keywords.length > 0 || scopeAccounts.length > 0)
          ? [{ label: field('scope'), value: scopeAccounts.length > 0 ? scopeAccounts.join(sep) : t('settings:mailRulesScopeAll') }]
          : []),
        ...(senders.length > 0 ? [{ label: field('autoRuleSenders'), value: senders.join(sep) }] : []),
        ...(keywords.length > 0 ? [{ label: field('autoRuleKeywords'), value: keywords.join(sep) }] : []),
      ]
    }
    case 'template': {
      const sep = t('ai:chat.confirm.change.separator')
      const to = details.to ?? []
      const cc = details.cc ?? []
      const bcc = details.bcc ?? []
      const variables = details.variables ?? []
      return [
        { label: field('template'), value: details.name },
        ...(details.change === 'fromDraft' && details.sourceDraftSubject !== undefined
          ? [{ label: field('sourceDraft'), value: details.sourceDraftSubject.trim() || t('ai:chat.confirm.noSubject') }]
          : []),
        ...(details.subject.trim() ? [{ label: field('subject'), value: details.subject.trim() }] : []),
        ...(to.length > 0 ? [{ label: field('to'), value: to.join(sep) }] : []),
        ...(cc.length > 0 ? [{ label: field('cc'), value: cc.join(sep) }] : []),
        ...(bcc.length > 0 ? [{ label: field('bcc'), value: bcc.join(sep) }] : []),
        ...(variables.length > 0 ? [{ label: field('variables'), value: variables.map((v) => `{{${v}}}`).join(sep) }] : []),
        ...(details.bodyPreview.trim() ? [{ label: field('body'), value: details.bodyPreview.trim(), block: true }] : []),
      ]
    }
  }
}

function flagChange(isRead: boolean | null, isStarred: boolean | null) {
  const parts = [
    ...(isRead === null ? [] : [t(isRead ? 'ai:chat.confirm.change.read' : 'ai:chat.confirm.change.unread')]),
    ...(isStarred === null ? [] : [t(isStarred ? 'ai:chat.confirm.change.star' : 'ai:chat.confirm.change.unstar')]),
  ]
  return parts.join(t('ai:chat.confirm.change.separator'))
}

function tagChange(addTags: string[], removeTags: string[]) {
  const sep = t('ai:chat.confirm.change.separator')
  const parts = [
    ...(addTags.length > 0 ? [t('ai:chat.confirm.change.addTags', { tags: addTags.join(sep) })] : []),
    ...(removeTags.length > 0 ? [t('ai:chat.confirm.change.removeTags', { tags: removeTags.join(sep) })] : []),
  ]
  return parts.join(sep)
}

function draftField(name: string) {
  switch (name) {
    case 'to': return t('ai:chat.confirm.draftField.to')
    case 'cc': return t('ai:chat.confirm.draftField.cc')
    case 'bcc': return t('ai:chat.confirm.draftField.bcc')
    case 'subject': return t('ai:chat.confirm.draftField.subject')
    case 'body': case 'bodyHtml': case 'bodyText': return t('ai:chat.confirm.draftField.body')
    default: return name
  }
}

function draftChange(change: Extract<ConfirmationDetails, { type: 'draft' }>['change']) {
  switch (change.type) {
    case 'create': return t('ai:chat.confirm.change.create')
    case 'delete': return t('ai:chat.confirm.change.delete')
    case 'attachmentAdded': return t('ai:chat.confirm.change.attachmentAdded', { fileName: change.fileName })
    case 'attachmentRemoved': return t('ai:chat.confirm.change.attachmentRemoved', { fileName: change.fileName })
    case 'update': {
      const names = [...new Set(change.fields.map((name) => draftField(name)))]
      return t('ai:chat.confirm.change.update', { fields: names.join(t('ai:chat.confirm.change.separator')) })
    }
  }
}

function approvedText(request: ConfirmationRequest) {
  const key = request.details.type === 'send' ? 'send'
    : request.details.type === 'outbox' ? (request.details.retry ? 'retrySend' : 'cancelSend')
      : request.details.type === 'organize' ? 'organize'
        : request.details.type === 'rule' ? 'rule'
          : request.details.type === 'category' ? 'category'
            : request.details.type === 'template' ? 'template' : 'draft'
  return t(`ai:chat.confirm.result.approved.${key}`)
}

/**
 * A request for the user's say before the assistant acts (ai-chat-ui.md 4.4). Neutral thin ring, no
 * colour but amber for risk lines, "取消" focused first. Once answered it folds in place to one line:
 * the details collapse (height and opacity) and the result fades in.
 */
export function ConfirmCard({ request, status, tool, onRespond, onAnswered, cardRef }: {
  request: ConfirmationRequest
  status: ConfirmStatus
  /** The backing tool call for this confirmation, used to surface 1-click Undo once approved and done. */
  tool?: RunTool
  onRespond: (approved: boolean, options?: { runRuleNow?: boolean }) => void
  /** Called after the user answered, to give the focus back to the input. */
  onAnswered?: () => void
  cardRef?: (element: HTMLElement | null) => void
}) {
  useTranslation(['ai', 'mail', 'settings'])
  const chatEnv = useContext(ChatEnvContext)
  const waiting = status === 'waiting'
  const kind = confirmKind(request)
  const cancel = useRef<HTMLButtonElement>(null)
  const [runRuleNow, setRunRuleNow] = useState(false)
  const [seenRequest, setSeenRequest] = useState(request)
  if (seenRequest !== request) {
    setSeenRequest(request)
    setRunRuleNow(false)
  }
  const title = t(`ai:chat.confirm.title.${kind}`)
  const sendWarnings = request.details.type === 'send' ? request.details.warnings : []
  const ruleWarnings = request.details.type === 'rule' ? request.details.warnings : []
  const categoryWarnings = request.details.type === 'category' ? request.details.warnings : []
  const archiveCategoryCapped = request.details.type === 'organize'
    && request.details.change.type === 'archiveCategory'
    && request.details.change.capped
  const remoteFolderCreateWarning = request.details.type === 'organize'
    && request.details.change.type === 'createFolder'
    && !request.details.change.isLocal
  const canRunNow = request.details.type === 'rule' && request.details.canRunNow
  const previewActionable = request.details.type === 'rule' ? request.details.previewActionable : 0
  const approvedUndo = !waiting && status === 'approved' && chatEnv ? extractToolUndo(tool) : null

  // It appears where the user may be typing: take the focus only from nothing, never from a text field.
  useEffect(() => {
    if (!waiting) return
    const active = document.activeElement
    if (active && active !== document.body && active.closest('input, textarea, [contenteditable]')) return
    cancel.current?.focus({ preventScroll: true })
  }, [waiting])

  const answer = (approved: boolean) => {
    if (approved && canRunNow && runRuleNow) {
      onRespond(true, { runRuleNow: true })
    } else {
      onRespond(approved)
    }
    onAnswered?.()
  }
  const result = status === 'approved' ? approvedText(request) : t('ai:chat.confirm.result.denied')
  return (
    <div
      ref={cardRef}
      role="group"
      aria-label={title}
      data-slot="confirm-card"
      data-status={status}
      className={cn(
        'relative rounded-xl text-sm transition-[padding,box-shadow] duration-200 ease-(--ease-out-soft) motion-reduce:transition-none',
        waiting ? 'p-4 ring-1 ring-foreground/10' : 'px-1 py-0 ring-1 ring-transparent',
      )}
    >
      {/* The details fold away: a grid row that shrinks to nothing, with the content fading as it goes. */}
      <div
        inert={!waiting}
        aria-hidden={!waiting}
        className={cn(
          'grid transition-[grid-template-rows,opacity] duration-200 ease-(--ease-out-soft) motion-reduce:transition-opacity motion-reduce:duration-100',
          waiting ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0',
        )}
      >
        <div className="min-h-0 overflow-hidden">
          <p className="font-medium">{title}</p>
          <dl className="mt-3 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5">
            {rows(request.details).map((row, index) => (
              <div key={index} className="contents">
                <dt className="text-muted-foreground">{row.label}</dt>
                <dd className={cn('min-w-0 wrap-anywhere select-text', row.block && 'line-clamp-4 whitespace-pre-line text-muted-foreground', !row.label && 'col-span-2 col-start-1')}>{row.value}</dd>
              </div>
            ))}
          </dl>
          {(sendWarnings.length > 0 || ruleWarnings.length > 0 || categoryWarnings.length > 0 || archiveCategoryCapped || remoteFolderCreateWarning) && (
            <ul className="mt-3 flex flex-col gap-0.5 text-xs text-amber-600 dark:text-amber-400">
              {sendWarnings.map((warning) => <li key={warning}>{t(`ai:chat.confirm.warning.${warning}`)}</li>)}
              {ruleWarnings.map((warning) => <li key={warning}>{t(`ai:chat.confirm.ruleWarning.${warning}`)}</li>)}
              {categoryWarnings.map((warning) => <li key={warning}>{t(`ai:chat.confirm.categoryWarning.${warning}`)}</li>)}
              {archiveCategoryCapped && <li>{t('ai:chat.confirm.archiveCategoryCappedWarning')}</li>}
              {remoteFolderCreateWarning && <li>{t('ai:chat.confirm.folderCreateRemoteWarning')}</li>}
            </ul>
          )}
          {canRunNow && (
            <label className="mt-3 flex cursor-pointer items-center gap-2 text-xs text-foreground">
              <Checkbox
                checked={runRuleNow}
                onCheckedChange={(checked) => setRunRuleNow(checked === true)}
              />
              <span>{t('ai:chat.confirm.ruleRunNow', { count: previewActionable })}</span>
            </label>
          )}
          <div className="mt-4 flex justify-end gap-2">
            <Button ref={cancel} type="button" variant="ghost" size="lg" onClick={() => answer(false)}>{t('ai:chat.confirm.cancel')}</Button>
            <Button type="button" variant="default" size="lg" onClick={() => answer(true)}>{t(`ai:chat.confirm.action.${kind}`)}</Button>
          </div>
        </div>
      </div>
      <p
        role="status"
        className={cn(
          'flex flex-wrap items-center gap-x-1.5 text-muted-foreground transition-opacity duration-200 ease-(--ease-out-soft) motion-reduce:duration-100',
          waiting ? 'pointer-events-none absolute opacity-0' : 'py-1.5 opacity-100',
        )}
      >
        {!waiting && <>
          <HugeiconsIcon icon={Tick02Icon} aria-hidden className={cn('size-3.5', status !== 'approved' && 'invisible')} />
          {result}
          {tool && approvedUndo && <UndoButton tool={tool} undo={approvedUndo} />}
        </>}
      </p>
    </div>
  )
}

/** What a saved confirmation says now: the answer in one line, in the card's own words (the details are not kept). */
export function ConfirmOutcomeLine({ outcome }: { outcome: SavedOutcome }) {
  useTranslation()
  const key = outcome.action === 'send' ? 'send'
    : outcome.action === 'cancelSend' ? 'cancelSend'
      : outcome.action === 'organize' ? 'organize'
        : outcome.action === 'rule' ? 'rule'
          : outcome.action === 'category' ? 'category'
            : outcome.action === 'template' ? 'template' : 'draft'
  const result = outcome.outcome === 'approved' ? t(`ai:chat.confirm.result.approved.${key}`) : outcome.outcome === 'denied' ? t('ai:chat.confirm.result.denied') : t('ai:chat.confirm.result.expired')
  return (
    <p data-slot="confirm-card" data-status={outcome.outcome} className="flex items-center gap-1.5 px-1 py-1.5 text-sm text-muted-foreground">
      <HugeiconsIcon icon={Tick02Icon} aria-hidden className={cn('size-3.5', outcome.outcome !== 'approved' && 'invisible')} />
      {result}
    </p>
  )
}
