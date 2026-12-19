import { useEffect } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { consumePreauthLanguage } from '@/features/web-auth/preauth-preferences'
import { useSettings, useUpdateGeneral } from '@/features/settings/settings-queries'
import { transport } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { acceptSettingsSnapshot, settingsSession } from '@/lib/settings-cache'
import { applyLanguage } from './locale'
import { ensureSettingsWatch, retainSettingsWatch } from './settings-watch'

export function SettingsSync({ client }: { client: MailxClient }) {
  const queryClient = useQueryClient()
  const { data } = useSettings(client)
  const { mutate: mutateGeneral } = useUpdateGeneral(client)
  useEffect(() => {
    const refresh = () => {
      // Captured before the request: a focus refresh that lands after a logout
      // must not write the previous user's settings into the cleared cache.
      const epoch = settingsSession(queryClient)
      void ensureSettingsWatch(client, queryClient).then(() => client.getSettings())
        .then((snapshot) => acceptSettingsSnapshot(queryClient, snapshot, epoch)).catch(() => undefined)
    }
    const release = retainSettingsWatch(client, queryClient)
    window.addEventListener('focus', refresh)
    return () => {
      window.removeEventListener('focus', refresh)
      release()
    }
  }, [client, queryClient])
  useEffect(() => {
    if (!data) return
    if (transport === 'http') {
      const preauthLocale = consumePreauthLanguage()
      if (preauthLocale && data.settings.general.language !== preauthLocale) {
        applyLanguage(preauthLocale, preauthLocale)
        mutateGeneral({ ...data.settings.general, language: preauthLocale })
        return
      }
    }
    applyLanguage(data.effectiveLocale, data.settings.general.language)
  }, [data, mutateGeneral])
  return null
}
