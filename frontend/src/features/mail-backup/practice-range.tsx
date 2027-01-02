import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import type { Folder, FolderRole } from '@/generated/accounts'
import { FolderTypes } from './folder-picker'
import { applyFolders, folderRange, selectedPaths } from './folder-range'

// Exercises deliberately have no API or real mailbox data.
export function PracticeRange({ batch }: { batch: boolean }) {
  const { t } = useTranslation('mail')
  const [work, setWork] = useState(true)
  const [personal, setPersonal] = useState(false)
  const [step, setStep] = useState<'edit' | 'review' | 'done'>('edit')
  function folder(id: string, name: string, role: FolderRole = 'other', parentId: string | null = null): Folder {
    return { id, name, role, accountId: 'example', origin: 'remote', selectable: true, parentId,
      countsKnown: false, totalCount: 0, unreadCount: 0, archivedCount: 0, archivedUnreadCount: 0 }
  }
  const tree = [folder('inbox', t('backup.tour.inbox'), 'inbox'), folder('sent', t('backup.tour.sent'), 'sent'),
    folder('projects', t('backup.tour.sampleProject')), folder('spring', t('backup.tour.sampleChild'), 'other', 'projects'),
    folder('city', t('backup.tour.sampleOther'), 'other', 'projects'),
    folder('other-city', t('backup.tour.sampleOther'), 'other', 'inbox')]
  const range = folderRange({ accountId: 'example', folders: tree.map(f => ({ ...f, selectedByDefault: false, onDemand: false })) }, tree)
  const [ids, setIds] = useState(range.recommended)
  const pick = { range, ids }
  if (step === 'done') return <p role="status">{t('backup.tour.sampleResult', { count: Number(work) + Number(personal) })}</p>
  if (step === 'review') return <>
    {work && <p>{t('backup.tour.sampleWork')} · {selectedPaths(pick).join(' · ')}</p>}
    {personal && <p>{t('backup.tour.samplePop')} · {t('backup.tour.inbox')}</p>}
    <div className="flex flex-wrap gap-2">
      <Button variant="outline" onClick={() => setStep('edit')}>{t('backup.edit.back')}</Button>
      <Button onClick={() => setStep('done')}>{t('backup.tour.tryApply')}</Button>
    </div>
  </>
  return <>
    <p>{t(batch ? 'backup.tour.batchExample' : 'backup.tour.treeOwnHelp')}</p>
    {batch && <div className="flex flex-wrap items-center gap-3">
      <Button size="xs" variant="outline" onClick={() => { setWork(true); setPersonal(true) }}>{t('backup.edit.all')}</Button>
      <label className="flex items-center gap-2"><Checkbox checked={work} onCheckedChange={setWork} />{t('backup.tour.sampleWork')}</label>
      <label className="flex items-center gap-2"><Checkbox checked={personal} onCheckedChange={setPersonal} />{t('backup.tour.samplePop')}</label>
    </div>}
    {work && <>
      <FolderTypes picks={[pick]} onPick={(_, ids) => setIds(ids)} onChange={action => setIds(applyFolders(pick, action))} disabled={false} />
    </>}
    <Button disabled={(!work && !personal) || (work && !ids.length)} onClick={() => setStep('review')}>{t('backup.tour.tryReview')}</Button>
  </>
}
