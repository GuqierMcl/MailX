import type { ProfilesSettings, ProfilesSettingsPatch } from '@/generated/accounts'
import { MailxClientError } from '@/lib/mailx-client'

const SLOT_COUNT = 6

export function mergeMockProfiles(
  current: ProfilesSettings | undefined,
  patch?: ProfilesSettingsPatch,
): ProfilesSettings {
  const previous = current?.profiles ?? []
  const profiles = patch?.profiles ?? previous
  const ids = new Set(profiles.map(({ id }) => id))
  const slots = current?.shortcutSlots ?? previous.slice(0, SLOT_COUNT).map(({ id }) => id)
  const previousIds = new Set(previous.map(({ id }) => id))
  const shortcutSlots = patch?.shortcutSlots ? [...patch.shortcutSlots] : [
    ...slots.map((id) => id && ids.has(id) ? id : null),
    ...profiles.filter(({ id }) => !previousIds.has(id)).slice(0, SLOT_COUNT - slots.length).map(({ id }) => id),
  ]
  const bound = shortcutSlots.filter((id): id is string => id !== null)
  if (shortcutSlots.length > SLOT_COUNT || bound.some((id) => !ids.has(id)) || new Set(bound).size !== bound.length) {
    throw new MailxClientError({ code: 'validation', field: 'profiles.shortcutSlots', message: '配置参数无效。' })
  }
  while (shortcutSlots.length < slots.length) shortcutSlots.push(null)
  const activeProfileId = patch?.activeProfileId === undefined ? current?.activeProfileId : patch.activeProfileId
  return { profiles, activeProfileId: activeProfileId && ids.has(activeProfileId) ? activeProfileId : null, shortcutSlots }
}
