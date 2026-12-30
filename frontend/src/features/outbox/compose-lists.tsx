import { useEffect, useEffectEvent, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Cancel01Icon,
  Clock01Icon,
  Delete02Icon,
  File01Icon,
  MailUpload01Icon,
  RefreshIcon,
  SentIcon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type { Account, DraftSummary, ListDensity, MailboxLabel, OutboxItem } from '@/generated/accounts'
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
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { IconButton } from '@/components/icon-button'
import { ScrollArea } from '@/components/ui/scroll-area'
import { toast } from '@/components/ui/toast'
import { cn } from '@/lib/utils'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import { AccountScopeSubtitle, type AccountScopeControl, type HeaderScopeAccount } from '@/features/mail/account-scope-subtitle'
import { formatFullTime, formatListTime, formatScheduledTime } from '@/features/mail/format'
import { escapeBelongsToSomethingElse } from '@/features/mail/use-close-on-escape'
import { useItemSelection, type ItemSelection } from '@/features/mail/use-item-selection'
import { useMinuteClock } from '@/features/now/visit'
import { clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { composeKeys } from '@/lib/query-client'
import { copyStatusText, heldReason, recipientsPreview, STATE_LABELS } from './outbox-text'

const LIST_DENSITY_STYLES: Record<ListDensity, { listGap: string; row: string; divider: string }> = {
  compact: { listGap: 'gap-0.5', row: 'gap-0.5 py-1.5', divider: 'mt-px' },
  default: { listGap: 'gap-1', row: 'gap-0.5 py-2', divider: 'mt-0.5' },
  comfortable: { listGap: 'gap-2', row: 'gap-1 py-3', divider: 'mt-1' },
}

const EDITABLE_OR_PROTECTED_SELECTOR =
  'input, textarea, select, [contenteditable=""], [contenteditable="true"], [data-slot="assistant-island"], [data-slot="floating-composer"], [data-slot="inline-composer"], [data-slot="workbench-reader"], [role="dialog"], [role="alertdialog"], [role="menu"]'

const OPEN_OVERLAY_SELECTOR =
  '[role="dialog"][data-open], [role="alertdialog"][data-open], [data-slot="popover-content"][data-open], [role="menu"], [role="listbox"]'

function nodeInReader(node: Node | null): boolean {
  const el = node instanceof Element ? node : node?.parentElement ?? null
  return Boolean(el?.closest('[data-slot="workbench-reader"]'))
}

/** Esc leaves picking; Cmd/Ctrl+A selects or clears every listed row outside text inputs and dialogs. */
function useComposeSelectionKeys({
  containerRef,
  enabled,
  picking,
  busy,
  hasItems,
  allSelected,
  onSelectAll,
  onDeselectAll,
  onExit,
}: {
  containerRef: React.RefObject<HTMLElement | null>
  enabled: boolean
  picking: boolean
  busy: boolean
  hasItems: boolean
  allSelected: boolean
  onSelectAll: () => void
  onDeselectAll: () => void
  onExit: () => void
}) {
  const handleKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (!enabled || event.defaultPrevented || event.isComposing) return
    if (containerRef.current?.closest('[inert]')) return
    if (event.key === 'Escape') {
      if (!picking || busy || escapeBelongsToSomethingElse(event)) return
      event.preventDefault()
      onExit()
      return
    }
    if (event.key.toLowerCase() !== 'a' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) {
      return
    }
    const target = event.target instanceof Element ? event.target : null
    const focused = document.activeElement instanceof Element ? document.activeElement : null
    if (target?.closest(EDITABLE_OR_PROTECTED_SELECTOR) || focused?.closest(EDITABLE_OR_PROTECTED_SELECTOR)) {
      return
    }
    if (document.querySelector(OPEN_OVERLAY_SELECTOR)) {
      return
    }
    if (!picking) {
      const domSelection = window.getSelection()
      if (domSelection && !domSelection.isCollapsed && nodeInReader(domSelection.anchorNode)) {
        return
      }
    }
    if (!picking && !hasItems) return
    event.preventDefault()
    if (busy) return
    if (allSelected) onDeselectAll()
    else onSelectAll()
  })

  useEffect(() => {
    if (!enabled) return
    const onKeyDown = (event: KeyboardEvent) => handleKeyDown(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [enabled])
}

type RowProps = {
  selected: boolean
  listDensity: ListDensity
  showDivider?: boolean
  dividerHidden?: boolean
  barColor?: string | null
  barTitle?: string
  /** Picking items: the row becomes a checkbox instead of opening the detail pane. */
  picking?: boolean
  picked?: boolean
  onSelect: (event: React.MouseEvent) => void
  children: React.ReactNode
}

function Row({
  selected,
  listDensity,
  showDivider = false,
  dividerHidden = false,
  barColor,
  barTitle,
  picking = false,
  picked = false,
  onSelect,
  children,
}: RowProps) {
  return (
    <button
      type="button"
      role={picking ? 'checkbox' : 'listitem'}
      aria-checked={picking ? picked : undefined}
      data-density={listDensity}
      data-picked={picking && picked ? '' : undefined}
      aria-current={selected && !picking ? 'true' : undefined}
      onClick={onSelect}
      className={cn(
        'mail-compose-row relative flex w-full flex-col items-start rounded-lg px-3 text-left text-sm',
        picking ? 'mail-pick' : 'transition-colors hover:bg-foreground/5',
        LIST_DENSITY_STYLES[listDensity].row,
        selected && !picking && 'mail-selected',
      )}
    >
      {barColor && (
        <AccountBar
          data-slot="mailbox-bar"
          color={barColor}
          title={barTitle}
          className="pointer-events-none absolute top-1/2 left-0.5 h-[58%] w-[3px] -translate-y-1/2"
        />
      )}
      {children}
      {showDivider && (
        <span
          aria-hidden="true"
          data-slot="mail-list-divider"
          data-hidden={dividerHidden ? '' : undefined}
          className={cn(
            'mail-list-divider pointer-events-none absolute inset-x-2 top-full h-px',
            LIST_DENSITY_STYLES[listDensity].divider,
          )}
        />
      )}
    </button>
  )
}

/** The tick box a row shows while picking; the row itself carries the checkbox role. */
function PickedMark({ picked }: { picked: boolean }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        'flex size-4 shrink-0 items-center justify-center rounded-[5px] border transition-colors',
        picked
          ? 'border-[var(--mail-selection-accent)] bg-[var(--mail-selection-accent)] text-background'
          : 'border-muted-foreground/45 text-transparent',
      )}
    >
      <HugeiconsIcon icon={Tick02Icon} strokeWidth={2.75} className="size-3" />
    </span>
  )
}

