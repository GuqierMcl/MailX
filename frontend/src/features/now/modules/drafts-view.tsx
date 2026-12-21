import { HugeiconsIcon } from '@hugeicons/react'
import { File01Icon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { Account, DraftSummary } from '@/generated/accounts'
import { AccountBar } from '@/features/accounts/account-mark'
import { displayName } from '@/features/mail/format'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { openIntent } from '@/features/outbox/use-compose'
import { rowClass } from '../mail-row-card'
import { relativeTime } from '../relative-time'
import type { NowRenderEnv } from './types'

const MAX_RECENT_DRAFTS = 3

/** Lists up to three recent unfinished drafts to resume directly, or falls back to the count link. */
export function DraftsView({
  draftCount,
  drafts,
  accountsById,
  language,
  minute,
  actions,
}: {
  draftCount: number
  drafts: DraftSummary[]
  accountsById?: ReadonlyMap<string, Account>
  language: string
  minute: number
  actions: NowRenderEnv['actions']
}) {
  const contactDirectory = useContactDirectory()
  const recent = [...drafts]
    .sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt))
    .slice(0, MAX_RECENT_DRAFTS)

  if (recent.length === 0 || !actions.onOpenDraft) {
    return (
      <ul className="flex flex-col rounded-2xl bg-muted/50 p-1.5">
        <li>
          <button type="button" onClick={() => actions.onSelectMailbox({ kind: 'drafts' })} className={rowClass}>
            <HugeiconsIcon icon={File01Icon} className="size-4 shrink-0 text-muted-foreground" />
            <span className="min-w-0 flex-1 truncate">{t('now:drafts', { count: draftCount })}</span>
          </button>
        </li>
      </ul>
    )
  }

  const multiAccount = (accountsById?.size ?? 0) > 1
  return (
    <div className="flex flex-col gap-1">
      <ul className="flex flex-col rounded-2xl bg-muted/50 p-1.5">
        {recent.map((draft) => {
          const subject = draft.subject.trim() || t('mail:noSubject')
          const firstTo = draft.to[0]
          const recipient = firstTo
            ? t('now:draftTo', { recipient: displayName(withContactName(contactDirectory, firstTo)) })
            : t('now:draftNoRecipients')
          const owner = multiAccount ? accountsById?.get(draft.accountId) : undefined
          return (
            <li key={draft.id}>
              <button
                type="button"
                onClick={(event) => actions.onOpenDraft?.(draft.id, openIntent(event))}
                className={`relative ${rowClass}`}
              >
                {owner?.color && (
                  <AccountBar data-slot="mailbox-bar" color={owner.color} title={owner.displayName} className="pointer-events-none absolute top-1/2 left-0.5 h-[56%] w-[3px] -translate-y-1/2" />
                )}
                {owner && <span className="sr-only">{t('mail:mailboxLabel', { name: owner.displayName || owner.emailAddress })}</span>}
                <HugeiconsIcon icon={File01Icon} className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-medium">{subject}</span>
                  <span className="block truncate text-xs text-muted-foreground">{recipient}</span>
                </span>
                <span className="shrink-0 text-xs text-muted-foreground">{relativeTime(draft.updatedAt, language, minute)}</span>
              </button>
            </li>
          )
        })}
      </ul>
      {draftCount > recent.length && (
        <button
          type="button"
          onClick={() => actions.onSelectMailbox({ kind: 'drafts' })}
          className="self-start rounded-md px-3 py-1 text-xs text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          {t('now:viewAllDrafts', { count: draftCount })}
        </button>
      )}
    </div>
  )
}
