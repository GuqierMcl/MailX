import { useId, useState } from 'react'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Archive03Icon,
  AtSignIcon,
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
  SpamIcon,
  StarIcon,
  SunriseIcon,
  Tag01Icon,
  UnavailableIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import type { FolderRole } from '@/generated/accounts'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import { cn } from '@/lib/utils'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar } from '@/features/accounts/account-mark'
import { visibleSyncFailure } from '@/features/accounts/sync-quiet'
import { buildFolderTree, countedUnread, type FolderNode } from './folder-tree'
import { folderLabel, mailboxAccountId, type Mailbox } from './mailbox'
import { openIntent } from '@/features/outbox/use-compose'
import { AccountContextMenu } from './account-context-menu'
import { FolderContextMenu } from './folder-context-menu'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { SidebarIcon } from './sidebar-icon'
import { useSidebarMotion } from './sidebar-motion'
import { COMPOSE_SHORTCUT, ROLE_ICONS, type MailSidebarProps } from './sidebar-shared'
import { useDroppable } from '@dnd-kit/react'
import { MAIL_DRAG_TYPE, useMailDnd, type SidebarDropData, type SidebarDropTarget } from './folder-dnd'
import { TagDot } from './tag-badge'
import { WebSidebarUserMenu } from '@/features/web-auth/web-account-security'

/** A small number on an icon; past 99 it stops growing. */
function RailCount({ count }: { count: number }) {
  return (
    <span
      aria-hidden
      className="pointer-events-none absolute -top-1 -right-1 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 text-[10px] leading-none font-medium tabular-nums text-primary-foreground ring-2 ring-sidebar"
    >
      {count > 99 ? '99+' : count}
    </span>
  )
}

/** A dot on an icon, for junk or an account with unread mail; red for a failed sync. */
function RailDot({ alert = false }: { alert?: boolean }) {
  return (
    <span
      aria-hidden
      className={cn('pointer-events-none absolute top-0 right-0 size-2 rounded-full ring-2 ring-sidebar', alert ? 'bg-destructive' : 'bg-primary')}
    />
  )
}