function ListHeader({
  title,
  scopeAccount,
  scopeName,
  scopeControl,
  trailing,
}: {
  title: string
  scopeAccount?: HeaderScopeAccount | null
  scopeName?: string
  scopeControl?: AccountScopeControl
  trailing?: React.ReactNode
}) {
  return (
    <div className="flex h-12 shrink-0 items-center gap-2 px-3">
      <div className="flex min-w-0 flex-1 flex-col justify-center gap-0.5">
        <h1 className="min-w-0 truncate text-base leading-tight font-semibold" title={title}>{title}</h1>
        <AccountScopeSubtitle account={scopeAccount} accountName={scopeName} scopeControl={scopeControl} />
      </div>
      {trailing}
    </div>
  )
}

/** The pane stays a full-height column so `Empty` (flex-1) can centre in what is left under the title. */
function EmptyShell({ title, scopeAccount, scopeName, scopeControl, children }: { title: string; scopeAccount?: HeaderScopeAccount | null; scopeName?: string; scopeControl?: AccountScopeControl; children: React.ReactNode }) {
  return (
    <div data-slot="list-empty" className="flex h-full min-h-0 flex-col">
      <ListHeader title={title} scopeAccount={scopeAccount} scopeName={scopeName} scopeControl={scopeControl} />
      {children}
    </div>
  )
}

