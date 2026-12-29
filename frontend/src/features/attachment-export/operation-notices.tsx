import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { useNotices } from './use-operations'

export function OperationNotices({ open }: { open: (id: string) => void }) {
  const { t } = useTranslation('settings')
  const { notices, dismiss, refresh } = useNotices()
  if (!notices.length) return null
  return <div className="mx-4 mt-2 max-h-36 shrink-0 space-y-1 overflow-auto sm:mx-6">
    {notices.map(({ id, kind, state, jobId, reason, failures }) => <section key={id} className="rounded-lg border bg-muted/40 px-3 py-1.5 text-xs wrap-anywhere">
      <div className="flex flex-wrap items-center gap-2">
        <span role="status" className="flex-1">{t(`exports.${kind}`)} · {t(`exports.${state}`)}</span>
        {jobId && <Button variant="outline" size="xs" onClick={() => { dismiss(id); open(jobId) }}>{t('exports.viewTask')}</Button>}
        {state === 'unknownOutcome' && <Button variant="outline" size="xs" onClick={() => void refresh()}>{t('exports.checkRequest')}</Button>}
        {state !== 'ongoing' && <Button variant="ghost" size="xs" onClick={() => dismiss(id)}>{t('exports.dismissNotice')}</Button>}
      </div>
      {state === 'unknownOutcome' && <p>{t('exports.checkOutcome')}</p>}
      {reason && <p role="alert">{t('exports.' + reason, { defaultValue: t('exports.storage') })}</p>}
      {failures?.map((entry, i) => <p key={i}><bdi>{entry.label}</bdi> · {t('exports.' + entry.reason, { defaultValue: t('exports.storage') })}</p>)}
    </section>)}
  </div>
}
