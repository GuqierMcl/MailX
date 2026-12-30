import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowLeft01Icon,
  Attachment01Icon,
  Cancel01Icon,
  Copy01Icon,
  Download04Icon,
  FlashIcon,
  Mail01Icon,
  SquareArrowUpRightIcon,
  StarIcon,
  UserIcon,
  UserMultiple02Icon,
  ViewIcon,
} from '@hugeicons/core-free-icons'
import type {
  ContextParticipant,
  CorrespondentAttachment,
  EmailSummary,
  MailAddress,
  OrganizationPeer,
} from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { IconButton } from '@/components/icon-button'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { toast } from '@/components/ui/toast'
import { ContactAvatar } from '@/features/contacts/contact-card-editor'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { supports } from '@/lib/host/capabilities'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import {
  classifyAttachmentVisual,
  isPreviewableImageAttachment,
  middleTruncateFilename,
} from './attachment-format'
import { ExportActions } from '@/features/attachment-export/actions'
import { AttachmentContextMenu } from './attachment-context-menu'
import { AttachmentOpenDialog, type PendingAttachmentOpen } from './attachment-open-dialog'
import { useSettings } from '@/features/settings/settings-queries'
import { formatListTime, formatSize } from './format'
import { ImageLightbox, type LightboxImageItem } from './image-lightbox'

type CorrespondenceFilter = 'all' | 'inbound' | 'outbound'
type PreviewItem = LightboxImageItem & { item: CorrespondentAttachment }

export type ContextAnchor = {
  emailId: string
  accountId: string
  subject: string
}

export type ContextInspectorProps = {
  client: MailxClient
  emailId: string
  accountId: string
  accountIds?: string[] | null
  mode: 'docked' | 'overlay'
  anchorStack: readonly ContextAnchor[]
  onBackToAnchor: () => void
  onClose: () => void
  onOpenRelatedEmail: (email: EmailSummary) => void
  onComposeTo?: (recipient: MailAddress, accountId?: string) => void
  onOpenContact?: (contactId: string, edit?: boolean) => void
}

