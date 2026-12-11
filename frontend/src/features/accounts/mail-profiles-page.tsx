import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { DragDropProvider } from '@dnd-kit/react'
import { isSortable, useSortable } from '@dnd-kit/react/sortable'
import { Accessibility } from '@dnd-kit/dom'
import { OptimisticSortingPlugin } from '@dnd-kit/dom/sortable'
import { move } from '@dnd-kit/helpers'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowDown01Icon,
  ArrowUp01Icon,
  Delete02Icon,
  DragDropVerticalIcon,
  Layers01Icon,
  PencilEdit02Icon,
} from '@hugeicons/core-free-icons'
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
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { toast } from '@/components/ui/toast'
import { profileShortcutPrefix } from '@/features/mail/profile-shortcuts'
import { SETTINGS_CARD_CLASS, SettingsGroup, SettingsPage } from '@/features/settings/settings-layout'
import type { Account, MailProfile } from '@/generated/accounts'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { cn } from '@/lib/utils'

export type MailProfilesManager = {
  items: readonly MailProfile[]
  shortcutSlots?: readonly (string | null)[]
  busy: boolean
  onNew: () => void
  onEdit: (id: string) => void
  onReorder: (items: MailProfile[]) => Promise<unknown>
  onDelete?: (id: string) => Promise<void>
  onToggleAccount?: (profileId: string, accountId: string, member: boolean) => Promise<void>
}

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

