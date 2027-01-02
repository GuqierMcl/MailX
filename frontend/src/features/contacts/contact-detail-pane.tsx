import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { writeClipboardText } from '@/lib/clipboard'
import { supports } from '@/lib/host/capabilities'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  Attachment01Icon,
  Cancel01Icon,
  Copy01Icon,
  Delete02Icon,
  Download04Icon,
  FlashIcon,
  Mail01Icon,
  Notification03Icon,
  PencilEdit02Icon,
  SparklesIcon,
  SquareArrowUpRightIcon,
  SquareLock02Icon,
  StarIcon,
  Tick02Icon,
  UnavailableIcon,
  UserIcon,
  UserMultiple02Icon,
  ViewIcon,
} from '@hugeicons/core-free-icons'
import type {
  Account,
  CollectedContact,
  Contact,
  ContactGroup,
  CorrespondentAttachment,
  EmailSummary,
  FolderRole,
  MailAddress,
  OrganizationPeer,
  UpsertContactInput,
} from '@/generated/accounts'
import { AccountBar } from '@/features/accounts/account-mark'
import { ErrorNotice } from '@/components/error-notice'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import {
  classifyAttachmentVisual,
  isPreviewableImageAttachment,
  middleTruncateFilename,
} from '@/features/mail/attachment-format'
import { ExportActions } from '@/features/attachment-export/actions'
import { AttachmentContextMenu } from '@/features/mail/attachment-context-menu'
import { AttachmentOpenDialog, type PendingAttachmentOpen } from '@/features/mail/attachment-open-dialog'
import { emailQuery, formatListTime, formatSize } from '@/features/mail/format'
import { ImageLightbox, type LightboxImageItem } from '@/features/mail/image-lightbox'
import { GroupingModeSelect } from '@/features/mail/contact-aggregation-dialog'
import { categoryDisplayName, categoryIconElement } from '@/features/mail/category-utils'
import { useMailCategories } from '@/features/mail/use-mail-categories'
import { useSenderRules } from '@/features/mail/use-sender-rules'
import { useOpenPgpState } from '@/features/settings/openpgp-queries'
import { useSettings, useUpdateNotifications } from '@/features/settings/settings-queries'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys, mailKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { ContactAvatar, ContactCardEditor, type ContactEditorInitial } from './contact-card-editor'
import type { ContactActivity } from './contacts-grouping'

type PreviewableCorrespondentAttachment = LightboxImageItem & { item: CorrespondentAttachment }

