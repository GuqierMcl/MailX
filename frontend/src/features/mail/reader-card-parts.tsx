import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  PencilEdit02Icon,
  StarIcon,
} from '@hugeicons/core-free-icons'
import { MailForwardIcon, ReplyAllIcon, ReplyIcon } from './mail-action-icons'
import type { Account, AttachmentSummary, EmailDetail, EmailSummary, Folder, MailAddress, MailTag } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import { t } from '@/i18n'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AddressBoundary, AddressChip, AddressListRow, type AddressActions } from './address-popover'
import { SelectableAddressList } from './selectable-address-list'
import { HeaderAttachmentButton, type CopyOneAttachment, type OpenOneAttachment, type SaveOneAttachment } from './attachment-list'
import { PriorityMarkerSlot } from './blocked-sender-banner'
import type { RespondKind } from './email-menu-actions'
import { distinctReplyTo, formatFullTime, formatListTime } from './format'
import { LocalOnlyMarker } from './local-only-marker'
import { folderLabel } from './mailbox'
import { ReceivedAs } from './received-as'
import { ResponseMarker } from './response-marker'
import { SenderAvatar } from './sender-avatar'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { ReaderTagChips } from './tag-badge'
import { UnsubscribeButton } from './unsubscribe-button'
import {
  formatDeliveryOriginSummary,
  formatSenderTimeShort,
  useEmailHeaderInsights,
} from './use-email-header-insights'

/** Names shown before the collapsed recipient line abbreviates the rest. */
const COLLAPSED_RECIPIENT_LIMIT = 5

function compactRecipientSummary(addresses: MailAddress[], total = addresses.length): string | null {
  if (total <= 0) return null
  const names = addresses
    .slice(0, COLLAPSED_RECIPIENT_LIMIT)
    .map((entry) => entry.name?.trim() || entry.address.trim())
    .filter(Boolean)
  if (names.length === 0) return null
  const shown = names.join(t('mail:addressSeparator'))
  const remaining = total - names.length
  return remaining > 0
    ? `${shown} ${t('mail:threadRecipientsMore', { count: remaining })}`
    : shown
}

type EmailLocationInfo = {
  accountName: string | null
  accountColor: string | null
  folderName: string | null
}

function localizedFolderName(folder: Folder | undefined, summary: EmailSummary): string | null {
  if (summary.archived) return t('mail:archived')
  if (summary.snoozedUntil) return t('mail:snoozedView')
  return folder ? folderLabel(folder) || null : null
}