export function MailProfilesPage({ accounts, manager }: { accounts: readonly Account[]; manager: MailProfilesManager }) {
  const { t } = useTranslation('profiles')
  const { items, shortcutSlots, busy, onDelete } = manager
  const [removing, setRemoving] = useState<MailProfile | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [announcement, setAnnouncement] = useState('')
  const moveButton = useRef<HTMLButtonElement | null>(null)
  // Moving a keyed row can detach the focused button. Keep the keyboard on the same profile.
  useLayoutEffect(() => {
    if (moveButton.current?.isConnected && document.activeElement === document.body) moveButton.current.focus()
    moveButton.current = null
  }, [items])

  const commitOrder = async (next: MailProfile[], movedItem?: MailProfile, destination?: number) => {
    try {
      await manager.onReorder(next)
      if (movedItem && destination !== undefined) {
        setAnnouncement(t('position', { name: movedItem.name, position: destination + 1, count: next.length }))
      }
    } catch (cause) {
      toast.error(t('reorderFailed'), { description: errorText(cause) })
    }
  }

  const moveBy = (index: number, offset: -1 | 1, button?: HTMLButtonElement) => {
    const destination = index + offset
    if (busy || destination < 0 || destination >= items.length) return
    const next = [...items]
    const item = items[index]
    next.splice(index, 1)
    next.splice(destination, 0, item)
    if (button) moveButton.current = button
    void commitOrder(next, item, destination)
  }

  const names = new Set<string>()
  const ambiguous = new Set<string>()
  for (const { displayName } of accounts) {
    if (names.has(displayName)) ambiguous.add(displayName)
    names.add(displayName)
  }

  return (
    <SettingsPage>
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <h2 className="text-lg font-semibold tracking-tight">{t('title')}</h2>
          <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{t('pageDescription')}</p>
        </div>
        {items.length > 0 && (
          <Button type="button" variant="outline" size="sm" disabled={busy || !accounts.length} onClick={manager.onNew}>
            <HugeiconsIcon icon={Add01Icon} aria-hidden />{t('newProfile')}
          </Button>
        )}
      </div>

      {items.length ? (
        <SettingsGroup title={t('title')} description={items.length > 1 ? t('orderHint') : undefined}>
          <SortableProfileList
            items={items}
            accounts={accounts}
            ambiguous={ambiguous}
            shortcutSlots={shortcutSlots}
            busy={busy}
            onEdit={manager.onEdit}
            onDelete={onDelete ? (profile) => setRemoving(profile) : undefined}
            onMove={moveBy}
            onCommitOrder={(next) => { void commitOrder(next) }}
          />
        </SettingsGroup>
      ) : (
        <Empty className={SETTINGS_CARD_CLASS}>
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <HugeiconsIcon icon={Layers01Icon} />
            </EmptyMedia>
            <EmptyTitle>{t('title')}</EmptyTitle>
            <EmptyDescription>{t('emptyList')}</EmptyDescription>
          </EmptyHeader>
          <EmptyContent>
            <Button type="button" variant="outline" size="sm" disabled={busy || !accounts.length} onClick={manager.onNew}>
              <HugeiconsIcon icon={Add01Icon} aria-hidden />{t('newProfile')}
            </Button>
          </EmptyContent>
        </Empty>
      )}

      <span role="status" className="sr-only">{announcement}</span>

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && !deleting && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('deleteTitle', { name: removing?.name ?? '' })}</AlertDialogTitle>
            <AlertDialogDescription>{t('deleteDescription')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>{t('cancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={deleting}
              onClick={() => {
                if (!removing || !onDelete) return
                setDeleting(true)
                void onDelete(removing.id)
                  .then(() => { setRemoving(null) })
                  .catch((cause) => { toast.error(t('deleteFailed'), { description: errorText(cause) }) })
                  .finally(() => { setDeleting(false) })
              }}
            >
              {t('delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}

function SortableProfileList({
  items,
  accounts,
  ambiguous,
  shortcutSlots,
  busy,
  onEdit,
  onDelete,
  onMove,
  onCommitOrder,
}: {
  items: readonly MailProfile[]
  accounts: readonly Account[]
  ambiguous: ReadonlySet<string>
  shortcutSlots?: readonly (string | null)[]
  busy: boolean
  onEdit: (id: string) => void
  onDelete?: (profile: MailProfile) => void
  onMove: (index: number, offset: -1 | 1, button?: HTMLButtonElement) => void
  onCommitOrder: (next: MailProfile[]) => void
}) {
  useTranslation('profiles')
  const reducedMotion = usePrefersReducedMotion()
  const ids = useMemo(() => items.map((item) => item.id), [items])
  const byId = useMemo(() => new Map(items.map((item) => [item.id, item])), [items])
  const startedWith = useRef<string[]>([])
  const [preview, setPreview] = useState<string[] | null>(null)
  const displayedIds = preview ?? ids
  const instructionsId = useId()
  const latestRef = useRef({ ids, byId })
  useEffect(() => { latestRef.current = { ids, byId } }, [ids, byId])

  const nameOf = (id: string) => latestRef.current.byId.get(id)?.name ?? id
  const accessibility = useMemo<NonNullable<ConstructorParameters<typeof Accessibility>[1]>>(() => ({
    screenReaderInstructions: { draggable: t('profiles:reorderInstructions') },
    announcements: {
      dragstart: ({ operation: { source } }) => source ? t('profiles:reorderStarted', {
        name: nameOf(String(source.id)), position: isSortable(source) ? source.initialIndex + 1 : 1, count: latestRef.current.ids.length,
      }) : undefined,
      dragover: ({ operation: { source } }) => source && isSortable(source) ? t('profiles:position', {
        name: nameOf(String(source.id)), position: source.index + 1, count: latestRef.current.ids.length,
      }) : undefined,
      dragend: ({ operation: { source }, canceled }) => source ? t(canceled ? 'profiles:reorderCanceled' : 'profiles:position', {
        name: nameOf(String(source.id)), position: isSortable(source) ? source.index + 1 : 1, count: latestRef.current.ids.length,
      }) : undefined,
    },
  }), [])

  return (
    <div className="-mx-2.5 py-1.5!">
      <DragDropProvider
        plugins={(defaults) => defaults.map((plugin) => plugin === Accessibility ? {
          plugin: Accessibility,
          options: accessibility,
        } : plugin)}
        onDragStart={() => { startedWith.current = ids }}
        onDragOver={(event) => setPreview((current) => move(current ?? ids, event))}
        onDragEnd={(event) => {
          if (event.canceled || startedWith.current.length !== ids.length || startedWith.current.some((id, index) => id !== ids[index])) {
            setPreview(null)
            return
          }
          const nextIds = preview ?? ids
          if (nextIds.some((id, index) => id !== ids[index])) {
            const nextItems = nextIds.map((id) => byId.get(id)).filter((item): item is MailProfile => Boolean(item))
            if (nextItems.length === items.length) onCommitOrder(nextItems)
          }
          setPreview(null)
        }}
      >
        <span id={instructionsId} className="sr-only">{t('profiles:reorderInstructions')}</span>
        <ul aria-label={t('profiles:title')} className="flex flex-col gap-0.5">
          {displayedIds.map((id, index) => {
            const profile = byId.get(id)
            if (!profile) return null
            return (
              <SortableProfileRow
                key={profile.id}
                profile={profile}
                index={index}
                count={displayedIds.length}
                accounts={accounts}
                ambiguous={ambiguous}
                shortcutSlots={shortcutSlots}
                busy={busy}
                instructionsId={instructionsId}
                reducedMotion={reducedMotion}
                onEdit={onEdit}
                onDelete={onDelete}
                onMove={onMove}
              />
            )
          })}
        </ul>
      </DragDropProvider>
    </div>
  )
}

function SortableProfileRow({
  profile,
  index,
  count,
  accounts,
  ambiguous,
  shortcutSlots,
  busy,
  instructionsId,
  reducedMotion,
  onEdit,
  onDelete,
  onMove,
}: {
  profile: MailProfile
  index: number
  count: number
  accounts: readonly Account[]
  ambiguous: ReadonlySet<string>
  shortcutSlots?: readonly (string | null)[]
  busy: boolean
  instructionsId: string
  reducedMotion: boolean
  onEdit: (id: string) => void
  onDelete?: (profile: MailProfile) => void
  onMove: (index: number, offset: -1 | 1, button?: HTMLButtonElement) => void
}) {
  const { t } = useTranslation('profiles')
  const { ref, handleRef, isDragging } = useSortable({
    id: profile.id,
    index,
    disabled: busy || count < 2,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  const members = accounts.filter(({ id }) => profile.accountIds.includes(id))
  const membership = members.map(({ displayName, emailAddress }) => ambiguous.has(displayName) ? emailAddress || displayName : displayName).join(' · ') || t('noAccounts')
  const slot = (shortcutSlots?.indexOf(profile.id) ?? -1) + 1
  const detailId = `profile-summary-${profile.id}`

  return (
    <li
      ref={ref}
      data-dragging={isDragging}
      className={cn(
        'relative flex items-center gap-1 rounded-lg px-1 py-1 after:absolute after:inset-x-2.5 after:bottom-0 after:h-px after:bg-(--settings-divider) last:after:hidden',
        'data-[dragging=true]:z-10 data-[dragging=true]:bg-(--settings-card) data-[dragging=true]:shadow-md data-[dragging=true]:ring-1 data-[dragging=true]:ring-foreground/10 data-[dragging=true]:after:hidden',
      )}
    >
      <button
        ref={handleRef}
        type="button"
        disabled={busy || count < 2}
        aria-describedby={instructionsId}
        aria-label={t('reorderItem', { name: profile.name })}
        aria-roledescription={t('reorderRoleDescription')}
        className="flex size-7 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 active:cursor-grabbing disabled:cursor-default disabled:opacity-35"
      >
        <HugeiconsIcon icon={DragDropVerticalIcon} className="size-4" aria-hidden />
      </button>
      <button
        type="button"
        aria-label={t('editProfile', { name: profile.name })}
        aria-describedby={detailId}
        aria-disabled={busy}
        onClick={() => { if (!busy) onEdit(profile.id) }}
        className="flex min-w-0 flex-1 items-center gap-2.5 rounded-lg px-1.5 py-1.5 text-left outline-none hover:bg-foreground/[0.035] focus-visible:bg-foreground/[0.035] focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span aria-hidden className="h-6 w-1 shrink-0 rounded-full" style={{ backgroundColor: profile.color }} />
        <span className="min-w-0 flex-1">
          <span className="block text-sm leading-5 font-medium wrap-anywhere">{profile.name}</span>
          <span id={detailId} className="block text-xs leading-4 text-muted-foreground wrap-anywhere">
            {membership}{shortcutSlots && <span className="sr-only">{' · '}{t('shortcut')} · {slot ? profileShortcutPrefix() + slot : t('noShortcut')}</span>}
          </span>
        </span>
        {slot > 0 && (
          <kbd aria-hidden className="rounded border border-(--settings-divider) px-1.5 py-0.5 font-sans text-xs leading-none whitespace-nowrap text-muted-foreground tabular-nums">
            {profileShortcutPrefix()}{slot}
          </kbd>
        )}
        <HugeiconsIcon icon={PencilEdit02Icon} aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
      </button>
      <div className="flex shrink-0 items-center gap-0.5">
        {count > 1 && ([-1, 1] as const).map((offset) => (
          <Button
            key={offset}
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t(offset === -1 ? 'moveUp' : 'moveDown', { name: profile.name })}
            aria-disabled={busy || (offset === -1 ? index === 0 : index === count - 1)}
            className="aria-disabled:opacity-35"
            onClick={(event) => onMove(index, offset, event.currentTarget)}
          >
            <HugeiconsIcon icon={offset === -1 ? ArrowUp01Icon : ArrowDown01Icon} aria-hidden />
          </Button>
        ))}
        {onDelete && (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t('deleteProfile', { name: profile.name })}
            disabled={busy}
            className="text-destructive hover:text-destructive"
            onClick={() => onDelete(profile)}
          >
            <HugeiconsIcon icon={Delete02Icon} aria-hidden />
          </Button>
        )}
      </div>
    </li>
  )
}
