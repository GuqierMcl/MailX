import { useContext, useMemo } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { File01Icon, FilterHorizontalIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { Account, Contact, Draft, EmailSummary, Folder, MailCategoryDef, MailRule, Template } from '@/generated/accounts'
import { AccountTag } from '@/features/accounts/account-mark'
import { subjectForDisplay, templatePreviewText } from '@/features/composer/template-variables'
import { useContactDirectory } from '@/features/contacts/contact-directory'
import { categoryDisplayName, categoryIconElement, hasAutoRuleContent } from '@/features/mail/category-utils'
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
import { useTemplates } from '@/features/settings/template-queries'
import { composeKeys, contactKeys, ruleKeys } from '@/lib/query-client'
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

function DraftRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  useTranslation()
  const draftQuery = useQuery({
    queryKey: [...composeKeys.drafts(), id],
    queryFn: () => env.client.getDraft(id),
    staleTime: 5_000,
    retry: false,
  })
  const draft: Draft | undefined = draftQuery.data
  if (!draft) {
    if (draftQuery.isPending && block) return <div aria-hidden data-slot="ref-card-placeholder" className="h-14 rounded-lg bg-muted/50" />
    return <Plain label={label} block={block} />
  }
  const subject = draft.subject.trim() || t('mail:noSubject')
  const recipients = draft.to.map((to) => displayName(to)).join(t('ai:chat.confirm.change.separator'))
  const account: Account | undefined = env.accounts.find((item) => item.id === draft.accountId)
  const originLabel = draft.origin === 'ai'
    ? t('ai:chat.draftBy')
    : draft.origin === 'mcp'
      ? t('ai:chat.draftByMcp')
      : null
  const open = () => env.onOpenDraft(draft.id)
  const aria = t('ai:chat.openDraftNamed', { subject })
  if (block) {
    return (
      <button type="button" aria-label={aria} onClick={open} className={cn(cardClass, 'flex-col items-stretch gap-1 py-2.5')}>
        <span className="flex min-w-0 items-center gap-2">
          <HugeiconsIcon icon={File01Icon} aria-hidden strokeWidth={2} className="size-4 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1 truncate font-medium">{subject}</span>
          {originLabel && (
            <span className="shrink-0 rounded-full bg-muted px-1.5 py-px text-[10px] text-muted-foreground">
              {originLabel}
            </span>
          )}
          {account && (
            <AccountTag variant="inline" name={account.displayName} color={account.color} title={account.emailAddress} className="max-w-32 shrink-0" />
          )}
        </span>
        <span className="block truncate pl-6 text-xs text-muted-foreground">
          {recipients || t('ai:chat.noRecipients')}
        </span>
      </button>
    )
  }
  return (
    <button type="button" aria-label={aria} onClick={open} className={cn(chipClass, 'pl-1.5')}>
      <HugeiconsIcon icon={File01Icon} aria-hidden strokeWidth={2} className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="truncate">{subject}</span>
    </button>
  )
}

function ContactRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  useTranslation()
  const openContact = env.onOpenContact
  const directory = useContactDirectory()
  const contactsQuery = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => env.client.listContacts(),
    enabled: Boolean(openContact) && !directory.ready,
    staleTime: 30_000,
    retry: false,
  })
  if (!openContact) return <Plain label={label} block={block} />
  const contacts: readonly Contact[] = directory.ready ? directory.contacts : (contactsQuery.data ?? [])
  const contact = contacts.find((item) => item.id === id)
  if (!contact) {
    if (!directory.ready && contactsQuery.isPending && block) {
      return <div aria-hidden data-slot="ref-card-placeholder" className="h-12 rounded-lg bg-muted/50" />
    }
    return <Plain label={label} block={block} />
  }
  const primaryEmail = contact.emails.find((e) => e.isPrimary)?.address ?? contact.emails[0]?.address ?? ''
  const name = contact.displayName.trim() || primaryEmail
  if (!name) return <Plain label={label} block={block} />
  const avatarSender = { name: contact.displayName.trim() || null, address: primaryEmail || name }
  const avatarAccountId = env.accounts.find((item) => item.authentication.kind !== 'local')?.id ?? ''
  const open = () => openContact(contact.id)
  const aria = t('ai:chat.openContactNamed', { name })
  if (block) {
    const roleParts = [contact.title?.trim(), contact.company?.trim()].filter(Boolean)
    const detail = [
      roleParts.join(' · '),
      primaryEmail && primaryEmail !== name ? primaryEmail : '',
    ].filter(Boolean).join(' · ')
    return (
      <button type="button" aria-label={aria} onClick={open} className={cn(cardClass, 'gap-2.5 py-2')}>
        <SenderAvatar sender={avatarSender} accountId={avatarAccountId} size="sm" className="size-7 shrink-0 text-xs" />
        <span className="min-w-0 flex-1 text-left">
          <span className="block truncate font-medium">{name}</span>
          {detail && <span className="block truncate text-xs text-muted-foreground">{detail}</span>}
        </span>
      </button>
    )
  }
  return (
    <button type="button" aria-label={aria} onClick={open} className={chipClass}>
      <SenderAvatar sender={avatarSender} accountId={avatarAccountId} size="sm" className="size-3.5 text-[7px]" />
      <span className="truncate">{name}</span>
    </button>
  )
}

function CategoryRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  useTranslation(['ai', 'mail', 'settings'])
  const { categoriesById, isPending } = useMailCategories(env.client)
  const category: MailCategoryDef | undefined = categoriesById.get(id)
  if (!category) {
    if (isPending && block) return <div aria-hidden data-slot="ref-card-placeholder" className="h-12 rounded-lg bg-muted/50" />
    return <Plain label={label} block={block} />
  }
  const name = categoryDisplayName(category)
  const Icon = categoryIconElement(category.icon)
  const hasAuto = hasAutoRuleContent(category.autoRule)
  const open = () => {
    if (env.onOpenCategory) env.onOpenCategory(category.id)
    else requestSettings({ section: 'categories', anchor: `category:${category.id}` })
  }
  const aria = t('ai:chat.openCategoryNamed', { name })
  if (block) {
    const autoParts = category.autoRule
      ? [...category.autoRule.sendersAndDomains, ...category.autoRule.subjectKeywords].slice(0, 4)
      : []
    const detail = autoParts.join(' · ')
    return (
      <button
        type="button"
        aria-label={aria}
        onClick={open}
        className={cn(cardClass, 'flex-col items-stretch gap-1 py-2.5', !category.enabled && 'opacity-70')}
      >
        <span className="flex min-w-0 items-center gap-2">
          <span
            className="flex size-5 shrink-0 items-center justify-center rounded-md"
            style={{ backgroundColor: `${category.color}18`, color: category.color }}
          >
            <HugeiconsIcon icon={Icon} aria-hidden strokeWidth={2} className="size-3.5" />
          </span>
          <span className="min-w-0 flex-1 truncate font-medium">{name}</span>
          {!category.enabled && (
            <span className="shrink-0 rounded-full bg-muted px-1.5 py-px text-[10px] text-muted-foreground">
              {t('ai:chat.categoryDisabled')}
            </span>
          )}
          {hasAuto && (
            <span className="shrink-0 rounded-full bg-emerald-500/12 px-1.5 py-px text-[10px] text-emerald-700 dark:text-emerald-400">
              {t('settings:categoryAutoRuleBadge')}
            </span>
          )}
          {category.inboxTotalCount > 0 && (
            <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
              {t('mail:categoryInboxCount', { count: category.inboxTotalCount })}
            </span>
          )}
        </span>
        {detail && (
          <span className="block truncate pl-7 text-xs text-muted-foreground" title={detail}>
            {detail}
          </span>
        )}
      </button>
    )
  }
  return (
    <button type="button" aria-label={aria} onClick={open} className={cn(chipClass, 'pl-1.5', !category.enabled && 'opacity-70')}>
      <HugeiconsIcon icon={Icon} aria-hidden strokeWidth={2} className="size-3.5 shrink-0" style={{ color: category.color }} />
      <span className="truncate">{name}</span>
    </button>
  )
}

function TemplateRef({ env, id, label, block }: RefProps & { env: ChatEnv }) {
  useTranslation(['ai', 'settings'])
  const templatesQuery = useTemplates(env.client)
  const template: Template | undefined = templatesQuery.data?.templates.find((item) => item.id === id)
  if (!template) {
    if (templatesQuery.isPending && block) return <div aria-hidden data-slot="ref-card-placeholder" className="h-12 rounded-lg bg-muted/50" />
    return <Plain label={label} block={block} />
  }
  const open = () => {
    if (env.onOpenTemplate) env.onOpenTemplate(template.id)
    else requestSettings({ section: 'compose', anchor: `template:${template.id}` })
  }
  const aria = t('ai:chat.openTemplateNamed', { name: template.name })
  if (block) {
    const subject = subjectForDisplay(template.subject).replace(/\{([^{}]+)\}/g, '[$1]').trim()
    const body = templatePreviewText(template.bodyHtml).trim()
    const detail = [subject, body].filter(Boolean).join(' · ')
    return (
      <button
        type="button"
        aria-label={aria}
        onClick={open}
        className={cn(cardClass, 'flex-col items-stretch gap-1 py-2.5')}
      >
        <span className="flex min-w-0 items-center gap-2">
          <HugeiconsIcon icon={File01Icon} aria-hidden strokeWidth={2} className="size-4 shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1 truncate font-medium">{template.name}</span>
          {template.attachments.length > 0 && (
            <span className="shrink-0 text-xs text-muted-foreground">
              {t('settings:templatesAttachmentCount', { count: template.attachments.length })}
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
    <button type="button" aria-label={aria} onClick={open} className={cn(chipClass, 'pl-1.5')}>
      <HugeiconsIcon icon={File01Icon} aria-hidden strokeWidth={2} className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="truncate">{template.name}</span>
    </button>
  )
}

/**
 * A `mailx://` link in a reply (ai-chat-ui.md 4.2): a card when it stands alone on its line, a small chip
 * inside a sentence. The words come from local data, never from the model's label, which is only the
 * fallback when the mail, folder, draft, contact, rule, category, or template is not here. Outside a chat there is nothing to open, so it is plain text.
 */
export function RefView({ kind, id, label, block }: { kind: RefKind } & RefProps) {
  const env = useContext(ChatEnvContext)
  if (!env) return <Plain label={label} block={block} />
  if (kind === 'email') return <EmailRef env={env} id={id} label={label} block={block} />
  if (kind === 'folder') return <FolderRef env={env} id={id} label={label} block={block} />
  if (kind === 'draft') return <DraftRef env={env} id={id} label={label} block={block} />
  if (kind === 'contact') return <ContactRef env={env} id={id} label={label} block={block} />
  if (kind === 'category') return <CategoryRef env={env} id={id} label={label} block={block} />
  if (kind === 'template') return <TemplateRef env={env} id={id} label={label} block={block} />
  return <RuleRef env={env} id={id} label={label} block={block} />
}
