import { useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { BackupError, BackupSelect } from './controls'
import { Button } from '@/components/ui/button'
import type { MailBackupClient, BackupRetention, RetentionDays, RetentionPreview } from '@/lib/mail-backup'

export function Retention({ api }: { api: MailBackupClient }) {
  const { t } = useTranslation('mail')
  const status = useQuery({ queryKey: ['mail-backup', 'retention'], queryFn: () => api.retention() })
  if (!status.data) return status.isPending ? <p role="status">{t('backup.loading')}</p> : <BackupError retry={() => void status.refetch()} />
  const { settings, impact } = status.data
  return <section className="space-y-2 rounded-lg bg-muted/60 p-3 text-xs leading-relaxed">
    <h3 className="text-sm font-medium">{t('backup.clean.retention')}</h3>
    <p>{t('backup.clean.retentionHint')}</p>
    {!!settings.days && <p>{t('backup.clean.protected', impact)}</p>}
    <Edit key={settings.version} api={api} settings={settings} />
  </section>
}

function Edit({ api, settings }: { api: MailBackupClient; settings: BackupRetention }) {
  const { t } = useTranslation('mail')
  const cache = useQueryClient()
  const [days, setDays] = useState(settings.days)
  const preview = useMutation({ mutationFn: () => api.previewRetention({ version: settings.version, days }) })
  const confirm = useMutation({
    mutationFn: ({ id, version, days }: RetentionPreview) => api.confirmRetention({ id, version, days }),
    onSettled: () => cache.invalidateQueries({ queryKey: ['mail-backup', 'retention'] }),
  })
  const p = preview.data
  const busy = preview.isPending || confirm.isPending
  return <fieldset disabled={busy} className="min-w-0 space-y-2">
    <div className="flex flex-wrap items-center gap-2">
      <span className="me-auto">{t('backup.clean.duration')}</span>
      <div className="w-36 max-w-full">
        <BackupSelect label={t('backup.clean.duration')} disabled={!!p || busy} value={String(days)} onChange={v => setDays(Number(v) as RetentionDays)}
          options={[0, 7, 30, 90].map(count => ({ value: String(count), label: count ? t('backup.clean.days', { count }) : t('backup.clean.forever') }))} />
      </div>
      {!p && days !== settings.days && <Button variant="outline" onClick={() => preview.mutate()}>{t('backup.clean.checkDuration')}</Button>}
    </div>
    {busy && <p role="status">{t('backup.loading')}</p>}
    {p && <>
      <p role="status">{p.days ? t('backup.clean.immediate', p.impact) : t('backup.clean.stopExpiry')}</p>
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" onClick={() => { setDays(settings.days); preview.reset(); confirm.reset() }}>{t('backup.clean.cancel')}</Button>
        <Button onClick={() => confirm.mutate(p)}>{t('backup.clean.saveDuration')}</Button>
      </div>
    </>}
    {(preview.isError || confirm.isError) && <BackupError />}
  </fieldset>
}
