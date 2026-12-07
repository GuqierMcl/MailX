import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, Attachment01Icon, Download04Icon, Folder01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Popover, PopoverTrigger, PopoverContent } from '@/components/ui/popover'
import type { AttachmentDisplay, AttachmentSummary } from '@/generated/accounts'
import { Spinner } from '@/components/ui/spinner'
import { clientFailure, type AttachmentSaveOutcome, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { useSettings } from '@/features/settings/settings-queries'
import { formatSize } from './format'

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

export function AttachmentList({ client, emailId, attachments, mode = 'full' }: {
  client: MailxClient
  emailId: string
  mode?: AttachmentDisplay
  /** Everything the message lists; inline images are shown in the body, not here. */
  attachments: AttachmentSummary[]
}) {
  useTranslation()
  const settings = useSettings(client)
  const directSave = Boolean(
    settings.data?.settings.general.downloadDirectory
    && !settings.data.settings.general.askDownloadLocation,
  )
  const listed = attachments.filter((attachment) => !attachment.isInline)
  const [expanded, setExpanded] = useState(false)
  const [selecting, setSelecting] = useState(false)
  const [selected, setSelected] = useState<string[]>([])
  const [save, setSave] = useSaveState()
  if (listed.length === 0) return null
  const pack = async (ids: string[]) => {
    if (!ids.length || save.kind === 'saving') return
    setSave({ kind: 'saving' })
    try {
      const result = await client.saveAttachmentArchive(emailId, ids)
      setSave(toSavedState(result))
      if (result.status !== 'cancelled') setSelecting(false)
    } catch (error) {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    }
  }
  const reveal = (token: string) => {
    client.revealSavedAttachment(token).catch((error: unknown) => {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    })
  }
  const items = <ul className="flex flex-wrap gap-2">
    {listed.map((attachment) => (
      <AttachmentItem key={attachment.id} client={client} emailId={emailId} attachment={attachment} directSave={directSave} />
    ))}
  </ul>
  const count = t('mail:attachmentCount', { count: listed.length })
  return (
    <section className="flex max-h-36 shrink-0 flex-col gap-2 overflow-auto p-4" aria-label={t('mail:attachments')}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
        <h3 className="font-medium text-muted-foreground">{count}</h3>
        {mode !== 'full' && <span>· {t('mail:attachmentsTotal', { size: formatSize(listed.reduce((sum, file) => sum + file.size, 0)) })}</span>}
        <Button size="xs" variant="outline" disabled={save.kind === 'saving'} onClick={() => void pack(listed.map(a => a.id))}>
          {save.kind === 'saving' ? t('mail:saving') : t('mail:saveZip')}
        </Button>
        <Popover open={selecting} onOpenChange={setSelecting}>
          <PopoverTrigger render={<Button size="xs" variant="ghost" />}>{t('mail:chooseAttachments')}</PopoverTrigger>
          <PopoverContent side="top" align="end" aria-label={t('mail:chooseAttachments')}>
            <div className="max-h-48 overflow-auto">
              {listed.map(a => <label key={a.id} className="flex items-center gap-2 py-1">
                <input type="checkbox" checked={selected.includes(a.id)} onChange={e => setSelected(e.target.checked ? [...selected, a.id] : selected.filter(id => id !== a.id))} />
                <span className="break-all">{a.filename || t('mail:unnamedAttachment')}</span>
              </label>)}
            </div>
            <Button size="sm" disabled={!selected.length || save.kind === 'saving'} onClick={() => void pack(selected)}>{t('mail:saveZip')}</Button>
          </PopoverContent>
        </Popover>
        {mode === 'compact' && <Button size="xs" variant="ghost" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>{expanded ? t('mail:hideFiles') : t('mail:showFiles')}</Button>}
        {mode === 'hover' && <Popover>
          <PopoverTrigger openOnHover render={<Button size="xs" variant="ghost" />}>{t('mail:showFiles')}</PopoverTrigger>
          <PopoverContent side="top" align="end" className="max-h-60 w-80 max-w-(--available-width) overflow-auto" aria-label={count}>{items}</PopoverContent>
        </Popover>}
      </div>
      {(mode === 'full' || (mode === 'compact' && expanded)) && items}
      {save.kind === 'failed' && <span role="alert" className="text-xs text-destructive">{errorText(save.failure)}</span>}
      {save.kind === 'saved' && <SavedStatus state={save} onReveal={reveal} />}
      {save.kind === 'started' && <DownloadStarted />}
    </section>
  )
}

function AttachmentItem({ client, emailId, attachment, directSave }: {
  client: MailxClient
  emailId: string
  attachment: AttachmentSummary
  directSave: boolean
}) {
  useTranslation()
  const filename = attachment.filename || t('mail:unnamedAttachment')
  const [state, setState] = useSaveState()
  const busy = state.kind === 'saving'
  const save = (prompt?: boolean) => {
    if (busy) return
    setState({ kind: 'saving' })
    const request = prompt ? client.saveAttachment(emailId, attachment.id, { prompt: true }) : client.saveAttachment(emailId, attachment.id)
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
  const icon = state.kind === 'saved' ? Tick02Icon : state.kind === 'failed' ? Alert02Icon : Download04Icon
  return (
    <li className="flex flex-col gap-1">
      <div className="flex items-center gap-2 rounded-lg border px-3 py-2 text-xs">
        <HugeiconsIcon icon={Attachment01Icon} className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="max-w-60 break-all">{filename}</span>
        <span className="text-muted-foreground">{formatSize(attachment.size)}</span>
        <button
          type="button"
          onClick={() => save(false)}
          disabled={busy}
          aria-label={t('mail:saveAttachment', { filename })}
          title={directSave ? t('mail:saveToDefaultFolder') : t('mail:saveTo')}
          className={cn(
            'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none',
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
            className="flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none"
          >
            <HugeiconsIcon icon={Folder01Icon} className="size-3.5" />
          </button>
        )}
      </div>
      {state.kind === 'saved' && <SavedStatus state={state} onReveal={reveal} className="px-1" />}
      {state.kind === 'started' && <DownloadStarted className="px-1" />}
      {state.kind === 'failed' && <span role="alert" className="px-1 text-xs text-destructive">{errorText(state.failure)}</span>}
    </li>
  )
}
