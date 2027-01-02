import { useId, useState, type MouseEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, ArrowUpRight01Icon, Bug01Icon, BulbIcon, GithubIcon, News01Icon, SunriseIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { MailxWordmark } from '@/components/mailx-wordmark'
import { FieldGroup } from '@/components/ui/field'
import { AutoUpdateRow, InstalledReleaseNotesButton, UpdateSourceRow, UpdateStatusRow } from '@/features/updater/about-updates'
import { appLogoUrl, cachedAppearance } from '@/lib/appearance'
import { supports, transport } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { writeClipboardText } from '@/lib/clipboard'
import { SETTINGS_CARD_CLASS, SettingsPage } from './settings-layout'
import { useSettings } from './settings-queries'
import { useInstanceSettings } from './instance-settings'

const PROJECT_LINKS = [
  { key: 'github', anchor: 'about.github', url: 'https://github.com/GuqierMcl/MailX', icon: GithubIcon },
  { key: 'bug', anchor: 'about.bug', url: 'https://github.com/GuqierMcl/MailX/issues/new?template=bug_report.md', icon: Bug01Icon },
  { key: 'feature', anchor: 'about.feature', url: 'https://github.com/GuqierMcl/MailX/issues/new?template=feature_request.md', icon: BulbIcon },
  { key: 'releases', anchor: 'about.releases', url: 'https://github.com/GuqierMcl/MailX/releases', icon: News01Icon },
] as const

function WebUpdateStatus({ client }: { client: MailxClient }) {
  const { t } = useTranslation(['settings', 'common'])
  const instance = useInstanceSettings()
  if (instance.isError) return (
    <ErrorNotice message={t('webServer.readFailed')} actionLabel={t('retry')}
      onAction={() => void instance.refetch()} actionDisabled={instance.isFetching} />
  )
  if (instance.data?.updateCheckEnabled) return <UpdateStatusRow client={client} />
  return (
    <p role="status" className="text-sm text-muted-foreground">
      {t(instance.isPending ? 'common:loading' : 'webServer.disabled')}
    </p>
  )
}

export function AboutPane({ client, onReplayOnboarding, onOpenDiagnostics }: {
  client: MailxClient
  onReplayOnboarding?: () => void
  onOpenDiagnostics?: () => void
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  const inAppUpdate = supports('inAppUpdate')
  const settings = useSettings(client)
  const appIcon = settings.data?.settings.appearance.appIcon ?? cachedAppearance().appIcon

  return (
    <SettingsPage>
      <div className={`${SETTINGS_CARD_CLASS} flex items-center gap-4 p-4`}>
        <img src={appLogoUrl(appIcon)} alt={t('aboutPage.logo')} width={64} height={64} className="size-16 shrink-0" />
        <div className="min-w-0 flex-1">
          <h3 className="flex items-center text-foreground">
            <MailxWordmark svgClassName="h-5" />
          </h3>
          <p className="mt-1.5 text-xs text-muted-foreground">{t('version')} <span className="select-text tabular-nums">{__APP_VERSION__}</span></p>
        </div>
        {inAppUpdate && <InstalledReleaseNotesButton />}
      </div>
      {inAppUpdate ? (
        <section aria-labelledby={`${id}-updates`} data-settings-anchor="about.updates" className="flex flex-col gap-2">
          <h3 id={`${id}-updates`} className="px-1 text-xs font-medium text-muted-foreground">{t('aboutPage.updates')}</h3>
          <div className={`${SETTINGS_CARD_CLASS} px-4`}>
            <FieldGroup className="settings-group-body gap-0">
              <UpdateStatusRow client={client} />
              <UpdateSourceRow client={client} />
              <AutoUpdateRow client={client} />
            </FieldGroup>
          </div>
        </section>
      ) : (
        <section aria-labelledby={`${id}-self-hosted`} data-settings-anchor="about.updates" className="flex flex-col gap-2">
          <h3 id={`${id}-self-hosted`} className="px-1 text-xs font-medium text-muted-foreground">{t('webSelfHostedAboutTitle')}</h3>
          <div className={`${SETTINGS_CARD_CLASS} px-4 py-3 text-xs leading-relaxed text-muted-foreground`}>
            {t('webSelfHostedAboutHint')}
          </div>
          <div className={`${SETTINGS_CARD_CLASS} px-4`}>
            <FieldGroup className="settings-group-body gap-0">
              {transport === 'http' ? <WebUpdateStatus client={client} /> : <UpdateStatusRow client={client} />}
            </FieldGroup>
          </div>
        </section>
      )}
      <section aria-labelledby={`${id}-project`} className="flex flex-col gap-2">
        <h3 id={`${id}-project`} className="px-1 text-xs font-medium text-muted-foreground">{t('aboutPage.project')}</h3>
        <div className={`${SETTINGS_CARD_CLASS} px-2 py-1.5`}>
          <ul className="divide-y divide-(--settings-divider)">
            {PROJECT_LINKS.map((link) => <ProjectLink key={link.key} client={client} link={link} externalId={`${id}-external`} />)}
          </ul>
        </div>
        <span id={`${id}-external`} className="sr-only">{t('aboutPage.external')}</span>
      </section>
      {onOpenDiagnostics && (
        <div className={`${SETTINGS_CARD_CLASS} px-2 py-1.5`}>
          <button
            type="button"
            data-settings-anchor="about.diagnostics"
            onClick={onOpenDiagnostics}
            className="flex min-h-14 w-full items-center gap-3 rounded-lg px-2 py-2.5 text-left transition-colors hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          >
            <HugeiconsIcon icon={Bug01Icon} size={18} className="shrink-0 text-muted-foreground" aria-hidden="true" />
            <span className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className="text-sm font-medium">{t('aboutPage.diagnostics.title')}</span>
              <span className="text-xs text-muted-foreground">{t('aboutPage.diagnostics.description')}</span>
            </span>
            <HugeiconsIcon icon={ArrowRight01Icon} size={16} className="shrink-0 text-muted-foreground/70" aria-hidden="true" />
          </button>
        </div>
      )}
      {onReplayOnboarding && (
        <div className={`${SETTINGS_CARD_CLASS} px-2 py-1.5`}>
          <button
            type="button"
            data-settings-anchor="about.replayOnboarding"
            onClick={onReplayOnboarding}
            className="flex min-h-14 w-full items-center gap-3 rounded-lg px-2 py-2.5 text-left transition-colors hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          >
            <HugeiconsIcon icon={SunriseIcon} size={18} className="shrink-0 text-muted-foreground" aria-hidden="true" />
            <span className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className="text-sm font-medium">{t('aboutPage.replayOnboarding.title')}</span>
              <span className="text-xs text-muted-foreground">{t('aboutPage.replayOnboarding.description')}</span>
            </span>
            <HugeiconsIcon icon={ArrowRight01Icon} size={16} className="shrink-0 text-muted-foreground/70" aria-hidden="true" />
          </button>
        </div>
      )}
    </SettingsPage>
  )
}

function ProjectLink({ client, link, externalId }: {
  client: MailxClient
  link: (typeof PROJECT_LINKS)[number]
  externalId: string
}) {
  const { t } = useTranslation('settings')
  const id = useId()
  const [failed, setFailed] = useState(false)
  const [copyState, setCopyState] = useState<'idle' | 'copying' | 'copied' | 'failed'>('idle')

  const openLink = (event: MouseEvent<HTMLAnchorElement>) => {
    // Keep primary, keyboard and middle-click navigation in the system browser.
    event.preventDefault()
    setFailed(false)
    setCopyState('idle')
    void client.openExternalLink(link.url).catch(() => setFailed(true))
  }

  const copyLink = async () => {
    setCopyState('copying')
    try {
      if (await writeClipboardText(link.url)) setCopyState('copied')
      else setCopyState('failed')
    } catch {
      setCopyState('failed')
    }
  }

  return (
    <li data-settings-anchor={link.anchor}>
      <a href={link.url} target="_blank" rel="noopener noreferrer"
        onClick={openLink}
        onAuxClick={(event) => { if (event.button === 1) openLink(event) }}
        aria-labelledby={`${id}-title`} aria-describedby={`${id}-description ${externalId}`}
        className="flex min-h-14 items-center gap-3 rounded-lg px-2 py-2.5 transition-colors hover:bg-muted/60 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">
        <HugeiconsIcon icon={link.icon} size={18} className="shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span id={`${id}-title`} className="text-sm font-medium">{t(`aboutPage.${link.key}.title`)}</span>
          <span id={`${id}-description`} className="text-xs text-muted-foreground">{t(`aboutPage.${link.key}.description`)}</span>
        </span>
        <HugeiconsIcon icon={ArrowUpRight01Icon} size={16} className="shrink-0 text-muted-foreground/70" aria-hidden="true" />
      </a>
      {failed && <div className="ml-9 flex flex-col items-start gap-2 px-2 pb-3 text-xs">
        <div role="alert">
          <p className="text-destructive">{t('aboutPage.openFailed')}</p>
          <p className="mt-0.5 text-muted-foreground">{t('aboutPage.openFailedHint')}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="outline" size="sm" disabled={copyState === 'copying'} onClick={() => void copyLink()}>{t('aboutPage.copyLink')}</Button>
          <span role="status" className={copyState === 'failed' ? 'text-destructive' : 'text-muted-foreground'}>
            {copyState === 'copied' ? t('aboutPage.linkCopied') : copyState === 'failed' ? t('aboutPage.copyFailed') : null}
          </span>
        </div>
        {copyState === 'failed' && <code className="w-full break-all select-text">{link.url}</code>}
      </div>}
    </li>
  )
}