function ListShell({
  containerRef,
  title,
  scopeAccount,
  scopeName,
  scopeControl,
  label,
  listDensity,
  picking = false,
  header,
  trailing,
  children,
}: {
  containerRef?: React.RefObject<HTMLDivElement | null>
  title: string
  scopeAccount?: HeaderScopeAccount | null
  scopeName?: string
  scopeControl?: AccountScopeControl
  label: string
  listDensity: ListDensity
  picking?: boolean
  header?: React.ReactNode
  trailing?: React.ReactNode
  children: React.ReactNode
}) {
  return (
    <div ref={containerRef} className="flex h-full min-h-0 flex-col">
      {header ?? <ListHeader title={title} scopeAccount={scopeAccount} scopeName={scopeName} scopeControl={scopeControl} trailing={trailing} />}
      <ScrollArea className="min-h-0 flex-1 [&_[data-slot=scroll-area-viewport]]:!overflow-x-hidden [&_[data-slot=scroll-area-viewport]>div]:!block">
        <div role={picking ? 'group' : 'list'} aria-label={label} className={cn('flex animate-in flex-col px-3 py-3 duration-150 fade-in-0', LIST_DENSITY_STYLES[listDensity].listGap)}>{children}</div>
      </ScrollArea>
    </div>
  )
}

const accountFor = (accounts: Account[] | null, id: string) => accounts?.find((account) => account.id === id) ?? null

function RowAccountMark({ account, mailboxLabel }: { account: Account; mailboxLabel: MailboxLabel }) {
  const full = `${account.displayName} <${account.emailAddress}>`
  if (mailboxLabel === 'bar') {
    return <span className="sr-only">{t('mail:mailboxLabel', { name: full })}</span>
  }
  if (mailboxLabel === 'icon') {
    return (
      <span role="img" aria-label={t('mail:mailboxLabel', { name: full })} title={full} className="shrink-0">
        <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} className="size-[18px] text-[9px]" />
      </span>
    )
  }
  return <AccountTag name={account.displayName} color={account.color} title={full} variant="inline" className="min-w-0 shrink" />
}

function SelectionBarShell({
  ariaLabel,
  title,
  count,
  allPicked,
  busy,
  onToggleAll,
  onDone,
  children,
}: {
  ariaLabel: string
  title: string
  count: number
  allPicked: boolean
  busy: boolean
  onToggleAll: () => void
  onDone: () => void
  children: React.ReactNode
}) {
  return (
    <div className="flex h-12 shrink-0 items-center gap-2 px-3">
      <h1 className="sr-only">{title}</h1>
      <div role="toolbar" aria-label={ariaLabel} className="flex min-w-0 flex-1 items-center gap-1">
        <Button variant="ghost" size="sm" className="-ml-2 shrink-0" disabled={busy} onClick={onToggleAll}>
          {allPicked ? t('mail:deselectAll') : t('mail:selectAll')}
        </Button>
        <span aria-live="polite" className="min-w-0 truncate text-sm text-muted-foreground">
          {count === 0 ? t('mail:selectMessages') : t('mail:selectedCount', { count })}
        </span>
        <div className="ml-auto flex shrink-0 items-center gap-0.5">
          {children}
          <Button variant="ghost" size="sm" className="ml-1 shrink-0" disabled={busy} onClick={onDone}>
            {t('mail:doneSelecting')}
          </Button>
        </div>
      </div>
    </div>
  )
}

type DraftListProps = {
  drafts: DraftSummary[] | undefined
  loading: boolean
  error: string | null
  accounts: Account[] | null
  scopeAccount?: HeaderScopeAccount | null
  scopeName?: string
  scopeControl?: AccountScopeControl
  selectedId: string | null
  listDensity?: ListDensity
  listDividers?: boolean
  mailboxLabel?: MailboxLabel
  onSelect: (id: string) => void
  client?: MailxClient
  selection?: ItemSelection<DraftSummary>
  scopeKey?: string
}

