import { useEffect, useId, useMemo, useRef, useState, type ReactNode, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { DragDropProvider, useDroppable } from '@dnd-kit/react'
import { useSortable } from '@dnd-kit/react/sortable'
import { OptimisticSortingPlugin } from '@dnd-kit/dom/sortable'
import { Accessibility } from '@dnd-kit/dom'
import { move } from '@dnd-kit/helpers'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Archive03Icon,
  ArrowDown01Icon,
  ArrowUp01Icon,
  Delete02Icon,
  DragDropVerticalIcon,
  File01Icon,
  InboxIcon,
  Mail01Icon,
  MoreHorizontalIcon,
  PinIcon,
  PinOffIcon,
  SentIcon,
  SpamIcon,
  StarIcon,
  SunriseIcon,
  UserMultiple02Icon,
  ViewIcon,
  ViewOffSlashIcon,
} from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { Switch } from '@/components/ui/switch'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { SidebarFolderStyle, SidebarMotion, SidebarSettings } from '@/generated/accounts'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { cn } from '@/lib/utils'
import {
  EMPTY_SIDEBAR_SETTINGS,
  SIDEBAR_ZONES,
  canMoveSidebarItemByOffset,
  equalSidebarLayouts,
  findSidebarItemZone,
  isDefaultSidebarLayout,
  isDefaultSidebarSections,
  isSidebarItemId,
  moveSidebarItemByOffset,
  moveSidebarItemToZone,
  moveSidebarSection,
  resolveSidebarLayout,
  resolveSidebarSections,
  setHideTagsSection,
  toSidebarSettings,
  type ResolvedSidebarLayout,
  type SidebarItemId,
  type SidebarSectionId,
  type SidebarZone,
} from '@/features/mail/sidebar-layout'
import { SettingsGroup, SettingsRow, SettingsSegmentedControl } from './settings-layout'

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

/** CollisionPriority.Low (= 1) so sortable items take precedence over empty zone containers. */
const ZONE_COLLISION_PRIORITY = 1

const ITEM_ICONS: Record<SidebarItemId, IconSvgElement> = {
  now: SunriseIcon,
  inbox: InboxIcon,
  unread: Mail01Icon,
  starred: StarIcon,
  drafts: File01Icon,
  sent: SentIcon,
  contacts: UserMultiple02Icon,
  archived: Archive03Icon,
  junk: SpamIcon,
  trash: Delete02Icon,
}

function itemLabel(id: SidebarItemId): string {
  switch (id) {
    case 'now': return t('mail:nowView')
    case 'inbox': return t('mail:inbox')
    case 'unread': return t('mail:allUnread')
    case 'starred': return t('mail:starredView')
    case 'drafts': return t('mail:drafts')
    case 'sent': return t('mail:sent')
    case 'contacts': return t('mail:contactsView')
    case 'archived': return t('mail:archive')
    case 'junk': return t('mail:junk')
    case 'trash': return t('mail:trash')
  }
}

function sectionLabel(id: SidebarSectionId): string {
  switch (id) {
    case 'pinned': return t('mail:pinnedFoldersGroup')
    case 'tags': return t('mail:tagsGroup')
    case 'mailboxes': return t('mail:mailboxes')
    case 'localFolders': return t('mail:localFolders')
  }
}

function zoneMeta(zone: SidebarZone): { title: string; hint: string; empty: string } {
  switch (zone) {
    case 'header':
      return {
        title: t('settings:sidebarZoneHeader'),
        hint: t('settings:sidebarZoneHeaderHint'),
        empty: t('settings:sidebarZoneHeaderEmpty'),
      }
    case 'main':
      return {
        title: t('settings:sidebarZoneMain'),
        hint: t('settings:sidebarZoneMainHint'),
        empty: t('settings:sidebarZoneMainEmpty'),
      }
    case 'more':
      return {
        title: t('settings:sidebarZoneMore'),
        hint: t('settings:sidebarZoneMoreHint'),
        empty: t('settings:sidebarZoneMoreEmpty'),
      }
    case 'hidden':
      return {
        title: t('settings:sidebarZoneHidden'),
        hint: t('settings:sidebarZoneHiddenHint'),
        empty: t('settings:sidebarZoneHiddenEmpty'),
      }
  }
}

