import { useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { File01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { ReplyIcon } from '@/features/mail/mail-action-icons'
import { t } from '@/i18n'
import type { AwaitingReplyItem } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { AccountBar, AccountTag } from '@/features/accounts/account-mark'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { displayName } from '@/features/mail/format'
import { SenderAvatar } from '@/features/mail/sender-avatar'
import { SnoozePopover } from '@/features/mail/snooze-picker'
import { canSnoozeEmail } from '@/features/mail/use-snooze-email'
import { openIntent } from '@/features/outbox/use-compose'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { relativeTime } from '../relative-time'
import type { NowRenderEnv } from './types'

function ReplyRow({ entry, env }: { entry: AwaitingReplyItem; env: NowRenderEnv }) {
  const { email, draftId } = entry
  const { language, minute, folders, accountsById, mailboxLabel = 'name', weekStartsOn, client, mailActions, actions } = env
  const contactDirectory = useContactDirectory()
  const [snoozeOpen, setSnoozeOpen] = useState(false)
  const from = withContactName(contactDirectory, email.from)
  const subject = email.subject || t('mail:noSubject')
  const multiAccount = (accountsById?.size ?? 0) > 1
  const owner = multiAccount ? accountsById?.get(email.accountId) : undefined
  const ownerName = owner ? (owner.displayName || owner.emailAddress) : undefined
  const showBar = mailboxLabel === 'bar' && Boolean(owner?.color)
  const showInlineName = mailboxLabel === 'name' && Boolean(owner)
  const showIconBadge = mailboxLabel === 'icon' && Boolean(owner)
  const canSnooze = Boolean(mailActions?.snooze) && canSnoozeEmail(email, folders)
  const busy = Boolean(mailActions?.busy.has(email.id) || mailActions?.snoozeBusy)

  return (
    <div
      className={cn(
        'group/reply-row relative flex items-center rounded-lg transition-colors duration-150 hover:bg-foreground/5 focus-within:bg-foreground/5 motion-reduce:transition-none',
        snoozeOpen && 'bg-foreground/5',
      )}
    >
      {showBar && owner && (
        <AccountBar
          data-slot="mailbox-bar"
          color={owner.color}
          title={ownerName}
          className="pointer-events-none absolute top-1/2 left-0.5 h-[56%] w-[3px] -translate-y-1/2"
        />
      )}
      <button
        type="button"
        onClick={() => actions.onOpenEmail(email)}
        className="flex w-full items-center gap-3 rounded-lg px-3 py-2 text-left text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        {showIconBadge && owner ? (
          <span className="relative shrink-0">
            <SenderAvatar sender={from} accountId={email.accountId} size="sm" />
            <span
              role="img"
              aria-label={t('mail:mailboxLabel', { name: ownerName })}
              title={ownerName}
              className="absolute -right-1 -bottom-1 inline-flex items-center justify-center rounded-full bg-background p-px"
            >
              <AccountAvatar
                accountId={owner.id}
                displayName={owner.displayName}
                color={owner.color}
                providerId={owner.providerId}
                useProviderIcon={owner.useProviderIcon}
                icon={owner.icon}
                className="size-[16px] text-[8px]"
              />
            </span>
          </span>
        ) : (
          <SenderAvatar sender={from} accountId={email.accountId} size="sm" />
        )}
        <span className="flex min-w-0 flex-1 flex-col sm:flex-row sm:items-center sm:gap-3">
          <span className="flex min-w-0 items-center gap-1.5 overflow-hidden sm:w-40 sm:shrink-0">
            <span className="min-w-0 flex-1 truncate font-medium">{displayName(from)}</span>
            {showInlineName && owner && (
              <AccountTag name={owner.displayName} color={owner.color} title={ownerName} variant="inline" className="min-w-0 max-w-20 shrink overflow-hidden" />
            )}
          </span>
          {showBar && ownerName && <span className="sr-only">{t('mail:mailboxLabel', { name: ownerName })}</span>}
          <span className="flex min-w-0 flex-1 items-center gap-1.5">
            {draftId && (
              <span
                data-slot="now-reply-draft-badge"
                className="inline-flex shrink-0 items-center gap-1 rounded-sm bg-foreground/8 px-1.5 py-px text-[11px] font-medium text-foreground/80"
              >
                <HugeiconsIcon icon={File01Icon} className="size-3" aria-hidden />
                {t('now:replyDraftBadge')}
              </span>
            )}
            <span className="min-w-0 truncate text-muted-foreground">{subject}</span>
          </span>
        </span>
        <span
          className={cn(
            'shrink-0 text-xs text-muted-foreground transition-opacity duration-150 group-focus-within/reply-row:opacity-0 group-hover/reply-row:opacity-0 motion-reduce:transition-none',
            snoozeOpen && 'opacity-0',
          )}
        >
          {relativeTime(email.receivedAt, language, minute)}
        </span>
      </button>
      <div
        data-slot="now-reply-actions"
        className={cn(
          'pointer-events-none absolute inset-y-0 right-1.5 flex items-center gap-0.5 rounded-r-lg bg-gradient-to-r from-transparent via-[color-mix(in_oklab,var(--foreground)_5%,var(--background))] via-20% to-[color-mix(in_oklab,var(--foreground)_5%,var(--background))] pr-0.5 pl-6 opacity-0 transition-opacity duration-150 group-focus-within/reply-row:pointer-events-auto group-focus-within/reply-row:opacity-100 group-hover/reply-row:pointer-events-auto group-hover/reply-row:opacity-100 motion-reduce:transition-none',
          snoozeOpen && 'pointer-events-auto opacity-100',
        )}
      >
        {(draftId && actions.onOpenDraft) || actions.onReplyEmail ? (
          <IconButton
            label={draftId ? t('now:replyContinueDraft') : t('now:replyNow')}
            size="icon-xs"
            disabled={busy}
            className="text-muted-foreground hover:text-foreground"
            onClick={(event) => {
              event.stopPropagation()
              if (draftId && actions.onOpenDraft) actions.onOpenDraft(draftId, openIntent(event))
              else actions.onReplyEmail?.(email.id, openIntent(event))
            }}
          >
            <HugeiconsIcon icon={draftId ? File01Icon : ReplyIcon} className="size-3.5" aria-hidden />
          </IconButton>
        ) : null}
        {canSnooze && (
          <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={email.id}>
            <SnoozePopover
              disabled={busy}
              weekStartsOn={weekStartsOn}
              buttonSize="icon-xs"
              buttonClassName="text-muted-foreground hover:text-foreground"
              open={snoozeOpen}
              onOpenChange={setSnoozeOpen}
              onPick={(until) => mailActions?.snooze?.(email, until)}
            />
          </FailureBoundary>
        )}
        {actions.onDismissReply && (
          <IconButton
            label={t('now:replyDismiss')}
            size="icon-xs"
            disabled={busy}
            className="text-muted-foreground hover:text-foreground"
            onClick={(event) => { event.stopPropagation(); actions.onDismissReply?.(email.id) }}
          >
            <HugeiconsIcon icon={Tick02Icon} className="size-3.5" aria-hidden />
          </IconButton>
        )}
      </div>
    </div>
  )
}

export function RepliesView({ env }: { env: NowRenderEnv }) {
  const items = env.data.awaitingReplies ?? []
  if (items.length === 0) return null
  return (
    <ul data-slot="now-awaiting-replies" className="flex flex-col">
      {items.map((entry) => (
        <li key={entry.email.id}>
          <ReplyRow entry={entry} env={env} />
        </li>
      ))}
    </ul>
  )
}
