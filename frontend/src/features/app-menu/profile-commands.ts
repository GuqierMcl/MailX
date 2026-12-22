import { useEffect, useEffectEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { profileMenuEntries } from '@/features/mail/profile-menu-entries'
import { profileShortcutNumber } from '@/features/mail/profile-shortcuts'
import type { MailProfile } from '@/generated/accounts'
import { menuModalSelector, useAppMenuCommands, type AppMenuCommand } from './commands'
import type { ProfileCommandId } from './model'

const editor = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="combobox"], [data-slot="inline-composer"], [data-slot="floating-composer"], [data-slot="composer"]'
const openLayer = `${menuModalSelector}, [data-profile-picker][aria-expanded="true"], [role="menu"][data-open], [data-slot="popover-content"][data-open]`

export function profileMenuBlocked(target?: EventTarget | null) {
  return Boolean((target instanceof Element && target.closest(editor)) || document.activeElement?.closest(editor) || document.querySelector(openLayer))
}

/** macOS dispatches from its native menu. Windows and Linux receive the keys in the main webview. */
export function useControlProfileShortcuts(enabled: boolean, slots: readonly (string | null)[], onSelect: (id: string) => void) {
  const select = useEffectEvent((event: KeyboardEvent) => {
    const number = profileShortcutNumber(event)
    const id = number && slots[number - 1]
    if (!id || profileMenuBlocked(event.target)) return
    event.preventDefault()
    onSelect(id)
  })
  useEffect(() => {
    if (!enabled) return
    const onKeyDown = (event: KeyboardEvent) => select(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [enabled])
}

export function useProfileMenuCommands({ profiles, activeProfileId, shortcutSlots, enabled, onSelect }: {
  profiles: readonly MailProfile[]
  activeProfileId: string | null
  shortcutSlots: readonly (string | null)[]
  enabled: boolean
  onSelect: (id: string | null) => void
}) {
  const { t } = useTranslation('profiles')
  const commands: Partial<Record<ProfileCommandId, AppMenuCommand>> = {}
  if (profiles.length > 0) {
    for (const { id, name, shortcut } of profileMenuEntries(profiles, shortcutSlots, t('allAccounts'), 'after-shortcuts')) {
      commands[`switchProfile:${id ?? 'all'}`] = {
        label: name,
        enabled,
        checked: id === activeProfileId,
        accelerator: shortcut ? `Cmd+${shortcut}` : undefined,
        run: () => onSelect(id),
      }
    }
  }
  useAppMenuCommands(commands)
}
