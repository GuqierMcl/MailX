import { useState } from 'react'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import { useTranslation } from 'react-i18next'
import { SettingsSegmentedControl } from '@/features/settings/settings-layout'
import type { Account } from '@/generated/accounts'
import type { BackupPreview, BackupScope, BackupSelection, MailBackupClient } from '@/lib/mail-backup'
import { formatSize } from '@/features/mail/format'
import { DateField } from './controls'
import { backupTime } from './date'
import { Coverage } from './coverage'
import type { DatePick } from './ranges'

export function DateOptions({ value, automatic, saved, multiple, disabled, onChange }: {
  value: DatePick; automatic: boolean; saved?: string | null; multiple?: boolean; disabled: boolean; onChange: (date: DatePick) => void
}) {
  const { t } = useTranslation('mail')
  const hint = value.mode === 'now' ? t('backup.fromNowHint') : value.mode === 'saved' && multiple ? t('backup.edit.keepDates') :
    value.mode === 'saved' && saved ? t('backup.useSaved', { stamp: backupTime(saved) }) : value.mode === 'fixed' ?
      t('backup.localTime', { zone: Intl.DateTimeFormat().resolvedOptions().timeZone }) : t('backup.allHint')
  return <div className="flex w-full min-w-0 flex-col gap-2 @lg/field-group:flex-row @lg/field-group:items-center @lg/field-group:justify-between">
    <div className="min-w-0 space-y-1">
      <div className="text-sm font-medium">{t('backup.since')}</div>
      <p className="text-xs leading-relaxed text-muted-foreground">{hint}</p>
    </div>
    <div className="flex min-w-0 flex-col gap-2 @lg/field-group:shrink-0 [&>[role=radiogroup]]:flex-wrap [&_[role=radio]]:h-auto [&_[role=radio]]:min-h-7 [&_[role=radio]]:flex-1 [&_[role=radio]]:justify-center [&_[role=radio]]:px-2 [&_[role=radio]]:whitespace-nowrap">
      <SettingsSegmentedControl<DatePick['mode']> ariaLabel={t('backup.since')} disabled={disabled} value={value.mode}
        onChange={mode => onChange({ mode, day: value.day })} options={[
          ...(multiple || saved ? [{ value: 'saved' as const, label: t(multiple ? 'backup.edit.perDate' : 'backup.savedMode') }] : []),
          { value: 'all', label: t('backup.allDates') }, { value: 'fixed', label: t('backup.fixed') },
          ...(automatic ? [{ value: 'now' as const, label: t('backup.fromNow') }] : []),
        ]} />
      {value.mode === 'fixed' && <DateField label={t('backup.fixed')} placeholder={t('backup.pickStart')} value={value.day ?? ''}
        onChange={day => onChange({ mode: 'fixed', day })} disabled={disabled} />}
    </div>
  </div>
}

export function Risk({ account, scope }: { account: Account; scope: BackupScope }) {
  const { t } = useTranslation('mail')
  return <p className="text-xs leading-relaxed text-muted-foreground">
    {'pop3' in account ? <>
      <span className="font-medium text-foreground">{account.pop3.leaveOnServer === 'keepForever' ? t('backup.keep') :
        account.pop3.leaveOnServer === 'deleteAfterFetch' ? t('backup.deleteNow') : t('backup.deleteLater', { days: account.pop3.leaveOnServerDays })}</span>
      {' '}{t('backup.popRisk')}
    </> : <>{t('backup.mirrorRisk')} {scope.canFetchOriginal && !scope.folders.some(f => f.role === 'sent') && t('backup.noSent')}</>}
  </p>
}

type PreviewProps = {
  api: MailBackupClient; scope: BackupScope; selection: BackupSelection; data?: BackupPreview; updating: boolean
}

// Keep only the last displayed result for this source. Submission always uses the live query.
export function Preview(props: PreviewProps) {
  const { accountId, mailboxSourceId, binding } = props.scope
  return <PreviewBody key={JSON.stringify([accountId, mailboxSourceId, binding])} {...props} />
}

function PreviewBody({ api, scope, selection, data: current, updating }: PreviewProps) {
  const { t } = useTranslation('mail')
  const rangeKey = JSON.stringify(selection)
  const [last, setLast] = useState<{ rangeKey: string; selection: BackupSelection; data: BackupPreview }>()
  const showSpinner = useDelayedFlag(updating, 400, 0)
  if (current && (last?.data !== current || last.rangeKey !== rangeKey)) {
    setLast({ rangeKey, selection, data: current })
  }
  if (!last) return <Delayed><p role="status" className="text-xs">{t('backup.runningHint')}</p></Delayed>
  const { data } = last
  return <div aria-busy={updating} className="space-y-2 text-xs leading-relaxed">
    <Coverage api={api} scope={scope} rangeKey={last.rangeKey} selection={last.selection} value={data} updating={updating} />
    {!!(data.unknownDate || data.unavailable || data.receptionGaps) && <p>{t('backup.gaps', data)}</p>}
    <details className="text-muted-foreground">
      <summary className="cursor-pointer">{t('backup.details')}{showSpinner && <Spinner className="ms-2 inline size-3" aria-label={t('backup.runningHint')} />}</summary>
      <p>{t('backup.preview', data)}</p><p>{t('backup.copies', data)}</p><p>{t('backup.extra', data)}</p>
      {scope.canFetchOriginal && !!data.networkRequests && <p>{t('backup.fetch', { ...data, size: data.unknownSizeRequests && !data.estimatedBytes ? t('backup.unknown') : formatSize(data.estimatedBytes) })}</p>}
    </details>
    {data.needsChoice && !scope.destinations && <p role="alert">{t('backup.needsChoice')}</p>}
  </div>
}
