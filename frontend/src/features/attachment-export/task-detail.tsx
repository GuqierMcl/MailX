import { Delayed } from '@/components/ui/delayed'
import { useState } from 'react'
import { useInfiniteQuery, useMutation } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { checkedRequest, useExportKey } from './api'
import { active, ended, state, useChange, validDetail, type Detail, type Job, type Item } from './history'
import { ExportError } from './folders'
import { Removal } from './removal'
import { useFileWrites } from './file-writes'

export function StatusOptions() {
  const { t } = useTranslation('settings')
  return <>{(['queued', 'running', 'cancelling', 'waiting', 'failed', 'unverified', 'shelved', 'done', 'cancelled'] as const).map(value =>
    <option key={value} value={value}>{t(value === 'unverified' ? 'exports.needsCheck' : `exports.${value}`)}</option>)}</>
}

export function JobSummary({ job }: { job: Job }) {
  const { t } = useTranslation('settings')
  const status = state(job)
  const color = job.failed || job.waiting ? 'text-amber-700 dark:text-amber-300' : status === 'done' ? 'text-emerald-700 dark:text-emerald-400' : 'text-muted-foreground'
  return <span className="flex min-w-0 flex-1 flex-col gap-1.5 text-xs">
    <span className="flex flex-wrap items-baseline justify-between gap-x-2 gap-y-1">
      <bdi className="min-w-0 flex-1 text-sm font-medium wrap-anywhere">{job.migration ? t('exports.move') : job.name}</bdi>
      <span className={'font-medium ' + color}>{t(`exports.${status}`)}</span>
    </span>
    <span className="flex flex-wrap justify-between gap-x-2 text-muted-foreground">
      <span className="wrap-anywhere">{t('exports.jobTargets', { attachments: job.attachments, folders: job.folders })} · <bdi>{job.path}{job.folders > 1 && '…'}</bdi></span>
      <time>{new Date(job.created * 1000).toLocaleString()}</time>
    </span>
    <span className="flex flex-wrap justify-between gap-x-2">
      <span>{t('exports.summary', { done: job.done, total: job.total, failed: job.failed, cancelled: job.cancelled })}</span>
      {job.cancelling > 0 && <span>{t('exports.cleaning', { total: job.cancelling })}</span>}
      {job.shelved > 0 && <span className="text-muted-foreground">{t('exports.shelved')} × {job.shelved}</span>}
      {job.unverified > 0 && <span className="text-destructive">{t('exports.needsCheck')} × {job.unverified}</span>}
    </span>
    {active(job) && <span className="flex items-center gap-2 text-muted-foreground">
      <progress className="h-1.5 min-w-0 flex-1 accent-primary" aria-label={t('exports.progress')} value={ended(job)} max={job.total} />
      {t('exports.positions', { ended: ended(job), total: job.total })}
    </span>}
    {job.error && <span className="text-destructive">{t('exports.' + job.error, { defaultValue: t('exports.storage') })}</span>}
    {job.fallback > 0 && <span className="font-medium text-amber-700 dark:text-amber-300">{t('exports.fallback')} × {job.fallback}</span>}
  </span>
}

function Cleanup({ id }: { id: string }) {
  const { t } = useTranslation('settings')
  // Cleanup shares the server's file lock. Read its full scope only after
  // pending writes settle, so a second dialog cannot reuse their old targets.
  const { pending } = useFileWrites()
  const path = 'migrations/' + id + '/cleanup'
  const candidates = useMutation({ networkMode: 'always', retry: false,
    mutationFn: () => checkedRequest<{ id: number; label: string }[]>(path + '-candidates', {}, rows =>
      Array.isArray(rows) && rows.every(row => Number.isSafeInteger(row?.id) && row.id > 0 && typeof row.label === 'string' && !!row.label.trim()) &&
      new Set(rows.map(row => row.id)).size === rows.length) })
  return <>
    <Button disabled={candidates.isPending || pending.length > 0} size="sm" variant="outline" onClick={() => candidates.mutate()}>{t('exports.cleanup')}</Button>
    {candidates.isError && <ExportError error={candidates.error} />}
    {candidates.data && (candidates.data.length ? <Removal targets={candidates.data} path={path} close={candidates.reset} /> : <p role="status">{t('exports.noCleanup')}</p>)}
  </>
}

