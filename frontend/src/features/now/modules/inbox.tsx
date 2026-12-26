import { HugeiconsIcon } from '@hugeicons/react'
import { Archive03Icon, MailOpen01Icon } from '@hugeicons/core-free-icons'
import type { MailCategory } from '@/generated/accounts'
import { t } from '@/i18n'
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from '@/components/ui/context-menu'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { accountColorStyle } from '@/features/accounts/account-color'
import { AccountBar } from '@/features/accounts/account-mark'
import { categoryDisplayName, categoryIconElement } from '@/features/mail/category-utils'
import { canArchive } from '@/features/mail/use-archive-email'
import { canSnoozeEmail } from '@/features/mail/use-snooze-email'
import { MailRowCard } from '../mail-row-card'
import { StatButton, ViewAllUnread } from './inbox-view'
import type { NowData, NowModule } from './types'

/** Rows of unread inbox mail the page lists; more are a link away. */
export const UNREAD_ROWS = 6
/** This much new mail since the last visit puts the inbox ahead of "while you were away". */
export const BUSY_NEW_MAIL = 20

function activeCategoryPills(inbox: NowData['inbox']): { category: MailCategory; unread: number }[] {
  if (inbox.categoryUnreads !== undefined) {
    return inbox.categoryUnreads.filter((item) => item.unread > 0)
  }
  const items: { category: MailCategory; unread: number }[] = []
  if ((inbox.categoryUnread?.notifications ?? 0) > 0) {
    items.push({ category: 'notifications', unread: inbox.categoryUnread!.notifications })
  }
  if ((inbox.categoryUnread?.newsletters ?? 0) > 0) {
    items.push({ category: 'newsletters', unread: inbox.categoryUnread!.newsletters })
  }
  return items
}

