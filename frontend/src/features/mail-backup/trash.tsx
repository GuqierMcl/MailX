import { BackupError } from './controls'
import { useEffect, useRef } from 'react'
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { backupTime } from './date'
import { Button } from '@/components/ui/button'
import { Retention } from './retention'
import { Confirm } from './confirm'
import { randomUuid } from '@/lib/uuid'
import type { BackupBatch, BackupSource, MailBackupClient } from '@/lib/mail-backup'
import { formatSize } from '@/features/mail/format'

type Props = { api: MailBackupClient; sources: BackupSource[] }
export function Trash({ api, sources }: Props) {
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const batches = useInfiniteQuery({
    queryKey: ['mail-backup', 'batches'], initialPageParam: null as string | null,
    queryFn: ({ pageParam }) => api.batches(pageParam),
    getNextPageParam: page => page.length === 20 ? page.at(-1)?.id : undefined,
    refetchInterval: 30_000,
  })
  // The server runs at most one cleanup. Keep the history cursor stable while
  // that batch advances, then refresh any older batches affected by a purge.
  const history = batches.data?.pages.flat()
  const active = history?.find(b => b.running)
  const progress = useQuery({
    queryKey: ['mail-backup', 'progress', active?.id, active?.version],
    enabled: !!active,
    queryFn: () => api.batches(null, active!.id),
    refetchInterval: q => q.state.data?.[0]?.running === false ? false : 1400,
    gcTime: 0,
  })
  const current = progress.data?.[0]
  useEffect(() => {
    if (current && !current.running) void cache.invalidateQueries({ queryKey: ['mail-backup', 'batches'] })
  }, [cache, current])
  const items = history?.map(b => current?.id === b.id && current.version >= b.version ? current : b)
  const busy = !!items?.some(b => b.running)
  const open = items?.filter(b => b.running || b.remaining || b.conflicts || b.skipped)
  const completed = items?.filter(b => !b.running && !b.remaining && !b.conflicts && !b.skipped)
  const renderBatch = (batch: BackupBatch) => <Batch key={batch.id} api={api} sources={sources} batch={batch} busy={busy} />
  return <div className="min-w-0 space-y-3">
    <Retention api={api} />
    <div className="flex items-center justify-between gap-2 border-t pt-3">
      <h3 className="font-medium">{t('backup.clean.batches')}</h3>
      <Button variant="ghost" disabled={batches.isFetching} onClick={() => void batches.refetch()}>{t('backup.refresh')}</Button>
    </div>
    {batches.isPending && <p role="status">{t('backup.loading')}</p>}
    {(batches.isError || progress.isError) && <BackupError />}
    {items?.length === 0 && <p>{t('backup.clean.empty')}</p>}
    {open?.map(renderBatch)}
    {!!completed?.length && <details className="space-y-2">
      <summary className="cursor-pointer text-xs text-muted-foreground">{t('backup.clean.completed', { count: completed.length })}</summary>
      {completed.map(renderBatch)}
    </details>}
    {batches.hasNextPage && <Button variant="outline" disabled={batches.isFetching} onClick={() => void batches.fetchNextPage()}>{t('backup.clean.more')}</Button>}
  </div>
}

function Batch({ api, batch, sources, busy }: Props & { batch: BackupBatch; busy: boolean }) {
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const intent = useRef<{ version: number; requestId: string } | null>(null)
  const restore = useMutation({
    mutationFn: () => {
      if (intent.current?.version !== batch.version) intent.current = { version: batch.version, requestId: randomUuid() }
      return api.restore({ ...intent.current, id: batch.id })
    },
    onSettled: () => cache.invalidateQueries({ queryKey: ['mail-backup'] }),
  })
  const preview = useMutation({
    mutationFn: () => api.previewCleanup({ scope: { kind: 'trashBatch', batchId: batch.id, version: batch.version },
      since: null, until: null, timeZone: null, action: 'permanent' }),
  })
  const permanent = batch.selection.action === 'permanent'
  const { scope, since, until } = batch.selection
  const source = sources.find(s => scope.kind === 'collection' ? s.collectionId === scope.collectionId : scope.kind === 'source' && s.sourceId === scope.binding.sourceId)
  const title = scope.kind === 'trashBatch' ? t('backup.clean.trash') : scope.kind === 'all' ? t('backup.clean.all') : source?.address ?? t('backup.clean.noSource')
  return <section className="space-y-2 rounded-lg border p-3 text-xs leading-relaxed wrap-anywhere">
    {!!batch.remaining && <p className="text-sm font-medium">{t('backup.clean.recoverable', { count: batch.remaining })}</p>}
    <h3 className="font-medium">{backupTime(batch.confirmedAt)} · <bdi>{title}</bdi></h3>
    {scope.kind === 'source' && scope.folderId && <p>{t('backup.clean.folder')} · <bdi>{batch.folderPaths?.join(' · ')} [{scope.folderId}]</bdi></p>}
    {(since || until) && <p>{since && t('backup.clean.fromDate', { date: backupTime(since) })} {until && t('backup.clean.toDate', { date: backupTime(until) })}</p>}
    {batch.running && <p role="status">{t(batch.restoring ? 'backup.clean.restoring' : 'backup.clean.moving')}</p>}
    {batch.adjusted && <p>{t('backup.clean.adjusted')}</p>}
    <p>{t(permanent ? 'backup.clean.purged' : 'backup.clean.moved', batch)}</p>
    {!permanent && <p>{t('backup.clean.results', batch)}</p>}
    {!!(batch.expired || batch.purged) && <p>{t('backup.clean.expired', batch)}</p>}
    <p className="text-muted-foreground">{t('backup.clean.storage', { size: formatSize(batch.logicalBytes), stored: formatSize(batch.storedBytes), released: formatSize(batch.releasedBytes) })}</p>
    {!!batch.skipped && <p>{t('backup.clean.skipped')}</p>}
    {!!batch.conflicts && <p role="alert">{t('backup.clean.conflict')}</p>}
    {!permanent && !!batch.remaining && !preview.data && <div className="flex flex-wrap gap-2">
      <Button variant="outline" disabled={restore.isPending || preview.isPending || busy} onClick={() => restore.mutate()}>{t('backup.clean.restore', { count: batch.remaining })}</Button>
      <Button variant="destructive" className="h-auto min-h-7 max-w-full whitespace-normal" disabled={restore.isPending || preview.isPending || busy} onClick={() => preview.mutate()}>{t('backup.clean.purgeBatch')}</Button>
    </div>}
    {preview.data && <Confirm permanent api={api} sources={sources} preview={preview.data} back={preview.reset} done={preview.reset} />}
    {(restore.isError || preview.isError) && <p role="alert">{t('backup.clean.changed')}</p>}
  </section>
}
