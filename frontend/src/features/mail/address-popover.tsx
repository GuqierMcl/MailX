import { useEffect, useRef, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { writeClipboardText } from '@/lib/clipboard'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  Copy01Icon,
  FlashIcon,
  InboxIcon,
  Notification03Icon,
  PencilEdit02Icon,
  RefreshIcon,
  Search01Icon,
  SparklesIcon,
  Tick02Icon,
  UnavailableIcon,
  UserIcon,
  UserMultiple02Icon,
  UserSearch01Icon,
} from '@hugeicons/core-free-icons'
import type { MailAddress, MailCategory } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { Button } from '@/components/ui/button'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Input } from '@/components/ui/input'
import { Switch } from '@/components/ui/switch'
import { toast } from '@/components/ui/toast'
import { normalizeContactAddress, useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { useAssistantUsable } from '@/features/ai/use-assistant-usable'
import { contactKeys } from '@/lib/query-client'
import { effectiveNotificationScope } from '@/features/notifications/defaults'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import {
  DEFAULT_EMAIL_SUMMARY,
  useSettings,
  useUpdateAssistant,
  useUpdateNotifications,
} from '@/features/settings/settings-queries'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { sanitizeDraftRecipient } from './mailto'
import { categoryDisplayName, categoryIconElement } from './category-utils'
import { GroupingModeSelect } from './contact-aggregation-dialog'
import { SenderAvatar } from './sender-avatar'
import { useMailCategories } from './use-mail-categories'

export type AddressActions = {
  onComposeTo?: (recipient: MailAddress, intent?: OpenIntent, accountId?: string) => void
  onViewContact?: (person: MailAddress) => void
  onOpenContact?: (contactId: string, edit?: boolean) => void
  viewingContact?: string | { address: string; senderName?: string | null } | null
  onSearchAddress?: (address: string) => void
  isAggregated?: (target: MailAddress | string) => boolean
  groupBySubject?: (person: MailAddress) => boolean
  onGroupMode?: (person: MailAddress, enabled: boolean) => void
  onAggregate?: (person: MailAddress, aggregate: boolean) => void
  isPriority?: (address: string) => boolean
  onSetPriority?: (person: MailAddress, priority: boolean) => void
  isBlocked?: (address: string) => boolean
  onBlock?: (person: MailAddress) => void
  onUnblock?: (person: MailAddress) => void
  isOwnAddress?: (address: string) => boolean
  getSenderCategory?: (address: string) => { effective: MailCategory; override: MailCategory | null; showInMainList: boolean }
  onSetSenderCategory?: (person: MailAddress, category: MailCategory | null) => void
  onSetShowInMainList?: (person: MailAddress, show: boolean) => void
}

function formattedAddress(address: MailAddress): string {
  const email = address.address.trim()
  const name = address.name?.trim()
  return name ? `${name} <${email}>` : email
}

async function copyAddressText(text: string, successMessage: string): Promise<boolean> {
  const copied = await writeClipboardText(text)
  if (copied) toast.success(successMessage)
  else toast.error(t('mail:copyEmailAddressFailed'))
  return copied
}

export function PlainAddress({
  address,
  label,
  className,
  showAngleAddress = true,
}: {
  address: MailAddress
  label?: string
  className?: string
  showAngleAddress?: boolean
}) {
  const trimmedAddress = address.address.trim()
  const title = formattedAddress(address)
  if (label !== undefined) {
    return (
      <span className={cn('select-text', className)} title={title || undefined}>
        {showAngleAddress && trimmedAddress && !label.includes(trimmedAddress)
          ? `${label} <${trimmedAddress}>`
          : label}
      </span>
    )
  }
  const name = address.name?.trim()
  if (!showAngleAddress) {
    return (
      <span className={cn('select-text', className)} title={title || undefined}>
        {name || trimmedAddress}
      </span>
    )
  }
  return (
    <span className={cn('select-text', className)} title={title || undefined}>
      {name ? `${name} <${trimmedAddress}>` : trimmedAddress}
    </span>
  )
}

export function AddressBoundary({
  client,
  address,
  label,
  className,
  showAngleAddress = true,
  resetKey,
  children,
}: {
  client: MailxClient
  address: MailAddress
  label?: string
  className?: string
  showAngleAddress?: boolean
  resetKey?: string | null
  children: ReactNode
}) {
  return (
    <FailureBoundary
      area="contactCard"
      onFailure={reportFailureTo(client)}
      resetKey={resetKey ?? address.address}
      fallback={() => (
        <PlainAddress
          address={address}
          label={label}
          className={className}
          showAngleAddress={showAngleAddress}
        />
      )}
    >
      {children}
    </FailureBoundary>
  )
}

export function AddressChip({
  client,
  accountId,
  address,
  label,
  originalName,
  variant = 'inline',
  align = 'start',
  actions,
  onOpen,
  className,
  selectable = false,
  selected = false,
  hasSelection = false,
  onCopySelection,
  onMenuOpenChange,
}: {
  client: MailxClient
  accountId: string
  address: MailAddress
  /** Optional display label override (e.g. `我` in thread card headers). */
  label?: string
  /** The display name exactly as it appeared in the mail header, before any local contact override. */
  originalName?: string | null
  variant?: 'sender' | 'inline'
  align?: 'start' | 'end'
  actions?: AddressActions
  onOpen?: () => void
  className?: string
  /** Let the address text participate in native selection instead of rendering a native button. */
  selectable?: boolean
  /** Selected for a batch copy in the reading header; also exposed as aria-pressed. */
  selected?: boolean
  /** Whether the reading row currently has selected address text. */
  hasSelection?: boolean
  /** Copy selected reading-row addresses as bare comma-separated text. */
  onCopySelection?: () => void
  /** Notifies the reading row while this address menu is open so its selection snapshot stays stable. */
  onMenuOpenChange?: (open: boolean) => void
}) {
  useTranslation()
  const [open, setOpen] = useState(false)
  const [menuOpen, setMenuOpen] = useState(false)
  const [initialEdit, setInitialEdit] = useState<'create' | 'rename' | null>(null)
  const triggerRef = useRef<HTMLElement | null>(null)
  const contactDirectory = useContactDirectory()
  const trimmedAddress = address.address.trim()

  if (!trimmedAddress) {
    return <PlainAddress address={address} label={label} className={className} />
  }

  const trimmedLower = trimmedAddress.toLowerCase()
  const resolvedDirectoryContact = contactDirectory.resolve(trimmedLower)
  const name = address.name?.trim()
  const hasDistinctName = Boolean(name && name.toLowerCase() !== trimmedLower)
  const copyDisplayName = resolvedDirectoryContact?.contact.displayName.trim() || name || ''
  const hasCopyDisplayName = Boolean(copyDisplayName && copyDisplayName.toLowerCase() !== trimmedLower)
  const title = hasDistinctName ? formattedAddress(address) : trimmedAddress
  const draftRecipient = sanitizeDraftRecipient(address)
  const canCompose = Boolean(actions?.onComposeTo && draftRecipient)
  const viewingAddr = typeof actions?.viewingContact === 'string'
    ? actions.viewingContact.trim().toLowerCase()
    : actions?.viewingContact?.address.trim().toLowerCase() ?? null
  const viewingSender = typeof actions?.viewingContact === 'object' && actions.viewingContact !== null
    ? (actions.viewingContact.senderName?.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '').replace(/[A-Z]/g, (ch) => ch.toLowerCase()) || null)
    : null
  const currentSenderKey = (originalName?.trim() || name)?.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '').replace(/[A-Z]/g, (ch) => ch.toLowerCase()) || null
  const sameViewedContact = viewingAddr !== null
    && trimmedLower === viewingAddr
    && (viewingSender === null || viewingSender === currentSenderKey)
  const canViewContact = Boolean(actions?.onViewContact && !sameViewedContact)
  const canSearch = Boolean(actions?.onSearchAddress)

  const wrapClass = 'break-words [overflow-wrap:anywhere]'
  const triggerContent = variant === 'sender'
    ? label !== undefined
      ? (
        <>
          <span className="min-w-0 truncate font-bold text-foreground transition-colors group-hover/address:text-blue-600 group-data-popup-open/address:text-blue-600 dark:group-hover/address:text-blue-400 dark:group-data-popup-open/address:text-blue-400">
            {label}
          </span>
          {!label.includes(trimmedAddress) && (
            <span className="ml-1.5 max-w-[calc(100%-0.375rem)] shrink-0 truncate font-normal text-blue-600 decoration-blue-600/70 underline-offset-3 group-hover/address:underline group-data-popup-open/address:underline dark:text-blue-400 dark:decoration-blue-400/70">
              {trimmedAddress}
            </span>
          )}
        </>
      )
      : hasDistinctName
        ? (
          <>
            <span className="min-w-0 truncate font-bold text-foreground">
              {name}
            </span>
            <span className="ml-1.5 max-w-[calc(100%-0.375rem)] shrink-0 truncate font-normal text-blue-600 decoration-blue-600/70 underline-offset-3 group-hover/address:underline group-data-popup-open/address:underline dark:text-blue-400 dark:decoration-blue-400/70">
              {trimmedAddress}
            </span>
          </>
        )
        : (
          <span className="max-w-full truncate font-bold text-blue-600 decoration-blue-600/70 underline-offset-3 group-hover/address:underline group-data-popup-open/address:underline dark:text-blue-400 dark:decoration-blue-400/70">
            {trimmedAddress}
          </span>
        )
    : label !== undefined
      ? <span className="break-words font-semibold">{label}</span>
      : hasDistinctName
        ? (
          <span className={wrapClass}>
            <span className="font-semibold">{name}</span>
            <span className="font-normal"> &lt;{trimmedAddress}&gt;</span>
          </span>
        )
        : <span className={wrapClass}>{trimmedAddress}</span>

  return (
    <ContextMenu
      open={menuOpen}
      onOpenChange={(next) => {
        setMenuOpen(next)
        onMenuOpenChange?.(next)
        if (next) {
          setOpen(false)
          setInitialEdit(null)
          onOpen?.()
        }
      }}
    >
      <Popover
        open={open}
        onOpenChange={(next) => {
          setOpen(next)
          setInitialEdit(null)
          if (next) {
            setMenuOpen(false)
            onOpen?.()
          }
        }}
      >
        <ContextMenuTrigger
          render={(
            <PopoverTrigger
              ref={(element) => { triggerRef.current = element }}
              nativeButton={!selectable}
              render={selectable ? <span /> : undefined}
              aria-label={title || trimmedAddress}
              aria-pressed={selectable ? selected : undefined}
              title={title || undefined}
              data-selected={selectable && selected ? '' : undefined}
              style={selectable ? { userSelect: 'text', WebkitUserSelect: 'text' } : undefined}
              className={cn(
                // Compensate `max-w` for `px-1.5 -mx-1.5` (0.75rem total) so border-box sizing
                // does not shrink the sender name by 12px when the wrapper fits max-content width.
                variant === 'sender'
                  ? 'group/address inline-flex max-w-[calc(100%+0.75rem)] min-w-0 cursor-pointer items-baseline rounded-md px-1.5 py-0.5 -mx-1.5 -my-0.5 text-left transition-colors hover:bg-blue-500/8 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none data-popup-open:bg-blue-500/12'
                  : 'inline cursor-pointer rounded px-1 py-0.5 -mx-1 -my-0.5 text-left text-blue-600 decoration-blue-600/70 underline-offset-3 transition-colors hover:bg-blue-500/8 hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none data-popup-open:bg-blue-500/12 data-popup-open:underline dark:text-blue-400 dark:decoration-blue-400/70',
                selectable && 'select-text data-selected:bg-[var(--mail-selection)] data-selected:text-foreground data-selected:ring-2 data-selected:ring-[var(--mail-selection-accent)] data-selected:ring-inset dark:data-selected:text-foreground',
                className,
              )}
            />
          )}
          onContextMenu={(event) => {
            if (triggerRef.current) anchorContextMenuAt(event, triggerRef.current)
          }}
        >
          {triggerContent}
        </ContextMenuTrigger>
        <PopoverContent
          align={align}
          aria-label={t('mail:addressCardLabel', { address: trimmedAddress })}
          className="w-72 gap-2 p-2.5"
          onKeyDown={(event) => {
            if (event.key === 'Escape') event.stopPropagation()
          }}
        >
          {open && (
            <AddressPopoverBody
              client={client}
              accountId={accountId}
              address={address}
              originalName={originalName}
              actions={actions}
              initialEdit={initialEdit}
              onClose={() => {
                setInitialEdit(null)
                setOpen(false)
              }}
            />
          )}
        </PopoverContent>
      </Popover>
      <ContextMenuContent
        aria-label={t('mail:addressMenuLabel', { address: trimmedAddress })}
        className="w-52"
      >
        {hasSelection && onCopySelection && (
          <>
            <ContextMenuItem onClick={() => void onCopySelection()}>
              <HugeiconsIcon icon={Copy01Icon} />
              <span>{t('mail:copySelectedText')}</span>
            </ContextMenuItem>
            <ContextMenuSeparator />
          </>
        )}
        <ContextMenuItem onClick={() => void copyAddressText(trimmedAddress, t('mail:emailAddressCopied'))}>
          <HugeiconsIcon icon={Copy01Icon} />
          <span>{t('mail:copyEmailAddress')}</span>
        </ContextMenuItem>
        {hasCopyDisplayName && (
          <ContextMenuItem onClick={() => void copyAddressText(`${copyDisplayName} <${trimmedAddress}>`, t('mail:nameAndAddressCopied'))}>
            <HugeiconsIcon icon={Copy01Icon} />
            <span>{t('mail:copyNameAndAddress')}</span>
          </ContextMenuItem>
        )}
        <ContextMenuSeparator />
        {resolvedDirectoryContact ? (
          <>
            <ContextMenuItem
              onClick={() => {
                setMenuOpen(false)
                setInitialEdit('rename')
                setOpen(true)
              }}
            >
              <HugeiconsIcon icon={PencilEdit02Icon} />
              <span>{t('mail:addressCardEditName')}</span>
            </ContextMenuItem>
            {actions?.onOpenContact && (
              <ContextMenuItem
                onClick={() => {
                  setMenuOpen(false)
                  actions.onOpenContact?.(resolvedDirectoryContact.contact.id, true)
                }}
              >
                <HugeiconsIcon icon={UserIcon} />
                <span>{t('mail:addressCardEditContact')}</span>
              </ContextMenuItem>
            )}
          </>
        ) : (
          <ContextMenuItem
            onClick={() => {
              setMenuOpen(false)
              setInitialEdit('create')
              setOpen(true)
            }}
          >
            <HugeiconsIcon icon={UserIcon} />
            <span>{t('mail:addressCardSaveContact')}</span>
          </ContextMenuItem>
        )}
        {(canCompose || canViewContact || canSearch) && (
          <>
            <ContextMenuSeparator />
            {canCompose && draftRecipient && (
              <ContextMenuItem
                onClick={(event) => {
                  setMenuOpen(false)
                  actions?.onComposeTo?.(draftRecipient, openIntent(event), accountId)
                }}
              >
                <HugeiconsIcon icon={PencilEdit02Icon} />
                <span>{t('mail:addressCardCompose')}</span>
              </ContextMenuItem>
            )}
            {canViewContact && (
              <ContextMenuItem
                onClick={() => {
                  setMenuOpen(false)
                  actions?.onViewContact?.({ ...address, name: originalName?.trim() || address.name })
                }}
              >
                <HugeiconsIcon icon={UserSearch01Icon} />
                <span>{t('mail:viewContactMail')}</span>
              </ContextMenuItem>
            )}
            {canSearch && (
              <ContextMenuItem
                onClick={() => {
                  setMenuOpen(false)
                  actions?.onSearchAddress?.(trimmedAddress)
                }}
              >
                <HugeiconsIcon icon={Search01Icon} />
                <span>{t('mail:addressCardSearchMail')}</span>
              </ContextMenuItem>
            )}
          </>
        )}
      </ContextMenuContent>
    </ContextMenu>
  )
}