/** New, unread and starred mail, multi-account unread pills, and the newest unread messages with inline actions. */
export const inboxModule: NowModule = {
  id: 'inbox',
  zone: 'flow',
  hideable: true,
  fromOverview: true,
  title: () => t('now:inbox'),
  score: ({ data }) => (data.inbox.newMail >= BUSY_NEW_MAIL ? 295 : 260),
  signature: ({ inbox }) => {
    const catSig = activeCategoryPills(inbox).map((item) => `${item.category}:${item.unread}`).join(',')
    return `${inbox.newMail}|${inbox.unread}|${inbox.starredUnread}|${inbox.priorityUnread ?? 0}|${catSig}`
  },
  hasContent: ({ inbox }) => inbox.newMail > 0 || inbox.unread > 0 || inbox.starredUnread > 0 || (inbox.priorityUnread ?? 0) > 0 || activeCategoryPills(inbox).length > 0 || inbox.rows.length > 0,
  render: ({ data, language, minute, mode, sinceTime, folders, accountsById, categoriesById, tagsById, mailboxLabel, tagIndicator, weekStartsOn, client, mailActions, actions }) => {
    const { newMail, unread, starredUnread, priorityUnread = 0, rows, accountUnread = [] } = data.inbox
    const activeAccounts = accountUnread.filter((item) => item.unread > 0)
    const categoryPills = activeCategoryPills(data.inbox)
    const multiAccount = (accountsById?.size ?? 0) > 1 || accountUnread.length > 1
    return (
      <>
        <div className="flex flex-wrap items-center gap-2">
          {newMail > 0 && <StatButton value={newMail} label={t('now:statNew')} mode={mode} onClick={() => actions.onSelectMailbox({ kind: 'unified', role: 'inbox' })} />}
          <StatButton value={unread} label={t('now:statUnread')} mode={mode} onClick={actions.onOpenUnread} />
          {priorityUnread > 0 && (
            <StatButton
              value={priorityUnread}
              label={t('now:statPriorityUnread')}
              mode={mode}
              onClick={actions.onOpenPriority ?? actions.onOpenUnread}
            />
          )}
          {starredUnread > 0 && <StatButton value={starredUnread} label={t('now:starredUnread')} mode={mode} onClick={() => actions.onSelectMailbox({ kind: 'starred' })} />}
          {categoryPills.length > 0 && (
            <div data-slot="now-category-pills" className="flex flex-wrap items-center gap-1.5">
              {categoryPills.map(({ category, unread: count }) => {
                const def = categoriesById?.get(category)
                const label = categoryDisplayName(category, categoriesById)
                const icon = categoryIconElement(
                  def?.icon ?? (category === 'notifications' ? 'notification' : category === 'newsletters' ? 'news' : 'folder'),
                )
                const customColor = def?.color
                return (
                  <ContextMenu key={category}>
                    <ContextMenuTrigger
                      render={
                        <button
                          type="button"
                          onClick={() => actions.onOpenCategory ? actions.onOpenCategory(category) : actions.onSelectMailbox({ kind: 'unified', role: 'inbox' })}
                          aria-label={t('now:categoryUnreadLabel', { category: label, count })}
                          style={customColor ? { backgroundColor: `${customColor}18`, color: customColor } : undefined}
                          className={cn(
                            'inline-flex cursor-pointer items-center gap-1.5 rounded-full px-2.5 py-1 text-xs transition-colors hover:brightness-95 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none dark:hover:brightness-110',
                            !customColor && (category === 'notifications'
                              ? 'bg-blue-500/10 text-blue-700 hover:bg-blue-500/18 dark:bg-blue-400/12 dark:text-blue-300 dark:hover:bg-blue-400/20'
                              : 'bg-emerald-500/10 text-emerald-700 hover:bg-emerald-500/18 dark:bg-emerald-400/12 dark:text-emerald-300 dark:hover:bg-emerald-400/20'),
                          )}
                        >
                          <HugeiconsIcon icon={icon} className="size-3.5 shrink-0" aria-hidden />
                          <span>{label}</span>
                          <span className="font-semibold tabular-nums">{count}</span>
                        </button>
                      }
                    />
                    {(actions.onMarkCategoryRead || actions.onArchiveCategory) && (
                      <ContextMenuContent>
                        {actions.onMarkCategoryRead && (
                          <ContextMenuItem onClick={() => actions.onMarkCategoryRead?.(category, count)}>
                            <HugeiconsIcon icon={MailOpen01Icon} className="size-4" aria-hidden />
                            {t('now:categoryMarkRead')}
                          </ContextMenuItem>
                        )}
                        {actions.onArchiveCategory && (
                          <ContextMenuItem onClick={() => actions.onArchiveCategory?.(category)}>
                            <HugeiconsIcon icon={Archive03Icon} className="size-4" aria-hidden />
                            {t('now:categoryArchiveAll')}
                          </ContextMenuItem>
                        )}
                      </ContextMenuContent>
                    )}
                  </ContextMenu>
                )
              })}
            </div>
          )}
          {activeAccounts.length > 0 && (
            <div data-slot="now-account-pills" className="flex flex-wrap items-center gap-1.5 pl-1">
              {activeAccounts.map(({ account, folder, unread: count }) => (
                <button
                  key={account.id}
                  type="button"
                  onClick={() => actions.onSelectMailbox({ kind: 'folder', folder })}
                  aria-label={t('now:accountUnreadLabel', { account: account.displayName, count })}
                  style={accountColorStyle(account.color)}
                  className={cn(
                    'flex max-w-44 items-center gap-1.5 rounded-full py-1 pr-2.5 pl-1.5 text-xs outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring',
                    account.color
                      ? 'account-tag-pill hover:brightness-95 dark:hover:brightness-110'
                      : 'bg-muted/40 text-muted-foreground hover:bg-foreground/8 hover:text-foreground',
                  )}
                >
                  <AccountBar color={account.color} className="ml-0.5 h-3 w-[2px]" />
                  <AccountAvatar
                    accountId={account.id}
                    displayName={account.displayName}
                    color={account.color}
                    providerId={account.providerId}
                    useProviderIcon={account.useProviderIcon}
                    icon={account.icon}
                    showColorRing={false}
                    className="size-[18px] text-[10px]"
                  />
                  <span className="truncate">{account.displayName}</span>
                  <span className={cn('shrink-0 font-semibold tabular-nums', !account.color && 'text-foreground')}>{count}</span>
                </button>
              ))}
            </div>
          )}
        </div>
        {rows.length > 0 && (
          <ul className="flex flex-col">
            {rows.map((email) => {
              const owner = multiAccount
                ? (accountsById?.get(email.accountId) ?? accountUnread.find((item) => item.account.id === email.accountId)?.account)
                : undefined
              return (
                <li key={email.id}>
                  <MailRowCard
                    email={email}
                    language={language}
                    now={minute}
                    account={owner}
                    accountColor={owner?.color}
                    accountName={owner?.displayName}
                    mailboxLabel={mailboxLabel}
                    tagIndicator={tagIndicator}
                    tagsById={tagsById}
                    weekStartsOn={weekStartsOn}
                    onReportFailure={reportFailureTo(client)}
                    isNew={Date.parse(email.receivedAt) > sinceTime}
                    onOpen={actions.onOpenEmail}
                    quickActions={mailActions && !email.localOnly ? {
                      busy: mailActions.busy.has(email.id) || Boolean(mailActions.snoozeBusy),
                      onMarkRead: () => void mailActions.markRead(email),
                      onToggleStar: () => void mailActions.toggleStar(email),
                      onSnooze: mailActions.snooze && canSnoozeEmail(email, folders) ? (until) => void mailActions.snooze?.(email, until) : undefined,
                      onArchive: canArchive(email, folders) ? () => void mailActions.archive(email) : undefined,
                    } : undefined}
                  />
                </li>
              )
            })}
          </ul>
        )}
        {unread > UNREAD_ROWS && <ViewAllUnread unread={unread} onOpenUnread={actions.onOpenUnread} />}
      </>
    )
  },
}