const railBase = 'relative flex size-8 items-center justify-center rounded-[calc(var(--radius-sm)+2px)] outline-hidden ring-sidebar-ring focus-visible:ring-2 [&_svg]:size-4 [&_svg]:shrink-0'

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
export function MailRail({ profileScopeKey, accounts, folders, syncStates, mailbox, onSelect, onOpenAccounts, onOpenSettings, onOpenWebAccount, onCompose, draftCount, outboxCount, showBlocked = false, onRefresh, onChangeAccountColor, onMarkScopeRead, tags = [] }: Omit<MailSidebarProps, 'loading'>) {
  useTranslation()
  const { activeMailDrag } = useMailDnd()
  const reducedMotion = usePrefersReducedMotion()
  const motionRoot = useSidebarMotion(reducedMotion || Boolean(activeMailDrag))
  const [prevScopeKey, setPrevScopeKey] = useState(profileScopeKey)
  const [swapPhase, setSwapPhase] = useState<'a' | 'b' | null>(null)
  if (profileScopeKey !== undefined && profileScopeKey !== prevScopeKey) {
    setPrevScopeKey(profileScopeKey)
    setSwapPhase((current) => (current === 'a' ? 'b' : 'a'))
  }
  const inboxes = folders.filter((folder) => folder.selectable && folder.role === 'inbox')
  const unifiedUnread = inboxes.reduce((total, folder) => total + folder.unreadCount, 0)
  const unifiedCountsKnown = inboxes.every((folder) => folder.countsKnown)
  const archivedUnread = inboxes.reduce((total, folder) => total + folder.archivedUnreadCount, 0)
  const snoozedTotal = inboxes.reduce((total, folder) => total + (folder.snoozedCount ?? 0), 0)
  const showSnoozed = snoozedTotal > 0 || mailbox.kind === 'snoozed'
  const junkUnread = folders.some((folder) => folder.selectable && folder.role === 'junk' && folder.countsKnown && folder.unreadCount > 0)
  const hasSyncFailure = accounts.some((account) => visibleSyncFailure(syncStates[account.id]))
  const isUnified = (role: FolderRole) => mailbox.kind === 'unified' && mailbox.role === role
  const moreActive = isUnified('junk') || isUnified('trash') || (mailbox.kind === 'archived' && !mailbox.accountId) || (mailbox.kind === 'blocked' && !mailbox.accountId)
  const tagsActive = mailbox.kind === 'tag'
  const tagsUnread = tags.reduce((total, tag) => total + tag.unreadCount, 0)
  const choose = (next: Mailbox) => () => onSelect(next)

  return (
    <div ref={motionRoot} data-sidebar-drag={Boolean(activeMailDrag) || undefined} data-slot="mail-rail" className="flex h-full min-h-0 flex-col items-center gap-1 py-2">
      <RailItem icon={PencilEdit02Icon} label={t('mail:composeShortcut', { shortcut: COMPOSE_SHORTCUT })} onClick={(event) => onCompose(openIntent(event))} />
      <div className="mt-3 flex flex-col items-center gap-1">
        <RailItem icon={SunriseIcon} label={t('mail:nowView')} active={mailbox.kind === 'now'} onClick={choose({ kind: 'now' })} />
        <RailItem icon={UserMultiple02Icon} label={t('mail:contactsView')} active={mailbox.kind === 'contacts'} onClick={choose({ kind: 'contacts' })} />
        {onMarkScopeRead ? (
          <FolderContextMenu
            label={t('mail:inbox')}
            onOpen={choose({ kind: 'unified', role: 'inbox' })}
            markAllRead={{
              enabled: !unifiedCountsKnown || unifiedUnread > 0,
              onTrigger: () => onMarkScopeRead({
                scope: { kind: 'unifiedRole', role: 'inbox' },
                label: t('mail:inbox'),
                unreadCount: unifiedUnread,
                countsKnown: unifiedCountsKnown,
                alwaysConfirm: true,
              }),
            }}
          >
            <div className="flex items-center justify-center">
              <RailItem
                icon={InboxIcon} label={t('mail:inbox')} name={withUnread(t('mail:inbox'), unifiedUnread)}
                active={isUnified('inbox')} onClick={choose({ kind: 'unified', role: 'inbox' })}
                mark={unifiedUnread > 0 && <RailCount count={unifiedUnread} />}
                dropId="drop-rail:inbox"
                dropTarget={{ kind: 'unifiedRole', role: 'inbox' }}
              />
            </div>
          </FolderContextMenu>
        ) : (
          <RailItem
            icon={InboxIcon} label={t('mail:inbox')} name={withUnread(t('mail:inbox'), unifiedUnread)}
            active={isUnified('inbox')} onClick={choose({ kind: 'unified', role: 'inbox' })}
            mark={unifiedUnread > 0 && <RailCount count={unifiedUnread} />}
            dropId="drop-rail:inbox"
            dropTarget={{ kind: 'unifiedRole', role: 'inbox' }}
          />
        )}
        <RailItem icon={Mail01Icon} label={t('mail:allUnread')} active={mailbox.kind === 'unread' && !mailbox.accountId} onClick={choose({ kind: 'unread' })} />
        <RailItem
          icon={StarIcon}
          label={t('mail:starredView')}
          active={mailbox.kind === 'starred' && !mailbox.accountId}
          onClick={choose({ kind: 'starred' })}
          dropId="drop-rail:star"
          dropTarget={{ kind: 'star', accountId: null }}
        />
        {showSnoozed && (
          <RailItem
            icon={Clock01Icon}
            label={t('mail:snoozedView')}
            name={snoozedTotal > 0 ? `${t('mail:snoozedView')} · ${t('mail:snoozedCount', { count: snoozedTotal })}` : t('mail:snoozedView')}
            active={mailbox.kind === 'snoozed' && !mailbox.accountId}
            onClick={choose({ kind: 'snoozed', accountId: null })}
            mark={snoozedTotal > 0 && <RailCount count={snoozedTotal} />}
          />
        )}
        {/* No number on the icon: drafts pile up and never clear themselves, so a
            standing badge turns into noise. The count is still in the tooltip. */}
        <RailItem
          icon={File01Icon} label={t('mail:drafts')} name={draftCount > 0 ? `${t('mail:drafts')} · ${t('mail:draftCount', { count: draftCount })}` : undefined}
          active={mailbox.kind === 'drafts' && !mailbox.accountId} onClick={choose({ kind: 'drafts' })}
        />
        <RailItem icon={SentIcon} label={t('mail:sent')} active={isUnified('sent')} onClick={choose({ kind: 'unified', role: 'sent' })} />
        {(outboxCount > 0 || mailbox.kind === 'outbox') && (
          <RailItem
            icon={MailUpload01Icon} label={t('mail:outbox')} name={outboxCount > 0 ? `${t('mail:outbox')} · ${t('mail:outboxCount', { count: outboxCount })}` : t('mail:outbox')}
            active={mailbox.kind === 'outbox' && !mailbox.accountId} onClick={choose({ kind: 'outbox' })}
            mark={outboxCount > 0 && <RailCount count={outboxCount} />}
          />
        )}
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
            <MenuRow icon={Archive03Icon} label={t('mail:archive')} count={archivedUnread} active={mailbox.kind === 'archived' && !mailbox.accountId} onClick={choose({ kind: 'archived', accountId: null })} />
            <MenuRow icon={SpamIcon} label={t('mail:junk')} dot={junkUnread} active={isUnified('junk')} onClick={choose({ kind: 'unified', role: 'junk' })} />
            <MenuRow icon={Delete02Icon} label={t('mail:trash')} active={isUnified('trash')} onClick={choose({ kind: 'unified', role: 'trash' })} />
            {(showBlocked || mailbox.kind === 'blocked') && (
              <MenuRow icon={UnavailableIcon} label={t('mail:blockedView')} active={mailbox.kind === 'blocked' && !mailbox.accountId} onClick={choose({ kind: 'blocked' })} />
            )}
          </DropdownMenuContent>
        </DropdownMenu>
        {tags.length > 0 && (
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
      {/* Accounts scroll on their own, so compose and the footer stay put. */}
      <div data-profile-swap={swapPhase ?? undefined} className="mt-3 flex min-h-0 w-full flex-1 flex-col items-stretch gap-1 overflow-y-auto py-1 [scrollbar-width:none]">
        {accounts.filter((account) => account.authentication.kind !== 'local').map((account) => {
          const own = folders.filter((folder) => folder.accountId === account.id)
          const tree = buildFolderTree(own)
          const unread = tree.reduce((total, node) => total + node.unreadWithChildren, 0)
          const countsKnown = tree.every((node) => node.countsKnown)
          const accountArchivedUnread = own
            .filter((folder) => folder.selectable && folder.role === 'inbox')
            .reduce((total, folder) => total + folder.archivedUnreadCount, 0)
          const accountTotalUnread = unread + accountArchivedUnread
          const failure = Boolean(visibleSyncFailure(syncStates[account.id]))
          const active = mailboxAccountId(mailbox) === account.id
          const name = failure ? `${account.displayName} · ${t('mail:mailSyncFailed')}` : withUnread(account.displayName, unread)
          return (
            <AccountContextMenu
              key={account.id}
              account={account}
              sync={syncStates[account.id]}
              onRefresh={onRefresh}
              onCompose={onCompose}
              onOpenAccounts={onOpenAccounts}
              onChangeAccountColor={onChangeAccountColor}
              markAllRead={onMarkScopeRead ? {
                enabled: own.length > 0 && (!countsKnown || accountTotalUnread > 0),
                onTrigger: () => onMarkScopeRead({
                  scope: { kind: 'account', accountId: account.id },
                  label: account.displayName,
                  unreadCount: accountTotalUnread,
                  countsKnown,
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
                      <AccountAvatar displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} showColorRing={false} className="size-[18px] text-[10px]" />
                      {(failure || unread > 0) && <RailDot alert={failure} />}
                    </TooltipTrigger>
                    <TooltipContent side="right">{name}</TooltipContent>
                  </Tooltip>
                  <DropdownMenuContent side="right" align="start" className="max-h-[min(28rem,var(--available-height))] w-56">
                    <DropdownMenuGroup>
                      <DropdownMenuLabel className="truncate" title={account.emailAddress}>{account.displayName}</DropdownMenuLabel>
                      {tree.length === 0 && <div className="px-2 py-1.5 text-xs text-muted-foreground">{t('mail:noFolders')}</div>}
                      {flatten(tree).flatMap(({ node, depth }) => {
                        const { folder } = node
                        const row = (
                          <MenuRow
                            key={folder.id}
                            icon={ROLE_ICONS[folder.role]}
                            label={folderLabel(folder)}
                            depth={depth}
                            disabled={!folder.selectable}
                            count={countedUnread(folder)}
                            dot={folder.role === 'junk' && folder.selectable && folder.countsKnown && folder.unreadCount > 0}
                            active={mailbox.kind === 'folder' && mailbox.folder.id === folder.id}
                            onClick={choose({ kind: 'folder', folder })}
                          />
                        )
                        if (folder.role !== 'inbox' || !folder.selectable) return [row]
                        // Locally archived & snoozed inbox mail, right after the inbox as in the full sidebar.
                        const items = [row]
                        if ((folder.snoozedCount ?? 0) > 0 || (mailbox.kind === 'snoozed' && mailbox.accountId === account.id)) {
                          items.push(
                            <MenuRow
                              key={`${folder.id}:snoozed`}
                              icon={Clock01Icon}
                              label={t('mail:snoozedFolder')}
                              depth={depth}
                              count={folder.snoozedCount ?? 0}
                              active={mailbox.kind === 'snoozed' && mailbox.accountId === account.id}
                              onClick={choose({ kind: 'snoozed', accountId: account.id })}
                            />,
                          )
                        }
                        items.push(
                          <MenuRow
                            key={`${folder.id}:archived`}
                            icon={Archive03Icon}
                            label={t('mail:archivedFolder')}
                            depth={depth}
                            count={folder.archivedUnreadCount}
                            active={mailbox.kind === 'archived' && mailbox.accountId === account.id}
                            onClick={choose({ kind: 'archived', accountId: account.id })}
                          />,
                        )
                        return items
                      })}
                    </DropdownMenuGroup>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            </AccountContextMenu>
          )
        })}
      </div>
      <div className="flex flex-col items-center gap-1 pt-1">
        <RailItem
          icon={AtSignIcon} label={t('mail:accounts')} name={hasSyncFailure ? `${t('mail:accounts')} · ${t('mail:someAccountsSyncFailed')}` : undefined}
          onClick={() => onOpenAccounts()} mark={hasSyncFailure && <RailDot alert />}
        />
        <RailItem icon={Settings01Icon} label={t('mail:settings')} onClick={onOpenSettings} />
        <WebSidebarUserMenu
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
function MenuRow({ icon, label, count = 0, dot = false, depth = 0, active, disabled = false, onClick }: {
  icon: IconSvgElement
  label: string
  count?: number
  dot?: boolean
  depth?: number
  active: boolean
  disabled?: boolean
  onClick: () => void
}) {
  return (
    <DropdownMenuItem
      disabled={disabled}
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
}
