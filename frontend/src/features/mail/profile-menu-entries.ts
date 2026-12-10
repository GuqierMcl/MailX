import type { MailProfile } from '@/generated/accounts'

type ProfileMenuEntry = {
  id: string | null
  name: string
  profile?: MailProfile
  shortcut?: number
}

/** Saved profiles keep the same shortcut order in both menus. */
export function profileMenuEntries(
  profiles: readonly MailProfile[], slots: readonly (string | null)[], allAccounts: string,
  allAccountsPosition: 'first' | 'after-shortcuts',
): ProfileMenuEntry[] {
  const assigned: (ProfileMenuEntry & { shortcut: number })[] = []
  const unassigned: ProfileMenuEntry[] = []
  for (const profile of profiles) {
    const shortcut = slots.indexOf(profile.id) + 1
    const entry = { id: profile.id, name: profile.name, profile }
    if (shortcut) assigned.push({ ...entry, shortcut })
    else unassigned.push(entry)
  }
  assigned.sort((a, b) => a.shortcut - b.shortcut)
  const all = { id: null, name: allAccounts }
  return allAccountsPosition === 'first' ? [all, ...assigned, ...unassigned] : [...assigned, all, ...unassigned]
}
