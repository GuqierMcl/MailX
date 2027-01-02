import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { backupTime } from './date'
import type { BackupRun, BackupSource, MailBackupClient } from '@/lib/mail-backup'
import { BackupError, BackupSelect } from './controls'
import { useGuide } from './tour-state'
import { Button } from '@/components/ui/button'

function active(run: BackupRun) {
  return run.state === 'registering' || run.state === 'running'
}
type HistoryProps = { api: MailBackupClient; source?: BackupSource; selected?: string; select: (id: string) => void }

export function LatestRun({ api, id }: { api: MailBackupClient; id: string }) {
  const { t } = useTranslation('mail')
  const { data } = useQuery({ queryKey: ['mail-backup', 'run', id], queryFn: () => api.run(id) })
  return data && <span className="block">{t('backup.latest', { status: t(`backup.state.${data.state}`) })}</span>
}

export function RunHistory({ api, source, selected, select }: HistoryProps) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const binding = source && { collectionId: source.collectionId, sourceId: source.sourceId, version: source.sourceVersion }
  const list = useInfiniteQuery({
    queryKey: ['mail-backup', 'runs', binding], enabled: !!binding && !!source?.latestRun,
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => binding ? api.runs(binding, pageParam) : [],
    getNextPageParam: page => page.length === 25 ? page.at(-1)?.id : undefined,
    refetchInterval: 30_000,
  })
  const items = list.data?.pages.flat() ?? []
  const current = selected ?? items[0]?.id ?? source?.latestRun
  return <div ref={guide?.anchors.tasks} className="min-w-0 space-y-3">
    {list.isError && <BackupError retry={() => void list.refetch()} />}
    {!!items.length && <div className="flex flex-wrap items-end gap-2 text-xs">
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <BackupSelect label={t('backup.taskHistory')} value={current} onChange={select} options={[
          ...(current && !items.some(r => r.id === current) ? [{ value: current, label: t('backup.selectedTask') }] : []),
          ...items.map(r => ({ value: r.id, label: [backupTime(r.createdAt), t(r.automatic ? 'backup.auto' : 'backup.manualTask'), t(`backup.state.${r.state}`)].join(' · ') })),
        ]} />
      </div>
      {list.hasNextPage && <Button size="xs" variant="outline" disabled={list.isFetchingNextPage} onClick={() => void list.fetchNextPage()}>{t('backup.olderTasks')}</Button>}
    </div>}
    {current && <Progress key={current} api={api} id={current} />}
  </div>
}

export function Progress({ api, id }: { api: MailBackupClient; id: string }) {
  const guide = useGuide()
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const queryKey = ['mail-backup', 'run', id]
  const status = useQuery({ queryKey, queryFn: () => api.run(id), staleTime: 0,
    refetchInterval: q => q.state.data && active(q.state.data) ? 1500 : false })
  const run = status.data
  const cancel = useMutation({ mutationFn: () => api.cancel(id), onSuccess: result => cache.setQueryData(queryKey, result) })
  const retry = useMutation({ mutationFn: () => api.retry(id), onError: () => void status.refetch(), onSuccess: result => cache.setQueryData(queryKey, result) })
  const failures = useInfiniteQuery({
    queryKey: ['mail-backup', 'failures', id, run?.version], enabled: !!run && !!(run.waiting || run.failed || run.unknownDate || run.stopped),
    initialPageParam: '', queryFn: ({ pageParam }) => api.failures(id, pageParam),
    getNextPageParam: page => page.length === 100 ? page[99].id : undefined,
  })
  if (status.isError) return <BackupError retry={() => void status.refetch()} />
  if (!run) return null
  return <div className="space-y-1 text-xs leading-relaxed">
    <div className="flex items-center justify-between gap-2">
      <strong role="status">{t(`backup.state.${run.state}`)}</strong>
      {active(run) && !run.automatic && <Button size="xs" variant="outline" disabled={!!guide || cancel.isPending} onClick={() => cancel.mutate()}>{t('backup.cancel')}</Button>}
    </div>
    <p>{t('backup.taskSummary', run)}</p>
    <details><summary className="cursor-pointer text-muted-foreground">{t('backup.taskDetails')}</summary>
      <p>{t('backup.progress', run)}</p>
    </details>
    {run.registered > run.saved && <strong>{t('backup.inProgress', { missing: run.registered - run.saved, waiting: run.waiting })}</strong>}
    {run.retryAt && !run.retryAt.startsWith('9999') && <p>{t('backup.retryAt', { stamp: backupTime(run.retryAt) })}</p>}
    {run.retryBlockedReason && <p className="text-muted-foreground">{t(`backup.retryBlocked.${run.retryBlockedReason}`)}</p>}
    {!run.retryBlockedReason && run.retryable > 0 && (run.state === 'running' || run.state === 'partial') && <Button size="xs" variant="outline" disabled={!!guide || retry.isPending} onClick={() => retry.mutate()}>{t('backup.retry')}</Button>}
    {!!(run.waiting || run.failed || run.unknownDate || run.stopped || run.receptionGaps) && <p>{t('backup.problems', run)}</p>}
    {(cancel.isError || retry.isError || failures.isError) && <BackupError />}
    {failures.data && <details>
      <summary className="cursor-pointer">{t('backup.reasons')}</summary>
      <ul className="max-h-40 overflow-auto">{failures.data.pages.flat().map(f => <li className="select-text wrap-anywhere" key={f.id}><bdi>{f.folder}</bdi> · {t('backup.failure.' + f.reason, { defaultValue: t('backup.failure.unavailable') })}</li>)}</ul>
      {failures.hasNextPage && <Button variant="ghost" size="xs" onClick={() => void failures.fetchNextPage()}>{t('backup.more')}</Button>}
    </details>}
  </div>
}
