import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { DragDropProvider } from '@dnd-kit/react'
import { isSortable, useSortable } from '@dnd-kit/react/sortable'
import { Accessibility } from '@dnd-kit/dom'
import { OptimisticSortingPlugin } from '@dnd-kit/dom/sortable'
import { move } from '@dnd-kit/helpers'
import { HugeiconsIcon } from '@hugeicons/react'
import { DragDropVerticalIcon } from '@hugeicons/core-free-icons'
import { SidebarMenu, SidebarMenuButton, SidebarMenuItem } from '@/components/ui/sidebar'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import type { Account, AccountSyncState } from '@/generated/accounts'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { AccountAvatar } from './account-avatar'
import { AccountBar } from './account-mark'
import { accountProblem, type AccountProblem } from './account-status'
import { providerOf } from './providers'

type Props = {
  accounts: Account[]
  activeId: string | null
  /** Latest sync state by account id, to mark accounts that have a problem. */
  syncStates: Record<string, AccountSyncState>
  disabled: boolean
  reorderDisabled: boolean
  onSelect: (id: string) => void
  onReorder: (ids: string[]) => Promise<unknown>
}

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

/** The library handles pointer/keyboard input, sorting feedback and scrolling. */
export function SortableAccountList({ accounts, activeId, syncStates, disabled, reorderDisabled, onSelect, onReorder }: Props) {
  useTranslation()
  const reducedMotion = usePrefersReducedMotion()
  const startedWith = useRef<string[]>([])
  const [preview, setPreview] = useState<Account[] | null>(null)
  const displayed = preview ?? accounts
  const instructionsId = useId()
  const latestAccounts = useRef(accounts)
  useEffect(() => { latestAccounts.current = accounts }, [accounts])
  const ids = accounts.map((account) => account.id)
  const accessibility = useMemo<NonNullable<ConstructorParameters<typeof Accessibility>[1]>>(() => ({
    screenReaderInstructions: { draggable: t('accounts:reorderInstructions') },
    announcements: {
      dragstart: ({ operation: { source } }) => source ? t('accounts:reorderStarted', {
        name: latestAccounts.current.find((account) => account.id === source.id)?.displayName ?? '',
        position: isSortable(source) ? source.initialIndex + 1 : 1, count: latestAccounts.current.length,
      }) : undefined,
      dragover: ({ operation: { source } }) => source && isSortable(source) ? t('accounts:reorderMoved', {
        name: latestAccounts.current.find((account) => account.id === source.id)?.displayName ?? '',
        position: source.index + 1, count: latestAccounts.current.length,
      }) : undefined,
      dragend: ({ operation: { source }, canceled }) => source ? t(canceled ? 'accounts:reorderCanceled' : 'accounts:reorderFinished', {
        name: latestAccounts.current.find((account) => account.id === source.id)?.displayName ?? '',
        position: isSortable(source) ? source.index + 1 : 1, count: latestAccounts.current.length,
      }) : undefined,
    },
  }), [])

  return (
    <DragDropProvider
      plugins={(defaults) => defaults.map((plugin) => plugin === Accessibility ? {
        plugin: Accessibility,
        options: accessibility,
      } : plugin)}
      onDragStart={() => { startedWith.current = ids }}
      onDragOver={(event) => setPreview((current) => move(current ?? accounts, event))}
      onDragEnd={(event) => {
        // An account removal or another window's reorder invalidates the drag's
        // indices. Keep that newer list and let the user start again.
        if (event.canceled || startedWith.current.some((id, index) => id !== ids[index]) || startedWith.current.length !== ids.length) {
          setPreview(null)
          return
        }
        const next = (preview ?? accounts).map((account) => account.id)
        if (next.some((id, index) => id !== ids[index])) {
          // Retain the preview until the optimistic settings write settles.
          // A rejection then restores the latest committed order in one render.
          void onReorder(next).then(() => setPreview(null), () => setPreview(null))
        } else setPreview(null)
      }}
    >
      <span id={instructionsId} className="sr-only">{t('accounts:reorderInstructions')}</span>
      <SidebarMenu className="flex-row overflow-x-auto md:flex-col md:overflow-visible" aria-label={t('accounts:emailAccountList')}>
        {displayed.map((account, index) => (
          <SortableAccountRow key={account.id} account={account} index={index} active={account.id === activeId} problem={accountProblem(account, syncStates[account.id])}
            disabled={disabled} reorderDisabled={reorderDisabled || accounts.length < 2} instructionsId={instructionsId} reducedMotion={reducedMotion} onSelect={onSelect} />
        ))}
      </SidebarMenu>
    </DragDropProvider>
  )
}

function SortableAccountRow({ account, index, active, problem, disabled, reorderDisabled, instructionsId, reducedMotion, onSelect }: {
  account: Account; index: number; active: boolean; problem: AccountProblem | null; disabled: boolean; reorderDisabled: boolean; instructionsId: string; reducedMotion: boolean; onSelect: (id: string) => void
}) {
  const { ref, handleRef, isDragging } = useSortable({
    id: account.id, index, disabled: reorderDisabled, transition: reducedMotion ? null : undefined,
    // React owns the preview order so an immediate storage failure can always
    // restore it, including when React batches the settings cache updates.
    plugins: controlledSorting,
  })
  return (
    <SidebarMenuItem ref={ref} className="group/account flex shrink-0 items-center gap-1 rounded-lg bg-sidebar data-[dragging=true]:z-10 data-[dragging=true]:shadow-md" data-dragging={isDragging}>
      <span aria-hidden className="flex w-1 shrink-0 items-center justify-center">
        <AccountBar color={account.color} className="h-5 w-[3px]" />
      </span>
      <SidebarMenuButton type="button" size="lg" disabled={disabled} isActive={active} title={`${account.emailAddress} · ${providerOf(account.providerId).name}`} onClick={() => onSelect(account.id)} className="rounded-lg">
        <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} showColorRing={false} className="size-5 text-[10px]" />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5 leading-tight">
          <span className="truncate">{account.displayName}</span>
          <span className="truncate font-normal opacity-70">{account.emailAddress}</span>
        </span>
        {/* The same small "!" as the sidebar's 账号 entry: red when stopped, amber while it retries. On the
            selected row it takes the row's text colour, like sidebar badges; the header shows the status in colour. */}
        {problem && <span role="img" aria-label={t(problem === 'stopped' ? 'accounts:syncStopped' : 'accounts:syncRetryingShort')}
          className={cn('flex min-w-5 shrink-0 items-center justify-center text-xs font-medium tabular-nums select-none', problem === 'stopped' ? 'text-destructive' : 'text-amber-600 dark:text-amber-400', 'group-data-active/menu-button:text-current')}>!</span>}
      </SidebarMenuButton>
      <button ref={handleRef} type="button" disabled={disabled} aria-disabled={reorderDisabled} aria-describedby={instructionsId}
        aria-label={t('accounts:reorderAccount', { name: account.displayName })} aria-roledescription={t('accounts:reorderRoleDescription')}
        className="flex h-8 w-5 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground opacity-0 outline-none transition-opacity group-hover/account:opacity-100 group-data-[dragging=true]/account:opacity-100 hover:bg-sidebar-accent focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-sidebar-ring active:cursor-grabbing aria-disabled:cursor-default aria-disabled:opacity-0 disabled:cursor-default disabled:opacity-0">
        <HugeiconsIcon icon={DragDropVerticalIcon} className="size-3.5" aria-hidden />
      </button>
    </SidebarMenuItem>
  )
}