function resolveTargetZone(layout: ResolvedSidebarLayout, targetId: string): SidebarZone | null {
  if (targetId === 'header' || targetId === 'main' || targetId === 'more' || targetId === 'hidden') {
    return targetId
  }
  if (isSidebarItemId(targetId)) {
    return findSidebarItemZone(layout, targetId)
  }
  return null
}

export function SidebarCustomization({
  sidebar,
  sidebarMotion,
  folderStyle,
  onChange,
  onMotionChange,
  onFolderStyleChange,
  saveError,
  sectionRef,
}: {
  sidebar: SidebarSettings
  sidebarMotion: SidebarMotion
  folderStyle: SidebarFolderStyle
  onChange: (sidebar: SidebarSettings) => void
  onMotionChange: (motion: SidebarMotion) => void
  onFolderStyleChange: (style: SidebarFolderStyle) => void
  saveError?: ReactNode
  sectionRef?: Ref<HTMLDivElement>
}) {
  useTranslation()
  const reducedMotion = usePrefersReducedMotion()
  const instructionsId = useId()
  const resolved = useMemo(() => resolveSidebarLayout(sidebar), [sidebar])
  const [preview, setPreview] = useState<ResolvedSidebarLayout | null>(null)
  const startedWith = useRef<ResolvedSidebarLayout>(resolved)
  const previewRef = useRef<ResolvedSidebarLayout | null>(null)
  const lastDragLayoutRef = useRef<ResolvedSidebarLayout>(resolved)
  const displayed = preview ?? resolved
  const latest = useRef(displayed)
  useEffect(() => { latest.current = displayed }, [displayed])

  const commit = (next: ResolvedSidebarLayout) => {
    if (equalSidebarLayouts(next, resolved)) return
    onChange(toSidebarSettings(next, sidebar))
  }

  const announcePosition = (layout: ResolvedSidebarLayout, id: SidebarItemId) => {
    const zone = findSidebarItemZone(layout, id)
    const index = layout[zone].indexOf(id)
    return {
      item: itemLabel(id),
      zone: zoneMeta(zone).title,
      position: index >= 0 ? index + 1 : 1,
    }
  }

  const accessibility = useMemo<NonNullable<ConstructorParameters<typeof Accessibility>[1]>>(() => ({
    screenReaderInstructions: { draggable: t('settings:sidebarReorderInstructions') },
    announcements: {
      dragstart: ({ operation: { source } }) => {
        const id = source ? String(source.id) : ''
        if (!isSidebarItemId(id)) return undefined
        return t('settings:sidebarReorderStarted', announcePosition(startedWith.current, id))
      },
      dragover: ({ operation: { source } }) => {
        const id = source ? String(source.id) : ''
        if (!isSidebarItemId(id)) return undefined
        const layout = previewRef.current ?? latest.current
        return t('settings:sidebarReorderMoved', announcePosition(layout, id))
      },
      dragend: ({ operation: { source }, canceled }) => {
        const id = source ? String(source.id) : ''
        if (!isSidebarItemId(id)) return undefined
        const layout = canceled ? startedWith.current : lastDragLayoutRef.current
        return t(canceled ? 'settings:sidebarReorderCanceled' : 'settings:sidebarReorderFinished', announcePosition(layout, id))
      },
    },
  }), [])

  const motionOptions: { value: SidebarMotion; label: string }[] = [
    { value: 'full', label: t('settings:sidebarMotionFull') },
    { value: 'selection', label: t('settings:sidebarMotionSelection') },
    { value: 'off', label: t('settings:sidebarMotionOff') },
  ]
  const folderStyleOptions: { value: SidebarFolderStyle; label: string }[] = [
    { value: 'standard', label: t('settings:sidebarFolderStyleStandard') },
    { value: 'compact', label: t('settings:sidebarFolderStyleCompact') },
  ]
  const resolvedSections = useMemo(() => resolveSidebarSections(sidebar), [sidebar])
  const showTagsSection = !sidebar.hideTagsSection
  const canResetSidebar = !isDefaultSidebarLayout(resolved)
    || !isDefaultSidebarSections(resolvedSections)
    || Boolean(sidebar.hideTagsSection)

  return (
    <div ref={sectionRef} data-slot="sidebar-customization">
      <SettingsGroup
        title={t('settings:sidebarTitle')}
        description={t('settings:sidebarDescription')}
      >
        <SettingsRow
          label={t('settings:sidebarMotionLabel')}
          description={reducedMotion ? t('settings:sidebarMotionReducedBySystem') : t('settings:sidebarMotionHint')}
          anchor="appearance.sidebar.motion"
        >
          <SettingsSegmentedControl
            ariaLabel={t('settings:sidebarMotionLabel')}
            value={sidebarMotion}
            options={motionOptions}
            onChange={onMotionChange}
          />
        </SettingsRow>
        <SettingsRow
          label={t('settings:sidebarFolderStyleLabel')}
          description={t('settings:sidebarFolderStyleHint')}
          anchor="appearance.sidebar.folderStyle"
        >
          <SettingsSegmentedControl
            ariaLabel={t('settings:sidebarFolderStyleLabel')}
            value={folderStyle}
            options={folderStyleOptions}
            onChange={onFolderStyleChange}
          />
        </SettingsRow>
        <SettingsRow
          label={t('settings:sidebarShowTagsSection')}
          description={t('settings:sidebarShowTagsSectionHint')}
          htmlFor="sidebar.showTagsSection"
          anchor="appearance.sidebar.tagsSection"
        >
          <Switch
            id="sidebar.showTagsSection"
            checked={showTagsSection}
            onCheckedChange={(checked) => onChange(setHideTagsSection(sidebar, !checked))}
          />
        </SettingsRow>
        <div className="flex flex-col gap-2 py-2.5">
          <div className="flex flex-col gap-0.5">
            <span className="text-sm font-medium">{t('settings:sidebarSectionsOrderLabel')}</span>
            <span className="text-xs text-muted-foreground">{t('settings:sidebarSectionsOrderHint')}</span>
          </div>
          <ul aria-label={t('settings:sidebarSectionsOrderLabel')} className="flex flex-col gap-0.5">
            {resolvedSections.map((secId, index) => {
              const label = sectionLabel(secId)
              return (
                <li
                  key={secId}
                  data-sidebar-section={secId}
                  className="flex items-center justify-between gap-2 rounded-lg px-2 py-1 text-sm hover:bg-muted/40"
                >
                  <span className="truncate font-medium">{label}</span>
                  <div className="flex shrink-0 items-center gap-0.5">
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('settings:sidebarMoveUp', { item: label })}
                      disabled={index === 0}
                      onClick={() => onChange(moveSidebarSection(sidebar, secId, -1))}
                    >
                      <HugeiconsIcon icon={ArrowUp01Icon} />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t('settings:sidebarMoveDown', { item: label })}
                      disabled={index === resolvedSections.length - 1}
                      onClick={() => onChange(moveSidebarSection(sidebar, secId, 1))}
                    >
                      <HugeiconsIcon icon={ArrowDown01Icon} />
                    </Button>
                  </div>
                </li>
              )
            })}
          </ul>
        </div>
        <SettingsRow
          label={t('settings:sidebarArrangementLabel')}
          description={t('settings:sidebarArrangementHint')}
          anchor="appearance.sidebar.order"
        >
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!canResetSidebar}
            onClick={() => onChange({
              ...EMPTY_SIDEBAR_SETTINGS,
              ...(sidebar.collapsedSections?.length ? { collapsedSections: sidebar.collapsedSections } : {}),
              ...(sidebar.pinnedTagIds?.length ? { pinnedTagIds: sidebar.pinnedTagIds } : {}),
              ...(sidebar.pinnedOrder?.length ? { pinnedOrder: sidebar.pinnedOrder } : {}),
              ...(sidebar.archivedPlacement && Object.keys(sidebar.archivedPlacement).length > 0
                ? { archivedPlacement: sidebar.archivedPlacement }
                : {}),
            })}
          >
            {t('settings:sidebarReset')}
          </Button>
        </SettingsRow>
        <div className="py-3">
          <DragDropProvider
            plugins={(defaults) => defaults.map((plugin) => plugin === Accessibility ? {
              plugin: Accessibility,
              options: accessibility,
            } : plugin)}
            onDragStart={() => {
              startedWith.current = resolved
              previewRef.current = resolved
              lastDragLayoutRef.current = resolved
            }}
            onDragOver={(event) => {
              const sourceId = event.operation.source ? String(event.operation.source.id) : ''
              const targetId = event.operation.target ? String(event.operation.target.id) : ''
              const base = previewRef.current ?? resolved
              if (sourceId === 'inbox') {
                const targetZone = resolveTargetZone(base, targetId)
                if (targetZone === 'more' || targetZone === 'hidden') {
                  event.preventDefault()
                  return
                }
              }
              const next = move(base, event) as ResolvedSidebarLayout
              if (next.more.includes('inbox') || next.hidden.includes('inbox')) {
                event.preventDefault()
                return
              }
              previewRef.current = next
              lastDragLayoutRef.current = next
              setPreview(next)
            }}
            onDragEnd={(event) => {
              const next = previewRef.current
              previewRef.current = null
              setPreview(null)
              if (event.canceled || !next || !equalSidebarLayouts(startedWith.current, resolved)) return
              commit(next)
            }}
          >
            <span id={instructionsId} className="sr-only">{t('settings:sidebarReorderInstructions')}</span>
            <div className="flex flex-col gap-4">
              {SIDEBAR_ZONES.map((zone) => (
                <SidebarZoneSection
                  key={zone}
                  zone={zone}
                  items={displayed[zone]}
                  resolved={displayed}
                  instructionsId={instructionsId}
                  reducedMotion={reducedMotion}
                  onMoveZone={(id, targetZone) => commit(moveSidebarItemToZone(resolved, id, targetZone))}
                  onMoveOffset={(id, offset) => commit(moveSidebarItemByOffset(resolved, id, offset))}
                />
              ))}
            </div>
          </DragDropProvider>
        </div>
        {saveError}
      </SettingsGroup>
    </div>
  )
}

