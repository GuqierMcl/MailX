import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { i18n } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { SETTINGS_CARD_CLASS, SettingsGroup, SettingsPage, SettingsRow } from './settings-layout'

/** Diagnostic events that the settings page lists as errors, mapped to their message key. */
const ERROR_EVENT_KEYS = {
  startup_failure: 'startupFailure',
  window_build_failed: 'windowBuildFailed',
  window_load_stalled: 'windowLoadStalled',
  window_load_failed: 'windowLoadFailed',
  sync_failure: 'syncFailure',
  sync_folder_failure: 'syncFolderFailure',
  panic: 'panic',
  ui_failure: 'uiFailure',
  verification_code_copy_failure: 'verificationCodeCopyFailure',
  inbox_prefetch_failure: 'inboxPrefetchFailure',
  received_as_failure: 'receivedAsFailure',
  local_body_unavailable: 'localBodyUnavailable',
  authoritative_body_corrupt: 'authoritativeBodyCorrupt',
  body_fetch: 'bodyFetchFailure',
  unread_indicator_failed: 'unreadIndicatorFailed',
  oauth_sign_in_failure: 'oauthSignInFailure',
  close_without_ui: 'closeWithoutUi',
} as const

type ErrorEventKey = keyof typeof ERROR_EVENT_KEYS

const INCLUDED_FIELDS = ['includedFields1', 'includedFields2', 'includedFields3', 'includedFields4'] as const
const EXCLUDED_FIELDS = ['excludedFields1', 'excludedFields2', 'excludedFields3', 'excludedFields4'] as const

function errorTitleKey(event: string): (typeof ERROR_EVENT_KEYS)[ErrorEventKey] | null {
  return Object.hasOwn(ERROR_EVENT_KEYS, event) ? ERROR_EVENT_KEYS[event as ErrorEventKey] : null
}

