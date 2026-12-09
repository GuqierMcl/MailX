import type { MailProfile } from '@/generated/accounts'

type ProfileMenuEntry = {
  id: string | null
  name: string
  profile?: MailProfile
  shortcut?: number
}

/** Both switching menus use the same order, independent of the active profile. */
export function profileMenuEntries(profiles: readonly MailProfile[], slots: readonly (string | null)[], allAccounts: string): ProfileMenuEntry[] {
  const assigned: (ProfileMenuEntry & { shortcut: number })[] = []
  const unassigned: ProfileMenuEntry[] = [{ id: null, name: allAccounts }]
  for (const profile of profiles) {
    const shortcut = slots.indexOf(profile.id) + 1
    const entry = { id: profile.id, name: profile.name, profile }
    if (shortcut) assigned.push({ ...entry, shortcut })
    else unassigned.push(entry)
  }
  return [...assigned.sort((a, b) => a.shortcut - b.shortcut), ...unassigned]
}