export function DraftList({
  drafts,
  loading,
  error,
  accounts,
  scopeAccount,
  scopeName,
  scopeControl,
  selectedId,
  listDensity = 'default',
  listDividers = false,
  mailboxLabel = 'name',
  onSelect,
  client,
  selection,
  scopeKey = 'drafts',
}: DraftListProps) {
  useTranslation(['composer', 'mail'])
  const minuteNow = useMinuteClock()
  const now = new Date(minuteNow)
  const queryClient = useQueryClient()
  const containerRef = useRef<HTMLDivElement>(null)
  const listed = drafts ?? []
  const internalSelection = useItemSelection(listed, scopeKey)
  const sel = selection ?? internalSelection
  const canPick = Boolean(client)
  const picking = canPick && sel.active
  const [confirming, setConfirming] = useState(false)
  const [deleting, setDeleting] = useState(false)

  useComposeSelectionKeys({
    containerRef,
    enabled: canPick && listed.length > 0,
    picking,
    busy: deleting,
    hasItems: listed.length > 0,
    allSelected: sel.allSelected,
    onSelectAll: sel.selectAll,
    onDeselectAll: sel.deselectAll,
    onExit: sel.exit,
  })

  const deletePicked = async () => {
    if (!client) return
    const ids = [...sel.selectedIds]
    if (ids.length === 0 || deleting) return
    setDeleting(true)
    const failed: string[] = []
    let cause: unknown = null
    for (const id of ids) {
      try {
        await client.deleteDraft(id)
      } catch (failure) {
        failed.push(id)
        cause ??= failure
      }
    }
    void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
    setDeleting(false)
    setConfirming(false)
    if (failed.length === 0) {
      sel.exit()
      return
    }
    sel.keep(failed)
    toast.error(t('composer:list.deleteDraftsFailed', { count: failed.length }), {
      description: clientFailureCode(cause) === 'draftLocked' ? t('composer:detail.lockedDelete') : errorText(cause),
    })
  }

  if (error) return <EmptyShell title={t('composer:list.drafts')} scopeAccount={scopeAccount} scopeName={scopeName} scopeControl={scopeControl}><Empty><EmptyHeader><EmptyTitle>{t('composer:list.draftsFailed')}</EmptyTitle><EmptyDescription className="select-text">{error}</EmptyDescription></EmptyHeader></Empty></EmptyShell>
  if (loading && !drafts) return <div className="min-h-0 flex-1" />
  if (!drafts || drafts.length === 0) {
    return (
      <EmptyShell title={t('composer:list.drafts')} scopeAccount={scopeAccount} scopeName={scopeName} scopeControl={scopeControl}>
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon"><HugeiconsIcon icon={File01Icon} /></EmptyMedia>
            <EmptyTitle>{t('composer:list.noDrafts')}</EmptyTitle>
            <EmptyDescription>{t('composer:list.noDraftsDescription')}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </EmptyShell>
    )
  }

  return (
    <>
      <ListShell
        containerRef={containerRef}
        title={t('composer:list.drafts')}
        scopeAccount={scopeAccount}
        scopeName={scopeName}
        scopeControl={scopeControl}
        label={t('composer:list.draftsLabel')}
        listDensity={listDensity}
        picking={picking}
        header={picking ? (
          <SelectionBarShell
            ariaLabel={t('composer:list.selectionActions')}
            title={t('composer:list.drafts')}
            count={sel.count}
            allPicked={sel.allSelected}
            busy={deleting}
            onToggleAll={sel.allSelected ? sel.deselectAll : sel.selectAll}
            onDone={sel.exit}
          >
            <IconButton
              label={t('mail:delete')}
              disabled={sel.count === 0 || deleting}
              className="text-destructive hover:text-destructive"
              onClick={() => setConfirming(true)}
            >
              <HugeiconsIcon icon={Delete02Icon} />
            </IconButton>
          </SelectionBarShell>
        ) : undefined}
        trailing={canPick ? (
          <Button variant="ghost" size="sm" onClick={sel.enter}>{t('mail:select')}</Button>
        ) : undefined}
      >
        {drafts.map((draft, index) => {
          const to = draft.to.map((item) => item.name || item.address).join('、')
          const account = accountFor(accounts, draft.accountId)
          const barTitle = account ? `${account.displayName} <${account.emailAddress}>` : undefined
          const pickedHere = picking && sel.isSelected(draft.id)
          const showDivider = listDividers && index < drafts.length - 1
          const nextDraft = drafts[index + 1]
          const dividerHidden = showDivider && (
            picking
              ? (pickedHere || Boolean(nextDraft && sel.isSelected(nextDraft.id)))
              : (draft.id === selectedId || nextDraft?.id === selectedId)
          )
          return (
            <Row
              key={draft.id}
              selected={draft.id === selectedId}
              listDensity={listDensity}
              showDivider={showDivider}
              dividerHidden={dividerHidden}
              barColor={mailboxLabel === 'bar' ? account?.color : null}
              barTitle={barTitle}
              picking={picking}
              picked={pickedHere}
              onSelect={(event) => {
                if (picking) {
                  if (event.shiftKey) sel.extend(draft.id)
                  else sel.toggle(draft.id)
                } else if (canPick && (event.metaKey || event.ctrlKey || event.shiftKey)) {
                  sel.start(draft.id)
                } else {
                  onSelect(draft.id)
                }
              }}
            >
              <div className="flex w-full items-center gap-2">
                {picking && <PickedMark picked={pickedHere} />}
                <span className={cn('min-w-0 truncate', to ? 'font-semibold' : 'font-normal text-muted-foreground')}>{to || t('composer:list.noRecipients')}</span>
                {account && <RowAccountMark account={account} mailboxLabel={mailboxLabel} />}
                {draft.origin === 'mcp' && <span className="shrink-0 text-xs text-muted-foreground">{t('composer:draft.createdViaMcp')}</span>}
                {draft.origin === 'ai' && <span className="shrink-0 text-xs text-muted-foreground">{t('composer:draft.createdViaAi')}</span>}
                <time dateTime={draft.updatedAt} title={formatFullTime(draft.updatedAt)} className="ml-auto shrink-0 text-xs tabular-nums text-muted-foreground">{formatListTime(draft.updatedAt, now)}</time>
              </div>
              <span className="w-full truncate text-xs text-foreground/75">{draft.subject || t('composer:list.noSubject')}</span>
              {draft.preview && <span className="line-clamp-1 w-full text-xs text-muted-foreground">{draft.preview}</span>}
            </Row>
          )
        })}
      </ListShell>
      <AlertDialog
        open={confirming && (deleting || sel.count > 0)}
        onOpenChange={(open) => { if (!deleting) setConfirming(open) }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:list.deleteDraftsTitle', { count: sel.count })}</AlertDialogTitle>
            <AlertDialogDescription>{t('composer:list.deleteDraftsDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={deleting} onClick={() => void deletePicked()}>
              {t('composer:action.delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}

type OutboxListProps = {
  items: OutboxItem[] | undefined
  loading: boolean
  error: string | null
  accounts: Account[] | null
  scopeAccount?: HeaderScopeAccount | null
  scopeName?: string
  scopeControl?: AccountScopeControl
  selectedId: string | null
  listDensity?: ListDensity
  listDividers?: boolean
  mailboxLabel?: MailboxLabel
  onSelect: (id: string) => void
  client?: MailxClient
  selection?: ItemSelection<OutboxItem>
  scopeKey?: string
}

const STATE_TONE: Record<string, string> = {
  failed: 'text-destructive',
  unknown: 'text-amber-600 dark:text-amber-400',
}

function isSendableScheduled(item: OutboxItem): boolean {
  return item.state === 'queued' && item.scheduledAt !== null && item.nextAttemptAt === null && !heldReason(item)
}

function isRetryableQueued(item: OutboxItem): boolean {
  return item.state === 'queued' && item.nextAttemptAt !== null
}

function isDeletableOutbox(item: OutboxItem): boolean {
  return item.state === 'queued' || item.state === 'failed'
}

export function OutboxList({
  items,
  loading,
  error,
  accounts,
  scopeAccount,
  scopeName,
  scopeControl,
  selectedId,
  listDensity = 'default',
  listDividers = false,
  mailboxLabel = 'name',
  onSelect,
  client,
  selection,
  scopeKey = 'outbox',
}: OutboxListProps) {
  useTranslation(['composer', 'mail'])
  const minuteNow = useMinuteClock()
  const now = new Date(minuteNow)
  const queryClient = useQueryClient()
  const containerRef = useRef<HTMLDivElement>(null)
  const listed = items ?? []
  const internalSelection = useItemSelection(listed, scopeKey)
  const sel = selection ?? internalSelection
  const canPick = Boolean(client)
  const picking = canPick && sel.active
  const [confirmDelete, setConfirmDelete] = useState(false)
  const [busy, setBusy] = useState(false)

  useComposeSelectionKeys({
    containerRef,
    enabled: canPick && listed.length > 0,
    picking,
    busy,
    hasItems: listed.length > 0,
    allSelected: sel.allSelected,
    onSelectAll: sel.selectAll,
    onDeselectAll: sel.deselectAll,
    onExit: sel.exit,
  })

  const refreshCompose = () => {
    void queryClient.invalidateQueries({ queryKey: composeKeys.outbox() })
    void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
  }

  const pickedItems = sel.selectedItems
  const queuedItems = pickedItems.filter((item) => item.state === 'queued')
  const sendNowItems = pickedItems.filter(isSendableScheduled)
  const retryNowItems = pickedItems.filter(isRetryableQueued)
  const runnableCount = sendNowItems.length + retryNowItems.length
  const deletableItems = pickedItems.filter(isDeletableOutbox)
  const protectedCount = pickedItems.length - deletableItems.length

  const sendOrRetryLabel = sendNowItems.length > 0 && retryNowItems.length === 0
    ? t('composer:schedule.sendNow')
    : retryNowItems.length > 0 && sendNowItems.length === 0
      ? t('composer:detail.retryNow')
      : t('composer:list.batchSendOrRetry')
  const sendOrRetryIcon = retryNowItems.length > 0 && sendNowItems.length === 0 ? RefreshIcon : SentIcon

  const cancelPicked = async () => {
    if (!client || busy || queuedItems.length === 0) return
    setBusy(true)
    const eligibleIds = new Set(queuedItems.map((item) => item.id))
    const skippedIds = pickedItems.filter((item) => !eligibleIds.has(item.id)).map((item) => item.id)
    const succeeded: string[] = []
    const failed: string[] = []
    let cause: unknown = null
    for (const item of queuedItems) {
      try {
        await client.cancelOutbox(item.id)
        succeeded.push(item.id)
      } catch (failure) {
        failed.push(item.id)
        cause ??= failure
      }
    }
    refreshCompose()
    setBusy(false)
    if (failed.length === 0 && skippedIds.length === 0) {
      sel.exit()
      toast.info(t('composer:list.batchCanceled', { count: succeeded.length }))
      return
    }
    sel.keep([...failed, ...skippedIds])
    if (failed.length > 0) {
      toast.error(t('composer:list.batchCancelFailed', { count: failed.length }), {
        description: clientFailureCode(cause) === 'alreadySending' ? t('composer:detail.alreadySending') : errorText(cause),
      })
    } else if (succeeded.length > 0) {
      toast.info(t('composer:list.batchCanceledPartial', { count: succeeded.length, skipped: skippedIds.length }))
    }
  }

  const sendOrRetryPicked = async () => {
    if (!client || busy || runnableCount === 0) return
    setBusy(true)
    const runnableIds = new Set([...sendNowItems, ...retryNowItems].map((item) => item.id))
    const skippedIds = pickedItems.filter((item) => !runnableIds.has(item.id)).map((item) => item.id)
    const succeeded: string[] = []
    const failed: string[] = []
    let cause: unknown = null
    for (const item of sendNowItems) {
      try {
        await client.sendOutboxNow(item.id)
        succeeded.push(item.id)
      } catch (failure) {
        failed.push(item.id)
        cause ??= failure
      }
    }
    for (const item of retryNowItems) {
      try {
        await client.retryOutboxNow(item.id)
        succeeded.push(item.id)
      } catch (failure) {
        failed.push(item.id)
        cause ??= failure
      }
    }
    refreshCompose()
    setBusy(false)
    if (failed.length === 0 && skippedIds.length === 0) {
      sel.exit()
      toast.info(t('composer:list.batchSentNow', { count: succeeded.length }))
      return
    }
    sel.keep([...failed, ...skippedIds])
    if (failed.length > 0) {
      toast.error(t('composer:list.batchSendOrRetryFailed', { count: failed.length }), {
        description: clientFailureCode(cause) === 'alreadySending' ? t('composer:send.sending') : errorText(cause),
      })
    } else if (succeeded.length > 0) {
      toast.info(t('composer:list.batchSentNowPartial', { count: succeeded.length, skipped: skippedIds.length }))
    }
  }

  const deletePicked = async () => {
    if (!client || busy || deletableItems.length === 0) return
    setBusy(true)
    const eligibleIds = new Set(deletableItems.map((item) => item.id))
    const skippedIds = pickedItems.filter((item) => !eligibleIds.has(item.id)).map((item) => item.id)
    const succeeded: string[] = []
    const failed: string[] = []
    let cause: unknown = null
    for (const item of deletableItems) {
      try {
        await client.deleteOutbox(item.id)
        succeeded.push(item.id)
      } catch (failure) {
        failed.push(item.id)
        cause ??= failure
      }
    }
    refreshCompose()
    setBusy(false)
    setConfirmDelete(false)
    if (failed.length === 0 && skippedIds.length === 0) {
      sel.exit()
      return
    }
    sel.keep([...failed, ...skippedIds])
    if (failed.length > 0) {
      const code = clientFailureCode(cause)
      toast.error(t('composer:list.deleteOutboxFailed', { count: failed.length }), {
        description: code === 'alreadySending'
          ? t('composer:detail.alreadySending')
          : code === 'draftLocked'
            ? t('composer:detail.lockedDelete')
            : errorText(cause),
      })
    } else if (succeeded.length > 0) {
      toast.info(t('composer:list.deleteOutboxPartial', { count: succeeded.length, skipped: skippedIds.length }))
    }
  }

  if (error) return <EmptyShell title={t('composer:list.outbox')} scopeAccount={scopeAccount} scopeName={scopeName} scopeControl={scopeControl}><Empty><EmptyHeader><EmptyTitle>{t('composer:list.outboxFailed')}</EmptyTitle><EmptyDescription className="select-text">{error}</EmptyDescription></EmptyHeader></Empty></EmptyShell>
  if (loading && !items) return <div className="min-h-0 flex-1" />
  if (!items || items.length === 0) {
    return (
      <EmptyShell title={t('composer:list.outbox')} scopeAccount={scopeAccount} scopeName={scopeName} scopeControl={scopeControl}>
        <Empty>
          <EmptyHeader>
            <EmptyMedia variant="icon"><HugeiconsIcon icon={MailUpload01Icon} /></EmptyMedia>
            <EmptyTitle>{t('composer:list.noOutbox')}</EmptyTitle>
            <EmptyDescription>{t('composer:list.noOutboxDescription')}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </EmptyShell>
    )
  }

  return (
    <>
      <ListShell
        containerRef={containerRef}
        title={t('composer:list.outbox')}
        scopeAccount={scopeAccount}
        scopeName={scopeName}
        scopeControl={scopeControl}
        label={t('composer:list.outboxLabel')}
        listDensity={listDensity}
        picking={picking}
        header={picking ? (
          <SelectionBarShell
            ariaLabel={t('composer:list.outboxSelectionActions')}
            title={t('composer:list.outbox')}
            count={sel.count}
            allPicked={sel.allSelected}
            busy={busy}
            onToggleAll={sel.allSelected ? sel.deselectAll : sel.selectAll}
            onDone={sel.exit}
          >
            <IconButton
              label={t('composer:list.batchCancelQueued')}
              tip={sel.count > 0 && queuedItems.length === 0 ? t('composer:list.batchCancelQueuedHint') : undefined}
              disabled={busy || queuedItems.length === 0}
              onClick={() => void cancelPicked()}
            >
              <HugeiconsIcon icon={Cancel01Icon} />
            </IconButton>
            <IconButton
              label={sendOrRetryLabel}
              tip={sel.count > 0 && runnableCount === 0 ? t('composer:list.batchSendOrRetryHint') : undefined}
              disabled={busy || runnableCount === 0}
              onClick={() => void sendOrRetryPicked()}
            >
              <HugeiconsIcon icon={sendOrRetryIcon} />
            </IconButton>
            <IconButton
              label={t('mail:delete')}
              tip={sel.count > 0 && deletableItems.length === 0 ? t('composer:list.deleteOutboxProtectedHint') : undefined}
              disabled={busy || deletableItems.length === 0}
              className="text-destructive hover:text-destructive"
              onClick={() => setConfirmDelete(true)}
            >
              <HugeiconsIcon icon={Delete02Icon} />
            </IconButton>
          </SelectionBarShell>
        ) : undefined}
        trailing={canPick ? (
          <Button variant="ghost" size="sm" onClick={sel.enter}>{t('mail:select')}</Button>
        ) : undefined}
      >
        {items.map((item, index) => {
          const account = accountFor(accounts, item.accountId)
          const barTitle = account ? `${account.displayName} <${account.emailAddress}>` : undefined
          const pickedHere = picking && sel.isSelected(item.id)
          const showDivider = listDividers && index < items.length - 1
          const nextItem = items[index + 1]
          const dividerHidden = showDivider && (
            picking
              ? (pickedHere || Boolean(nextItem && sel.isSelected(nextItem.id)))
              : (item.id === selectedId || nextItem?.id === selectedId)
          )
          const held = heldReason(item)
          const isScheduled = item.state === 'queued' && item.scheduledAt !== null && item.nextAttemptAt === null && !held
          return (
            <Row
              key={item.id}
              selected={item.id === selectedId}
              listDensity={listDensity}
              showDivider={showDivider}
              dividerHidden={dividerHidden}
              barColor={mailboxLabel === 'bar' ? account?.color : null}
              barTitle={barTitle}
              picking={picking}
              picked={pickedHere}
              onSelect={(event) => {
                if (picking) {
                  if (event.shiftKey) sel.extend(item.id)
                  else sel.toggle(item.id)
                } else if (canPick && (event.metaKey || event.ctrlKey || event.shiftKey)) {
                  sel.start(item.id)
                } else {
                  onSelect(item.id)
                }
              }}
            >
              <div className="flex w-full items-center gap-2">
                {picking && <PickedMark picked={pickedHere} />}
                <span className="min-w-0 truncate font-semibold">{recipientsPreview(item) || t('composer:list.noRecipients')}</span>
                {account && <RowAccountMark account={account} mailboxLabel={mailboxLabel} />}
                {isScheduled ? (
                  <span
                    title={formatFullTime(item.scheduledAt!)}
                    className="ml-auto inline-flex shrink-0 items-center gap-1 text-xs font-medium tabular-nums text-primary"
                  >
                    <HugeiconsIcon icon={Clock01Icon} className="size-3.5 shrink-0" aria-hidden="true" />
                    <span>{t('composer:list.scheduledAt', { date: formatScheduledTime(item.scheduledAt!, now) })}</span>
                  </span>
                ) : (
                  <span title={held ?? undefined} className={cn('ml-auto text-xs font-medium', item.state === 'accepted' ? 'min-w-0 truncate' : 'shrink-0', (held ? STATE_TONE.unknown : STATE_TONE[item.state]) ?? 'text-muted-foreground')}>
                    {STATE_LABELS[item.state]}{item.state === 'accepted' && ` · ${copyStatusText(item)}`}
                  </span>
                )}
              </div>
              <span className="w-full truncate text-xs text-foreground/75">{item.subject || t('composer:list.noSubject')}</span>
            </Row>
          )
        })}
      </ListShell>
      <AlertDialog
        open={confirmDelete && (busy || deletableItems.length > 0)}
        onOpenChange={(open) => { if (!busy) setConfirmDelete(open) }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:list.deleteOutboxTitle', { count: deletableItems.length })}</AlertDialogTitle>
            <AlertDialogDescription>
              {protectedCount > 0
                ? t('composer:list.deleteOutboxDescriptionPartial', { count: deletableItems.length, skipped: protectedCount })
                : t('composer:list.deleteOutboxDescription')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={busy}>{t('composer:action.cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={busy} onClick={() => void deletePicked()}>
              {t('composer:action.delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
