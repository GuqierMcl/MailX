import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Folder01Icon, MoreHorizontalIcon, StarIcon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { toast } from '@/components/ui/toast'
import { writeClipboardText } from '@/lib/clipboard'
import type { ExportPage } from '@/features/settings/use-export-navigation'
import { useCreatingFolder, type Config, type Folder } from './api'
import { DefaultFolderDialog, FolderProbe } from './default-folder'
import { useDirectoryView } from './use-directory-view'
import { BrowserList, CommonFolders } from './folders'
import type { ExportControls } from './save-settings'

export function Directories({ controls, page, navigate, inspect }: {
  controls: ExportControls; page: ExportPage; navigate: (next: ExportPage) => void
  inspect: (tab: 'jobs' | 'files', folder: Folder) => void
}) {
  const { t } = useTranslation('settings')
  const { query, save } = controls
  const { settings, mounted, problem } = query.data ?? {}
  const [candidate, setCandidate] = useState<{ folder: Folder; initial: Config }>()
  const [probe, setProbe] = useState<{ folder: Folder; attempt: number }>()
  const active = page.tab === 'directories'
  const view = useDirectoryView(settings?.folder ?? null, active, !!mounted, problem)
  const creating = useCreatingFolder()
  const locked = creating || save.busy || query.isError
  const { favorite } = view
  function choose(folder: Folder) {
    if (settings && !locked) setCandidate({ folder, initial: settings })
  }
  function refresh() {
    void query.refetch()
    void view.favorites.refetch()
    if (mounted) void view.dirs.refetch()
  }
  function row(dir: Folder & { problem?: string | null }, common = false) {
    const saved = view.saved.some(d => d.id === dir.id)
    const current = settings?.folder?.id === dir.id
    const unavailable = !mounted || !!dir.problem
    const label = t(saved ? 'exports.unstar' : 'exports.star')
    return <div key={dir.id} className="flex flex-wrap items-center gap-1 px-2 py-1.5 text-xs hover:bg-muted/40">
      <button type="button" className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1 py-1 text-left hover:text-primary disabled:text-muted-foreground"
        disabled={unavailable || creating} aria-label={t('exports.browse') + ' ' + dir.path} onClick={() => view.enter(dir.id)}>
        <HugeiconsIcon icon={Folder01Icon} className="size-4 shrink-0 text-muted-foreground" />
        <bdi className="wrap-anywhere">{common ? dir.path : dir.path.split('/').at(-1)}</bdi>
      </button>
      {unavailable && <span className="text-destructive">{t('exports.unavailable')}</span>}
      {current ? <span className="rounded-md bg-primary/10 px-2 py-1 font-medium text-primary">{t('exports.currentDefault')}</span> :
        <Button type="button" variant={page.initial ? 'outline' : 'ghost'} size="xs" disabled={locked || unavailable}
          aria-label={t('exports.makeDefault') + ' ' + dir.path} onClick={() => choose(dir)}>{t('exports.makeDefault')}</Button>}
      <Button type="button" size="icon-sm" variant="ghost" title={label} aria-label={label + ' ' + dir.path} aria-pressed={saved}
        disabled={favorite.isPending || view.favorites.isPending || (!saved && unavailable)} onClick={() => favorite.mutate({ id: dir.id, add: !saved })}>
        <HugeiconsIcon icon={StarIcon} className={saved ? 'fill-amber-400 text-amber-500' : 'text-muted-foreground'} />
      </Button>
      <DropdownMenu>
        <DropdownMenuTrigger className="rounded-md p-1.5 hover:bg-muted" aria-label={t('exports.more') + ' ' + dir.path}>
          <HugeiconsIcon icon={MoreHorizontalIcon} className="size-4" />
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-auto">
          <DropdownMenuItem onClick={() => setProbe(previous => ({ folder: dir, attempt: (previous?.attempt ?? 0) + 1 }))}>{t('exports.probe')}</DropdownMenuItem>
          <DropdownMenuItem onClick={async () => {
            if (await writeClipboardText(dir.path)) toast.success(t('exports.copied'))
            else toast.error(t('exports.copyFailed'))
          }}>{t('exports.copyPath')}</DropdownMenuItem>
          <DropdownMenuItem onClick={() => inspect('jobs', dir)}>{t('exports.viewJobs')}</DropdownMenuItem>
          <DropdownMenuItem onClick={() => inspect('files', dir)}>{t('exports.viewFiles')}</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </div>
  }
  return <div className="space-y-4 text-sm">
    <div className="flex items-center justify-between gap-3 text-xs text-muted-foreground">
      <p>{t(page.initial ? 'exports.chooseDefault' : 'exports.folderHint')}</p>
      {page.initial && <Button type="button" size="xs" disabled={creating} variant="outline" onClick={() => navigate({ tab: 'settings' })}>{t('exports.cancel')}</Button>}
      <Button type="button" size="xs" variant="outline" disabled={query.isFetching || view.dirs.isFetching || view.favorites.isFetching} onClick={refresh}>{t('exports.recheck')}</Button>
    </div>
    {problem && <p role="status" className="text-xs text-destructive">{t(mounted ? 'exports.unavailableFolder' : 'exports.offline')}</p>}
    <CommonFolders view={view} render={dir => row(dir, true)} />
    {probe && <div className="flex flex-wrap items-center gap-2 rounded-lg border p-2 text-xs">
      <bdi className="wrap-anywhere">{probe.folder.path}</bdi>
      <FolderProbe key={probe.attempt} folder={probe.folder} disabled={locked} auto />
      <Button size="xs" variant="ghost" onClick={() => setProbe(undefined)}>{t('exports.collapse')}</Button>
    </div>}
    {mounted && <section className="space-y-2">
      <h3 className="font-medium">{t('exports.browseFolders')}</h3>
      <BrowserList key={view.parent} view={view} render={dir => row(dir)} created={dir => { if (page.initial) setCandidate({ folder: dir, initial: page.initial }) }} />
    </section>}
    {candidate && active && <DefaultFolderDialog {...candidate}
      stale={query.isError || !mounted || candidate.initial.revision !== settings?.revision}
      close={(saved, jobId) => {
        setCandidate(undefined)
        if (jobId) navigate({ tab: 'jobs', jobId })
        else if (saved && page.initial) navigate({ tab: 'settings' })
        else if (saved) toast.success(t('exports.saved'))
      }} />}
  </div>
}
