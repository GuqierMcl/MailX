import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from '@/components/ui/dialog'
import { useSubmission, type useSubmissionState } from './use-submission'

export function UnconfirmedSubmission({ state }: { state: ReturnType<typeof useSubmissionState> }) {
  const { t } = useTranslation('settings')
  const { review, show, isPending, run } = useSubmission(state)
  if (!review) return null
  return <Dialog open onOpenChange={open => { if (!open) show(undefined) }}>
    <DialogContent>
      <DialogTitle>{t('exports.notConfirmed')}</DialogTitle>
      <DialogDescription>{t('exports.uncertainHint')}</DialogDescription>
      <div className="max-h-40 space-y-2 overflow-auto wrap-anywhere text-sm">
        <p><bdi>{review.labels.join(' · ')}</bdi></p>
        <p><bdi>{review.paths.join(' · ')}</bdi></p>
        <code className="select-text text-xs text-muted-foreground">{review.payload.requestId}</code>
      </div>
      <DialogFooter>
        <Button variant="ghost" onClick={() => show(undefined)}>{t('exports.later')}</Button>
        <Button variant="outline" disabled={isPending} onClick={() => void run(review, true)}>{t('exports.checkRequest')}</Button>
        <Button disabled={isPending} onClick={() => void run(review, false)}>{t('exports.retryRequest')}</Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>
}
