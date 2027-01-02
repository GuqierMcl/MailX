import { useState } from 'react'
import { useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { BackupError, BackupSelect, DateField } from './controls'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import type { BackupSource, CleanupScope, CleanupSelection, MailBackupClient } from '@/lib/mail-backup'
import { useFolderChoices } from './folders'
import type { FolderRange } from './folder-range'
import { dayBoundary } from './date'
import { Confirm, type SelectedFolder } from './confirm'
import { useGuide } from './tour-state'
import { Trash } from './trash'

type Props = { manage?: (id: string) => void; api: MailBackupClient; source?: BackupSource; sourceRange?: FolderRange; sources: BackupSource[] }
export function Cleanup(props: Props) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const [page, setPage] = useState<'select' | 'trash'>()
  return <div ref={guide?.anchors.cleanup} className="flex flex-wrap gap-2 @md/field-group:justify-end">
    <Button variant="outline" disabled={!!guide} onClick={() => setPage('trash')}>{t('backup.clean.trash')}</Button>
    {props.source && <Button variant="outline" disabled={!!guide} onClick={() => setPage('select')}>{t('backup.clean.open')}</Button>}
    <Dialog open={!!page} onOpenChange={v => { if (!v) setPage(undefined) }}>
      <DialogContent className="max-h-[90dvh] min-w-0 overflow-auto text-sm wrap-anywhere sm:max-w-xl">
        <DialogTitle>{t(page === 'select' ? 'backup.clean.open' : 'backup.clean.trash')}</DialogTitle>
        <DialogDescription>{t(page === 'select' ? 'backup.clean.hint' : 'backup.clean.trashHint')}</DialogDescription>
        {page === 'select' && props.source && <Select {...props} manage={props.manage && (id => { setPage(undefined); props.manage?.(id) })} source={props.source} done={() => setPage('trash')} />}
        {page === 'trash' && <Trash api={props.api} sources={props.sources} />}
      </DialogContent>
    </Dialog>
  </div>
}

function Select({ manage, source, sourceRange, api, sources, done }: Props & { source: BackupSource; done: () => void }) {
  const { t } = useTranslation('mail')
  const folders = useFolderChoices(source, sourceRange)
  const [permanent, setPermanent] = useState(false)
  const [range, setRange] = useState('source')
  const [folder, setFolder] = useState('')
  const [since, setSince] = useState('')
  const [until, setUntil] = useState('')
  const scope: CleanupScope = range === 'all' ? { kind: 'all' } : range === 'collection' ? { kind: 'collection', collectionId: source.collectionId }
    : { kind: 'source', binding: { collectionId: source.collectionId, sourceId: source.sourceId, version: source.sourceVersion }, folderId: folder || null }
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone
  const selection: CleanupSelection = { scope, since: dayBoundary(since) ?? null, until: dayBoundary(until) ?? null, timeZone: zone, action: permanent ? 'permanent' : 'trash' }
  const preview = useMutation({
    mutationFn: ({ selection }: { selection: CleanupSelection; selected?: SelectedFolder }) => api.previewCleanup(selection),
  })
  function review() {
    const selected = scope.kind === 'source' ? folders.find(f => f.value === scope.folderId) : undefined
    preview.mutate({ selection, selected: selected && { ...selected, sourceId: source.sourceId } })
  }
  const invalid = (since && !selection.since) || (until && !selection.until) || (since && until && since >= until)
  const busy = preview.isPending || !!preview.data
  return <>
    <fieldset className="@container/cleanup min-w-0 space-y-3" disabled={busy}>
      <div className="space-y-1">{t('backup.clean.range')}
        <BackupSelect label={t('backup.clean.range')} value={range} onChange={setRange} disabled={busy} options={[
          { value: 'source', label: [t('backup.clean.source'), source.address, source.backend].join(' · ') },
          { value: 'collection', label: [t('backup.clean.collection'), source.address].join(' · ') },
          { value: 'all', label: t('backup.clean.all') },
        ]} />
      </div>
      {range === 'source' && <div className="space-y-1">{t('backup.clean.folder')}
        <BackupSelect label={t('backup.clean.folder')} value={folder} onChange={setFolder} disabled={busy} options={[
          { value: '', label: t('backup.clean.everyFolder') },
          ...folders,
        ]} />
      </div>}
      <div className="grid grid-cols-1 gap-3 @sm/cleanup:grid-cols-2">
        <div className="flex min-w-0 flex-col justify-between gap-1">{t('backup.clean.since')}<DateField label={t('backup.clean.since')} value={since} max={until} onChange={setSince} disabled={busy} /></div>
        <div className="flex min-w-0 flex-col justify-between gap-1">{t('backup.clean.until')}<DateField label={t('backup.clean.until')} value={until} min={since} onChange={setUntil} disabled={busy} /></div>
      </div>
      <p className="text-xs text-muted-foreground">{t('backup.clean.dates', { zone })}</p>
      {invalid && <p role="alert" className="text-xs text-destructive">{t('backup.clean.invalid')}</p>}
      <label className="flex items-center gap-2 rounded-lg border border-destructive/25 p-3 text-xs"><Checkbox checked={permanent} disabled={busy} onCheckedChange={setPermanent} />{t('backup.clean.direct')}</label>
      {!preview.data && <Button className="ms-auto flex" disabled={!!invalid || busy} onClick={review}>{t(preview.isPending ? 'backup.loading' : 'backup.clean.preview')}</Button>}
    </fieldset>
    {preview.isError && <BackupError />}
    {preview.data && <Confirm manage={manage} permanent={permanent} api={api} preview={preview.data} selected={preview.variables?.selected} sources={sources} back={preview.reset} done={done} />}
  </>
}