function SidebarZoneSection({
  zone,
  items,
  resolved,
  instructionsId,
  reducedMotion,
  onMoveZone,
  onMoveOffset,
}: {
  zone: SidebarZone
  items: SidebarItemId[]
  resolved: ResolvedSidebarLayout
  instructionsId: string
  reducedMotion: boolean
  onMoveZone: (id: SidebarItemId, targetZone: SidebarZone) => void
  onMoveOffset: (id: SidebarItemId, offset: -1 | 1) => void
}) {
  const meta = zoneMeta(zone)
  const accepts = zone === 'header' || zone === 'main'
    ? ['sidebar-item', 'sidebar-item-locked']
    : ['sidebar-item']
  const { ref, isDropTarget } = useDroppable({
    id: zone,
    type: 'sidebar-zone',
    accept: accepts,
    collisionPriority: ZONE_COLLISION_PRIORITY,
  })
  return (
    <div
      ref={ref}
      data-slot="sidebar-zone"
      data-zone={zone}
      data-drop-target={isDropTarget || undefined}
      className={cn(
        'flex flex-col gap-1.5 rounded-lg p-1 -mx-1 transition-colors',
        isDropTarget && 'bg-muted/50 ring-1 ring-primary/30',
      )}
    >
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5 px-1">
        <span className="text-xs font-medium text-foreground">{meta.title}</span>
        <span className="text-[11px] text-muted-foreground">{meta.hint}</span>
      </div>
      {items.length === 0 ? (
        <div className="rounded-lg border border-dashed border-foreground/15 px-3 py-2 text-xs text-muted-foreground">
          {meta.empty}
        </div>
      ) : (
        <ul aria-label={meta.title} className="flex flex-col gap-0.5">
          {items.map((id, index) => (
            <SortableSidebarItemRow
              key={id}
              id={id}
              zone={zone}
              index={index}
              resolved={resolved}
              instructionsId={instructionsId}
              reducedMotion={reducedMotion}
              onMoveZone={onMoveZone}
              onMoveOffset={onMoveOffset}
            />
          ))}
        </ul>
      )}
    </div>
  )
}

