import type { BackupCopy } from '@/lib/mail-backup'
import { useLayoutEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import { requestSettings } from '@/features/settings/settings-requests'
import { WebAuthApiError, getActiveCsrfToken } from '@/features/web-auth/auth-api'
import type { AttachmentSummary } from '@/generated/accounts'
import { randomUuid } from '@/lib/uuid'
import { type Config, type Folder, exportErrorMessage, request, useExportKey } from './api'
import { refreshExports } from './export-sync'

export type Selection = { backup?: BackupCopy; emailId: string; files: AttachmentSummary[]; config: Config }
type Payload = { backup?: BackupCopy; requestId: string; emailId: string; attachmentIds: string[]; revision: number; folders?: string[] }
type Attempt = { scope: string; payload: Payload; intent: string; labels: string[]; paths: string[] }
type Queue = { scope: string; unresolved: Map<string, Attempt>; sending: boolean }
type View = { scope: string; selection?: Selection; review?: Attempt; error?: unknown; isPending?: boolean }

async function accepted(id: string) {
  try {
    const detail = await request<{ job: { id: string } }>('jobs/' + id)
    return detail?.job?.id === id
  } catch { return false }
}

// Keep unresolved requests on the authenticated host, independent of transient
// menus, reader navigation and the destination picker. Only a click may POST.
export function useSubmissionState() {
  const scope = JSON.stringify(useExportKey())
  const [view, setView] = useState<View>({ scope })
  // Rotating the session must discard only export dialogs, not the workbench.
  if (view.scope !== scope) setView({ scope })
  const queue = useRef<Queue | null>(null)
  useLayoutEffect(() => {
    queue.current = { scope, unresolved: new Map(), sending: false }
    return () => { queue.current = null }
  }, [scope])
  function update(patch: Partial<Omit<View, 'scope'>>) {
    setView(prev => prev.scope === scope ? { ...prev, ...patch } : prev)
  }
  return { ...view, update,
    current: () => queue.current?.scope === scope ? queue.current : null,
    choose: (selection: Selection) => update({ selection, error: undefined }),
    close: (selection: Selection) => setView(prev => prev.selection === selection ? { ...prev, selection: undefined } : prev),
    show: (review?: Attempt) => update({ review }),
  }
}

// Only run export-specific hooks inside a reader add-on's failure boundary.
export function useSubmission(state: ReturnType<typeof useSubmissionState>) {
  const { t } = useTranslation('settings')
  const cache = useQueryClient()
  const key = useExportKey()
  const { scope, current, update, isPending, error, review, show } = state
  async function run(attempt: Attempt, checkOnly: boolean, dismiss?: () => void) {
    const queue = current()
    const session = getActiveCsrfToken()
    if (!session || !queue || queue.sending || attempt.scope !== scope) return
    const active = () => queue === current() && session === getActiveCsrfToken()
    queue.sending = true
    update({ isPending: true, error: undefined })
    const { intent, payload } = attempt
    const reviewing = queue.unresolved.has(intent)
    const id = payload.requestId
    try {
      let known = false
      if (!checkOnly) {
        try {
          const result = await request<{ id: string }>('jobs', payload)
          known = result?.id === id
        } catch (cause) {
          if (cause instanceof WebAuthApiError && !['transport', 'request_failed'].includes(cause.code)) throw cause
        }
      }
      if (!active()) return
      if (!known) known = await accepted(id)
      if (!active()) return
      dismiss?.()
      if (!known) {
        queue.unresolved.set(intent, attempt)
        if (!reviewing) show(attempt)
        if (checkOnly) toast.info(t('exports.notConfirmed'))
        return
      }
      queue.unresolved.delete(intent)
      show(undefined)
      toast.info(t('exports.accepted'), { action: { label: t('exports.viewTask'),
        onClick: () => { if (active()) requestSettings({ section: 'server', exportTasks: { jobId: id } }) },
      } })
      void refreshExports(cache, [...key, 'jobs'])
    } catch (cause) {
      if (!active()) return
      queue.unresolved.delete(intent)
      show(undefined)
      update({ error: cause })
      toast.error(exportErrorMessage(t, cause))
      void refreshExports(cache, [...key, 'settings'])
    } finally {
      queue.sending = false
      if (queue === current()) update({ isPending: false })
    }
  }
  function submit({ backup, emailId, files, config, folders }: Selection & { folders?: Folder[] }, dismiss?: () => void) {
    const queue = current()
    if (!queue || queue.sending) return
    const attachmentIds = files.map(file => file.id)
    const destinations = folders?.map(dir => dir.id)
    // A revision can change without changing what or where the user saves.
    // Keep an explicit selection distinct from following the default folder.
    const target = destinations ? [...destinations].sort() : config.folder?.id
    const intent = JSON.stringify([backup, emailId, [...attachmentIds].sort(), target, config.independent])
    const prior = queue.unresolved.get(intent)
    if (prior) { dismiss?.(); show(prior); return }
    let requestId: string
    try { requestId = randomUuid() } catch { toast.error(t('exports.storage')); return }
    void run({ scope, intent, payload: { backup, requestId, emailId, attachmentIds, folders: destinations, revision: config.revision },
      labels: files.map(file => file.filename), paths: folders?.map(f => f.path) ?? [config.folder?.path ?? ''] }, false, dismiss)
  }
  return { submit, isPending, error, review, show, run }
}
