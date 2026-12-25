import { HugeiconsIcon } from '@hugeicons/react'
import { Archive03Icon, MailOpen01Icon, News01Icon, Notification03Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuTrigger } from '@/components/ui/context-menu'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { accountColorStyle } from '@/features/accounts/account-color'
import { AccountBar } from '@/features/accounts/account-mark'
import { canArchive } from '@/features/mail/use-archive-email'
import { canSnoozeEmail } from '@/features/mail/use-snooze-email'
import { MailRowCard } from '../mail-row-card'
import { StatButton, ViewAllUnread } from './inbox-view'
import type { NowModule } from './types'

/** Rows of unread inbox mail the page lists; more are a link away. */
export const UNREAD_ROWS = 6
/** This much new mail since the last visit puts the inbox ahead of "while you were away". */
export const BUSY_NEW_MAIL = 20

/** New, unread and starred mail, multi-account unread pills, and the newest unread messages with inline actions. */
export const inboxModule: NowModule = {
  id: 'inbox',
  zone: 'flow',
  hideable: true,
  fromOverview: true,
  title: () => t('now:inbox'),
  score: ({ data }) => (data.inbox.newMail >= BUSY_NEW_MAIL ? 295 : 260),
  signature: ({ inbox }) => `${inbox.newMail}|${inbox.unread}|${inbox.starredUnread}|${inbox.priorityUnread ?? 0}|${inbox.categoryUnread?.notifications ?? 0}|${inbox.categoryUnread?.newsletters ?? 0}`,
  hasContent: ({ inbox }) => inbox.newMail > 0 || inbox.unread > 0 || inbox.starredUnread > 0 || (inbox.priorityUnread ?? 0) > 0 || (inbox.categoryUnread?.notifications ?? 0) > 0 || (inbox.categoryUnread?.newsletters ?? 0) > 0 || inbox.rows.length > 0,
  render: ({ data, language, minute, mode, sinceTime, folders, accountsById, tagsById, mailboxLabel, weekStartsOn, client, mailActions, actions }) => {
    const { newMail, unread, starredUnread, priorityUnread = 0, categoryUnread, rows, accountUnread = [] } = data.inbox
    const activeAccounts = accountUnread.filter((item) => item.unread > 0)
    const notifUnread = categoryUnread?.notifications ?? 0
    const newsUnread = categoryUnread?.newsletters ?? 0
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
          {(notifUnread > 0 || newsUnread > 0) && (
            <div data-slot="now-category-pills" className="flex flex-wrap items-center gap-1.5">
              {notifUnread > 0 && (
                <ContextMenu>
                  <ContextMenuTrigger
                    render={
                      <button
                        type="button"
                        onClick={() => actions.onOpenCategory ? actions.onOpenCategory('notifications') : actions.onSelectMailbox({ kind: 'unified', role: 'inbox' })}
                        aria-label={t('now:categoryUnreadLabel', { category: t('mail:categoryNotifications'), count: notifUnread })}
                        className="inline-flex cursor-pointer items-center gap-1.5 rounded-full bg-blue-500/10 px-2.5 py-1 text-xs text-blue-700 transition-colors hover:bg-blue-500/18 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none dark:bg-blue-400/12 dark:text-blue-300 dark:hover:bg-blue-400/20"
                      >
                        <HugeiconsIcon icon={Notification03Icon} className="size-3.5 shrink-0" aria-hidden />
                        <span>{t('mail:categoryNotifications')}</span>
                        <span className="font-semibold tabular-nums">{notifUnread}</span>
                      </button>
                    }
                  />
                  {(actions.onMarkCategoryRead || actions.onArchiveCategory) && (
                    <ContextMenuContent>
                      {actions.onMarkCategoryRead && (
                        <ContextMenuItem onClick={() => actions.onMarkCategoryRead?.('notifications', notifUnread)}>
                          <HugeiconsIcon icon={MailOpen01Icon} className="size-4" aria-hidden />
                          {t('now:categoryMarkRead')}
                        </ContextMenuItem>
                      )}
                      {actions.onArchiveCategory && (
                        <ContextMenuItem onClick={() => actions.onArchiveCategory?.('notifications')}>
                          <HugeiconsIcon icon={Archive03Icon} className="size-4" aria-hidden />
                          {t('now:categoryArchiveAll')}
                        </ContextMenuItem>
                      )}
                    </ContextMenuContent>
                  )}
                </ContextMenu>
              )}
              {newsUnread > 0 && (
                <ContextMenu>
                  <ContextMenuTrigger
                    render={
                      <button
                        type="button"
                        onClick={() => actions.onOpenCategory ? actions.onOpenCategory('newsletters') : actions.onSelectMailbox({ kind: 'unified', role: 'inbox' })}
                        aria-label={t('now:categoryUnreadLabel', { category: t('mail:categoryNewsletters'), count: newsUnread })}
                        className="inline-flex cursor-pointer items-center gap-1.5 rounded-full bg-emerald-500/10 px-2.5 py-1 text-xs text-emerald-700 transition-colors hover:bg-emerald-500/18 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none dark:bg-emerald-400/12 dark:text-emerald-300 dark:hover:bg-emerald-400/20"
                      >
                        <HugeiconsIcon icon={News01Icon} className="size-3.5 shrink-0" aria-hidden />
                        <span>{t('mail:categoryNewsletters')}</span>
                        <span className="font-semibold tabular-nums">{newsUnread}</span>
                      </button>
                    }
                  />
                  {(actions.onMarkCategoryRead || actions.onArchiveCategory) && (
                    <ContextMenuContent>
                      {actions.onMarkCategoryRead && (
                        <ContextMenuItem onClick={() => actions.onMarkCategoryRead?.('newsletters', newsUnread)}>
                          <HugeiconsIcon icon={MailOpen01Icon} className="size-4" aria-hidden />
                          {t('now:categoryMarkRead')}
                        </ContextMenuItem>
                      )}
                      {actions.onArchiveCategory && (
                        <ContextMenuItem onClick={() => actions.onArchiveCategory?.('newsletters')}>
                          <HugeiconsIcon icon={Archive03Icon} className="size-4" aria-hidden />
                          {t('now:categoryArchiveAll')}
                        </ContextMenuItem>
                      )}
                    </ContextMenuContent>
                  )}
                </ContextMenu>
              )}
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
