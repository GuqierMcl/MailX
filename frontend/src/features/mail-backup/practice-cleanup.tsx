import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { BackupSelect, CalendarField } from './controls'
import { ExerciseFrame } from './exercise-frame'
import type { ExerciseProps } from './practice-tour'

const sample = { present: 80, deleted: 15, unknown: 5 }
const groups = ['present', 'deleted', 'unknown'] as const

export function CleanupPractice(props: ExerciseProps) {
  const { t } = useTranslation('mail')
  const [page, setPage] = useState(1)
  const [range, setRange] = useState('source')
  const [folder, setFolder] = useState('')
  const [since, setSince] = useState('')
  const [until, setUntil] = useState('')
  const [selected, select] = useState({ present: true, deleted: false, unknown: false })
  const [adjust, setAdjust] = useState(false)
  const [restored, setRestored] = useState(false)
  const [days, setDays] = useState('0')
  const [saved, setSaved] = useState(false)
  const [ack, setAck] = useState(false)
  const [purged, setPurged] = useState(false)
  const count = groups.reduce((n, k) => n + (selected[k] ? sample[k] : 0), 0)
  const invalid = !!(since && until && until <= since)
  const scope = (['source', 'collection', 'all'] as const).map(value => ({ value, label: t(`backup.clean.${value}`) }))
  const folders = [{ value: '', label: t('backup.clean.everyFolder') }, { value: 'inbox', label: t('backup.tour.inbox') }]
  const step = { ...props, page, total: 5, prev: page > 1 ? () => { setAck(false); setPage(page - 1) } : undefined }
  if (page === 1) return <ExerciseFrame {...step} title={t('backup.clean.range')} disabled={invalid}
    label={t('backup.tour.simPreview')} next={() => { select({ present: true, deleted: false, unknown: false }); setAdjust(false); setPage(2) }}>
    <p>{t('backup.tour.exclusive')}</p>
    <BackupSelect label={t('backup.clean.range')} options={scope} value={range} onChange={setRange} />
    {range === 'source' && <BackupSelect label={t('backup.clean.folder')} options={folders} value={folder} onChange={setFolder} />}
    <div className="grid gap-2 min-[440px]:grid-cols-2">
      <CalendarField weekStartsOn="monday" label={t('backup.clean.since')} placeholder={t('backup.clean.since')} value={since} max={until} onChange={setSince} />
      <CalendarField weekStartsOn="monday" label={t('backup.clean.until')} placeholder={t('backup.clean.until')} value={until} min={since} onChange={setUntil} />
    </div>
    {invalid && <p role="alert" className="text-destructive">{t('backup.clean.invalid')}</p>}
    <p className="text-xs text-muted-foreground">{t('backup.tour.shared')}</p>
  </ExerciseFrame>
  if (page === 2) return <ExerciseFrame {...step} title={t('backup.tour.check')} label={t('backup.tour.simMove', { count })}
    disabled={!count} next={() => { setRestored(false); setPage(3) }}>
    <p className="text-xs text-muted-foreground">{[scope.find(s => s.value === range)?.label, range === 'source' && folders.find(f => f.value === folder)?.label,
      since && t('backup.clean.fromDate', { date: since }), until && t('backup.clean.toDate', { date: until })].filter(Boolean).join(' · ')}</p>
    <p>{t('backup.tour.hundred')}</p>
    {groups.map(k => <label key={k} className="flex items-center gap-2"><Checkbox checked={selected[k]} onCheckedChange={checked => {
      select({ ...selected, [k]: checked }); setAdjust(false)
    }} />{t(`backup.clean.${k}`, { count: sample[k] })}</label>)}
    {(selected.deleted || selected.unknown) && <p role="alert" className="text-destructive">{t('backup.clean.onlyCopy')}</p>}
    {selected.present && <div className="space-y-2 rounded-md bg-muted p-2 text-xs">
      <p>{t('backup.clean.overlap', { count: 20 })} · {t('backup.clean.refill')}</p>
      <label className="flex items-center gap-2"><Checkbox checked={adjust} onCheckedChange={setAdjust} />{t('backup.tour.adjust')}</label>
    </div>}
    <p role="status">{t('backup.clean.count', { count, kept: 100 - count })}</p>
  </ExerciseFrame>
  if (page === 3) return <ExerciseFrame {...step} title={t('backup.clean.trash')} next={() => setPage(4)}>
    <p>{t('backup.tour.trash', { count })}</p>
    {adjust && <p>{t('backup.clean.adjusted')}</p>}
    {restored ? <p role="status">{t('backup.tour.restored', { count })}</p> :
      <Button variant="outline" onClick={() => setRestored(true)}>{t('backup.tour.simRestore', { count })}</Button>}
    <p className="text-xs text-muted-foreground">{t('backup.tour.restoreRule')}</p>
  </ExerciseFrame>
  if (page === 4) return <ExerciseFrame {...step} title={t('backup.clean.retention')} next={() => setPage(5)}>
    <p>{t('backup.tour.expiry')}</p>
    <BackupSelect label={t('backup.clean.duration')} value={days} onChange={value => { setDays(value); setSaved(false) }}
      options={[0, 7, 30, 90].map(n => ({ value: String(n), label: n ? t('backup.clean.days', { count: n }) : t('backup.clean.forever') }))} />
    <p className="text-xs text-muted-foreground">{t('backup.clean.retentionHint')}</p>
    <p role="status">{days === '0' ? t('backup.clean.stopExpiry') : t('backup.tour.oldBatch', { count: Number(days) <= 30 ? 80 : 0 })}</p>
    <Button variant="outline" disabled={saved} onClick={() => setSaved(true)}>{t(saved ? 'backup.tour.applied' : 'backup.tour.simSave')}</Button>
  </ExerciseFrame>
  return <ExerciseFrame {...step} prev={purged ? undefined : step.prev} title={t('backup.tour.permanent')}>
    <p>{t('backup.tour.purgeRule')}</p>
    {purged ? <p role="status">{t('backup.tour.purged')}</p> : <>
      <label className="flex items-center gap-2"><Checkbox checked={ack} onCheckedChange={setAck} />{t('backup.clean.acknowledge', { count: 2 })}</label>
      <Button variant="destructive" disabled={!ack} onClick={() => setPurged(true)}>{t('backup.tour.simDelete')}</Button>
    </>}
    <p className="text-xs text-muted-foreground">{t('backup.tour.spaceRule')}</p>
  </ExerciseFrame>
}
