import { useEffect, useId, useMemo, useRef, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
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
  Edit02Icon,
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
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { CategoryDialog, type CategoryDialogSubmitValues } from '@/features/mail/category-dialog'
import {
  CATEGORY_STARTER_PRESETS,
  categoryDisplayName,
  categoryIconElement,
  hasAutoRuleContent,
  nextCategoryColor,
} from '@/features/mail/category-utils'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import type { MailCategory, MailCategoryDef } from '@/generated/accounts'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { t } from '@/i18n'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import type { ContactsTab } from './contacts-pane'
import type { SettingsSection } from './settings-dialog'
import { SettingsGroup, SettingsLoadError, SettingsPage } from './settings-layout'

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

/** Settings → Mail → Categories: manage built-in and custom inbox categories, order, folding, and auto-rules. */
export function CategoriesPane({
  client,
  onNavigate,
}: {
  client: MailxClient
  onNavigate?: (section: SettingsSection, options?: { contactsTab?: ContactsTab }) => void
}) {
  useTranslation(['settings', 'mail'])
  const mailCategories = useMailCategories(client)
  const accountsQuery = useQuery({
    queryKey: ['accounts'],
    queryFn: () => client.listAccounts(),
  })
  const [creating, setCreating] = useState(false)
  const [editing, setEditing] = useState<MailCategoryDef | null>(null)
  const [removing, setRemoving] = useState<MailCategoryDef | null>(null)
  const [deleting, setDeleting] = useState(false)

  if (mailCategories.isPending) {
    return (
      <Delayed>
        <div className="flex justify-center p-10">
          <Spinner className="size-5 text-muted-foreground" />
        </div>
      </Delayed>
    )
  }
  if (mailCategories.isError) {
    return (
      <SettingsLoadError
        message={t('settings:categoriesReadFailed')}
        error={mailCategories.error}
        onRetry={() => void mailCategories.refetch()}
        disabled={mailCategories.busy}
      />
    )
  }

  const accounts = accountsQuery.data ?? []
  const { categories } = mailCategories
  const personal = categories.find((c) => c.id === 'personal') ?? null
  const reorderable = categories.filter((c) => c.id !== 'personal')
  const customCategories = categories.filter((c) => !c.isBuiltin)
  const existingNames = new Set(categories.map((c) => categoryDisplayName(c).toLowerCase()))
  const availableStarters = CATEGORY_STARTER_PRESETS.filter(
    (preset) => !existingNames.has(preset.name.toLowerCase()),
  )

  const handleReorder = (nextIds: MailCategory[]) => {
    void mailCategories.reorderCategories(['personal', ...nextIds]).catch(() => undefined)
  }

  const handleQuickStarter = (preset: (typeof CATEGORY_STARTER_PRESETS)[number]) => {
    void mailCategories.createCategory({
      name: preset.name,
      icon: preset.icon,
      color: preset.color,
      foldInFocused: true,
      muteNotifications: false,
    }).catch(() => undefined)
  }

  const handleCreate = async (values: CategoryDialogSubmitValues) => {
    await mailCategories.createCategory({
      name: values.name,
      icon: values.icon,
      color: values.color,
      foldInFocused: values.foldInFocused,
      muteNotifications: values.muteNotifications,
      ...(values.autoRule ? { autoRule: values.autoRule } : {}),
      applyToExisting: values.applyToExisting,
    })
  }

  const handleEdit = async (target: MailCategoryDef, values: CategoryDialogSubmitValues) => {
    await mailCategories.updateCategory({
      id: target.id,
      name: values.name,
      icon: values.icon,
      color: values.color,
      ...(target.id !== 'personal'
        ? {
            foldInFocused: values.foldInFocused,
            muteNotifications: values.muteNotifications,
            autoRule: values.autoRule,
            applyToExisting: values.applyToExisting,
          }
        : {}),
    })
  }

  return (
    <SettingsPage>
      <SettingsGroup
        title={t('settings:categoriesGroupTitle')}
        description={t('settings:categoriesDescription')}
        anchor="categories.list"
      >
        <div className="flex flex-col gap-3 py-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-xs text-muted-foreground">{t('settings:categoriesOrderHint')}</p>
            <Button variant="outline" size="sm" disabled={mailCategories.busy} onClick={() => setCreating(true)}>
              <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
              {t('mail:categoryCreateTitle')}
            </Button>
          </div>

          {personal && (
            <div data-settings-anchor={`category:${personal.id}`} className="flex items-center gap-2 rounded-lg bg-muted/40 px-2.5 py-2">
              <span
                className="flex size-7 shrink-0 items-center justify-center rounded-lg"
                style={{ backgroundColor: `${personal.color}18`, color: personal.color }}
              >
                <HugeiconsIcon icon={categoryIconElement(personal.icon)} className="size-4" strokeWidth={1.8} />
              </span>
              <div className="flex min-w-0 flex-1 flex-col">
                <div className="flex items-center gap-1.5">
                  <span className="truncate text-sm font-medium">{categoryDisplayName(personal)}</span>
                  <span className="rounded bg-foreground/7 px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
                    {t('settings:categoryPrimaryBadge')}
                  </span>
                </div>
                <span className="text-xs text-muted-foreground">{t('settings:categoryPrimaryHint')}</span>
              </div>
              <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                {t('mail:categoryInboxCount', { count: personal.inboxTotalCount })}
              </span>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={t('settings:categoriesEdit', { category: categoryDisplayName(personal) })}
                disabled={mailCategories.busy}
                onClick={() => setEditing(personal)}
              >
                <HugeiconsIcon icon={Edit02Icon} />
              </Button>
            </div>
          )}

          <SortableCategoryList
            categories={reorderable}
            busy={mailCategories.busy}
            onToggleEnabled={(cat, enabled) => {
              void mailCategories.updateCategory({ id: cat.id, enabled }).catch(() => undefined)
            }}
            onEdit={setEditing}
            onDelete={setRemoving}
            onReorder={handleReorder}
          />

          {customCategories.length === 0 && availableStarters.length > 0 && (
            <div className="flex flex-col gap-2 border-t border-border/50 pt-3">
              <span className="text-xs text-muted-foreground">{t('mail:categoryStarterHint')}</span>
              <div className="flex flex-wrap gap-2">
                {availableStarters.map((preset) => (
                  <button
                    key={preset.key}
                    type="button"
                    disabled={mailCategories.busy}
                    onClick={() => handleQuickStarter(preset)}
                    style={{ backgroundColor: `${preset.color}16`, color: preset.color }}
                    className="inline-flex cursor-pointer items-center gap-1.5 rounded-full px-2.5 py-1 text-xs font-medium outline-none transition-opacity hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
                  >
                    <HugeiconsIcon icon={Add01Icon} className="size-3.5" aria-hidden="true" />
                    <HugeiconsIcon icon={categoryIconElement(preset.icon)} className="size-3.5" strokeWidth={1.8} aria-hidden="true" />
                    <span>{preset.name}</span>
                  </button>
                ))}
              </div>
            </div>
          )}

          {onNavigate && (
            <div className="flex flex-wrap items-center gap-4 border-t border-border/50 pt-3 text-xs">
              <Button
                type="button"
                variant="link"
                size="sm"
                className="h-auto px-0 text-xs"
                onClick={() => onNavigate('receiving')}
              >
                {t('settings:categoriesOpenInboxViewLink')}
              </Button>
              <Button
                type="button"
                variant="link"
                size="sm"
                className="h-auto px-0 text-xs"
                onClick={() => onNavigate('contacts', { contactsTab: 'categories' })}
              >
                {t('settings:categoriesOpenSenderRulesLink')}
              </Button>
            </div>
          )}
        </div>
      </SettingsGroup>

      {creating && (
        <CategoryDialog
          open
          title={t('mail:categoryCreateTitle')}
          initialColor={nextCategoryColor(categories)}
          accounts={accounts}
          submitLabel={t('mail:categoryCreateSubmit')}
          onClose={() => setCreating(false)}
          onSubmit={handleCreate}
        />
      )}

      {editing && (
        <CategoryDialog
          open
          editing={editing}
          title={t('mail:categoryEditTitle')}
          accounts={accounts}
          submitLabel={t('mail:save')}
          onClose={() => setEditing(null)}
          onSubmit={(values) => handleEdit(editing, values)}
        />
      )}

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && !deleting && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t('mail:categoryDeleteTitle', { name: removing ? categoryDisplayName(removing) : '' })}
            </AlertDialogTitle>
            <AlertDialogDescription>{t('mail:categoryDeleteHint')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>{t('mail:cancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={deleting}
              onClick={() => {
                if (!removing) return
                setDeleting(true)
                void mailCategories.deleteCategory(removing.id)
                  .catch(() => undefined)
                  .finally(() => {
                    setDeleting(false)
                    setRemoving(null)
                  })
              }}
            >
              {t('mail:categoryDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}

function SortableCategoryList({
  categories,
  busy,
  onToggleEnabled,
  onEdit,
  onDelete,
  onReorder,
}: {
  categories: MailCategoryDef[]
  busy: boolean
  onToggleEnabled: (cat: MailCategoryDef, enabled: boolean) => void
  onEdit: (cat: MailCategoryDef) => void
  onDelete: (cat: MailCategoryDef) => void
  onReorder: (categoryIds: MailCategory[]) => void
}) {
  useTranslation(['settings', 'mail'])
  const reducedMotion = usePrefersReducedMotion()
  const ids = useMemo(() => categories.map((c) => c.id), [categories])
  const byId = useMemo(() => new Map(categories.map((c) => [c.id, c])), [categories])
  const startedWith = useRef<MailCategory[]>([])
  const [preview, setPreview] = useState<MailCategory[] | null>(null)
  const displayedIds = preview ?? ids
  const instructionsId = useId()
  const latestRef = useRef({ ids, byId })
  useEffect(() => { latestRef.current = { ids, byId } }, [ids, byId])

  const nameOf = (id: string) => {
    const found = latestRef.current.byId.get(id)
    return found ? categoryDisplayName(found) : id
  }
  const accessibility = useMemo<NonNullable<ConstructorParameters<typeof Accessibility>[1]>>(() => ({
    screenReaderInstructions: { draggable: t('settings:categoriesReorderInstructions') },
    announcements: {
      dragstart: ({ operation: { source } }) => source ? t('settings:categoriesReorderStarted', {
        category: nameOf(String(source.id)), position: isSortable(source) ? source.initialIndex + 1 : 1, count: latestRef.current.ids.length,
      }) : undefined,
      dragover: ({ operation: { source } }) => source && isSortable(source) ? t('settings:categoriesReorderMoved', {
        category: nameOf(String(source.id)), position: source.index + 1, count: latestRef.current.ids.length,
      }) : undefined,
      dragend: ({ operation: { source }, canceled }) => source ? t(canceled ? 'settings:categoriesReorderCanceled' : 'settings:categoriesReorderFinished', {
        category: nameOf(String(source.id)), position: isSortable(source) ? source.index + 1 : 1, count: latestRef.current.ids.length,
      }) : undefined,
    },
  }), [])

  const moveBy = (id: MailCategory, offset: number) => {
    const from = ids.indexOf(id)
    const to = from + offset
    if (from < 0 || to < 0 || to >= ids.length) return
    const next = [...ids]
    next.splice(to, 0, next.splice(from, 1)[0])
    onReorder(next)
  }

  return (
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
        const next = preview ?? ids
        if (next.some((id, index) => id !== ids[index])) onReorder(next)
        setPreview(null)
      }}
    >
      <span id={instructionsId} className="sr-only">{t('settings:categoriesReorderInstructions')}</span>
      <ul className="flex flex-col gap-0.5">
        {displayedIds.map((id, index) => {
          const cat = byId.get(id)
          if (!cat) return null
          return (
            <SortableCategoryRow
              key={cat.id}
              category={cat}
              index={index}
              count={displayedIds.length}
              busy={busy}
              instructionsId={instructionsId}
              reducedMotion={reducedMotion}
              onToggleEnabled={onToggleEnabled}
              onEdit={onEdit}
              onDelete={onDelete}
              onMove={moveBy}
            />
          )
        })}
      </ul>
    </DragDropProvider>
  )
}

function SortableCategoryRow({
  category,
  index,
  count,
  busy,
  instructionsId,
  reducedMotion,
  onToggleEnabled,
  onEdit,
  onDelete,
  onMove,
}: {
  category: MailCategoryDef
  index: number
  count: number
  busy: boolean
  instructionsId: string
  reducedMotion: boolean
  onToggleEnabled: (cat: MailCategoryDef, enabled: boolean) => void
  onEdit: (cat: MailCategoryDef) => void
  onDelete: (cat: MailCategoryDef) => void
  onMove: (id: MailCategory, offset: number) => void
}) {
  const { ref, handleRef, isDragging } = useSortable({
    id: category.id,
    index,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  const label = categoryDisplayName(category)
  const Icon = categoryIconElement(category.icon)
  const hasAuto = hasAutoRuleContent(category.autoRule)

  return (
    <li
      ref={ref}
      data-dragging={isDragging}
      data-settings-anchor={`category:${category.id}`}
      className={cn(
        'flex items-center gap-1.5 rounded-lg bg-transparent px-1 py-1.5 data-[dragging=true]:z-10 data-[dragging=true]:bg-(--settings-card) data-[dragging=true]:shadow-md data-[dragging=true]:ring-1 data-[dragging=true]:ring-foreground/10',
        !category.enabled && 'opacity-60',
      )}
    >
      <button
        ref={handleRef}
        type="button"
        disabled={busy}
        aria-describedby={instructionsId}
        aria-label={t('settings:categoriesReorderItem', { category: label })}
        aria-roledescription={t('settings:nowReorderRoleDescription')}
        className="flex size-7 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 active:cursor-grabbing disabled:opacity-40"
      >
        <HugeiconsIcon icon={DragDropVerticalIcon} className="size-4" aria-hidden />
      </button>
      <span
        className="flex size-7 shrink-0 items-center justify-center rounded-lg"
        style={{ backgroundColor: `${category.color}18`, color: category.color }}
      >
        <HugeiconsIcon icon={Icon} className="size-4" strokeWidth={1.8} />
      </span>
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="truncate text-sm font-medium">{label}</span>
          {category.isBuiltin && (
            <span className="rounded bg-foreground/7 px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
              {t('settings:categoryBuiltinBadge')}
            </span>
          )}
          {!category.foldInFocused && (
            <span className="rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium text-primary">
              {t('settings:categoryMainListBadge')}
            </span>
          )}
          {category.muteNotifications && (
            <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
              {t('settings:categoryMutedBadge')}
            </span>
          )}
          {hasAuto && (
            <span className="rounded bg-emerald-500/12 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:text-emerald-400">
              {t('settings:categoryAutoRuleBadge')}
            </span>
          )}
        </div>
      </div>
      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
        {t('mail:categoryInboxCount', { count: category.inboxTotalCount })}
      </span>
      <Switch
        size="sm"
        checked={category.enabled}
        disabled={busy}
        aria-label={t('settings:categoriesToggleEnabled', { category: label })}
        onCheckedChange={(checked) => onToggleEnabled(category, checked)}
      />
      <div className="flex shrink-0 items-center gap-0.5">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:categoriesMoveUp', { category: label })}
          disabled={busy || index === 0}
          onClick={() => onMove(category.id, -1)}
        >
          <HugeiconsIcon icon={ArrowUp01Icon} />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:categoriesMoveDown', { category: label })}
          disabled={busy || index === count - 1}
          onClick={() => onMove(category.id, 1)}
        >
          <HugeiconsIcon icon={ArrowDown01Icon} />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:categoriesEdit', { category: label })}
          disabled={busy}
          onClick={() => onEdit(category)}
        >
          <HugeiconsIcon icon={Edit02Icon} />
        </Button>
        {!category.isBuiltin && (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t('settings:categoriesDelete', { category: label })}
            disabled={busy}
            className="text-destructive hover:text-destructive"
            onClick={() => onDelete(category)}
          >
            <HugeiconsIcon icon={Delete02Icon} />
          </Button>
        )}
      </div>
    </li>
  )
}
