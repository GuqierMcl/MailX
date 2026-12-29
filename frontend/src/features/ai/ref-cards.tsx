import { useContext, useMemo } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { FilterHorizontalIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { Account, EmailSummary, Folder, MailRule } from '@/generated/accounts'
import { AccountTag } from '@/features/accounts/account-mark'
import { displayName } from '@/features/mail/format'
import { countedUnread } from '@/features/mail/folder-tree'
import { folderLabel } from '@/features/mail/mailbox'
import { SenderAvatar } from '@/features/mail/sender-avatar'
import { ROLE_ICONS } from '@/features/mail/sidebar-shared'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import { useMailTags } from '@/features/mail/use-mail-tags'
import { useMinuteClock } from '@/features/now/visit'
import { MailRowCard, cardClass } from '@/features/now/mail-row-card'
import { summarizeRuleActions, summarizeRuleConditions } from '@/features/settings/rule-summary'
import { requestSettings } from '@/features/settings/settings-requests'
import { ruleKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import type { RefKind } from './markdown'
import { ChatEnvContext, type ChatEnv } from './chat-env'
import { useAssistantEmail } from './use-assistant-email'

type RefProps = { id: string; label: string; block: boolean }

/** What a reference falls back to when its target is not here: the model's own words, no link. */
function Plain({ label, block }: { label: string; block: boolean }) {
  return block ? <p>{label}</p> : <>{label}</>
}

const chipClass = 'inline-flex max-w-64 items-center gap-1 rounded-full bg-muted/60 py-px pr-2 pl-1 align-middle text-[0.875em] leading-snug text-foreground outline-none hover:bg-foreground/8 focus-visible:ring-2 focus-visible:ring-ring'

function EmailRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  const { i18n } = useTranslation()
  const email = useAssistantEmail(env.client, id)
  const minute = useMinuteClock()
  const summary: EmailSummary | undefined = email.data?.summary
  if (!summary) {
    // Still loading: a block holds its place with the card's own fill and height, so the reply neither jumps nor flashes; a chip is just its words.
    if (email.isPending && block) return <div aria-hidden data-slot="ref-card-placeholder" className="h-10 rounded-lg bg-muted/50" />
    return <Plain label={label} block={block} />
  }
  const open = () => env.onOpenEmail({ id: summary.id, accountId: summary.accountId })
  const name = t('ai:chat.openEmailNamed', { subject: summary.subject || t('mail:noSubject') })
  if (block) {
    return <MailRowCard email={summary} language={i18n.language} now={minute} unread={!summary.isRead} card onOpen={open} label={name} />
  }
  return (
    <button type="button" aria-label={name} onClick={open} className={chipClass}>
      <SenderAvatar sender={summary.from} accountId={summary.accountId} size="sm" className="size-3.5 text-[7px]" />
      <span className="truncate">{summary.subject || displayName(summary.from)}</span>
    </button>
  )
}

function FolderRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  useTranslation()
  const folder: Folder | undefined = env.folders.find((item) => item.id === id && item.selectable)
  if (!folder) return <Plain label={label} block={block} />
  const account: Account | undefined = env.accounts.find((item) => item.id === folder.accountId)
  const name = folderLabel(folder)
  const unread = countedUnread(folder)
  const open = () => env.onOpenFolder(folder)
  const aria = t('ai:chat.openFolderNamed', { name })
  if (block) {
    return (
      <button type="button" aria-label={aria} onClick={open} className={cardClass}>
        <HugeiconsIcon icon={ROLE_ICONS[folder.role]} aria-hidden strokeWidth={2} className="size-5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate font-medium">{name}</span>
        {account && (
          <AccountTag variant="inline" name={account.displayName} color={account.color} title={account.emailAddress} className="max-w-36 shrink-0" />
        )}
        {folder.countsKnown && unread > 0 && <span className="shrink-0 text-xs text-muted-foreground tabular-nums" title={t('ai:chat.folderUnread', { count: unread })}>{unread}</span>}
      </button>
    )
  }
  return (
    <button type="button" aria-label={aria} onClick={open} className={cn(chipClass, 'pl-1.5')}>
      <HugeiconsIcon icon={ROLE_ICONS[folder.role]} aria-hidden strokeWidth={2} className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="truncate">{name}</span>
    </button>
  )
}

function RuleRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  useTranslation(['ai', 'settings'])
  const rulesQuery = useQuery({
    queryKey: ruleKeys.list(),
    queryFn: () => env.client.listMailRules(),
    staleTime: 10_000,
    retry: false,
  })
  const { tags } = useMailTags(env.client)
  const { categoriesById } = useMailCategories(env.client)
  const tagsById = useMemo(() => new Map(tags.map((item) => [item.id, item])), [tags])
  const rule: MailRule | undefined = rulesQuery.data?.find((item) => item.id === id)
  if (!rule) {
    if (rulesQuery.isPending && block) return <div aria-hidden data-slot="ref-card-placeholder" className="h-14 rounded-lg bg-muted/50" />
    return <Plain label={label} block={block} />
  }
  const account: Account | undefined = rule.accountId
    ? env.accounts.find((item) => item.id === rule.accountId)
    : undefined
  const open = () => {
    if (env.onOpenRule) env.onOpenRule(rule.id)
    else requestSettings({ section: 'contacts', contactsTab: 'incoming', anchor: `rule:${rule.id}` })
  }
  const aria = t('ai:chat.openRuleNamed', { name: rule.name })
  if (block) {
    const condSummary = summarizeRuleConditions(rule.conditions, rule.matchMode)
    const actionSummary = summarizeRuleActions(rule, tagsById, categoriesById).join(' · ')
    const detail = [condSummary, actionSummary].filter(Boolean).join(' → ')
    return (
      <button
        type="button"
        aria-label={aria}
        onClick={open}
        className={cn(cardClass, 'flex-col items-stretch gap-1 py-2.5', !rule.enabled && 'opacity-70')}
      >
        <span className="flex min-w-0 items-center gap-2">
          <HugeiconsIcon icon={FilterHorizontalIcon} aria-hidden strokeWidth={2} className="size-4 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1 truncate font-medium">{rule.name}</span>
          {!rule.enabled && (
            <span className="shrink-0 rounded-full bg-muted px-1.5 py-px text-[10px] text-muted-foreground">
              {t('ai:chat.ruleDisabled')}
            </span>
          )}
          {account ? (
            <AccountTag variant="inline" name={account.displayName} color={account.color} title={account.emailAddress} className="max-w-32 shrink-0" />
          ) : (
            <span className="shrink-0 text-xs text-muted-foreground">
              {t(rule.accountId === null ? 'settings:mailRulesScopeAll' : 'settings:mailRulesScopeUnknown')}
            </span>
          )}
        </span>
        {detail && (
          <span className="block truncate pl-6 text-xs text-muted-foreground" title={detail}>
            {detail}
          </span>
        )}
      </button>
    )
  }
  return (
    <button type="button" aria-label={aria} onClick={open} className={cn(chipClass, 'pl-1.5', !rule.enabled && 'opacity-70')}>
      <HugeiconsIcon icon={FilterHorizontalIcon} aria-hidden strokeWidth={2} className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="truncate">{rule.name}</span>
    </button>
  )
}

/**
 * A `mailx://` link in a reply (ai-chat-ui.md 4.2): a card when it stands alone on its line, a small chip
 * inside a sentence. The words come from local data, never from the model's label, which is only the
 * fallback when the mail, folder, or rule is not here. Outside a chat there is nothing to open, so it is plain text.
 */
export function RefView({ kind, id, label, block }: { kind: RefKind } & RefProps) {
  const env = useContext(ChatEnvContext)
  if (!env) return <Plain label={label} block={block} />
  if (kind === 'email') return <EmailRef env={env} id={id} label={label} block={block} />
  if (kind === 'folder') return <FolderRef env={env} id={id} label={label} block={block} />
  return <RuleRef env={env} id={id} label={label} block={block} />
}