export function ContextInspector({
  client,
  emailId,
  accountId,
  accountIds,
  mode,
  anchorStack,
  onBackToAnchor,
  onClose,
  onOpenRelatedEmail,
  onComposeTo,
  onOpenContact,
}: ContextInspectorProps) {
  useTranslation('mail')
  const queryClient = useQueryClient()
  const [focusOverride, setFocusOverride] = useState<{ emailId: string; address: string } | null>(null)
  const [corrFilter, setCorrFilter] = useState<CorrespondenceFilter>('all')
  const [savingAddr, setSavingAddr] = useState<string | null>(null)
  const [revealTokensState, setRevealTokensState] = useState<{ emailId: string; tokens: Record<string, string> }>({
    emailId,
    tokens: {},
  })
  const [previewState, setPreviewState] = useState<{ emailId: string; index: number } | null>(null)
  const [pendingOpenState, setPendingOpenState] = useState<{ emailId: string; item: CorrespondentAttachment; prompt: PendingAttachmentOpen } | null>(null)
  const settings = useSettings(client)
  const directSave = Boolean(
    settings.data?.settings.general.downloadDirectory
    && !settings.data.settings.general.askDownloadLocation,
  )
  const revealTokens = revealTokensState.emailId === emailId ? revealTokensState.tokens : {}
  const activeEmailIdRef = useRef(emailId)
  useEffect(() => { activeEmailIdRef.current = emailId }, [emailId])

  const previewIndex = previewState?.emailId === emailId ? previewState.index : null
  const pendingOpen = pendingOpenState?.emailId === emailId ? pendingOpenState : null
  const setPreviewIndex = (index: number | null) => {
    setPreviewState(index === null ? null : { emailId, index })
  }
  const setPendingOpen = (next: { item: CorrespondentAttachment; prompt: PendingAttachmentOpen } | null) => {
    setPendingOpenState(next === null ? null : { emailId, ...next })
  }

  const focusAddress = focusOverride?.emailId === emailId ? focusOverride.address : null

  useEffect(() => {
    if (mode !== 'overlay') return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      if (previewIndex !== null || pendingOpen !== null) return
      if (document.querySelector('[role="dialog"][data-open], [role="alertdialog"][data-open], [role="dialog"][open], [role="menu"], [data-slot="popover-content"][data-open]')) {
        return
      }
      event.preventDefault()
      onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [mode, onClose, previewIndex, pendingOpen])

  const contextQuery = useQuery({
    queryKey: contactKeys.emailContext(emailId, focusAddress, accountIds),
    queryFn: () => client.getEmailContext({
      emailId,
      accountIds: accountIds && accountIds.length > 0 ? accountIds : undefined,
      focusAddress,
    }),
    enabled: Boolean(emailId),
    placeholderData: emailId ? (previousData) => previousData : undefined,
  })

  const data = contextQuery.data
  const currentAnchor = anchorStack[anchorStack.length - 1] ?? null

  const combinedCorrespondence = useMemo(() => {
    if (!data) return []
    const inbound = data.fromCorrespondent.map((email) => ({ email, direction: 'inbound' as const }))
    const outbound = data.toCorrespondent.map((email) => ({ email, direction: 'outbound' as const }))
    if (corrFilter === 'inbound') return inbound
    if (corrFilter === 'outbound') return outbound
    return [...inbound, ...outbound]
      .sort((a, b) => b.email.receivedAt.localeCompare(a.email.receivedAt))
      .slice(0, 12)
  }, [data, corrFilter])

  const previewableImages = useMemo<PreviewItem[]>(() => {
    if (!data || !client.attachmentImagePreview) return []
    return data.sharedAttachments
      .filter((item) => isPreviewableImageAttachment(item.attachment))
      .map((item) => ({
        id: `${item.emailId}:${item.attachment.id}`,
        label: item.attachment.filename || t('mail:unnamedAttachment'),
        canSave: Boolean(client.saveAttachment),
        item,
      }))
  }, [data, client.attachmentImagePreview, client.saveAttachment])

  const loadLightboxBytes = useCallback(async (entry: PreviewItem) => {
    if (!client.attachmentImagePreview) throw new Error('preview unavailable')
    return client.attachmentImagePreview(entry.item.emailId, entry.item.attachment.id)
  }, [client])

  const quickSaveParticipant = async (participant: ContextParticipant) => {
    if (savingAddr) return
    setSavingAddr(participant.primaryAddress)
    try {
      await client.upsertContact({
        displayName: participant.displayName || participant.primaryAddress.split('@')[0] || participant.primaryAddress,
        emails: [{ address: participant.primaryAddress, label: '', isPrimary: true }],
        company: '',
        title: '',
        phone: '',
        notes: '',
        isStarred: false,
        groupIds: [],
      })
      void queryClient.invalidateQueries({ queryKey: contactKeys.all })
      toast.success(t('mail:addressCardSaved'))
    } catch (error) {
      toast.error(t('mail:addressCardSaveFailed'), { description: errorText(error) })
    } finally {
      setSavingAddr(null)
    }
  }

  const saveAttachment = async (item: CorrespondentAttachment, prompt?: boolean) => {
    if (!client.saveAttachment) return
    const startedFor = emailId
    try {
      const outcome = prompt
        ? await client.saveAttachment(item.emailId, item.attachment.id, { prompt: true })
        : await client.saveAttachment(item.emailId, item.attachment.id)
      if (outcome.status === 'saved') {
        if (outcome.revealToken && activeEmailIdRef.current === startedFor) {
          const tokenKey = `${item.emailId}:${item.attachment.id}`
          setRevealTokensState((prev) => ({
            emailId: startedFor,
            tokens: prev.emailId === startedFor
              ? { ...prev.tokens, [tokenKey]: outcome.revealToken! }
              : { [tokenKey]: outcome.revealToken! },
          }))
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
    const startedFor = emailId
    try {
      const outcome = await client.openAttachment(item.emailId, item.attachment.id, { confirm })
      if (activeEmailIdRef.current !== startedFor) return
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
      if (activeEmailIdRef.current !== startedFor) return
      toast.error(t('contacts:attachmentOpenFailed'), { description: errorText(error) })
    }
  }

  const [copyingKeys, setCopyingKeys] = useState<ReadonlySet<string>>(() => new Set())
  const copyingRef = useRef<Set<string>>(new Set())
  const mountedRef = useRef(true)
  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])
  const canCopyAttachment = Boolean(supports('osClipboardFiles') && client.copyAttachment)

  const copyAttachment = async (item: CorrespondentAttachment) => {
    if (!canCopyAttachment || !client.copyAttachment) return
    const key = `${item.emailId}:${item.attachment.id}`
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

  const openAttachmentSource = async (item: CorrespondentAttachment) => {
    const startedFor = emailId
    try {
      const detail = await client.getEmail(item.emailId)
      if (activeEmailIdRef.current !== startedFor) return
      onOpenRelatedEmail(detail.summary)
    } catch {
      // Ignore if message was deleted.
    }
  }

  const roleLabel = (role: ContextParticipant['role']) => {
    if (role === 'from') return t('mail:contextRoleFrom')
    if (role === 'to') return t('mail:contextRoleTo')
    return t('mail:contextRoleCc')
  }

  const hasRelatedContent = Boolean(
    data
    && (data.coRecipientEmails.length > 0
      || data.fromCorrespondent.length > 0
      || data.toCorrespondent.length > 0
      || data.sharedAttachments.length > 0),
  )

  return (
    <aside
      data-slot="context-inspector"
      aria-label={t('mail:contextInspectorTitle')}
      className={cn(
        'flex min-h-0 flex-col overflow-hidden',
        mode === 'docked'
          ? 'w-72 shrink-0 bg-muted/30'
          : 'absolute inset-y-2 right-2 z-30 w-72 rounded-2xl bg-background/95 shadow-lg ring-1 ring-foreground/10 backdrop-blur-sm',
      )}
    >
      {/* Compact inspector header */}
      <div className="flex h-10 shrink-0 items-center justify-between gap-2 px-3 pt-1">
        <span className="truncate text-xs font-semibold text-foreground">{t('mail:contextInspectorTitle')}</span>
        <IconButton label={t('mail:contextInspectorClose')} className="size-6" onClick={onClose}>
          <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
        </IconButton>
      </div>

      {currentAnchor && (
        <div className="shrink-0 px-3 pb-2">
          <button
            type="button"
            onClick={onBackToAnchor}
            className="flex w-full items-center gap-1.5 rounded-lg bg-primary/10 px-2.5 py-1.5 text-left text-xs font-medium text-primary transition-colors hover:bg-primary/15 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
          >
            <HugeiconsIcon icon={ArrowLeft01Icon} className="size-3.5 shrink-0" aria-hidden />
            <span className="min-w-0 truncate">
              {t('mail:contextBackToAnchor', { subject: currentAnchor.subject || t('mail:noSubject') })}
            </span>
          </button>
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto px-3 pt-1 pb-4">
        {contextQuery.isPending ? (
          <Delayed><div className="flex justify-center py-8"><Spinner className="size-4" /></div></Delayed>
        ) : contextQuery.isError ? (
          <ErrorNotice
            message={t('mail:contextLoadFailed')}
            detail={errorText(contextQuery.error)}
            actionLabel={t('contacts:retry')}
            onAction={() => void contextQuery.refetch()}
          />
        ) : !data ? null : (
          <div className="flex flex-col gap-4">
            {/* Section 1: Participants & personal notes */}
            {data.participants.length > 0 && (
              <section className="flex flex-col gap-1.5" aria-label={t('mail:contextParticipants')}>
                <h3 className="px-1 text-[11px] font-medium text-muted-foreground">
                  {t('mail:contextParticipants')}
                </h3>
                <ul className="flex flex-col gap-1.5">
                  {data.participants.map((p) => {
                    const isFocused = data.focusAddress === p.primaryAddress
                    const orgLine = [p.title.trim(), p.company.trim()].filter(Boolean).join(' · ')
                    return (
                      <li
                        key={p.key}
                        className={cn(
                          'flex flex-col gap-1.5 rounded-xl p-2 transition-colors',
                          isFocused ? 'bg-card shadow-2xs ring-1 ring-foreground/8' : 'bg-background/50 hover:bg-background/80',
                        )}
                      >
                        <div className="flex items-start gap-2">
                          <button
                            type="button"
                            disabled={p.isSelf}
                            title={p.isSelf ? undefined : t('mail:contextFocusHint')}
                            onClick={() => {
                              if (p.isSelf || window.getSelection()?.toString()) return
                              setFocusOverride({ emailId, address: p.primaryAddress })
                            }}
                            className={cn(
                              'flex min-w-0 flex-1 items-start gap-2 text-left focus-visible:outline-none',
                              !p.isSelf && 'cursor-pointer',
                            )}
                          >
                            <ContactAvatar name={p.displayName} address={p.primaryAddress} size="sm" />
                            <span className="min-w-0 flex-1">
                              <span className="flex items-center gap-1">
                                <span className="truncate text-xs font-medium text-foreground select-text">{p.displayName}</span>
                                {p.isStarred && <HugeiconsIcon icon={StarIcon} className="size-3 shrink-0 text-amber-500" fill="currentColor" />}
                                {p.isPriority && <HugeiconsIcon icon={FlashIcon} className="size-3 shrink-0 text-amber-500" />}
                              </span>
                              <span className="flex items-center gap-1 text-[11px] text-muted-foreground">
                                <span className="shrink-0 rounded bg-muted px-1 py-0.25 text-[10px]">
                                  {p.isSelf ? t('mail:contextSelfBadge') : roleLabel(p.role)}
                                </span>
                                <span className="min-w-0 truncate select-text">{orgLine || p.primaryAddress}</span>
                              </span>
                            </span>
                          </button>

                          {!p.isSelf && (
                            <div className="flex shrink-0 items-center gap-0.5">
                              {onComposeTo && (
                                <IconButton
                                  label={t('contacts:compose')}
                                  className="size-6"
                                  onClick={() => onComposeTo({ name: p.displayName, address: p.primaryAddress }, accountId)}
                                >
                                  <HugeiconsIcon icon={Mail01Icon} className="size-3" />
                                </IconButton>
                              )}
                              {p.contactId && onOpenContact ? (
                                <IconButton
                                  label={t('mail:addressCardOpenContact')}
                                  className="size-6"
                                  onClick={() => onOpenContact(p.contactId!)}
                                >
                                  <HugeiconsIcon icon={UserIcon} className="size-3" />
                                </IconButton>
                              ) : !p.contactId ? (
                                <IconButton
                                  label={t('contacts:saveContact')}
                                  className="size-6"
                                  disabled={savingAddr === p.primaryAddress}
                                  onClick={() => void quickSaveParticipant(p)}
                                >
                                  <HugeiconsIcon icon={Add01Icon} className="size-3" />
                                </IconButton>
                              ) : null}
                            </div>
                          )}
                        </div>

                        {p.notes.trim() && (
                          <p className="line-clamp-2 rounded-lg bg-muted/50 px-2 py-1 text-[11px] text-muted-foreground select-text">
                            {p.notes.trim()}
                          </p>
                        )}
                      </li>
                    )
                  })}
                </ul>

                {/* Same-organization peers right beneath participants */}
                {data.sameOrgPeers.length > 0 && (
                  <div className="mt-1 flex flex-col gap-1">
                    <span className="flex items-center gap-1 px-1 text-[11px] font-medium text-muted-foreground">
                      <HugeiconsIcon icon={UserMultiple02Icon} className="size-3" aria-hidden />
                      <span>{t('mail:contextSameOrg')}</span>
                    </span>
                    <div className="flex flex-wrap gap-1">
                      {data.sameOrgPeers.map((peer: OrganizationPeer) => (
                        <button
                          key={peer.contactId ?? peer.address}
                          type="button"
                          onClick={() => {
                            if (peer.contactId && onOpenContact) onOpenContact(peer.contactId)
                            else onComposeTo?.({ name: peer.displayName, address: peer.address }, accountId)
                          }}
                          title={peer.address}
                          className="inline-flex max-w-full items-center gap-1.5 rounded-full bg-background/70 px-2 py-1 text-[11px] transition-colors hover:bg-background"
                        >
                          <ContactAvatar name={peer.displayName} address={peer.address} size="sm" />
                          <span className="truncate">{peer.displayName}</span>
                        </button>
                      ))}
                    </div>
                  </div>
                )}
              </section>
            )}

            {/* Section 2: Same-group co-recipient discussions (#379) */}
            {data.coRecipientEmails.length > 0 && (
              <section className="flex flex-col gap-1" aria-label={t('mail:contextCoRecipients')}>
                <h3 className="px-1 text-[11px] font-medium text-muted-foreground">
                  {t('mail:contextCoRecipients')}
                </h3>
                <ul className="flex flex-col gap-0.5">
                  {data.coRecipientEmails.map((email) => (
                    <li key={email.id}>
                      <ContextEmailRow email={email} onClick={() => onOpenRelatedEmail(email)} />
                    </li>
                  ))}
                </ul>
              </section>
            )}

            {/* Section 3: Directional correspondence with focused participant */}
            {(data.fromCorrespondent.length > 0 || data.toCorrespondent.length > 0) && (
              <section className="flex flex-col gap-1.5" aria-label={t('mail:contextCorrespondenceWith', { name: data.focusName ?? data.focusAddress ?? '' })}>
                <div className="flex flex-col gap-1 px-1">
                  <h3 className="truncate text-[11px] font-medium text-muted-foreground">
                    {t('mail:contextCorrespondenceWith', { name: data.focusName ?? data.focusAddress ?? '' })}
                  </h3>
                  <div className="flex items-center gap-1">
                    {(
                      [
                        ['all', t('mail:contextFilterAll')],
                        ['inbound', `← ${t('mail:contextFilterInbound')}`],
                        ['outbound', `→ ${t('mail:contextFilterOutbound')}`],
                      ] as const
                    ).map(([key, label]) => (
                      <button
                        key={key}
                        type="button"
                        aria-pressed={corrFilter === key}
                        onClick={() => setCorrFilter(key)}
                        className={cn(
                          'rounded-md px-1.5 py-0.5 text-[10px] transition-colors',
                          corrFilter === key
                            ? 'bg-background font-medium text-foreground shadow-2xs'
                            : 'text-muted-foreground hover:text-foreground',
                        )}
                      >
                        {label}
                      </button>
                    ))}
                  </div>
                </div>
                {combinedCorrespondence.length > 0 && (
                  <ul className="flex flex-col gap-0.5">
                    {combinedCorrespondence.map(({ email, direction }) => (
                      <li key={email.id}>
                        <ContextEmailRow
                          email={email}
                          direction={direction}
                          onClick={() => onOpenRelatedEmail(email)}
                        />
                      </li>
                    ))}
                  </ul>
                )}
              </section>
            )}

            {/* Section 4: Recent shared attachments */}
            {data.sharedAttachments.length > 0 && (
              <section className="flex flex-col gap-1.5" aria-label={t('mail:contextSharedAttachments')}>
                <h3 className="flex items-center gap-1 px-1 text-[11px] font-medium text-muted-foreground">
                  <HugeiconsIcon icon={Attachment01Icon} className="size-3" aria-hidden />
                  <span>{t('mail:contextSharedAttachments')}</span>
                </h3>
                <ul className="flex flex-col gap-1">
                  {data.sharedAttachments.map((item) => {
                    const visual = classifyAttachmentVisual(item.attachment)
                    const fileLabel = middleTruncateFilename(item.attachment.filename || t('mail:unnamedAttachment'), 22)
                    const imgIdx = previewableImages.findIndex(
                      (entry) => entry.item.emailId === item.emailId && entry.item.attachment.id === item.attachment.id,
                    )
                    const tokenKey = `${item.emailId}:${item.attachment.id}`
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
                        onOpenSourceEmail={() => void openAttachmentSource(item)}
                      >
                        <li
                          className="flex items-center gap-2 rounded-xl bg-background/60 p-2 transition-colors hover:bg-background data-popup-open:bg-background"
                        >
                          <HugeiconsIcon icon={visual.icon} className={cn('size-4 shrink-0', visual.iconClass)} aria-hidden />
                          <div className="min-w-0 flex-1">
                            <div className="truncate text-xs font-medium text-foreground select-text" title={item.attachment.filename}>
                              {fileLabel}
                            </div>
                            <div className="flex items-center gap-1 text-[10px] text-muted-foreground">
                              <span className="tabular-nums">{formatSize(item.attachment.size)}</span>
                              <span>·</span>
                              <span className="truncate">{formatListTime(item.receivedAt)}</span>
                            </div>
                          </div>
                          <div className="flex shrink-0 items-center gap-0.5">
                            {imgIdx >= 0 && (
                              <IconButton label={t('contacts:previewImage')} className="size-6" onClick={() => setPreviewIndex(imgIdx)}>
                                <HugeiconsIcon icon={ViewIcon} className="size-3" />
                              </IconButton>
                            )}
                            {client.openAttachment && (
                              <IconButton label={t('contacts:openAttachment')} className="size-6" onClick={() => void openAttachment(item)}>
                                <HugeiconsIcon icon={SquareArrowUpRightIcon} className="size-3" />
                              </IconButton>
                            )}
                            {canCopyAttachment && (
                              <IconButton
                                label={t('mail:copyAttachmentLabel')}
                                className="size-6"
                                disabled={copyingKeys.has(tokenKey)}
                                onClick={() => void copyAttachment(item)}
                              >
                                {copyingKeys.has(tokenKey) ? <Spinner className="size-3" aria-label={t('mail:copyingAttachment')} /> : <HugeiconsIcon icon={Copy01Icon} className="size-3" />}
                              </IconButton>
                            )}
                            <ExportActions mode="icon" client={client} emailId={item.emailId} files={[item.attachment]} />
                            <IconButton label={t('contacts:saveAttachment')} className="size-6" onClick={() => void saveAttachment(item)}>
                              <HugeiconsIcon icon={Download04Icon} className="size-3" />
                            </IconButton>
                            <IconButton label={t('contacts:openSourceEmail')} className="size-6" onClick={() => void openAttachmentSource(item)}>
                              <HugeiconsIcon icon={Mail01Icon} className="size-3" />
                            </IconButton>
                          </div>
                        </li>
                      </AttachmentContextMenu>
                    )
                  })}
                </ul>
              </section>
            )}

            {!hasRelatedContent && (
              <p className="px-1 py-2 text-center text-xs text-muted-foreground">{t('mail:contextEmpty')}</p>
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
    </aside>
  )
}

function ContextEmailRow({
  email,
  direction,
  onClick,
}: {
  email: EmailSummary
  direction?: 'inbound' | 'outbound'
  onClick: () => void
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full items-start gap-2 rounded-xl px-2 py-1.5 text-left transition-colors hover:bg-background/80 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
    >
      <span className="flex w-2 shrink-0 justify-center pt-1.5">
        {!email.isRead && <span className="size-1.5 rounded-full bg-blue-500 dark:bg-blue-400" />}
      </span>
      <span className="min-w-0 flex-1">
        <span className="flex items-center gap-1 text-xs">
          {direction && (
            <span
              className={cn(
                'shrink-0 text-[10px] font-medium',
                direction === 'inbound' ? 'text-blue-600 dark:text-blue-400' : 'text-emerald-600 dark:text-emerald-400',
              )}
            >
              {direction === 'inbound' ? '←' : '→'}
            </span>
          )}
          <span className="min-w-0 flex-1 truncate font-medium text-foreground">
            {email.subject.trim() || t('mail:noSubject')}
          </span>
          <time dateTime={email.receivedAt} className="shrink-0 text-[10px] text-muted-foreground tabular-nums">
            {formatListTime(email.receivedAt)}
          </time>
        </span>
        <span className="block truncate text-[11px] text-muted-foreground">
          {email.from.name?.trim() || email.from.address}
        </span>
      </span>
    </button>
  )
}
