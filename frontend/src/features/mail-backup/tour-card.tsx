import type { ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Tour, type TourTarget } from '@/components/ui/tour'
import { topics, useGuide } from './tour-state'

export type Step = {
  target?: TourTarget; end?: TourTarget; interactive?: boolean
  title: string; text: string; hint?: string; action?: ReactNode
  next?: () => void; nextLabel?: string; back?: () => void
}

export function TourCard({ steps, total = steps.length }: { steps: Step[]; total?: number }) {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const guide = useGuide()
  if (!guide) return null
  const { position, go, choose, move, close } = guide
  const { topic, menu, resume } = position
  const index = Math.min(position.index, steps.length - 1)
  const step = steps[index]
  if (menu) return <Tour step="menu" title={t('menu')} onClose={close}
    footer={<Button variant="outline" className="w-full" onClick={() => go({ ...position, menu: false })}>{t('return')}</Button>}>
    <div className="flex flex-col gap-1">
      {topics.map(item => <Button key={item} variant={item === topic ? 'secondary' : 'ghost'}
        className="h-auto min-h-9 justify-start text-start whitespace-normal" onClick={() => choose(item)}>
        {t(`${item}Topic`)}
      </Button>)}
    </div>
  </Tour>
  function practice() {
    go({ ...position, index: position.library ? 0 : index, library: undefined, practice: true })
  }
  const last = index + 1 >= total
  return <Tour step={topic + index} target={step.target} end={step.end} interactive={step.interactive} title={step.title} onClose={close}
    footer={<>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
        <Button variant="link" className="h-auto p-0" onClick={() => go({ ...position, menu: true })}>{t('menu')}</Button>
        {topic !== 'cleanup' && <Button variant="link" className="h-auto p-0" onClick={practice}>{t('practice')}</Button>}
        {last && resume && <Button variant="link" className="h-auto p-0" onClick={() => go({ topic: 'basic', ...resume })}>{t('resume')}</Button>}
        {last && total > 1 && <Button variant="link" className="h-auto p-0" onClick={() => choose(topic)}>{t('restart')}</Button>}
      </div>
      <div className="flex flex-wrap items-center gap-1 border-t pt-2">
        <span className="me-auto text-xs text-muted-foreground tabular-nums">{index + 1} / {total}</span>
        {!last && <Button variant="ghost" onClick={close}>{t('skip')}</Button>}
        {index > 0 && <Button variant="outline" onClick={step.back ?? (() => move(index - 1))}>{t('prev')}</Button>}
        <Button onClick={step.next ?? (last ? close : () => move(index + 1))}>{step.nextLabel ?? t(last ? 'done' : 'next')}</Button>
      </div>
    </>}>
    <p>{step.text}</p>
    {step.hint && <p role="status" className="text-xs leading-relaxed text-muted-foreground">{step.hint}</p>}
    {step.action}
    {topic === 'cleanup' && <Button className="w-full" onClick={practice}>{t('practiceCleanup')}</Button>}
  </Tour>
}
