import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { BackupSelect, CalendarField } from './controls'
import { PracticeRange } from './practice-range'
import { ExerciseFrame } from './exercise-frame'
import type { ExerciseProps } from './practice-tour'

export function Practice(props: ExerciseProps) {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const { topic } = props
  return <ExerciseFrame {...props} title={t(`${topic}Topic`)}>
    {(topic === 'batch' || topic === 'folders') && <PracticeRange batch={topic === 'batch'} />}
    {topic === 'basic' && <Selection />}
    {topic === 'automatic' && <Selection automatic />}
    {topic === 'find' && <Search />}
    {topic === 'tasks' && <Tasks />}
    {topic === 'cache' && <Cache />}
    {topic === 'history' && <History />}
  </ExerciseFrame>
}

function Selection({ automatic = false }: { automatic?: boolean }) {
  const { t } = useTranslation('mail')
  const [inbox, setInbox] = useState(true)
  const [sent, setSent] = useState(false)
  const [mode, setMode] = useState('all')
  const [day, setDay] = useState('')
  const [state, setState] = useState<'off' | 'enabled' | 'paused'>('off')
  const [result, setResult] = useState('')
  const valid = (inbox || sent) && (mode !== 'fixed' || !!day)
  const count = (inbox ? 10 : 0) + (sent ? 4 : 0)
  return <>
    <p>{t(automatic ? 'backup.tour.autoRange' : 'backup.tour.sampleRange')}</p>
    <div className="flex flex-wrap gap-3">
      <label className="flex items-center gap-2"><Checkbox checked={inbox} onCheckedChange={v => { setInbox(v); setResult('') }} />{t('backup.tour.inbox')}</label>
      <label className="flex items-center gap-2"><Checkbox checked={sent} onCheckedChange={v => { setSent(v); setResult('') }} />{t('backup.tour.sent')}</label>
    </div>
    <BackupSelect label={t('backup.since')} value={mode} onChange={v => { setResult(''); setMode(v) }} options={[
      { value: 'all', label: t('backup.allDates') }, { value: 'fixed', label: t('backup.fixed') },
      ...(automatic ? [{ value: 'now', label: t('backup.fromNow') }] : []),
    ]} />
    {mode === 'fixed' && <CalendarField weekStartsOn="monday" label={t('backup.since')} value={day} onChange={v => { setResult(''); setDay(v) }} />}
    <p className="text-xs text-muted-foreground">{!valid ? t('backup.tour.incomplete') : mode === 'now' ? t('backup.fromNowHint') : t('backup.tour.estimate', { count })}</p>
    {automatic && <p>{t('backup.auto')} · {t(`backup.${state}`)}</p>}
    <div className="flex flex-wrap gap-2">
      <Button variant="outline" disabled={!valid} onClick={() => {
        if (automatic && state === 'off') setState('enabled')
        setResult(automatic ? t('backup.tour.applied') : t('backup.tour.backed', { count }))
      }}>{t(!automatic ? 'backup.tour.simStart' : state === 'off' ? 'backup.tour.simOn' : 'backup.tour.simApply')}</Button>
      {automatic && state !== 'off' && <>
        <Button variant="outline" onClick={() => { setState(state === 'paused' ? 'enabled' : 'paused'); setResult('') }}>{t(state === 'paused' ? 'backup.tour.simResume' : 'backup.tour.simPause')}</Button>
        {state === 'enabled' && <Button variant="outline" onClick={() => setResult(t('backup.tour.rechecked'))}>{t('backup.tour.simCheck')}</Button>}
        <Button variant="outline" onClick={() => { setState('off'); setResult(t('backup.tour.keep')) }}>{t('backup.tour.simOff')}</Button>
      </>}
    </div>
    {result && <p role="status">{result}</p>}
  </>
}

function Search() {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const [text, setText] = useState('')
  const [folder, setFolder] = useState('')
  const [open, setOpen] = useState(false)
  const [output, setOutput] = useState('')
  const match = [t('subject'), t('body'), 'studio@example.test', 'notes.pdf'].join(' ').toLowerCase().includes(text.trim().toLowerCase())
  return <>
    <p>{t('sampleSearch')}</p>
    <BackupSelect label={t('sampleFolder')} value={folder} onChange={v => { setFolder(v); setOutput('') }}
      options={[{ value: '', label: t('all') }, { value: 'inbox', label: t('inbox') }]} />
    <Input type="search" aria-label={t('keyword')} placeholder={t('keyword')} value={text} onChange={e => {
      setText(e.target.value); setOpen(false); setOutput('')
    }} />
    {match ? <Button className="w-full justify-start" variant="outline" onClick={() => setOpen(true)}>{t('subject')}</Button> : <p>{t('noResults')}</p>}
    {open && <div className="space-y-2 rounded-lg bg-muted p-3 text-xs"><p>studio@example.test</p><p>{t('body')}</p><p>notes.pdf</p></div>}
    <div className="flex flex-wrap gap-2">
      {open && <>
        <Button variant="outline" onClick={() => setOutput(t('singleFile'))}>{t('simEml')}</Button>
        <Button variant="outline" onClick={() => setOutput(t('file'))}>{t('simFile')}</Button>
      </>}
      <Button variant="outline" disabled={!folder} onClick={() => setOutput(t('mbox'))}>{t('simMbox')}</Button>
    </div>
    <p role="status" className="text-xs text-muted-foreground">{output || t('mbox')}</p>
  </>
}

function Tasks() {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const [result, setResult] = useState('')
  return <>
    <p>{t('network')}</p>
    {result ? <p role="status">{result}</p> : <div className="flex flex-wrap gap-2">
      <Button variant="outline" onClick={() => setResult(t('retried'))}>{t('simRetry')}</Button>
      <Button variant="outline" onClick={() => setResult(t('cancelled'))}>{t('simCancel')}</Button>
    </div>}
    <p className="text-xs text-muted-foreground">{t('cancel')}</p>
  </>
}

function Cache() {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const [cleared, setCleared] = useState(false)
  return <>
    <p role="status">{t('usage', { size: cleared ? 0 : 36 })}</p>
    <Button variant="outline" disabled={cleared} onClick={() => setCleared(true)}>{t('simClear')}</Button>
    <p className="text-xs text-muted-foreground">{t(cleared ? 'clear' : 'space')}</p>
  </>
}

function History() {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const [decision, setDecision] = useState('')
  return <>
    <p>{t('reconnect')}</p>
    <div className="flex flex-wrap gap-2">
      <Button variant="outline" onClick={() => setDecision(t('joined'))}>{t('simJoin')}</Button>
      <Button variant="outline" onClick={() => setDecision(t('apart'))}>{t('simNew')}</Button>
    </div>
    {decision && <p role="status">{decision} {t('reset')}</p>}
  </>
}
