import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { backupTime } from './date'
import { folderOptions } from './folders'
import { Checkbox } from '@/components/ui/checkbox'
import { Button } from '@/components/ui/button'
import type { BackupSource, CleanupDecision, CleanupPreview, MailBackupClient } from '@/lib/mail-backup'

export type SelectedFolder = { value: string; sourceId: string; label: string; current?: string }

type Props = {
  api: MailBackupClient
  sources: BackupSource[]
  preview: CleanupPreview
  selected?: SelectedFolder
  permanent: boolean
  manage?: (id: string) => void
  back: () => void
  done: () => void
}

export function Confirm({ api, preview, sources, manage, back, done, permanent, selected }: Props) {
  const { t, i18n } = useTranslation('mail')
  const cache = useQueryClient()
  const [groups, setGroups] = useState({ present: preview.present > 0, deleted: false, unknown: false })
  const [acknowledged, setAcknowledged] = useState(false)
  const [adjust, setAdjust] = useState(false)
  const confirm = useMutation({
    mutationFn: (decision: CleanupDecision) => api.confirmCleanup(decision),
    onSuccess: done, onSettled: () => cache.invalidateQueries({ queryKey: ['mail-backup'] }),
  })
  const keys = ['present', 'deleted', 'unknown'] as const
  const count = keys.reduce((n, k) => n + (groups[k] ? preview[k] : 0), 0)
  const kept = preview.present + preview.deleted + preview.unknown + preview.shared + preview.undated - count
  const policies = preview.policies.map(p => ({ ...p,
    count: (groups.present ? p.count - p.unknown : 0) + (groups.unknown ? p.unknown : 0),
  })).filter(p => p.count > 0)
  const possible = policies.length > 0 && policies.every(p => p.change)
  const paths = preview.folderPaths ?? []
  const folderNames = selected?.current && !paths.includes(selected.current) ? [selected.current, ...paths] : paths
  return <fieldset disabled={confirm.isPending} className="min-w-0 space-y-3 border-t pt-3">
    {!!paths.length && <p className="text-xs wrap-anywhere">{t('backup.clean.folder')} · <bdi>{folderNames.join(' · ')}</bdi></p>}
    <div className="space-y-2">{keys.map(k => <label key={k} className="flex items-center gap-2">
      <Checkbox disabled={confirm.isPending || !preview[k]} checked={groups[k]} onCheckedChange={checked => { setAcknowledged(false); setGroups({ ...groups, [k]: checked }); setAdjust(false) }} />
      {t(`backup.clean.${k}`, { count: preview[k] })}
    </label>)}</div>
    {preview.undated > 0 && <p className="text-xs text-muted-foreground">{t('backup.clean.undated', { count: preview.undated })}</p>}
    {preview.shared > 0 && <div className="max-h-28 overflow-auto text-xs text-muted-foreground">
      <p>{t('backup.clean.shared', { count: preview.shared })}</p>
      <ul>{preview.otherFolders.map(path => <li key={path} className="wrap-anywhere"><bdi>{path}</bdi></li>)}</ul>
    </div>}
    {(groups.deleted || groups.unknown) && <p role="alert" className="text-destructive">{t('backup.clean.onlyCopy')}</p>}
    {!!policies.length && <div className="space-y-2 rounded-lg bg-muted/60 p-3 text-xs leading-relaxed">
      {policies.map(p => {
        const s = sources.find(v => v.sourceId === p.sourceId)
        const next = p.change?.selection
        const oldDate = p.since ? backupTime(p.since) : t('backup.allDates')
        const removed = next && p.folderIds.find(id => !next.folderIds.includes(id))
        const name = selected && selected.sourceId === p.sourceId && selected.value === removed ? selected.label :
          s && folderOptions(s.folders).find(f => f.folderId === removed)?.label
        return <div key={p.sourceId} className="wrap-anywhere"><p><bdi>{s?.address}</bdi> · {t(p.paused ? 'backup.paused' : 'backup.enabled')} · {t('backup.clean.overlap', { count: p.count })}</p>
          {p.adjustBlockedReason === 'folderUnavailable' ? <>
            <p>{t('backup.clean.folderUnavailable')}</p>
            {s?.accountId && manage && <Button variant="link" size="xs" onClick={() => manage(s.accountId!)}>{t('backup.clean.manageAuto')}</Button>}
          </> : <p>{!p.change ? t('backup.clean.cannot') : p.change.action === 'disable' ? t('backup.clean.turnOff') : removed ?
            t('backup.clean.removeFolder', { folder: name ?? t('backup.lostFolder') }) : next?.since ? t('backup.clean.shift', { oldDate, date: backupTime(next.since) }) : t('backup.clean.cannot')}</p>}</div>
      })}
      {possible && <label className="flex items-center gap-2"><Checkbox disabled={confirm.isPending} checked={adjust} onCheckedChange={checked => { setAcknowledged(false); setAdjust(checked) }} />{t('backup.clean.adjust')}</label>}
      {!adjust && <p>{t('backup.clean.refill')}</p>}
    </div>}
    <p role="status" className="font-medium">{t(permanent ? 'backup.clean.permanentCount' : 'backup.clean.count', { count, kept })}</p>
    <p className="text-xs text-muted-foreground">{t(permanent ? 'backup.clean.deadline' : 'backup.clean.expires', { time: new Date(preview.expiresAt).toLocaleTimeString(i18n.language) })}</p>
    {permanent && <label className="flex items-center gap-2 text-destructive">
      <Checkbox disabled={confirm.isPending} checked={acknowledged} onCheckedChange={checked => setAcknowledged(checked)} />
      {t('backup.clean.acknowledge', { count })}
    </label>}
    {confirm.isError && <p role="alert">{t('backup.clean.changed')}</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <Button variant="ghost" onClick={back}>{t('backup.clean.back')}</Button>
      <Button className="h-auto min-h-7 max-w-full whitespace-normal" variant={permanent ? 'destructive' : 'default'} disabled={!count || (permanent && !acknowledged)} onClick={() => confirm.mutate({ ...groups, id: preview.id, version: preview.version, action: permanent ? 'permanent' : 'trash', adjust: possible && adjust, count })}>
        {permanent ? t(adjust ? 'backup.clean.adjustPurge' : 'backup.clean.purge', { count }) : t(adjust ? 'backup.clean.adjustNow' : 'backup.clean.move', { count })}
      </Button>
    </div>
  </fieldset>
}