function AddressPopoverBody({
  client,
  accountId,
  address,
  originalName,
  actions,
  initialEdit = null,
  onClose,
}: {
  client: MailxClient
  accountId: string
  address: MailAddress
  originalName?: string | null
  actions?: AddressActions
  initialEdit?: 'create' | 'rename' | null
  onClose: () => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const contactDirectory = useContactDirectory()
  const canonical = address.address.trim()
  const canonicalLower = canonical.toLowerCase()
  const [copied, setCopied] = useState(false)
  const directoryMatch = contactDirectory.resolve(canonicalLower)
  const [editingContact, setEditingContact] = useState<'create' | 'rename' | null>(() => initialEdit)
  const [contactNameDraft, setContactNameDraft] = useState(() => {
    if (initialEdit === 'rename') return directoryMatch?.contact.displayName ?? address.name?.trim() ?? ''
    if (initialEdit === 'create') return originalName?.trim() || address.name?.trim() || canonicalLower.split('@')[0] || canonicalLower
    return ''
  })
  const [savingContact, setSavingContact] = useState(false)
  const settings = useSettings(client)
  const { enabledCategories, categoriesById } = useMailCategories(client)
  const updateNotifications = useUpdateNotifications(client)
  const updateAssistant = useUpdateAssistant(client)
  const assistant = useAssistantUsable(client)
  const contactsQuery = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => client.listContacts(),
  })
  const resolvedContact = (() => {
    for (const contact of contactsQuery.data ?? []) {
      const email = contact.emails.find((entry) => normalizeContactAddress(entry.address) === canonicalLower)
      if (email) return { contact, email }
    }
    return directoryMatch
  })()
  const [signatureDismissed, setSignatureDismissed] = useState(false)
  const needsSignatureEnrich = Boolean(
    resolvedContact
    && (!resolvedContact.contact.company.trim() || !resolvedContact.contact.title.trim() || !resolvedContact.contact.phone.trim()),
  )
  const signatureQuery = useQuery({
    queryKey: contactKeys.signature([canonicalLower]),
    queryFn: () => client.extractContactSignature([canonicalLower]),
    enabled: Boolean(canonicalLower) && needsSignatureEnrich && !signatureDismissed,
  })
  const signaturePatch = (() => {
    const data = signatureQuery.data
    if (!data || !resolvedContact) return null
    const nextCompany = !resolvedContact.contact.company.trim() && data.company ? data.company : null
    const nextTitle = !resolvedContact.contact.title.trim() && data.title ? data.title : null
    const nextPhone = !resolvedContact.contact.phone.trim() && data.phone ? data.phone : null
    if (!nextCompany && !nextTitle && !nextPhone) return null
    return {
      company: nextCompany,
      title: nextTitle,
      phone: nextPhone,
      summary: [nextTitle, nextCompany, nextPhone].filter(Boolean).join(' · '),
    }
  })()

  const [applyingSignature, setApplyingSignature] = useState(false)
  const applySignaturePatch = () => {
    if (!resolvedContact || !signaturePatch || applyingSignature) return
    setApplyingSignature(true)
    void client.upsertContact({
      id: resolvedContact.contact.id,
      displayName: resolvedContact.contact.displayName,
      emails: resolvedContact.contact.emails.map((email) => ({ address: email.address, label: email.label, isPrimary: email.isPrimary })),
      company: signaturePatch.company ?? resolvedContact.contact.company,
      title: signaturePatch.title ?? resolvedContact.contact.title,
      phone: signaturePatch.phone ?? resolvedContact.contact.phone,
      notes: resolvedContact.contact.notes,
      isStarred: resolvedContact.contact.isStarred,
      groupIds: resolvedContact.contact.groupIds,
    }).then(() => {
      setSignatureDismissed(true)
      toast.success(t('contacts:signatureApplied'))
      void queryClient.invalidateQueries({ queryKey: contactKeys.all })
    }, (error) => {
      toast.error(t('mail:addressCardSaveFailed'), { description: errorText(error) })
    }).finally(() => {
      setApplyingSignature(false)
    })
  }

  useEffect(() => {
    if (!copied) return
    const timer = window.setTimeout(() => setCopied(false), 1500)
    return () => window.clearTimeout(timer)
  }, [copied])

  const name = address.name?.trim() || null
  const savedName = resolvedContact?.contact.displayName ?? null
  const draftRecipient = sanitizeDraftRecipient(address)
  const canCompose = Boolean(actions?.onComposeTo && draftRecipient)
  const viewingAddr = typeof actions?.viewingContact === 'string'
    ? actions.viewingContact.trim().toLowerCase()
    : actions?.viewingContact?.address.trim().toLowerCase() ?? null
  const viewingSender = typeof actions?.viewingContact === 'object' && actions.viewingContact !== null
    ? (actions.viewingContact.senderName?.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '').replace(/[A-Z]/g, (ch) => ch.toLowerCase()) || null)
    : null
  const currentSenderKey = (originalName?.trim() || name)?.replace(/^[ \t\n\r]+|[ \t\n\r]+$/g, '').replace(/[A-Z]/g, (ch) => ch.toLowerCase()) || null
  const sameViewedContact = viewingAddr !== null
    && canonicalLower === viewingAddr
    && (viewingSender === null || viewingSender === currentSenderKey)
  const canViewContact = Boolean(actions?.onViewContact && !sameViewedContact)
  const canSearch = Boolean(actions?.onSearchAddress)
  const canAggregate = Boolean(actions?.isAggregated && actions?.onAggregate)
  const senderBlocked = Boolean(actions?.isBlocked?.(canonical))
  const senderPriority = !senderBlocked && Boolean(actions?.isPriority?.(canonical))
  const ownAddress = Boolean(actions?.isOwnAddress?.(canonical))
  const canPriority = Boolean(actions?.isPriority && actions?.onSetPriority)
  const canUnblock = senderBlocked && Boolean(actions?.onUnblock)
  const canBlock = !senderBlocked && !ownAddress && Boolean(actions?.onBlock)
  const categoryInfo = !senderBlocked && !ownAddress && actions?.getSenderCategory
    ? actions.getSenderCategory(canonical)
    : null
  const canChangeCategory = Boolean(categoryInfo && actions?.onSetSenderCategory)
  const showMainListToggle = Boolean(
    categoryInfo
    && categoryInfo.effective !== 'personal'
    && actions?.onSetShowInMainList,
  )

  const notifications = settings.data?.settings.notifications
  const globalOff = notifications ? !notifications.enabled : false
  const accountMuted = notifications ? notifications.mutedAccounts.includes(accountId) : false
  const senderMuted = notifications
    ? notifications.mutedSenders.some((item) => item.trim().toLowerCase() === canonicalLower)
    : false
  const effectiveNotifyScope = effectiveNotificationScope(notifications)
  const notifyChecked = !globalOff && !accountMuted && !senderMuted
  const notifyDisabled = settings.isPending || settings.isError || updateNotifications.isPending || globalOff || accountMuted
  const notifyHint = globalOff
    ? t('mail:addressCardNotificationsDisabled')
    : accountMuted
      ? t('mail:addressCardAccountMuted')
      : effectiveNotifyScope === 'priorityOnly' && !senderPriority
        ? t('mail:addressCardPriorityOnlyHint')
        : effectiveNotifyScope === 'mainList'
          && categoryInfo
          && categoryInfo.effective !== 'personal'
          && !senderPriority
          && !categoryInfo.showInMainList
          ? t('mail:addressCardMainListNotifyHint')
          : undefined

  const assistantPrefs = settings.data?.settings.assistant
  const summaryPrefs = assistantPrefs?.summary ?? DEFAULT_EMAIL_SUMMARY
  const accountExcluded = Boolean(assistantPrefs?.excludedAccounts.includes(accountId))
  const showSummary = assistant.usable && !accountExcluded
  const summaryChecked = summaryPrefs.senders.some((item) => item.trim().toLowerCase() === canonicalLower)
  const summaryDisabled = settings.isPending || settings.isError || updateAssistant.isPending

  const copyAddress = async () => {
    setCopied(await copyAddressText(canonical, t('mail:emailAddressCopied')))
  }

  const toggleNotifications = (wanted: boolean) => {
    if (!notifications || notifyDisabled) return
    const rest = notifications.mutedSenders.filter((item) => item.trim().toLowerCase() !== canonicalLower)
    const nextMuted = wanted ? rest : [...rest, canonicalLower].sort()
    updateNotifications.mutate(
      { mutedSenders: nextMuted },
      {
        onError: (error) => {
          toast.error(t('mail:addressCardNotificationFailed'), { description: errorText(error) })
        },
      },
    )
  }

  const toggleSummary = (wanted: boolean) => {
    if (summaryDisabled) return
    const rest = summaryPrefs.senders.filter((item) => item.trim().toLowerCase() !== canonicalLower)
    const nextSenders = wanted ? [...rest, canonicalLower] : rest
    updateAssistant.mutate(
      { summary: { ...summaryPrefs, senders: nextSenders } },
      {
        onError: (error) => {
          toast.error(t('mail:addressCardSummaryFailed'), { description: errorText(error) })
        },
      },
    )
  }

  const beginCreateContact = () => {
    setContactNameDraft(originalName?.trim() || name || canonicalLower.split('@')[0] || canonicalLower)
    setEditingContact('create')
  }

  const beginRenameContact = () => {
    setContactNameDraft(resolvedContact?.contact.displayName ?? '')
    setEditingContact('rename')
  }

  const submitContact = () => {
    if (savingContact || !editingContact) return
    const displayName = contactNameDraft.trim()
    if (!displayName) return
    const request = editingContact === 'rename' && resolvedContact
      ? {
          id: resolvedContact.contact.id,
          displayName,
          emails: resolvedContact.contact.emails.map((email) => ({ address: email.address, label: email.label, isPrimary: email.isPrimary })),
          company: resolvedContact.contact.company,
          title: resolvedContact.contact.title,
          phone: resolvedContact.contact.phone,
          notes: resolvedContact.contact.notes,
          isStarred: resolvedContact.contact.isStarred,
          groupIds: resolvedContact.contact.groupIds,
        }
      : {
          displayName,
          emails: [{ address: canonicalLower, label: '', isPrimary: true }],
          company: '',
          title: '',
          phone: '',
          notes: '',
          isStarred: false,
          groupIds: [] as string[],
        }
    setSavingContact(true)
    void client.upsertContact(request).then(
      () => {
        setSavingContact(false)
        setEditingContact(null)
        toast.success(t('mail:addressCardSaved'))
        void queryClient.invalidateQueries({ queryKey: contactKeys.list() })
      },
      (error) => {
        setSavingContact(false)
        toast.error(t('mail:addressCardSaveFailed'), { description: errorText(error) })
      },
    )
  }

  const headingName = savedName ?? name
  const headerOriginal = originalName?.trim() || null
  const showOriginalName = Boolean(resolvedContact && headerOriginal && headerOriginal !== savedName)
  const orgLine = [resolvedContact?.contact.company.trim(), resolvedContact?.contact.title.trim()]
    .filter(Boolean)
    .join(' · ')
  const contactNotes = resolvedContact?.contact.notes.trim() || null

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-2.5 px-1 pt-0.5">
        <SenderAvatar sender={address} accountId={accountId} size="lg" />
        <div className="min-w-0 flex-1">
          {headingName && (
            <div className="truncate text-sm font-semibold text-foreground select-text" title={headingName}>
              {headingName}
            </div>
          )}
          <div
            className={cn('truncate text-xs select-text', headingName ? 'text-muted-foreground' : 'font-semibold text-foreground')}
            title={canonical}
          >
            {canonical}
          </div>
          {showOriginalName && (
            <div className="truncate text-[11px] text-muted-foreground select-text" title={headerOriginal ?? undefined}>
              {t('mail:addressCardOriginalName', { name: headerOriginal })}
            </div>
          )}
          {orgLine && (
            <div className="truncate text-[11px] text-muted-foreground select-text" title={orgLine}>
              {orgLine}
            </div>
          )}
          {canChangeCategory && categoryInfo && (
            <div className="mt-1">
              <DropdownMenu>
                <DropdownMenuTrigger
                  aria-label={t('mail:addressCardCategoryLabel')}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-full bg-muted/60 px-2 py-0.5 text-[11px] font-medium text-foreground/85 transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  <HugeiconsIcon
                    icon={categoryIconElement(categoriesById.get(categoryInfo.effective)?.icon)}
                    className="size-3 shrink-0"
                    style={categoriesById.get(categoryInfo.effective)?.color ? { color: categoriesById.get(categoryInfo.effective)?.color } : undefined}
                    aria-hidden
                  />
                  <span>{categoryDisplayName(categoryInfo.effective, categoriesById)}</span>
                  <HugeiconsIcon icon={ArrowDown01Icon} className="size-3 shrink-0 text-muted-foreground" aria-hidden />
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="w-44">
                  {enabledCategories.map((cat) => (
                    <DropdownMenuItem
                      key={cat.id}
                      onClick={() => actions?.onSetSenderCategory?.(address, cat.id)}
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
                      <DropdownMenuItem onClick={() => actions?.onSetSenderCategory?.(address, null)}>
                        <HugeiconsIcon icon={RefreshIcon} className="size-3.5" />
                        {t('mail:categoryResetAuto')}
                      </DropdownMenuItem>
                    </>
                  )}
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          )}
        </div>
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t('mail:copyEmailAddress')}
          onClick={copyAddress}
        >
          <HugeiconsIcon icon={copied ? Tick02Icon : Copy01Icon} className="size-3.5" />
        </Button>
      </div>

      {contactNotes && !editingContact && (
        <p className="line-clamp-3 px-1 text-xs whitespace-pre-wrap text-muted-foreground select-text">
          {contactNotes}
        </p>
      )}

      {signaturePatch && !editingContact && !signatureDismissed && (
        <div className="flex items-center justify-between gap-1 rounded-lg bg-muted/50 px-2 py-1.5 text-[11px]">
          <span className="min-w-0 flex-1 truncate text-foreground/85" title={signaturePatch.summary}>
            {t('contacts:signatureDetected', { summary: signaturePatch.summary })}
          </span>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            className="h-5 shrink-0 px-1.5 text-[10px]"
            disabled={applyingSignature}
            onClick={applySignaturePatch}
          >
            {t('contacts:signatureApply')}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-5 shrink-0 px-1 text-[10px] text-muted-foreground"
            disabled={applyingSignature}
            onClick={() => setSignatureDismissed(true)}
          >
            {t('contacts:dismiss')}
          </Button>
        </div>
      )}

      {editingContact ? (
        <form
          className="flex flex-col gap-1.5 rounded-md bg-muted/40 p-2"
          onSubmit={(event) => {
            event.preventDefault()
            submitContact()
          }}
        >
          <label htmlFor="address-card-contact-name" className="text-[11px] text-muted-foreground">
            {t('mail:addressCardSaveContactName')}
          </label>
          <Input
            id="address-card-contact-name"
            value={contactNameDraft}
            autoFocus
            maxLength={120}
            disabled={savingContact}
            onChange={(event) => setContactNameDraft(event.target.value)}
          />
          <div className="flex justify-end gap-1">
            <Button type="button" variant="ghost" size="sm" disabled={savingContact} onClick={() => setEditingContact(null)}>
              {t('composer:action.cancel')}
            </Button>
            <Button type="submit" size="sm" disabled={savingContact || !contactNameDraft.trim()}>
              {t('mail:addressCardSave')}
            </Button>
          </div>
        </form>
      ) : contactsQuery.isPending ? (
        <div className="px-2 py-1.5 text-xs text-muted-foreground">{t('mail:addressCardLoadingContact')}</div>
      ) : contactsQuery.isError ? (
        <ActionRow icon={RefreshIcon} label={t('mail:addressCardLoadFailed')} onClick={() => void contactsQuery.refetch()} />
      ) : (
        <div className="flex flex-col gap-0.5">
          {resolvedContact ? (
            <>
              <ActionRow icon={PencilEdit02Icon} label={t('mail:addressCardEditName')} onClick={() => beginRenameContact()} />
              {actions?.onOpenContact && (
                <ActionRow
                  icon={UserIcon}
                  label={t('mail:addressCardEditContact')}
                  onClick={() => {
                    onClose()
                    actions.onOpenContact?.(resolvedContact.contact.id, true)
                  }}
                />
              )}
            </>
          ) : (
            <ActionRow icon={UserIcon} label={t('mail:addressCardSaveContact')} onClick={() => beginCreateContact()} />
          )}
        </div>
      )}

      {(canCompose || canViewContact || canSearch || (headingName && headingName.toLowerCase() !== canonicalLower)) && (
        <div className="flex flex-col gap-0.5">
          {headingName && headingName.toLowerCase() !== canonicalLower && (
            <ActionRow
              icon={Copy01Icon}
              label={t('mail:copyNameAndAddress')}
              onClick={() => void copyAddressText(`${headingName} <${canonical}>`, t('mail:nameAndAddressCopied'))}
            />
          )}
          {canCompose && draftRecipient && (
            <ActionRow
              icon={PencilEdit02Icon}
              label={t('mail:addressCardCompose')}
              onClick={(event) => {
                onClose()
                actions?.onComposeTo?.(draftRecipient, openIntent(event), accountId)
              }}
            />
          )}
          {canViewContact && (
            <ActionRow
              icon={UserSearch01Icon}
              label={t('mail:viewContactMail')}
              onClick={() => {
                onClose()
                actions?.onViewContact?.({ ...address, name: originalName?.trim() || address.name })
              }}
            />
          )}
          {canSearch && (
            <ActionRow
              icon={Search01Icon}
              label={t('mail:addressCardSearchMail')}
              onClick={() => {
                onClose()
                actions?.onSearchAddress?.(canonical)
              }}
            />
          )}
        </div>
      )}

      <div className="flex flex-col gap-1 pt-0.5">
        {showMainListToggle && categoryInfo && actions && (
          <PreferenceRow
            icon={InboxIcon}
            label={t('mail:addressCardShowInMainList')}
            hint={senderPriority ? t('mail:addressCardMainListPriorityHint') : t('mail:addressCardMainListHint')}
            checked={senderPriority || categoryInfo.showInMainList}
            disabled={senderPriority}
            onCheckedChange={(checked) => actions.onSetShowInMainList!(address, checked)}
          />
        )}
        {canPriority && actions && (
          <PreferenceRow
            icon={FlashIcon}
            label={t('mail:addressCardPriority')}
            hint={t('mail:addressCardPriorityHint')}
            checked={senderPriority}
            onCheckedChange={(checked) => actions.onSetPriority!(address, checked)}
          />
        )}
        {canAggregate && actions && (
          <PreferenceRow
            icon={UserMultiple02Icon}
            label={t('mail:addressCardGroupMail')}
            hint={t('mail:addressCardGroupHint')}
            checked={actions.isAggregated!(address)}
            onCheckedChange={(checked) => actions.onAggregate!(address, checked)}
          />
        )}
        {actions?.onGroupMode && actions.isAggregated?.(address) && (
          <div className="flex items-center justify-between gap-2 px-2 text-xs">
            <span>{t('mail:groupModeLabel')}</span>
            <GroupingModeSelect value={Boolean(actions.groupBySubject?.(address))}
              onChange={(enabled) => actions.onGroupMode?.(address, enabled)} />
          </div>
        )}
        <PreferenceRow
          icon={Notification03Icon}
          label={t('mail:addressCardNotifications')}
          hint={notifyHint}
          checked={notifyChecked}
          disabled={notifyDisabled}
          onCheckedChange={toggleNotifications}
        />
        {showSummary && (
          <PreferenceRow
            icon={SparklesIcon}
            label={t('mail:addressCardAutoSummary')}
            checked={summaryChecked}
            disabled={summaryDisabled}
            onCheckedChange={toggleSummary}
          />
        )}
      </div>
      {(canUnblock || canBlock) && actions && (
        <div className="flex flex-col gap-0.5 pt-0.5">
          {canUnblock ? (
            <ActionRow
              icon={UnavailableIcon}
              label={t('mail:unblockSender')}
              onClick={(event) => {
                event.stopPropagation()
                onClose()
                actions.onUnblock!(address)
              }}
            />
          ) : canBlock && (
            <button
              type="button"
              onClick={(event) => {
                event.stopPropagation()
                onClose()
                actions.onBlock!(address)
              }}
              className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-xs text-destructive transition-colors hover:bg-destructive/10 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
            >
              <HugeiconsIcon icon={UnavailableIcon} className="size-3.5 shrink-0" aria-hidden />
              <span className="min-w-0 flex-1 truncate">{t('mail:blockSender')}</span>
            </button>
          )}
        </div>
      )}
    </div>
  )
}

