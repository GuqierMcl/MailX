import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { HugeiconsIcon } from '@hugeicons/react'
import { File01Icon, MailUpload01Icon } from '@hugeicons/core-free-icons'
import type { Account, DraftSummary, ListDensity, OutboxItem } from '@/generated/accounts'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { ScrollArea } from '@/components/ui/scroll-area'
import { cn } from '@/lib/utils'
import { formatListTime } from '@/features/mail/format'
import { copyStatusText, recipientsPreview, STATE_LABELS } from './outbox-text'

const LIST_DENSITY_STYLES: Record<ListDensity, { listGap: string; row: string }> = {
  compact: { listGap: 'gap-0.5', row: 'gap-0.5 py-1.5' },
  default: { listGap: 'gap-1', row: 'gap-0.5 py-2' },
  comfortable: { listGap: 'gap-2', row: 'gap-1 py-3' },
}

type RowProps = { selected: boolean; listDensity: ListDensity; onSelect: () => void; children: React.ReactNode }

function Row({ selected, listDensity, onSelect, children }: RowProps) {
  return (
    <button
      type="button"
      role="listitem"
      data-density={listDensity}
      aria-current={selected ? 'true' : undefined}
      onClick={onSelect}
      className={cn(
        'flex w-full flex-col items-start rounded-lg px-3 text-left text-sm transition-colors hover:bg-foreground/5',
        LIST_DENSITY_STYLES[listDensity].row,
        selected && 'mail-selected',
      )}
    >
      {children}
    </button>
  )
}

function ListHeader({ title }: { title: string }) {
  return (
    <div className="flex h-12 shrink-0 items-center gap-2 px-3">
      <h1 className="truncate text-base font-semibold">{title}</h1>
    </div>
  )
}

/** The pane stays a full-height column so `Empty` (flex-1) can centre in what is left under the title. */
function EmptyShell({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div data-slot="list-empty" className="flex h-full min-h-0 flex-col">
      <ListHeader title={title} />
      {children}
    </div>
  )
}

function ListShell({ title, label, listDensity, children }: { title: string; label: string; listDensity: ListDensity; children: React.ReactNode }) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <ListHeader title={title} />
      <ScrollArea className="min-h-0 flex-1 [&_[data-slot=scroll-area-viewport]]:!overflow-x-hidden [&_[data-slot=scroll-area-viewport]>div]:!block">
        <div role="list" aria-label={label} className={cn('flex animate-in flex-col px-3 py-3 duration-150 fade-in-0', LIST_DENSITY_STYLES[listDensity].listGap)}>{children}</div>
      </ScrollArea>
    </div>
  )
}

const accountName = (accounts: Account[] | null, id: string) => accounts?.find((account) => account.id === id)?.displayName

type DraftListProps = {
  drafts: DraftSummary[] | undefined
  loading: boolean
  error: string | null
  accounts: Account[] | null
  selectedId: string | null
  listDensity?: ListDensity
  onSelect: (id: string) => void
}

export function DraftList({ drafts, loading, error, accounts, selectedId, listDensity = 'default', onSelect }: DraftListProps) {
  useTranslation('composer')
  if (error) return <EmptyShell title={t('composer:list.drafts')}><Empty><EmptyHeader><EmptyTitle>{t('composer:list.draftsFailed')}</EmptyTitle><EmptyDescription>{error}</EmptyDescription></EmptyHeader></Empty></EmptyShell>
  if (loading && !drafts) return <div className="min-h-0 flex-1" />
  if (!drafts || drafts.length === 0) {
    return (
      <EmptyShell title={t('composer:list.drafts')}>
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
    <ListShell title={t('composer:list.drafts')} label={t('composer:list.draftsLabel')} listDensity={listDensity}>
      {drafts.map((draft) => {
        const to = draft.to.map((item) => item.name || item.address).join('、')
        const account = accountName(accounts, draft.accountId)
        return (
          <Row key={draft.id} selected={draft.id === selectedId} listDensity={listDensity} onSelect={() => onSelect(draft.id)}>
            <div className="flex w-full items-center gap-2">
              <span className={cn('min-w-0 truncate', to ? 'font-semibold' : 'font-normal text-muted-foreground')}>{to || t('composer:list.noRecipients')}</span>
              {account && <span className="min-w-0 shrink truncate text-xs text-muted-foreground">| {account}</span>}
              {draft.origin === 'mcp' && <span className="shrink-0 text-xs text-muted-foreground">{t('composer:draft.createdViaMcp')}</span>}
              {draft.origin === 'ai' && <span className="shrink-0 text-xs text-muted-foreground">{t('composer:draft.createdViaAi')}</span>}
              <span className="ml-auto shrink-0 text-xs text-muted-foreground">{formatListTime(draft.updatedAt)}</span>
            </div>
            <span className="w-full truncate text-xs text-foreground/75">{draft.subject || t('composer:list.noSubject')}</span>
            {draft.preview && <span className="line-clamp-1 w-full text-xs text-muted-foreground">{draft.preview}</span>}
          </Row>
        )
      })}
    </ListShell>
  )
}

type OutboxListProps = {
  items: OutboxItem[] | undefined
  loading: boolean
  error: string | null
  accounts: Account[] | null
  selectedId: string | null
  listDensity?: ListDensity
  onSelect: (id: string) => void
}

const STATE_TONE: Record<string, string> = {
  failed: 'text-destructive',
  unknown: 'text-amber-600 dark:text-amber-400',
}

export function OutboxList({ items, loading, error, accounts, selectedId, listDensity = 'default', onSelect }: OutboxListProps) {
  useTranslation('composer')
  if (error) return <EmptyShell title={t('composer:list.outbox')}><Empty><EmptyHeader><EmptyTitle>{t('composer:list.outboxFailed')}</EmptyTitle><EmptyDescription>{error}</EmptyDescription></EmptyHeader></Empty></EmptyShell>
  if (loading && !items) return <div className="min-h-0 flex-1" />
  if (!items || items.length === 0) {
    return (
      <EmptyShell title={t('composer:list.outbox')}>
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
    <ListShell title={t('composer:list.outbox')} label={t('composer:list.outboxLabel')} listDensity={listDensity}>
      {items.map((item) => {
        const account = accountName(accounts, item.accountId)
        return (
          <Row key={item.id} selected={item.id === selectedId} listDensity={listDensity} onSelect={() => onSelect(item.id)}>
            <div className="flex w-full items-center gap-2">
              <span className="min-w-0 truncate font-semibold">{recipientsPreview(item) || t('composer:list.noRecipients')}</span>
              {account && <span className="min-w-0 shrink truncate text-xs text-muted-foreground">| {account}</span>}
              <span className={cn('ml-auto text-xs font-medium', item.state === 'accepted' ? 'min-w-0 truncate' : 'shrink-0', STATE_TONE[item.state] ?? 'text-muted-foreground')}>
                {STATE_LABELS[item.state]}{item.state === 'accepted' && ` · ${copyStatusText(item)}`}
              </span>
            </div>
            <span className="w-full truncate text-xs text-foreground/75">{item.subject || t('composer:list.noSubject')}</span>
          </Row>
        )
      })}
    </ListShell>
  )
}
