import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogTitle, DialogDescription } from '@/components/ui/dialog'
import type { Account, EmailListQuery, Folder } from '@/generated/accounts'
import type { BackupCursor, BackupDownload, RemovedSearch } from '@/lib/mail-backup'
import { refreshBackup } from './refresh'
import type { BackupHost } from './manager'
import { useSourceRange } from './folders'
import { useBackupSelection } from './use-backup-selection'
import { Reader } from './reader'

type Props = BackupHost & { profileId: string; query: EmailListQuery; accounts: Account[]; folders: Folder[] }

// Removed mail no longer has trustworthy flags, tags, category or reminder state.
// Never broaden a field-specific or smart-folder query into a general text search.
export function RemovedHits({ profileId, query: q, accounts, folders, ...host }: Props) {
  if (!q.text?.trim() || q.fromQuery || q.toQuery || q.subjectQuery || q.bodyQuery || q.attachmentQuery
    || q.unread != null || q.starred != null || q.priority != null || q.hasAttachment != null
    || q.tagId || q.tagIds?.length || q.category || q.focusedInbox || q.fromAddress || q.fromSenderName
    || q.exactSubject || q.correspondentAddresses?.length || q.reminderFilter || q.includeOverdueWatches
    || q.selectUnreadOnly || (q.blocked && q.blocked !== 'exclude')
    || [q.archive, q.snooze, q.setAside].some(filter => filter && filter !== 'include')) return null
  const current = accounts.filter(a => a.authentication.kind !== 'local' && (!q.accountIds || q.accountIds.includes(a.id)))
  const accountIds = current.map(a => a.id).sort()
  const folderIds = folders.filter(f => f.selectable && f.origin === 'remote' && accountIds.includes(f.accountId)
    && (!q.folderId || f.id === q.folderId) && (q.folderRole ? f.role === q.folderRole : !q.excludeFolderRoles.includes(f.role))).map(f => f.id).sort()
  if (!folderIds.length) return null
  const query = { profileId, accountIds, folderIds, text: q.text, since: q.receivedAfter ?? undefined, until: q.receivedBefore ?? undefined }
  const sources = current.map(a => a.mailboxSourceId)
  return <Hits key={JSON.stringify([query, sources])} {...host} query={query} sources={sources} accounts={current} />
}

function Hits({ api, client, query, sources, accounts }: BackupHost & { accounts: Account[]; query: RemovedSearch; sources: string[] }) {
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const [open, setOpen] = useState(false)
  const listElement = useRef<HTMLDivElement>(null)
  const returnId = useRef<string | null>(null)
  const list = useInfiniteQuery({ queryKey: ['mail-backup', 'removed', query, sources],
    queryFn: ({ pageParam }) => api.searchRemoved(query, pageParam), initialPageParam: null as BackupCursor | null,
    getNextPageParam: page => page.next, staleTime: 0, gcTime: 0, retry: false })
  useEffect(() => {
    const refresh = () => {
      for (const key of ['removed', 'sources', 'scope']) {
        void refreshBackup(cache, key)
      }
    }
    const stop = api.subscribe(refresh)
    const resync = client.onResync(refresh)
    return () => { stop(); resync() }
  }, [api, cache, client])
  const download = useMutation({ mutationFn: (d: BackupDownload) => api.download(d) })
  const rows = list.isSuccess ? list.data.pages.flatMap(p => p.items) : []
  const { selected: item, select } = useBackupSelection(rows)
  useLayoutEffect(() => {
    if (item || !returnId.current) return
    const list = listElement.current
    const row = Array.from(list?.querySelectorAll<HTMLButtonElement>('[data-copy]') ?? [])
      .find(button => button.dataset.copy === returnId.current)
    const target = row ?? list
    target?.focus()
    returnId.current = null
  }, [item])
  const { data: libraries } = useQuery({ queryKey: ['mail-backup', 'sources'], queryFn: () => api.sources(), enabled: !!item, staleTime: 0, retry: false })
  const library = libraries?.find(s => s.sourceId === item?.copy.sourceId && s.sourceVersion === item.copy.sourceVersion && s.collectionId === item.copy.collectionId)
  const sourceRange = useSourceRange({ api, client }, library, accounts.find(a => a.id === library?.accountId), true)
  if (open && !rows.length) setOpen(false)
  if (list.isError) return <p role="alert" className="px-3 py-1 text-xs">{t('backup.refreshNeeded')} <Button variant="link" size="xs" onClick={() => void list.refetch()}>{t('backup.refresh')}</Button></p>
  if (!rows.length) return null
  return <div className="shrink-0 border-b px-3 py-1 text-xs">
    <Button size="xs" variant="link" onClick={() => setOpen(true)}>{t('backup.readOnlyMatches')}</Button>
    <Dialog open={open} onOpenChange={v => { setOpen(v); select(undefined) }}>
      <DialogContent className="flex max-h-[90dvh] flex-col sm:max-w-2xl">
        <DialogTitle>{t('backup.readOnlyMatches')}</DialogTitle>
        <DialogDescription className="truncate"><bdi>{query.text}</bdi></DialogDescription>
        {download.isError && <p role="alert">{t('backup.refreshNeeded')}</p>}
        {item ? <Reader sourceRange={sourceRange} key={item.copy.copyId + item.copy.version} api={api} client={client} item={item} busy={download.isPending} download={download.mutate} back={() => select(undefined)} /> :
          <div ref={listElement} tabIndex={-1} role="group" aria-label={t('backup.readOnlyMatches')} className="min-h-0 overflow-y-auto">{rows.map(({ copy, header, receivedAt, dateKnown }) => (
            <Button key={copy.copyId} type="button" variant="ghost" data-copy={copy.copyId}
              className="h-auto w-full min-w-0 flex-col items-start gap-1 p-2 text-left text-sm font-normal whitespace-normal"
              onClick={() => { returnId.current = copy.copyId; select(copy) }}>
              <bdi className="w-full truncate">{header.subject || t('backup.untitled')}</bdi>
              <span className="text-xs text-muted-foreground"><bdi>{header.from.address}</bdi> · {dateKnown ? new Date(receivedAt).toLocaleString() : t('backup.unknownTime')}</span>
            </Button>))}
            {list.hasNextPage && <Button size="xs" variant="ghost" disabled={list.isFetching} onClick={() => void list.fetchNextPage()}>{t('backup.more')}</Button>}
          </div>}
      </DialogContent>
    </Dialog>
  </div>
}
