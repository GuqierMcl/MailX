import { Fragment, useMemo } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Archive03Icon,
  Bookmark02Icon,
  Calendar03Icon,
  Cancel01Icon,
  Clock01Icon,
  FilterHorizontalIcon,
  Folder01Icon,
  InboxIcon,
  MailOpen01Icon,
  MailReply01Icon,
  PencilEdit02Icon,
  RefreshIcon,
  Tag01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import type { EmailSummary, MailCategoryDef } from '@/generated/accounts'
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from '@/components/ui/context-menu'
import { t } from '@/i18n'
import { categoryDisplayName, categoryIconElement, defaultBuiltinCategories } from './category-utils'
import { formatScheduledTime } from './format'
import { emailMenuActions, type EmailMenuCallbacks } from './email-menu-actions'
import { buildSnoozePresets, snoozePresetLabelKey } from './snooze-presets'
import { buildWatchReplyPresets, type WatchReplyPresetId } from '@/features/composer/watch-reply-presets'
import { TagDot } from './tag-badge'

const WATCH_PRESET_LABEL_KEY = {
  in1Day: 'composer:watchReply.in1Day',
  in2Days: 'composer:watchReply.in2Days',
  in3Days: 'composer:watchReply.in3Days',
  in1Week: 'composer:watchReply.in1Week',
} as const satisfies Record<WatchReplyPresetId, string>

type EmailContextMenuContentProps = EmailMenuCallbacks & {
  email: EmailSummary
  /** Timestamp when the context menu was opened, so snooze presets never go stale across reopens. */
  openedAt?: Date
  /** Where focus goes when the menu closes; see Base UI `finalFocus`. */
  finalFocus?: React.ComponentProps<typeof ContextMenuContent>['finalFocus']
}

