import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  Forward01Icon,
  MailReply01Icon,
  MailReplyAll01Icon,
  PencilEdit02Icon,
  StarIcon,
} from '@hugeicons/core-free-icons'
import type { Account, AttachmentSummary, EmailDetail, EmailSummary, Folder, MailAddress, MailTag } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import { t } from '@/i18n'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AddressBoundary, AddressChip, AddressListRow, type AddressActions } from './address-popover'
import { HeaderAttachmentButton, type SaveOneAttachment } from './attachment-list'
import { PriorityMarkerSlot } from './blocked-sender-banner'
import type { RespondKind } from './email-menu-actions'
import { distinctReplyTo, formatFullTime, formatListTime, formatSize } from './format'
import { LocalOnlyMarker } from './local-only-marker'
import { ReceivedAs } from './received-as'
import { SenderAvatar } from './sender-avatar'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { ReaderTagChips } from './tag-badge'
import { UnsubscribeButton } from './unsubscribe-button'

/** Names shown before the collapsed recipient row abbreviates the rest. */
const COLLAPSED_ADDRESS_LIMIT = 5

function compactAddressSummary(addresses: MailAddress[], total = addresses.length): string | null {
  if (total <= 0) return null
  const names = addresses
    .slice(0, COLLAPSED_ADDRESS_LIMIT)
    .map((entry) => entry.name?.trim() || entry.address.trim())
    .filter(Boolean)
  if (names.length === 0) return null
  const shown = names.join(t('mail:addressSeparator'))
  return total > names.length
    ? `${shown} ${t('mail:threadRecipientsMore', { count: total })}`
    : shown
}

/** Approximate message size from available body text and attachment metadata. */
function emailSizeBytes(email: EmailDetail): number | null {
  const body = email.body
  if (!body || typeof body.text !== 'string' || body.truncated) return null
  const bodyBytes = new TextEncoder().encode(body.text).length
  const attachmentBytes = (email.attachments ?? []).reduce((sum, attachment) => (
    Number.isFinite(attachment.size) && attachment.size > 0 ? sum + attachment.size : sum
  ), 0)
  const total = bodyBytes + attachmentBytes
  return total > 0 ? total : null
}

function EmailSizeRow({ email }: { email: EmailDetail }) {
  const bytes = emailSizeBytes(email)
  if (bytes === null) return null
  return (
    <>
      <dt className="shrink-0">{t('mail:sizeDetailLabel')}</dt>
      <dd className="min-w-0 text-foreground/85 tabular-nums select-text">{formatSize(bytes)}</dd>
    </>
  )
}

type EmailLocationInfo = {
  accountName: string | null
  accountColor: string | null
  folderLabel: string | null
}

function localizedFolderName(folder: Folder | undefined, summary: EmailSummary): string | null {
  if (summary.archived) return t('mail:archived')
  if (summary.snoozedUntil) return t('mail:snoozedView')
  if (!folder) return null
  switch (folder.role) {
    case 'inbox': return t('mail:inbox')
    case 'sent': return t('mail:sent')
    case 'junk': return t('mail:junk')
    case 'trash': return t('mail:trash')
    case 'drafts': return t('mail:drafts')
    default: return folder.name || null
  }
}

function resolveEmailLocation(
  summary: EmailSummary,
  accounts?: Account[],
  folders?: Folder[],
): EmailLocationInfo | null {
  const account = accounts?.find((item) => item.id === summary.accountId)
  const folder = folders?.find((item) => item.id === summary.folderId)
  const accountName = account?.displayName?.trim() || account?.emailAddress?.trim() || null
  const folderLabel = localizedFolderName(folder, summary)
  if (!accountName && !folderLabel) return null
  return {
    accountName,
    accountColor: account?.color ?? null,
    folderLabel,
  }
}

export function MessageCardSurface({
  active = false,
  highlightActive = false,
  className,
  children,
}: {
  active?: boolean
  highlightActive?: boolean
  className?: string
  children: ReactNode
}) {
  return (
    <div
      className={cn(
        'flex flex-col overflow-hidden rounded-xl bg-card transition-shadow',
        highlightActive && active
          ? 'shadow-sm ring-1 ring-primary/30 dark:ring-primary/40'
          : 'shadow-[0_1px_3px_rgb(0_0_0/0.04)] ring-1 ring-border/60 dark:shadow-none dark:ring-white/[0.08]',
        className,
      )}
    >
      {children}
    </div>
  )
}

/**
 * Unified compact single-line message header shared by single-message cards and
 * expanded conversation cards. Distinct `Reply-To` and `ReceivedAs` hints stay
 * visible without expanding; clicking the recipient summary reveals full
 * From / To / Cc / Reply-To / ReceivedAs and mailbox/folder location.
 */
