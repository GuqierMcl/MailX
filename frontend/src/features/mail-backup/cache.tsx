import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import type { Account, OfflineWindow } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { formatSize } from '@/features/mail/format'
import { OFFLINE_WINDOWS, offlineExceedsSync } from '@/features/mail/offline-window'
import { useSettings, useUpdateMailSettings } from '@/features/settings/settings-queries'
import { useGuide } from './tour-state'
import { BackupError, BackupSelect } from './controls'
import type { BackupHost } from './manager'

function WindowSelect({ label, value, update, disabled, optional }: {
  label: string; value: OfflineWindow | null; update: (v: OfflineWindow | null) => void; disabled: boolean; optional?: boolean
}) {
  const { t } = useTranslation(['mail', 'settings'])
  const guide = useGuide()
  return <div className="flex min-w-0 flex-wrap items-center justify-between gap-2 text-sm">
    {label}
    <div className="w-44 max-w-full"><BackupSelect label={label} value={value ?? ''} disabled={disabled || !!guide}
      onChange={v => update(v as OfflineWindow || null)} options={[
        ...(optional ? [{ value: '', label: t('backup.inherit') }] : []),
        ...OFFLINE_WINDOWS.map(window => ({ value: window, label: t(`settings:offlineWindowOption.${window}`) })),
      ]} /></div>
  </div>
}

export function DefaultWindow({ client }: { client: MailxClient }) {
  const { t } = useTranslation(['mail', 'settings'])
  const settings = useSettings(client)
  const cache = useQueryClient()
  const update = useUpdateMailSettings(client)
  const mail = settings.data?.settings.mail
  return <div className="space-y-2 py-2 text-xs">
    {mail && <WindowSelect label={t('backup.global')} value={mail.offlineWindow ?? 'off'} disabled={update.isPending}
      update={v => update.mutate({ offlineWindow: v ?? 'off' }, { onSettled: () => void cache.invalidateQueries({ queryKey: ['mail-backup', 'cache'] }) })} />}
    {mail && offlineExceedsSync(mail.offlineWindow ?? 'off', mail.syncWindow) && <p>{t('settings:offlineWindowExceedsSyncHint')}</p>}
    {(settings.isError || update.isError) && <BackupError retry={() => void settings.refetch()} />}
  </div>
}

export function AccountWindow({ client, api, account }: BackupHost & { account: Account }) {
  const { t } = useTranslation(['mail', 'settings'])
  const cache = useQueryClient()
  const settings = useSettings(client)
  const mail = settings.data?.settings.mail
  const guide = useGuide()
  const window = account.offlineWindow ?? mail?.offlineWindow ?? 'off'
  const status = useQuery({ queryKey: ['mail-backup', 'cache', account.id, account.mailboxSourceId, window],
    queryFn: () => api.readingCache(account.id), staleTime: 0, enabled: window !== 'off' })
  const save = useMutation({
    mutationFn: (window: OfflineWindow | null) => api.updateWindow({
      accountId: account.id, mailboxSourceId: account.mailboxSourceId, expected: account.offlineWindow ?? null, window,
    }),
    onSettled: async () => {
      await Promise.all([cache.invalidateQueries({ queryKey: ['mail-backup'] }), cache.invalidateQueries({ queryKey: mailKeys.all })])
    },
  })
  return <div ref={guide?.anchors.prefetch} className="space-y-2 text-xs">
    <WindowSelect optional label={t('backup.override')} value={account.offlineWindow} update={save.mutate} disabled={save.isPending} />
    <p className="text-muted-foreground">{t('backup.cacheHint')}</p>
    {mail && offlineExceedsSync(window, account.syncWindow ?? mail.syncWindow) && <p>{t('settings:offlineWindowExceedsSyncHint')}</p>}
    {window !== 'off' && status.data && <p>{t('backup.cacheCounts', { ...status.data, size: formatSize(status.data.estimatedBytes) })}</p>}
    {(save.isError || status.isError) && <BackupError />}
  </div>
}