function SortableSidebarItemRow({
  id,
  zone,
  index,
  resolved,
  instructionsId,
  reducedMotion,
  onMoveZone,
  onMoveOffset,
}: {
  id: SidebarItemId
  zone: SidebarZone
  index: number
  resolved: ResolvedSidebarLayout
  instructionsId: string
  reducedMotion: boolean
  onMoveZone: (id: SidebarItemId, targetZone: SidebarZone) => void
  onMoveOffset: (id: SidebarItemId, offset: -1 | 1) => void
}) {
  const locked = id === 'inbox'
  const accepts = zone === 'header' || zone === 'main'
    ? ['sidebar-item', 'sidebar-item-locked']
    : ['sidebar-item']
  const { ref, handleRef, isDragging } = useSortable({
    id,
    index,
    group: zone,
    type: locked ? 'sidebar-item-locked' : 'sidebar-item',
    accept: accepts,
    transition: reducedMotion ? null : undefined,
    plugins: controlledSorting,
  })
  const name = itemLabel(id)
  const inHeader = zone === 'header'
  const inMore = zone === 'more'
  const inHidden = zone === 'hidden'
  const canUp = canMoveSidebarItemByOffset(resolved, id, -1)
  const canDown = canMoveSidebarItemByOffset(resolved, id, 1)

  return (
    <li
      ref={ref}
      data-sidebar-item={id}
      data-dragging={isDragging}
      className={cn(
        'flex items-center gap-1 rounded-lg bg-transparent px-1 py-1 transition-colors hover:bg-muted/40 data-[dragging=true]:z-10 data-[dragging=true]:bg-(--settings-card) data-[dragging=true]:shadow-md data-[dragging=true]:ring-1 data-[dragging=true]:ring-foreground/10',
        inHidden && 'text-muted-foreground',
      )}
    >
      <button
        ref={handleRef}
        type="button"
        aria-describedby={instructionsId}
        aria-label={t('settings:sidebarReorderItem', { item: name })}
        aria-roledescription={t('settings:sidebarReorderRoleDescription')}
        className="flex size-7 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 active:cursor-grabbing"
      >
        <HugeiconsIcon icon={DragDropVerticalIcon} className="size-4" aria-hidden />
      </button>
      <span className="flex min-w-0 flex-1 items-center gap-2 px-1 text-sm">
        <HugeiconsIcon icon={ITEM_ICONS[id]} className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <span className="truncate font-medium">{name}</span>
      </span>
      <div className="flex shrink-0 items-center gap-0.5">
        <ActionIconButton
          label={inHeader ? t('settings:sidebarUnpinTop', { item: name }) : t('settings:sidebarPinTop', { item: name })}
          active={inHeader}
          icon={inHeader ? PinOffIcon : PinIcon}
          onClick={() => onMoveZone(id, inHeader ? 'main' : 'header')}
        />
        {!locked && (
          <>
            <ActionIconButton
              label={inMore ? t('settings:sidebarMoveToMain', { item: name }) : t('settings:sidebarMoveToMore', { item: name })}
              active={inMore}
              icon={MoreHorizontalIcon}
              onClick={() => onMoveZone(id, inMore ? 'main' : 'more')}
            />
            <ActionIconButton
              label={inHidden ? t('settings:sidebarShowItem', { item: name }) : t('settings:sidebarHideItem', { item: name })}
              active={inHidden}
              icon={inHidden ? ViewIcon : ViewOffSlashIcon}
              onClick={() => onMoveZone(id, inHidden ? 'main' : 'hidden')}
            />
          </>
        )}
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:sidebarMoveUp', { item: name })}
          disabled={!canUp}
          onClick={() => onMoveOffset(id, -1)}
        >
          <HugeiconsIcon icon={ArrowUp01Icon} />
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t('settings:sidebarMoveDown', { item: name })}
          disabled={!canDown}
          onClick={() => onMoveOffset(id, 1)}
        >
          <HugeiconsIcon icon={ArrowDown01Icon} />
        </Button>
      </div>
    </li>
  )
}

function ActionIconButton({
  label,
  icon,
  active,
  onClick,
}: {
  label: string
  icon: IconSvgElement
  active?: boolean
  onClick: () => void
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={(
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={label}
            className={cn(active && 'bg-muted text-foreground')}
            onClick={onClick}
          />
        )}
      >
        <HugeiconsIcon icon={icon} />
      </TooltipTrigger>
      <TooltipContent side="top">{label}</TooltipContent>
    </Tooltip>
  )
}
