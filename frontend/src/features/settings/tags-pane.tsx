import { useEffect, useId, useMemo, useRef, useState } from 'react'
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
import { TagDot } from '@/features/mail/tag-badge'
import { nextTagColor, TAG_STARTER_PRESETS, tagColorStyle } from '@/features/mail/tag-utils'
import { TagDialog } from '@/features/mail/tag-dialog'
import { useMailTags } from '@/features/mail/use-mail-tags'
import type { MailTag } from '@/generated/accounts'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { t } from '@/i18n'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { SettingsGroup, SettingsLoadError, SettingsPage } from './settings-layout'

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

/** Settings → Mail → Tags: manage local cross-account tags and their sidebar order. */
export function TagsPane({ client }: { client: MailxClient }) {
  useTranslation(['settings', 'mail'])
  const mailTags = useMailTags(client)
  const [creating, setCreating] = useState(false)
  const [editing, setEditing] = useState<MailTag | null>(null)
  const [removing, setRemoving] = useState<MailTag | null>(null)
  const [deleting, setDeleting] = useState(false)

  if (mailTags.isPending) {
    return (
      <Delayed>
        <div className="flex justify-center p-10">
          <Spinner className="size-5 text-muted-foreground" />
        </div>
      </Delayed>
    )
  }
  if (mailTags.isError) {
    return (
      <SettingsLoadError
        message={t('settings:tagsReadFailed')}
        error={mailTags.error}
        onRetry={() => void mailTags.refetch()}
        disabled={mailTags.busy}
      />
    )
  }

  const { tags } = mailTags

  const handleReorder = (nextIds: string[]) => {
    void mailTags.reorderTags(nextIds).catch(() => undefined)
  }

  const handleQuickStarter = (name: string, color: string) => {
    void mailTags.createTag({ name, color }).catch(() => undefined)
  }

  return (
    <SettingsPage>
      <SettingsGroup
        title={t('settings:tagsGroupTitle')}
        description={t('settings:tagsDescription')}
        anchor="tags.list"
      >
        <div className="flex flex-col gap-3 py-3">
          {tags.length === 0 ? (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-sm text-muted-foreground">{t('settings:tagsEmpty')}</p>
                <Button variant="outline" size="sm" disabled={mailTags.busy} onClick={() => setCreating(true)}>
                  <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
                  {t('mail:tagCreateTitle')}
                </Button>
              </div>
              <div className="flex flex-col gap-2">
                <span className="text-xs text-muted-foreground">{t('mail:tagStarterHint')}</span>
                <div className="flex flex-wrap gap-2">
                  {TAG_STARTER_PRESETS.map((preset) => (
                    <button
                      key={preset.key}
                      type="button"
                      disabled={mailTags.busy}
                      onClick={() => handleQuickStarter(preset.name, preset.color)}
                      style={tagColorStyle(preset.color)}
                      className="mail-tag-pill inline-flex cursor-pointer items-center gap-1.5 rounded-md px-2.5 py-1.5 text-xs font-medium outline-none transition-opacity hover:opacity-85 focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
                    >
                      <HugeiconsIcon icon={Add01Icon} className="size-3.5" aria-hidden="true" />
                      <TagDot color={preset.color} className="size-1.5" />
                      <span>{preset.name}</span>
                    </button>
                  ))}
                </div>
              </div>
            </>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-xs text-muted-foreground">{t('settings:tagsOrderHint')}</p>
                <Button variant="outline" size="sm" disabled={mailTags.busy} onClick={() => setCreating(true)}>
                  <HugeiconsIcon icon={Add01Icon} strokeWidth={2} />
                  {t('mail:tagCreateTitle')}
                </Button>
              </div>
              <SortableTagList
                tags={tags}
                busy={mailTags.busy}
                onEdit={setEditing}
                onDelete={setRemoving}
                onReorder={handleReorder}
              />
            </>
          )}
        </div>
      </SettingsGroup>

      {creating && (
        <TagDialog
          open
          title={t('mail:tagCreateTitle')}
          initialColor={nextTagColor(tags)}
          submitLabel={t('mail:tagCreateSubmit')}
          onClose={() => setCreating(false)}
          onSubmit={async ({ name, color }) => {
            await mailTags.createTag({ name, color })
          }}
        />
      )}

      {editing && (
        <TagDialog
          open
          title={t('mail:tagRenameTitle')}
          initialName={editing.name}
          initialColor={editing.color}
          submitLabel={t('mail:save')}
          onClose={() => setEditing(null)}
          onSubmit={async ({ name, color }) => {
            await mailTags.updateTag({ id: editing.id, name, color })
          }}
        />
      )}

      <AlertDialog open={removing !== null} onOpenChange={(open) => !open && !deleting && setRemoving(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('mail:tagDeleteTitle', { name: removing?.name ?? '' })}</AlertDialogTitle>
            <AlertDialogDescription>{t('mail:tagDeleteHint')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>{t('mail:cancel')}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={deleting}
              onClick={() => {
                if (!removing) return
                setDeleting(true)
                void mailTags.deleteTag(removing.id)
                  .catch(() => undefined)
                  .finally(() => {
                    setDeleting(false)
                    setRemoving(null)
                  })
              }}
            >
              {t('mail:tagDelete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </SettingsPage>
  )
}

function SortableTagList({
  tags,
  busy,
  onEdit,
  onDelete,
  onReorder,
}: {
  tags: MailTag[]
  busy: boolean
  onEdit: (tag: MailTag) => void
  onDelete: (tag: MailTag) => void
  onReorder: (tagIds: string[]) => void
}) {
  useTranslation(['settings', 'mail'])
  const reducedMotion = usePrefersReducedMotion()
  const ids = useMemo(() => tags.map((tag) => tag.id), [tags])
  const byId = useMemo(() => new Map(tags.map((tag) => [tag.id, tag])), [tags])
  const startedWith = useRef<string[]>([])
  const [preview, setPreview] = useState<string[] | null>(null)
  const displayedIds = preview ?? ids
  const instructionsId = useId()
  const latestRef = useRef({ ids, byId })
  useEffect(() => { latestRef.current = { ids, byId } }, [ids, byId])

  const nameOf = (id: string) => latestRef.current.byId.get(id)?.name ?? id
  const accessibility = useMemo<NonNullable<ConstructorParameters<typeof Accessibility>[1]>>(() => ({
    screenReaderInstructions: { draggable: t('settings:tagsReorderInstructions') },
    announcements: {
      dragstart: ({ operation: { source } }) => source ? t('settings:tagsReorderStarted', {
        tag: nameOf(String(source.id)), position: isSortable(source) ? source.initialIndex + 1 : 1, count: latestRef.current.ids.length,
      }) : undefined,
      dragover: ({ operation: { source } }) => source && isSortable(source) ? t('settings:tagsReorderMoved', {
        tag: nameOf(String(source.id)), position: source.index + 1, count: latestRef.current.ids.length,
      }) : undefined,
      dragend: ({ operation: { source }, canceled }) => source ? t(canceled ? 'settings:tagsReorderCanceled' : 'settings:tagsReorderFinished', {
        tag: nameOf(String(source.id)), position: isSortable(source) ? source.index + 1 : 1, count: latestRef.current.ids.length,
      }) : undefined,
    },
  }), [])

  const moveBy = (id: string, offset: number) => {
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
      <span id={instructionsId} className="sr-only">{t('settings:tagsReorderInstructions')}</span>
      <ul className="flex flex-col gap-0.5">
        {displayedIds.map((id, index) => {
          const tag = byId.get(id)
          if (!tag) return null
          return (
            <SortableTagRow
              key={tag.id}
              tag={tag}
              index={index}
              count={displayedIds.length}
              busy={busy}
              instructionsId={instructionsId}
              reducedMotion={reducedMotion}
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

function SortableTagRow({
  tag,
  index,
  count,
  busy,
  instructionsId,
  reducedMotion,
  onEdit,
  onDelete,
  onMove,
}: {
  tag: MailTag
  index: number
  count: number
  busy: boolean
  instructionsId: string
  reducedMotion: boolean
  onEdit: (tag: MailTag) => void
  onDelete: (tag: MailTag) => void
  onMove: (id: string, offset: number) => void
}) {
  const { ref, handleRef, isDragging } = useSortable({
    id: tag.id,
    index,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  return (
    <li
      ref={ref}
      data-dragging={isDragging}
      className={cn(
        'flex items-center gap-1.5 rounded-lg bg-transparent px-1 py-1.5 data-[dragging=true]:z-10 data-[dragging=true]:bg-(--settings-card) data-[dragging=true]:shadow-md data-[dragging=true]:ring-1 data-[dragging=true]:ring-foreground/10',
      )}
    >
      <button
        ref={handleRef}
        type="button"
        disabled={busy}
        aria-describedby={instructionsId}
        aria-label={t('settings:tagsReorderItem', { tag: tag.name })}
        aria-roledescription={t('settings:nowReorderRoleDescription')}
        className="flex size-7 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 active:cursor-grabbing disabled:opacity-40"
      >
        <HugeiconsIcon icon={DragDropVerticalIcon} className="size-4" aria-hidden />
      </button>
      <TagDot color={tag.color} className="size-2.5" />
      <span className="min-w-0 flex-1 truncate text-sm font-medium">{tag.name}</span>
      <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
        {t('mail:tagTotalCount', { count: tag.totalCount })}
      </span>
      <div className="flex shrink-0 items-center gap-0.5">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:tagsMoveUp', { tag: tag.name })}
          disabled={busy || index === 0}
          onClick={() => onMove(tag.id, -1)}
        >
          <HugeiconsIcon icon={ArrowUp01Icon} />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:tagsMoveDown', { tag: tag.name })}
          disabled={busy || index === count - 1}
          onClick={() => onMove(tag.id, 1)}
        >
          <HugeiconsIcon icon={ArrowDown01Icon} />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:tagsEdit', { tag: tag.name })}
          disabled={busy}
          onClick={() => onEdit(tag)}
        >
          <HugeiconsIcon icon={Edit02Icon} />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:tagsDelete', { tag: tag.name })}
          disabled={busy}
          className="text-destructive hover:text-destructive"
          onClick={() => onDelete(tag)}
        >
          <HugeiconsIcon icon={Delete02Icon} />
        </Button>
      </div>
    </li>
  )
}
