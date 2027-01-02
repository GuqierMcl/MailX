import { useState, type ReactNode } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { Checkbox } from '@/components/ui/checkbox'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { loadMailTree } from '@/features/mail/mail-tree'
import { SettingsGroup, SettingsRow, SettingsSegmentedControl } from '@/features/settings/settings-layout'
import type { Account } from '@/generated/accounts'
import { mailKeys } from '@/lib/query-client'
import { Automatic } from './automatic'
import { BackupError } from './controls'
import { Destination } from './destination'
import { Chevron, FolderTypes } from './folder-picker'
import { applyFolders } from './folder-range'
import { DateOptions, Preview, Risk } from './range-fields'
import { initialDate, scopeKey, useRanges, type DatePick, type Draft, type RangeRow } from './ranges'
import { ConfirmRanges } from './submit'
import { useSubmit } from './use-submit'
import { BackupTour, type TourFacts } from './tour'
import { useGuide } from './tour-state'
import type { BackupHost } from './manager'

type Props = BackupHost & {
  accounts: Account[]; focus?: { accountId: string; folderId?: string }; tour?: TourFacts
  picker?: ReactNode; onStarted: (key: string, id: string) => void; later?: () => void
  automatic: boolean; setAutomatic: (value: boolean) => void
}

function rowIssue(row: RangeRow): TourFacts['status'] {
  if (row.stale) return 'stale'
  if (row.scope.destinations) return 'destination'
  if (!row.scope.folders.length) return 'sync'
  if (row.lost.length) return 'lost'
  if (!row.pick.ids.length) return 'choose'
  if (!row.valid) return 'date'
}

// Replace the batch total only when all mailboxes have returned for the new range.
function PreviewTotal({ previews, ready }: Pick<ReturnType<typeof useRanges>, 'previews' | 'ready'>) {
  const { t } = useTranslation('mail')
  const text = ready ? t('backup.edit.totalPreview', previews.reduce((sum, p) => ({
    protected: sum.protected + (p.data?.protectedCopies ?? 0),
    waiting: sum.waiting + (p.data?.waiting ?? 0),
    failed: sum.failed + (p.data?.failed ?? 0),
  }), { protected: 0, waiting: 0, failed: 0 })) : undefined
  const [last, setLast] = useState(text)
  if (text !== undefined && text !== last) setLast(text)
  return <p aria-busy={text === undefined}>{text ?? last}</p>
}

