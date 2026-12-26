import { useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Archive03Icon, FlashIcon, MailOpen01Icon, StarIcon, Tick02Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { Account, EmailSummary, MailTag, MailboxLabel, TagIndicatorStyle, UiArea, WeekStartsOn } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import { cn } from '@/lib/utils'
import { SenderAvatar } from '@/features/mail/sender-avatar'
import { SnoozePopover } from '@/features/mail/snooze-picker'
import { EmailRowTags } from '@/features/mail/tag-badge'
import { displayName } from '@/features/mail/format'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { relativeTime } from './relative-time'

const rowBase = 'flex w-full items-center gap-3 rounded-lg px-3 py-2 text-left text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring'

/** A row of the Now page's lists: no fill until hovered, a ring for the keyboard, no border. */
export const rowClass = `${rowBase} hover:bg-foreground/5`

/**
 * The same row standing alone, as a card in an assistant reply: a faint fill at rest so it reads as one
 * thing among the text, a little deeper on hover and a slight press. Still no border (ui-design.md).
 */
export const cardClass = `${rowBase} bg-[color-mix(in_oklab,var(--muted)_65%,var(--background))] transition-[background-color,scale] duration-150 ease-out hover:bg-muted active:scale-[0.99] motion-reduce:transition-none motion-reduce:active:scale-100`

export type MailRowQuickActions = {
  onMarkRead: () => void
  onToggleStar: () => void
  onArchive?: () => void
  onSnooze?: (until: Date) => void
  onAcknowledgeSnooze?: () => void
  busy?: boolean
}

function MailboxAvatar({
  sender,
  emailAccountId,
  account,
  mailboxLabel,
}: {
  sender: EmailSummary['from']
  emailAccountId: string
  account?: Account
  mailboxLabel: MailboxLabel
}) {
  if (mailboxLabel === 'icon' && account) {
    const mailboxName = account.displayName || account.emailAddress
    return (
      <span className="relative shrink-0">
        <SenderAvatar sender={sender} accountId={emailAccountId} size="sm" />
        <span
          role="img"
          aria-label={t('mail:mailboxLabel', { name: mailboxName })}
          title={mailboxName}
          className="absolute -right-1 -bottom-1 inline-flex items-center justify-center rounded-full bg-background p-px"
        >
          <AccountAvatar
            accountId={account.id}
            displayName={account.displayName}
            color={account.color}
            providerId={account.providerId}
            useProviderIcon={account.useProviderIcon}
            icon={account.icon}
            className="size-[16px] text-[8px]"
          />
        </span>
      </span>
    )
  }
  return <SenderAvatar sender={sender} accountId={emailAccountId} size="sm" />
}

/**
 * One mail as a row: sender avatar, sender, subject and how long ago. The Now page's unread list and the
 * mail cards in the assistant's replies share it (`card` gives it the card fill). `isNew` adds the "new" tag; `unread` a dot before the time.
 * When `quickActions` is provided, hovering or focusing the row reveals inline star, mark-read, archive and snooze controls.
 */
export function MailRowCard({ email, language, now, account, accountColor = null, accountName, mailboxLabel = 'bar', tagIndicator = 'dotAndName', tagsById, weekStartsOn, onReportFailure, isNew = false, unread = false, card = false, quickActions, onOpen, label, className }: {
  email: EmailSummary
  language: string
  now: number
  /** Full owning account in multi-account views; enables `name` / `bar` / `icon` mailbox labels. */
  account?: Account
  accountColor?: string | null
  accountName?: string
  mailboxLabel?: MailboxLabel
  tagIndicator?: TagIndicatorStyle
  tagsById?: ReadonlyMap<string, MailTag>
  weekStartsOn?: WeekStartsOn
  onReportFailure?: (area: UiArea) => void
  isNew?: boolean
  unread?: boolean
  /** Stands alone (an assistant reply) rather than in a list. */
  card?: boolean
  quickActions?: MailRowQuickActions
  onOpen: (email: EmailSummary) => void
  /** The accessible name, when the visible words are not enough. */
  label?: string
  className?: string
}) {
  const contactDirectory = useContactDirectory()
  const [snoozeOpen, setSnoozeOpen] = useState(false)
  const from = withContactName(contactDirectory, email.from)
  const subject = email.subject || t('mail:noSubject')
  const resolvedColor = account ? account.color : accountColor
  const resolvedName = account ? (account.displayName || account.emailAddress) : accountName
  const showBar = mailboxLabel === 'bar' && Boolean(resolvedColor)
  const showInlineName = mailboxLabel === 'name' && Boolean(account)
  const senderBlock = (
    <span className="flex min-w-0 flex-1 flex-col sm:flex-row sm:items-center sm:gap-3">
      <span className="flex min-w-0 items-center gap-1.5 overflow-hidden sm:w-40 sm:shrink-0">
        <span className="min-w-0 flex-1 truncate font-medium">{displayName(from)}</span>
        {showInlineName && account && (
          <AccountTag name={account.displayName} color={account.color} title={resolvedName} variant="inline" className="min-w-0 max-w-20 shrink overflow-hidden" />
        )}
      </span>
      {showBar && resolvedName && <span className="sr-only">{t('mail:mailboxLabel', { name: resolvedName })}</span>}
      <span className="flex min-w-0 flex-1 items-center gap-1.5">
        {email.isPriority && !email.isBlocked && <HugeiconsIcon icon={FlashIcon} aria-label={t('mail:prioritySender')} className="size-3.5 shrink-0 text-amber-600/80 dark:text-amber-400/80" />}
        {email.isStarred && <HugeiconsIcon icon={StarIcon} aria-label={t('mail:starred')} fill="currentColor" className="size-3.5 shrink-0 text-amber-500" />}
        {tagsById && (email.tagIds?.length ?? 0) > 0 && (
          <FailureBoundary area="readingPane" onFailure={onReportFailure} resetKey={email.id}>
            <EmailRowTags tagIds={email.tagIds} tagsById={tagsById} style={tagIndicator} />
          </FailureBoundary>
        )}
        <span className="min-w-0 truncate text-muted-foreground">{subject}</span>
      </span>
    </span>
  )

  if (!quickActions) {
    return (
      <button type="button" aria-label={label} onClick={() => onOpen(email)} className={cn('relative', card ? cardClass : rowClass, className)}>
        {showBar && (
          <AccountBar data-slot="mailbox-bar" color={resolvedColor} title={resolvedName} className="pointer-events-none absolute top-1/2 left-0.5 h-[56%] w-[3px] -translate-y-1/2" />
        )}
        <MailboxAvatar sender={from} emailAccountId={email.accountId} account={account} mailboxLabel={mailboxLabel} />
        {senderBlock}
        {isNew && <span data-slot="now-new-tag" className="shrink-0 rounded-sm bg-foreground/5 px-1.5 py-px text-[11px] text-muted-foreground">{t('now:newTag')}</span>}
        {unread && <span data-slot="unread-dot" aria-hidden className="size-1.5 shrink-0 rounded-full bg-primary" />}
        <span className="shrink-0 text-xs text-muted-foreground">{relativeTime(email.receivedAt, language, now)}</span>
      </button>
    )
  }

  return (
    <div
      className={cn(
        'group/row relative flex items-center rounded-lg transition-colors duration-150 hover:bg-foreground/5 focus-within:bg-foreground/5 motion-reduce:transition-none',
        snoozeOpen && 'bg-foreground/5',
        className,
      )}
    >
      {showBar && (
        <AccountBar data-slot="mailbox-bar" color={resolvedColor} title={resolvedName} className="pointer-events-none absolute top-1/2 left-0.5 h-[56%] w-[3px] -translate-y-1/2" />
      )}
      <button
        type="button"
        aria-label={label}
        onClick={() => onOpen(email)}
        className={cn(rowBase, 'hover:bg-transparent')}
      >
        <MailboxAvatar sender={from} emailAccountId={email.accountId} account={account} mailboxLabel={mailboxLabel} />
        {senderBlock}
        <span
          className={cn(
            'flex shrink-0 items-center gap-2 transition-opacity duration-150 group-focus-within/row:opacity-0 group-hover/row:opacity-0 motion-reduce:transition-none',
            snoozeOpen && 'opacity-0',
          )}
        >
          {isNew && <span data-slot="now-new-tag" className="shrink-0 rounded-sm bg-foreground/5 px-1.5 py-px text-[11px] text-muted-foreground">{t('now:newTag')}</span>}
          {unread && <span data-slot="unread-dot" aria-hidden className="size-1.5 shrink-0 rounded-full bg-primary" />}
          <span className="shrink-0 text-xs text-muted-foreground">{relativeTime(email.receivedAt, language, now)}</span>
        </span>
      </button>
      <div
        data-slot="now-row-actions"
        className={cn(
          'pointer-events-none absolute inset-y-0 right-1.5 flex items-center gap-0.5 rounded-r-lg bg-gradient-to-r from-transparent via-[color-mix(in_oklab,var(--foreground)_5%,var(--background))] via-20% to-[color-mix(in_oklab,var(--foreground)_5%,var(--background))] pr-0.5 pl-6 opacity-0 transition-opacity duration-150 group-focus-within/row:pointer-events-auto group-focus-within/row:opacity-100 group-hover/row:pointer-events-auto group-hover/row:opacity-100 motion-reduce:transition-none',
          snoozeOpen && 'pointer-events-auto opacity-100',
        )}
      >
        {quickActions.onAcknowledgeSnooze && (
          <IconButton
            label={t('now:snoozeAcknowledge')}
            size="icon-xs"
            disabled={quickActions.busy}
            className="text-muted-foreground hover:text-foreground"
            onClick={(event) => { event.stopPropagation(); quickActions.onAcknowledgeSnooze?.() }}
          >
            <HugeiconsIcon icon={Tick02Icon} className="size-3.5" />
          </IconButton>
        )}
        <IconButton
          label={email.isStarred ? t('mail:unstar') : t('mail:star')}
          size="icon-xs"
          disabled={quickActions.busy}
          aria-pressed={email.isStarred}
          className={cn('text-muted-foreground hover:text-foreground', email.isStarred && 'text-amber-500 hover:text-amber-500')}
          onClick={(event) => { event.stopPropagation(); quickActions.onToggleStar() }}
        >
          <HugeiconsIcon icon={StarIcon} fill={email.isStarred ? 'currentColor' : 'none'} className="size-3.5" />
        </IconButton>
        <IconButton
          label={email.isRead ? t('mail:markUnread') : t('mail:markRead')}
          size="icon-xs"
          disabled={quickActions.busy}
          className="text-muted-foreground hover:text-foreground"
          onClick={(event) => { event.stopPropagation(); quickActions.onMarkRead() }}
        >
          <HugeiconsIcon icon={MailOpen01Icon} className="size-3.5" />
        </IconButton>
        {quickActions.onSnooze && (
          <SnoozePopover
            disabled={quickActions.busy}
            weekStartsOn={weekStartsOn}
            buttonSize="icon-xs"
            buttonClassName="text-muted-foreground hover:text-foreground"
            open={snoozeOpen}
            onOpenChange={setSnoozeOpen}
            onPick={(until) => quickActions.onSnooze?.(until)}
          />
        )}
        {quickActions.onArchive && (
          <IconButton
            label={t('mail:archive')}
            size="icon-xs"
            disabled={quickActions.busy}
            className="text-muted-foreground hover:text-foreground"
            onClick={(event) => { event.stopPropagation(); quickActions.onArchive?.() }}
          >
            <HugeiconsIcon icon={Archive03Icon} className="size-3.5" />
          </IconButton>
        )}
      </div>
    </div>
  )
}
