import { useEffect, useRef } from 'react'
import { toast } from '@/components/ui/toast'
import type { WindowHost } from '@/features/window-chrome/window-host'
import { t } from '@/i18n'
import type { MailxClient } from '@/lib/mailx-client'
import { releaseUrl } from './details'
import { useUpdater } from './updater-context'

const NOTICE_DURATION_MS = 8000

/** Mounted once the workbench is ready; waits for a silent launch to come forward. */
export function InstalledUpdateNotice({ client, host }: { client: MailxClient; host: WindowHost | null }) {
  const { snapshot: { installedUpdateVersion: version }, installedUpdate, openInstalledNotes } = useUpdater()
  const shown = useRef<string | null>(null)
  const installedRef = useRef(installedUpdate)
  useEffect(() => {
    installedRef.current = installedUpdate
  }, [installedUpdate])

  useEffect(() => {
    if (!version || !host) return
    let disposed = false
    let observed = false
    let acknowledging = false
    const present = (focused: boolean) => {
      if (disposed || !focused || acknowledging) return
      if (shown.current !== version) {
        shown.current = version
        toast.success(t('updater:installedToast', { version }), {
          timeout: NOTICE_DURATION_MS,
          action: {
            label: t('updater:releaseNotes'),
            onClick: () => {
              const details = installedRef.current
              if (details?.version === version && details.notes) {
                openInstalledNotes()
                return
              }
              void client.openExternalLink(releaseUrl(version)).catch(() => {
                toast.error(t('updater:releaseNotesOpenFailed'))
              })
            },
          },
        })
      }
      acknowledging = true
      void client.acknowledgeUpdateInstalled(version).catch(() => { acknowledging = false })
    }
    const stop = host.onStateChange((state) => {
      observed = true
      present(state.focused)
    })
    void host.getChrome().then(({ state }) => {
      if (!observed) present(state.focused)
    }, () => undefined)
    return () => { disposed = true; stop() }
  }, [client, host, version, openInstalledNotes])

  return null
}
