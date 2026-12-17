import { useCallback, useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Switch } from '@/components/ui/switch'
import { formatSize } from '@/features/mail/format'
import { errorText } from '@/i18n/errors'
import { supports } from '@/lib/host/capabilities'
import type { AttachmentStorageInfo, MailxClient } from '@/lib/mailx-client'
import { SettingsGroup, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { DEFAULT_ATTACHMENT_STORAGE, useSettings, useUpdateAttachmentStorage } from './settings-queries'

/** The retention choices the host accepts; anything else is refused. */
const RETENTION_DAYS = [7, 30, 90, 180, 365]

export function AttachmentStoragePane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const settings = useSettings(client)
  const update = useUpdateAttachmentStorage(client)
  const [info, setInfo] = useState<AttachmentStorageInfo | null>(null)
  const [failure, setFailure] = useState<unknown>(null)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)

  const refresh = useCallback(() => {
    if (!client.attachmentStorageInfo) return
    client.attachmentStorageInfo().then(
      (next) => { setInfo(next); setFailure(null) },
      (error: unknown) => { setInfo(null); setFailure(error) },
    )
  }, [client])

  useEffect(() => { refresh() }, [refresh])

  const stored = settings.data?.settings.attachments ?? DEFAULT_ATTACHMENT_STORAGE
  const dayOptions: Record<string, string> = Object.fromEntries(
    RETENTION_DAYS.map((days) => [String(days), t('attachmentStorageDays', { count: days })]),
  )

  // The host applies a changed read-only switch to the copies already on disk;
  // a settings write alone cannot reach them.
  const change = async (patch: { autoCleanup?: boolean; retentionDays?: number; readOnly?: boolean }) => {
    setNotice(null)
    setBusy(true)
    try {
      await update.mutateAsync(patch)
      if (patch.readOnly !== undefined && client.attachmentStorageSync) {
        const synced = await client.attachmentStorageSync()
        setNotice(t('attachmentStorageReadOnlyApplied', { count: synced.applied }))
      }
    } catch {
      // SettingsSaveError below explains a failed write.
    } finally {
      setBusy(false)
    }
  }

  const cleanup = async () => {
    if (!client.attachmentStorageCleanup) return
    setNotice(null)
    setBusy(true)
    try {
      const report = await client.attachmentStorageCleanup()
      const removed = report.removed > 0
        ? t('attachmentStorageCleaned', { count: report.removed, size: formatSize(report.freedBytes) })
        : t('attachmentStorageCleanedNone')
      setNotice(report.skipped > 0
        ? `${removed} ${t('attachmentStorageCleanupSkipped', { count: report.skipped })}`
        : removed)
      refresh()
    } catch (error) {
      setFailure(error)
    } finally {
      setBusy(false)
    }
  }

  const reveal = async () => {
    if (!client.attachmentStorageReveal) return
    setBusy(true)
    try {
      await client.attachmentStorageReveal()
    } catch (error) {
      setFailure(error)
    } finally {
      setBusy(false)
    }
  }

  const available = Boolean(settings.data)
  // Only the desktop shell keeps copies on disk; a web session has nothing to
  // show here and says so instead of offering dead buttons.
  const local = supports('attachmentStorage')
  const usage = t('attachmentStorageUsage', {
    count: info?.fileCount ?? 0,
    size: formatSize(info?.totalBytes ?? 0),
  })

  return <SettingsPage>
    <SettingsGroup title={t('attachmentStorage')} description={t('attachmentStorageHint')}>
      <SettingsRow label={t('attachmentStorageAutoCleanup')} description={t('attachmentStorageAutoCleanupHint')} htmlFor="attachments.autoCleanup">
        <Switch id="attachments.autoCleanup" checked={stored.autoCleanup} disabled={!available || busy}
          onCheckedChange={(autoCleanup) => void change({ autoCleanup })} />
      </SettingsRow>
      <SettingsRow label={t('attachmentStorageRetention')} description={t('attachmentStorageRetentionHint')} htmlFor="attachments.retentionDays">
        <Select value={String(stored.retentionDays)} items={dayOptions} disabled={!available || busy}
          onValueChange={(value) => { if (value) void change({ retentionDays: Number(value) }) }}>
          <SelectTrigger id="attachments.retentionDays" aria-label={t('attachmentStorageRetention')} className="w-40"><SelectValue /></SelectTrigger>
          <SelectContent>{RETENTION_DAYS.map((days) => (
            <SelectItem key={days} value={String(days)}>{dayOptions[String(days)]}</SelectItem>
          ))}</SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('attachmentStorageReadOnly')} description={t('attachmentStorageReadOnlyHint')} htmlFor="attachments.readOnly">
        <Switch id="attachments.readOnly" checked={stored.readOnly} disabled={!available || busy}
          onCheckedChange={(readOnly) => void change({ readOnly })} />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['autoCleanup', 'retentionDays', 'readOnly']} />
    </SettingsGroup>
    {local && <SettingsGroup title={t('attachmentStorageLocation')} description={t('attachmentStorageLocationHint')}>
      <SettingsRow label={t('attachmentStorageUsageLabel')} description={info?.directory ?? usage}>
        <Button size="sm" variant="outline" disabled={!client.attachmentStorageReveal || busy}
          onClick={() => void reveal()}>
          {t('attachmentStorageOpenFolder')}
        </Button>
      </SettingsRow>
      <SettingsRow label={t('attachmentStorageCleanup')} description={t('attachmentStorageCleanupHint')}>
        <Button size="sm" variant="outline" disabled={!client.attachmentStorageCleanup || busy}
          onClick={() => void cleanup()}>
          {t('attachmentStorageCleanupAction')}
        </Button>
      </SettingsRow>
      {notice && <p className="py-2 text-xs text-muted-foreground" role="status">{notice}</p>}
      {failure ? <ErrorNotice message={t('attachmentStorageInfoFailed')} detail={errorText(failure)}
        actionLabel={t('retry')} onAction={refresh} /> : null}
    </SettingsGroup>}
    <SettingsGroup title={t('attachmentStoragePlaintextTitle')} description={t('attachmentStoragePlaintext')}>
      {!local && <SettingsRow label={t('attachmentStorageLocalOnly')} description={t('attachmentStorageLocalOnlyHint')} />}
    </SettingsGroup>
  </SettingsPage>
}
