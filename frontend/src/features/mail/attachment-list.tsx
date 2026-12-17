import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, ArrowUpRight01Icon, Attachment01Icon, Download04Icon, Folder01Icon, Tick02Icon, ViewIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Popover, PopoverTrigger, PopoverContent } from '@/components/ui/popover'
import { FailureBoundary } from '@/components/failure-boundary'
import { reportFailureTo } from '@/lib/report-failure'
import type { AttachmentDisplay, AttachmentPosition, AttachmentSummary } from '@/generated/accounts'
import { Spinner } from '@/components/ui/spinner'
import { clientFailure, type AttachmentOpenOutcome, type AttachmentSaveOutcome, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { useSettings } from '@/features/settings/settings-queries'
import { formatSize } from './format'
import { AttachmentOpenDialog, type PendingAttachmentOpen } from './attachment-open-dialog'
import { classifyAttachmentVisual, isPreviewableImageAttachment, middleTruncateFilename } from './attachment-format'
import { ImageLightbox, type LightboxImageItem } from './image-lightbox'
import { useBodyDownloadPercent } from './use-body-download-progress'

type SaveState =
  | { kind: 'idle' }
  | { kind: 'saving' }
  | { kind: 'saved'; revealToken?: string; fallback: boolean }
  | { kind: 'started' }
  | { kind: 'failed'; failure: ClientFailure }

function useSaveState() {
  const [state, setState] = useState<SaveState>({ kind: 'idle' })
  useEffect(() => {
    if (state.kind !== 'saved' && state.kind !== 'started') return
    const duration = state.kind === 'saved' && (state.revealToken || state.fallback) ? 6000 : 2500
    const timer = setTimeout(() => setState({ kind: 'idle' }), duration)
    return () => clearTimeout(timer)
  }, [state])
  return [state, setState] as const
}

function toSavedState(outcome: AttachmentSaveOutcome): SaveState {
  // The browser hands the bytes to its own download machinery and never learns
  // where they landed, so it can only report that a download began.
  if (outcome.status === 'downloaded') return { kind: 'started' }
  if (outcome.status === 'cancelled') return { kind: 'idle' }
  return {
    kind: 'saved',
    revealToken: outcome.revealToken,
    fallback: outcome.fallbackFromMissingDirectory,
  }
}

function DownloadStarted({ className }: { className?: string }) {
  return (
    <span role="status" className={cn('inline-flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground', className)}>
      {t('mail:downloadStarted')}
    </span>
  )
}

function SavedStatus({ state, onReveal, className }: {
  state: Extract<SaveState, { kind: 'saved' }>
  onReveal: (token: string) => void
  className?: string
}) {
  return (
    <span role="status" className={cn('inline-flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground', className)}>
      <span>{state.fallback ? t('mail:savedAfterFallback') : t('mail:saved')}</span>
      {state.revealToken && (
        <button
          type="button"
          onClick={() => onReveal(state.revealToken!)}
          className="text-primary underline-offset-2 hover:underline focus-visible:rounded-xs focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-hidden"
        >
          {t('mail:showInFolder')}
        </button>
      )}
    </span>
  )
}

type PreviewAttachmentItem = LightboxImageItem & { attachment: AttachmentSummary }

/** Saves one listed attachment; `prompt` asks where even with a default folder. */
export type SaveOneAttachment = (attachment: AttachmentSummary, options?: { prompt?: boolean }) => Promise<AttachmentSaveOutcome>

/** Opens one listed attachment with the system default program. */
export type OpenOneAttachment = (attachment: AttachmentSummary, options?: { confirm?: boolean }) => Promise<AttachmentOpenOutcome>

function useAttachmentListActions({
  client,
  emailId,
  attachments,
  saveOne,
  openOne,
}: {
  client: MailxClient
  emailId: string
  attachments: AttachmentSummary[]
  saveOne?: SaveOneAttachment
  openOne?: OpenOneAttachment
}) {
  const settings = useSettings(client)
  const directSave = Boolean(
    settings.data?.settings.general.downloadDirectory
    && !settings.data.settings.general.askDownloadLocation,
  )
  const listed = useMemo(() => attachments.filter((attachment) => !attachment.isInline), [attachments])
  const previewableImages = useMemo<PreviewAttachmentItem[]>(() => {
    // Decrypted files come from memory, not the stored message the preview reads.
    if (!client.attachmentImagePreview || saveOne) return []
    return listed
      .filter((attachment) => isPreviewableImageAttachment(attachment))
      .map((attachment) => ({
        id: attachment.id,
        label: attachment.filename || t('mail:unnamedAttachment'),
        canSave: true,
        attachment,
      }))
  }, [client.attachmentImagePreview, listed, saveOne])

  const [save, setSave] = useSaveState()
  const [previewIndex, setPreviewIndex] = useState<number | null>(null)
  const [pendingOpen, setPendingOpen] = useState<{ attachment: AttachmentSummary; risk: PendingAttachmentOpen } | null>(null)

  const loadAttachmentImage = useCallback(async (item: PreviewAttachmentItem) => {
    if (!client.attachmentImagePreview) throw new Error('unavailable')
    return client.attachmentImagePreview(emailId, item.attachment.id)
  }, [client, emailId])

  /**
   * Opens the attachment through the host. A file the default program could
   * execute comes back as `confirmationRequired` and is only opened after the
   * user answered; nothing has been written at that point.
   */
  const openAttachment = useCallback(async (attachment: AttachmentSummary, confirm = false) => {
    const open = openOne ?? (client.openAttachment
      ? (file: AttachmentSummary, options?: { confirm?: boolean }) => client.openAttachment!(emailId, file.id, options)
      : undefined)
    if (!open) throw new Error('unavailable')
    const outcome = await open(attachment, { confirm })
    if (outcome.status === 'confirmationRequired') {
      setPendingOpen({
        attachment,
        risk: { fileName: outcome.fileName, mimeType: outcome.mimeType, risk: outcome.risk },
      })
    }
  }, [client, emailId, openOne])

  const confirmOpen = useCallback(async () => {
    if (!pendingOpen) return
    await openAttachment(pendingOpen.attachment, true)
    setPendingOpen(null)
  }, [openAttachment, pendingOpen])

  const saveFromLightbox = useCallback(async (item: PreviewAttachmentItem) => {
    try {
      const outcome = await client.saveAttachment(emailId, item.attachment.id)
      setSave(toSavedState(outcome))
    } catch (error) {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    }
  }, [client, emailId, setSave])

  const pack = async (ids: string[], onPacked?: () => void) => {
    if (!ids.length || save.kind === 'saving') return
    setSave({ kind: 'saving' })
    try {
      const result = await client.saveAttachmentArchive(emailId, ids)
      setSave(toSavedState(result))
      if (result.status !== 'cancelled') onPacked?.()
    } catch (error) {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    }
  }
  const reveal = (token: string) => {
    client.revealSavedAttachment(token).catch((error: unknown) => {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    })
  }
  const openPreview = (attachmentId: string) => {
    const idx = previewableImages.findIndex((item) => item.id === attachmentId)
    if (idx >= 0) setPreviewIndex(idx)
  }
  const saveStored: SaveOneAttachment = (file, options) => options?.prompt
    ? client.saveAttachment(emailId, file.id, { prompt: true })
    : client.saveAttachment(emailId, file.id)

  return {
    directSave,
    listed,
    previewableImages,
    save,
    previewIndex,
    setPreviewIndex,
    loadAttachmentImage,
    openAttachment,
    pendingOpen,
    confirmOpen,
    dismissOpen: () => setPendingOpen(null),
    saveFromLightbox,
    pack,
    reveal,
    openPreview,
    saveStored,
  }
}

export function AttachmentList({ client, emailId, attachments, mode = 'full', position = 'bottom', className, saveOne, openOne }: {
  client: MailxClient
  emailId: string
  mode?: AttachmentDisplay
  position?: AttachmentPosition
  /** Everything the message lists; inline images are shown in the body, not here. */
  attachments: AttachmentSummary[]
  className?: string
  /**
   * Replaces the stored-message save, as for the files of a decrypted message.
   * The ZIP actions and image preview read the stored message, so they are left out.
   */
  saveOne?: SaveOneAttachment
  /** Replaces the stored-message open, as for the files of a decrypted message. */
  openOne?: OpenOneAttachment
}) {
  useTranslation()
  const {
    directSave,
    listed,
    previewableImages,
    save,
    previewIndex,
    setPreviewIndex,
    loadAttachmentImage,
    openAttachment,
    pendingOpen,
    confirmOpen,
    dismissOpen,
    saveFromLightbox,
    pack,
    reveal,
    openPreview,
    saveStored,
  } = useAttachmentListActions({ client, emailId, attachments, saveOne, openOne })

  const [expanded, setExpanded] = useState(false)
  const [selecting, setSelecting] = useState(false)
  const [selected, setSelected] = useState<string[]>([])
  const packPercent = useBodyDownloadPercent(client, emailId, save.kind === 'saving')
  const previewPercent = useBodyDownloadPercent(client, emailId, previewIndex !== null)

  if (listed.length === 0) return null

  const items = (
    <ul className="flex flex-wrap gap-2">
      {listed.map((attachment) => {
        const canPreview = previewableImages.some((item) => item.id === attachment.id)
        const canOpen = Boolean(openOne || client.openAttachment)
        return (
          <AttachmentItem
            key={attachment.id}
            client={client}
            emailId={emailId}
            attachment={attachment}
            directSave={directSave}
            save={saveOne ?? saveStored}
            onPreview={canPreview ? () => openPreview(attachment.id) : undefined}
            onOpen={canOpen ? () => openAttachment(attachment) : undefined}
          />
        )
      })}
    </ul>
  )
  const count = t('mail:attachmentCount', { count: listed.length })
  const popoverSide = position === 'top' ? 'bottom' : 'top'
  return (
    <section className={cn('flex shrink-0 flex-col gap-2 px-4 py-2', className)} aria-label={t('mail:attachments')}>
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-xs">
        <h3 className="font-medium text-muted-foreground">{count}</h3>
        {mode !== 'full' && (
          <span className="text-muted-foreground">
            · {t('mail:attachmentsTotal', { size: formatSize(listed.reduce((sum, file) => sum + file.size, 0)) })}
          </span>
        )}
        {!saveOne && (
          <Button size="xs" variant="ghost" className="h-6 bg-muted/60 px-2 tabular-nums hover:bg-muted" disabled={save.kind === 'saving'} onClick={() => void pack(listed.map((a) => a.id), () => setSelecting(false))}>
            {save.kind === 'saving'
              ? (packPercent !== null ? t('mail:savingProgress', { percent: packPercent }) : t('mail:saving'))
              : t('mail:saveZip')}
          </Button>
        )}
        {!saveOne && <Popover open={selecting} onOpenChange={setSelecting}>
          <PopoverTrigger render={<Button size="xs" variant="ghost" className="h-6 px-2 text-muted-foreground hover:text-foreground" />}>{t('mail:chooseAttachments')}</PopoverTrigger>
          <PopoverContent side={popoverSide} align="end" aria-label={t('mail:chooseAttachments')}>
            <div className="max-h-48 overflow-auto">
              {listed.map((a) => (
                <label key={a.id} className="flex items-center gap-2 py-1">
                  <input
                    type="checkbox"
                    checked={selected.includes(a.id)}
                    onChange={(e) => setSelected(e.target.checked ? [...selected, a.id] : selected.filter((id) => id !== a.id))}
                  />
                  <span className="break-all">{a.filename || t('mail:unnamedAttachment')}</span>
                </label>
              ))}
            </div>
            <Button size="sm" disabled={!selected.length || save.kind === 'saving'} onClick={() => void pack(selected, () => setSelecting(false))}>{t('mail:saveZip')}</Button>
          </PopoverContent>
        </Popover>}
        {mode === 'compact' && (
          <Button size="xs" variant="ghost" className="h-6 px-2 text-muted-foreground hover:text-foreground" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
            {expanded ? t('mail:hideFiles') : t('mail:showFiles')}
          </Button>
        )}
        {mode === 'hover' && (
          <Popover>
            <PopoverTrigger openOnHover render={<Button size="xs" variant="ghost" className="h-6 px-2 text-muted-foreground hover:text-foreground" />}>{t('mail:showFiles')}</PopoverTrigger>
            <PopoverContent side={popoverSide} align="end" className="max-h-60 w-80 max-w-(--available-width) overflow-auto" aria-label={count}>{items}</PopoverContent>
          </Popover>
        )}
      </div>
      {(mode === 'full' || (mode === 'compact' && expanded)) && items}
      {save.kind === 'failed' && <span role="alert" className="text-xs text-destructive">{errorText(save.failure)}</span>}
      {save.kind === 'saved' && <SavedStatus state={save} onReveal={reveal} />}
      {save.kind === 'started' && <DownloadStarted />}
      {previewableImages.length > 0 && (
        <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={emailId}>
          <ImageLightbox
            open={previewIndex !== null}
            onOpenChange={(next) => { if (!next) setPreviewIndex(null) }}
            items={previewableImages}
            initialIndex={previewIndex ?? 0}
            loadBytes={loadAttachmentImage}
            onSaveItem={saveFromLightbox}
            loadingPercent={previewPercent}
          />
        </FailureBoundary>
      )}
      <AttachmentOpenDialog
        pending={pendingOpen?.risk ?? null}
        onCancel={dismissOpen}
        onConfirm={confirmOpen}
      />
    </section>
  )
}

/**
 * Compact header capsule button (`[📎 N]`) that opens a direct scrollable
 * attachment list popover right from the message card header.
 */
export function HeaderAttachmentButton({
  client,
  emailId,
  attachments,
  saveOne,
  openOne,
  className,
}: {
  client: MailxClient
  emailId: string
  attachments: AttachmentSummary[]
  saveOne?: SaveOneAttachment
  /** Replaces the stored-message open, as for the files of a decrypted message. */
  openOne?: OpenOneAttachment
  className?: string
}) {
  useTranslation()
  const {
    directSave,
    listed,
    previewableImages,
    save,
    previewIndex,
    setPreviewIndex,
    loadAttachmentImage,
    openAttachment,
    pendingOpen,
    confirmOpen,
    dismissOpen,
    saveFromLightbox,
    pack,
    reveal,
    openPreview,
    saveStored,
  } = useAttachmentListActions({ client, emailId, attachments, saveOne, openOne })
  const [open, setOpen] = useState(false)
  const packPercent = useBodyDownloadPercent(client, emailId, save.kind === 'saving')
  const previewPercent = useBodyDownloadPercent(client, emailId, previewIndex !== null)

  if (listed.length === 0) return null

  const totalSize = listed.reduce((sum, file) => sum + file.size, 0)
  const countLabel = t('mail:attachmentCount', { count: listed.length })
  const summaryLabel = `${countLabel} · ${t('mail:attachmentsTotal', { size: formatSize(totalSize) })}`

  return (
    <>
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger
          render={
            <button
              type="button"
              data-slot="header-attachment-trigger"
              aria-label={summaryLabel}
              title={summaryLabel}
              onClick={(event) => {
                event.stopPropagation()
              }}
              className={cn(
                'inline-flex h-6 shrink-0 items-center gap-1 rounded-full bg-muted/75 px-2 text-xs font-medium text-muted-foreground tabular-nums ring-1 ring-border/50 transition-colors hover:bg-muted hover:text-foreground data-popup-open:bg-muted data-popup-open:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none dark:bg-white/[0.07] dark:ring-white/[0.1] dark:hover:bg-white/[0.11]',
                className,
              )}
            />
          }
        >
          <HugeiconsIcon icon={Attachment01Icon} className="size-3.5 shrink-0" aria-hidden="true" />
          <span>{listed.length}</span>
        </PopoverTrigger>
        <PopoverContent
          align="end"
          side="bottom"
          sideOffset={6}
          aria-label={t('mail:attachments')}
          className="w-80 max-w-[calc(100vw-2rem)] gap-2 p-2.5"
        >
          <div className="flex items-center justify-between gap-2 px-0.5 text-xs">
            <span className="min-w-0 truncate font-medium text-muted-foreground">{summaryLabel}</span>
            {!saveOne && listed.length > 1 && (
              <Button
                size="xs"
                variant="ghost"
                className="h-6 shrink-0 bg-muted/60 px-2 tabular-nums hover:bg-muted"
                disabled={save.kind === 'saving'}
                onClick={() => void pack(listed.map((a) => a.id))}
              >
                {save.kind === 'saving'
                  ? (packPercent !== null ? t('mail:savingProgress', { percent: packPercent }) : t('mail:saving'))
                  : t('mail:saveZip')}
              </Button>
            )}
          </div>
          <ul className="flex max-h-72 flex-col gap-1.5 overflow-y-auto">
            {listed.map((attachment) => {
              const canPreview = previewableImages.some((item) => item.id === attachment.id)
              const canOpen = Boolean(openOne || client.openAttachment)
              return (
                <AttachmentItem
                  key={attachment.id}
                  client={client}
                  emailId={emailId}
                  attachment={attachment}
                  directSave={directSave}
                  save={saveOne ?? saveStored}
                  fullWidth
                  onPreview={canPreview ? () => {
                    setOpen(false)
                    openPreview(attachment.id)
                  } : undefined}
                  onOpen={canOpen ? () => openAttachment(attachment) : undefined}
                />
              )
            })}
          </ul>
          {save.kind === 'failed' && <span role="alert" className="px-0.5 text-xs text-destructive">{errorText(save.failure)}</span>}
          {save.kind === 'saved' && <SavedStatus state={save} onReveal={reveal} className="px-0.5" />}
          {save.kind === 'started' && <DownloadStarted className="px-0.5" />}
        </PopoverContent>
      </Popover>
      {previewableImages.length > 0 && (
        <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={emailId}>
          <ImageLightbox
            open={previewIndex !== null}
            onOpenChange={(next) => { if (!next) setPreviewIndex(null) }}
            items={previewableImages}
            initialIndex={previewIndex ?? 0}
            loadBytes={loadAttachmentImage}
            onSaveItem={saveFromLightbox}
            loadingPercent={previewPercent}
          />
        </FailureBoundary>
      )}
      <AttachmentOpenDialog
        pending={pendingOpen?.risk ?? null}
        onCancel={dismissOpen}
        onConfirm={confirmOpen}
      />
    </>
  )
}

function AttachmentItem({ client, emailId, attachment, directSave, save: saveFile, onPreview, onOpen, fullWidth = false }: {
  client: MailxClient
  emailId: string
  attachment: AttachmentSummary
  directSave: boolean
  save: SaveOneAttachment
  onPreview?: () => void
  onOpen?: () => void
  fullWidth?: boolean
}) {
  useTranslation()
  const filename = attachment.filename || t('mail:unnamedAttachment')
  const displayFilename = middleTruncateFilename(filename)
  const visual = classifyAttachmentVisual(attachment)
  const [state, setState] = useSaveState()
  const [opening, setOpening] = useState(false)
  const busy = state.kind === 'saving' || opening
  const downloadPercent = useBodyDownloadPercent(client, emailId, busy)
  const save = (prompt?: boolean) => {
    if (busy) return
    setState({ kind: 'saving' })
    const request = prompt ? saveFile(attachment, { prompt: true }) : saveFile(attachment)
    request.then(
      (outcome) => setState(toSavedState(outcome)),
      (error: unknown) => setState({ kind: 'failed', failure: clientFailure(error) }),
    )
  }
  const reveal = (token: string) => {
    client.revealSavedAttachment(token).catch((error: unknown) => {
      setState({ kind: 'failed', failure: clientFailure(error) })
    })
  }
  const open = () => {
    if (busy || !onOpen) return
    setOpening(true)
    Promise.resolve()
      .then(onOpen)
      .then(
        () => setOpening(false),
        (error: unknown) => {
          setOpening(false)
          setState({ kind: 'failed', failure: clientFailure(error) })
        },
      )
  }
  const icon = state.kind === 'saved' ? Tick02Icon : state.kind === 'failed' ? Alert02Icon : Download04Icon
  const labelContent = (
    <>
      <HugeiconsIcon icon={visual.icon} className={cn('size-4 shrink-0', visual.iconClass)} aria-hidden="true" />
      <span className={cn('min-w-0 truncate font-medium text-foreground', !onPreview && !onOpen && attachment.filename && 'select-text')} title={filename}>{displayFilename}</span>
      <span className="shrink-0 text-muted-foreground tabular-nums">
        {downloadPercent !== null ? `${formatSize(attachment.size)} · ${downloadPercent}%` : formatSize(attachment.size)}
      </span>
    </>
  )
  const labelClassName = cn(
    'flex min-w-0 items-center gap-2 rounded-sm text-left outline-hidden focus-visible:ring-2 focus-visible:ring-ring/50',
    fullWidth && 'flex-1',
  )
  return (
    <li className={cn('flex max-w-full flex-col gap-1', fullWidth && 'w-full')}>
      <div className={cn(
        'flex max-w-full items-center gap-1.5 rounded-lg bg-muted/55 py-1.5 pr-1.5 pl-2.5 text-xs transition-colors hover:bg-muted/85 dark:bg-white/[0.05] dark:hover:bg-white/[0.09]',
        fullWidth && 'w-full justify-between',
      )}>
        {onPreview ? (
          <button
            type="button"
            onClick={onPreview}
            aria-label={t('mail:previewAttachment', { filename })}
            title={filename}
            className={labelClassName}
          >
            {labelContent}
          </button>
        ) : onOpen ? (
          <button
            type="button"
            onClick={open}
            disabled={busy}
            title={filename}
            className={labelClassName}
          >
            {labelContent}
          </button>
        ) : (
          <div className={cn('flex min-w-0 items-center gap-2', fullWidth && 'flex-1')}>
            {labelContent}
          </div>
        )}
        <div className="ml-0.5 flex shrink-0 items-center gap-0.5">
          {onOpen && (
            <button
              type="button"
              onClick={open}
              disabled={busy}
              aria-label={t('mail:openAttachment', { filename })}
              title={t('mail:openAttachment', { filename })}
              className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-background/80 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none"
            >
              {opening ? <Spinner className="size-3.5" aria-label={t('mail:openingAttachment')} /> : <HugeiconsIcon icon={ArrowUpRight01Icon} className="size-3.5" />}
            </button>
          )}
          {onPreview && (
            <button
              type="button"
              onClick={onPreview}
              aria-label={t('mail:imagePreviewTitle')}
              title={t('mail:imagePreviewTitle')}
              className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-background/80 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <HugeiconsIcon icon={ViewIcon} className="size-3.5" />
            </button>
          )}
          <button
            type="button"
            onClick={() => save(false)}
            disabled={busy}
            aria-label={t('mail:saveAttachment', { filename })}
            title={directSave ? t('mail:saveToDefaultFolder') : t('mail:saveTo')}
            className={cn(
              'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-background/80 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none',
              state.kind === 'failed' && 'text-destructive',
            )}
          >
            {busy ? <Spinner className="size-3.5" aria-label={t('mail:saving')} /> : <HugeiconsIcon icon={icon} className="size-3.5" />}
          </button>
          {directSave && (
            <button
              type="button"
              onClick={() => save(true)}
              disabled={busy}
              aria-label={t('mail:saveAttachmentAs', { filename })}
              title={t('mail:saveTo')}
              className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-background/80 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none"
            >
              <HugeiconsIcon icon={Folder01Icon} className="size-3.5" />
            </button>
          )}
        </div>
      </div>
      {state.kind === 'saved' && <SavedStatus state={state} onReveal={reveal} className="px-1" />}
      {state.kind === 'started' && <DownloadStarted className="px-1" />}
      {state.kind === 'failed' && <span role="alert" className="px-1 text-xs text-destructive">{errorText(state.failure)}</span>}
    </li>
  )
}