function ActionRow({
  icon,
  label,
  onClick,
}: {
  icon: IconSvgElement
  label: string
  onClick: (event: React.MouseEvent<HTMLButtonElement>) => void
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2 py-1.5 text-left text-xs text-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
    >
      <HugeiconsIcon icon={icon} className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
      <span className="min-w-0 flex-1 truncate">{label}</span>
    </button>
  )
}

function PreferenceRow({
  icon,
  label,
  hint,
  checked,
  disabled,
  onCheckedChange,
}: {
  icon: IconSvgElement
  label: string
  hint?: string
  checked: boolean
  disabled?: boolean
  onCheckedChange: (checked: boolean) => void
}) {
  return (
    <div className="flex items-center justify-between gap-2 rounded-md px-2 py-1 text-xs">
      <div className="flex min-w-0 flex-1 items-start gap-2.5">
        <HugeiconsIcon icon={icon} className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" aria-hidden />
        <div className="min-w-0 flex-1">
          <div className={cn('truncate', disabled ? 'text-muted-foreground' : 'text-foreground')}>{label}</div>
          {hint && <div className="text-[11px] leading-tight text-muted-foreground">{hint}</div>}
        </div>
      </div>
      <Switch
        size="sm"
        aria-label={label}
        checked={checked}
        disabled={disabled}
        onCheckedChange={onCheckedChange}
      />
    </div>
  )
}

