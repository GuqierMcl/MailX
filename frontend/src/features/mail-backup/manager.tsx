import { useEffect, useRef, useState, type ReactNode } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { folderLabel } from '@/features/mail/mailbox'
import { useTranslation } from 'react-i18next'
import { refreshBackup } from './refresh'
import { backupTime } from './date'
import { BackupError, BackupSelect } from './controls'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Delayed } from '@/components/ui/delayed'
import { subscribeWebInitialOpen } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'
import type { MailBackupClient, BackupSource } from '@/lib/mail-backup'
import type { Account, Folder } from '@/generated/accounts'
import { formatSize } from '@/features/mail/format'
import { SettingsDisclosure, SettingsGroup, SettingsRow } from '@/features/settings/settings-layout'
import { AccountWindow } from './cache'
import { mirror } from './cache-impact'
import { BackupTour } from './tour'
import { useGuide } from './tour-state'
import { Cleanup } from './cleanup'
import { Library } from './library'
import { Checkbox } from '@/components/ui/checkbox'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { BackupEditor } from './editor'
import { accountKey } from './ranges'
import { Chevron } from './folder-picker'
import { useAccountRange, useSourceRange } from './folders'
import { folderPaths, type FolderRange } from './folder-range'
import { ManualBackup } from './manual'
import { LatestRun, RunHistory } from './progress'

export type BackupHost = { client: MailxClient; api: MailBackupClient }
type Focus = { accountId: string; folderId?: string }

function useSources({ client, api }: BackupHost) {
  const cache = useQueryClient()
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined
    const refresh = () => { void refreshBackup(cache) }
    const close = api.subscribe(() => {
      if (timer) return
      timer = setTimeout(() => {
        timer = undefined
        refresh()
      }, 2000)
    })
    const resync = client.onResync(refresh)
    const initial = subscribeWebInitialOpen(client, refresh)
    return () => { clearTimeout(timer); close(); resync(); initial?.() }
  }, [api, client, cache])
  return useQuery({ queryKey: ['mail-backup', 'sources'], queryFn: () => api.sources(), staleTime: 0, refetchInterval: 30_000 })
}

type PanelProps = BackupHost & {
  picker?: ReactNode; history?: BackupSource[]; quick?: boolean; account?: Account; source?: BackupSource; folderId?: string
  sourceRange?: FolderRange
  run?: string; selectedRun?: string; selectRun?: (id: string) => void; manage?: () => void
}

function ResultSection({ title, children, anchor }: { title: string; children: ReactNode; anchor?: string }) {
  const guide = useGuide()
  const [open, setOpen] = useState(true)
  return <SettingsDisclosure title={title} anchor={anchor} open={open || !!guide} onOpenChange={setOpen}>{children}</SettingsDisclosure>
}

function SourcePanel({ api, client, account, folderId, source, sourceRange, quick, history, picker, run, selectedRun, selectRun, manage }: PanelProps) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const browsing = !!source && guide?.position.library === source.sourceId + '/' + source.sourceVersion
  const [library, setLibrary] = useState(false)
  const [selected, setSelected] = useState<string>()
  const policy = useQuery({ queryKey: ['mail-backup', 'policy', account?.id, account?.mailboxSourceId],
    queryFn: () => api.policy(account!.id), enabled: !!account && !quick })
  const counts = source && [
    source.removed && t('backup.removedCount', { count: source.removed }),
    source.historical && t('backup.historicalCount', { count: source.historical }),
    source.damaged && t('backup.damagedCount', { count: source.damaged }),
    source.trashed && t('backup.trashedCount', { count: source.trashed }),
  ].filter(Boolean).join(' · ')
  const copies = <SettingsRow ref={guide?.anchors.library} label={t('backup.library')} description={<>
    <span className="block">{source ? t('backup.totals', { copies: source.copies, size: formatSize(source.bytes) }) : t('backup.noCopies')}</span>
    {counts && <span className="block">{counts}</span>}
    {source && !!history?.length && <span className="block">{t('backup.collectionTotal', { total: source.copies + history.reduce((sum, s) => sum + s.copies, 0) })}</span>}
    {source?.detachedAt && <span className="block">{t('backup.detached', { date: backupTime(source.detachedAt) })}</span>}
    {source?.latestRun && <LatestRun api={api} id={source.latestRun} />}
  </>}>
    {source && <Button variant="outline" onClick={() => guide ? guide.choose('find', 1, source.sourceId + '/' + source.sourceVersion) : setLibrary(true)}>{t('backup.browse')}</Button>}
  </SettingsRow>
  const runs = <RunHistory api={api} source={source} selected={selectedRun ?? selected ?? run} select={selectRun ?? setSelected} />
  return <>
    {quick && account && folderId ? <>
      <ManualBackup quick api={api} account={account} folderId={folderId} onStarted={setSelected} />
      {runs}{source && copies}
    </> : <>
      <ResultSection title={t('backup.edit.library')} anchor={!account ? 'offlineStorage.backups' : undefined}>
        {picker}
        {account && !picker && <p className="text-xs text-muted-foreground wrap-anywhere">{account.displayName} · {account.emailAddress}</p>}
        {copies}
        {account && policy.data && <SettingsRow label={t('backup.auto')} description={t(`backup.${policy.data.state}`)}>
          <Button variant="outline" onClick={manage}>{t('backup.configure')}</Button>
        </SettingsRow>}
      </ResultSection>
      {!account && guide && !browsing && <BackupTour history source={source} />}
      {(selectedRun || selected || run || source?.latestRun) && <ResultSection key={run} title={t('backup.taskHistory')}>{runs}</ResultSection>}
    </>}
    {!quick && account && mirror(account) && <ResultSection title={t('backup.cacheAccount')}><AccountWindow api={api} client={client} account={account} /></ResultSection>}
    {(library || browsing) && source && <Library key={source.sourceId + source.sourceVersion} api={api} client={client} source={source} sourceRange={sourceRange} close={() => setLibrary(false)} />}
  </>
}

