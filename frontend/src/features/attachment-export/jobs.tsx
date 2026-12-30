import { Delayed } from '@/components/ui/delayed'
import { useRef, useState, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { type Folder, checkedRequest, useExportKey, useJobSummary } from './api'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { active, filters, useChange, validTaskPage, type Item, type TaskPage } from './history'
import { JobSummary, StatusOptions, TaskDetail } from './task-detail'
import { ExportError } from './folders'

function day(seconds: number) {
  const date = new Date(seconds * 1000)
  const start = new Date()
  start.setHours(0, 0, 0, 0)
  if (date >= start) return 'today'
  const monday = new Date(start)
  monday.setDate(start.getDate() - (start.getDay() + 6) % 7)
  start.setDate(start.getDate() - 1)
  if (date >= start) return 'yesterday'
  return date >= monday ? 'thisWeek' : 'earlier'
}

type Props = {
  visible: boolean; folder?: Folder; jobId?: string; canRetry: boolean
  open: (id?: string) => void; clear: () => void; back: () => void; locate: (item: Item) => void
}

export function Jobs({ visible, jobId, open, locate, ...props }: Props) {
  return <>
    <div hidden={!!jobId} className="h-full scroll-pt-24 overflow-y-auto px-4 pb-6 sm:px-6">
      <History {...props} visible={visible && !jobId} open={open} />
    </div>
    {jobId && <div className="h-full overflow-y-auto px-4 pt-3 pb-6 sm:px-6" key={jobId}>
      <TaskDetail id={jobId} visible={visible} canRetry={props.canRetry} back={() => open()} locate={locate} />
    </div>}
  </>
}

function PageSelection({ page, total, selected, disabled, onSelect, children }: {
  page: number; total: number; selected: number; disabled: boolean; onSelect: (all: boolean) => void; children: ReactNode
}) {
  const { t } = useTranslation('settings')
  // The canvas covers scrolling tasks behind the rounded corners and fades below the bar.
  return <div className="sticky top-0 z-10 -mt-1.5 mb-1 bg-(--settings-canvas) pt-1.5 pb-2
    after:pointer-events-none after:absolute after:inset-x-0 after:top-full after:h-[9px] after:bg-linear-to-b after:from-(--settings-canvas) after:to-transparent">
    <div data-selected={selected > 0} className="flex min-h-11 flex-wrap items-center justify-between gap-x-3 gap-y-1.5 rounded-xl border px-3 py-2 shadow-xs
      border-foreground/9 bg-[color-mix(in_oklab,var(--settings-canvas)_94%,var(--foreground))]
      data-[selected=true]:border-(--mail-selection-accent)/36 data-[selected=true]:bg-[color-mix(in_oklab,var(--mail-selection-accent)_14%,var(--background))]">
      <div className="flex items-center gap-3">
        <label className="flex cursor-pointer items-center gap-3 font-medium has-disabled:cursor-default">
          <input type="checkbox" className="size-4 accent-primary" disabled={disabled} checked={selected === total}
            ref={input => { if (input) input.indeterminate = selected > 0 && selected < total }}
            onChange={e => onSelect(e.target.checked)} />
          {t('exports.selectPage')}
        </label>
        {selected > 0 && <span role="status" className="tabular-nums">{t('exports.selectedTasks', { total: selected })}</span>}
      </div>
      {selected > 0
        ? <div className="ml-auto flex max-w-full items-stretch justify-end gap-1.5
            [&_button]:h-auto [&_button]:min-h-6 [&_button]:shrink [&_button]:whitespace-normal [&_button]:px-1.5 [&_button]:py-0.5 [&_button]:leading-tight">
            {children}
          </div>
        : <span className="text-muted-foreground tabular-nums">{t('exports.pageTasks', { page, total })}</span>}
    </div>
  </div>
}

const groups = { '': 'allTasks', active: 'activity', attention: 'attention', finished: 'finished', shelved: 'shelved', hidden: 'hiddenTasks' } as const
function History({ visible, folder, canRetry, clear, back, open }: Omit<Props, 'jobId' | 'locate'>) {
  const { t } = useTranslation(['settings', 'mail'])
  const [stack, setStack] = useState<string[]>([])
  const [group, setGroup] = useState('')
  const [search, setSearch] = useState('')
  const [latest, setLatest] = useState<string | null>()
  const [selection, select] = useState<string[]>([])
  const [hiding, hide] = useState<string[]>()
  const [account, setAccount] = useState('')
  const form = useRef<HTMLFormElement>(null)
  const change = useChange(() => { hide(undefined); select([]) })
  const summary = useJobSummary(visible)
  const hidden = group === 'hidden'
  const params = new URLSearchParams(search)
  if (hidden) params.set('hidden', 'true')
  else params.set('group', group)
  if (folder) params.set('folderId', folder.id)
  params.set('cursor', stack.at(-1) ?? '')
  const jobs = useQuery({
    queryKey: [...useExportKey(), 'jobs', 'list', params.toString()], enabled: visible, staleTime: 0, retry: false, gcTime: 0,
    queryFn: ({ signal }) => checkedRequest<TaskPage>('jobs?' + params, { signal }, validTaskPage),
    refetchInterval: query => query.state.data?.items.some(active) ? 5000 : false,
  })
  const rows = jobs.data?.items ?? []
  const attention = jobs.data?.attention
  const selected = rows.filter(j => selection.includes(j.id))
  const ids = selected.map(j => j.id)
  const toHide = selected.filter(j => !active(j) && !j.pending && !j.unverified)
  const next = jobs.data?.next
  function page(cursors: string[]) {
    if (!stack.length && cursors.length) setLatest(summary.data?.latest)
    setStack(cursors); select([])
    form.current?.parentElement?.parentElement?.scrollTo?.(0, 0)
  }
  function reset() {
    form.current?.reset(); setAccount(''); setGroup(''); setSearch(''); page([]); clear()
  }
  return <div className="space-y-3 pt-3">
    {folder && <div className="flex flex-wrap items-center gap-2">
      <Button size="xs" variant="outline" onClick={back}>‹ {t('exports.backFolders')}</Button>
      <bdi className="wrap-anywhere">{folder.path}</bdi>
    </div>}
    <div className="flex flex-wrap items-center gap-1">
      {(Object.keys(groups) as (keyof typeof groups)[]).map(value => <Button key={value} size="sm" className="px-2 text-xs" variant={value === group ? 'default' : 'ghost'}
        aria-pressed={value === group} onClick={() => { setGroup(value); page([]) }}>
        {t(`exports.${groups[value]}`)}
        {value === 'attention' && attention !== undefined && <span className={group === 'attention' ? 'text-primary-foreground' : attention ? 'text-amber-700 dark:text-amber-300' : 'text-muted-foreground'}>{attention}</span>}
      </Button>)}
      <Button size="xs" variant="outline" className="ml-auto" disabled={jobs.isFetching} onClick={() => { void jobs.refetch(); void summary.refetch() }}>{t('exports.refresh')}</Button>
    </div>
    <form ref={form} className="space-y-2" onSubmit={e => { e.preventDefault(); setSearch(filters(e.currentTarget)); page([]) }}>
      <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] gap-2">
        <Input type="search" name="name" aria-label={t('exports.filterFile')} placeholder={t('exports.filterFile')} />
        <Input type="search" name="folder" aria-label={t('exports.filterFolder')} placeholder={t('exports.filterFolder')} />
        <Button type="submit" size="sm" variant="outline">{t('exports.search')}</Button>
      </div>
      <details className="text-muted-foreground">
        <summary className="w-fit cursor-pointer py-1">{t('exports.filters')}</summary>
        <div className="mt-2 grid grid-cols-2 items-end gap-2 text-foreground sm:grid-cols-3 [&_select]:h-8 [&_select]:truncate [&_select]:rounded-lg [&_select]:border [&_select]:bg-background [&_select]:px-2">
          <select name="account" value={account} onChange={e => setAccount(e.target.value)} aria-label={t('exports.account')}>
            <option value="">{t('exports.account')}</option>
            {account && !jobs.data?.accounts.some(a => a.id === account) && <option value={account}>{account}</option>}
            {jobs.data?.accounts.map(a => <option key={a.id} value={a.id}>{a.local ? t('mail:localFolders') : a.name || a.id}</option>)}
          </select>
          <select name="migration" aria-label={t('exports.anyType')}>
            <option value="">{t('exports.anyType')}</option><option value="false">{t('exports.normal')}</option><option value="true">{t('exports.move')}</option>
          </select>
          <select name="status" aria-label={t('exports.allStates')}><option value="">{t('exports.allStates')}</option><StatusOptions /></select>
          <label>{t('exports.since')}<Input type="date" name="since" /></label>
          <label>{t('exports.until')}<Input type="date" name="until" /></label>
          <Button type="submit" size="sm" variant="outline">{t('exports.search')}</Button>
        </div>
      </details>
    </form>
    {(search || folder || group) && <Button variant="outline" size="xs" onClick={reset}>{t('exports.clearFilters')} ×</Button>}
    {!!stack.length && latest && summary.data?.latest !== latest && <Button variant="outline" size="xs" onClick={() => page([])}>{t('exports.newTasks')}</Button>}
    {jobs.isError && <ExportError error={jobs.error} />}
    {jobs.isPending && <Delayed><p role="status">{t('exports.loading')}</p></Delayed>}
    {jobs.isSuccess && !rows.length && <p className="rounded-xl border px-3 py-8 text-center text-sm text-muted-foreground">
      {t(search || group || folder || stack.length ? 'exports.noResults' : 'exports.noJobs')}</p>}
    {!!rows.length && <PageSelection page={stack.length + 1} total={rows.length} selected={ids.length} disabled={change.isPending}
      onSelect={all => select(all ? rows.map(job => job.id) : [])}>
      {hidden ? <Button size="sm" disabled={change.isPending} onClick={() => change.mutate({ action: 'restore', ids })}>{t('exports.restoreJobs')}</Button> : <>
        <Button size="sm" variant="outline" disabled={change.isPending || !canRetry || !selected.some(j => j.failed)} onClick={() => change.mutate({ action: 'retry', ids })}>{t('exports.retryJob')}</Button>
        <Button size="sm" variant="outline" disabled={change.isPending || !selected.some(j => j.cancellable)} onClick={() => change.mutate({ action: 'cancel', ids })}>{t('exports.cancelJob')}</Button>
        <Button size="sm" variant="outline" disabled={change.isPending || !toHide.length} onClick={() => hide(toHide.map(j => j.id))}>{t('exports.hideJobs')}</Button>
      </>}
    </PageSelection>}
    {change.isError && !hiding && <ExportError error={change.error} />}
    {hiding && <Dialog open onOpenChange={value => { if (!value && !change.isPending) hide(undefined) }}>
      <DialogContent><DialogTitle>{t('exports.confirmHide', { total: hiding.length })}</DialogTitle>
        <DialogDescription>{t('exports.hideHint')}
          {ids.length > hiding.length && ' ' + t('exports.skippedHide', { total: ids.length - hiding.length })}
          {selected.some(job => hiding.includes(job.id) && job.migration) && ' ' + t('exports.hideMigration')}</DialogDescription>
        {change.isError && <ExportError error={change.error} />}
        <DialogFooter>
          <Button disabled={change.isPending} variant="outline" onClick={() => hide(undefined)}>{t('exports.cancel')}</Button>
          <Button disabled={change.isPending} onClick={() => change.mutate({ action: 'hide', ids: hiding })}>{t('exports.hideJobs')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>}
    {rows.map((job, index) => <div key={job.id}>
      {(!index || day(rows[index - 1].created) !== day(job.created)) && <h3 className="mb-2 font-medium text-muted-foreground">{t(`exports.${day(job.created)}` as const)}</h3>}
      <div className="flex items-start rounded-xl border bg-background hover:border-primary/40 has-checked:border-(--mail-selection-accent)/40 has-checked:bg-(--mail-pick)">
        <label className="p-3 pr-0"><input type="checkbox" className="size-4 accent-primary" disabled={change.isPending} checked={selection.includes(job.id)} aria-label={t('exports.selectTask') + ' ' + job.name}
          onChange={e => select(e.target.checked ? [...selection, job.id] : selection.filter(id => id !== job.id))} /></label>
        <button type="button" className="flex min-w-0 flex-1 gap-2 rounded-xl p-3 text-left focus-visible:ring-2 focus-visible:ring-ring" onClick={() => open(job.id)}>
          <JobSummary job={job} /><span aria-hidden className="self-center text-lg text-muted-foreground">›</span>
        </button>
      </div>
    </div>)}
    {(!!stack.length || next) && <div className="flex items-center justify-between gap-2">
      <Button size="xs" variant="outline" disabled={!stack.length} onClick={() => page(stack.slice(0, -1))}>{t('exports.prev')}</Button>
      <span>{t('exports.pageNumber', { page: stack.length + 1 })}</span>
      <Button size="xs" variant="outline" disabled={!next} onClick={() => next && page([...stack, next])}>{t('exports.next')}</Button>
    </div>}
    <p className="text-muted-foreground">{t('exports.jobHint')} {t('exports.recentHint')}</p>
  </div>
}
