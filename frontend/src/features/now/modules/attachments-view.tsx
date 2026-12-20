import { useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, Attachment01Icon, Download01Icon, FolderOpenIcon, ViewIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import type { AttachmentSummary, RecentAttachment } from '@/generated/accounts'
import { FailureBoundary } from '@/components/failure-boundary'
import { IconButton } from '@/components/icon-button'
import { toast } from '@/components/ui/toast'
import { AiMark } from '@/features/ai/ai-mark'
import { cn } from '@/lib/utils'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { classifyAttachmentVisual, isPreviewableImageAttachment, middleTruncateFilename } from '@/features/mail/attachment-format'
import { AttachmentOpenDialog, type PendingAttachmentOpen } from '@/features/mail/attachment-open-dialog'
import { ImageLightbox, type LightboxImageItem } from '@/features/mail/image-lightbox'
import { displayName, formatSize } from '@/features/mail/format'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { rowClass } from '../mail-row-card'
import { relativeTime } from '../relative-time'
import type { NowRenderEnv } from './types'

export const ATTACHMENTS_OPEN_KEY = 'mailx.now.attachmentsOpen'
/** The most attachment mails the overview lists; a full list means there may be more. */
const LISTED = 5

function readOpen(): boolean {
  try {
    return globalThis.localStorage?.getItem(ATTACHMENTS_OPEN_KEY) === '1'
  } catch {
    return false
  }
}

function writeOpen(open: boolean) {
  try {
    globalThis.localStorage?.setItem(ATTACHMENTS_OPEN_KEY, open ? '1' : '0')
  } catch {
    // The choice is just forgotten.
  }
}

type PreviewState = {
  emailId: string
  items: Array<LightboxImageItem & { attachment: AttachmentSummary }>
  initialIndex: number
}

type PendingOpenState = {
  emailId: string
  attachmentId: string
  pending: PendingAttachmentOpen
}

/** One muted line with a chevron; the list of mail with attachments opens below it with direct preview, open, save and AI summary actions. */
export function AttachmentsView({ client, attachments, excludedAiAccounts, language, minute, onOpenEmail, onAskAi }: {
  client: MailxClient
  attachments: RecentAttachment[]
  excludedAiAccounts?: ReadonlySet<string>
  language: string
  minute: number
  onOpenEmail: NowRenderEnv['actions']['onOpenEmail']
  onAskAi?: NowRenderEnv['actions']['onAskAi']
}) {
  const contactDirectory = useContactDirectory()
  const [open, setOpen] = useState(readOpen)
  const [busyIds, setBusyIds] = useState<ReadonlySet<string>>(new Set())
  const [preview, setPreview] = useState<PreviewState | null>(null)
  const [pendingOpen, setPendingOpen] = useState<PendingOpenState | null>(null)

  const setBusy = (id: string, busy: boolean) => {
    setBusyIds((current) => {
      const next = new Set(current)
      if (busy) next.add(id)
      else next.delete(id)
      return next
    })
  }

  const toggle = () => {
    writeOpen(!open)
    setOpen(!open)
  }

  const handleSave = async (emailId: string, attachment: AttachmentSummary) => {
    setBusy(attachment.id, true)
    try {
      const outcome = await client.saveAttachment(emailId, attachment.id)
      if (outcome.status === 'saved') {
        const revealToken = outcome.revealToken
        toast.info(outcome.fallbackFromMissingDirectory ? t('mail:savedAfterFallback') : t('mail:saved'), {
          action: revealToken && typeof client.revealSavedAttachment === 'function' ? {
            label: t('mail:showInFolder'),
            onClick: () => void client.revealSavedAttachment(revealToken).catch(() => undefined),
          } : undefined,
        })
      } else if (outcome.status === 'downloaded') {
        toast.info(t('mail:downloadStarted'))
      }
    } catch (error) {
      toast.error(t('mail:saveToLocalFailed'), { description: errorText(error) })
    } finally {
      setBusy(attachment.id, false)
    }
  }

  const handleOpen = async (emailId: string, attachment: AttachmentSummary) => {
    if (!client.openAttachment) return
    setBusy(attachment.id, true)
    try {
      const outcome = await client.openAttachment(emailId, attachment.id)
      if (outcome.status === 'confirmationRequired') {
        setPendingOpen({
          emailId,
          attachmentId: attachment.id,
          pending: {
            fileName: outcome.fileName,
            mimeType: outcome.mimeType,
            risk: outcome.risk,
            decrypted: outcome.decrypted,
          },
        })
      }
    } catch (error) {
      toast.error(t('mail:openRiskFailed'), { description: errorText(error) })
    } finally {
      setBusy(attachment.id, false)
    }
  }

  const handlePreview = (emailId: string, list: AttachmentSummary[], target: AttachmentSummary) => {
    const images = list.filter(isPreviewableImageAttachment)
    const items = images.map((att) => ({
      id: att.id,
      label: att.filename || t('now:attachment'),
      canSave: true,
      attachment: att,
    }))
    const initialIndex = Math.max(0, images.findIndex((att) => att.id === target.id))
    setPreview({ emailId, items, initialIndex })
  }

  const count = attachments.length
  return (
    <div className="flex flex-col gap-1">
      <button
        type="button"
        aria-expanded={open}
        onClick={toggle}
        className="flex items-center gap-1 self-start rounded-md px-3 py-1 text-xs text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span>{t(count >= LISTED ? 'now:attachmentsLineAtLeast' : 'now:attachmentsLine', { count })}</span>
        <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden strokeWidth={2} className={cn('size-3.5 transition-transform duration-150 motion-reduce:transition-none', open && 'rotate-180')} />
      </button>
      {open && (
        <ul className="flex flex-col">
          {attachments.map(({ email, fileNames, attachments: meta = [] }) => {
            const primary = meta.find((att) => att.filename) ?? meta[0]
            const visual = primary ? classifyAttachmentVisual(primary) : null
            const rawName = primary ? (primary.filename || t('now:attachment')) : (fileNames[0] || t('now:attachment'))
            const extraCount = Math.max(meta.length, fileNames.length) - 1
            const sender = displayName(withContactName(contactDirectory, email.from))
            const canPreview = Boolean(primary && isPreviewableImageAttachment(primary) && client.attachmentImagePreview)
            const canOpen = Boolean(primary && client.openAttachment)
            const canSave = Boolean(primary)
            const canAsk = Boolean(primary && onAskAi && !excludedAiAccounts?.has(email.accountId))
            const hasQuick = canPreview || canOpen || canSave || canAsk
            const isBusy = primary ? busyIds.has(primary.id) : false
            return (
              <li key={email.id}>
                <div className="group/row relative flex items-center rounded-lg transition-colors duration-150 hover:bg-foreground/5 focus-within:bg-foreground/5 motion-reduce:transition-none">
                  <button
                    type="button"
                    onClick={() => onOpenEmail(email)}
                    className={cn(rowClass, 'hover:bg-transparent')}
                  >
                    <HugeiconsIcon
                      icon={visual?.icon ?? Attachment01Icon}
                      className={cn('size-4 shrink-0', visual?.iconClass ?? 'text-muted-foreground')}
                      aria-hidden
                    />
                    <span className="min-w-0 flex-1">
                      <span className="flex min-w-0 items-baseline gap-1.5">
                        <span className="truncate font-medium" title={rawName}>
                          {middleTruncateFilename(rawName, 36)}
                        </span>
                        {primary && primary.size > 0 && (
                          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{formatSize(primary.size)}</span>
                        )}
                        {extraCount > 0 && (
                          <span className="shrink-0 text-xs text-muted-foreground">{t('now:moreFiles', { count: extraCount })}</span>
                        )}
                      </span>
                      <span className="block truncate text-xs text-muted-foreground">{sender}</span>
                    </span>
                    <span
                      className={cn(
                        'shrink-0 text-xs text-muted-foreground transition-opacity duration-150 motion-reduce:transition-none',
                        hasQuick && 'group-focus-within/row:opacity-0 group-hover/row:opacity-0',
                      )}
                    >
                      {relativeTime(email.receivedAt, language, minute)}
                    </span>
                  </button>
                  {hasQuick && primary && (
                    <div
                      data-slot="now-attachment-actions"
                      className="pointer-events-none absolute inset-y-0 right-1.5 flex items-center gap-0.5 rounded-r-lg bg-gradient-to-r from-transparent via-[color-mix(in_oklab,var(--foreground)_5%,var(--background))] via-20% to-[color-mix(in_oklab,var(--foreground)_5%,var(--background))] pr-0.5 pl-6 opacity-0 transition-opacity duration-150 group-focus-within/row:pointer-events-auto group-focus-within/row:opacity-100 group-hover/row:pointer-events-auto group-hover/row:opacity-100 motion-reduce:transition-none"
                    >
                      {canPreview && (
                        <IconButton
                          label={t('now:attachmentPreview')}
                          size="icon-xs"
                          disabled={isBusy}
                          className="text-muted-foreground hover:text-foreground"
                          onClick={(event) => { event.stopPropagation(); handlePreview(email.id, meta, primary) }}
                        >
                          <HugeiconsIcon icon={ViewIcon} className="size-3.5" />
                        </IconButton>
                      )}
                      {canOpen && (
                        <IconButton
                          label={t('now:attachmentOpen')}
                          size="icon-xs"
                          disabled={isBusy}
                          className="text-muted-foreground hover:text-foreground"
                          onClick={(event) => { event.stopPropagation(); void handleOpen(email.id, primary) }}
                        >
                          <HugeiconsIcon icon={FolderOpenIcon} className="size-3.5" />
                        </IconButton>
                      )}
                      {canSave && (
                        <IconButton
                          label={t('now:attachmentSave')}
                          size="icon-xs"
                          disabled={isBusy}
                          className="text-muted-foreground hover:text-foreground"
                          onClick={(event) => { event.stopPropagation(); void handleSave(email.id, primary) }}
                        >
                          <HugeiconsIcon icon={Download01Icon} className="size-3.5" />
                        </IconButton>
                      )}
                      {canAsk && (
                        <IconButton
                          label={t('now:attachmentAskAi')}
                          size="icon-xs"
                          disabled={isBusy}
                          className="text-muted-foreground hover:text-foreground"
                          onClick={(event) => {
                            event.stopPropagation()
                            const rawSubject = email.subject.trim() || t('mail:noSubject')
                            const subject = rawSubject.replace(/[\r\n[\]()\\]/g, ' ').replace(/\s+/g, ' ').trim() || t('mail:noSubject')
                            const safeFile = rawName.replace(/[\r\n]/g, ' ').trim() || t('now:attachment')
                            onAskAi?.(t('now:attachmentAskAiPrompt', { subject, emailId: email.id, fileName: safeFile }))
                          }}
                        >
                          <AiMark className="size-3.5" />
                        </IconButton>
                      )}
                    </div>
                  )}
                </div>
              </li>
            )
          })}
        </ul>
      )}
      {preview && client.attachmentImagePreview && (
        <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={preview.emailId}>
          <ImageLightbox
            open
            onOpenChange={(next) => { if (!next) setPreview(null) }}
            items={preview.items}
            initialIndex={preview.initialIndex}
            loadBytes={(item) => client.attachmentImagePreview!(preview.emailId, item.id)}
            onSaveItem={(item) => handleSave(preview.emailId, item.attachment)}
          />
        </FailureBoundary>
      )}
      <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={pendingOpen ? `${pendingOpen.emailId}:${pendingOpen.attachmentId}` : 'closed'}>
        <AttachmentOpenDialog
          key={pendingOpen ? `${pendingOpen.emailId}:${pendingOpen.attachmentId}` : 'closed'}
          pending={pendingOpen?.pending ?? null}
          onCancel={() => setPendingOpen(null)}
          onConfirm={async () => {
            if (!pendingOpen || !client.openAttachment) return
            const outcome = await client.openAttachment(pendingOpen.emailId, pendingOpen.attachmentId, { confirm: true })
            if (outcome.status !== 'opened') {
              throw new Error(t('mail:openRiskFailed'))
            }
            setPendingOpen(null)
          }}
        />
      </FailureBoundary>
    </div>
  )
}
