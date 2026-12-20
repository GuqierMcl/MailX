import { useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { HugeiconsIcon } from '@hugeicons/react'
import { Clock01Icon, Delete02Icon, File01Icon, MailUpload01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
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
import { formatFullTime, formatListTime, formatScheduledTime } from '@/features/mail/format'
import { escapeBelongsToSomethingElse } from '@/features/mail/use-close-on-escape'
import { useMinuteClock } from '@/features/now/visit'
import { clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { composeKeys } from '@/lib/query-client'
import { copyStatusText, heldReason, recipientsPreview, STATE_LABELS } from './outbox-text'

const LIST_DENSITY_STYLES: Record<ListDensity, { listGap: string; row: string; divider: string }> = {
  compact: { listGap: 'gap-0.5', row: 'gap-0.5 py-1.5', divider: 'mt-px' },
  default: { listGap: 'gap-1', row: 'gap-0.5 py-2', divider: 'mt-0.5' },
  comfortable: { listGap: 'gap-2', row: 'gap-1 py-3', divider: 'mt-1' },
}

type RowProps = {
  selected: boolean
  listDensity: ListDensity
  showDivider?: boolean
  dividerHidden?: boolean
  barColor?: string | null
  barTitle?: string
  /** Picking drafts: the row becomes a checkbox instead of opening the draft. */
  picking?: boolean
  picked?: boolean
  onSelect: (event: React.MouseEvent) => void
  children: React.ReactNode
}

function Row({ selected, listDensity, showDivider = false, dividerHidden = false, barColor, barTitle, picking = false, picked = false, onSelect, children }: RowProps) {
  return (
    <button
      type="button"
      role={picking ? 'checkbox' : 'listitem'}
      aria-checked={picking ? picked : undefined}
      aria-current={selected ? 'true' : undefined}
      data-density={listDensity}
      data-picked={picking && picked ? '' : undefined}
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

type HeaderScopeAccount = Pick<Account, 'displayName' | 'color'> & { emailAddress?: string }

function ListHeader({ title, scopeAccount, scopeName, trailing }: { title: string; scopeAccount?: HeaderScopeAccount | null; scopeName?: string; trailing?: React.ReactNode }) {
  return (
    <div className="flex h-12 shrink-0 items-center gap-2 px-3">
      <div className="flex min-w-0 flex-1 flex-col justify-center gap-0.5">
        <h1 className="min-w-0 truncate text-base leading-tight font-semibold" title={title}>{title}</h1>
        {scopeAccount ? (
          <AccountTag
            name={scopeAccount.displayName}
            color={scopeAccount.color}
            title={scopeAccount.emailAddress || scopeAccount.displayName}
            variant="inline"
            showFallbackBar={false}
            className="max-w-full self-start text-[11px] leading-tight"
          />
        ) : (
          scopeName && (
            <span className="max-w-full min-w-0 self-start truncate text-[11px] leading-tight font-normal text-muted-foreground" title={scopeName}>
              {scopeName}
            </span>
          )
        )}
      </div>
      {trailing}
    </div>
  )
}

/** The pane stays a full-height column so `Empty` (flex-1) can centre in what is left under the title. */
function EmptyShell({ title, scopeAccount, scopeName, children }: { title: string; scopeAccount?: HeaderScopeAccount | null; scopeName?: string; children: React.ReactNode }) {
  return (
    <div data-slot="list-empty" className="flex h-full min-h-0 flex-col">
      <ListHeader title={title} scopeAccount={scopeAccount} scopeName={scopeName} />
      {children}
    </div>
  )
}

function ListShell({ title, scopeAccount, scopeName, label, listDensity, header, trailing, children }: { title: string; scopeAccount?: HeaderScopeAccount | null; scopeName?: string; label: string; listDensity: ListDensity; header?: React.ReactNode; trailing?: React.ReactNode; children: React.ReactNode }) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      {header ?? <ListHeader title={title} scopeAccount={scopeAccount} scopeName={scopeName} trailing={trailing} />}
      <ScrollArea className="min-h-0 flex-1 [&_[data-slot=scroll-area-viewport]]:!overflow-x-hidden [&_[data-slot=scroll-area-viewport]>div]:!block">
        <div role="list" aria-label={label} className={cn('flex animate-in flex-col px-3 py-3 duration-150 fade-in-0', LIST_DENSITY_STYLES[listDensity].listGap)}>{children}</div>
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
        <AccountAvatar displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} className="size-[18px] text-[9px]" />
      </span>
    )
  }
  return <AccountTag name={account.displayName} color={account.color} title={full} variant="inline" className="min-w-0 shrink" />
}

type DraftListProps = {
  drafts: DraftSummary[] | undefined
  loading: boolean
  error: string | null
  accounts: Account[] | null
  scopeAccount?: HeaderScopeAccount | null
  scopeName?: string
  selectedId: string | null
  listDensity?: ListDensity
  listDividers?: boolean
  mailboxLabel?: MailboxLabel
  onSelect: (id: string) => void
  client: MailxClient
}

/** The list header while picking drafts: select all, the count, delete and "done". */
function DraftSelectionHeader({
  count,
  allPicked,
  busy,
  onToggleAll,
  onDelete,
  onDone,
}: {
  count: number
  allPicked: boolean
  busy: boolean
  onToggleAll: () => void
  onDelete: () => void
  onDone: () => void
}) {
  return (
    <div role="toolbar" aria-label={t('composer:list.selectionActions')} className="flex h-12 shrink-0 items-center gap-1 px-3">
      <Button variant="ghost" size="sm" className="-ml-2 shrink-0" disabled={busy} onClick={onToggleAll}>
        {allPicked ? t('mail:deselectAll') : t('mail:selectAll')}
      </Button>
      <span aria-live="polite" className="min-w-0 truncate text-sm text-muted-foreground">
        {count === 0 ? t('mail:selectMessages') : t('mail:selectedCount', { count })}
      </span>
      <div className="ml-auto flex shrink-0 items-center gap-0.5">
        <IconButton
          label={t('mail:delete')}
          disabled={count === 0 || busy}
          className="text-destructive hover:text-destructive"
          onClick={onDelete}
        >
          <HugeiconsIcon icon={Delete02Icon} />
        </IconButton>
        <Button variant="ghost" size="sm" className="ml-1 shrink-0" disabled={busy} onClick={onDone}>
          {t('mail:doneSelecting')}
        </Button>
      </div>
    </div>
  )
}

/** The tick box a draft row shows while picking; the row itself carries the checkbox role. */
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

export function DraftList({ drafts, loading, error, accounts, scopeAccount, scopeName, selectedId, listDensity = 'default', listDividers = false, mailboxLabel = 'name', onSelect, client }: DraftListProps) {
  useTranslation(['composer', 'mail'])
  const minuteNow = useMinuteClock()
  const now = new Date(minuteNow)
  const queryClient = useQueryClient()
  const [picking, setPicking] = useState(false)
  const [picked, setPicked] = useState<ReadonlySet<string>>(() => new Set())
  const [confirming, setConfirming] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const anchor = useRef<string | null>(null)
  const listed = drafts ?? []
  const listedRef = useRef(listed)
  useEffect(() => {
    listedRef.current = listed
  })

  // Drafts that disappear while picking (deleted in a composer window, sent by the queue) leave the picks.
  useEffect(() => {
    if (!picking) return
    setPicked((current) => {
      const listedIds = new Set(listedRef.current.map((draft) => draft.id))
      if ([...current].every((id) => listedIds.has(id))) return current
      return new Set([...current].filter((id) => listedIds.has(id)))
    })
  }, [drafts, picking])

  const leavePicking = () => {
    setPicking(false)
    setPicked(new Set())
    anchor.current = null
  }

  // Esc leaves picking; Cmd/Ctrl+A picks every listed draft (or lets go of all of them).
  useEffect(() => {
    if (!picking) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (escapeBelongsToSomethingElse(event)) return
      if (event.key === 'Escape') {
        event.preventDefault()
        if (!deleting) leavePicking()
        return
      }
      if (event.key.toLowerCase() !== 'a' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) return
      event.preventDefault()
      const ids = listedRef.current.map((draft) => draft.id)
      setPicked((current) => (ids.length > 0 && ids.every((id) => current.has(id)) ? new Set() : new Set(ids)))
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [picking, deleting])

  const toggleDraft = (id: string, range: boolean) => {
    if (range && anchor.current) {
      const ids = listed.map((draft) => draft.id)
      const from = ids.indexOf(anchor.current)
      const to = ids.indexOf(id)
      if (from >= 0 && to >= 0) {
        setPicked((current) => {
          const next = new Set(current)
          for (const item of ids.slice(Math.min(from, to), Math.max(from, to) + 1)) next.add(item)
          return next
        })
        return
      }
    }
    anchor.current = id
    setPicked((current) => {
      const next = new Set(current)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  const toggleAll = () => {
    const ids = listed.map((draft) => draft.id)
    setPicked((current) => (ids.length > 0 && ids.every((id) => current.has(id)) ? new Set() : new Set(ids)))
  }

  const deletePicked = async () => {
    const ids = [...picked]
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
      leavePicking()
      return
    }
    // Whatever could not be deleted (queued for sending, already gone elsewhere) stays picked.
    setPicked(new Set(failed))
    toast.error(t('composer:list.deleteDraftsFailed', { count: failed.length }), {
      description: clientFailureCode(cause) === 'draftLocked' ? t('composer:detail.lockedDelete') : errorText(cause),
    })
  }

  if (error) return <EmptyShell title={t('composer:list.drafts')} scopeAccount={scopeAccount} scopeName={scopeName}><Empty><EmptyHeader><EmptyTitle>{t('composer:list.draftsFailed')}</EmptyTitle><EmptyDescription className="select-text">{error}</EmptyDescription></EmptyHeader></Empty></EmptyShell>
  if (loading && !drafts) return <div className="min-h-0 flex-1" />
  if (!drafts || drafts.length === 0) {
    return (
      <EmptyShell title={t('composer:list.drafts')} scopeAccount={scopeAccount} scopeName={scopeName}>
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
  const allPicked = drafts.length > 0 && drafts.every((draft) => picked.has(draft.id))
  return (
    <>
      <ListShell
        title={t('composer:list.drafts')}
        scopeAccount={scopeAccount}
        scopeName={scopeName}
        label={t('composer:list.draftsLabel')}
        listDensity={listDensity}
        header={picking ? (
          <DraftSelectionHeader
            count={picked.size}
            allPicked={allPicked}
            busy={deleting}
            onToggleAll={toggleAll}
            onDelete={() => setConfirming(true)}
            onDone={leavePicking}
          />
        ) : undefined}
        trailing={(
          <Button variant="ghost" size="sm" onClick={() => { anchor.current = null; setPicking(true) }}>{t('mail:select')}</Button>
        )}
      >
        {drafts.map((draft, index) => {
          const to = draft.to.map((item) => item.name || item.address).join('、')
          const account = accountFor(accounts, draft.accountId)
          const barTitle = account ? `${account.displayName} <${account.emailAddress}>` : undefined
          const showDivider = listDividers && index < drafts.length - 1
          const dividerHidden = showDivider && (draft.id === selectedId || drafts[index + 1]?.id === selectedId)
          const pickedHere = picked.has(draft.id)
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
              onSelect={(event) => { if (picking) toggleDraft(draft.id, event.shiftKey); else onSelect(draft.id) }}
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
      <AlertDialog open={confirming} onOpenChange={(open) => { if (!deleting) setConfirming(open) }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('composer:list.deleteDraftsTitle', { count: picked.size })}</AlertDialogTitle>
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
  selectedId: string | null
  listDensity?: ListDensity
  listDividers?: boolean
  mailboxLabel?: MailboxLabel
  onSelect: (id: string) => void
}

const STATE_TONE: Record<string, string> = {
  failed: 'text-destructive',
  unknown: 'text-amber-600 dark:text-amber-400',
}

export function OutboxList({ items, loading, error, accounts, scopeAccount, scopeName, selectedId, listDensity = 'default', listDividers = false, mailboxLabel = 'name', onSelect }: OutboxListProps) {
  useTranslation(['composer', 'mail'])
  const minuteNow = useMinuteClock()
  const now = new Date(minuteNow)
  if (error) return <EmptyShell title={t('composer:list.outbox')} scopeAccount={scopeAccount} scopeName={scopeName}><Empty><EmptyHeader><EmptyTitle>{t('composer:list.outboxFailed')}</EmptyTitle><EmptyDescription className="select-text">{error}</EmptyDescription></EmptyHeader></Empty></EmptyShell>
  if (loading && !items) return <div className="min-h-0 flex-1" />
  if (!items || items.length === 0) {
    return (
      <EmptyShell title={t('composer:list.outbox')} scopeAccount={scopeAccount} scopeName={scopeName}>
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
    <ListShell title={t('composer:list.outbox')} scopeAccount={scopeAccount} scopeName={scopeName} label={t('composer:list.outboxLabel')} listDensity={listDensity}>
      {items.map((item, index) => {
        const account = accountFor(accounts, item.accountId)
        const barTitle = account ? `${account.displayName} <${account.emailAddress}>` : undefined
        const showDivider = listDividers && index < items.length - 1
        const dividerHidden = showDivider && (item.id === selectedId || items[index + 1]?.id === selectedId)
        const held = heldReason(item)
        const isScheduled = item.state === 'queued' && item.scheduledAt !== null && item.nextAttemptAt === null && !held
        return (
          <Row key={item.id} selected={item.id === selectedId} listDensity={listDensity} showDivider={showDivider} dividerHidden={dividerHidden} barColor={mailboxLabel === 'bar' ? account?.color : null} barTitle={barTitle} onSelect={() => onSelect(item.id)}>
            <div className="flex w-full items-center gap-2">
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
  )
}