function resolveEmailLocation(
  summary: EmailSummary,
  accounts?: Account[],
  folders?: Folder[],
): EmailLocationInfo | null {
  const account = accounts?.find((item) => item.id === summary.accountId)
  const folder = folders?.find((item) => item.id === summary.folderId)
  const accountName = account?.displayName?.trim() || account?.emailAddress?.trim() || null
  const folderName = localizedFolderName(folder, summary)
  if (!accountName && !folderName) return null
  return {
    accountName,
    accountColor: account?.color ?? null,
    folderName,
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
  openOneAttachment,
  copyOneAttachment,
  hideAttachmentButton = false,
  compactResponse = false,
  onViewConversation,
  bodyReloadVersion = 0,
  onViewHeaders,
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
  openOneAttachment?: OpenOneAttachment
  copyOneAttachment?: CopyOneAttachment
  hideAttachmentButton?: boolean
  compactResponse?: boolean
  onViewConversation?: () => void
  bodyReloadVersion?: number
  onViewHeaders?: () => void
  trailingActions?: ReactNode
}) {
  useTranslation()
  const contactDirectory = useContactDirectory()
  const [expandedForId, setExpandedForId] = useState<string | null>(null)
  const recipientsOpen = expandedForId === summary.id
  const localOnly = summary.localOnly === true
  const resolvedSender = mine ? summary.from : withContactName(contactDirectory, summary.from)
  const recipientsText = email
    ? compactRecipientSummary([
        ...email.to.map((address) => withContactName(contactDirectory, address)),
        ...email.cc.map((address) => withContactName(contactDirectory, address)),
      ])
    : compactRecipientSummary(
        summary.to.addresses.map((address) => withContactName(contactDirectory, address)),
        summary.to.total,
      )
  const replyToAddresses = email ? distinctReplyTo(summary.from, email.replyTo) : []
  const location = resolveEmailLocation(summary, accounts, folders)
  const canExpandDetails = Boolean(email && (recipientsText || location || summary.from.address))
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
        className="flex items-start gap-3 px-4 pt-3 pb-2"
        onClick={onHeaderClick}
      >
        <div className="flex min-w-0 flex-1 items-start gap-2.5">
          <SenderAvatar sender={resolvedSender} accountId={summary.accountId} size="default" className="mt-0.5" />
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            <div className="flex min-w-0 items-baseline gap-2">
              <div className="flex min-w-0 max-w-full items-baseline text-sm font-medium">
                <AddressBoundary
                  client={client}
                  address={resolvedSender}
                  resetKey={summary.id}
                  className="truncate"
                >
                  <AddressChip
                    client={client}
                    accountId={summary.accountId}
                    address={resolvedSender}
                    originalName={summary.from.name}
                    {...(mine ? { label: t('mail:threadMe') } : {})}
                    variant="sender"
                    actions={addressActions}
                    onOpen={onActivate}
                  />
                </AddressBoundary>
              </div>
              {!mine && <PriorityMarkerSlot summary={summary} actions={addressActions} report={report} className="self-center" />}
              {!mine && !localOnly && (
                <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                  <UnsubscribeButton
                    key={`${summary.accountId}:${summary.id}`}
                    client={client}
                    accountId={summary.accountId}
                    unsubscribe={email?.unsubscribe}
                    senderAddress={summary.from.address}
                    senderName={summary.from.name}
                    emailId={summary.id}
                    localOnly={localOnly}
                    isOwnSender={Boolean(addressActions?.isOwnAddress?.(summary.from.address.trim().toLowerCase()))}
                    onMailto={onMailto ? (url) => onMailto(url) : undefined}
                    onBlockSender={addressActions?.onBlock ? (addr) => { addressActions.onBlock?.({ name: summary.from.name, address: addr }) } : undefined}
                    onCleanedUp={addressActions?.onSubscriptionCleanedUp}
                    className="self-center"
                  />
                </FailureBoundary>
              )}
              {localOnly && <LocalOnlyMarker />}
            </div>

            {canExpandDetails ? (
              <div className="flex min-w-0 items-center">
                <button
                  type="button"
                  aria-expanded={recipientsOpen}
                  aria-label={recipientsOpen ? t('mail:threadHideRecipients') : t('mail:threadShowRecipients')}
                  onClick={toggleDetails}
                  className="group/recipients inline-flex max-w-full min-w-0 items-center gap-1 text-xs leading-4 text-muted-foreground transition-colors hover:text-foreground focus-visible:underline focus-visible:outline-none"
                >
                  {recipientsText ? (
                    <>
                      <span className="shrink-0">{t('mail:toLabel')}</span>
                      <span
                        className="min-w-0 truncate text-blue-600 decoration-blue-600/70 underline-offset-3 group-hover/recipients:underline dark:text-blue-400 dark:decoration-blue-400/70"
                        title={recipientsText}
                      >
                        {recipientsText}
                      </span>
                    </>
                  ) : (
                    <span>{t('mail:headerDetailsToggle')}</span>
                  )}
                  <HugeiconsIcon
                    icon={ArrowDown01Icon}
                    aria-hidden="true"
                    className={cn('size-3 shrink-0 opacity-70 transition-transform duration-150', recipientsOpen && 'rotate-180')}
                  />
                </button>
              </div>
            ) : recipientsText ? (
              <div className="flex min-w-0 items-center gap-1 text-xs leading-4 text-muted-foreground">
                <span className="shrink-0">{t('mail:toLabel')}</span>
                <span className="min-w-0 truncate" title={recipientsText}>{recipientsText}</span>
              </div>
            ) : null}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1">
          {compactResponse && !localOnly && (summary.isReplied || summary.isForwarded) && (
            <ResponseMarker
              isReplied={summary.isReplied}
              isForwarded={summary.isForwarded}
              className="mr-0.5"
            />
          )}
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
                openOne={openOneAttachment}
                copyOne={copyOneAttachment}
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

      {!localOnly && !compactResponse && (summary.isReplied || summary.isForwarded) && (
        <div
          data-slot="reader-response-status"
          className="flex flex-wrap items-center gap-1.5 px-4 pb-1.5 pl-[58px] text-xs text-muted-foreground"
        >
          <HugeiconsIcon
            icon={summary.isReplied ? ReplyIcon : MailForwardIcon}
            aria-hidden="true"
            className={cn(
              'size-3.5 shrink-0',
              summary.isReplied
                ? 'text-violet-600/80 dark:text-violet-400/80'
                : 'text-orange-600/80 dark:text-orange-400/80',
            )}
          />
          <span>
            {summary.isReplied && summary.isForwarded
              ? t('mail:readerRepliedAndForwarded')
              : summary.isReplied
                ? t('mail:readerReplied')
                : t('mail:readerForwarded')}
          </span>
          {onViewConversation && (
            <button
              type="button"
              onClick={(event) => {
                event.stopPropagation()
                onViewConversation()
              }}
              className="cursor-pointer text-blue-600 decoration-blue-600/70 underline-offset-3 transition-colors hover:underline focus-visible:underline focus-visible:outline-none dark:text-blue-400 dark:decoration-blue-400/70"
            >
              {t('mail:readerViewConversation')}
            </button>
          )}
        </div>
      )}

      {showCardTags && (
        <div className="px-4 pb-1 pl-[58px] empty:hidden">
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

      {/* Keep distinct Reply-To and alias ReceivedAs visible even when details stay collapsed. */}
      {!recipientsOpen && email && (
        <div className="flex flex-col gap-0.5 px-4 pb-1.5 pl-[58px] text-xs text-muted-foreground empty:hidden [&:not(:has(*))]:hidden">
          {replyToAddresses.length > 0 && (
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
          <ReceivedAs email={email} client={client} />
        </div>
      )}

      {/* Expandable two-column details grid placed outside `data-card-header` so clicking inside never collapses conversation cards. */}
      {recipientsOpen && email && (
        <div className="px-4 pb-2.5 pl-[58px]">
          <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
            <dl className="grid grid-cols-[max-content_minmax(0,1fr)] items-baseline gap-x-3 gap-y-1 text-xs text-muted-foreground">
              <SelectableAddressList
                label={t('mail:toDetailLabel')}
                addresses={email.to}
                client={client}
                accountId={summary.accountId}
                actions={addressActions}
                onOpen={onActivate}
                resetKey={summary.id}
              />
              <SelectableAddressList
                label={t('mail:ccDetailLabel')}
                addresses={email.cc}
                client={client}
                accountId={summary.accountId}
                actions={addressActions}
                onOpen={onActivate}
                resetKey={summary.id}
              />
              <SelectableAddressList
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
                      {[location.accountName, location.folderName].filter(Boolean).join(' · ')}
                    </span>
                  </dd>
                </>
              )}
              <FailureBoundary area="readingPane" onFailure={report} resetKey={summary.id}>
                <ExpandedHeaderInsights
                  client={client}
                  summary={summary}
                  bodyReloadVersion={bodyReloadVersion}
                  onViewHeaders={onViewHeaders}
                />
              </FailureBoundary>
            </dl>
          </FailureBoundary>
        </div>
      )}

    </>
  )
}

function ExpandedHeaderInsights({
  client,
  summary,
  bodyReloadVersion,
  onViewHeaders,
}: {
  client: MailxClient
  summary: EmailSummary
  bodyReloadVersion: number
  onViewHeaders?: () => void
}) {
  useTranslation()
  const query = useEmailHeaderInsights(
    client,
    summary.id,
    summary.bodyState,
    bodyReloadVersion,
    summary.bodyState === 'ready',
  )
  const insights = query.data?.available ? query.data : null
  const senderTime = insights?.senderDate?.localZoneKnown ? formatSenderTimeShort(insights.senderDate) : null
  const deliverySummary = insights ? formatDeliveryOriginSummary(insights.origin) : null

  return (
    <>
      {senderTime && insights?.senderDate && (
        <>
          <dt className="shrink-0">{t('mail:senderTimeDetailLabel')}</dt>
          <dd
            className="min-w-0 text-foreground/80 tabular-nums select-text"
            title={`${insights.senderDate.senderLocalTime} (${insights.senderDate.utcOffsetLabel})`}
          >
            {senderTime}
          </dd>
        </>
      )}
      {deliverySummary ? (
        <>
          <dt className="shrink-0">{t('mail:deliverySourceDetailLabel')}</dt>
          <dd className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-0.5 text-foreground/80">
            <span className="min-w-0 break-words select-text">{deliverySummary}</span>
            {onViewHeaders && (
              <button
                type="button"
                onClick={(event) => {
                  event.stopPropagation()
                  onViewHeaders()
                }}
                className="shrink-0 cursor-pointer text-blue-600 decoration-blue-600/70 underline-offset-3 transition-colors hover:underline focus-visible:underline focus-visible:outline-none dark:text-blue-400 dark:decoration-blue-400/70"
              >
                {t('mail:viewHeadersShort')}
              </button>
            )}
          </dd>
        </>
      ) : onViewHeaders && (!summary.localOnly || summary.bodyState === 'ready') ? (
        <>
          <dt className="sr-only">{t('mail:deliverySourceDetailLabel')}</dt>
          <dd className="col-start-2 min-w-0">
            <button
              type="button"
              onClick={(event) => {
                event.stopPropagation()
                onViewHeaders()
              }}
              className="cursor-pointer text-blue-600 decoration-blue-600/70 underline-offset-3 transition-colors hover:underline focus-visible:underline focus-visible:outline-none dark:text-blue-400 dark:decoration-blue-400/70"
            >
              {t('mail:viewHeadersAction')}
            </button>
          </dd>
        </>
      ) : null}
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
          <HugeiconsIcon icon={ReplyIcon} />
        </IconButton>
        <IconButton label={t('mail:quickReplyAll')} onClick={(event) => onRespond('replyAll', openIntent(event))}>
          <HugeiconsIcon icon={ReplyAllIcon} />
        </IconButton>
        <IconButton label={t('mail:quickForward')} onClick={(event) => onRespond('forward', openIntent(event))}>
          <HugeiconsIcon icon={MailForwardIcon} />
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
        <HugeiconsIcon icon={ReplyIcon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
        <span>{t('mail:reply')}</span>
      </button>
      {showReplyAll && (
        <button
          type="button"
          aria-label={t('mail:quickReplyAll')}
          onClick={(event) => onRespond('replyAll', openIntent(event))}
          className={pillClass}
        >
          <HugeiconsIcon icon={ReplyAllIcon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
          <span>{t('mail:replyAll')}</span>
        </button>
      )}
      <button
        type="button"
        aria-label={t('mail:quickForward')}
        onClick={(event) => onRespond('forward', openIntent(event))}
        className={pillClass}
      >
        <HugeiconsIcon icon={MailForwardIcon} className="size-3.5 text-muted-foreground" aria-hidden="true" />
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
