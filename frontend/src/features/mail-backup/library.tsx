import { useLayoutEffect, useRef, useState } from 'react'
import { useInfiniteQuery, useMutation, useQuery } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Input } from '@/components/ui/input'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { formatSize } from '@/features/mail/format'
import type { BackupCursor, BackupDownload, BackupQuery, BackupSource } from '@/lib/mail-backup'
import type { BackupHost } from './manager'
import { LibraryFolders } from './library-folders'
import type { FolderRange } from './folder-range'
import { backupTime, dayBoundary } from './date'
import { BackupError, DateField } from './controls'
import { useGuide } from './tour-state'
import { LibraryTour } from './tour'
import { useBackupSelection } from './use-backup-selection'
import { Reader } from './reader'

export function Library({ client, api, source, sourceRange, close }: BackupHost & {
  source: BackupSource; sourceRange?: FolderRange; close: () => void
}) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const [folder, setFolder] = useState('')
  const [text, setText] = useState('')
  const [since, setSince] = useState('')
  const [until, setUntil] = useState('')
  const [filter, setFilter] = useState<Pick<BackupQuery, 'text' | 'since' | 'until'>>({})
  const listElement = useRef<HTMLDivElement>(null)
  const returnTo = useRef<{ button: HTMLButtonElement; top: number } | null>(null)
  const { collectionId, sourceId, sourceVersion } = source
  const base = { collectionId, sourceId, sourceVersion, folderId: folder || undefined }
  const query = { ...base, ...filter }
  const list = useInfiniteQuery({ queryKey: ['mail-backup', 'library', query], staleTime: 0,
    queryFn: ({ pageParam }) => api.library(query, pageParam), initialPageParam: null as BackupCursor | null,
    getNextPageParam: page => page.next })
  const download = useMutation({ mutationFn: (item: BackupDownload) => api.download(item) })
  const status = useQuery({ queryKey: ['backup-output', download.data], enabled: !!download.data, gcTime: 0,
    queryFn: () => api.status(download.data!), retry: 3, retryDelay: 800,
    refetchInterval: result => result.state.data?.state === 'streaming' || result.state.data?.state === 'preparing' ? 1000 : false })
  const items = list.isSuccess ? list.data.pages.flatMap(page => page.items) : []
  const { selected, select: setSelected } = useBackupSelection(items)
  useLayoutEffect(() => {
    if (!selected && returnTo.current && listElement.current) {
      listElement.current.scrollTop = returnTo.current.top
      const { button } = returnTo.current
      const target = button.isConnected ? button : listElement.current
      target.focus({ preventScroll: true })
      returnTo.current = null
    }
  }, [selected])
  function resetList() {
    returnTo.current = null
    setSelected(undefined)
    if (listElement.current) listElement.current.scrollTop = 0
  }
  const exporting = download.isPending || (!!download.data && (status.isPending || status.data?.state === 'preparing' || status.data?.state === 'streaming'))
  const reading = guide && !guide.position.menu && [2, 3].includes(guide.position.index)
  function back(index: number) {
    setSelected(undefined)
    guide?.move(index)
  }
  return <Dialog open onOpenChange={(open, details) => {
    if (open) return
    if (!guide) return close()
    details.cancel()
    if (details.reason === 'escape-key') guide.close()
  }}>
    <DialogContent style={reading ? { paddingBottom: 'var(--tour-height, 1rem)' } : undefined}
      className="@container/library flex h-[min(90dvh,840px)] w-[calc(100%-2rem)] min-w-0 flex-col gap-3 overflow-auto sm:max-w-4xl">
      <header ref={guide?.anchors.exports} className="flex shrink-0 flex-wrap items-center justify-between gap-2 pe-8">
        <div className="min-w-0 flex-1 basis-40">
          <DialogTitle>{t('backup.library')}</DialogTitle>
          <DialogDescription className="truncate select-text">{source.address} · {t('backup.readOnly')}</DialogDescription>
        </div>
        {folder && <Button variant="outline" title={t('backup.exportHint')} className="h-auto min-h-7 max-w-full whitespace-normal"
          disabled={!!guide || exporting || list.isError} onClick={() => download.mutate({ kind: 'mbox', query: base })}>{t('backup.mbox')}</Button>}
      </header>
      <form ref={guide?.anchors.search} className={(reading ? 'hidden' : selected ? 'hidden @2xl/library:grid' : 'grid') + ' shrink-0 grid-cols-2 items-end gap-2 @md/library:grid-cols-[1fr_1fr_auto] @3xl/library:grid-cols-[minmax(10rem,1fr)_minmax(9rem,1.5fr)_9rem_9rem_auto]'} onSubmit={e => {
        e.preventDefault()
        resetList()
        guide?.move(2)
        setFilter({ text: text.trim() || undefined, since: dayBoundary(since), until: dayBoundary(until, true) })
      }}>
        <LibraryFolders source={source} range={sourceRange} value={folder} onChange={value => { setFolder(value); resetList() }} />
        <Input className="col-span-2 min-w-0 @3xl/library:col-span-1" aria-label={t('backup.search')} placeholder={t('backup.searchHint')} type="search" value={text} onChange={e => setText(e.target.value)} />
        <DateField label={t('backup.since')} placeholder={t('backup.since')} max={until} value={since} onChange={setSince} />
        <DateField label={t('backup.searchUntil')} placeholder={t('backup.until')} min={since} value={until} onChange={setUntil} />
        <Button type="submit" className="col-span-2 @md/library:col-span-1">{t('backup.search')}</Button>
      </form>
      {(download.isError || status.isError || status.data?.state === 'interrupted') && <p role="alert" className="text-xs text-destructive">{t('backup.interrupted', { sent: status.data?.sent ?? '—' })}</p>}
      {status.data?.state === 'preparing' && <p role="status" className="text-xs">{t('backup.preparingExport')}</p>}
      {download.data && !status.isError && (status.data?.state === 'streaming' || status.data?.state === 'complete') && <p role="status" className="text-xs">{t('backup.handedOff')} {status.data && t('backup.sent', status.data)}</p>}
      <div className="flex min-h-32 flex-1 gap-3 border-t pt-2 text-sm">
        <div ref={listElement} tabIndex={-1} role="group" aria-label={t('backup.library')} className={(selected ? 'hidden w-64 @2xl/library:block' : 'flex-1') + ' min-w-0 overflow-y-auto'}>
          {list.isError && <BackupError retry={() => void list.refetch()} />}
          {list.isPending && <Delayed><p role="status">{t('backup.loading')}</p></Delayed>}
          {list.isSuccess && !items.length && <p className="py-6 text-center text-muted-foreground">{t('backup.empty')}</p>}
          {items.map(item => <Button key={item.copy.copyId} type="button" variant="ghost" className="mb-1 h-auto w-full min-w-0 flex-col items-start gap-1 rounded-lg p-2 text-left font-normal whitespace-normal aria-pressed:bg-primary/10" aria-pressed={selected?.copy.copyId === item.copy.copyId} onClick={event => {
            returnTo.current = { button: event.currentTarget, top: listElement.current?.scrollTop ?? 0 }
            setSelected(item.copy)
            guide?.move(3)
          }}>
            <span className="w-full truncate font-medium"><bdi>{item.header.subject || t('backup.untitled')}</bdi></span>
            <span className="w-full truncate text-xs"><bdi>{item.header.from.address}</bdi></span>
            <span className="text-xs text-muted-foreground">{item.dateKnown ? backupTime(item.receivedAt) : t('backup.unknownTime')} · {formatSize(item.size)}</span>
            <span className="line-clamp-2 text-xs text-muted-foreground wrap-anywhere">{item.header.preview}</span>
            {item.historicalVersion && <span className="text-xs">{t('backup.previous')}</span>}
            {!item.indexed && <span className="text-xs">{t('backup.indexPending')}</span>}
            {(item.conflict || item.health !== 'healthy') && <span className="text-xs text-destructive">{t('backup.unverified')}</span>}
          </Button>)}
          {list.isSuccess && list.hasNextPage && <Button variant="ghost" disabled={list.isFetching} onClick={() => void list.fetchNextPage()}>{t('backup.more')}</Button>}
        </div>
        {selected && <Reader key={selected.copy.copyId + selected.copy.version} api={api} client={client} item={selected} sourceRange={sourceRange} busy={exporting || !!guide} download={download.mutate} back={() => back(2)} />}
      </div>
      {guide && <LibraryTour list={listElement} back={back} folder={!!folder}
        state={list.isError ? 'error' : list.isPending ? 'loading' : !items.length ? 'noResults' : undefined} />}
    </DialogContent>
  </Dialog>
}
