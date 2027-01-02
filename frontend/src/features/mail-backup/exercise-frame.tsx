import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Tour } from '@/components/ui/tour'
import type { ExerciseProps } from './practice-tour'

export function ExerciseFrame({ close, leave, restart, title, children, page = 1, total = 1, next, prev, label, disabled }: ExerciseProps & {
  title: string; children: ReactNode; page?: number; total?: number; next?: () => void; prev?: () => void; label?: string; disabled?: boolean
}) {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  return <Tour wide step={'example' + page} title={title} onClose={close} footer={
    <div className="flex flex-wrap items-center gap-2 border-t pt-3">
      <Button variant="ghost" size="sm" onClick={() => leave(true)}>{t('menu')}</Button>
      <Button variant="link" size="sm" className="me-auto px-0" onClick={restart}>{t('restart')}</Button>
      {prev && <Button variant="outline" onClick={prev}>{t('prev')}</Button>}
      <Button onClick={next ?? (() => leave(false))} disabled={disabled}>{label ?? t(next ? 'next' : 'leave')}</Button>
    </div>}>
    <div className="sticky -top-4 z-10 flex items-center justify-between gap-2 rounded-md bg-muted px-2.5 py-2 text-xs font-medium">
      {t('example')}{total > 1 && <span className="shrink-0 tabular-nums">{page} / {total}</span>}
    </div>
    <div className="space-y-3 text-sm">{children}</div>
  </Tour>
}
