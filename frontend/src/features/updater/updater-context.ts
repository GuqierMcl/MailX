import { createContext, useContext } from 'react'
import type { InstalledUpdateInfo, UpdateSnapshot } from './types'

export type UpdaterContextValue = {
  snapshot: UpdateSnapshot
  checksEnabled: boolean
  /** Details of the running version if it was installed via the in-app updater. */
  installedUpdate: InstalledUpdateInfo | null
  /** A check has finished in this run, so "up to date" is a fact, not a guess. */
  checked: boolean
  /** Checks now, opening the update modal or confirming that MailX is up to date. */
  check(): Promise<void>
  openDialog(): void
  openInstalledNotes(): void
}

export const UpdaterContext = createContext<UpdaterContextValue | null>(null)

/** The update state for the main window, its modal and its notices. */
export function useUpdater(): UpdaterContextValue {
  const value = useContext(UpdaterContext)
  if (!value) throw new Error('useUpdater outside UpdaterProvider')
  return value
}

/** Optional variant for shared components that may render without UpdaterProvider. */
export function useOptionalUpdater(): UpdaterContextValue | null {
  return useContext(UpdaterContext)
}
