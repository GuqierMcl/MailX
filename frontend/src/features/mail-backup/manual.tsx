import { useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import type { Account } from '@/generated/accounts'
import type { BackupImpact, BackupScope, BackupSelection, MailBackupClient } from '@/lib/mail-backup'
import { randomUuid } from '@/lib/uuid'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Destination } from './destination'
import { BackupError } from './controls'
import { dayBoundary } from './date'
import { DateOptions, Preview, Risk } from './range-fields'
import { scopeKey, type DatePick } from './ranges'

export function Impact({ value }: { value: BackupImpact }) {
  const { t } = useTranslation('mail')
  return <span className="block space-y-1 rounded-lg bg-muted/60 p-3 text-sm text-foreground">
    <span className="block">{t('backup.impact', value)}</span>
    <span className="block">{t('backup.impactScope', value)}</span>
    <span className="block text-muted-foreground">{t('backup.impactHint')}</span>
  </span>
}

type Props = { api: MailBackupClient; account: Account; folderId: string; quick: true; onStarted: (id: string) => void }

// The context-menu shortcut always names a single folder and never loads or edits a policy.
export function ManualBackup(props: Props) {
  const { t } = useTranslation('mail')
  const { api, account } = props
  const scope = useQuery({ queryKey: scopeKey(account), queryFn: () => api.scope(account.id), staleTime: 0 })
  const [revision, setRevision] = useState(0)
  if (scope.isError || (scope.data && scope.data.mailboxSourceId !== account.mailboxSourceId)) return <BackupError retry={() => void scope.refetch()} />
  if (!scope.data) return <Delayed><p role="status">{t('backup.loading')}</p></Delayed>
  return <Range key={scope.data.mailboxSourceId + revision} {...props} scope={scope.data} reload={() => setRevision(n => n + 1)} />
}

function Range({ api, account, folderId, onStarted, scope, reload }: Props & { scope: BackupScope; reload: () => void }) {
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const [expected, setExpected] = useState(scope.binding?.collectionId)
  const changedElsewhere = !!scope.binding && expected !== scope.binding.collectionId
  const [date, setDate] = useState<DatePick>({ mode: 'all' })
  const selection: BackupSelection = {
    accountId: account.id, mailboxSourceId: scope.mailboxSourceId, binding: scope.binding, folderIds: [folderId],
    since: date.mode === 'fixed' ? dayBoundary(date.day ?? '') ?? null : null,
    timeZone: date.mode === 'fixed' ? Intl.DateTimeFormat().resolvedOptions().timeZone : null,
  }
  const lost = !scope.folders.some(f => f.id === folderId)
  const eligible = !lost && (date.mode !== 'fixed' || !!selection.since)
  const preview = useQuery({ queryKey: ['mail-backup', 'preview', selection], queryFn: () => api.preview(selection), enabled: eligible, staleTime: 0 })
  const attempt = useRef<{ key: string; id: string } | null>(null)
  const start = useMutation({
    mutationFn: async () => {
      const key = JSON.stringify(selection)
      if (attempt.current?.key !== key) attempt.current = { key, id: randomUuid() }
      return api.start(attempt.current.id, selection)
    },
    onSuccess: run => {
      attempt.current = null
      setExpected(run.collectionId)
      onStarted(run.id)
      cache.setQueryData(['mail-backup', 'run', run.id], run)
    },
    onSettled: () => cache.invalidateQueries({ queryKey: ['mail-backup'] }),
  })
  const data = eligible ? preview.data : undefined
  const ready = !scope.destinations && !changedElsewhere && !start.isPending && data && !data.needsChoice && !preview.isFetching && !preview.isError
  return <fieldset disabled={start.isPending} className="flex min-w-0 flex-col gap-3">
    <Risk account={account} scope={scope} />
    {changedElsewhere ? <div role="alert">{t('backup.stale')} <Button variant="link" onClick={reload}>{t('backup.reload')}</Button></div> :
      scope.destinations && <Destination api={api} scope={scope} onBound={binding => setExpected(binding.collectionId)} />}
    {lost && <p role="alert">{t('backup.lostFolder')}</p>}
    <DateOptions value={date} onChange={setDate} automatic={false} disabled={start.isPending} />
    {eligible && !changedElsewhere && !preview.isError && <Preview api={api} scope={scope} selection={selection} data={data} updating={preview.isFetching} />}
    {(preview.isError || start.isError) && <BackupError />}
    <div className="flex flex-wrap items-center justify-end gap-2">
      <Button variant="ghost" onClick={() => void cache.invalidateQueries({ queryKey: ['mail-backup'] })}>{t('backup.refresh')}</Button>
      <Button disabled={!ready} onClick={() => start.mutate()}>{t('backup.now')}</Button>
    </div>
  </fieldset>
}
