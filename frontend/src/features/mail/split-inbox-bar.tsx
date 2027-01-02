import { useMemo, type KeyboardEvent } from 'react'
import { useDroppable } from '@dnd-kit/react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Archive03Icon,
  Delete02Icon,
  Layers01Icon,
  MailOpen01Icon,
  PencilEdit02Icon,
} from '@hugeicons/core-free-icons'
import type { MailCategory, MailCategoryDef } from '@/generated/accounts'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import { categoryDisplayName, categoryIconElement } from './category-utils'
import { MAIL_DRAG_TYPE, useMailDnd, type SidebarDropData, type SidebarDropTarget } from './folder-dnd'

export type SplitInboxTabValue = MailCategory | 'all'

export type SplitInboxBarProps = {
  categories: MailCategoryDef[]
  activeTab: SplitInboxTabValue
  onSelectTab: (tab: SplitInboxTabValue) => void
  onCreateCategory?: () => void
  onEditCategory?: (category: MailCategoryDef) => void
  onDeleteCategory?: (category: MailCategoryDef) => void
  onMarkCategoryRead?: (category: MailCategory, unread: number) => void
  onArchiveCategory?: (category: MailCategory, total: number) => void
  onManageSubscriptions?: () => void
}

/**
 * Horizontal Split Inbox category pill bar rendered below the Inbox header when
 * `inboxView === 'split'`. Supports live unread counts, keyboard navigation,
 * right-click batch actions, and drag-and-drop categorization.
 */
export function SplitInboxBar({
  categories,
  activeTab,
  onSelectTab,
  onCreateCategory,
  onEditCategory,
  onDeleteCategory,
  onMarkCategoryRead,
  onArchiveCategory,
  onManageSubscriptions,
}: SplitInboxBarProps) {
  useTranslation(['mail'])
  const enabled = useMemo(() => categories.filter((c) => c.enabled), [categories])
  const tabOrder: SplitInboxTabValue[] = useMemo(
    () => [...enabled.map((c) => c.id), 'all'],
    [enabled],
  )

  const handleTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, currentIndex: number) => {
    let nextIndex: number | null = null
    if (event.key === 'ArrowRight') nextIndex = (currentIndex + 1) % tabOrder.length
    else if (event.key === 'ArrowLeft') nextIndex = (currentIndex - 1 + tabOrder.length) % tabOrder.length
    else if (event.key === 'Home') nextIndex = 0
    else if (event.key === 'End') nextIndex = tabOrder.length - 1
    if (nextIndex == null) return
    event.preventDefault()
    const nextValue = tabOrder[nextIndex]
    onSelectTab(nextValue)
    const list = event.currentTarget.closest('[role="tablist"]')
    const target = list?.querySelectorAll<HTMLButtonElement>('[role="tab"]')?.[nextIndex]
    target?.focus()
  }

  return (
    <div
      data-slot="split-inbox-bar"
      className="no-scrollbar flex items-center gap-1 overflow-x-auto px-3 pb-2"
    >
      <div
        role="tablist"
        aria-label={t('mail:splitInboxTabsLabel')}
        className="flex min-w-0 items-center gap-1"
      >
        {enabled.map((cat, index) => (
          <SplitCategoryTab
            key={cat.id}
            category={cat}
            active={activeTab === cat.id}
            onSelect={() => onSelectTab(cat.id)}
            onKeyDown={(event) => handleTabKeyDown(event, index)}
            onEdit={onEditCategory ? () => onEditCategory(cat) : undefined}
            onDelete={!cat.isBuiltin && onDeleteCategory ? () => onDeleteCategory(cat) : undefined}
            onMarkRead={onMarkCategoryRead ? () => onMarkCategoryRead(cat.id, cat.inboxUnreadCount) : undefined}
            onArchive={cat.id !== 'personal' && onArchiveCategory ? () => onArchiveCategory(cat.id, cat.inboxTotalCount) : undefined}
          />
        ))}
        <button
          type="button"
          role="tab"
          aria-selected={activeTab === 'all'}
          tabIndex={activeTab === 'all' ? 0 : -1}
          data-split-tab="all"
          onClick={() => onSelectTab('all')}
          onKeyDown={(event) => handleTabKeyDown(event, enabled.length)}
          className={cn(
            'inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-full px-2.5 text-xs font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring',
            activeTab === 'all'
              ? 'bg-foreground text-background'
              : 'bg-muted/65 text-muted-foreground hover:bg-muted hover:text-foreground',
          )}
        >
          <HugeiconsIcon icon={Layers01Icon} className="size-3.5 shrink-0" strokeWidth={1.8} aria-hidden="true" />
          <span>{t('mail:splitInboxAll')}</span>
        </button>
      </div>
      {onCreateCategory && (
        <button
          type="button"
          aria-label={t('mail:categoryCreateTitle')}
          title={t('mail:categoryCreateTitle')}
          onClick={onCreateCategory}
          className="ml-0.5 flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-full text-muted-foreground outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <HugeiconsIcon icon={Add01Icon} className="size-3.5" strokeWidth={2} aria-hidden="true" />
        </button>
      )}
      {activeTab === 'newsletters' && onManageSubscriptions && (
        <button
          type="button"
          onClick={onManageSubscriptions}
          className="ml-auto inline-flex h-7 shrink-0 cursor-pointer items-center rounded-full bg-muted/65 px-2.5 text-xs font-medium text-muted-foreground outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          {t('mail:manageSubscriptions')}
        </button>
      )}
    </div>
  )
}

