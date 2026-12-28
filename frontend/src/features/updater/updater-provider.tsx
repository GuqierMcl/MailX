import { useCallback, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { toast } from '@/components/ui/toast'
import { useInstanceSettings } from '@/features/settings/instance-settings'
import { transport } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { announcementKey, announcements, shouldAnnounce } from './announce'
import { restartBlockedText } from './details'
import { InstalledNotesDialog, UpdateDialog } from './update-dialog'
import { IDLE_UPDATE, updateVersion, type InstalledUpdateInfo, type UpdateSnapshot } from './types'
import { UpdaterContext } from './updater-context'

type ManualCheck = {
  seenChecking: boolean
  answered: boolean
  sequence: number
  initial: UpdateSnapshot
}

/**
 * Owns the update state the main window sees: it subscribes to host events,
 * turns transitions into toasts and mounts the modal. Composer windows never
 * mount this.
 */
type ProviderProps = { client: MailxClient; children: ReactNode }

export function UpdaterProvider(props: ProviderProps) {
  return transport === 'http' ? <WebUpdater {...props} /> : <UpdateController {...props} />
}

function WebUpdater(props: ProviderProps) {
  const instance = useInstanceSettings()
  return <UpdateController {...props} instance={instance} />
}

function UpdateController({ client, children, instance }: ProviderProps & { instance?: ReturnType<typeof useInstanceSettings> }) {
  useTranslation()
  const checksEnabled = !instance || (!instance.isError && instance.data?.updateCheckEnabled === true)
  const refreshSettings = instance?.refetch
  const settingsRevision = instance?.data?.revision
  const [snapshot, setSnapshot] = useState<UpdateSnapshot>(IDLE_UPDATE)
  const [installedUpdate, setInstalledUpdate] = useState<InstalledUpdateInfo | null>(null)
  const [open, setOpen] = useState(false)
  const [installedNotesOpen, setInstalledNotesOpen] = useState(false)
  const [checked, setChecked] = useState(false)
  const latest = useRef<UpdateSnapshot>(snapshot)
  const openRef = useRef(false)
  const announced = useRef(new Set<string>())
  const manual = useRef<ManualCheck | null>(null)
  const eventSequence = useRef(0)

  if (!checksEnabled && (snapshot !== IDLE_UPDATE || checked || open)) {
    setSnapshot(IDLE_UPDATE)
    setChecked(false)
    setOpen(false)
  }

  useLayoutEffect(() => {
    openRef.current = open
  }, [open])

  const apply = useCallback((next: UpdateSnapshot, manualAnswer = false, suppressNotice = false) => {
    const previous = latest.current
    latest.current = next
    setSnapshot(next)
    if (next.installedUpdate) setInstalledUpdate(next.installedUpdate)
    if (transport === 'http') setChecked(manualAnswer && next.phase === 'idle')
    else if (manualAnswer || (previous.phase === 'checking' && next.phase !== 'checking')) setChecked(true)
    if (manualAnswer) {
      if (next.phase === 'idle') {
        toast.success(t('updater:statusLatest'))
      } else if (updateVersion(next)) {
        // The host may have already started or finished an automatic download.
        openRef.current = true
        setOpen(true)
      }
    }
    // The self-hosted Web edition only marks the title-bar icon; it never
    // interrupts with an automatic toast or opens the modal by itself.
    const quiet = transport === 'http'
    for (const notice of announcements(previous, next, manualAnswer || suppressNotice || quiet)) {
      const show = shouldAnnounce(notice, announced.current, openRef.current)
      announced.current.add(announcementKey(notice))
      if (!show) continue
      if (notice.kind === 'available') {
        toast.info(t('updater:availableToast', { version: notice.version }), {
          description: t('updater:availableToastDescription'),
          timeout: 0,
          action: {
            label: t(next.canInstall ? 'updater:updateNow' : 'updater:viewUpdate'),
            onClick: () => setOpen(true),
          },
        })
      } else if (notice.kind === 'ready') {
        toast.info(t('updater:downloadedToast', { version: notice.version }), {
          description: t('updater:downloadedToastDescription'),
          timeout: 0,
          action: {
            label: t('updater:restartNow'),
            onClick: () => void client.restartToUpdate().catch((error: unknown) => {
              toast.error(restartBlockedText(error) ?? t('updater:restartFailed'))
            }),
          },
        })
      } else {
        toast.error(t('updater:installFailed'), {
          timeout: 0,
          action: { label: t('updater:viewUpdate'), onClick: () => setOpen(true) },
        })
      }
    }
  }, [client])

  useLayoutEffect(() => {
    if (!checksEnabled) {
      latest.current = IDLE_UPDATE
      return
    }
    let disposed = false
    const stop = client.onUpdateState((state) => {
      if (disposed) return
      eventSequence.current += 1
      // Settings refresh can emit an unchanged snapshot before the check starts.
      // Only a transition out of Checking answers this request through events.
      const request = manual.current
      // Disabled checks also return idle. Only the command can confirm its result.
      if (request && transport === 'http' && state.phase === 'idle') return
      if (request && state.phase === 'checking') request.seenChecking = true
      const answer = Boolean(request?.seenChecking && !request.answered && state.phase !== 'checking')
      if (request && answer) request.answered = true
      apply(state, answer, request !== null)
    })
    const sequence = eventSequence.current
    client.getUpdateState().then(
      (state) => { if (!disposed && sequence === eventSequence.current) apply(state) },
      () => undefined,
    )
    return () => {
      disposed = true
      manual.current = null
      stop()
    }
  }, [client, apply, checksEnabled])

  const check = useCallback(async () => {
    if (!checksEnabled || manual.current) return
    eventSequence.current += 1
    const request: ManualCheck = { seenChecking: false, answered: false, sequence: eventSequence.current, initial: latest.current }
    manual.current = request
    try {
      const next = await client.checkForUpdates()
      if (refreshSettings && next.phase === 'idle' && manual.current === request) {
        const confirmed = await refreshSettings({ throwOnError: true }).catch(() => null)
        // Only an uninterrupted read at the original revision can attest to an
        // Idle result. A cancelled read must still end the Checking state.
        if (!confirmed?.isSuccess || !confirmed.data.updateCheckEnabled
          || confirmed.data.revision !== settingsRevision) {
          if (manual.current === request) apply(next)
          return
        }
      }
      if (manual.current === request && !request.answered) {
        const observed = latest.current
        // Ready may return immediately without Checking. Keep a newer version
        // event or a same-phase settings change, but don't mistake an unchanged
        // pre-check Available/Idle event for the command's eventual answer.
        const newerResult = eventSequence.current > request.sequence && updateVersion(observed) && (
          observed.phase !== request.initial.phase || updateVersion(observed) !== updateVersion(request.initial)
          || (observed.phase === next.phase && updateVersion(observed) === updateVersion(next))
        )
        apply(newerResult ? observed : next, true)
      }
    } catch {
      // The host reports a failed check as a state too; a lost one still ends here.
    } finally {
      if (manual.current === request) manual.current = null
    }
  }, [client, apply, checksEnabled, refreshSettings, settingsRevision])

  const openDialog = useCallback(() => setOpen(true), [])
  const openInstalledNotes = useCallback(() => setInstalledNotesOpen(true), [])

  const value = useMemo(
    () => ({
      snapshot,
      checksEnabled,
      installedUpdate,
      checked,
      check,
      openDialog,
      openInstalledNotes,
    }),
    [snapshot, checksEnabled, installedUpdate, checked, check, openDialog, openInstalledNotes],
  )

  return (
    <UpdaterContext.Provider value={value}>
      {children}
      <UpdateDialog client={client} snapshot={snapshot} open={open} onOpenChange={setOpen} />
      <InstalledNotesDialog
        client={client}
        installed={installedUpdate}
        open={installedNotesOpen}
        onOpenChange={setInstalledNotesOpen}
      />
    </UpdaterContext.Provider>
  )
}