export function AddressListRow({
  label,
  addresses,
  client,
  accountId,
  actions,
  onOpen,
  resetKey,
  className,
  layout = 'inline',
}: {
  label: string
  addresses: MailAddress[]
  client: MailxClient
  accountId: string
  actions?: AddressActions
  onOpen?: () => void
  resetKey?: string | null
  className?: string
  /** `detail` renders a label/value pair for the expanded header's definition grid. */
  layout?: 'inline' | 'detail'
}) {
  const contactDirectory = useContactDirectory()
  if (addresses.length === 0) return null
  if (layout === 'detail') {
    return (
      <>
        <dt className="shrink-0 text-muted-foreground">{label}</dt>
        <dd className={cn('min-w-0 text-foreground/85 select-text [overflow-wrap:anywhere]', className)}>
          {addresses.map((address, index) => {
            const resolved = withContactName(contactDirectory, address)
            return (
              <span key={`${address.address}:${index}`}>
                <AddressBoundary client={client} address={resolved} resetKey={resetKey}>
                  <AddressChip
                    client={client}
                    accountId={accountId}
                    address={resolved}
                    originalName={address.name}
                    actions={actions}
                    onOpen={onOpen}
                  />
                </AddressBoundary>
                {index < addresses.length - 1 && <span aria-hidden>{t('mail:addressSeparator')}</span>}
              </span>
            )
          })}
        </dd>
      </>
    )
  }
  return (
    <div className={cn('flex flex-wrap items-baseline gap-x-1 gap-y-0.5 text-xs text-muted-foreground', className)}>
      <span>{label}</span>
      {addresses.map((address, index) => {
        const resolved = withContactName(contactDirectory, address)
        return (
          <span key={`${address.address}:${index}`} className="inline-flex min-w-0 max-w-full items-baseline">
            <AddressBoundary client={client} address={resolved} resetKey={resetKey}>
              <AddressChip
                client={client}
                accountId={accountId}
                address={resolved}
                originalName={address.name}
                actions={actions}
                onOpen={onOpen}
              />
            </AddressBoundary>
            {index < addresses.length - 1 && <span aria-hidden>{t('mail:addressSeparator')}</span>}
          </span>
        )
      })}
    </div>
  )
}
