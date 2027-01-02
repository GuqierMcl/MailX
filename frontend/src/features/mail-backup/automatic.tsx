import { BackupError } from './controls'
import { useRef } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useScopePaths } from './folders'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import { SettingsDisclosure, SettingsRow } from '@/features/settings/settings-layout'
import { randomUuid } from '@/lib/uuid'
import type { BackupPolicy, BackupScope, BackupSelection, MailBackupClient, PolicyAction } from '@/lib/mail-backup'

type Props = { api: MailBackupClient; scope: BackupScope; policy: BackupPolicy; selection: BackupSelection
  version: number; setVersion: (version: number) => void
  disabled: boolean; onStarted: (id: string) => void; reload: () => void }

function policyDate(since: string, timeZone: string | null, locale: string) {
  const instant = new Date(since)
  try {
    return instant.toLocaleString(locale, { timeZone: timeZone ?? 'UTC' }) + ' ' + (timeZone ?? 'UTC')
  } catch {
    // A second browser may use a different time zone database.
    return instant.toUTCString()
  }
}

export function Automatic({ api, scope, policy, selection, version, setVersion, disabled, onStarted, reload }: Props) {
  const { t, i18n } = useTranslation('mail')
  const paths = useScopePaths(scope)
  const cache = useQueryClient()
  const intent = useRef<{ id: string; key: string } | null>(null)
  const stale = version !== policy.version
  const folders = policy.folderIds.map(id => paths.get(id) ?? t('backup.lostFolder')).join(' · ')
  const update = useMutation({
    mutationFn: async (action: PolicyAction) => {
      const target = { ...selection, folderIds: policy.folderIds, since: policy.since, timeZone: policy.timeZone }
      const operation = { version, action, selection: target, fromNow: false }
      const key = JSON.stringify(operation)
      if (key !== intent.current?.key) intent.current = { key, id: randomUuid() }
      return api.updatePolicy({ ...operation, requestId: intent.current.id })
    },
    onSuccess: (id, action) => {
      intent.current = null
      if (id) onStarted(id)
      if (action !== 'recheck') setVersion(version + 1)
    },
    onSettled: async (_, error, action) => {
      await cache.invalidateQueries({ queryKey: ['mail-backup'] })
      if (!error && action === 'disable') reload()
    },
  })
  if (policy.state === 'off') return null
  const paused = policy.state === 'paused'
  const busy = update.isPending || disabled
  const conflict = stale && !update.isPending
  const hasIssues = !!(policy.pending || policy.failed || policy.unknownDate || policy.coverageGaps)
  return <div className="space-y-3">
    <SettingsRow label={t('backup.savedRange')} wideControl description={<span className="wrap-anywhere">
        {t('backup.foldersAuto', { folders, since: policy.since ? policyDate(policy.since, policy.timeZone, i18n.language) : t('backup.allDates') })}
        <span className="block">{t(paused ? 'backup.pausedHint' : 'backup.policyHint')}</span>
        {hasIssues && <span className="block text-foreground">{t('backup.policyCounts', policy)}</span>}
      </span>}>
        {!conflict && <Button variant="outline" disabled={busy} onClick={() => update.mutate(paused ? 'resume' : 'pause')}>
          {t(paused ? 'backup.resume' : 'backup.pause')}
        </Button>}
      </SettingsRow>
    {update.isError && <BackupError />}
    {!conflict && <SettingsDisclosure title={t('backup.moreActions')} summary={t('backup.auto')}>
      {!paused && <div><Button variant="outline" disabled={busy} onClick={() => update.mutate('recheck')}>{t('backup.recheck')}</Button></div>}
      <details className="space-y-2 text-sm">
        <summary className="cursor-pointer text-destructive">{t('backup.disable')}</summary>
        <p className="text-xs text-muted-foreground">{t('backup.disableHint')}</p>
        <Button variant="destructive" disabled={busy} onClick={() => update.mutate('disable')}>{t('backup.disable')}</Button>
      </details>
    </SettingsDisclosure>}
  </div>
}
