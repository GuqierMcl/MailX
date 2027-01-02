import { coverageCounts } from './coverage-counts'
import { BackupError } from './controls'
import { useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useScopePaths } from './folders'
import { useTranslation } from 'react-i18next'
import { backupTime } from './date'
import { Button } from '@/components/ui/button'
import type { BackupPreview, BackupScope, BackupSelection, MailBackupClient } from '@/lib/mail-backup'

type Props = {
  api: MailBackupClient; selection: BackupSelection; scope: BackupScope; value: BackupPreview; updating: boolean; rangeKey: string
}

export function Coverage({ api, scope, value, selection, updating, rangeKey }: Props) {
  const { t } = useTranslation('mail')
  const paths = useScopePaths(scope)
  const [cursor, setCursor] = useState<{ rangeKey: string; offset: number }>()
  if (cursor && cursor.rangeKey !== rangeKey) setCursor(undefined)
  const offset = cursor?.rangeKey === rangeKey ? cursor.offset : 0
  const next = useQuery({ queryKey: ['mail-backup', 'coverage', selection, offset],
    queryFn: () => api.coverage(selection, offset), enabled: offset > 0, staleTime: 0 })
  const page = offset ? next.data : value
  const { total, unknown, percent } = coverageCounts(value)
  return <div className="space-y-1.5" role="status">
    <strong>{total ? t('backup.coverage', { ...value, total, percent })
      : t(unknown ? 'backup.coverageUnknown' : 'backup.coverageEmpty')}</strong>
    {!!value.waiting && <span> · {t('backup.waitCount', { count: value.waiting })}</span>}
    {!!value.failed && <span> · {t('backup.failCount', { count: value.failed })}</span>}
    {total > 0 && <div role="progressbar" aria-label={t('backup.coverageLabel')} aria-valuemin={0} aria-valuemax={total}
      aria-valuenow={value.protectedCopies} className="h-1.5 overflow-hidden rounded-full bg-muted">
      <div className="h-full rounded-full bg-primary motion-safe:transition-[width]" style={{ width: (100 * value.protectedCopies / total) + '%' }} />
    </div>}
    {!!(value.incompleteFolders || value.uncertain) && <p>{t('backup.incomplete', value)}</p>}
    {value.verifiedAt && <p className="text-muted-foreground">{t('backup.verified', { stamp: backupTime(value.verifiedAt) })}</p>}
    {!!value.details.length && <details>
      <summary className="cursor-pointer">{t('backup.currentGaps')}</summary>
      {next.isError && <BackupError retry={() => void next.refetch()} />}
      <ul className="max-h-40 overflow-auto">{page?.details.map((d, index) => {
        return <li key={offset + index} className="select-text wrap-anywhere">
          <bdi>{paths.get(d.folderId) ?? t('backup.lostFolder')}</bdi> · <bdi>{d.subject || t('backup.untitled')}</bdi> · {t('backup.failure.' + d.reason, { defaultValue: t('backup.failure.unavailable') })}
        </li>
      })}</ul>
      {offset > 0 && <Button size="xs" variant="ghost" disabled={updating} onClick={() => setCursor(undefined)}>{t('backup.back')}</Button>}
      {page?.more && <Button size="xs" variant="ghost" disabled={updating || next.isFetching} onClick={() => setCursor({ rangeKey, offset: offset + page.details.length })}>{t('backup.more')}</Button>}
    </details>}
  </div>
}