function formatTime(value: string): string {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return value
  return new Intl.DateTimeFormat(i18n.language || undefined, { dateStyle: 'medium', timeStyle: 'medium' }).format(date)
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`
}

/**
 * Local diagnostic logs: explains what MailX records, shows recent errors and
 * lets the user export the complete log file to attach to a report. Only typed
 * records already stored under the data directory's `logs/` folder are read or
 * exported, so neither this page nor its export can reveal mail or credentials.
 */
export function DiagnosticsPane({ client }: { client: MailxClient }) {
  const { t } = useTranslation('settings')
  const id = useId()
  const [exporting, setExporting] = useState(false)
  const [exported, setExported] = useState(false)
  const [exportError, setExportError] = useState<unknown>(null)
  const overview = useQuery({
    queryKey: ['diagnostics', 'overview'],
    queryFn: () => client.getDiagnosticsOverview(),
    retry: false,
  })
  const data = overview.data

  const exportLogs = async () => {
    if (exporting) return
    setExporting(true)
    setExported(false)
    setExportError(null)
    try {
      if (await client.exportDiagnostics() === 'saved') setExported(true)
    } catch (cause) {
      setExportError(cause)
    } finally {
      setExporting(false)
    }
  }

  return (
    <SettingsPage>
      <SettingsGroup title={t('diagnosticsPage.overviewTitle')} description={t('diagnosticsPage.overviewDescription')}>
        {overview.isPending && (
          <SettingsRow label={t('diagnosticsPage.statusLabel')}>
            <span role="status" className="text-sm text-muted-foreground">{t('diagnosticsPage.loading')}</span>
          </SettingsRow>
        )}
        {overview.isError && (
          <ErrorNotice
            message={t('diagnosticsPage.readFailed')}
            detail={errorText(overview.error)}
            actionLabel={t('retry')}
            onAction={() => void overview.refetch()}
            actionDisabled={overview.isFetching}
          />
        )}
        {data && (
          <>
            <SettingsRow
              label={t('diagnosticsPage.statusLabel')}
              description={t('diagnosticsPage.statusHint', { size: formatBytes(data.totalBytes) })}
            >
              <span role="status" className="text-sm text-muted-foreground tabular-nums">
                {data.entryCount > 0
                  ? t('diagnosticsPage.statusValue', { events: data.entryCount, errors: data.errorCount })
                  : t('diagnosticsPage.noRecords')}
              </span>
            </SettingsRow>
            <SettingsRow label={t('diagnosticsPage.lastErrorLabel')}>
              <span className="text-sm text-muted-foreground tabular-nums">
                {data.lastErrorAt ? formatTime(data.lastErrorAt) : t('diagnosticsPage.never')}
              </span>
            </SettingsRow>
            <SettingsRow
              label={t('diagnosticsPage.exportLabel')}
              description={data.entryCount > 0 ? t('diagnosticsPage.exportDescription') : t('diagnosticsPage.exportEmptyHint')}
            >
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={exporting || data.entryCount === 0}
                onClick={() => void exportLogs()}
              >
                {exporting ? t('diagnosticsPage.exporting') : t('diagnosticsPage.exportAction')}
              </Button>
            </SettingsRow>
            {exported && (
              <p role="status" data-settings-notice="" className="text-xs text-emerald-700 dark:text-emerald-400">
                {t('diagnosticsPage.exported')}
              </p>
            )}
            {exportError != null && (
              <ErrorNotice message={t('diagnosticsPage.exportFailed')} detail={errorText(exportError)} />
            )}
          </>
        )}
      </SettingsGroup>

      {data && (
        <SettingsGroup
          title={t('diagnosticsPage.recentTitle')}
          description={data.errorCount > data.recentErrors.length
            ? t('diagnosticsPage.recentDescription', { count: data.recentErrors.length })
            : undefined}
        >
          {data.recentErrors.length > 0 ? (
            <ul className="divide-y divide-(--settings-divider)">
              {data.recentErrors.map((entry, index) => {
                const key = errorTitleKey(entry.event)
                return (
                  <li key={`${entry.timestamp}-${entry.event}-${index}`} className="flex flex-col gap-1 py-2.5 first:pt-0 last:pb-0">
                    <div className="flex items-baseline justify-between gap-3">
                      <span className="text-sm font-medium">{key ? t(`diagnosticsPage.errors.${key}`) : entry.event}</span>
                      <time dateTime={entry.timestamp} className="shrink-0 text-xs text-muted-foreground tabular-nums">
                        {formatTime(entry.timestamp)}
                      </time>
                    </div>
                    {entry.detail && (
                      <code className="w-fit max-w-full rounded bg-muted px-1.5 py-0.5 text-[11px] break-all text-muted-foreground select-text">
                        {entry.detail}
                      </code>
                    )}
                  </li>
                )
              })}
            </ul>
          ) : (
            <p data-settings-notice="" className="text-xs text-muted-foreground">{t('diagnosticsPage.noErrors')}</p>
          )}
        </SettingsGroup>
      )}

      <section aria-labelledby={`${id}-fields`} className="flex flex-col gap-2">
        <h3 id={`${id}-fields`} className="px-1 text-xs font-medium text-muted-foreground">{t('diagnosticsPage.fieldsTitle')}</h3>
        <div className={`${SETTINGS_CARD_CLASS} px-4`}>
          <div className="flex flex-col gap-2 py-3">
            <p className="text-xs font-medium">{t('diagnosticsPage.includedTitle')}</p>
            <ul className="list-disc space-y-1 pl-4 text-xs leading-relaxed text-muted-foreground">
              {INCLUDED_FIELDS.map((key) => <li key={key}>{t(`diagnosticsPage.${key}`)}</li>)}
            </ul>
          </div>
          <div className="flex flex-col gap-2 border-t border-(--settings-divider) py-3">
            <p className="text-xs font-medium">{t('diagnosticsPage.excludedTitle')}</p>
            <ul className="list-disc space-y-1 pl-4 text-xs leading-relaxed text-muted-foreground">
              {EXCLUDED_FIELDS.map((key) => <li key={key}>{t(`diagnosticsPage.${key}`)}</li>)}
            </ul>
          </div>
        </div>
      </section>
    </SettingsPage>
  )
}
