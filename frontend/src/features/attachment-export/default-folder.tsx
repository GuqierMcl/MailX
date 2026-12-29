import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from '@/components/ui/dialog'
import { request, useCreatingFolder, type Config, type Folder } from './api'
import { ExportError } from './folders'
import { Migration } from './migration'
import { useSaveSettings } from './save-settings'

export function FolderProbe({ folder, disabled, auto }: { folder: Folder; disabled: boolean; auto?: boolean }) {
  const { t } = useTranslation('settings')
  const probe = useMutation({ networkMode: 'always', mutationFn: () => request<{ hardLinks: boolean }>('directories/test', { id: folder.id }), retry: false })
  const started = useRef(false)
  const run = probe.mutate
  useEffect(() => {
    if (auto && !started.current) { started.current = true; run() }
  }, [auto, run])
  return <div className="flex flex-wrap items-center gap-2 text-xs">
    <Button type="button" size="xs" variant="outline" disabled={disabled || probe.isPending} onClick={() => probe.mutate()}>
      {t('exports.probe')}
    </Button>
    {probe.data && <span role="status" className="text-muted-foreground">{t(probe.data.hardLinks ? 'exports.links' : 'exports.copies')}</span>}
    {probe.isError && <ExportError error={probe.error} />}
  </div>
}

export function DefaultFolderDialog({ initial, folder, stale, close }: {
  initial: Config; folder: Folder; stale: boolean; close: (saved: boolean, jobId?: string) => void
}) {
  const { t } = useTranslation('settings')
  const [migrating, setMigrating] = useState(false)
  const save = useSaveSettings()
  const creating = useCreatingFolder()
  const busy = creating || save.busy
  const changed = folder.id !== initial.folder?.id
  const canMigrate = initial.enabled && initial.folder && changed
  const cancel = () => close(false)
  const cancelButton = <Button type="button" variant="outline" onClick={cancel}>{t(busy ? 'exports.leavePending' : 'exports.cancel')}</Button>
  return <Dialog open onOpenChange={open => { if (!open) cancel() }}>
    <DialogContent className="max-h-[90dvh] overflow-auto sm:max-w-lg">
      <DialogTitle>{t(initial.folder ? 'exports.changeDefault' : 'exports.setDefault')}</DialogTitle>
      <DialogDescription>{t('exports.defaultHint')}</DialogDescription>
      <fieldset disabled={save.busy || stale} className="flex min-w-0 flex-col gap-3">
        {(initial.folder || changed) && <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1.5 rounded-lg bg-muted/60 p-3">
          {initial.folder && <><dt className="text-muted-foreground">{t('exports.currentDefault')}</dt>
            <dd className="select-text wrap-anywhere"><bdi>{initial.folder.path}</bdi></dd></>}
          {changed && <><dt className="text-muted-foreground">{t(initial.folder ? 'exports.newDefault' : 'exports.selected')}</dt>
            <dd className="select-text font-medium wrap-anywhere"><bdi>{folder.path}</bdi></dd></>}
        </dl>}
        {canMigrate && <fieldset className="space-y-2 border-t pt-2" disabled={creating}>
          <legend className="pr-2 font-medium">{t('exports.history')}</legend>
          {[false, true].map(move => <label key={String(move)} className="flex cursor-pointer items-center gap-2 text-sm">
            <input type="radio" name="export-history" className="size-4 accent-primary" checked={migrating === move}
              onChange={() => { setMigrating(move); save.reset() }} />
            {t(move ? 'exports.withHistory' : 'exports.switchOnly')}
          </label>)}
          {!migrating && <p className="text-muted-foreground">{t('exports.keepOld')}</p>}
        </fieldset>}
      </fieldset>
      {busy && <p role="status">{t('exports.pendingHint')}</p>}
      {stale && !save.busy && <p role="alert">{t('exports.stale')}</p>}
      {save.isError && <ExportError error={save.error} />}
      {canMigrate && migrating ? <Migration key={folder.id} initial={initial} folder={folder} disabled={busy || stale} onSuccess={jobId => close(true, jobId)}>
        {cancelButton}
      </Migration> : <DialogFooter>
        {cancelButton}
        <Button type="button" disabled={busy || stale || !changed}
          onClick={() => folder && save.mutate({ field: 'folder', settings: initial, value: folder }, { onSuccess: () => close(true) })}>
          {t(initial.enabled ? 'exports.confirmChange' : 'exports.enableWithFolder')}
        </Button>
      </DialogFooter>}
    </DialogContent>
  </Dialog>
}