export function ContactDetailPane({
  client,
  accounts,
  accountIds,
  contact,
  allContacts,
  groups,
  groupNameById,
  activity,
  duplicateCandidates,
  editing,
  editorBusy,
  onStartEdit,
  onCancelEdit,
  onSaveEdit,
  onCreateGroup,
  onDelete,
  onToggleStar,
  onOpenMerge,
  onSelectContactById,
  onSavePeerAsContact,
  onCompose,
  onComposeToGroup,
  onOpenEmail,
  onViewMail,
  onOpenOpenPgpSettings,
}: {
  client: MailxClient
  accounts?: readonly Account[]
  accountIds?: string[]
  contact: Contact
  allContacts: readonly Contact[]
  groups: readonly ContactGroup[]
  groupNameById: ReadonlyMap<string, string>
  activity: ContactActivity | null
  duplicateCandidates: readonly Contact[]
  editing: boolean
  editorBusy: boolean
  onStartEdit: () => void
  onCancelEdit: () => void
  onSaveEdit: (request: UpsertContactInput, options?: { successMessage?: string }) => void
  onCreateGroup: (name: string) => Promise<ContactGroup | null>
  onDelete: () => void
  onToggleStar: () => void
  onOpenMerge: (contacts: Contact[]) => void
  onSelectContactById: (id: string) => void
  onSavePeerAsContact: (peer: OrganizationPeer) => void
  onCompose: (address: string) => void
  onComposeToGroup?: (recipients: MailAddress[]) => void
  onOpenEmail?: (email: EmailSummary, person: { address: string; name: string | null }) => void
  onViewMail: () => void
  onOpenOpenPgpSettings?: () => void
}) {
  const { i18n } = useTranslation('contacts')
  const queryClient = useQueryClient()
  const [copiedAddress, setCopiedAddress] = useState<string | null>(null)
  const [dismissedDuplicateFor, setDismissedDuplicateFor] = useState<string | null>(null)
  const [dismissedSignatureFor, setDismissedSignatureFor] = useState<string | null>(null)
  const copyTimerRef = useRef<number | null>(null)

  useEffect(() => () => {
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
  }, [])

  const addresses = useMemo(() => contact.emails.map((email) => email.address.toLowerCase()), [contact.emails])
  const primary = contact.emails.find((email) => email.isPrimary) ?? contact.emails[0]
  const primaryAddr = primary?.address.toLowerCase() ?? ''

  const missingSignatureFields = !contact.company.trim() || !contact.title.trim() || !contact.phone.trim()
  const signatureQuery = useQuery({
    queryKey: contactKeys.signature(addresses),
    queryFn: () => client.extractContactSignature(addresses),
    enabled: !editing && addresses.length > 0 && missingSignatureFields,
  })

  const orgPeersQuery = useQuery({
    queryKey: contactKeys.orgPeers(addresses, contact.company.trim() || null, accountIds),
    queryFn: () => client.listOrganizationPeers({
      addresses,
      company: contact.company.trim() || null,
      accountIds: accountIds && accountIds.length > 0 ? accountIds : undefined,
      excludeContactId: contact.id,
      limit: 8,
    }),
    enabled: addresses.length > 0 || Boolean(contact.company.trim()),
  })

  const signatureSuggestion = useMemo(() => {
    const data = signatureQuery.data
    if (!data) return null
    const nextCompany = !contact.company.trim() && data.company ? data.company : null
    const nextTitle = !contact.title.trim() && data.title ? data.title : null
    const nextPhone = !contact.phone.trim() && data.phone ? data.phone : null
    if (!nextCompany && !nextTitle && !nextPhone) return null
    return {
      company: nextCompany,
      title: nextTitle,
      phone: nextPhone,
      summary: [nextTitle, nextCompany, nextPhone].filter(Boolean).join(' · '),
    }
  }, [signatureQuery.data, contact.company, contact.title, contact.phone])

  const applySignatureSuggestion = () => {
    if (!signatureSuggestion || editorBusy) return
    onSaveEdit(
      {
        id: contact.id,
        displayName: contact.displayName,
        emails: contact.emails.map((e) => ({ address: e.address, label: e.label, isPrimary: e.isPrimary })),
        company: signatureSuggestion.company ?? contact.company,
        title: signatureSuggestion.title ?? contact.title,
        phone: signatureSuggestion.phone ?? contact.phone,
        notes: contact.notes,
        isStarred: contact.isStarred,
        groupIds: contact.groupIds,
      },
      { successMessage: t('contacts:signatureApplied') },
    )
  }

  const copyAddress = async (address: string) => {
    try {
      if (client.copyText) await client.copyText(address)
      else if (!(await writeClipboardText(address))) throw new Error('clipboard unavailable')
      setCopiedAddress(address)
      toast.success(t('contacts:emailCopied'))
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null
        setCopiedAddress((current) => (current === address ? null : current))
      }, 1500)
    } catch {
      toast.error(t('mail:copyEmailAddressFailed'))
    }
  }

  const editorInitial: ContactEditorInitial = { mode: 'edit', contact }
  const showDuplicateBanner = !editing && duplicateCandidates.length > 0 && dismissedDuplicateFor !== contact.id
  const showSignatureBanner = !editing && Boolean(signatureSuggestion) && dismissedSignatureFor !== contact.id
  const orgPeers = orgPeersQuery.data ?? []

  return (
    <div className="mx-auto flex w-full max-w-2xl flex-col gap-5">
      {/* Top soft rounded profile card (switches in-place between view and edit) */}
      {editing ? (
        <ContactCardEditor
          key={`edit:${contact.id}`}
          client={client}
          initial={editorInitial}
          groups={groups}
          busy={editorBusy}
          onCancel={onCancelEdit}
          onSubmit={onSaveEdit}
          onCreateGroup={onCreateGroup}
        />
      ) : (
        <section className="flex flex-col gap-4 rounded-2xl bg-card p-5 shadow-xs ring-1 ring-foreground/8">
          <header className="flex items-start gap-3.5">
            <ContactAvatar name={contact.displayName} address={primary?.address ?? contact.id} size="lg" />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-1.5">
                <h2 className="truncate text-lg font-semibold tracking-tight select-text">{contact.displayName}</h2>
                {contact.isStarred && (
                  <HugeiconsIcon icon={StarIcon} className="size-4 shrink-0 text-amber-500" fill="currentColor" aria-label={t('contacts:starredLabel')} />
                )}
              </div>
              {(contact.title.trim() || contact.company.trim()) && (
                <div className="truncate text-xs text-muted-foreground select-text">
                  {[contact.title.trim(), contact.company.trim()].filter(Boolean).join(' · ')}
                </div>
              )}
              {activity && activity.totalCount > 0 && (
                <div className="mt-1 flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground">
                  <span>{t('contacts:sentCount', { count: activity.sentCount })}</span>
                  <span>·</span>
                  <span>{t('contacts:receivedCount', { count: activity.receivedCount })}</span>
                  {activity.lastInteractionAt && (
                    <>
                      <span>·</span>
                      <span>{t('contacts:lastInteraction', { time: formatListTime(activity.lastInteractionAt) })}</span>
                    </>
                  )}
                </div>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-0.5">
              <IconButton label={t('contacts:starredLabel')} onClick={onToggleStar}>
                <HugeiconsIcon
                  icon={StarIcon}
                  className={cn('size-4', contact.isStarred && 'text-amber-500')}
                  fill={contact.isStarred ? 'currentColor' : 'none'}
                />
              </IconButton>
              <IconButton label={t('contacts:edit')} onClick={onStartEdit}>
                <HugeiconsIcon icon={PencilEdit02Icon} className="size-4" />
              </IconButton>
              <IconButton label={t('contacts:delete')} onClick={onDelete} className="text-destructive hover:text-destructive">
                <HugeiconsIcon icon={Delete02Icon} className="size-4" />
              </IconButton>
            </div>
          </header>

          <div className="flex flex-wrap items-center gap-2">
            <Button type="button" size="sm" onClick={() => primary && onCompose(primary.address)} disabled={!primary}>
              <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" />
              {t('contacts:compose')}
            </Button>
            <Button type="button" size="sm" variant="outline" onClick={onViewMail}>
              <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
              {t('contacts:viewMail')}
            </Button>
          </div>

          {showDuplicateBanner && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl bg-amber-500/10 px-3 py-2 text-xs">
              <span className="min-w-0 flex-1 text-foreground/90">
                {t('contacts:duplicateBanner', {
                  count: duplicateCandidates.length,
                  names: duplicateCandidates.map((c) => c.displayName).join(i18n.language.startsWith('zh') || i18n.language.startsWith('ja') ? '、' : ', '),
                })}
              </span>
              <div className="flex shrink-0 items-center gap-1">
                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  className="h-6 px-2 text-xs"
                  onClick={() => onOpenMerge([contact, ...duplicateCandidates])}
                >
                  {t('contacts:duplicateReview')}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="h-6 px-2 text-xs text-muted-foreground"
                  onClick={() => setDismissedDuplicateFor(contact.id)}
                >
                  {t('contacts:dismiss')}
                </Button>
              </div>
            </div>
          )}

          {showSignatureBanner && signatureSuggestion && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl bg-muted/60 px-3 py-2 text-xs">
              <span className="flex min-w-0 flex-1 items-center gap-1.5 text-foreground/90">
                <HugeiconsIcon icon={SparklesIcon} className="size-3.5 shrink-0 text-primary" aria-hidden />
                <span className="truncate">{t('contacts:signatureDetected', { summary: signatureSuggestion.summary })}</span>
              </span>
              <div className="flex shrink-0 items-center gap-1">
                <Button type="button" size="sm" variant="secondary" className="h-6 px-2 text-xs" onClick={applySignatureSuggestion}>
                  {t('contacts:signatureApply')}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="h-6 px-2 text-xs text-muted-foreground"
                  onClick={() => setDismissedSignatureFor(contact.id)}
                >
                  {t('contacts:dismiss')}
                </Button>
              </div>
            </div>
          )}

          <div className="flex flex-col gap-2.5 text-sm">
            <div className="flex flex-col gap-1">
              <h3 className="text-[11px] font-medium text-muted-foreground">{t('contacts:emails')}</h3>
              {contact.emails.length === 0 ? (
                <p className="text-xs text-muted-foreground">{t('contacts:noEmails')}</p>
              ) : (
                <ul className="flex flex-col gap-1">
                  {contact.emails.map((email) => (
                    <li key={email.address} className="flex flex-wrap items-center gap-1.5 text-sm">
                      <button
                        type="button"
                        onClick={() => {
                          if (window.getSelection()?.toString()) return
                          onCompose(email.address)
                        }}
                        className="cursor-pointer rounded px-1 py-0.5 text-left text-blue-600 select-text hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none dark:text-blue-400"
                      >
                        {email.address}
                      </button>
                      <button
                        type="button"
                        aria-label={`${t('contacts:copyEmail')} ${email.address}`}
                        title={t('contacts:copyEmail')}
                        onClick={() => void copyAddress(email.address)}
                        className="rounded p-1 text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                      >
                        <HugeiconsIcon icon={copiedAddress === email.address ? Tick02Icon : Copy01Icon} className="size-3.5" />
                      </button>
                      {email.label.trim() && (
                        <span className="rounded-full bg-muted px-2 py-0.5 text-[11px] text-muted-foreground">{email.label.trim()}</span>
                      )}
                      {email.isPrimary && (
                        <span className="rounded-full bg-primary/10 px-2 py-0.5 text-[11px] text-primary">{t('contacts:primary')}</span>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </div>

            {contact.phone.trim() && (
              <div className="flex items-baseline gap-3">
                <span className="w-14 shrink-0 text-xs text-muted-foreground">{t('contacts:phone')}</span>
                <span className="min-w-0 flex-1 select-text">{contact.phone.trim()}</span>
              </div>
            )}

            {contact.groupIds.length > 0 && (
              <div className="flex items-start gap-3">
                <span className="w-14 shrink-0 pt-0.5 text-xs text-muted-foreground">{t('contacts:groupsLabel')}</span>
                <div className="flex min-w-0 flex-1 flex-wrap gap-1.5">
                  {contact.groupIds.map((gid) => {
                    const name = groupNameById.get(gid)
                    return name ? (
                      <span key={gid} className="rounded-full bg-muted px-2.5 py-0.5 text-xs text-foreground/90">
                        {name}
                      </span>
                    ) : null
                  })}
                </div>
              </div>
            )}

            {contact.notes.trim() && (
              <div className="flex items-start gap-3">
                <span className="w-14 shrink-0 pt-0.5 text-xs text-muted-foreground">{t('contacts:notes')}</span>
                <p className="min-w-0 flex-1 whitespace-pre-wrap text-sm text-foreground select-text">{contact.notes.trim()}</p>
              </div>
            )}
          </div>
        </section>
      )}

      {/* Interactive Rules & OpenPGP section */}
      {primaryAddr && (
        <InteractiveRulesSection
          client={client}
          primaryAddress={primaryAddr}
          allAddresses={addresses}
          queryClient={queryClient}
          onOpenOpenPgpSettings={onOpenOpenPgpSettings}
        />
      )}

      {/* Same Organization Peers */}
      {orgPeers.length > 0 && (
        <section className="flex flex-col gap-2.5 rounded-2xl bg-muted/35 p-4" aria-label={t('contacts:orgPeersTitle')}>
          <div className="flex items-center justify-between gap-2">
            <h3 className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
              <HugeiconsIcon icon={UserMultiple02Icon} className="size-3.5" aria-hidden />
              <span>{t('contacts:orgPeersTitle')}</span>
              <span className="tabular-nums">({orgPeers.length})</span>
            </h3>
            {onComposeToGroup && (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="h-6 px-2 text-xs"
                onClick={() => {
                  const recipients: MailAddress[] = [
                    ...(primary ? [{ name: contact.displayName, address: primary.address }] : []),
                    ...orgPeers.map((peer) => ({ name: peer.displayName, address: peer.address })),
                  ]
                  if (recipients.length > 0) onComposeToGroup(recipients)
                }}
              >
                <HugeiconsIcon icon={Mail01Icon} className="size-3" />
                {t('contacts:orgPeersComposeAll')}
              </Button>
            )}
          </div>
          <div className="flex flex-wrap gap-1.5">
            {orgPeers.map((peer) => {
              const savedMatch = peer.contactId ? allContacts.find((c) => c.id === peer.contactId) : null
              return (
                <button
                  key={peer.contactId ?? peer.address}
                  type="button"
                  onClick={() => {
                    if (savedMatch) onSelectContactById(savedMatch.id)
                    else onSavePeerAsContact(peer)
                  }}
                  className="flex max-w-60 items-center gap-2 rounded-xl bg-background/80 px-2.5 py-1.5 text-left transition-colors hover:bg-background focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  <ContactAvatar name={peer.displayName} address={peer.address} size="sm" />
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-1 text-xs font-medium">
                      <span className="truncate">{peer.displayName}</span>
                      {!peer.isSaved && (
                        <span className="shrink-0 rounded bg-muted px-1 text-[10px] font-normal text-muted-foreground">
                          {t('contacts:orgPeerUnsaved')}
                        </span>
                      )}
                    </span>
                    <span className="block truncate text-[11px] text-muted-foreground">
                      {peer.title.trim() || peer.address}
                    </span>
                  </span>
                </button>
              )
            })}
          </div>
        </section>
      )}

      {/* Upgraded Correspondence & Real Attachments Panel */}
      <CorrespondenceAndAttachmentsPanel
        client={client}
        accounts={accounts}
        accountIds={accountIds}
        addresses={addresses}
        contactKey={contact.id}
        person={{ address: primary?.address ?? '', name: contact.displayName }}
        onViewAll={onViewMail}
        onOpenEmail={onOpenEmail}
      />
    </div>
  )
}

function InteractiveRulesSection({
  client,
  primaryAddress,
  allAddresses,
  queryClient,
  onOpenOpenPgpSettings,
}: {
  client: MailxClient
  primaryAddress: string
  allAddresses: readonly string[]
  queryClient: ReturnType<typeof useQueryClient>
  onOpenOpenPgpSettings?: () => void
}) {
  const senderRules = useSenderRules(client)
  const { enabledCategories, categoriesById } = useMailCategories(client)
  const settings = useSettings(client)
  const updateNotifications = useUpdateNotifications(client)
  const aggregations = useQuery({
    queryKey: contactKeys.aggregations(),
    queryFn: () => client.listContactAggregations(),
  })
  const openPgp = useOpenPgpState(client)

  const addressSet = useMemo(() => new Set(allAddresses), [allAddresses])
  const ownAddress = senderRules.isOwnAddress(primaryAddress)
  const isBlocked = senderRules.isBlocked(primaryAddress)
  const isPriority = !isBlocked && senderRules.isPriority(primaryAddress)
  const categoryInfo = !isBlocked && !ownAddress
    ? {
        effective: senderRules.effectiveCategoryOf(primaryAddress, 'personal'),
        override: senderRules.categoryOverrideOf(primaryAddress),
        showInMainList: senderRules.isShownInMainList(primaryAddress),
      }
    : null
  const groupRule = useMemo(
    () => (aggregations.data ?? []).find((rule) => !rule.senderName && rule.address.toLowerCase() === primaryAddress),
    [aggregations.data, primaryAddress],
  )
  const isGrouped = Boolean(groupRule)
  const mutedSenders = useMemo(
    () => settings.data?.settings.notifications.mutedSenders ?? [],
    [settings.data?.settings.notifications.mutedSenders],
  )
  const isMuted = useMemo(
    () => mutedSenders.some((addr) => addressSet.has(addr.trim().toLowerCase())),
    [mutedSenders, addressSet],
  )
  const hasOpenPgpKey = useMemo(() => {
    const keys = openPgp.data?.keys ?? []
    return keys.some((key) => key.status === 'valid' && key.canEncrypt
      && key.userIds.some((uid) => !uid.revoked && uid.email && addressSet.has(uid.email.toLowerCase())))
  }, [openPgp.data, addressSet])

  const groupMutation = useMutation({
    mutationFn: ({ aggregated, groupBySubject }: { aggregated: boolean; groupBySubject?: boolean }) =>
      groupBySubject === undefined
        ? client.setContactAggregation(primaryAddress, aggregated)
        : client.setContactAggregation(primaryAddress, aggregated, {
            ...(groupRule?.customName ? { customName: groupRule.customName } : {}),
            groupBySubject,
          }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: contactKeys.aggregations() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    },
    onError: (error) => toast.error(t('contacts:saveFailed'), { description: errorText(error) }),
  })

  const toggleMuted = (notifyEnabled: boolean) => {
    const rest = mutedSenders.filter((addr) => !addressSet.has(addr.trim().toLowerCase()))
    const nextMuted = notifyEnabled ? rest : [...rest, primaryAddress].sort()
    updateNotifications.mutate({ mutedSenders: nextMuted })
  }

  return (
    <section className="flex flex-col gap-3 rounded-2xl bg-muted/35 p-4" aria-label={t('contacts:rulesSection')}>
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">{t('contacts:rulesSection')}</h3>
        {allAddresses.length > 1 && (
          <span className="truncate text-[11px] text-muted-foreground">
            {t('contacts:rulesMultiEmailHint', { address: primaryAddress })}
          </span>
        )}
      </div>

      {/* Live status pills + interactive switches */}
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        <label className="flex items-center justify-between gap-2 rounded-xl bg-background/70 px-3 py-2 text-xs">
          <span className="flex items-center gap-1.5 font-medium">
            <HugeiconsIcon icon={FlashIcon} className={cn('size-3.5', isPriority ? 'text-amber-500' : 'text-muted-foreground')} />
            <span>{t('contacts:rulesPriority')}</span>
          </span>
          <Switch
            checked={isPriority}
            disabled={isBlocked || senderRules.isPending}
            aria-label={t('contacts:rulesPriorityLabel')}
            onCheckedChange={(checked) => void senderRules.setPriority(primaryAddress, checked)}
          />
        </label>

        <label className="flex items-center justify-between gap-2 rounded-xl bg-background/70 px-3 py-2 text-xs">
          <span className="flex items-center gap-1.5 font-medium">
            <HugeiconsIcon icon={Notification03Icon} className="size-3.5 text-muted-foreground" />
            <span>{isMuted ? t('contacts:rulesMuted') : t('contacts:rulesNotifyLabel')}</span>
          </span>
          <Switch
            checked={!isMuted}
            disabled={settings.isPending || updateNotifications.isPending}
            aria-label={t('contacts:rulesNotifyLabel')}
            onCheckedChange={toggleMuted}
          />
        </label>

        <label className="flex items-center justify-between gap-2 rounded-xl bg-background/70 px-3 py-2 text-xs">
          <span className="flex items-center gap-1.5 font-medium">
            <HugeiconsIcon icon={UserMultiple02Icon} className="size-3.5 text-muted-foreground" />
            <span>{t('contacts:rulesGrouped')}</span>
          </span>
          <Switch
            checked={isGrouped}
            disabled={groupMutation.isPending}
            aria-label={t('contacts:rulesAggregateLabel')}
            onCheckedChange={(checked) => groupMutation.mutate({ aggregated: checked })}
          />
        </label>

        {isGrouped && (
          <div className="flex items-center justify-between gap-2 rounded-xl bg-background/70 px-3 py-2 text-xs">
            <span className="font-medium">{t('mail:groupModeLabel')}</span>
            <GroupingModeSelect value={Boolean(groupRule?.groupBySubject)} disabled={groupMutation.isPending}
              onChange={(groupBySubject) => groupMutation.mutate({ aggregated: true, groupBySubject })} />
          </div>
        )}

        {categoryInfo && (
          <div className="flex items-center justify-between gap-2 rounded-xl bg-background/70 px-3 py-2 text-xs">
            <span className="font-medium text-muted-foreground">{t('contacts:rulesCategory')}</span>
            <DropdownMenu>
              <DropdownMenuTrigger className="inline-flex cursor-pointer items-center gap-1 rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-foreground hover:bg-muted/80">
                <HugeiconsIcon
                  icon={categoryIconElement(categoriesById.get(categoryInfo.effective)?.icon)}
                  className="size-3"
                  style={categoriesById.get(categoryInfo.effective)?.color ? { color: categoriesById.get(categoryInfo.effective)?.color } : undefined}
                />
                <span>{categoryDisplayName(categoryInfo.effective, categoriesById)}</span>
                <HugeiconsIcon icon={ArrowDown01Icon} className="size-3 text-muted-foreground" />
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" className="w-44">
                {enabledCategories.map((cat) => (
                  <DropdownMenuItem
                    key={cat.id}
                    onClick={() => void senderRules.setCategoryOverride(primaryAddress, cat.id)}
                    className="justify-between"
                  >
                    <span className="flex items-center gap-2">
                      <HugeiconsIcon
                        icon={categoryIconElement(cat.icon)}
                        className="size-3.5"
                        style={{ color: cat.color }}
                      />
                      <span>{categoryDisplayName(cat)}</span>
                    </span>
                    {categoryInfo.effective === cat.id && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 text-primary" />}
                  </DropdownMenuItem>
                ))}
                {categoryInfo.override !== null && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem onClick={() => void senderRules.setCategoryOverride(primaryAddress, null)}>
                      {t('mail:categoryResetAuto')}
                    </DropdownMenuItem>
                  </>
                )}
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        )}
      </div>

      {categoryInfo && categoryInfo.effective !== 'personal' && (
        <label className="flex items-center justify-between gap-2 rounded-xl bg-background/70 px-3 py-2 text-xs">
          <span>{t('contacts:rulesMainListToggle')}</span>
          <Switch
            checked={categoryInfo.showInMainList}
            disabled={senderRules.isPending}
            onCheckedChange={(checked) => void senderRules.setShowInMainList(primaryAddress, checked)}
          />
        </label>
      )}

      {/* OpenPGP + Block/Unblock row */}
      <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5 text-xs">
        <div className="flex items-center gap-1.5">
          <HugeiconsIcon icon={SquareLock02Icon} className={cn('size-3.5', hasOpenPgpKey ? 'text-emerald-600 dark:text-emerald-400' : 'text-muted-foreground')} aria-hidden />
          {openPgp.isPending
            ? <span className="text-muted-foreground">{t('contacts:openpgpLoading')}</span>
            : hasOpenPgpKey
              ? <span>{t('contacts:openpgpKey')}</span>
              : <span className="text-muted-foreground">{t('contacts:openpgpNone')}</span>}
          {onOpenOpenPgpSettings && (
            <Button type="button" size="sm" variant="ghost" className="h-6 px-2 text-xs text-primary" onClick={onOpenOpenPgpSettings}>
              {t('contacts:rulesManageOpenPgp')}
            </Button>
          )}
        </div>

        {!ownAddress && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className={cn('h-6 px-2 text-xs', isBlocked ? 'text-foreground' : 'text-destructive hover:text-destructive')}
            disabled={senderRules.isPending}
            onClick={() => void (isBlocked ? senderRules.unblockSender(primaryAddress) : senderRules.blockSender(primaryAddress))}
          >
            <HugeiconsIcon icon={UnavailableIcon} className="size-3.5" />
            <span>{isBlocked ? t('contacts:rulesUnblockLabel') : t('contacts:rulesBlockLabel')}</span>
          </Button>
        )}
      </div>
    </section>
  )
}

export function CollectedDetailPane({
  client,
  accounts,
  accountIds,
  item,
  onSave,
  onSuppress,
  onViewMail,
  onCompose,
  onOpenEmail,
}: {
  client: MailxClient
  accounts?: readonly Account[]
  accountIds?: string[]
  item: CollectedContact
  onSave: () => void
  onSuppress: () => void
  onViewMail: () => void
  onCompose: (address: string) => void
  onOpenEmail?: (email: EmailSummary, person: { address: string; name: string | null }) => void
}) {
  useTranslation('contacts')
  const addresses = useMemo(() => [item.address], [item.address])
  return (
    <div className="mx-auto flex w-full max-w-2xl flex-col gap-5">
      <section className="flex flex-col gap-4 rounded-2xl bg-card p-5 shadow-xs ring-1 ring-foreground/8">
        <header className="flex items-start gap-3.5">
          <ContactAvatar name={item.name ?? ''} address={item.address} size="lg" />
          <div className="min-w-0 flex-1">
            <h2 className="truncate text-lg font-semibold tracking-tight select-text">{item.name?.trim() || item.address}</h2>
            <div className="truncate text-xs text-muted-foreground select-text">{item.address}</div>
            <div className="mt-1 flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground">
              <span>{t('contacts:sentCount', { count: item.sentCount })}</span>
              <span>·</span>
              <span>{t('contacts:receivedCount', { count: item.receivedCount })}</span>
              {item.lastInteractionAt && (
                <>
                  <span>·</span>
                  <span>{t('contacts:lastInteraction', { time: formatListTime(item.lastInteractionAt) })}</span>
                </>
              )}
            </div>
          </div>
        </header>
        <div className="flex flex-wrap gap-2">
          <Button type="button" size="sm" onClick={onSave}>
            <HugeiconsIcon icon={UserIcon} className="size-3.5" />
            {t('contacts:saveContact')}
          </Button>
          <Button type="button" size="sm" variant="outline" onClick={() => onCompose(item.address)}>
            <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" />
            {t('contacts:compose')}
          </Button>
          <Button type="button" size="sm" variant="outline" onClick={onViewMail}>
            <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
            {t('contacts:viewMail')}
          </Button>
          <Button type="button" size="sm" variant="ghost" onClick={onSuppress}>
            <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
            {t('contacts:suppressSuggestion')}
          </Button>
        </div>
      </section>

      <CorrespondenceAndAttachmentsPanel
        client={client}
        accounts={accounts}
        accountIds={accountIds}
        addresses={addresses}
        contactKey={`collected:${item.address}`}
        person={{ address: item.address, name: item.name }}
        onViewAll={onViewMail}
        onOpenEmail={onOpenEmail}
      />
    </div>
  )
}

function CorrespondenceAndAttachmentsPanel({
  client,
  accounts,
  accountIds,
  addresses,
  contactKey,
  person,
  onViewAll,
  onOpenEmail,
}: {
  client: MailxClient
  accounts?: readonly Account[]
  accountIds?: string[]
  addresses: string[]
  contactKey: string
  person: { address: string; name: string | null }
  onViewAll: () => void
  onOpenEmail?: (email: EmailSummary, person: { address: string; name: string | null }) => void
}) {
  useTranslation('contacts')
  const [mode, setMode] = useState<'mail' | 'attachments'>('mail')
  const [previewIndex, setPreviewIndex] = useState<number | null>(null)
  const [pendingOpen, setPendingOpen] = useState<{ item: CorrespondentAttachment; prompt: PendingAttachmentOpen } | null>(null)
  const [revealTokens, setRevealTokens] = useState<Record<string, string>>({})
  const [seenContactKey, setSeenContactKey] = useState(contactKey)
  if (seenContactKey !== contactKey) {
    setSeenContactKey(contactKey)
    if (previewIndex !== null) setPreviewIndex(null)
    if (pendingOpen !== null) setPendingOpen(null)
  }
  const settings = useSettings(client)
  const directSave = Boolean(
    settings.data?.settings.general.downloadDirectory
    && !settings.data.settings.general.askDownloadLocation,
  )
  const mountedRef = useRef(true)
  useEffect(() => {
    mountedRef.current = true
    return () => { mountedRef.current = false }
  }, [])

  const accountById = useMemo(() => new Map((accounts ?? []).map((a) => [a.id, a])), [accounts])
  const ownAddresses = useMemo(
    () => new Set((accounts ?? []).map((a) => a.emailAddress.trim().toLowerCase())),
    [accounts],
  )

  const query = useMemo(() => emailQuery({
    accountIds: accountIds && accountIds.length > 0 ? accountIds : undefined,
    correspondentAddresses: addresses,
    excludeFolderRoles: ['junk', 'trash'] as FolderRole[],
    archive: 'include',
    snooze: 'include',
    blocked: 'include',
    hasAttachment: null,
    limit: 20,
  }), [accountIds, addresses])

  const hasQueryTarget = addresses.length > 0 && (accountIds === undefined || accountIds.length > 0)

  const correspondence = useQuery({
    queryKey: mailKeys.correspondence(accountIds, contactKey, addresses),
    queryFn: () => client.listEmails(query),
    enabled: mode === 'mail' && hasQueryTarget,
    placeholderData: mode === 'mail' && hasQueryTarget ? (previousData) => previousData : undefined,
  })

  const attachmentsQuery = useQuery({
    queryKey: contactKeys.attachments(addresses, accountIds),
    queryFn: () => client.listCorrespondentAttachments({
      addresses,
      accountIds: accountIds && accountIds.length > 0 ? accountIds : undefined,
      limit: 40,
    }),
    enabled: mode === 'attachments' && hasQueryTarget,
    placeholderData: mode === 'attachments' && hasQueryTarget ? (previousData) => previousData : undefined,
  })

  const addressesKey = addresses.map((a) => a.toLowerCase()).join('\0')
  const [settledContext, setSettledContext] = useState<{
    contactKey: string
    addressesKey: string
    addresses: string[]
    person: { address: string; name: string | null }
  }>({ contactKey, addressesKey, addresses, person })
  if (!correspondence.isPlaceholderData && (
    settledContext.contactKey !== contactKey
    || settledContext.addressesKey !== addressesKey
    || settledContext.person.address !== person.address
    || settledContext.person.name !== person.name
  )) {
    setSettledContext({ contactKey, addressesKey, addresses, person })
  }
  const activeCorrespondenceAddresses = correspondence.isPlaceholderData ? settledContext.addresses : addresses
  const activeCorrespondencePerson = correspondence.isPlaceholderData ? settledContext.person : person
  const activeAddressSet = useMemo(
    () => new Set(activeCorrespondenceAddresses.map((a) => a.toLowerCase())),
    [activeCorrespondenceAddresses],
  )

  const mailItems = correspondence.data?.items ?? []
  const attachmentItems = useMemo(() => attachmentsQuery.data?.items ?? [], [attachmentsQuery.data])
  const uncachedCount = attachmentsQuery.data?.uncachedMessageCount ?? 0

  const previewableImages = useMemo<PreviewableCorrespondentAttachment[]>(() => {
    if (!client.attachmentImagePreview) return []
    return attachmentItems
      .filter((item) => isPreviewableImageAttachment(item.attachment))
      .map((item) => ({
        id: `${item.emailId}:${item.attachment.id}`,
        label: item.attachment.filename || t('mail:unnamedAttachment'),
        canSave: Boolean(client.saveAttachment),
        item,
      }))
  }, [client.attachmentImagePreview, client.saveAttachment, attachmentItems])

  const loadLightboxBytes = useCallback(async (entry: PreviewableCorrespondentAttachment) => {
    if (!client.attachmentImagePreview) throw new Error('preview unavailable')
    return client.attachmentImagePreview(entry.item.emailId, entry.item.attachment.id)
  }, [client])

  const saveAttachment = async (item: CorrespondentAttachment, prompt?: boolean) => {
    if (!client.saveAttachment) return
    try {
      const outcome = prompt
        ? await client.saveAttachment(item.emailId, item.attachment.id, { prompt: true })
        : await client.saveAttachment(item.emailId, item.attachment.id)
      if (outcome.status === 'saved') {
        if (outcome.revealToken) {
          const tokenKey = `${contactKey}:${item.emailId}:${item.attachment.id}`
          setRevealTokens((prev) => ({ ...prev, [tokenKey]: outcome.revealToken! }))
        }
        toast.success(t('mail:saved'))
      } else if (outcome.status === 'downloaded') {
        toast.info(t('mail:downloadStarted'))
      }
    } catch (error) {
      toast.error(t('contacts:attachmentSaveFailed'), { description: errorText(error) })
    }
  }

  const revealAttachment = (token: string) => {
    client.revealSavedAttachment(token).catch((error: unknown) => {
      toast.error(t('contacts:attachmentSaveFailed'), { description: errorText(error) })
    })
  }

  const openAttachment = async (item: CorrespondentAttachment, confirm = false) => {
    if (!client.openAttachment) return
    try {
      const outcome = await client.openAttachment(item.emailId, item.attachment.id, { confirm })
      if (!mountedRef.current) return
      if (outcome.status === 'confirmationRequired') {
        setPendingOpen({
          item,
          prompt: {
            fileName: outcome.fileName,
            mimeType: outcome.mimeType,
            risk: outcome.risk,
            decrypted: outcome.decrypted,
          },
        })
      }
    } catch (error) {
      if (!mountedRef.current) return
      toast.error(t('contacts:attachmentOpenFailed'), { description: errorText(error) })
    }
  }

  const [copyingKeys, setCopyingKeys] = useState<ReadonlySet<string>>(() => new Set())
  const copyingRef = useRef<Set<string>>(new Set())
  const canCopyAttachment = Boolean(supports('osClipboardFiles') && client.copyAttachment)

  const copyAttachment = async (item: CorrespondentAttachment) => {
    if (!canCopyAttachment || !client.copyAttachment) return
    const key = `${contactKey}:${item.emailId}:${item.attachment.id}`
    if (copyingRef.current.has(key)) return
    copyingRef.current.add(key)
    setCopyingKeys((prev) => new Set(prev).add(key))
    try {
      const outcome = await client.copyAttachment(item.emailId, item.attachment.id)
      if (outcome.status === 'copied') {
        toast.success(t('mail:attachmentCopied'))
      }
    } catch (error) {
      toast.error(t('mail:attachmentCopyFailed'), { description: errorText(error) })
    } finally {
      copyingRef.current.delete(key)
      if (mountedRef.current) {
        setCopyingKeys((prev) => {
          if (!prev.has(key)) return prev
          const next = new Set(prev)
          next.delete(key)
          return next
        })
      }
    }
  }

  const openSourceMessage = async (item: CorrespondentAttachment) => {
    if (!onOpenEmail) return
    try {
      const detail = await client.getEmail(item.emailId)
      if (!mountedRef.current) return
      onOpenEmail(detail.summary, person)
    } catch {
      if (mountedRef.current) onViewAll()
    }
  }

  return (
    <section className="flex flex-col gap-2.5" aria-label={t('contacts:correspondence')}>
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1" role="tablist" aria-label={t('contacts:correspondence')}>
          <button
            type="button"
            role="tab"
            id="contacts-correspondence-tab-mail"
            aria-controls="contacts-correspondence-panel"
            aria-selected={mode === 'mail'}
            className={cn(
              'rounded-lg px-2.5 py-1 text-xs transition-colors',
              mode === 'mail' ? 'mail-selected font-medium text-foreground' : 'text-muted-foreground hover:text-foreground',
            )}
            onClick={() => setMode('mail')}
          >
            {t('contacts:correspondence')}
          </button>
          <button
            type="button"
            role="tab"
            id="contacts-correspondence-tab-attachments"
            aria-controls="contacts-correspondence-panel"
            aria-selected={mode === 'attachments'}
            className={cn(
              'flex items-center gap-1 rounded-lg px-2.5 py-1 text-xs transition-colors',
              mode === 'attachments' ? 'mail-selected font-medium text-foreground' : 'text-muted-foreground hover:text-foreground',
            )}
            onClick={() => setMode('attachments')}
          >
            <HugeiconsIcon icon={Attachment01Icon} className="size-3" />
            <span>{t('contacts:correspondenceAttachments')}</span>
          </button>
        </div>
        <Button type="button" size="sm" variant="ghost" className="h-7 px-2 text-xs" onClick={onViewAll}>
          {t('contacts:openAllMail')}
        </Button>
      </div>

      <div
        id="contacts-correspondence-panel"
        role="tabpanel"
        aria-labelledby={mode === 'mail' ? 'contacts-correspondence-tab-mail' : 'contacts-correspondence-tab-attachments'}
      >
        {mode === 'mail' ? (
          hasQueryTarget && correspondence.isPending ? (
            <Delayed><div className="flex justify-center p-4"><Spinner className="size-4" /></div></Delayed>
          ) : correspondence.isError ? (
            <ErrorNotice
              message={t('contacts:loadFailed')}
              detail={errorText(correspondence.error)}
              actionLabel={t('contacts:retry')}
              onAction={() => void correspondence.refetch()}
            />
          ) : mailItems.length === 0 ? (
            <p className="px-2 py-2 text-xs text-muted-foreground">{t('contacts:correspondenceEmpty')}</p>
          ) : (
            <ul className="flex flex-col gap-1">
              {mailItems.map((email) => {
                const fromLower = email.from.address.trim().toLowerCase()
                const isInbound = activeAddressSet.has(fromLower) && !ownAddresses.has(fromLower)
                const account = accountById.get(email.accountId)
                return (
                  <li key={email.id}>
                    <button
                      type="button"
                      onClick={() => onOpenEmail?.(email, activeCorrespondencePerson)}
                      className="flex w-full items-start gap-2.5 rounded-xl px-2.5 py-2 text-left transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                    >
                      <span className="flex w-3 shrink-0 justify-center pt-1.5">
                        {!email.isRead && <span className="size-2 rounded-full bg-blue-500 dark:bg-blue-400" aria-label={t('mail:unread')} />}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5 text-xs">
                          <span
                            className={cn(
                              'shrink-0 rounded px-1 py-0.25 text-[10px] font-medium',
                              isInbound ? 'bg-blue-500/10 text-blue-600 dark:text-blue-400' : 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400',
                            )}
                          >
                            {isInbound ? `← ${t('contacts:directionInbound')}` : `→ ${t('contacts:directionOutbound')}`}
                          </span>
                          <span className="min-w-0 truncate font-medium text-foreground">
                            {email.subject.trim() || t('mail:noSubject')}
                          </span>
                          {account && (accounts?.length ?? 0) > 1 && (
                            <AccountBar color={account.color} className="h-3 shrink-0" />
                          )}
                          {email.hasAttachment && (
                            <HugeiconsIcon icon={Attachment01Icon} className="size-3 shrink-0 text-muted-foreground" aria-hidden />
                          )}
                          <time dateTime={email.receivedAt} className="ml-auto shrink-0 text-[11px] text-muted-foreground tabular-nums">
                            {formatListTime(email.receivedAt)}
                          </time>
                        </div>
                        {email.preview.trim() && (
                          <p className="mt-0.5 truncate text-xs text-muted-foreground">{email.preview.trim()}</p>
                        )}
                      </div>
                    </button>
                  </li>
                )
              })}
            </ul>
          )
        ) : hasQueryTarget && attachmentsQuery.isPending ? (
          <Delayed><div className="flex justify-center p-4"><Spinner className="size-4" /></div></Delayed>
        ) : attachmentsQuery.isError ? (
          <ErrorNotice
            message={t('contacts:loadFailed')}
            detail={errorText(attachmentsQuery.error)}
            actionLabel={t('contacts:retry')}
            onAction={() => void attachmentsQuery.refetch()}
          />
        ) : attachmentItems.length === 0 ? (
          <div className="flex flex-col gap-1 px-2 py-2">
            <p className="text-xs text-muted-foreground">{t('contacts:correspondenceAttachmentsEmpty')}</p>
            {uncachedCount > 0 && (
              <p className="text-[11px] text-muted-foreground">
                {t('contacts:attachmentsUncachedHint', { count: uncachedCount })}
              </p>
            )}
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              {attachmentItems.map((item) => {
                const visual = classifyAttachmentVisual(item.attachment)
                const displayFile = middleTruncateFilename(item.attachment.filename || t('mail:unnamedAttachment'), 28)
                const imgIdx = previewableImages.findIndex(
                  (entry) => entry.item.emailId === item.emailId && entry.item.attachment.id === item.attachment.id,
                )
                const tokenKey = `${contactKey}:${item.emailId}:${item.attachment.id}`
                return (
                  <AttachmentContextMenu
                    key={`${item.emailId}:${item.attachment.id}`}
                    client={client}
                    rawFilename={item.attachment.filename}
                    exportActions={<ExportActions mode="menu" client={client} emailId={item.emailId} files={[item.attachment]} />}
                    onPreview={imgIdx >= 0 ? () => setPreviewIndex(imgIdx) : undefined}
                    onOpen={client.openAttachment ? () => void openAttachment(item) : undefined}
                    onCopy={canCopyAttachment ? () => void copyAttachment(item) : undefined}
                    copying={copyingKeys.has(tokenKey)}
                    directSave={directSave}
                    onSave={(prompt) => void saveAttachment(item, prompt)}
                    revealToken={revealTokens[tokenKey] ?? null}
                    onReveal={revealAttachment}
                    onOpenSourceEmail={onOpenEmail ? () => void openSourceMessage(item) : undefined}
                  >
                    <div
                      className="group/att flex items-center gap-2.5 rounded-xl bg-muted/40 p-2.5 transition-colors hover:bg-muted/70 data-popup-open:bg-muted/70"
                    >
                      <div className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-background/80">
                        <HugeiconsIcon icon={visual.icon} className={cn('size-4.5', visual.iconClass)} aria-hidden />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="truncate text-xs font-medium text-foreground select-text" title={item.attachment.filename}>
                          {displayFile}
                        </div>
                        <div className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                          <span className="tabular-nums">{formatSize(item.attachment.size)}</span>
                          <span>·</span>
                          <span className="truncate">{formatListTime(item.receivedAt)}</span>
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-0.5">
                        {imgIdx >= 0 && (
                          <IconButton label={t('contacts:previewImage')} className="size-6" onClick={() => setPreviewIndex(imgIdx)}>
                            <HugeiconsIcon icon={ViewIcon} className="size-3.5" />
                          </IconButton>
                        )}
                        {client.openAttachment && (
                          <IconButton label={t('contacts:openAttachment')} className="size-6" onClick={() => void openAttachment(item)}>
                            <HugeiconsIcon icon={SquareArrowUpRightIcon} className="size-3.5" />
                          </IconButton>
                        )}
                        {canCopyAttachment && (
                          <IconButton
                            label={t('mail:copyAttachmentLabel')}
                            className="size-6"
                            disabled={copyingKeys.has(tokenKey)}
                            onClick={() => void copyAttachment(item)}
                          >
                            {copyingKeys.has(tokenKey) ? <Spinner className="size-3.5" aria-label={t('mail:copyingAttachment')} /> : <HugeiconsIcon icon={Copy01Icon} className="size-3.5" />}
                          </IconButton>
                        )}
                        <ExportActions mode="icon" client={client} emailId={item.emailId} files={[item.attachment]} />
                        <IconButton label={t('contacts:saveAttachment')} className="size-6" onClick={() => void saveAttachment(item)}>
                          <HugeiconsIcon icon={Download04Icon} className="size-3.5" />
                        </IconButton>
                        {onOpenEmail && (
                          <IconButton label={t('contacts:openSourceEmail')} className="size-6" onClick={() => void openSourceMessage(item)}>
                            <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
                          </IconButton>
                        )}
                      </div>
                    </div>
                  </AttachmentContextMenu>
                )
              })}
            </div>
            {uncachedCount > 0 && (
              <p className="px-1 text-[11px] text-muted-foreground">
                {t('contacts:attachmentsUncachedHint', { count: uncachedCount })}
              </p>
            )}
          </div>
        )}
      </div>

      <ImageLightbox
        open={previewIndex !== null}
        onOpenChange={(open) => { if (!open) setPreviewIndex(null) }}
        items={previewableImages}
        initialIndex={previewIndex ?? 0}
        loadBytes={loadLightboxBytes}
        onSaveItem={(entry) => saveAttachment(entry.item)}
      />

      <AttachmentOpenDialog
        pending={pendingOpen?.prompt ?? null}
        onCancel={() => setPendingOpen(null)}
        onConfirm={async () => {
          if (!pendingOpen) return
          const target = pendingOpen.item
          setPendingOpen(null)
          await openAttachment(target, true)
        }}
      />
    </section>
  )
}