export function BackupManager({ client, api, focus }: BackupHost & { focus?: Focus }) {
  const { t } = useTranslation('mail')
  const sources = useSources({ client, api })
  const accounts = useQuery({ queryKey: ['mail-backup', 'accounts'], queryFn: () => client.listAccounts(), staleTime: 0 })
  const guide = useGuide()
  const [ids, setIds] = useState<string[]>(focus ? [focus.accountId] : [])
  const [view, setView] = useState<string>()
  // The last explicit launch opens history once. Background receipts and
  // manual history changes must not remount the disclosure.
  const [runs, setRuns] = useState<Record<string, { started?: string; selected: string }>>({})
  const [automatic, setAutomatic] = useState(false)
  const [open, setOpen] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const current = accounts.data?.filter(a => a.authentication.kind !== 'local') ?? []
  const detached = sources.data?.filter(s => !s.accountId) ?? []
  const chosen = current.filter(a => ids.includes(a.id))
  const historical = detached.find(s => s.sourceId === ids[0])
  const targets = chosen.length || historical ? chosen : current.slice(0, 1)
  const multi = targets.length > 1
  const account = targets.find(a => a.id === view) ?? targets[0]
  const source = account ? sources.data?.find(s => s.accountId === account.id) : historical ?? detached[0]
  const sourceRange = useSourceRange({ api, client }, source, account)
  const id = account?.id ?? source?.sourceId
  const panel = account ? accountKey(account) : id
  if (accounts.isError || sources.isError || !sources.data || !accounts.data || (!account && !source)) {
    // Let settings search wait for the actual form instead of flashing its loading placeholder.
    const error = accounts.isError || sources.isError
    const loading = !error && (!sources.data || !accounts.data)
    return <SettingsGroup title={t('backup.overview')} anchor={loading ? undefined : 'offlineStorage.backups'}>
      {guide && <BackupTour status={error ? 'error' : loading ? 'loading' : 'empty'} />}
      {error ? <BackupError retry={() => { void sources.refetch(); void accounts.refetch() }} /> :
        loading ? <Delayed><p role="status">{t('backup.loading')}</p></Delayed> :
          <p className="text-sm text-muted-foreground">{t('backup.noAccounts')}</p>}
    </SettingsGroup>
  }
  const options = (list: Account[]) => list.map(a => ({ value: a.id, label: a.displayName + ' · ' + a.emailAddress }))
  function select(value: string) {
    setIds([value])
    setView(value)
    setOpen(false)
    requestAnimationFrame(() => trigger.current?.focus({ preventScroll: true }))
  }
  function managePolicy(accountId: string) {
    select(accountId)
    setAutomatic(true)
    requestAnimationFrame(() => trigger.current?.closest('[data-settings-anchor]')?.scrollIntoView({ block: 'start' }))
  }
  const picker = <div ref={guide?.anchors.source} className="space-y-2">
    <div className="flex flex-wrap items-center justify-between gap-2 text-sm font-medium">
      {t(account ? 'backup.edit.mailbox' : 'backup.mailbox')}
      {current.length > 1 && <Button variant="outline" size="xs" disabled={targets.length === current.length}
        onClick={() => { setIds(current.map(a => a.id)); setView(account?.id); setOpen(false) }}>{t('backup.edit.all')}</Button>}
    </div>
    {multi ? <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger render={<Button variant="outline" className="w-full justify-between font-normal" />}>
        {t('backup.edit.selected', { total: targets.length })}<Chevron open={open} />
      </PopoverTrigger>
      <PopoverContent align="start" className="max-h-[min(20rem,var(--available-height))] w-[min(24rem,calc(100vw-3rem))] gap-1 overflow-y-auto">
        {current.map(a => <label key={a.id} className="flex min-h-9 items-center gap-2 text-sm wrap-anywhere">
          <Checkbox className="after:pointer-events-none" checked={ids.includes(a.id)} onCheckedChange={checked => {
            const next = checked ? [...ids, a.id] : targets.filter(target => target.id !== a.id).map(target => target.id)
            if (next.length === 1) select(next[0])
            else setIds(next)
          }} /><bdi>{a.displayName} · {a.emailAddress}</bdi>
        </label>)}
        <Button variant="outline" onClick={() => select(account.id)}>{t('backup.edit.single')}</Button>
      </PopoverContent>
    </Popover> : <BackupSelect triggerRef={trigger} label={t('backup.mailbox')} value={id} onChange={select}
      options={options(current)} history={detached.map(s => ({ value: s.sourceId, label: [t('backup.history'), s.address, backupTime(s.detachedAt!)].join(' · ') }))} />}
  </div>
  const browsing = !!source && guide?.position.library === source.sourceId + '/' + source.sourceVersion
  return <>
    <BackupEditor picker={picker} accounts={targets} focus={focus} api={api} client={client} automatic={guide?.position.topic === 'basic' && guide.position.index === 4 ? guide.position.auto ?? automatic : automatic}
      setAutomatic={setAutomatic} onStarted={(key, run) => setRuns(prev => ({ ...prev, [key]: { started: run, selected: run } }))}
      tour={account && guide && !browsing ? { multiple: current.length > 1, source, mirror: mirror(account) } : undefined} />
    <SourcePanel key={panel} sourceRange={sourceRange} run={panel ? runs[panel]?.started : undefined}
      selectedRun={panel ? runs[panel]?.selected : undefined}
      selectRun={panel ? selected => setRuns(prev => ({ ...prev, [panel]: { ...prev[panel], selected } })) : undefined}
      picker={!account ? picker : multi ?
      <SettingsRow label={t('backup.edit.byAccount')} stack><BackupSelect label={t('backup.edit.byAccount')} value={account.id} onChange={setView} options={options(targets)} /></SettingsRow> : undefined}
      manage={() => account && managePolicy(account.id)}
      history={account && source ? detached.filter(s => s.collectionId === source.collectionId) : undefined}
      client={client} api={api} account={account} source={source} />
    {!!sources.data.length && <ResultSection title={t('backup.manage')}>
      <Cleanup manage={managePolicy} key={'cleanup/' + panel} api={api} source={source} sourceRange={sourceRange} sources={sources.data} />
    </ResultSection>}
    <p className="-mt-3 px-1 text-xs leading-relaxed text-muted-foreground">{t('backup.upgrade')}</p>
  </>
}

export function BackupDialog({ client, api, folder, account, close }: BackupHost & { folder: Folder; account: Account; close: () => void }) {
  const { t } = useTranslation('mail')
  const sources = useSources({ client, api })
  const source = sources.data?.find(s => s.accountId === account.id)
  const { range, sourceRange } = useAccountRange({ api, client }, source, account, true)
  const path = range && folderPaths(range).get(folder.id)
  return <Dialog open onOpenChange={open => { if (!open) close() }}>
    <DialogContent className="max-h-[90dvh] overflow-auto text-sm sm:max-w-lg">
      <DialogTitle>{t('backup.now')}</DialogTitle>
      <DialogDescription className="select-text wrap-anywhere">{account.emailAddress} · {path ?? folderLabel(folder)}</DialogDescription>
      <SourcePanel key={account.mailboxSourceId} quick api={api} client={client} account={account} folderId={folder.id} source={source} sourceRange={sourceRange} />
    </DialogContent>
  </Dialog>
}