export function MessageCardHeader({
  summary,
  email,
  client,
  report,
  mine = false,
  timeFormat = 'list',
  showInlineStar = false,
  showCardTags = false,
  accounts,
  folders,
  addressActions,
  onMailto,
  tagsById,
  tagBusy,
  onToggleTag,
  onSelectTag,
  onActivate,
  onHeaderClick,
  setImageDetailsSlot,
  attachmentsOverride,
  saveOneAttachment,
  hideAttachmentButton = false,
  trailingActions,
}: {
  summary: EmailSummary
  email: EmailDetail | null
  client: MailxClient
  report: (area: import('@/generated/accounts').UiArea) => void
  mine?: boolean
  timeFormat?: 'list' | 'full'
  showInlineStar?: boolean
  showCardTags?: boolean
  accounts?: Account[]
  folders?: Folder[]
  addressActions?: AddressActions
  onMailto?: (mailtoUrl: string) => void
  tagsById?: ReadonlyMap<string, MailTag>
  tagBusy?: boolean
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => Promise<void>
  onSelectTag?: (tagId: string) => void
  onActivate?: () => void
  onHeaderClick?: (event: React.MouseEvent<HTMLDivElement>) => void
  setImageDetailsSlot: (el: HTMLSpanElement | null) => void
  attachmentsOverride?: AttachmentSummary[]
  saveOneAttachment?: SaveOneAttachment
  hideAttachmentButton?: boolean
  trailingActions?: ReactNode
}) {
  useTranslation()
  const contactDirectory = useContactDirectory()
  const [expandedForId, setExpandedForId] = useState<string | null>(null)
  const recipientsOpen = expandedForId === summary.id
  const localOnly = summary.localOnly === true
  const resolvedSender = mine ? summary.from : withContactName(contactDirectory, summary.from)
  const toSummary = email
    ? compactAddressSummary(email.to.map((address) => withContactName(contactDirectory, address)))
    : compactAddressSummary(
        summary.to.addresses.map((address) => withContactName(contactDirectory, address)),
        summary.to.total,
      )
  const ccSummary = email
    ? compactAddressSummary(email.cc.map((address) => withContactName(contactDirectory, address)))
    : null
  const replyToAddresses = email ? distinctReplyTo(summary.from, email.replyTo) : []
  const location = resolveEmailLocation(summary, accounts, folders)
  const canExpandDetails = Boolean(email && (toSummary || ccSummary || location || summary.from.address))
  const headerAttachments = attachmentsOverride ?? email?.attachments ?? []
  const toggleDetails = (event: React.MouseEvent<HTMLButtonElement>) => {
    event.stopPropagation()
    onActivate?.()
    setExpandedForId((curr) => (curr === summary.id ? null : summary.id))
  }

  return (
    <>
      <div
        data-card-header="true"
        className="flex flex-col px-4 pt-3 pb-2"
        onClick={onHeaderClick}
      >
        <div className="flex items-start gap-3">
          <div className="flex min-w-0 flex-1 items-start gap-2.5">
            <SenderAvatar sender={resolvedSender} accountId={summary.accountId} size="default" className="mt-0.5" />
            <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 gap-y-0.5">
              <div className="flex min-w-0 max-w-full items-baseline text-sm font-medium">
                <AddressBoundary
                  client={client}
                  address={resolvedSender}
                  label={mine ? `${t('mail:threadMe')} <${summary.from.address}>` : undefined}
                  resetKey={summary.id}
                  className="min-w-0 [overflow-wrap:anywhere]"
                >
                  <AddressChip
                    client={client}
                    accountId={summary.accountId}
                    address={resolvedSender}
                    originalName={summary.from.name}
                    {...(mine ? { label: `${t('mail:threadMe')} <${summary.from.address}>` } : {})}
                    variant="sender"
                    wrap
                    actions={addressActions}
                    onOpen={onActivate}
                  />
                </AddressBoundary>
              </div>
              {!mine && <PriorityMarkerSlot summary={summary} actions={addressActions} report={report} className="self-center" />}
              {!mine && !localOnly && (
                <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                  <UnsubscribeButton
                    client={client}
                    accountId={summary.accountId}
                    unsubscribe={email?.unsubscribe}
                    localOnly={localOnly}
                    isOwnSender={Boolean(addressActions?.isOwnAddress?.(summary.from.address.trim().toLowerCase()))}
                    onMailto={onMailto ? (url) => onMailto(url) : undefined}
                    className="self-center"
                  />
                </FailureBoundary>
              )}
              {localOnly && <LocalOnlyMarker />}
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-1">
            {showInlineStar && summary.isStarred && !localOnly && (
              <HugeiconsIcon icon={StarIcon} fill="currentColor" aria-hidden="true" className="mr-0.5 size-3.5 shrink-0 text-amber-500" />
            )}
            {!hideAttachmentButton && headerAttachments.some((attachment) => !attachment.isInline) && (
              <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                <HeaderAttachmentButton
                  key={summary.id}
                  client={client}
                  emailId={summary.id}
                  attachments={headerAttachments}
                  saveOne={saveOneAttachment}
                />
              </FailureBoundary>
            )}
            <span ref={setImageDetailsSlot} className="flex shrink-0 items-center gap-1 empty:hidden" />
            <time
              dateTime={summary.receivedAt}
              title={formatFullTime(summary.receivedAt)}
              className="px-1 text-xs whitespace-nowrap text-muted-foreground tabular-nums select-text"
            >
              {timeFormat === 'full' ? formatFullTime(summary.receivedAt) : formatListTime(summary.receivedAt)}
            </time>
            {trailingActions}
          </div>
        </div>

        <div className="mt-1 flex items-start gap-3">
          <div className="min-w-0 flex-1 pl-9">
            {recipientsOpen && email ? (
              <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                <dl className="grid grid-cols-[max-content_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1.5 text-xs text-muted-foreground">
                  <AddressListRow
                    layout="detail"
                    label={t('mail:toDetailLabel')}
                    addresses={email.to}
                    client={client}
                    accountId={summary.accountId}
                    actions={addressActions}
                    onOpen={onActivate}
                    resetKey={summary.id}
                  />
                  <AddressListRow
                    layout="detail"
                    label={t('mail:ccDetailLabel')}
                    addresses={email.cc}
                    client={client}
                    accountId={summary.accountId}
                    actions={addressActions}
                    onOpen={onActivate}
                    resetKey={summary.id}
                  />
                  <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                    <EmailSizeRow email={email} />
                  </FailureBoundary>
                  <AddressListRow
                    layout="detail"
                    label={t('mail:replyToDetailLabel')}
                    addresses={replyToAddresses}
                    client={client}
                    accountId={summary.accountId}
                    actions={addressActions}
                    onOpen={onActivate}
                    resetKey={summary.id}
                  />
                  <ReceivedAs email={email} client={client} detail />
                  {location && (
                    <>
                      <dt className="shrink-0">{t('mail:locationDetailLabel')}</dt>
                      <dd className="inline-flex min-w-0 items-center gap-1.5">
                        {location.accountColor && (
                          <span
                            aria-hidden="true"
                            className="inline-block h-2.5 w-0.5 shrink-0 rounded-full"
                            style={{ backgroundColor: location.accountColor }}
                          />
                        )}
                        <span className="min-w-0 break-words text-foreground/80 select-text">
                          {[location.accountName, location.folderLabel].filter(Boolean).join(' · ')}
                        </span>
                      </dd>
                    </>
                  )}
                </dl>
              </FailureBoundary>
            ) : (
              <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                <div className="flex flex-col gap-0.5 text-xs leading-4 text-muted-foreground">
                  <dl className="grid grid-cols-[max-content_minmax(0,1fr)] items-baseline gap-x-3 gap-y-0.5">
                    <dt className="shrink-0">{t('mail:toDetailLabel')}</dt>
                    <dd className="min-w-0 truncate text-foreground/85 select-text" title={toSummary ?? undefined}>
                      {toSummary ?? t('mail:noRecipients')}
                    </dd>
                    {ccSummary && (
                      <>
                        <dt className="shrink-0">{t('mail:ccDetailLabel')}</dt>
                        <dd className="min-w-0 truncate text-foreground/85 select-text" title={ccSummary}>{ccSummary}</dd>
                      </>
                    )}
                  </dl>
                  {email && replyToAddresses.length > 0 && (
                    <AddressListRow
                      label={t('mail:replyToLabel')}
                      addresses={replyToAddresses}
                      client={client}
                      accountId={summary.accountId}
                      actions={addressActions}
                      onOpen={onActivate}
                      resetKey={summary.id}
                    />
                  )}
                  {email && <ReceivedAs email={email} client={client} />}
                </div>
              </FailureBoundary>
            )}
          </div>

          <div className="flex shrink-0 items-center text-xs">
            {canExpandDetails && (
              <button
                type="button"
                aria-expanded={recipientsOpen}
                aria-label={recipientsOpen ? t('mail:threadHideRecipients') : t('mail:threadShowRecipients')}
                onClick={toggleDetails}
                className="inline-flex shrink-0 items-center gap-0.5 rounded text-blue-600 transition-colors hover:underline focus-visible:underline focus-visible:outline-none dark:text-blue-400"
              >
                <span>{recipientsOpen ? t('mail:threadHideDetails') : t('mail:headerDetailsToggle')}</span>
                <HugeiconsIcon
                  icon={ArrowDown01Icon}
                  aria-hidden="true"
                  className={cn('size-3 shrink-0 opacity-70 transition-transform duration-150', recipientsOpen && 'rotate-180')}
                />
              </button>
            )}
          </div>
        </div>

      </div>

      {showCardTags && (
        <div className="px-4 pb-1 pl-[52px] empty:hidden">
          <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
            <ReaderTagChips
              tagIds={summary.tagIds}
              tagsById={tagsById}
              busy={tagBusy}
              onSelectTag={onSelectTag}
              onRemoveTag={onToggleTag ? (tagId) => { void onToggleTag(summary, tagId, false) } : undefined}
            />
          </FailureBoundary>
        </div>
      )}

    </>
  )
}

