import { useTranslation } from 'react-i18next'
import { profileMenuEntries } from '@/features/mail/profile-menu-entries'
import type { MailProfile } from '@/generated/accounts'
import { menuModalSelector, useAppMenuCommands, type AppMenuCommand } from './commands'
import type { ProfileCommandId } from './model'

const editor = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"], [role="combobox"], [data-slot="inline-composer"], [data-slot="composer"]'
const openLayer = `${menuModalSelector}, [data-profile-picker][aria-expanded="true"], [role="menu"][data-open], [data-slot="popover-content"][data-open]`

export function profileMenuBlocked() {
  return Boolean(document.activeElement?.closest(editor) || document.querySelector(openLayer))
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
