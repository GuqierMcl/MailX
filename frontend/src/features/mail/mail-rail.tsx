import { Fragment, useEffect, useId, useMemo, useState } from 'react'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Archive03Icon,
  AtSignIcon,
  Bookmark02Icon,
  Clock01Icon,
  Delete02Icon,
  File01Icon,
  InboxIcon,
  Mail01Icon,
  MailUpload01Icon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  SentIcon,
  Settings01Icon,
  SidebarLeftIcon,
  SpamIcon,
  StarIcon,
  SunriseIcon,
  Tag01Icon,
  Tick02Icon,
  UnavailableIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import type { Account, FolderRole } from '@/generated/accounts'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { accountInitial, accountTextColor } from '@/features/accounts/account-color'
import { AccountBar } from '@/features/accounts/account-mark'
import { accountProblem, needsTrust, type AccountProblem } from '@/features/accounts/account-status'
import { signInNeeded } from '@/features/accounts/sign-in-state'
import { visibleSyncFailure } from '@/features/accounts/sync-quiet'
import { errorText } from '@/i18n/errors'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import { buildFolderTree, countedUnread, folderPathLabel, loadExpanded, partitionFolderTree, resolveAccountRootEntries, saveExpanded, type ArchivedPlacementMap, type FolderNode } from './folder-tree'
import { folderLabel, mailboxAccountId, type Mailbox } from './mailbox'
import { openIntent } from '@/features/outbox/use-compose'
import { AccountContextMenu, type AccountGroupContextMenuConfig } from './account-context-menu'
import {
  MAX_ACCOUNT_GROUPS,
  accountGroupStorageKey,
  moveAccountToGroup,
  planProviderAutoGroups,
  resolveAccountTree,
  setAccountGroupColor,
  type ResolvedAccountTreeGroup,
} from './account-groups'
import { AccountGroupContextMenuItems, type AccountGroupMenuCallbacks } from './account-group-menus'
import { FolderContextMenu, type MarkAllReadMenuAction } from './folder-context-menu'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { SidebarIcon } from './sidebar-icon'
import { useSidebarMotion } from './sidebar-motion'
import { COMPOSE_SHORTCUT, ROLE_ICONS, type MailSidebarProps } from './sidebar-shared'
import {
  allowedZonesForSidebarItem,
  moveSidebarItemToZone,
  resolveSidebarLayout,
  toSidebarSettings,
  type SidebarItemId,
  type SidebarZone,
} from './sidebar-layout'
import { useDroppable } from '@dnd-kit/react'
import { MAIL_DRAG_TYPE, useMailDnd, type SidebarDropData, type SidebarDropTarget } from './folder-dnd'
import { TagDot } from './tag-badge'
import { WebSidebarAccountMenu } from '@/features/web-auth/web-account-security'

/** A small number on an icon; past 99 it stops growing. */
function RailCount({ count, tone = 'default' }: { count: number; tone?: 'default' | 'amber' }) {
  return (
    <span
      aria-hidden
      className={cn(
        'pointer-events-none absolute -top-1 -right-1 flex h-4 min-w-4 items-center justify-center rounded-full px-1 text-[10px] leading-none font-medium tabular-nums ring-2 ring-sidebar',
        tone === 'amber'
          ? 'bg-amber-500 text-amber-950 dark:bg-amber-400 dark:text-amber-950'
          : 'bg-primary text-primary-foreground',
      )}
    >
      {count > 99 ? '99+' : count}
    </span>
  )
}

/** A dot on an icon, for junk or an account with unread mail; red for stopped, amber for retrying. */
function RailDot({ alert = false, tone }: { alert?: boolean; tone?: 'default' | 'alert' | 'amber' }) {
  const effectiveTone = tone ?? (alert ? 'alert' : 'default')
  return (
    <span
      aria-hidden
      className={cn(
        'pointer-events-none absolute top-0 right-0 size-2 rounded-full ring-2 ring-sidebar',
        effectiveTone === 'alert'
          ? 'bg-destructive'
          : effectiveTone === 'amber'
            ? 'bg-amber-500 dark:bg-amber-400'
            : 'bg-primary',
      )}
    />
  )
}

const railBase = "relative flex size-8 items-center justify-center rounded-[calc(var(--radius-sm)+2px)] outline-hidden ring-sidebar-ring focus-visible:ring-2 [&_svg:not([class*='size-'])]:size-4 [&_svg]:shrink-0"

/**
 * A row's own state decides its colours; hover adds only to the idle one. Mixing
 * both sets on one element did not work: a hover colour compiles to a more
 * specific selector than a `data-active` one, so hovering the selected view
 * turned its icon dark on its dark fill.
 */
const railIdle = 'text-sidebar-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground data-popup-open:bg-sidebar-accent data-popup-open:text-sidebar-accent-foreground'
/** The view on screen: a filled square that stays filled while hovered. */
const railChosen = 'bg-primary text-primary-foreground hover:bg-primary/90 data-popup-open:bg-primary/90'
const railButton = (active: boolean) => cn(railBase, active ? railChosen : railIdle)

/**
 * One rail icon with its name in a tooltip. The accessible name carries the
 * count or dot the icon shows, since neither is read out on its own.
 */
function RailItem({ icon, label, name, active, onClick, mark, dropId, dropTarget }: {
  icon: IconSvgElement
  label: string
  /** Accessible name, when it says more than `label` (e.g. the unread count). */
  name?: string
  active?: boolean
  onClick: (event: React.MouseEvent<HTMLButtonElement>) => void
  mark?: React.ReactNode
  dropId?: string
  dropTarget?: SidebarDropTarget
}) {
  const fallbackId = useId()
  const { activeMailDrag, canDropOnTarget } = useMailDnd()
  const { ref: dropRef, isDropTarget } = useDroppable<SidebarDropData>({
    id: dropId ?? `rail-noop:${fallbackId}`,
    accept: MAIL_DRAG_TYPE,
    data: dropTarget ? { kind: 'sidebar-drop', target: dropTarget } : undefined,
    disabled: !activeMailDrag || !dropTarget,
  })
  const dropOutcome = isDropTarget && activeMailDrag && dropTarget ? canDropOnTarget(dropTarget) : undefined
  return (
    <Tooltip>
      <TooltipTrigger
        render={(
          <button
            ref={dropTarget ? dropRef : undefined}
            type="button"
            aria-label={name ?? label}
            data-rail-item=""
            data-nav-target={active === undefined ? undefined : ''}
            data-active={active || undefined}
            data-drop-valid={dropOutcome ? 'true' : undefined}
            data-drop-invalid={dropOutcome === null ? 'true' : undefined}
            aria-current={active ? 'page' : undefined}
            className={cn(
              railButton(Boolean(active)),
              dropOutcome && 'bg-sidebar-accent text-sidebar-accent-foreground ring-2 ring-primary/60',
              dropOutcome === null && 'cursor-not-allowed opacity-45',
            )}
            onClick={onClick}
          />
        )}
      >
        <SidebarIcon icon={icon} />
        {mark}
      </TooltipTrigger>
      <TooltipContent side="right">{name ?? label}</TooltipContent>
    </Tooltip>
  )
}