function SplitCategoryTab({
  category,
  active,
  onSelect,
  onKeyDown,
  onEdit,
  onDelete,
  onMarkRead,
  onArchive,
}: {
  category: MailCategoryDef
  active: boolean
  onSelect: () => void
  onKeyDown: (event: KeyboardEvent<HTMLButtonElement>) => void
  onEdit?: () => void
  onDelete?: () => void
  onMarkRead?: () => void
  onArchive?: () => void
}) {
  useTranslation(['mail'])
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const dropTarget: SidebarDropTarget = useMemo(
    () => ({ kind: 'category', category: category.id }),
    [category.id],
  )
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: `drop-category:${category.id}`,
    accept: MAIL_DRAG_TYPE,
    data: { kind: 'sidebar-drop', target: dropTarget },
    disabled: !activeMailDrag,
  })
  const dropOutcome = isDropTarget && activeMailDrag ? canDropOnTarget(dropTarget) : undefined
  const label = categoryDisplayName(category)
  const Icon = categoryIconElement(category.icon)

  const tabButton = (
    <button
      ref={dropRef}
      type="button"
      role="tab"
      aria-selected={active}
      tabIndex={active ? 0 : -1}
      data-split-tab={category.id}
      data-drop-valid={dropOutcome ? 'true' : undefined}
      onClick={onSelect}
      onKeyDown={onKeyDown}
      style={active ? { backgroundColor: `${category.color}1c`, color: category.color } : undefined}
      className={cn(
        'inline-flex h-7 shrink-0 cursor-pointer items-center gap-1.5 rounded-full px-2.5 text-xs font-medium outline-none transition-all focus-visible:ring-2 focus-visible:ring-ring',
        active
          ? 'ring-1 ring-current/25'
          : 'bg-muted/65 text-muted-foreground hover:bg-muted hover:text-foreground',
        dropOutcome && 'scale-[1.03] ring-2 ring-primary bg-primary/12 text-primary',
      )}
    >
      <HugeiconsIcon
        icon={Icon}
        className="size-3.5 shrink-0"
        strokeWidth={1.8}
        style={!active ? { color: category.color } : undefined}
        aria-hidden="true"
      />
      <span className="max-w-28 truncate">{label}</span>
      {category.inboxUnreadCount > 0 && (
        <span
          className={cn(
            'rounded-full px-1.5 text-[10px] leading-4 font-semibold tabular-nums',
            active ? 'bg-current/14' : 'bg-foreground/8 text-foreground/75',
          )}
        >
          {category.inboxUnreadCount}
        </span>
      )}
    </button>
  )

  return (
    <ContextMenu>
      <ContextMenuTrigger render={tabButton} />
      <ContextMenuContent className="min-w-44">
        {onMarkRead && (
          <ContextMenuItem disabled={category.inboxUnreadCount === 0} onClick={onMarkRead}>
            <HugeiconsIcon icon={MailOpen01Icon} />
            <span>{t('mail:markAllRead')}</span>
          </ContextMenuItem>
        )}
        {onArchive && (
          <ContextMenuItem disabled={category.inboxTotalCount === 0} onClick={onArchive}>
            <HugeiconsIcon icon={Archive03Icon} />
            <span>{t('mail:archiveAllInCategory')}</span>
          </ContextMenuItem>
        )}
        {(onMarkRead || onArchive) && (onEdit || onDelete) && <ContextMenuSeparator />}
        {onEdit && (
          <ContextMenuItem onClick={onEdit}>
            <HugeiconsIcon icon={PencilEdit02Icon} />
            <span>{t('mail:categoryEditAction')}</span>
          </ContextMenuItem>
        )}
        {onDelete && (
          <ContextMenuItem variant="destructive" onClick={onDelete}>
            <HugeiconsIcon icon={Delete02Icon} />
            <span>{t('mail:categoryDelete')}</span>
          </ContextMenuItem>
        )}
      </ContextMenuContent>
    </ContextMenu>
  )
}
