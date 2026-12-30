import { useEffect, useState } from 'react'
import type { WindowChrome, WindowHost } from './window-host'

export function useWindowChrome(host: WindowHost | null) {
  const [chrome, setChrome] = useState<WindowChrome | null>(null)

  useEffect(() => {
    if (!host) return
    let active = true
    const stop = host.onStateChange((state) => setChrome((current) => current && { ...current, state }))
    host.getChrome().then(
      (next) => active && setChrome(next),
      () => undefined,
    )
    return () => {
      active = false
      stop()
    }
  }, [host])

  return chrome
}

/**
 * Lets the stylesheet draw the canvas translucent when the host puts a
 * material behind it in windowed mode. Full screen occupies the entire
 * display with nothing behind the window, so it always uses an opaque canvas
 * and restores translucency on exit.
 */
export function useTranslucentCanvas(chrome: WindowChrome | null) {
  useEffect(() => {
    if (!chrome) return
    document.documentElement.toggleAttribute('data-translucent', chrome.translucent && !chrome.state.fullscreen)
  }, [chrome])

  useEffect(() => () => document.documentElement.removeAttribute('data-translucent'), [])
}