/** Name of a row with its unread number, for the tooltip and screen readers. */
const withUnread = (label: string, count: number) => (count > 0 ? t('mail:railUnread', { label, count }) : label)

/** Folder rows of an account's menu, depth first, each indented under its parent. */
function flatten(nodes: FolderNode[], depth = 0): { node: FolderNode; depth: number }[] {
  return nodes.flatMap((node) => [{ node, depth }, ...flatten(node.children, depth + 1)])
}

/**
 * The folded sidebar: the same places as `MailSidebar` in one column of icons.
 * 更多 and each account open a menu rather than a tree, so the rail stays one
 * column wide.
 */
export function MailRail({ profileScopeKey, accounts, folders, syncStates, mailbox, onSelect, onOpenAccounts, onOpenSettings, onOpenWebAccount, onCompose, draftCount, outboxCount, reminders, showBlocked = false, onRefresh, allRemoteAccounts: externalAllRemoteAccounts, accountGroups = [], accountTreeOrder = [], onUpdateAccountGroups, onOpenAccountGroupDialog, onGroupAccountsByProvider, onDissolveAccountGroup, onDissolveAllAccountGroups, onChangeAccountColor, notificationsEnabled, mutedAccountIds, onToggleAccountMute, onMarkScopeRead, tags = [], sidebar, onUpdateSidebar, onCustomizeSidebar, sidebarMotion = 'full', loading = false }: Omit<MailSidebarProps, 'loading'> & { loading?: boolean }) {
  useTranslation()
  const { activeMailDrag } = useMailDnd()
  const reducedMotion = usePrefersReducedMotion()
  const motionRoot = useSidebarMotion(reducedMotion || Boolean(activeMailDrag), sidebarMotion)
  const [expanded, setExpanded] = useState(loadExpanded)
  useEffect(() => {
    const syncExpanded = () => setExpanded(loadExpanded())
    window.addEventListener('mailx:sidebar-expanded', syncExpanded)
    return () => window.removeEventListener('mailx:sidebar-expanded', syncExpanded)
  }, [])
  const [prevScopeKey, setPrevScopeKey] = useState(profileScopeKey)
  const [swapPhase, setSwapPhase] = useState<'a' | 'b' | null>(null)
  if (profileScopeKey !== undefined && profileScopeKey !== prevScopeKey) {
    setPrevScopeKey(profileScopeKey)
    setSwapPhase((current) => (current === 'a' ? 'b' : 'a'))
  }
  const resolvedSidebar = useMemo(() => resolveSidebarLayout(sidebar), [sidebar])
  const inboxes = folders.filter((folder) => folder.selectable && folder.role === 'inbox')
  const unifiedUnread = inboxes.reduce((total, folder) => total + folder.unreadCount, 0)
  const unifiedCountsKnown = inboxes.every((folder) => folder.countsKnown)
  const archivedUnread = inboxes.reduce((total, folder) => total + folder.archivedUnreadCount, 0)
  const snoozedTotal = inboxes.reduce((total, folder) => total + (folder.snoozedCount ?? 0), 0)
  const setAsideTotal = inboxes.reduce((total, folder) => total + (folder.setAsideCount ?? 0), 0)
  const setAsideUnread = inboxes.reduce((total, folder) => total + (folder.setAsideUnreadCount ?? 0), 0)
  const remindersDue = reminders?.due.length ?? 0
  const remindersTotal = Math.max(snoozedTotal, remindersDue + (reminders?.upcomingCount ?? 0))
  const remindersByAccount = useMemo(
    () => new Map((reminders?.accounts ?? []).map((entry) => [entry.accountId, entry])),
    [reminders?.accounts],
  )
  const showSnoozed = remindersTotal > 0 || mailbox.kind === 'snoozed'
  const showSetAside = setAsideTotal > 0 || mailbox.kind === 'setAside'
  const showOutbox = outboxCount > 0 || mailbox.kind === 'outbox'
  const junkFolders = folders.filter((folder) => folder.selectable && folder.origin === 'remote' && folder.role === 'junk')
  const junkUnreadCount = junkFolders.reduce((total, folder) => total + folder.unreadCount, 0)
  const junkCountsKnown = junkFolders.every((folder) => folder.countsKnown)
  const trashFolders = folders.filter((folder) => folder.selectable && folder.origin === 'remote' && folder.role === 'trash')
  const trashUnreadCount = trashFolders.reduce((total, folder) => total + folder.unreadCount, 0)
  const trashCountsKnown = trashFolders.every((folder) => folder.countsKnown)
  const junkUnread = folders.some((folder) => folder.selectable && folder.role === 'junk' && folder.countsKnown && folder.unreadCount > 0)
  const hasSyncFailure = accounts.some((account) => visibleSyncFailure(syncStates[account.id]))
  const isUnified = (role: FolderRole) => mailbox.kind === 'unified' && mailbox.role === role
  const isItemActive = (id: SidebarItemId): boolean => {
    switch (id) {
      case 'now': return mailbox.kind === 'now'
      case 'contacts': return mailbox.kind === 'contacts'
      case 'inbox': return isUnified('inbox')
      case 'unread': return mailbox.kind === 'unread' && !mailbox.accountId
      case 'starred': return mailbox.kind === 'starred' && !mailbox.accountId
      case 'drafts': return mailbox.kind === 'drafts' && !mailbox.accountId
      case 'sent': return isUnified('sent')
      case 'archived': return mailbox.kind === 'archived' && !mailbox.accountId
      case 'junk': return isUnified('junk')
      case 'trash': return isUnified('trash')
    }
  }
  const moreActive = resolvedSidebar.more.some(isItemActive) || (mailbox.kind === 'blocked' && !mailbox.accountId)
  const tagsActive = mailbox.kind === 'tag'
  const tagsUnread = tags.reduce((total, tag) => total + tag.unreadCount, 0)
  const choose = (next: Mailbox) => () => onSelect(next)
  const zoneLabel = (zone: SidebarZone) => {
    switch (zone) {
      case 'header': return t('mail:sidebarMenu.zoneHeader')
      case 'main': return t('mail:sidebarMenu.zoneMain')
      case 'more': return t('mail:sidebarMenu.zoneMore')
      case 'hidden': return t('mail:sidebarMenu.zoneHidden')
    }
  }
  const sidebarItemMenuActions = (id: SidebarItemId, currentZone: SidebarZone): React.ReactNode => {
    if (!onUpdateSidebar && !onCustomizeSidebar) return undefined
    const zones = allowedZonesForSidebarItem(id)
    return (
      <>
        {onUpdateSidebar && (
          <ContextMenuSub>
            <ContextMenuSubTrigger>
              <HugeiconsIcon icon={SidebarLeftIcon} />
              <span>{t('mail:sidebarMenu.position')}</span>
            </ContextMenuSubTrigger>
            <ContextMenuSubContent className="w-40">
              {zones.map((zone) => (
                <ContextMenuItem
                  key={zone}
                  disabled={zone === currentZone}
                  onClick={() => onUpdateSidebar(toSidebarSettings(moveSidebarItemToZone(resolvedSidebar, id, zone), sidebar))}
                  className="justify-between"
                >
                  <span>{zoneLabel(zone)}</span>
                  {zone === currentZone && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 text-primary" />}
                </ContextMenuItem>
              ))}
            </ContextMenuSubContent>
          </ContextMenuSub>
        )}
        {onCustomizeSidebar && (
          <ContextMenuItem onClick={onCustomizeSidebar}>
            <HugeiconsIcon icon={Settings01Icon} />
            <span>{t('mail:sidebarMenu.customize')}</span>
          </ContextMenuItem>
        )}
      </>
    )
  }
  const itemMarkAllRead = (id: SidebarItemId): MarkAllReadMenuAction | undefined => {
    if (!onMarkScopeRead) return undefined
    if (id === 'inbox') {
      return {
        enabled: !unifiedCountsKnown || unifiedUnread > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'unifiedRole', role: 'inbox' },
          label: t('mail:inbox'),
          unreadCount: unifiedUnread,
          countsKnown: unifiedCountsKnown,
          alwaysConfirm: true,
        }),
      }
    }
    if (id === 'archived') {
      return {
        enabled: archivedUnread > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'archived', accountId: null },
          label: t('mail:archive'),
          unreadCount: archivedUnread,
          countsKnown: true,
          alwaysConfirm: true,
        }),
      }
    }
    if (id === 'junk') {
      return {
        enabled: !junkCountsKnown || junkUnreadCount > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'unifiedRole', role: 'junk' },
          label: t('mail:junk'),
          unreadCount: junkUnreadCount,
          countsKnown: junkCountsKnown,
          alwaysConfirm: true,
        }),
      }
    }
    if (id === 'trash') {
      return {
        enabled: !trashCountsKnown || trashUnreadCount > 0,
        onTrigger: () => onMarkScopeRead({
          scope: { kind: 'unifiedRole', role: 'trash' },
          label: t('mail:trash'),
          unreadCount: trashUnreadCount,
          countsKnown: trashCountsKnown,
          alwaysConfirm: true,
        }),
      }
    }
    return undefined
  }
  const renderRailStaticItem = (id: SidebarItemId, zone: SidebarZone): React.ReactNode => {
    const extraActions = sidebarItemMenuActions(id, zone)
    const markAllRead = itemMarkAllRead(id)
    const wrap = (label: string, onOpen: () => void, node: React.ReactNode) => (
      markAllRead || extraActions ? (
        <FolderContextMenu label={label} onOpen={onOpen} markAllRead={markAllRead} folderActions={extraActions}>
          <div className="flex items-center justify-center">{node}</div>
        </FolderContextMenu>
      ) : node
    )
    switch (id) {
      case 'now': {
        const label = t('mail:nowView')
        const open = choose({ kind: 'now' })
        return wrap(label, open, <RailItem icon={SunriseIcon} label={label} active={isItemActive('now')} onClick={open} />)
      }
      case 'contacts': {
        const label = t('mail:contactsView')
        const open = choose({ kind: 'contacts' })
        return wrap(label, open, <RailItem icon={UserMultiple02Icon} label={label} active={isItemActive('contacts')} onClick={open} />)
      }
      case 'inbox': {
        const label = t('mail:inbox')
        const open = choose({ kind: 'unified', role: 'inbox' })
        return wrap(label, open, (
          <RailItem
            icon={InboxIcon} label={label} name={withUnread(label, unifiedUnread)}
            active={isItemActive('inbox')} onClick={open}
            mark={unifiedUnread > 0 && <RailCount count={unifiedUnread} />}
            dropId="drop-rail:inbox"
            dropTarget={{ kind: 'unifiedRole', role: 'inbox' }}
          />
        ))
      }
      case 'unread': {
        const label = t('mail:allUnread')
        const open = choose({ kind: 'unread' })
        return wrap(label, open, <RailItem icon={Mail01Icon} label={label} active={isItemActive('unread')} onClick={open} />)
      }
      case 'starred': {
        const label = t('mail:starredView')
        const open = choose({ kind: 'starred' })
        return wrap(label, open, (
          <RailItem
            icon={StarIcon}
            label={label}
            active={isItemActive('starred')}
            onClick={open}
            dropId="drop-rail:star"
            dropTarget={{ kind: 'star', accountId: null }}
          />
        ))
      }
      case 'drafts': {
        const label = t('mail:drafts')
        const open = choose({ kind: 'drafts' })
        // No number on the icon: drafts pile up and never clear themselves, so a
        // standing badge turns into noise. The count is still in the tooltip.
        return wrap(label, open, (
          <RailItem
            icon={File01Icon} label={label} name={draftCount > 0 ? `${label} · ${t('mail:draftCount', { count: draftCount })}` : undefined}
            active={isItemActive('drafts')} onClick={open}
          />
        ))
      }
      case 'sent': {
        const label = t('mail:sent')
        const open = choose({ kind: 'unified', role: 'sent' })
        return wrap(label, open, <RailItem icon={SentIcon} label={label} active={isItemActive('sent')} onClick={open} />)
      }
      case 'archived': {
        const label = t('mail:archive')
        const open = choose({ kind: 'archived', accountId: null })
        return wrap(label, open, (
          <RailItem
            icon={Archive03Icon} label={label} name={withUnread(label, archivedUnread)}
            active={isItemActive('archived')} onClick={open}
            mark={archivedUnread > 0 && <RailCount count={archivedUnread} />}
            dropId="drop-rail:archive"
            dropTarget={{ kind: 'archive', accountId: null }}
          />
        ))
      }
      case 'junk': {
        const label = t('mail:junk')
        const open = choose({ kind: 'unified', role: 'junk' })
        return wrap(label, open, (
          <RailItem
            icon={SpamIcon} label={label}
            active={isItemActive('junk')} onClick={open}
            mark={junkUnread && <RailDot />}
            dropId="drop-rail:junk"
            dropTarget={{ kind: 'unifiedRole', role: 'junk' }}
          />
        ))
      }
      case 'trash': {
        const label = t('mail:trash')
        const open = choose({ kind: 'unified', role: 'trash' })
        return wrap(label, open, (
          <RailItem
            icon={Delete02Icon} label={label}
            active={isItemActive('trash')} onClick={open}
            dropId="drop-rail:trash"
            dropTarget={{ kind: 'unifiedRole', role: 'trash' }}
          />
        ))
      }
    }
  }
  const renderMoreMenuRow = (id: SidebarItemId): React.ReactNode => {
    switch (id) {
      case 'now':
        return <MenuRow icon={SunriseIcon} label={t('mail:nowView')} active={isItemActive('now')} onClick={choose({ kind: 'now' })} />
      case 'contacts':
        return <MenuRow icon={UserMultiple02Icon} label={t('mail:contactsView')} active={isItemActive('contacts')} onClick={choose({ kind: 'contacts' })} />
      case 'inbox':
        return <MenuRow icon={InboxIcon} label={t('mail:inbox')} count={unifiedUnread} active={isItemActive('inbox')} onClick={choose({ kind: 'unified', role: 'inbox' })} />
      case 'unread':
        return <MenuRow icon={Mail01Icon} label={t('mail:allUnread')} active={isItemActive('unread')} onClick={choose({ kind: 'unread' })} />
      case 'starred':
        return <MenuRow icon={StarIcon} label={t('mail:starredView')} active={isItemActive('starred')} onClick={choose({ kind: 'starred' })} />
      case 'drafts':
        return <MenuRow icon={File01Icon} label={t('mail:drafts')} active={isItemActive('drafts')} onClick={choose({ kind: 'drafts' })} />
      case 'sent':
        return <MenuRow icon={SentIcon} label={t('mail:sent')} active={isItemActive('sent')} onClick={choose({ kind: 'unified', role: 'sent' })} />
      case 'archived':
        return <MenuRow icon={Archive03Icon} label={t('mail:archive')} count={archivedUnread} active={isItemActive('archived')} onClick={choose({ kind: 'archived', accountId: null })} />
      case 'junk':
        return <MenuRow icon={SpamIcon} label={t('mail:junk')} dot={junkUnread} active={isItemActive('junk')} onClick={choose({ kind: 'unified', role: 'junk' })} />
      case 'trash':
        return <MenuRow icon={Delete02Icon} label={t('mail:trash')} active={isItemActive('trash')} onClick={choose({ kind: 'unified', role: 'trash' })} />
    }
  }
  const renderSnoozedRail = () => (
    <RailItem
      icon={Clock01Icon}
      label={t('mail:snoozedView')}
      name={remindersTotal > 0 ? `${t('mail:snoozedView')} · ${t('mail:snoozedCount', { count: remindersTotal })}` : t('mail:snoozedView')}
      active={mailbox.kind === 'snoozed' && !mailbox.accountId}
      onClick={choose({ kind: 'snoozed', accountId: null })}
      mark={remindersTotal > 0 && <RailCount count={remindersTotal} tone={remindersDue > 0 ? 'amber' : 'default'} />}
    />
  )
  const renderSetAsideRail = () => {
    const label = t('mail:setAsideView')
    const open = choose({ kind: 'setAside', accountId: null })
    const item = (
      <RailItem
        icon={Bookmark02Icon}
        label={label}
        name={setAsideTotal > 0 ? `${label} · ${t('mail:setAsideCount', { count: setAsideTotal })}` : label}
        active={mailbox.kind === 'setAside' && !mailbox.accountId}
        onClick={open}
        mark={setAsideTotal > 0 && <RailCount count={setAsideTotal} />}
        dropId="drop-rail:set-aside"
        dropTarget={{ kind: 'setAside', accountId: null }}
      />
    )
    if (!onMarkScopeRead) return item
    return (
      <FolderContextMenu
        label={label}
        onOpen={open}
        markAllRead={{
          enabled: setAsideUnread > 0,
          onTrigger: () => onMarkScopeRead({
            scope: { kind: 'setAside', accountId: null },
            label,
            unreadCount: setAsideUnread,
            countsKnown: true,
            alwaysConfirm: true,
          }),
        }}
      >
        <div className="flex items-center justify-center">{item}</div>
      </FolderContextMenu>
    )
  }
  const renderOutboxRail = () => (
    <RailItem
      icon={MailUpload01Icon} label={t('mail:outbox')} name={outboxCount > 0 ? `${t('mail:outbox')} · ${t('mail:outboxCount', { count: outboxCount })}` : t('mail:outbox')}
      active={mailbox.kind === 'outbox' && !mailbox.accountId} onClick={choose({ kind: 'outbox' })}
      mark={outboxCount > 0 && <RailCount count={outboxCount} />}
    />
  )
  const snoozedAnchor: SidebarItemId | null = resolvedSidebar.main.includes('starred')
    ? 'starred'
    : resolvedSidebar.main.includes('inbox')
      ? 'inbox'
      : null
  const outboxAnchor: SidebarItemId | null = resolvedSidebar.main.includes('sent')
    ? 'sent'
    : resolvedSidebar.main.includes('drafts')
      ? 'drafts'
      : null
  const mainRailNodes: [string, () => React.ReactNode][] = []
  if (showSnoozed && snoozedAnchor === null) {
    mainRailNodes.push(['snoozed', renderSnoozedRail])
  }
  if (showSetAside && snoozedAnchor === null) {
    mainRailNodes.push(['setAside', renderSetAsideRail])
  }
  for (const id of resolvedSidebar.main) {
    mainRailNodes.push([id, () => renderRailStaticItem(id, 'main')])
    if (showSnoozed && id === snoozedAnchor) {
      mainRailNodes.push(['snoozed', renderSnoozedRail])
    }
    if (showSetAside && id === snoozedAnchor) {
      mainRailNodes.push(['setAside', renderSetAsideRail])
    }
    if (showOutbox && id === outboxAnchor) {
      mainRailNodes.push(['outbox', renderOutboxRail])
    }
  }
  if (showOutbox && outboxAnchor === null) {
    mainRailNodes.push(['outbox', renderOutboxRail])
  }
  const moreMenuNodes: [string, () => React.ReactNode][] = [
    ...resolvedSidebar.more.map((id): [string, () => React.ReactNode] => [
      id,
      () => renderMoreMenuRow(id),
    ]),
    ...(showBlocked || mailbox.kind === 'blocked'
      ? [['blocked', () => (
        <MenuRow icon={UnavailableIcon} label={t('mail:blockedView')} active={mailbox.kind === 'blocked' && !mailbox.accountId} onClick={choose({ kind: 'blocked' })} />
      )] as [string, () => React.ReactNode]]
      : []),
  ]
  const hasScrollingTopIcons = mainRailNodes.length > 0 || moreMenuNodes.length > 0 || tags.length > 0

  return (
    <div ref={motionRoot} data-sidebar-drag={Boolean(activeMailDrag) || undefined} data-slot="mail-rail" className="flex h-full min-h-0 flex-col items-center gap-1 py-2">
      <div className="flex w-full shrink-0 flex-col items-center gap-1">
        <RailItem icon={PencilEdit02Icon} label={t('mail:composeShortcut', { shortcut: COMPOSE_SHORTCUT })} onClick={(event) => onCompose(openIntent(event))} />
        {resolvedSidebar.header.length > 0 && (
          <div data-sidebar-header-scroll="" className="mt-2 flex max-h-[40vh] w-full flex-col items-center gap-1 overflow-y-auto py-1 [scrollbar-width:none]">
            {resolvedSidebar.header.map((id) => (
              <Fragment key={id}>{renderRailStaticItem(id, 'header')}</Fragment>
            ))}
          </div>
        )}
      </div>
      {/* Main views, tags, and accounts scroll together so compose, fixed header items, and the footer stay put. */}
      <div data-sidebar="content" className="mt-2 flex min-h-0 w-full flex-1 flex-col items-stretch gap-1 overflow-y-auto py-1 [scrollbar-width:none]">
        {hasScrollingTopIcons && (
          <div className="flex flex-col items-center gap-1">
            {mainRailNodes.map(([key, renderNode]) => (
              <Fragment key={key}>{renderNode()}</Fragment>
            ))}
            {moreMenuNodes.length > 0 && (
              <DropdownMenu>
                <Tooltip>
                  <TooltipTrigger
                    render={<DropdownMenuTrigger render={<button type="button" data-rail-item="" aria-label={t('mail:more')} data-active={moreActive || undefined} className={railButton(moreActive)} />} />}
                  >
                    <SidebarIcon icon={MoreHorizontalIcon} />
                  </TooltipTrigger>
                  <TooltipContent side="right">{t('mail:more')}</TooltipContent>
                </Tooltip>
                <DropdownMenuContent side="right" align="start" className="w-44">
                  {moreMenuNodes.map(([key, renderNode]) => (
                    <Fragment key={key}>{renderNode()}</Fragment>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
            )}
            {!sidebar?.hideTagsSection && tags.length > 0 && (
              <DropdownMenu>
                <Tooltip>
                  <TooltipTrigger
                    render={<DropdownMenuTrigger render={<button type="button" data-rail-item="" aria-label={t('mail:tagsGroup')} data-active={tagsActive || undefined} className={railButton(tagsActive)} />} />}
                  >
                    <SidebarIcon icon={Tag01Icon} />
                    {tagsUnread > 0 && <RailDot />}
                  </TooltipTrigger>
                  <TooltipContent side="right">{t('mail:tagsGroup')}</TooltipContent>
                </Tooltip>
                <DropdownMenuContent side="right" align="start" className="max-h-[min(28rem,var(--available-height))] w-48">
                  <DropdownMenuGroup>
                    <DropdownMenuLabel>{t('mail:tagsGroup')}</DropdownMenuLabel>
                    {tags.map((tag) => {
                      const active = mailbox.kind === 'tag' && mailbox.tagId === tag.id
                      return (
                        <DropdownMenuItem
                          key={tag.id}
                          aria-current={active ? 'page' : undefined}
                          onClick={choose({ kind: 'tag', tagId: tag.id })}
                          className={cn(active && 'font-medium text-primary')}
                        >
                          <TagDot color={tag.color} />
                          <span className="min-w-0 flex-1 truncate">{tag.name}</span>
                          {tag.unreadCount > 0 && (
                            <span className="ml-auto text-xs text-muted-foreground tabular-nums">{tag.unreadCount}</span>
                          )}
                        </DropdownMenuItem>
                      )
                    })}
                  </DropdownMenuGroup>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
          </div>
        )}
        <div data-profile-swap={swapPhase ?? undefined} className={cn(hasScrollingTopIcons && 'mt-2', 'flex flex-col items-stretch gap-1')}>
        {(() => {
          const archivedPlacement: ArchivedPlacementMap = sidebar?.archivedPlacement ?? {}
          const remoteAccounts = accounts.filter((account) => account.authentication.kind !== 'local')
          if (loading && remoteAccounts.length === 0) {
            return null
          }
          const allRemoteAccounts = (externalAllRemoteAccounts ?? remoteAccounts).filter((account) => account.authentication.kind !== 'local')
          const isProfileFiltered = Boolean(profileScopeKey && profileScopeKey !== 'all')
            || Boolean(externalAllRemoteAccounts && allRemoteAccounts.length !== remoteAccounts.length)
          const visibleAccountIds = isProfileFiltered ? new Set(remoteAccounts.map((account) => account.id)) : null
          const accountTree = resolveAccountTree({
            allRemoteAccounts: allRemoteAccounts.length > 0 ? allRemoteAccounts : remoteAccounts,
            visibleAccountIds,
            accountGroups,
            accountTreeOrder,
          })
          const visibleGroups = accountTree.visibleNodes
            .filter((node): node is ResolvedAccountTreeGroup => node.kind === 'group')
            .map((node) => node.group)
          const canCreateGroup = accountGroups.length < MAX_ACCOUNT_GROUPS
          const showAccountGroupControls = Boolean(onUpdateAccountGroups) && (remoteAccounts.length >= 2 || visibleGroups.length > 0)
          const autoGroupPlan = showAccountGroupControls
            ? planProviderAutoGroups({ allRemoteAccounts, visibleAccountIds, accountGroups, accountTreeOrder })
            : null
          const canAutoGroup = Boolean(autoGroupPlan && autoGroupPlan.newGroups.length > 0)

          const renderFolderRows = (account: Account, rootEntries: ReturnType<typeof resolveAccountRootEntries>, foldersById: Map<string, typeof folders[number]>) => (
            rootEntries.flatMap((entry) => {
              if (entry.kind === 'archived') {
                return [(
                  <MenuRow
                    key={`${entry.inbox.id}:archived`}
                    icon={Archive03Icon}
                    label={t('mail:archivedFolder')}
                    depth={0}
                    count={entry.inbox.archivedUnreadCount}
                    active={mailbox.kind === 'archived' && mailbox.accountId === account.id}
                    onClick={choose({ kind: 'archived', accountId: account.id })}
                  />
                )]
              }
              return flatten([entry.node]).flatMap(({ node, depth }) => {
                const { folder } = node
                const row = (
                  <MenuRow
                    key={folder.id}
                    icon={ROLE_ICONS[folder.role]}
                    label={folderLabel(folder)}
                    title={folderPathLabel(folder, foldersById)}
                    depth={depth}
                    disabled={!folder.selectable}
                    count={countedUnread(folder)}
                    dot={folder.role === 'junk' && folder.selectable && folder.countsKnown && folder.unreadCount > 0}
                    active={mailbox.kind === 'folder' && mailbox.folder.id === folder.id}
                    onClick={choose({ kind: 'folder', folder })}
                  />
                )
                if (folder.role !== 'inbox' || !folder.selectable) return [row]
                const items = [row]
                const acctRem = remindersByAccount.get(account.id)
                const acctRemTotal = Math.max(folder.snoozedCount ?? 0, (acctRem?.dueCount ?? 0) + (acctRem?.upcomingCount ?? 0))
                if (acctRemTotal > 0 || (mailbox.kind === 'snoozed' && mailbox.accountId === account.id)) {
                  items.push(
                    <MenuRow
                      key={`${folder.id}:snoozed`}
                      icon={Clock01Icon}
                      label={t('mail:snoozedFolder')}
                      depth={depth}
                      count={acctRemTotal}
                      active={mailbox.kind === 'snoozed' && mailbox.accountId === account.id}
                      onClick={choose({ kind: 'snoozed', accountId: account.id })}
                    />,
                  )
                }
                if ((folder.setAsideCount ?? 0) > 0 || (mailbox.kind === 'setAside' && mailbox.accountId === account.id)) {
                  items.push(
                    <MenuRow
                      key={`${folder.id}:setAside`}
                      icon={Bookmark02Icon}
                      label={t('mail:setAsideFolder')}
                      depth={depth}
                      count={folder.setAsideCount ?? 0}
                      active={mailbox.kind === 'setAside' && mailbox.accountId === account.id}
                      onClick={choose({ kind: 'setAside', accountId: account.id })}
                    />,
                  )
                }
                return items
              })
            })
          )

          const renderAccountTile = (account: Account, expandedGroupId?: string) => {
            const own = folders.filter((folder) => folder.accountId === account.id)
            const tree = buildFolderTree(own)
            const partitioned = partitionFolderTree(own)
            const rootEntries = resolveAccountRootEntries(account.id, partitioned.visible, tree, archivedPlacement[account.id])
            const foldersById = new Map(own.map((folder) => [folder.id, folder]))
            const unread = partitioned.visible.reduce((total, node) => total + node.unreadWithChildren, 0)
            const fullUnread = tree.reduce((total, node) => total + node.unreadWithChildren, 0)
            const fullCountsKnown = tree.every((node) => node.countsKnown)
            const accountArchivedUnread = own
              .filter((folder) => folder.selectable && folder.role === 'inbox')
              .reduce((total, folder) => total + folder.archivedUnreadCount, 0)
            const accountTotalUnread = fullUnread + accountArchivedUnread
            const failure = Boolean(visibleSyncFailure(syncStates[account.id]))
            const active = mailboxAccountId(mailbox) === account.id
            const name = failure ? `${account.displayName} · ${t('mail:mailSyncFailed')}` : withUnread(account.displayName, unread)
            const accountGroupMenu: AccountGroupContextMenuConfig | undefined = showAccountGroupControls
              ? {
                  groups: accountGroups,
                  currentGroupId: accountTree.groupByAccountId.get(account.id)?.id ?? null,
                  canAutoGroup,
                  canCreateGroup,
                  onMoveToGroup: (targetAccount, targetGroupId) => {
                    if (!onUpdateAccountGroups) return
                    const nextState = moveAccountToGroup({
                      allRemoteAccounts,
                      accountGroups,
                      accountTreeOrder,
                      accountId: targetAccount.id,
                      targetGroupId,
                    })
                    if (targetGroupId) {
                      const nextExpanded = new Set(expanded)
                      nextExpanded.add(accountGroupStorageKey(targetGroupId))
                      setExpanded(nextExpanded)
                      saveExpanded(nextExpanded)
                    }
                    void onUpdateAccountGroups(nextState)
                  },
                  onCreateGroupWithAccount: (targetAccount) => {
                    onOpenAccountGroupDialog?.({ mode: 'create', initialAccountIds: [targetAccount.id] })
                  },
                  onGroupByProvider: () => { onGroupAccountsByProvider?.() },
                  ...(expandedGroupId ? {
                    onCollapseCurrentGroup: () => {
                      const nextExpanded = new Set(expanded)
                      nextExpanded.delete(accountGroupStorageKey(expandedGroupId))
                      setExpanded(nextExpanded)
                      saveExpanded(nextExpanded)
                    },
                    onEditCurrentGroup: () => onOpenAccountGroupDialog?.({ mode: 'edit', editingGroupId: expandedGroupId }),
                    onDissolveCurrentGroup: () => onDissolveAccountGroup?.(expandedGroupId),
                    ...(visibleGroups.length > 0 && onDissolveAllAccountGroups
                      ? { onDissolveAllGroups: () => onDissolveAllAccountGroups() }
                      : {}),
                  } : {}),
                }
              : undefined
            return (
              <AccountContextMenu
                key={account.id}
                account={account}
                sync={syncStates[account.id]}
                onRefresh={onRefresh}
                onCompose={onCompose}
                onOpenAccounts={onOpenAccounts}
                onChangeAccountColor={onChangeAccountColor}
                accountGroupMenu={accountGroupMenu}
                notificationsEnabled={notificationsEnabled}
                mutedAccountIds={mutedAccountIds}
                onToggleAccountMute={onToggleAccountMute}
                markAllRead={onMarkScopeRead ? {
                  enabled: own.length > 0 && (!fullCountsKnown || accountTotalUnread > 0),
                  onTrigger: () => onMarkScopeRead({
                    scope: { kind: 'account', accountId: account.id },
                    label: account.displayName,
                    unreadCount: accountTotalUnread,
                    countsKnown: fullCountsKnown,
                    alwaysConfirm: true,
                  }),
                } : undefined}
              >
                <div className="relative flex w-full items-center justify-center">
                  <AccountBar color={account.color} className="pointer-events-none absolute top-1/2 left-0 h-[14px] w-[3px] -translate-y-1/2 rounded-l-none rounded-r-full" />
                  <DropdownMenu>
                    <Tooltip>
                      <TooltipTrigger
                        render={(
                          <DropdownMenuTrigger
                            // An avatar is not a glyph: the account in use stays on the light tint.
                            render={<button type="button" aria-label={name} data-active={active || undefined} className={cn(railBase, active ? 'bg-sidebar-accent hover:bg-sidebar-accent data-popup-open:bg-sidebar-accent' : railIdle)} />}
                          />
                        )}
                      >
                        <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} showColorRing={false} className="size-[22px] text-[11px]" />
                        {(failure || unread > 0) && <RailDot alert={failure} />}
                      </TooltipTrigger>
                      <TooltipContent side="right">{name}</TooltipContent>
                    </Tooltip>
                    <DropdownMenuContent side="right" align="start" className="max-h-[min(28rem,var(--available-height))] w-56">
                      <DropdownMenuGroup>
                        <DropdownMenuLabel className="truncate" title={account.emailAddress}>{account.displayName}</DropdownMenuLabel>
                        {rootEntries.length === 0 && <div className="px-2 py-1.5 text-xs text-muted-foreground">{t('mail:noFolders')}</div>}
                        {renderFolderRows(account, rootEntries, foldersById)}
                      </DropdownMenuGroup>
                    </DropdownMenuContent>
                  </DropdownMenu>
                </div>
              </AccountContextMenu>
            )
          }

          if (accountGroups.length === 0) {
            return remoteAccounts.map((account) => renderAccountTile(account))
          }

          return accountTree.visibleNodes.flatMap((node) => {
            if (node.kind === 'account') return [renderAccountTile(node.account)]
            const { group, visibleMembers } = node
            const isExpanded = expanded.has(accountGroupStorageKey(group.id))
            if (isExpanded && visibleMembers.length > 0) {
              return visibleMembers.map((member) => renderAccountTile(member, group.id))
            }
            const groupUnread = visibleMembers.reduce((sum, member) => {
              const part = partitionFolderTree(folders.filter((folder) => folder.accountId === member.id))
              return sum + part.visible.reduce((acc, item) => acc + item.unreadWithChildren, 0)
            }, 0)
            const groupFullUnread = visibleMembers.reduce((sum, member) => {
              const own = folders.filter((folder) => folder.accountId === member.id)
              const full = buildFolderTree(own)
              const archivedUnread = own
                .filter((folder) => folder.selectable && folder.role === 'inbox')
                .reduce((total, folder) => total + folder.archivedUnreadCount, 0)
              return sum + full.reduce((acc, item) => acc + item.unreadWithChildren, 0) + archivedUnread
            }, 0)
            const groupCountsKnown = visibleMembers.every((member) => (
              buildFolderTree(folders.filter((folder) => folder.accountId === member.id)).every((item) => item.countsKnown)
            ))
            const problemList: Array<{ account: Account; problem: AccountProblem; reason: string }> = []
            for (const member of visibleMembers) {
              const sync = syncStates[member.id]
              const p = accountProblem(member, sync)
              if (!p) continue
              const reason = needsTrust(member)
                ? t('accounts:credentialsNeedConfirmationShort')
                : signInNeeded(member)
                  ? t('accounts:oauthNeedsReauthorization')
                  : sync?.failure
                    ? errorText(sync.failure)
                    : p === 'stopped'
                      ? t('mail:accountGroupProblemStopped')
                      : t('mail:accountGroupProblemRetrying')
              problemList.push({ account: member, problem: p, reason })
            }
            const highestProblem: AccountProblem | null = problemList.some((item) => item.problem === 'stopped')
              ? 'stopped'
              : problemList.some((item) => item.problem === 'retrying')
                ? 'retrying'
                : null
            const selectedAccountId = mailboxAccountId(mailbox)
            const groupActive = Boolean(selectedAccountId && visibleMembers.some((member) => member.id === selectedAccountId))
            const groupTooltip = highestProblem
              ? `${group.name}\n${problemList.map((item) => t('mail:accountGroupProblemLine', { account: item.account.displayName, reason: item.reason })).join('\n')}`
              : withUnread(group.name, groupUnread)
            const groupMenuCallbacks: AccountGroupMenuCallbacks = {
              group,
              memberCount: visibleMembers.length,
              syncing: visibleMembers.some((member) => syncStates[member.id]?.phase === 'syncing'),
              canMarkAllRead: Boolean(onMarkScopeRead) && visibleMembers.length > 0 && (!groupCountsKnown || groupFullUnread > 0),
              canAutoGroup,
              canCreateGroup,
              ...(visibleMembers.length > 0 ? {
                onExpandGroup: () => {
                  const nextExpanded = new Set(expanded)
                  nextExpanded.add(accountGroupStorageKey(group.id))
                  setExpanded(nextExpanded)
                  saveExpanded(nextExpanded)
                },
              } : {}),
              onSyncGroup: () => {
                for (const member of visibleMembers) void onRefresh(member.id).catch(() => undefined)
              },
              onMarkAllRead: () => {
                if (!onMarkScopeRead) return
                onMarkScopeRead({
                  scope: { kind: 'accounts', accountIds: visibleMembers.map((member) => member.id) },
                  label: group.name,
                  unreadCount: groupFullUnread,
                  countsKnown: groupCountsKnown,
                  alwaysConfirm: true,
                })
              },
              onEditGroup: () => onOpenAccountGroupDialog?.({ mode: 'edit', editingGroupId: group.id }),
              onChangeColor: (nextColor) => {
                if (!onUpdateAccountGroups) return
                void onUpdateAccountGroups(setAccountGroupColor({
                  allRemoteAccounts,
                  accountGroups,
                  accountTreeOrder,
                  groupId: group.id,
                  color: nextColor,
                }))
              },
              onCreateGroup: () => onOpenAccountGroupDialog?.({ mode: 'create' }),
              onGroupByProvider: () => onGroupAccountsByProvider?.(),
              onDissolveGroup: () => onDissolveAccountGroup?.(group.id),
            }
            const dotTone = highestProblem === 'stopped' ? 'alert' : highestProblem === 'retrying' ? 'amber' : 'default'
            return [(
              <ContextMenu key={`group:${group.id}`}>
                <ContextMenuTrigger
                  render={<div className="relative flex w-full items-center justify-center" />}
                  onContextMenu={(event) => { anchorContextMenuAt(event, event.currentTarget) }}
                >
                  <AccountBar
                    color={group.color ?? null}
                    className="pointer-events-none absolute top-1/2 left-0 h-[14px] w-[3px] -translate-y-1/2 rounded-l-none rounded-r-full"
                  />
                  <DropdownMenu>
                    <Tooltip>
                      <TooltipTrigger
                        render={(
                          <DropdownMenuTrigger
                            render={(
                              <button
                                type="button"
                                data-slot="rail-account-group"
                                data-group-id={group.id}
                                aria-label={groupTooltip}
                                data-active={groupActive || undefined}
                                className={cn(railBase, groupActive ? 'bg-sidebar-accent hover:bg-sidebar-accent data-popup-open:bg-sidebar-accent' : railIdle)}
                              />
                            )}
                          />
                        )}
                      >
                        <span
                          aria-hidden="true"
                          style={group.color ? { backgroundColor: group.color, color: accountTextColor(group.color) } : undefined}
                          className={cn(
                            'relative flex size-[22px] items-center justify-center rounded-md text-[11px] font-semibold ring-1 ring-sidebar-border/70',
                            !group.color && 'bg-sidebar-accent text-sidebar-foreground',
                          )}
                        >
                          {accountInitial(group.name)}
                        </span>
                        {(highestProblem !== null || groupUnread > 0) && (
                          <RailDot tone={dotTone} />
                        )}
                      </TooltipTrigger>
                      <TooltipContent side="right" className="max-w-72 whitespace-pre-line">{groupTooltip}</TooltipContent>
                    </Tooltip>
                    <DropdownMenuContent side="right" align="start" className="max-h-[min(28rem,var(--available-height))] w-56">
                      <DropdownMenuGroup>
                        <DropdownMenuLabel className="truncate">{group.name}</DropdownMenuLabel>
                        {visibleMembers.length === 0 ? (
                          <div className="px-2 py-1.5 text-xs text-muted-foreground">{t('mail:accountGroupEmptyHint')}</div>
                        ) : visibleMembers.map((member) => {
                          const own = folders.filter((folder) => folder.accountId === member.id)
                          const tree = buildFolderTree(own)
                          const partitioned = partitionFolderTree(own)
                          const rootEntries = resolveAccountRootEntries(member.id, partitioned.visible, tree, archivedPlacement[member.id])
                          const foldersById = new Map(own.map((folder) => [folder.id, folder]))
                          const memberUnread = partitioned.visible.reduce((total, item) => total + item.unreadWithChildren, 0)
                          return (
                            <DropdownMenuSub key={member.id}>
                              <DropdownMenuSubTrigger>
                                <AccountAvatar
                                  accountId={member.id}
                                  displayName={member.displayName}
                                  color={member.color}
                                  providerId={member.providerId}
                                  useProviderIcon={member.useProviderIcon}
                                  icon={member.icon}
                                  showColorRing={false}
                                  className="size-4 shrink-0 text-[9px]"
                                />
                                <span className="min-w-0 flex-1 truncate">{member.displayName}</span>
                                {memberUnread > 0 && (
                                  <span className="ml-auto text-xs text-muted-foreground tabular-nums">{memberUnread}</span>
                                )}
                              </DropdownMenuSubTrigger>
                              <DropdownMenuSubContent className="max-h-[min(28rem,var(--available-height))] w-56">
                                {rootEntries.length === 0
                                  ? <div className="px-2 py-1.5 text-xs text-muted-foreground">{t('mail:noFolders')}</div>
                                  : renderFolderRows(member, rootEntries, foldersById)}
                              </DropdownMenuSubContent>
                            </DropdownMenuSub>
                          )
                        })}
                      </DropdownMenuGroup>
                    </DropdownMenuContent>
                  </DropdownMenu>
                </ContextMenuTrigger>
                <ContextMenuContent className="min-w-44">
                  <AccountGroupContextMenuItems {...groupMenuCallbacks} />
                </ContextMenuContent>
              </ContextMenu>
            )]
          })
        })()}
        </div>
      </div>
      <div className="flex shrink-0 flex-col items-center gap-1 pt-1">
        <RailItem
          icon={AtSignIcon} label={t('mail:accounts')} name={hasSyncFailure ? `${t('mail:accounts')} · ${t('mail:someAccountsSyncFailed')}` : undefined}
          onClick={() => onOpenAccounts()} mark={hasSyncFailure && <RailDot alert />}
        />
        <RailItem icon={Settings01Icon} label={t('mail:settings')} onClick={onOpenSettings} />
        <WebSidebarAccountMenu
          variant="rail"
          onOpenWebAccount={onOpenWebAccount}
          onOpenMailAccounts={() => onOpenAccounts()}
          onOpenSettings={onOpenSettings}
        />
      </div>
    </div>
  )
}

/** A row in the 更多 or account menu: icon, name, and the same number or dot as the full sidebar. */
function MenuRow({ icon, label, title, count = 0, dot = false, depth = 0, active, disabled = false, onClick }: {
  icon: IconSvgElement
  label: string
  title?: string
  count?: number
  dot?: boolean
  depth?: number
  active: boolean
  disabled?: boolean
  onClick: () => void
}) {
  const row = (
    <DropdownMenuItem
      disabled={disabled}
      title={title}
      onClick={onClick}
      aria-current={active ? 'page' : undefined}
      style={depth > 0 ? { paddingLeft: `calc(0.5rem + ${depth}rem)` } : undefined}
      className={cn(active && 'font-medium text-primary')}
    >
      <HugeiconsIcon icon={icon} />
      <span className="flex-1 truncate">{label}</span>
      {count > 0 && <span className="text-xs tabular-nums text-muted-foreground">{count}</span>}
      {dot && <span aria-label={t('mail:hasUnread')} className="size-1.5 rounded-full bg-current" />}
    </DropdownMenuItem>
  )
  // A disabled item ignores the pointer, so its own title never shows on hover; the wrapper's does.
  return disabled && title ? <div role="presentation" title={title}>{row}</div> : row
}
