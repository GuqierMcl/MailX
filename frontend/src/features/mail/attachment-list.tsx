import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, Attachment01Icon, Download04Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Popover, PopoverTrigger, PopoverContent } from '@/components/ui/popover'
import type { AttachmentDisplay, AttachmentSummary } from '@/generated/accounts'
import { Spinner } from '@/components/ui/spinner'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { formatSize } from './format'

type SaveState = { kind: 'idle' } | { kind: 'saving' } | { kind: 'saved' } | { kind: 'failed'; failure: ClientFailure }

function useSaveState() {
  const [state, setState] = useState<SaveState>({ kind: 'idle' })
  useEffect(() => {
    if (state.kind !== 'saved') return
    const timer = setTimeout(() => setState({ kind: 'idle' }), 2500)
    return () => clearTimeout(timer)
  }, [state])
  return [state, setState] as const
}

export function AttachmentList({ client, emailId, attachments, mode = 'full' }: {
  client: MailxClient
  emailId: string
  mode?: AttachmentDisplay
  /** Everything the message lists; inline images are shown in the body, not here. */
  attachments: AttachmentSummary[]
}) {
  useTranslation()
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
      setSave({ kind: result === 'saved' ? 'saved' : 'idle' })
      if (result === 'saved') setSelecting(false)
    } catch (error) {
      setSave({ kind: 'failed', failure: clientFailure(error) })
    }
  }
  const items = <ul className="flex flex-wrap gap-2">
    {listed.map((attachment) => <AttachmentItem key={attachment.id} client={client} emailId={emailId} attachment={attachment} />)}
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
      {save.kind === 'saved' && <span role="status" className="text-xs text-muted-foreground">{t('mail:saved')}</span>}
    </section>
  )
}

function AttachmentItem({ client, emailId, attachment }: {
  client: MailxClient
  emailId: string
  attachment: AttachmentSummary
}) {
  useTranslation()
  const filename = attachment.filename || t('mail:unnamedAttachment')
  const [state, setState] = useSaveState()
  const busy = state.kind === 'saving'
  const save = () => {
    if (busy) return
    setState({ kind: 'saving' })
    client.saveAttachment(emailId, attachment.id).then(
      (outcome) => {
        // Closing the dialog is not an error and needs no message.
        if (outcome === 'cancelled') return setState({ kind: 'idle' })
        setState({ kind: 'saved' })
      },
      (error: unknown) => setState({ kind: 'failed', failure: clientFailure(error) }),
    )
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
          onClick={save}
          disabled={busy}
          aria-label={t('mail:saveAttachment', { filename })}
          title={t('mail:saveTo')}
          className={cn(
            'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground outline-hidden transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none',
            state.kind === 'failed' && 'text-destructive',
          )}
        >
          {busy ? <Spinner className="size-3.5" aria-label={t('mail:saving')} /> : <HugeiconsIcon icon={icon} className="size-3.5" />}
        </button>
      </div>
      {state.kind === 'saved' && <span role="status" className="px-1 text-xs text-muted-foreground">{t('mail:saved')}</span>}
      {state.kind === 'failed' && <span role="alert" className="px-1 text-xs text-destructive">{errorText(state.failure)}</span>}
    </li>
  )
}
