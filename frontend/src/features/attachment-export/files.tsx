import { Delayed } from '@/components/ui/delayed'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { formatSize } from '@/features/mail/format'
import { type Folder, checkedRequest, useExportKey } from './api'
import { ExportError } from './folders'
import { filters, validAccounts, type Account } from './history'
import { Removal } from './removal'

import { type Entry, useVerification } from './file-verification'

const recoveryLabels = {
  staged: 'exports.recoveryStaged', original: 'exports.recoveryOriginal',
  missing: 'exports.recoveryMissing', blocked: 'exports.recoveryBlocked',
} as const
function selectable(item: Entry) { return item.checked && !item.recovery && (!item.problem || item.problem === 'missing') }
type FilePage = { items: Entry[]; accounts: Account[]; hasMore: boolean }
type Props = { active?: boolean; folder?: Folder; location?: number; clear?: () => void; back?: () => void }
export function Files({ active = true, folder, location, clear, back }: Props) {
  const { t } = useTranslation(['settings', 'mail'])
  const [offset, setOffset] = useState(0)
  const [account, setAccount] = useState('')
  const [filter, setFilter] = useState('')
  const scope = new URLSearchParams(filter)
  if (location) scope.set('locationId', String(location))
  if (folder) scope.set('folderId', folder.id)
  const [selected, setSelected] = useState<Entry[]>([])
  const [confirm, setConfirm] = useState<{ items: Entry[]; restore?: boolean }>()
  const queryKey = [...useExportKey(), 'files', offset, scope.toString()]
  const files = useQuery({
    enabled: active, staleTime: 0, queryKey, gcTime: 0, retry: false,
    queryFn: ({ signal }) => checkedRequest<FilePage>('files?offset=' + offset + '&' + scope, { signal }, data =>
      validAccounts(data.accounts) && typeof data.hasMore === 'boolean' && Array.isArray(data.items) && data.items.every(item =>
        item?.checked === false && item.recovery === undefined && Number.isSafeInteger(item.id) && item.id > 0 && typeof item.folder === 'string' &&
        typeof item.name === 'string' && typeof item.path === 'string' && typeof item.account === 'string' && Number.isFinite(item.size))),
  })
  const pageKey = active && files.isSuccess ? JSON.stringify(queryKey) : undefined
  const { rows, reading, completed, pending } = useVerification(files.data?.items, pageKey, files.dataUpdatedAt)
  const accounts = new Map(files.data?.accounts.map(a => [a.id, a.local ? t('mail:localFolders') : a.name || a.id]))
  function page(next: number) { setOffset(next); setSelected([]) }
  const targets = rows.filter(item => selectable(item) && selected.some(v => v.id === item.id))
  return <div className="space-y-3">
      {(folder || location) && <div className="flex flex-wrap items-center gap-2">
        <Button size="xs" variant="outline" onClick={back}>‹ {t(location ? 'exports.backTask' : 'exports.backFolders')}</Button>
        <bdi className="wrap-anywhere">{location ? t('exports.specificFile') : folder?.path}</bdi>
        <Button size="xs" variant="ghost" onClick={clear}>{t('exports.clearFilters')} ×</Button>
      </div>}
      <div className="flex items-center gap-2">
        <p className="flex-1 text-muted-foreground">{t('exports.manageHint')}</p>
        <Button size="xs" variant="outline" disabled={files.isFetching} onClick={() => void files.refetch()}>{t('exports.refresh')}</Button>
      </div>
      {!location && <form className="grid grid-cols-2 items-end gap-2 sm:grid-cols-3" onSubmit={event => {
        event.preventDefault()
        const next = filters(event.currentTarget)
        if (next === filter && !offset) void files.refetch()
        setFilter(next)
        page(0)
      }}>
        <select value={account} onChange={e => setAccount(e.target.value)} aria-label={t('exports.account')} className="h-8 truncate rounded-lg border bg-background px-2" name="account">
          <option value="">{t('exports.account')}</option>
          {account && !accounts.has(account) && <option value={account}>{account}</option>}
          {Array.from(accounts, ([id, label]) => <option value={id} key={id}>{label}</option>)}
        </select>
        <Input name="folder" placeholder={t('exports.filterFolder')} aria-label={t('exports.filterFolder')} />
        <Input name="name" placeholder={t('exports.filterFile')} aria-label={t('exports.filterFile')} />
        <label>{t('exports.since')}<Input type="date" name="since" /></label>
        <label>{t('exports.until')}<Input type="date" name="until" /></label>
        <Button type="submit" variant="outline" size="sm">{t('exports.search')}</Button>
      </form>}
      {files.isError && <ExportError error={files.error} />}
      {files.isLoading && <Delayed><p role="status">{t('exports.loading')}</p></Delayed>}
      {rows.length > 0 && !files.isError && <div className="flex items-center gap-3 text-xs text-muted-foreground">
        <progress className="h-1.5 min-w-0 flex-1 accent-primary" aria-label={t('exports.fileProgress')} value={completed} max={rows.length} />
        <span role="status">{t('exports.checkedFiles', { total: rows.length, completed })}</span>
      </div>}
      {!files.data?.items.length && files.isSuccess && <p>{t('exports.noFiles')}</p>}
      <div className="divide-y rounded-xl border bg-background px-3 empty:hidden">
        {rows.map(item => <div key={item.id} className="space-y-2 py-2">
          <label className="flex items-start gap-2">
            <input className="mt-1 size-4 shrink-0 accent-primary" type="checkbox" disabled={!selectable(item)} checked={targets.includes(item)}
              onChange={event => setSelected(event.target.checked ? [...selected, item] : selected.filter(v => v.id !== item.id))} />
            <span className="flex min-w-0 flex-1 flex-col gap-1 wrap-anywhere">
              <bdi className="select-text font-medium">{item.path}/{item.name}</bdi>
              <span className="text-muted-foreground">{accounts.get(item.account) ?? item.account} · {formatSize(item.size)} · {new Date(item.created * 1000).toLocaleString()}</span>
              {item.recovery && <span className="font-medium text-destructive">{t(recoveryLabels[item.recovery])}</span>}
              {(!item.checked || reading?.has(item.id)) && <span className="text-muted-foreground">{t(pending.includes(item.id) ? 'exports.ongoing' : reading?.has(item.id) ? 'exports.readingFile' : 'exports.waitingForCheck')}</span>}
              {item.checked && (!item.recovery || item.problem) && <span>{item.shared ? t('exports.shared') : t('exports.' + item.kind, { defaultValue: '' })} · {item.problem === 'missing' ? t('exports.fileMissing') : item.problem === 'changed' ? t('exports.fileChanged') : t('exports.' + (item.problem || 'verified'), { defaultValue: t('exports.storage') })}</span>}
            </span>
          </label>
          {item.recovery && item.recovery !== 'blocked' && <div className="flex flex-wrap gap-2 ps-6">
            {item.recovery !== 'missing' && <Button size="xs" variant="outline" disabled={files.isFetching || files.isError || reading?.has(item.id)}
              onClick={() => setConfirm({ items: [item], restore: true })}>{t('exports.restoreFile')}</Button>}
            <Button size="xs" variant="destructive" disabled={files.isFetching || files.isError || reading?.has(item.id)}
              onClick={() => setConfirm({ items: [item] })}>{t('exports.continueRemoval')}</Button>
          </div>}
        </div>)}
      </div>
      {(!!offset || files.data?.hasMore) && <div className="flex items-center justify-between gap-2">
        <Button size="xs" variant="outline" disabled={!offset} onClick={() => page(offset - 20)}>{t('exports.prev')}</Button>
        <span>{t('exports.pageNumber', { page: offset / 20 + 1 })}</span>
        <Button size="xs" variant="outline" disabled={!files.data?.hasMore} onClick={() => page(offset + 20)}>{t('exports.next')}</Button>
      </div>}
      <Button variant="destructive" disabled={!targets.length || files.isFetching || files.isError} onClick={() => setConfirm({ items: targets })}>{t('exports.remove')} ({targets.length})</Button>
      {confirm && <Removal path={confirm.restore ? 'files/' + confirm.items[0].id + '/restore' : 'files/delete'} targets={confirm.items.map(item => ({ id: item.id, label: item.path + '/' + item.name }))}
        close={changed => { setConfirm(undefined); if (changed) setSelected([]) }} />}
  </div>
}