/** The popup of the message list's right-click menu, for one message or category group row. */
export function EmailContextMenuContent({ email, openedAt, finalFocus, ...callbacks }: EmailContextMenuContentProps) {
  useTranslation()
  const categoryGroup = email.categoryGroup ?? null
  const groups = useMemo(() => (categoryGroup ? [] : emailMenuActions(email, callbacks)), [categoryGroup, email, callbacks])
  const hasServerMember = email.threadGroup && email.threadGroup.members.length > 0
    ? email.threadGroup.members.some((member) => !member.localOnly)
    : !email.localOnly
  const canSnooze = Boolean(
    !categoryGroup
    && hasServerMember
    && !email.senderGroup
    && callbacks.onSnooze
    && (callbacks.canSnooze?.(email) ?? callbacks.canArchive?.(email)),
  )
  const canWatchReply = Boolean(
    !categoryGroup
    && !email.senderGroup
    && callbacks.onWatchReply
    && callbacks.canWatchReply?.(email),
  )
  const baseNow = useMemo(() => openedAt ?? new Date(), [openedAt])
  const presets = useMemo(() => (canSnooze ? buildSnoozePresets(baseNow) : []), [canSnooze, baseNow])
  const watchPresets = useMemo(() => (canWatchReply ? buildWatchReplyPresets(baseNow) : []), [canWatchReply, baseNow])

  const catalog = useMemo(
    () => (callbacks.categories && callbacks.categories.length > 0 ? callbacks.categories : defaultBuiltinCategories()),
    [callbacks.categories],
  )
  const enabledCategories = useMemo(
    () => catalog.filter((c) => c.enabled),
    [catalog],
  )
  const categoriesById = useMemo(() => {
    const map = new Map<string, MailCategoryDef>()
    for (const c of catalog) map.set(c.id, c)
    return map
  }, [catalog])

  if (categoryGroup && categoryGroup.category !== 'personal') {
    const category = categoryGroup.category
    const def = categoriesById.get(category)
    const catIcon = categoryIconElement(def?.icon ?? (category === 'notifications' ? 'notification' : category === 'newsletters' ? 'news' : 'folder'))
    const openLabel = category === 'notifications'
      ? t('mail:openCategoryNotifications')
      : category === 'newsletters'
        ? t('mail:openCategoryNewsletters')
        : t('mail:openCategoryNamed', { name: categoryDisplayName(category, categoriesById) })
    return (
      <ContextMenuContent data-email-context-menu="" aria-label={t('mail:messageMenu')} finalFocus={finalFocus} className="min-w-44">
        {callbacks.onOpenCategory && (
          <ContextMenuItem onClick={() => callbacks.onOpenCategory?.(category, email)}>
            <HugeiconsIcon icon={catIcon} style={def ? { color: def.color } : undefined} />
            {openLabel}
          </ContextMenuItem>
        )}
        {callbacks.onSwitchCategoryToSplit && (
          <ContextMenuItem onClick={() => callbacks.onSwitchCategoryToSplit?.(category)}>
            <HugeiconsIcon icon={FilterHorizontalIcon} />
            {t('mail:switchToSplitInbox')}
          </ContextMenuItem>
        )}
        {(callbacks.onMarkCategoryRead || callbacks.onArchiveCategory) && (callbacks.onOpenCategory || callbacks.onSwitchCategoryToSplit) && (
          <ContextMenuSeparator />
        )}
        {callbacks.onMarkCategoryRead && (
          <ContextMenuItem
            disabled={categoryGroup.unread === 0}
            onClick={() => callbacks.onMarkCategoryRead?.(category, categoryGroup.unread)}
          >
            <HugeiconsIcon icon={MailOpen01Icon} />
            {t('mail:markAllRead')}
          </ContextMenuItem>
        )}
        {callbacks.onArchiveCategory && (
          <ContextMenuItem onClick={() => callbacks.onArchiveCategory?.(category)}>
            <HugeiconsIcon icon={Archive03Icon} />
            {t('mail:archiveAllInCategory')}
          </ContextMenuItem>
        )}
        {def && callbacks.onEditCategory && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onClick={() => callbacks.onEditCategory?.(def)}>
              <HugeiconsIcon icon={PencilEdit02Icon} />
              {t('mail:categoryEditAction')}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuContent>
    )
  }

  const snoozeGroupIndex = groups.findIndex((group) =>
    group.some((action) => action.kind === 'archive' || action.kind === 'unarchive' || action.kind === 'move' || action.kind === 'saveToLocal'),
  )
  const contactGroupIndex = groups.findIndex((group) =>
    group.some((action) =>
      action.kind === 'viewContact'
      || action.kind === 'aggregate'
      || action.kind === 'unaggregate'
      || action.kind === 'priority'
      || action.kind === 'unpriority'
      || action.kind === 'blockSender'
      || action.kind === 'unblockSender',
    ),
  )
  const senderBlocked = callbacks.isBlocked?.(email) ?? Boolean(email.isBlocked)
  const canCategorize = Boolean(
    !email.localOnly
    && !senderBlocked
    && !callbacks.isOwnSender?.(email)
    && email.from.address.trim() !== ''
    && callbacks.onSetSenderCategory,
  )
  const senderCategory = canCategorize
    ? (callbacks.getSenderCategory?.(email) ?? { effective: email.category ?? 'personal', override: null })
    : null
  const effectiveCategory = senderCategory?.effective ?? email.category ?? 'personal'
  const categorySubmenu = canCategorize && senderCategory && (
    <ContextMenuSub>
      <ContextMenuSubTrigger>
        <HugeiconsIcon icon={Folder01Icon} />
        {t('mail:categorizeAs')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent data-email-context-menu="" className="max-h-72 w-48 overflow-y-auto">
        {enabledCategories.map((cat) => (
          <ContextMenuItem
            key={cat.id}
            onClick={() => callbacks.onSetSenderCategory?.(email, cat.id)}
            className="justify-between"
          >
            <span className="flex min-w-0 items-center gap-2">
              <HugeiconsIcon icon={categoryIconElement(cat.icon)} className="size-4 shrink-0" style={{ color: cat.color }} />
              <span className="truncate">{categoryDisplayName(cat)}</span>
            </span>
            {effectiveCategory === cat.id && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 shrink-0 text-primary" />}
          </ContextMenuItem>
        ))}
        <ContextMenuSeparator />
        <ContextMenuItem onClick={() => callbacks.onSetSenderCategory?.(email, null)}>
          <HugeiconsIcon icon={RefreshIcon} />
          {t('mail:categoryResetAuto')}
        </ContextMenuItem>
        {callbacks.onCreateCategory && (
          <ContextMenuItem onClick={() => callbacks.onCreateCategory?.()}>
            <HugeiconsIcon icon={Add01Icon} />
            {t('mail:categoryMenuCreate')}
          </ContextMenuItem>
        )}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )

  const rowSetAside = email.threadGroup && email.threadGroup.members.length > 0
    ? email.threadGroup.members.some((member) => Boolean(member.setAside))
    : Boolean(email.setAside)
  const snoozeSubmenu = canSnooze && (
    <ContextMenuSub>
      <ContextMenuSubTrigger>
        <HugeiconsIcon icon={Clock01Icon} />
        {email.snoozedUntil ? t('mail:snoozeChange') : t('mail:snooze')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent data-email-context-menu="" className="w-56">
        {presets.map((preset) => (
          <ContextMenuItem
            key={preset.id}
            onClick={() => callbacks.onSnooze?.(email, preset.date)}
            className="justify-between"
          >
            <span>{t(snoozePresetLabelKey(preset.id))}</span>
            <span className="text-xs text-muted-foreground tabular-nums">
              {formatScheduledTime(preset.date, baseNow)}
            </span>
          </ContextMenuItem>
        ))}
        {callbacks.onOpenCustomSnooze && (
          <ContextMenuItem onClick={() => callbacks.onOpenCustomSnooze?.(email, 'custom')}>
            <HugeiconsIcon icon={Calendar03Icon} />
            {t('mail:snoozeCustom')}
          </ContextMenuItem>
        )}
        {!rowSetAside && callbacks.onSetAside && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onClick={() => callbacks.onSetAside?.(email)} className="justify-between">
              <span className="flex items-center gap-2">
                <HugeiconsIcon icon={Bookmark02Icon} />
                <span>{t('mail:setAside')}</span>
              </span>
              <span className="text-xs text-muted-foreground">{t('mail:setAsideNoReminder')}</span>
            </ContextMenuItem>
          </>
        )}
        {rowSetAside && callbacks.onUnsetAside && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem onClick={() => callbacks.onUnsetAside?.(email)}>
              <HugeiconsIcon icon={InboxIcon} />
              {t('mail:unsetAside')}
            </ContextMenuItem>
          </>
        )}
        {email.snoozedUntil && callbacks.onUnsnooze && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem variant="destructive" onClick={() => callbacks.onUnsnooze?.(email)}>
              <HugeiconsIcon icon={Cancel01Icon} />
              {t('mail:unsnooze')}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )

  const watchReplySubmenu = canWatchReply && (
    <ContextMenuSub>
      <ContextMenuSubTrigger>
        <HugeiconsIcon icon={MailReply01Icon} />
        {email.watchReplyUntil || email.watchReplyPending ? t('mail:watchReplyChange') : t('mail:watchReplyAction')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent data-email-context-menu="" className="w-56">
        {watchPresets.map((preset) => (
          <ContextMenuItem
            key={preset.id}
            onClick={() => callbacks.onWatchReply?.(email, preset.date)}
            className="justify-between"
          >
            <span>{t(WATCH_PRESET_LABEL_KEY[preset.id])}</span>
            <span className="text-xs text-muted-foreground tabular-nums">
              {formatScheduledTime(preset.date, baseNow)}
            </span>
          </ContextMenuItem>
        ))}
        {callbacks.onOpenCustomWatchReply && (
          <ContextMenuItem onClick={() => callbacks.onOpenCustomWatchReply?.(email, 'custom')}>
            <HugeiconsIcon icon={Calendar03Icon} />
            {t('composer:watchReply.custom')}
          </ContextMenuItem>
        )}
        {(email.watchReplyUntil || email.watchReplyPending) && callbacks.onUnwatchReply && (
          <>
            <ContextMenuSeparator />
            <ContextMenuItem variant="destructive" onClick={() => callbacks.onUnwatchReply?.(email)}>
              <HugeiconsIcon icon={Cancel01Icon} />
              {t('mail:watchReplyClear')}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )

  const canTag = Boolean(!categoryGroup && !email.senderGroup && (callbacks.onToggleTag || callbacks.onOpenTagPicker))
  const tagList = callbacks.tags ?? []
  const tagsSubmenu = canTag && (
    <ContextMenuSub>
      <ContextMenuSubTrigger>
        <HugeiconsIcon icon={Tag01Icon} />
        {t('mail:tagsAction')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent className="w-48">
        {tagList.map((tag) => {
          const attached = Boolean(email.tagIds?.includes(tag.id))
          return (
            <ContextMenuItem
              key={tag.id}
              onClick={() => callbacks.onToggleTag?.(email, tag.id, !attached)}
              className="justify-between"
            >
              <span className="flex min-w-0 items-center gap-2">
                <TagDot color={tag.color} />
                <span className="truncate">{tag.name}</span>
              </span>
              {attached && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 shrink-0 text-primary" />}
            </ContextMenuItem>
          )
        })}
        {callbacks.onOpenTagPicker && (
          <>
            {tagList.length > 0 && <ContextMenuSeparator />}
            <ContextMenuItem onClick={() => callbacks.onOpenTagPicker?.(email)}>
              <HugeiconsIcon icon={Add01Icon} />
              {tagList.length > 0 ? t('mail:tagMenuManageOrCreate') : t('mail:tagMenuCreate')}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )

  return (
    <ContextMenuContent data-email-context-menu="" aria-label={t('mail:messageMenu')} finalFocus={finalFocus} className="min-w-40">
      {groups.map((group, index) => (
        <Fragment key={group[0].kind}>
          {index > 0 && <ContextMenuSeparator />}
          {group.map((action) => (
            <Fragment key={action.kind}>
              <ContextMenuItem
                variant={action.destructive ? 'destructive' : 'default'}
                onClick={action.run}
              >
                <HugeiconsIcon
                  icon={action.icon}
                  fill={action.kind === 'unstar' ? 'currentColor' : 'none'}
                />
                {t(action.label)}
              </ContextMenuItem>
              {index === snoozeGroupIndex && (action.kind === 'archive' || action.kind === 'unarchive') && snoozeSubmenu}
            </Fragment>
          ))}
          {index === contactGroupIndex && categorySubmenu}
          {index === snoozeGroupIndex && !group.some((action) => action.kind === 'archive' || action.kind === 'unarchive') && snoozeSubmenu}
          {index === snoozeGroupIndex && watchReplySubmenu}
          {index === snoozeGroupIndex && tagsSubmenu}
        </Fragment>
      ))}
      {contactGroupIndex < 0 && categorySubmenu && (
        <>
          {groups.length > 0 && <ContextMenuSeparator />}
          {categorySubmenu}
        </>
      )}
      {snoozeGroupIndex < 0 && (snoozeSubmenu || watchReplySubmenu || tagsSubmenu) && (
        <>
          {groups.length > 0 && <ContextMenuSeparator />}
          {snoozeSubmenu}
          {watchReplySubmenu}
          {tagsSubmenu}
        </>
      )}
    </ContextMenuContent>
  )
}
