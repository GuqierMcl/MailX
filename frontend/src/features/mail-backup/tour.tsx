import { type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { HelpCircleIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { TourCard, type Step } from './tour-card'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { BackupPolicy, BackupPreview, BackupSource } from '@/lib/mail-backup'
import type { TourTarget } from '@/components/ui/tour'
import { coverageCounts } from './coverage-counts'
import { useGuide } from './tour-state'

export function TourButton({ trigger, start }: { trigger: Ref<HTMLButtonElement>; start: () => void }) {
  const { t } = useTranslation('mail')
  return <Tooltip>
    <TooltipTrigger ref={trigger} render={<Button variant="ghost" onClick={start} aria-label={t('backup.tour.open')}
      className="ms-auto text-muted-foreground" />}>
      <HugeiconsIcon icon={HelpCircleIcon} aria-hidden />
      <span className="max-[420px]:hidden">{t('backup.tour.open')}</span>
    </TooltipTrigger>
    <TooltipContent className="min-[421px]:hidden">{t('backup.tour.open')}</TooltipContent>
  </Tooltip>
}

export type TourFacts = {
  source?: BackupSource
  multiple?: boolean
  batch?: boolean
  automatic?: boolean
  custom?: boolean
  history?: boolean
  mirror?: boolean
  policy?: BackupPolicy
  fromNow?: boolean
  preview?: BackupPreview
  status?: 'empty' | 'loading' | 'error' | 'sync' | 'lost' | 'choose' | 'date' | 'now' | 'stale' | 'destination'
}

export function BackupTour({ source, multiple, batch, automatic, custom, history, mirror, policy, fromNow, preview, status }: TourFacts) {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const guide = useGuide()
  if (!guide || guide.position.practice) return null
  const { position, anchors, choose, go } = guide
  const { topic, auto } = position
  const browse = source && source.copies > 0 ? () => choose('find', 1, source.sourceId + '/' + source.sourceVersion) : undefined
  if (position.library) return <TourCard steps={[{ title: t('findTitle'), text: t('stale'), next: () => choose('find'), nextLabel: t('restart') }]} />
  const unavailable = history ? t('past') : status && !policy ? t(status) : undefined
  const warning = unavailable ?? (status && t(status))
  const counts = preview && coverageCounts(preview)
  const report = counts && preview && counts.total ? t('report', { ...counts, ...preview }) : t(counts?.unknown ? 'uncertain' : 'none')
  const showAuto = fromNow || (auto ?? automatic)
  const policyTarget = automatic && !batch && policy && policy.state !== 'off' ? anchors.policy : anchors.mode
  const customTarget = custom ? anchors.custom : anchors.folders
  const date = { target: anchors.mode, end: anchors.dates, interactive: true, title: t('dateTitle'), text: t('dateHelp'), hint: warning ?? t('autoNow') }
  const range = { target: anchors.folders, interactive: true, title: t('rangeTitle'), text: t('range'),
    hint: warning ?? t(batch ? 'batchMatching' : mirror ? 'mirror' : 'pop') }
  const library = { target: anchors.library, interactive: !!browse, title: t('findTitle'), text: t('find'),
    hint: browse ? t('copies', { count: source?.copies }) : t('first') }
  const tasks = { target: source?.latestRun ? anchors.tasks : anchors.library, interactive: !!source?.latestRun }
  const prefetch = mirror ? anchors.prefetch : anchors.cache
  const steps: Step[] = (() => {
    switch (topic) {
      case 'basic': return [
        { target: anchors.source, interactive: true, title: t('sourceTitle'), text: t('source'), hint: unavailable ?? t(multiple ? 'switch' : 'single') },
        date, range,
        { target: preview || batch ? anchors.coverage : anchors.dates, interactive: !!preview, title: t('coverageTitle'),
          text: warning ?? (batch ? t('batchCoverage') : report), hint: warning || batch || (counts && !counts.total && counts.unknown) ? undefined : t(counts?.unknown ? 'uncertain' : 'coverage') },
        { target: showAuto ? anchors.auto : anchors.once, title: t('modeTitle'), text: t(batch ? 'batchReview' : showAuto ? 'auto' : 'once'),
          hint: warning ?? (policy && t(policy.state)), action: !fromNow && <Button variant="link" className="h-auto p-0"
            onClick={() => go({ ...position, auto: !showAuto })}>{t(showAuto ? 'seeOnce' : 'seeAuto')}</Button> },
        { ...library, action: browse && <Button variant="outline" onClick={browse}>{t('practiceSearch')}</Button> },
      ]
      case 'batch': return [
        { target: anchors.source, interactive: true, title: t('batchStart'), text: t('batchSelect'), hint: multiple ? t('batchKeep') : t('batchOne') },
        { ...date, text: t('batchKeep') },
        { ...range, title: t('batchTypes'), text: t('batchMatching'), hint: t('treeNote') },
        { target: batch ? anchors.details : anchors.source, interactive: true, title: t('batchDetail'), text: t(batch ? 'batchOverride' : 'batchSelect') },
        { target: anchors.auto, title: t('batchCheck'), text: t('batchReview'), hint: t('batchRetry') },
      ]
      case 'folders': return [
        { ...range, hint: t('treeNote') },
        { target: customTarget, interactive: true, title: t('treeTitle'), text: t(custom ? 'treeHelp' : 'detailPop') },
        { target: customTarget, interactive: true, title: t('treeOwn'), text: t('treeOwnHelp'), hint: t('batchMatching') },
      ]
      case 'automatic': return [
        date, { ...range, text: t('autoRange'), hint: warning ?? t('autoNow') },
        { target: anchors.auto, title: t('applyTitle'), text: t('auto'), hint: warning ?? (policy && t(policy.state)) },
        { target: policyTarget, title: t('pauseTitle'), text: t('pause'), hint: unavailable ?? t('saved') },
        { target: policyTarget, interactive: true, title: t('recheckTitle'), text: t('recheck'), hint: t('keep') },
      ]
      case 'find': return browse ? [{ ...library, next: browse, nextLabel: t('enter') }] : [library]
      case 'tasks': return [
        { ...tasks, title: t('tasksTopic'), text: t('tasks'), hint: !source?.latestRun ? t('noTasks') : t('progress') },
        { ...tasks, title: t('whyTitle'), text: t('why'), hint: t('missing') },
        { ...tasks, title: t('retryTitle'), text: t('retry'), hint: t('cancel') },
      ]
      case 'cleanup': return [{ target: anchors.cleanup, title: t('cleanupTopic'), text: t('cleanup'), hint: t('cleanupRisk') }]
      case 'cache': return [
        { target: anchors.cache, title: t('cacheTopic'), text: t('cache'), hint: t(mirror ? 'cacheRange' : 'noCache') },
        { target: prefetch, title: t('prefetchTitle'), text: t('prefetch'), hint: t('space') },
        { target: anchors.clear, title: t('clearTitle'), text: t('clear'), hint: t('clearFolder') },
      ]
      case 'history': return [
        { target: anchors.source, interactive: true, title: t('historyTopic'), text: t('history'), hint: t('before') },
        { target: status === 'destination' ? anchors.destination : anchors.source, title: t('continueTitle'), text: t('continue'), hint: t('new') },
        { target: anchors.library, title: t('pastTitle'), text: t('pastInfo'), hint: t('reset') },
      ]
    }
  })()
  return <TourCard steps={steps} total={topic === 'find' && browse ? 5 : steps.length} />
}

export function LibraryTour({ list, state, folder, back }: {
  list: TourTarget; state?: 'error' | 'loading' | 'noResults'; folder: boolean; back: (step: number) => void
}) {
  const { t } = useTranslation('mail', { keyPrefix: 'backup.tour' })
  const guide = useGuide()
  if (!guide) return null
  const { anchors } = guide
  return <TourCard steps={[
    { title: t('findTitle'), text: t('find') },
    { target: anchors.search, interactive: true, title: t('searchTitle'), text: t('search'), hint: t('inclusive'), next: () => anchors.search.current?.requestSubmit(), nextLabel: t('viewList') },
    { target: list, interactive: true, title: t('readTitle'), text: t(state ?? 'read'), hint: t('safeRead'),
      next: () => back(4), nextLabel: t('seeExport') },
    { target: anchors.reader, interactive: true, title: t('emlTitle'), text: t('eml'), hint: t('encrypted'),
      back: () => back(2), next: () => back(4), nextLabel: t('seeExport') },
    { target: folder ? anchors.exports : anchors.folder, interactive: !folder, title: t('mboxTitle'), text: t('mbox'), hint: t(folder ? 'handoff' : 'needFolder'), back: () => back(2) },
  ]} />
}