/**
 * Unified soft status container that groups reader status strips (verification
 * codes, action items, translation bar) without stacking separate heavy boxes.
 * Collapses to zero layout space when none of its slots render content.
 */
export function ReaderStatusBand({
  children,
  className,
}: {
  children: ReactNode
  className?: string
}) {
  return (
    <div
      data-slot="reader-status-band"
      className={cn(
        'mx-4 flex flex-col overflow-hidden rounded-lg bg-muted empty:hidden [&:not(:has(*))]:hidden',
        className,
      )}
    >
      {children}
    </div>
  )
}

/**
 * Quiet bottom-of-card quick-reply strip.
 * Single messages and the last expanded message in a thread display subtle
 * labeled pills (omitting Reply All when there is at most one recipient);
 * intermediate historical cards in a thread keep compact icon buttons.
 */
export function CardQuickReplyBar({
  variant,
  recipientCount = 0,
  onRespond,
  editAsNew = false,
}: {
  variant: 'pills' | 'icons'
  recipientCount?: number
  onRespond: (kind: RespondKind, intent?: OpenIntent) => void
  /** Sent-like mail also offers "Edit as New" right after Forward. */
  editAsNew?: boolean
}) {
  useTranslation()
  if (variant === 'icons') {
    return (
      <div className="flex items-center justify-end gap-0.5 px-3 pt-0.5 pb-2.5 text-muted-foreground">
        <IconButton label={t('mail:quickReply')} onClick={(event) => onRespond('reply', openIntent(event))}>
          <HugeiconsIcon icon={MailReply01Icon} />
        </IconButton>
        <IconButton label={t('mail:quickReplyAll')} onClick={(event) => onRespond('replyAll', openIntent(event))}>
          <HugeiconsIcon icon={MailReplyAll01Icon} />
        </IconButton>
        <IconButton label={t('mail:quickForward')} onClick={(event) => onRespond('forward', openIntent(event))}>
          <HugeiconsIcon icon={Forward01Icon} />
        </IconButton>
        {editAsNew && (
          <IconButton label={t('mail:editAsNew')} onClick={(event) => onRespond('editAsNew', openIntent(event))}>
            <HugeiconsIcon icon={PencilEdit02Icon} />
          </IconButton>
        )}
      </div>
    )
  }

  const showReplyAll = recipientCount > 1
  const pillClass = 'inline-flex h-7 items-center gap-1.5 rounded-full bg-muted/60 px-3 text-xs font-medium text-foreground/85 transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none dark:bg-white/[0.06] dark:hover:bg-white/[0.11]'
  return (
    <div className="flex flex-wrap items-center gap-1.5 px-4 pt-1 pb-3">
      <button
        type="button"
        aria-label={t('mail:quickReply')}
        onClick={(event) => onRespond('reply', openIntent(event))}
        className={pillClass}
      >
        <HugeiconsIcon icon={MailReply01Icon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
        <span>{t('mail:reply')}</span>
      </button>
      {showReplyAll && (
        <button
          type="button"
          aria-label={t('mail:quickReplyAll')}
          onClick={(event) => onRespond('replyAll', openIntent(event))}
          className={pillClass}
        >
          <HugeiconsIcon icon={MailReplyAll01Icon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
          <span>{t('mail:replyAll')}</span>
        </button>
      )}
      <button
        type="button"
        aria-label={t('mail:quickForward')}
        onClick={(event) => onRespond('forward', openIntent(event))}
        className={pillClass}
      >
        <HugeiconsIcon icon={Forward01Icon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
        <span>{t('mail:forward')}</span>
      </button>
      {editAsNew && (
        <button
          type="button"
          aria-label={t('mail:editAsNew')}
          onClick={(event) => onRespond('editAsNew', openIntent(event))}
          className={pillClass}
        >
          <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
          <span>{t('mail:editAsNew')}</span>
        </button>
      )}
    </div>
  )
}
