import { useTranslation } from 'react-i18next'
import { Switch } from '@/components/ui/switch'
import { Button } from '@/components/ui/button'
import { SettingsGroup, SettingsRow } from '@/features/settings/settings-layout'
import type { Config, Snapshot } from './api'
import { ExportError } from './folders'
import type { ExportControls } from './save-settings'

export function ExportEnableSwitch({ controls, choose, summary = false }: {
  controls: ExportControls; choose: (settings: Config) => void; summary?: boolean
}) {
  const { t } = useTranslation('settings')
  const { query, save } = controls
  const state = query.data
  if (!state) return null
  const { settings, mounted, problem } = state
  return <SettingsRow label={t('exports.enable')} description={t(summary ? 'exports.hint' : 'exports.scope')}>
    <Switch aria-label={t('exports.enable')} checked={settings.enabled}
      disabled={save.busy || query.isError || (!mounted && !settings.enabled)}
      onCheckedChange={enabled => {
        if (enabled && (!settings.folder || problem)) choose(settings)
        else save.mutate({ field: 'enabled', settings, value: enabled })
      }} />
  </SettingsRow>
}

export function SaveFeedback({ controls, field }: { controls: ExportControls; field?: 'enabled' | 'independent' }) {
  const { t } = useTranslation('settings')
  const { save, query } = controls
  if (field && save.variables?.field !== field) return null
  if (save.isError) return <ExportError error={save.error} />
  return save.isSuccess && save.data.settings.revision === query.data?.settings.revision
    ? <p role="status" className="text-xs text-muted-foreground">{t('exports.saved')}</p> : null
}

export function ExportRetry({ query }: Pick<ExportControls, 'query'>) {
  const { t } = useTranslation('settings')
  return <div className="flex flex-wrap items-center gap-2">
    {query.isError && <ExportError error={query.error} />}
    <Button type="button" size="xs" variant="outline" disabled={query.isFetching}
      onClick={() => void query.refetch()}>{t('exports.recheck')}</Button>
  </div>
}

export function ConnectionStatus({ mounted }: Pick<Snapshot, 'mounted'>) {
  const { t } = useTranslation('settings')
  return <span className="inline-flex items-center gap-2 text-xs">
    <span aria-hidden className={`size-1.5 rounded-full ${mounted ? 'bg-emerald-500' : 'bg-amber-500'}`} />
    {t(mounted ? 'exports.connected' : 'exports.disconnected')}
  </span>
}

export function ExportSettingsSummary({ controls, open }: {
  controls: ExportControls; open: (initial?: Config) => void
}) {
  const { t } = useTranslation('settings')
  const { query } = controls
  if (query.isPending || query.data === null) return null
  const { settings, mounted, problem } = query.data ?? {}
  const action = !mounted ? 'exports.viewConfig' : problem ? 'exports.repairConfig' : 'exports.configure'
  return <SettingsGroup title={t('exports.title')}>
    {query.isError && <ExportRetry query={query} />}
    {settings && <>
      <ExportEnableSwitch controls={controls} choose={open} summary />
      <dl data-settings-row="" className="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] items-center gap-x-4 gap-y-2.5 text-xs leading-relaxed">
        <dt className="text-muted-foreground">{t('exports.connection')}</dt>
        <dd className="text-right"><ConnectionStatus mounted={!!mounted} /></dd>
        <dt className="text-muted-foreground">{t('exports.default')}</dt>
        <dd className="select-text text-right wrap-anywhere"><bdi>{settings.folder?.path ?? t('exports.noFolder')}</bdi></dd>
        <dt className="text-muted-foreground">{t('exports.method')}</dt>
        <dd className="text-right wrap-anywhere">{t(settings.independent ? 'exports.independent' : 'exports.preferLinks')}</dd>
      </dl>
      {problem && <p role="status" className="text-xs text-destructive">
        {mounted ? t('exports.unavailableFolder') : t('exports.' + problem, { defaultValue: t('exports.offline') })}
      </p>}
      <div data-settings-row="" className="flex flex-wrap items-center gap-2">
        <SaveFeedback controls={controls} />
        <Button data-export-configure="" type="button" size="sm" variant="outline" className="ml-auto"
          onClick={() => open()}>{t(action)}</Button>
      </div>
    </>}
  </SettingsGroup>
}
