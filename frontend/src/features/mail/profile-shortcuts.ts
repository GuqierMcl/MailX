import { isMac } from '@/lib/host'

export const profileShortcutPrefix = () => isMac ? '⌘' : 'Ctrl+'
export const profileShortcutAriaModifier = () => isMac ? 'Meta' : 'Control'

export function profileShortcutNumber(event: KeyboardEvent): number | null {
  if (event.defaultPrevented || event.repeat || event.isComposing || event.keyCode === 229 || event.altKey || event.shiftKey) return null
  if (isMac ? !event.metaKey || event.ctrlKey : !event.ctrlKey || event.metaKey) return null
  return /^[1-6]$/.test(event.key) ? Number(event.key) : null
}
