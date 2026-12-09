import { useTranslation } from 'react-i18next'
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
    commands['switchProfile:all'] = {
      label: t('allAccounts'), enabled, checked: activeProfileId === null, run: () => onSelect(null),
    }
    for (const profile of profiles) {
      const slot = shortcutSlots.indexOf(profile.id) + 1
      commands[`switchProfile:${profile.id}`] = {
        label: profile.name,
        enabled,
        checked: profile.id === activeProfileId,
        accelerator: slot > 0 && slot <= 6 ? `Cmd+${slot}` : undefined,
        run: () => onSelect(profile.id),
      }
    }
  }
  useAppMenuCommands(commands)
}
