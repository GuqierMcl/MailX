import { useSyncExternalStore } from 'react'
import { menuModalSelector } from '@/features/app-menu/commands'
import type { HistoryAlertTarget } from './web-instance-security-context'

const layers = '[role="dialog"], [role="alertdialog"], [data-main-interaction]'
const inactive = '[data-nested-dialog-open], [inert], [aria-hidden="true"], [hidden]'

export function canShowAlert(target?: HistoryAlertTarget | null) {
  if (document.hidden) return false
  if (!target) return !document.querySelector(menuModalSelector)
  const { element } = target
  const dialog = element.closest('[role="dialog"]')
  if (!element.isConnected || !dialog?.matches(menuModalSelector) || element.closest(inactive)) return false
  // Sibling portals can also own the focus trap without nesting under our dialog.
  return !Array.from(document.querySelectorAll(menuModalSelector)).some(layer =>
    layer !== dialog && !layer.closest(inactive))
}

function watchLayers(notify: () => void) {
  const observer = new MutationObserver(changes => {
    for (const change of changes) {
      if (change.type === 'attributes') {
        if ((change.target as Element).matches(layers) || change.attributeName === 'inert') return notify()
      } else {
        for (const node of [...change.addedNodes, ...change.removedNodes]) {
          if (node instanceof Element && (node.matches(layers) || node.querySelector(layers))) return notify()
        }
      }
    }
  })
  observer.observe(document.body, {
    childList: true, subtree: true,
    attributeFilter: ['data-open', 'data-nested-dialog-open', 'aria-modal', 'aria-hidden', 'inert', 'hidden'],
  })
  document.addEventListener('visibilitychange', notify)
  window.addEventListener('focus', notify)
  window.addEventListener('online', notify)
  return () => {
    observer.disconnect()
    document.removeEventListener('visibilitychange', notify)
    window.removeEventListener('focus', notify)
    window.removeEventListener('online', notify)
  }
}

export function useLoginAlertSurface(target?: HistoryAlertTarget | null) {
  return useSyncExternalStore(watchLayers, () => canShowAlert(target))
}