export function BackupEditor({ client, api, accounts, focus, tour, picker, onStarted, later, automatic, setAutomatic }: Props) {
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const guide = useGuide()
  const tree = useQuery({ enabled: !!accounts.length, queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client) })
  const { rows, errors, edit, reset, previews, ready } = useRanges(api, accounts, tree.data?.folders, automatic)
  const [opened, setOpened] = useState<Record<string, boolean>>({})
  const multi = accounts.length > 1
  const first = rows[0]
  const submit = useSubmit(api, onStarted, (row, auto) => {
    if (auto) reset([row.key])
    else if (!row.scope.binding) {
      const scope = cache.getQueryData<RangeRow['scope']>(scopeKey(row.account))
      if (scope?.binding) edit(r => r.key === row.key ? { binding: scope.binding } : undefined)
    }
  })
  // History has no editable targets. Keep per-mailbox drafts across visits.
  if (!accounts.length) return null
  const busy = submit.busy
  const unavailable = !!errors.length || tree.isError
  const pending = !first || rows.length !== accounts.length
  const refresh = () => {
    void cache.invalidateQueries({ queryKey: mailKeys.tree() })
    void cache.invalidateQueries({ queryKey: ['mail-backup'] })
  }
  function change(key: string, patch: Partial<Draft>) {
    edit(row => row.key === key ? patch : undefined)
  }
  function mode(auto: boolean) {
    setAutomatic(auto)
    if (!auto) edit(row => row.fromNow ? { date: initialDate(row.policy) } : undefined)
  }
  const commonDate: DatePick = !multi || rows.every(r => r.draft.date.mode === first.draft.date.mode && r.draft.date.day === first.draft.date.day)
    ? first?.draft.date : { mode: 'saved' }
  const total = rows.reduce((sum, r) => sum + r.pick.ids.length - r.lost.length, 0)
  const summary = multi ? t('backup.edit.summary', { accounts: rows.length, folders: total }) :
    first?.account.emailAddress + ' · ' + t('backup.edit.counts', { count: total })
  const affected = rows.some(r => r.changed)
  const blocked = rows.some((r, i) => rowIssue(r) || previews[i].isError || previews[i].data?.needsChoice)
  const firstPreview = first?.valid && !first.fromNow ? previews[0]?.data : undefined
  const state: TourFacts['status'] = unavailable ? 'error' : pending ? 'loading' : rowIssue(first) ?? (first.fromNow ? 'now' :
    previews[0].isError ? 'error' : previews[0].isFetching ? 'loading' : undefined)
  const content = <>
    {picker && <div data-settings-row="" className={guide ? undefined : 'sticky top-0 z-10 bg-(--settings-card)'} inert={busy}>{picker}</div>}
    {unavailable ? <div className="space-y-2">
      {errors.map(a => <p key={a.id} className="text-sm wrap-anywhere">{a.emailAddress} · {t('backup.edit.fix')}</p>)}
      <BackupError retry={refresh} />
    </div> : pending ? <Delayed><p role="status">{t('backup.loading')}</p></Delayed> : <>
      <SettingsRow ref={guide?.anchors.mode} label={t('backup.edit.mode')}
        description={t(!automatic ? 'backup.manualHint' : !multi && first.policy.state === 'paused' ? 'backup.edit.pausedHint' : 'backup.edit.autoHint')}>
        <SettingsSegmentedControl ariaLabel={t('backup.edit.mode')} value={automatic ? 'auto' : 'once'} disabled={busy}
          onChange={v => mode(v === 'auto')} options={[{ value: 'once', label: t('backup.edit.once') }, { value: 'auto', label: t('backup.auto') }]} />
      </SettingsRow>
      <div data-settings-row="" ref={guide?.anchors.dates} className="[&_[role=radio]]:scroll-mt-16">
        <DateOptions automatic={automatic} multiple={multi} saved={first.policy.state === 'off' ? null : first.policy.since} value={commonDate} disabled={busy}
          onChange={date => edit(row => ({ date: date.mode === 'saved' ? initialDate(row.policy) : date }))} />
      </div>
      <div data-settings-row="" className="space-y-2 [&_button]:scroll-mt-16 [&_[role=checkbox]]:scroll-mt-16">
        <div ref={guide?.anchors.folders}>
          <FolderTypes focusId={!multi && focus?.accountId === first.account.id ? focus?.folderId : undefined} customRef={guide?.anchors.custom} key={multi ? 'batch' : first.key} picks={rows.map(r => r.pick)} disabled={busy}
            onPick={(index, ids) => change(rows[index].key, { ids })} onChange={action => edit(row => ({ ids: applyFolders(row.pick, action) }))} />
        </div>
        {multi && <div className="space-y-1 pt-2"><p className="text-sm font-medium">{t('backup.edit.customize')}</p>
          <p className="text-xs text-muted-foreground">{t('backup.edit.applyHint')}</p></div>}
        <div ref={guide?.anchors.details} className="space-y-2">
          {rows.map((row, index) => {
            const { account, scope, selection, key, pick, draft, policy } = row
            const preview = previews[index]
            const data = row.valid && !row.fromNow ? preview.data : undefined
            const issue = rowIssue(row)
            const problem = issue || preview.isError || data?.needsChoice
            const show = !multi || (opened[key] ?? !!problem)
            const reload = () => reset([key])
            return <div key={key} className="min-w-0 space-y-2">
              {multi && <Button variant="ghost" disabled={busy} aria-expanded={show} onClick={() => setOpened(p => ({ ...p, [key]: !show }))}
                className="h-auto w-full flex-wrap justify-start gap-x-2 gap-y-1 px-0 py-2 text-start whitespace-normal">
                <Chevron open={show} /><span className="flex min-w-0 flex-1 flex-col gap-1 wrap-anywhere"><bdi>{account.displayName}</bdi>
                  <bdi className="text-xs font-normal text-muted-foreground">{account.emailAddress}</bdi></span>
                <span className="text-xs font-normal text-muted-foreground">{problem ? t('backup.edit.error') : 'pop3' in account ? t('backup.edit.popOnly') :
                  t('backup.edit.fraction', { selected: pick.ids.length, total: pick.range.all.length })}</span>
              </Button>}
              {show && <>
                {multi && <DateOptions automatic={automatic} value={draft.date} saved={policy.state === 'off' ? null : policy.since} disabled={busy} onChange={date => change(key, { date })} />}
                {multi && <FolderTypes picks={[pick]} disabled={busy} onPick={(_, ids) => change(key, { ids })}
                  onChange={action => change(key, { ids: applyFolders(pick, action) })} />}
                {row.lost.map(id => <label key={id} className="flex items-center gap-2 text-sm">
                  <Checkbox disabled={busy} checked onCheckedChange={() => change(key, { ids: pick.ids.filter(v => v !== id) })} />
                  {t('backup.lostFolder')}
                </label>)}
                <Risk account={account} scope={scope} />
                {row.stale ? <p role="alert" className="text-xs">{t('backup.stale')} <Button variant="link" onClick={reload}>{t('backup.reload')}</Button></p> :
                  scope.destinations && <Destination api={api} scope={scope} onBound={binding => change(key, { binding })} later={later} />}
                {(issue === 'sync' || issue === 'choose') && <p role="status" className="text-xs">{t(issue === 'choose' ? 'backup.noFolders' : 'backup.lostFolder')}</p>}
                {preview.isError && <BackupError retry={() => void preview.refetch()} />}
                {row.valid && !row.fromNow && !preview.isError && <div ref={multi ? undefined : guide?.anchors.coverage}>
                  <Preview api={api} scope={scope} selection={selection} data={data} updating={preview.isFetching} />
                </div>}
                {!multi && automatic && !row.stale && <div ref={guide?.anchors.policy}><Automatic api={api} policy={policy} scope={scope} selection={selection}
                  version={draft.version} setVersion={version => change(key, { version })} disabled={busy || !!guide}
                  onStarted={id => onStarted(key, id)} reload={reload} /></div>}
              </>}
            </div>
          })}
        </div>
      </div>
      {multi && <div ref={guide?.anchors.coverage} className="space-y-1 text-xs leading-relaxed text-muted-foreground" data-settings-row="">
        <strong className="text-foreground">{t('backup.edit.selectedCoverage')}</strong>
        {blocked ? <p role="alert">{t('backup.edit.blocked')}</p> : rows.every(r => !r.fromNow) &&
          <PreviewTotal key={JSON.stringify(rows.map(r => [r.key, r.scope.binding]))} previews={previews} ready={ready} />}
      </div>}
      {submit.failed && <BackupError />}
      <div ref={guide?.anchors.auto} data-settings-row="" className="flex flex-wrap items-center justify-end gap-2">
        <bdi className="me-auto text-xs wrap-anywhere text-muted-foreground">{summary}</bdi>
        <Button disabled={busy} variant="ghost" onClick={refresh}>{t('backup.refresh')}</Button>
        {automatic && !affected ? <span className="text-xs">{t('backup.edit.same')}</span> :
          <Button ref={guide?.anchors.once} disabled={!ready || busy || !!guide} onClick={() => submit.submit(rows, automatic)}>
            {t(multi ? automatic ? 'backup.edit.reviewAuto' : 'backup.edit.review' : !automatic ? 'backup.now' : first.policy.state === 'off' ? 'backup.enable' : 'backup.change')}
          </Button>}
      </div>
    </>}
    <ConfirmRanges state={submit} rows={rows} ready={ready} />
    {tour && <BackupTour {...tour} batch={multi} automatic={automatic} custom={rows.some(row => !!row.pick.range.groups.get('other')?.length)} policy={first?.policy} fromNow={first?.fromNow} preview={firstPreview} status={state} />}
  </>
  return picker ? <SettingsGroup title={t('backup.edit.title')} anchor="offlineStorage.backups">{content}</SettingsGroup> :
    <div className="min-w-0 space-y-3">{content}</div>
}
