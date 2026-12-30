import { Delayed } from '@/components/ui/delayed'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useDirectoryView } from './use-directory-view'
import { type Folder, exportErrorMessage, request, useCreatingFolder } from './api'

export function ExportError({ error }: { error: unknown }) {
  const { t } = useTranslation('settings')
  return <ErrorNotice message={exportErrorMessage(t, error)} />
}


type Favorite = Folder & { problem?: string | null }
type Browser = ReturnType<typeof useDirectoryView>

export function CommonFolders({ view, render }: { view: Browser; render: (dir: Favorite) => ReactNode }) {
  const { t } = useTranslation('settings')
  const [expanded, setExpanded] = useState(false)
  const { common, favorites, favorite } = view
  return <section className="space-y-2">
    <div className="flex items-center justify-between gap-2">
      <h3 className="font-medium">{t('exports.favorites')}</h3>
      {common.length > 5 && <Button variant="ghost" size="xs" onClick={() => setExpanded(!expanded)} aria-expanded={expanded}>
        {expanded ? t('exports.collapse') : t('exports.showAll', { total: common.length })}
      </Button>}
    </div>
    {favorites.isError && <ExportError error={favorites.error} />}
    {favorite.isError && <ExportError error={favorite.error} />}
    {common.length ? <div className="divide-y rounded-xl border bg-background">{(expanded ? common : common.slice(0, 5)).map(render)}</div>
      : <p className="text-xs text-muted-foreground">{t('exports.starHint')}</p>}
  </section>
}

export function BrowserList({ view, render, created, compact = false }: {
  view: Browser; render: (dir: Folder) => ReactNode; created: (dir: Folder) => void; compact?: boolean
}) {
  const { t } = useTranslation('settings')
  const cache = useQueryClient()
  const [name, setName] = useState('')
  const [term, setTerm] = useState('')
  const { key, parent, dirs, offset, page } = view
  const trail = dirs.data?.trail ?? []
  const ready = !!dirs.data && !dirs.isError && (!parent || trail.at(-1)?.id === parent)
  const create = useMutation({
    mutationKey: [...key, 'create-folder'], networkMode: 'always', retry: false,
    mutationFn: () => request<Folder>('directories', { parent, name }),
    onSuccess(dir) {
      setName(''); setTerm(''); page(0); view.search(''); created(dir)
      void cache.invalidateQueries({ queryKey: [...key, 'folders', parent] })
    },
  })
  return <fieldset disabled={create.isPending} className="min-w-0 space-y-2">
    <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
      <button type="button" onClick={() => view.enter('')} className="font-medium hover:underline">{t('exports.root')}</button>
      {trail.map(dir => <span key={dir.id} className="flex min-w-0 items-center gap-2">/
        <button type="button" className="wrap-anywhere hover:underline aria-current:text-foreground" aria-current={parent === dir.id ? 'location' : undefined}
          onClick={() => view.enter(dir.id)}>{dir.path.split('/').at(-1)}</button></span>)}
      {parent && <Button type="button" className="ml-auto" variant="ghost" size="xs" disabled={!ready} onClick={() => view.enter(trail.at(-2)?.id ?? '')}>{t('exports.up')}</Button>}
    </div>
    {!compact && <form className="flex gap-2" onSubmit={event => { event.preventDefault(); view.search(term.trim()); page(0) }}>
      <Input type="search" value={term} onChange={e => { setTerm(e.target.value); if (!e.target.value) { page(0); view.search('') } }}
        placeholder={t('exports.searchHere')} aria-label={t('exports.searchHere')} />
      <Button variant="outline" size="sm" type="submit">{t('exports.search')}</Button>
    </form>}
    <div className="flex gap-2">
      <Input disabled={!ready} aria-label={t('exports.name')} placeholder={t('exports.name')} value={name} onChange={e => setName(e.target.value)} />
      <Button type="button" size="sm" variant="outline" disabled={!name.trim() || !ready} onClick={() => create.mutate()}>{t('exports.create')}</Button>
    </div>
    {create.isError && <ExportError error={create.error} />}
    {create.isSuccess && <p role="status" className="text-xs text-muted-foreground">{t('exports.createdFolder')}</p>}
    {dirs.isError && <ExportError error={dirs.error} />}
    {dirs.isPending && <Delayed><p role="status">{t('exports.loadingFolder')}</p></Delayed>}
    {ready && dirs.data && <div className={'divide-y rounded-xl border bg-background ' + (compact ? 'max-h-44 overflow-auto' : '')}>
      {!dirs.data.items.length && <p className="p-3 text-xs text-muted-foreground">{t(view.name || offset ? 'exports.noFolders' : 'exports.empty')}</p>}
      {dirs.data.items.map(render)}
    </div>}
    {(!!offset || dirs.data?.hasMore) && <div className="flex justify-between">
      <Button type="button" size="xs" variant="outline" disabled={!offset} onClick={() => page(offset - 20)}>{t('exports.prev')}</Button>
      <Button type="button" size="xs" variant="outline" disabled={!dirs.data?.hasMore} onClick={() => page(offset + 20)}>{t('exports.next')}</Button>
    </div>}
  </fieldset>
}

export function FolderPicker({ selected, onChange, current }: {
  selected: Folder[]; onChange: (dirs: Folder[]) => void; current: Folder | null
}) {
  const { t } = useTranslation('settings')
  const view = useDirectoryView(current, true, true)
  function choose(dir: Folder) {
    const rest = selected.filter(item => item.id !== dir.id)
    onChange(rest.length === selected.length ? [...rest, dir] : rest)
  }
  function row(dir: Favorite, common = false) {
    return <div key={dir.id} className="flex items-center justify-between gap-2 px-2 py-1">
      <label className="flex min-w-0 flex-1 items-center gap-2 wrap-anywhere">
        <input type="checkbox" disabled={!!dir.problem} className="size-4 shrink-0 accent-primary" checked={selected.some(d => d.id === dir.id)} onChange={() => choose(dir)} />
        {common ? dir.path : dir.path.split('/').at(-1)}
      </label>
      {dir.id === current?.id && <span className="text-xs text-muted-foreground">{t('exports.currentDefault')}</span>}
      {dir.problem ? t('exports.unavailable') : <Button type="button" aria-label={t('exports.browse') + ' ' + dir.path} size="xs" variant="ghost" onClick={() => view.enter(dir.id)}>{t('exports.browse')} ›</Button>}
    </div>
  }
  return <fieldset disabled={useCreatingFolder()} className="flex min-w-0 flex-col gap-3 text-sm">
    <CommonFolders view={view} render={dir => row(dir, true)} />
    <BrowserList key={view.parent} view={view} render={dir => row(dir)} created={choose} compact />
    {selected.length > 0 && <p className="wrap-anywhere text-xs">{t('exports.selected')} {selected.map(dir => dir.path).join(' · ')}</p>}
  </fieldset>
}
