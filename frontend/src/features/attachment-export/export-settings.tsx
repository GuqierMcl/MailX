import { useState, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { Folder01Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { Button } from '@/components/ui/button'
import { SettingsDisclosure, SettingsGroup, SettingsRow } from '@/features/settings/settings-layout'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import type { ExportPage, ExportTab } from '@/features/settings/use-export-navigation'
import { type Folder, useJobSummary } from './api'
import { Directories } from './directories'
import { FolderProbe } from './default-folder'
import { Files } from './files'
import { OperationNotices } from './operation-notices'
import { Jobs } from './jobs'
import { ConnectionStatus, ExportEnableSwitch, ExportRetry, SaveFeedback } from './export-summary'
import type { ExportControls } from './save-settings'

function StorageMethod({ independent, disabled, change }: {
  independent: boolean; disabled: boolean; change: (value: boolean) => void
}) {
  const { t } = useTranslation('settings')
  return <div role="radiogroup" aria-label={t('exports.method')} className="flex flex-col gap-3.5">
    {[false, true].map(copy => {
      const label = t(copy ? 'exports.independent' : 'exports.preferLinks')
      return <label key={label} className="flex cursor-pointer items-start gap-3 text-sm has-disabled:cursor-default has-disabled:opacity-65">
        <input type="radio" name="export-method" aria-label={label} disabled={disabled} checked={independent === copy}
          className="mt-0.5 size-4 shrink-0 accent-primary" onChange={() => change(copy)} />
        <span className="flex min-w-0 flex-col gap-1">
          <span className="flex flex-wrap items-center gap-2 font-medium leading-snug">{label}
            {!copy && <span className="rounded-md bg-primary/10 px-1.5 py-0.5 text-xs text-primary">{t('exports.recommended')}</span>}
          </span>
          <span className="text-xs leading-relaxed text-muted-foreground">{t(copy ? 'exports.copyHint' : 'exports.linkHint')}</span>
        </span>
      </label>
    })}
  </div>
}

const tabs = { settings: 'tabSettings', directories: 'tabDirectories', jobs: 'tabJobs', files: 'tabFiles' } as const

export function ExportSettingsPage({ controls, page, navigate, contentRef }: {
  controls: ExportControls; page: ExportPage; navigate: (page: ExportPage) => void; contentRef?: Ref<HTMLDivElement>
}) {
  const { t } = useTranslation('settings')
  const [jobsFolder, setJobsFolder] = useState<Folder>()
  const [filesFolder, setFilesFolder] = useState<Folder>()
  const [located, setLocated] = useState<{ location: number; originJobId: string }>()
  const location = located?.location
  const summary = useJobSummary(!!controls.query.data)
  const count = summary.data?.attention
  function clearFiles() { setLocated(undefined); setFilesFolder(undefined) }
  if (controls.query.data === null) return <p role="status" className="p-6 text-sm">{t('exports.unsupportedHost')}</p>
  function inspect(tab: 'jobs' | 'files', folder: Folder) {
    if (tab === 'jobs') setJobsFolder(folder)
    else { setLocated(undefined); setFilesFolder(folder) }
    navigate({ tab })
  }
  const panel = 'min-h-0 overflow-y-auto px-4 pt-3 pb-6 sm:px-6 [&[inert]]:hidden'
  return <Tabs ref={contentRef} className="h-full min-h-0 shrink-0 gap-0" value={page.tab} onValueChange={value => { if (value && value !== page.tab) navigate({ tab: value as ExportTab, jobId: page.jobId }) }}>
    <TabsList variant="line" aria-label={t('exports.title')} className="mx-4 mb-1 w-auto shrink-0 border-b sm:mx-6">
      {(Object.keys(tabs) as ExportTab[]).map(tab => <TabsTrigger className="min-w-0 px-0.5 text-sm" key={tab} value={tab}>{t(`exports.${tabs[tab]}` as const)}
        {tab === 'jobs' && !!count && <span className="rounded-full bg-amber-500/15 px-1.5 text-xs text-amber-700 dark:text-amber-300">{count > 99 ? '99+' : count}<span className="sr-only"> {t('exports.attention')} {count}</span></span>}
      </TabsTrigger>)}
    </TabsList>
    <OperationNotices open={jobId => navigate({ tab: 'jobs', jobId })} />
    <TabsContent value="settings" className={panel} keepMounted>
      <Preferences controls={controls} choose={() => navigate({ tab: 'directories', initial: controls.query.data?.settings })} />
    </TabsContent>
    <TabsContent value="directories" className={panel} keepMounted>
      <div data-settings-anchor="server.exports.directories"><Directories controls={controls} page={page} navigate={navigate} inspect={inspect} /></div>
    </TabsContent>
    <TabsContent value="jobs" className="min-h-0 overflow-hidden [&[inert]]:hidden" keepMounted data-settings-anchor="server.exports.jobs">
      <Jobs key={jobsFolder?.id} visible={page.tab === 'jobs'} folder={jobsFolder} jobId={page.jobId}
        canRetry={!!controls.query.data?.settings.enabled && !!controls.query.data.mounted}
        open={jobId => navigate({ tab: 'jobs', jobId })} clear={() => setJobsFolder(undefined)} back={() => navigate({ tab: 'directories' })}
        locate={item => {
          if (!item.location || !page.jobId) return
          setFilesFolder(undefined)
          setLocated({ location: item.location, originJobId: page.jobId })
          navigate({ tab: 'files', jobId: page.jobId })
        }} />
    </TabsContent>
    <TabsContent value="files" className={panel} keepMounted>
      <div data-settings-anchor="server.exports.files"><Files key={location ?? filesFolder?.id} active={page.tab === 'files'} folder={filesFolder} location={location}
        clear={clearFiles} back={() => navigate(located ? { tab: 'jobs', jobId: located.originJobId } : { tab: 'directories' })} /></div>
    </TabsContent>
  </Tabs>
}

function Preferences({ controls, choose }: { controls: ExportControls; choose: () => void }) {
  const { t } = useTranslation('settings')
  const { query, save } = controls
  const { settings, mounted, problem } = query.data ?? {}
  const folder = settings?.folder
  const busy = save.busy || query.isError
  function editFolder() {
    save.reset()
    choose()
  }
  return <div className="flex min-w-0 flex-col gap-5">
    <SettingsGroup title={t('exports.basic')} anchor="server.exports">
      {query.isError && <ExportRetry query={query} />}
      {settings && <>
        <ExportEnableSwitch controls={controls} choose={editFolder} />
        <SaveFeedback controls={controls} field="enabled" />
        <SettingsRow label={t('exports.connection')} description={!mounted && t('exports.setup')}>
          <ConnectionStatus mounted={!!mounted} />
          {!query.isError && <ExportRetry query={query} />}
        </SettingsRow>
        {!mounted && problem && <p role="status" className="text-xs text-muted-foreground">{t('exports.' + problem, { defaultValue: t('exports.storage') })}</p>}
      </>}
    </SettingsGroup>
    {settings && <>
      <SettingsGroup anchor="server.exports.folder" title={t('exports.default')}>
        <SettingsRow label={<span className="flex min-w-0 items-center gap-2">
          <HugeiconsIcon icon={Folder01Icon} aria-hidden className="size-4 shrink-0 text-muted-foreground" />
          <bdi className="min-w-0 select-text wrap-anywhere">{folder?.path ?? t('exports.noFolder')}</bdi>
        </span>} description={t('exports.defaultHint')}>
          <Button type="button" size="sm" variant={folder ? 'outline' : 'default'} onClick={editFolder}
            disabled={busy || !mounted}>
            {t(folder ? 'exports.changeDefault' : 'exports.setDefault')}
          </Button>
        </SettingsRow>
        {mounted && folder && <>
          {problem && <div className="flex flex-wrap items-center gap-2 text-xs text-destructive" role="status">
            {t('exports.unavailableFolder')}{!query.isError && <ExportRetry query={query} />}
          </div>}
          {!problem && <FolderProbe key={folder.id} folder={folder} disabled={busy} />}
        </>}
      </SettingsGroup>
      <SettingsGroup anchor="server.exports.method" title={t('exports.method')} description={t('exports.methodHint')}>
        <StorageMethod independent={settings.independent} disabled={busy || !settings.enabled || !mounted || !!problem}
          change={value => save.mutate({ field: 'independent', settings, value })} />
        <SaveFeedback controls={controls} field="independent" />
      </SettingsGroup>
    </>}
    <SettingsDisclosure title={t('exports.help')}>
      {[t('exports.explain'), t('exports.privacy'), t('exports.mountHelp'), t('exports.setup')].map(text =>
        <p key={text} className="text-xs leading-relaxed text-muted-foreground">{text}</p>)}
    </SettingsDisclosure>
  </div>
}