type Props = { id: string; visible: boolean; canRetry: boolean; back: () => void; locate: (item: Item) => void }
export function TaskDetail({ id, visible, canRetry, back, locate }: Props) {
  const { t } = useTranslation('settings')
  const [filter, setFilter] = useState('')
  const [selection, select] = useState<number[]>([])
  const [review, setReview] = useState<{ action: 'shelve' | 'unshelve'; rows: Item[] }>()
  const change = useChange(() => { select([]); setReview(undefined) })
  const query = useInfiniteQuery({
    queryKey: [...useExportKey(), 'jobs', 'detail', id, filter], enabled: visible, staleTime: 0, gcTime: 0, retry: false,
    initialPageParam: 0,
    queryFn: ({ pageParam, signal }) => checkedRequest<Detail>('jobs/' + id + '?after=' + pageParam + '&status=' + filter, { signal }, data => validDetail(data, id)),
    getNextPageParam: page => page.hasMore ? page.items.at(-1)?.id : undefined,
    refetchInterval: q => q.state.data && active(q.state.data.pages[0].job) ? 5000 : false,
  })
  const job = query.data?.pages[0].job
  const items = query.data?.pages.flatMap(p => p.items) ?? []
  const selected = items.filter(i => selection.includes(i.id))
  const toShelve = selected.filter(item => item.canShelve)
  const toRestore = selected.filter(item => item.status === 'shelved')
  const actionable = (item: Item) => item.cancellable || item.status === 'failed' || item.canShelve || item.status === 'shelved'
  const groups = new Map<string, Item[]>()
  for (const item of items) {
    const group = groups.get(item.attachment) ?? []
    group.push(item)
    groups.set(item.attachment, group)
  }
  function perform(action: 'retry' | 'cancel') {
    change.mutate({ action, id, itemIds: selection.length ? selected.map(i => i.id) : undefined })
  }
  return <div className="space-y-3">
    <div className="flex justify-between gap-2">
      <Button type="button" size="sm" variant="outline" onClick={back}>‹ {t('exports.backJobs')}</Button>
      <Button size="sm" variant="ghost" disabled={query.isFetching} onClick={() => void query.refetch()}>{t('exports.refresh')}</Button>
    </div>
    {query.isError && <ExportError error={query.error} />}
    {query.isPending && <Delayed><p role="status">{t('exports.loading')}</p></Delayed>}
    {job && <>
      <div className="space-y-3 rounded-xl border bg-background p-3">
        <JobSummary job={job} />
        {job.hidden && <p>{t('exports.hiddenTasks')}</p>}
        {visible && !job.hidden && job.migration && !active(job) && job.done > 0 && <Cleanup id={id} />}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <select className="h-8 rounded-lg border bg-background px-2" value={filter} disabled={change.isPending} aria-label={t('exports.allPositions')}
          onChange={e => { select([]); setFilter(e.target.value) }}>
          <option value="">{t('exports.allPositions')}</option>
          <option value="attention">{t('exports.attention')}</option>
          <StatusOptions />
        </select>
        {selection.length > 0 && <Button size="xs" variant="ghost" disabled={change.isPending} onClick={() => select([])}>{t('exports.selectedItems', { total: selected.length })} ×</Button>}
        {!!toShelve.length && <Button size="sm" variant="outline" disabled={change.isPending}
          onClick={() => setReview({ action: 'shelve', rows: toShelve })}>{t('exports.shelveSelected', { total: toShelve.length })}</Button>}
        {!!toRestore.length && <Button size="sm" variant="outline" disabled={change.isPending}
          onClick={() => setReview({ action: 'unshelve', rows: toRestore })}>{t('exports.unshelveSelected', { total: toRestore.length })}</Button>}
        {!job.hidden && job.failed > 0 && <Button size="sm" disabled={!canRetry || change.isPending || (!!selection.length && !selected.some(i => i.status === 'failed'))}
          onClick={() => perform('retry')}>{t(selection.length ? 'exports.retrySelected' : 'exports.retryEntire')}</Button>}
        {job.cancellable > 0 && <Button size="sm" variant="outline" disabled={change.isPending || (!!selection.length && !selected.some(i => i.cancellable))}
          onClick={() => perform('cancel')}>{t(selection.length ? 'exports.cancelSelected' : 'exports.cancelEntire')}</Button>}
      </div>
      {!canRetry && job.failed > 0 && <p>{t('exports.retryDisabled')}</p>}
      {change.isError && !review && <ExportError error={change.error} />}
      {visible && review && <Dialog open onOpenChange={open => { if (!open && !change.isPending) setReview(undefined) }}>
        <DialogContent>
          <DialogTitle>{t(review.action === 'shelve' ? 'exports.shelveSelected' : 'exports.unshelveSelected', { total: review.rows.length })}</DialogTitle>
          <DialogDescription>{t(review.action === 'shelve' ? 'exports.shelveHint' : 'exports.unshelveHint')}</DialogDescription>
          <ul className="max-h-48 overflow-y-auto wrap-anywhere">
            {review.rows.map(item => <li key={item.id}><bdi className="select-text">{item.path}/{item.name}</bdi></li>)}
          </ul>
          {change.isError && <ExportError error={change.error} />}
          <DialogFooter>
            <Button variant="outline" disabled={change.isPending} onClick={() => setReview(undefined)}>{t('exports.cancel')}</Button>
            <Button disabled={change.isPending} onClick={() => change.mutate({ action: review.action, id, itemIds: review.rows.map(i => i.id) })}>
              {t(review.action === 'shelve' ? 'exports.confirmShelve' : 'exports.confirmUnshelve')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>}
      {!items.length && <p>{t('exports.noPositions')}</p>}
      {Array.from(groups, ([attachment, rows]) => <section key={attachment} className="rounded-xl border bg-background px-3">
        <h4 className="py-2 font-medium wrap-anywhere"><bdi>{rows[0].originalName}</bdi></h4>
        {rows.map(item => <div key={item.id} className="flex flex-wrap items-center gap-2 border-t py-2">
          <label className="flex min-w-0 flex-1 items-start gap-2">
            {!job.hidden && actionable(item) && <input type="checkbox" disabled={change.isPending} className="mt-0.5 size-4 shrink-0 accent-primary" checked={selection.includes(item.id)}
              onChange={e => select(e.target.checked ? [...selection, item.id] : selection.filter(v => v !== item.id))} />}
            <span className="flex min-w-0 flex-col gap-1 wrap-anywhere">
              <bdi className="select-text">{item.path}/{item.name}</bdi>
              {item.oldPath && <span>{t('exports.oldLocation')} · <bdi className="select-text">{item.oldPath}/{item.oldName}</bdi></span>}
              <span className={item.error ? 'text-destructive' : 'text-muted-foreground'}>
                {item.status === 'cancelling' && item.error && t('exports.cancelling') + ' · '}
                {t('exports.' + (item.error || item.kind || item.status), { defaultValue: t('exports.storage') })}
                {item.unverified && item.error !== 'unverified' && ' · ' + t('exports.needsCheck')}
                {item.status === 'done' && !item.location && ' · ' + t('exports.removedLocation')}
              </span>
            </span>
          </label>
          {item.canShelve && !selection.length && <Button size="xs" variant="outline" disabled={change.isPending}
            onClick={() => setReview({ action: 'shelve', rows: [item] })}>{t('exports.shelve')}</Button>}
          {item.status === 'shelved' && !selection.length && <Button size="xs" variant="outline" disabled={change.isPending}
            onClick={() => setReview({ action: 'unshelve', rows: [item] })}>{t('exports.unshelve')}</Button>}
          {item.location && <Button variant="ghost" size="xs" onClick={() => locate(item)}>{t('exports.showFile')}</Button>}
        </div>)}
      </section>)}
      {query.hasNextPage && <Button size="sm" variant="outline" disabled={query.isFetching} onClick={() => void query.fetchNextPage({ cancelRefetch: false })}>{t('exports.loadMore')}</Button>}
    </>}
  </div>
}
