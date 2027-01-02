import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { selectedPaths } from './folder-range'
import { backupTime } from './date'
import { useGuide } from './tour-state'
import type { RangeRow } from './ranges'
import { signature, type useSubmit } from './use-submit'

export function ConfirmRanges({ state, rows, ready }: {
  state: ReturnType<typeof useSubmit>; rows: RangeRow[]; ready: boolean
}) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const { review, busy, close, confirm } = state
  if (!review) return null
  const { entries, automatic, submitted } = review
  const finished = submitted && !entries.some(e => e.result === 'failed')
  const changed = !finished && (!ready || rows.length !== entries.length || entries.some(({ row, result }) => {
    if (result && result !== 'failed') return false
    const current = rows.find(r => r.key === row.key)
    return !current || signature(row, automatic) !== signature(current, automatic)
  }))
  return <Dialog open onOpenChange={open => { if (!open && !busy) close() }}>
    <DialogContent className="max-h-[85dvh] overflow-y-auto text-sm sm:max-w-lg">
      <DialogTitle>{t(automatic ? 'backup.edit.confirmAuto' : 'backup.edit.confirmOnce')}</DialogTitle>
      <DialogDescription>{t(automatic ? 'backup.edit.safe' : 'backup.manualHint')}</DialogDescription>
      {entries.map(({ row, result }) => {
        const { account, selection, policy, pick, fromNow } = row
        const action = !automatic ? t('backup.edit.once') : !row.changed ? t(policy.state === 'paused' ? 'backup.edit.paused' : 'backup.edit.same') :
          t(policy.state === 'off' ? 'backup.enable' : policy.state === 'paused' ? 'backup.edit.stayPaused' : 'backup.change')
        return <div key={row.key} className="min-w-0 space-y-1 wrap-anywhere">
          <div className="flex flex-wrap items-center justify-between gap-x-2 font-medium">
            <bdi>{account.displayName}</bdi><span className={result === 'failed' ? 'text-destructive' : undefined}>{result && result !== 'same' ? t(`backup.edit.${result}`) : action}</span>
          </div>
          <div className="text-xs text-muted-foreground"><bdi>{account.emailAddress}</bdi> · {fromNow ? t('backup.fromNow') : selection.since ? backupTime(selection.since) : t('backup.allDates')}</div>
          <p className="text-xs">{selectedPaths(pick).join(' · ')}</p>
        </div>
      })}
      {changed && <p role="alert">{t('backup.edit.changed')}</p>}
      {!submitted && <p className="text-xs text-muted-foreground">{t('backup.edit.multiNotice')}</p>}
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="outline" disabled={busy} onClick={close}>{t(finished ? 'backup.edit.done' : 'backup.edit.back')}</Button>
        {!finished && <Button disabled={busy || changed || !!guide} onClick={() => confirm(review)}>
          {t(busy ? 'backup.edit.sending' : submitted ? 'backup.edit.retry' : automatic ? 'backup.edit.confirm' : 'backup.now')}
        </Button>}
      </div>
    </DialogContent>
  </Dialog>
}
