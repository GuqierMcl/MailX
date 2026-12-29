import { useCallback, useContext, useEffect } from 'react'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'
import type { SettingsTarget } from './settings-dialog'
import { visibleSettingsNavGroups } from './settings-sections'

const EVENT = 'mailx:open-settings'

/** Omit the target to open the first settings page visible on this host. */
export function requestSettings(target?: SettingsTarget) {
  window.dispatchEvent(new CustomEvent<SettingsTarget | null>(EVENT, { detail: target ?? null }))
}

/** Local workbench actions and requests from other components share one entry point. */
export function useSettingsRequests(onRequest: (target: SettingsTarget) => void) {
  const web = Boolean(useContext(WebSessionContext))
  const openSettings = useCallback((target: SettingsTarget | null = null) => {
    onRequest(target ?? { section: visibleSettingsNavGroups({ web })[0].items[0].id })
  }, [onRequest, web])

  useEffect(() => {
    const listener = (event: Event) => openSettings((event as CustomEvent<SettingsTarget | null>).detail)
    window.addEventListener(EVENT, listener)
    return () => window.removeEventListener(EVENT, listener)
  }, [openSettings])
  return openSettings
}
