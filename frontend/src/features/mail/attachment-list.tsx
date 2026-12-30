import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, Attachment01Icon, Copy01Icon, Download04Icon, Folder01Icon, SquareArrowUpRightIcon, Tick02Icon, ViewIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Popover, PopoverTrigger, PopoverContent } from '@/components/ui/popover'
import { toast } from '@/components/ui/toast'
import { FailureBoundary } from '@/components/failure-boundary'
import { supports } from '@/lib/host/capabilities'
import { reportFailureTo } from '@/lib/report-failure'
import type { AttachmentDisplay, AttachmentPosition, AttachmentSummary } from '@/generated/accounts'
import { Spinner } from '@/components/ui/spinner'
import { clientFailure, clientFailureCode, type AttachmentCopyOutcome, type AttachmentOpenOutcome, type AttachmentSaveOutcome, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'
import { useSettings } from '@/features/settings/settings-queries'
import { formatSize } from './format'
import { classifyAttachmentVisual, isPreviewableImageAttachment, middleTruncateFilename } from './attachment-format'
import { ExportActions } from '@/features/attachment-export/actions'
import { AttachmentContextMenu } from './attachment-context-menu'
import { AttachmentOpenDialog, type PendingAttachmentOpen } from './attachment-open-dialog'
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

/**
 * Tracks nested context menus and confirmation dialogs spawned inside an
 * attachment popover so hover-leave or Escape dismisses only the inner overlay
 * instead of unmounting the enclosing popover (and its portalled children).
 */
function useNestedOverlayGuard() {
  const activeRef = useRef<Set<string>>(new Set())
  const closedThisTickRef = useRef(false)
  const setOverlayOpen = useCallback((key: string, open: boolean) => {
    if (open) {
      activeRef.current.add(key)
    } else if (activeRef.current.delete(key)) {
      closedThisTickRef.current = true
      queueMicrotask(() => {
        closedThisTickRef.current = false
      })
    }
  }, [])
  const isBlocked = useCallback(() => activeRef.current.size > 0 || closedThisTickRef.current, [])
  return { setOverlayOpen, isBlocked }
}

/** Saves one listed attachment; `prompt` asks where even with a default folder. */
export type SaveOneAttachment = (attachment: AttachmentSummary, options?: { prompt?: boolean }) => Promise<AttachmentSaveOutcome>
/** Opens one listed attachment with the system default program. */
export type OpenOneAttachment = (attachment: AttachmentSummary, options?: { confirm?: boolean }) => Promise<AttachmentOpenOutcome>
/** Copies one listed attachment to the OS clipboard as a file reference. */
export type CopyOneAttachment = (attachment: AttachmentSummary, options?: { confirm?: boolean }) => Promise<AttachmentCopyOutcome>

/**
 * Runs an attachment action. `notFound` can mean the message itself is gone and the
 * reader has not heard yet, so the message is read again: if it is gone, the reader
 * lets go of it, and if not, only the error stays.
 */
function useRereadWhenGone(emailId: string) {
  const queryClient = useQueryClient()
  return useCallback(async <T,>(run: () => Promise<T>): Promise<T> => {
    try {
      return await run()
    } catch (error) {
      if (clientFailureCode(error) === 'notFound') {
        void queryClient.invalidateQueries({ queryKey: mailKeys.email(emailId) })
        void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
      }
      throw error
    }
  }, [emailId, queryClient])
}

function useAttachmentListActions({
  client,
  emailId,
  attachments,
  saveOne,
  openOne,
  copyOne,
}: {
  client: MailxClient
  emailId: string
  attachments: AttachmentSummary[]
  saveOne?: SaveOneAttachment
  openOne?: OpenOneAttachment
  copyOne?: CopyOneAttachment
}) {
  const rereadWhenGone = useRereadWhenGone(emailId)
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

  const loadAttachmentImage = useCallback(async (item: PreviewAttachmentItem) => {
    if (!client.attachmentImagePreview) throw new Error('unavailable')
    return rereadWhenGone(() => client.attachmentImagePreview!(emailId, item.attachment.id))
  }, [client, emailId, rereadWhenGone])

  const saveFromLightbox = useCallback(async (item: PreviewAttachmentItem) => {
    try {
      const outcome = await rereadWhenGone(() => client.saveAttachment(emailId, item.attachment.id))
      setSave(toSavedState(outcome))
    } catch (error) {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    }
  }, [client, emailId, rereadWhenGone, setSave])

  const pack = async (ids: string[], onPacked?: () => void) => {
    if (!ids.length || save.kind === 'saving') return
    setSave({ kind: 'saving' })
    try {
      const result = await rereadWhenGone(() => client.saveAttachmentArchive(emailId, ids))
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
  const openStored: OpenOneAttachment | undefined = client.openAttachment
    ? (file, options) => client.openAttachment!(emailId, file.id, options)
    : undefined
  const canCopyFiles = supports('osClipboardFiles')
  const copyStored: CopyOneAttachment | undefined = canCopyFiles && client.copyAttachment
    ? (file, options) => client.copyAttachment!(emailId, file.id, options)
    : undefined
  const saveListed = saveOne ?? saveStored
  const openListed = saveOne ? openOne : openStored
  const copyListed = saveOne ? (canCopyFiles ? copyOne : undefined) : copyStored

  return {
    directSave,
    listed,
    previewableImages,
    save,
    previewIndex,
    setPreviewIndex,
    loadAttachmentImage,
    saveFromLightbox,
    pack,
    reveal,
    openPreview,
    saveFile: ((file, options) => rereadWhenGone(() => saveListed(file, options))) satisfies SaveOneAttachment,
    openFile: openListed && (((file, options) => rereadWhenGone(() => openListed(file, options))) satisfies OpenOneAttachment),
    copyFile: copyListed && (((file, options) => rereadWhenGone(() => copyListed(file, options))) satisfies CopyOneAttachment),
  }
}

export function AttachmentList({ client, emailId, attachments, mode = 'full', position = 'bottom', className, saveOne, openOne, copyOne }: {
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
  /** Replaces the stored-message clipboard copy, as for the files of a decrypted message. */
  copyOne?: CopyOneAttachment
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
    saveFromLightbox,
    pack,
    reveal,
    openPreview,
    saveFile,
    openFile,
    copyFile,
  } = useAttachmentListActions({ client, emailId, attachments, saveOne, openOne, copyOne })

  const [expanded, setExpanded] = useState(false)
  const [hoverOpen, setHoverOpen] = useState(false)
  const [selecting, setSelecting] = useState(false)
  const [selected, setSelected] = useState<string[]>([])
  const hoverGuard = useNestedOverlayGuard()
  const packPercent = useBodyDownloadPercent(client, emailId, save.kind === 'saving')
  const previewPercent = useBodyDownloadPercent(client, emailId, previewIndex !== null)

  if (listed.length === 0) return null

  const items = (
    <ul className="flex flex-wrap gap-2">
      {listed.map((attachment) => {
        const canPreview = previewableImages.some((item) => item.id === attachment.id)
        return (
          <AttachmentItem
            key={`${emailId}:${attachment.id}`}
            client={client}
            emailId={emailId}
            attachment={attachment}
            stored={!saveOne}
            directSave={directSave}
            save={saveFile}
            open={openFile}
            copy={copyFile}
            onPreview={canPreview ? () => openPreview(attachment.id) : undefined}
            onSaveAllZip={!saveOne && listed.length > 1 ? () => void pack(listed.map((a) => a.id), () => setSelecting(false)) : undefined}
            savingAllZip={save.kind === 'saving'}
            onNestedOverlayChange={mode === 'hover' ? hoverGuard.setOverlayOpen : undefined}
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
        {!saveOne && <ExportActions client={client} emailId={emailId} files={listed} />}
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
            <ExportActions client={client} emailId={emailId} selected files={listed.filter(file => selected.includes(file.id))} />
            <Button size="sm" disabled={!selected.length || save.kind === 'saving'} onClick={() => void pack(selected, () => setSelecting(false))}>{t('mail:saveZip')}</Button>
          </PopoverContent>
        </Popover>}
        {mode === 'compact' && (
          <Button size="xs" variant="ghost" className="h-6 px-2 text-muted-foreground hover:text-foreground" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
            {expanded ? t('mail:hideFiles') : t('mail:showFiles')}
          </Button>
        )}
        {mode === 'hover' && (
          <Popover
            open={hoverOpen}
            onOpenChange={(next, details) => {
              if (!next && hoverGuard.isBlocked()) {
                details.cancel()
                return
              }
              setHoverOpen(next)
            }}
          >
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
  copyOne,
  className,
}: {
  client: MailxClient
  emailId: string
  attachments: AttachmentSummary[]
  saveOne?: SaveOneAttachment
  openOne?: OpenOneAttachment
  copyOne?: CopyOneAttachment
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
    saveFromLightbox,
    pack,
    reveal,
    openPreview,
    saveFile,
    openFile,
    copyFile,
  } = useAttachmentListActions({ client, emailId, attachments, saveOne, openOne, copyOne })
  const [open, setOpen] = useState(false)
  const popoverGuard = useNestedOverlayGuard()
  const packPercent = useBodyDownloadPercent(client, emailId, save.kind === 'saving')
  const previewPercent = useBodyDownloadPercent(client, emailId, previewIndex !== null)

  if (listed.length === 0) return null

  const totalSize = listed.reduce((sum, file) => sum + file.size, 0)
  const countLabel = t('mail:attachmentCount', { count: listed.length })
  const summaryLabel = `${countLabel} · ${t('mail:attachmentsTotal', { size: formatSize(totalSize) })}`

  return (
    <>
      <Popover
        open={open}
        onOpenChange={(next, details) => {
          if (!next && popoverGuard.isBlocked() && (details.reason === 'escape-key' || details.reason === 'outside-press')) {
            details.cancel()
            return
          }
          setOpen(next)
        }}
      >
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
          {!saveOne && <ExportActions client={client} emailId={emailId} files={listed} />}
          <ul className="flex max-h-72 flex-col gap-1.5 overflow-y-auto">
            {listed.map((attachment) => {
              const canPreview = previewableImages.some((item) => item.id === attachment.id)
              return (
                <AttachmentItem
                  key={`${emailId}:${attachment.id}`}
                  client={client}
                  emailId={emailId}
                  attachment={attachment}
                  stored={!saveOne}
                  directSave={directSave}
                  save={saveFile}
                  open={openFile}
                  copy={copyFile}
                  fullWidth
                  onPreview={canPreview ? () => {
                    setOpen(false)
                    openPreview(attachment.id)
                  } : undefined}
                  onSaveAllZip={!saveOne && listed.length > 1 ? () => void pack(listed.map((a) => a.id)) : undefined}
                  savingAllZip={save.kind === 'saving'}
                  onNestedOverlayChange={popoverGuard.setOverlayOpen}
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
    </>
  )
}

function AttachmentItem({ stored, client, emailId, attachment, directSave, save: saveFile, open: openFile, copy: copyFile, onPreview, onSaveAllZip, savingAllZip = false, onNestedOverlayChange, fullWidth = false }: {
  client: MailxClient
  emailId: string
  attachment: AttachmentSummary
  stored: boolean
  directSave: boolean
  save: SaveOneAttachment
  open?: OpenOneAttachment
  copy?: CopyOneAttachment
  onPreview?: () => void
  onSaveAllZip?: () => void
  savingAllZip?: boolean
  onNestedOverlayChange?: (key: string, open: boolean) => void
  fullWidth?: boolean
}) {
  useTranslation()
  const filename = attachment.filename || t('mail:unnamedAttachment')
  const displayFilename = middleTruncateFilename(filename)
  const visual = classifyAttachmentVisual(attachment)
  const [state, setState] = useSaveState()
  const [revealState, setRevealState] = useState<{ key: string; token: string } | null>(null)
  const [opening, setOpening] = useState(false)
  const [openError, setOpenError] = useState<ClientFailure | null>(null)
  const [pendingAction, setPendingAction] = useState<PendingAttachmentOpen | null>(null)
  const [copyState, setCopyState] = useState<'idle' | 'copying' | 'copied'>('idle')
  const [copyError, setCopyError] = useState<ClientFailure | null>(null)
  const busy = state.kind === 'saving'
  const copying = copyState === 'copying'
  const itemKey = `${emailId}:${attachment.id}`
  const mountedRef = useRef(true)
  const activeKeyRef = useRef(itemKey)
  const copyingRef = useRef(false)
  useEffect(() => {
    activeKeyRef.current = itemKey
  }, [itemKey])
  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
    }
  }, [])
  const lastRevealToken = revealState?.key === itemKey ? revealState.token : null
  const downloadPercent = useBodyDownloadPercent(client, emailId, busy || opening || copying)

  useEffect(() => {
    if (copyState !== 'copied') return
    const timer = setTimeout(() => setCopyState('idle'), 2500)
    return () => clearTimeout(timer)
  }, [copyState])

  useEffect(() => {
    if (!onNestedOverlayChange) return
    const dialogKey = `dialog:${itemKey}`
    onNestedOverlayChange(dialogKey, pendingAction !== null)
    return () => {
      onNestedOverlayChange(dialogKey, false)
    }
  }, [onNestedOverlayChange, itemKey, pendingAction])

  useEffect(() => {
    if (!onNestedOverlayChange) return
    const menuKey = `menu:${itemKey}`
    return () => {
      onNestedOverlayChange(menuKey, false)
    }
  }, [onNestedOverlayChange, itemKey])
  const save = (prompt?: boolean) => {
    if (busy) return
    setState({ kind: 'saving' })
    const request = prompt ? saveFile(attachment, { prompt: true }) : saveFile(attachment)
    request.then(
      (outcome) => {
        if (outcome.status === 'saved' && outcome.revealToken) {
          setRevealState({ key: itemKey, token: outcome.revealToken })
        }
        setState(toSavedState(outcome))
      },
      (error: unknown) => setState({ kind: 'failed', failure: clientFailure(error) }),
    )
  }
  const open = () => {
    if (!openFile || opening) return
    setOpenError(null)
    setOpening(true)
    openFile(attachment).then(
      (outcome) => {
        if (!mountedRef.current || activeKeyRef.current !== itemKey) return
        setOpening(false)
        if (outcome.status === 'confirmationRequired') {
          setPendingAction({
            fileName: outcome.fileName,
            mimeType: outcome.mimeType,
            risk: outcome.risk,
            decrypted: outcome.decrypted,
            mode: 'open',
          })
        }
      },
      (error: unknown) => {
        if (!mountedRef.current || activeKeyRef.current !== itemKey) return
        setOpening(false)
        setOpenError(clientFailure(error))
      },
    )
  }
  const confirmPendingAction = async () => {
    if (!pendingAction) return
    if (pendingAction.mode === 'copy') {
      if (!copyFile) return
      const outcome = await copyFile(attachment, { confirm: true })
      if (outcome.status !== 'copied') {
        throw new Error(t('mail:copyDecryptedFailed'))
      }
      if (mountedRef.current && activeKeyRef.current === itemKey) {
        setPendingAction(null)
        setCopyError(null)
        setCopyState('copied')
      }
      toast.success(t('mail:attachmentCopied'))
      return
    }
    if (!openFile) return
    const outcome = await openFile(attachment, { confirm: true })
    if (outcome.status !== 'opened') {
      throw new Error(t('mail:openRiskFailed'))
    }
    if (mountedRef.current && activeKeyRef.current === itemKey) {
      setPendingAction(null)
      setOpenError(null)
    }
  }
  const copy = () => {
    if (!copyFile || copyingRef.current) return
    const startedKey = itemKey
    copyingRef.current = true
    setCopyError(null)
    setCopyState('copying')
    copyFile(attachment).then(
      (outcome) => {
        copyingRef.current = false
        if (!mountedRef.current || activeKeyRef.current !== startedKey) {
          if (outcome.status === 'copied') toast.success(t('mail:attachmentCopied'))
          return
        }
        if (outcome.status === 'confirmationRequired') {
          setCopyState('idle')
          setPendingAction({
            fileName: outcome.fileName,
            mimeType: attachment.mimeType,
            risk: 'none',
            decrypted: outcome.decrypted,
            mode: 'copy',
          })
          return
        }
        setCopyState('copied')
        toast.success(t('mail:attachmentCopied'))
      },
      (error: unknown) => {
        copyingRef.current = false
        const failure = clientFailure(error)
        if (!mountedRef.current || activeKeyRef.current !== startedKey) {
          toast.error(t('mail:attachmentCopyFailed'), { description: errorText(failure) })
          return
        }
        setCopyState('idle')
        setCopyError(failure)
      },
    )
  }
  const reveal = (token: string) => {
    client.revealSavedAttachment(token).catch((error: unknown) => {
      setState({ kind: 'failed', failure: clientFailure(error) })
    })
  }
  const icon = state.kind === 'saved' ? Tick02Icon : state.kind === 'failed' ? Alert02Icon : Download04Icon
  const copyIcon = copyState === 'copied' ? Tick02Icon : copyError ? Alert02Icon : Copy01Icon
  const hasPrimaryAction = Boolean(onPreview || openFile)
  const primaryAriaLabel = onPreview
    ? t('mail:previewAttachment', { filename })
    : t('mail:openAttachment', { filename })
  const labelContent = (
    <>
      <HugeiconsIcon icon={visual.icon} className={cn('size-4 shrink-0', visual.iconClass)} aria-hidden="true" />
      <span className={cn('min-w-0 truncate font-medium text-foreground', !hasPrimaryAction && attachment.filename && 'select-text')} title={filename}>{displayFilename}</span>
      <span className="shrink-0 text-muted-foreground tabular-nums">
        {downloadPercent !== null ? `${formatSize(attachment.size)} · ${downloadPercent}%` : formatSize(attachment.size)}
      </span>
    </>
  )
  return (
    <li className={cn('flex max-w-full flex-col gap-1', fullWidth && 'w-full')}>
      <AttachmentContextMenu
        client={client}
        rawFilename={attachment.filename}
        exportActions={stored ? <ExportActions mode="menu" client={client} emailId={emailId} files={[attachment]} /> : undefined}
        onOpenChange={onNestedOverlayChange ? (next) => onNestedOverlayChange(`menu:${itemKey}`, next) : undefined}
        onPreview={onPreview}
        onOpen={openFile ? open : undefined}
        opening={opening}
        onCopy={copyFile ? copy : undefined}
        copying={copying}
        directSave={directSave}
        onSave={save}
        saving={busy}
        revealToken={lastRevealToken}
        onReveal={reveal}
        onSaveAllZip={onSaveAllZip}
        savingAllZip={savingAllZip}
      >
        <div className={cn(
          'flex max-w-full items-center gap-1.5 rounded-lg bg-muted/55 py-1.5 pr-1.5 pl-2.5 text-xs transition-colors hover:bg-muted/85 data-popup-open:bg-muted/85 dark:bg-white/[0.05] dark:hover:bg-white/[0.09] dark:data-popup-open:bg-white/[0.09]',
          fullWidth && 'w-full justify-between',
        )}>
          {hasPrimaryAction ? (
            <button
              type="button"
              onClick={onPreview ?? open}
              disabled={!onPreview && opening}
              aria-label={primaryAriaLabel}
              title={filename}
              className={cn(
                'flex min-w-0 items-center gap-2 rounded-sm text-left outline-hidden focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none',
                fullWidth && 'flex-1',
              )}
            >
              {labelContent}
            </button>
          ) : (
            <div className={cn('flex min-w-0 items-center gap-2', fullWidth && 'flex-1')}>
              {labelContent}
            </div>
          )}
          <div className="ml-0.5 flex shrink-0 items-center gap-0.5">
            {stored && <ExportActions mode="icon" client={client} emailId={emailId} files={[attachment]} />}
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
            {!onPreview && openFile && (
              <button
                type="button"
                onClick={open}
                disabled={opening}
                aria-label={t('mail:openAttachmentLabel')}
                title={t('mail:openAttachmentLabel')}
                className={cn(
                  'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-background/80 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none',
                  openError && 'text-destructive',
                )}
              >
                {opening ? <Spinner className="size-3.5" aria-label={t('mail:openingAttachment')} /> : <HugeiconsIcon icon={SquareArrowUpRightIcon} className="size-3.5" />}
              </button>
            )}
            {copyFile && (
              <button
                type="button"
                onClick={copy}
                disabled={copying}
                aria-label={t('mail:copyAttachment', { filename })}
                title={copyState === 'copied' ? t('mail:attachmentCopied') : t('mail:copyAttachmentLabel')}
                className={cn(
                  'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-background/80 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none',
                  copyError && 'text-destructive',
                )}
              >
                {copying ? <Spinner className="size-3.5" aria-label={t('mail:copyingAttachment')} /> : <HugeiconsIcon icon={copyIcon} className="size-3.5" />}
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
      </AttachmentContextMenu>
      {state.kind === 'saved' && <SavedStatus state={state} onReveal={reveal} className="px-1" />}
      {state.kind === 'started' && <DownloadStarted className="px-1" />}
      {state.kind === 'failed' && <span role="alert" className="px-1 text-xs text-destructive">{errorText(state.failure)}</span>}
      {openError && <span role="alert" className="px-1 text-xs text-destructive">{errorText(openError)}</span>}
      {copyError && <span role="alert" className="px-1 text-xs text-destructive">{errorText(copyError)}</span>}
      {(openFile || copyFile) && (
        <AttachmentOpenDialog
          key={pendingAction ? `${pendingAction.mode ?? 'open'}:${pendingAction.fileName}:${pendingAction.risk}:${String(pendingAction.decrypted)}` : 'closed'}
          pending={pendingAction}
          onCancel={() => setPendingAction(null)}
          onConfirm={confirmPendingAction}
        />
      )}
    </li>
  )
}
