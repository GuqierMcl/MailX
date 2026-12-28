import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from '@/components/ui/toast'
import type { ComposerController } from '@/features/composer/composer'
import { InlineDraftUnsaved, registerQuitSave } from '@/features/lifecycle/prepare-quit'
import { supports, transport } from '@/lib/host'
import { clientFailureCode, type MailxClient } from '@/lib/mailx-client'
import { composeKeys } from '@/lib/query-client'

const WEB_EDITOR_HEARTBEAT_MS = 45_000

// A deletion stops autosave, but the input still belongs to this Web editor.
function hasLocalInput(controller: ComposerController | null) {
  return controller?.hasUnsavedChanges?.() || controller?.hasRemovedInput?.()
}

/** Where an in-window composer sits: docked inside the reading pane or floating above the workbench. */
export type InlineComposerSurface = 'inline' | 'floating'

/** The draft the main window is writing. `fresh`: created for it, as a composer window's `fresh=1`. */
export type InlineDraft = {
  draftId: string
  fresh: boolean
  surface: InlineComposerSurface
  key: number
  initialScheduledAt?: string | null
}

export type InlineComposer = {
  current: InlineDraft | null
  /** True when a floating composer is collapsed to its bottom-right bar. */
  minimized: boolean
  setMinimized: (minimized: boolean) => void
  /** Saving before it goes away (or moves surface / window); the editor is inert meanwhile. */
  busy: boolean
  controllerRef: RefObject<ComposerController | null>
  /** The draft on screen right now, read without waiting for a render. */
  draftId: () => string | null
  /** Which surface is currently active, read without waiting for a render. */
  surface: () => InlineComposerSurface | null
  /** Shows a draft. Only after `leave()` succeeded: there is one in-window composer at a time. */
  show: (draftId: string, fresh: boolean, surface?: InlineComposerSurface, initialScheduledAt?: string | null) => void
  /**
   * Saves and closes (sending.md section 17.7): a blank draft is deleted quietly,
   * anything else stays in Drafts with a "已存为草稿" toast. False when the save
   * failed. Only the close button may dismiss input retained after deletion.
   */
  leave: (intent?: 'navigate' | 'close') => Promise<boolean>
  /** Unfolds the reader (for inline) or restores from minimized (for floating), keeping its editor as it is. */
  reveal: () => void
  /** Flushes pending edits and moves the active draft between inline and floating surfaces. */
  switchSurface: (surface: InlineComposerSurface) => Promise<boolean>
  /** Writes what is pending and hands the draft to its own composer window. */
  popOut: () => Promise<boolean>
  /** Gone without saving: it was sent or discarded from inside. */
  close: () => void
}

/**
 * Owns the main window's in-window composer (both reading-pane inline and
 * non-modal floating): which draft it shows and how it goes away. `onShow` runs
 * whenever an inline draft appears (the reader unfolds for it); `onContinue` is
 * the toast's "继续编辑", which reopens per the current setting.
 */
export function useInlineComposer(
  client: MailxClient,
  { onShow, onContinue }: { onShow: () => void; onContinue: (draftId: string) => void },
): InlineComposer {
  const queryClient = useQueryClient()
  const [current, setCurrentState] = useState<InlineDraft | null>(null)
  const [minimized, setMinimized] = useState(false)
  const [busy, setBusy] = useState(false)
  const currentRef = useRef<InlineDraft | null>(null)
  const controllerRef = useRef<ComposerController | null>(null)
  // The draft was deleted elsewhere. Its local copy may still be on screen.
  const gone = useRef(false)
  const pending = useRef<Promise<boolean> | null>(null)
  const seq = useRef(0)
  const callbacks = useRef({ onShow, onContinue })
  useEffect(() => { callbacks.current = { onShow, onContinue } })

  const setCurrent = useCallback((next: InlineDraft | null) => {
    currentRef.current = next
    gone.current = false
    setMinimized(false)
    setCurrentState(next)
  }, [])
  // Only the draft a step started with may be closed by it.
  const closeIf = useCallback((draft: InlineDraft) => {
    if (currentRef.current === draft) setCurrent(null)
  }, [setCurrent])

  // One leave, surface switch or pop-out at a time; a second request joins the one running.
  const exclusive = useCallback((step: (draft: InlineDraft) => Promise<boolean>): Promise<boolean> => {
    if (pending.current) return pending.current
    const draft = currentRef.current
    if (!draft) return Promise.resolve(true)
    setBusy(true)
    const running = step(draft).catch(() => false)
    pending.current = running
    void running.finally(() => {
      if (pending.current !== running) return
      pending.current = null
      setBusy(false)
    })
    return running
  }, [])

  const canSkipFlush = useCallback((controller: ComposerController) => {
    if (!gone.current && !controller.isReadOnly()) return false
    return transport !== 'http' || !controller.hasUnsavedChanges?.()
  }, [])

  const leave = useCallback((intent: 'navigate' | 'close' = 'navigate') => exclusive(async (draft) => {
    const controller = controllerRef.current
    const leaveReadOnly = () => {
      if (intent !== 'close' && controller?.hasRemovedInput?.()) {
        setMinimized(false)
        return false
      }
      closeIf(draft)
      return true
    }
    if (!controller || canSkipFlush(controller)) return leaveReadOnly()
    const failed = () => {
      toast.error(t('mail:inlineComposeSaveFailed'), { description: t('mail:inlineComposeSaveFailedDescription') })
      return false
    }
    const discardEmpty = async () => {
      try {
        await controller.discard()
      } catch (cause) {
        const code = clientFailureCode(cause)
        if (code !== 'conflict' && code !== 'notFound' && code !== 'draftLocked') return failed()
        // Another editor has already changed, deleted, or queued this draft.
        void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
      }
      closeIf(draft)
      return true
    }
    if (!controller.isLoaded()) {
      if (draft.fresh) return discardEmpty()
      closeIf(draft)
      return true
    }
    let ok: boolean
    try {
      ok = (await controller.flush()).ok
    } catch {
      ok = false
    }
    if (currentRef.current !== draft) return true
    if (canSkipFlush(controller)) return leaveReadOnly()
    if (!ok) return failed()
    if (controller.isEmpty()) return discardEmpty()
    // A draft reopened and left as it was needs no word about it.
    const saved = draft.fresh || controller.hasChanges()
    closeIf(draft)
    void queryClient.invalidateQueries({ queryKey: composeKeys.drafts() })
    if (saved) {
      toast.success(t('mail:inlineComposeSaved'), {
        action: { label: t('mail:inlineComposeContinue'), onClick: () => callbacks.current.onContinue(draft.draftId) },
      })
    }
    return true
  }), [canSkipFlush, closeIf, exclusive, queryClient])

  const switchSurface = useCallback((surface: InlineComposerSurface) => exclusive(async (draft) => {
    if (draft.surface === surface) {
      setMinimized(false)
      if (surface === 'inline') callbacks.current.onShow()
      return true
    }
    const controller = controllerRef.current
    if (controller?.hasRemovedInput?.()) return false
    if (controller && !canSkipFlush(controller) && controller.isLoaded()) {
      let ok: boolean
      try {
        ok = (await controller.flush()).ok
      } catch {
        ok = false
      }
      if (currentRef.current !== draft || controller.hasRemovedInput?.()) return false
      if (!ok) {
        toast.error(t('mail:inlineComposeSaveFailed'), { description: t('mail:inlineComposeSaveFailedDescription') })
        return false
      }
    }
    const scheduledAt = controller?.getScheduledAt() ?? draft.initialScheduledAt ?? null
    seq.current += 1
    setCurrent({ draftId: draft.draftId, fresh: draft.fresh, surface, key: seq.current, initialScheduledAt: scheduledAt })
    if (surface === 'inline') callbacks.current.onShow()
    return true
  }), [canSkipFlush, exclusive, setCurrent])

  const popOut = useCallback(() => exclusive(async (draft) => {
    const controller = controllerRef.current
    if (controller?.hasRemovedInput?.()) return false
    if (controller && !canSkipFlush(controller)) {
      let ok: boolean
      try {
        ok = (await controller.flush()).ok
      } catch {
        ok = false
      }
      if (currentRef.current !== draft || controller.hasRemovedInput?.()) return false
      if (!ok) {
        toast.error(t('mail:inlineComposeSaveFailed'), { description: t('mail:inlineComposeSaveFailedDescription') })
        return false
      }
    }
    const scheduledAt = controller?.getScheduledAt() ?? draft.initialScheduledAt ?? null
    try {
      // `fresh` and any chosen schedule travel along into the standalone window.
      await (scheduledAt ? client.openComposer(draft.draftId, draft.fresh, scheduledAt) : client.openComposer(draft.draftId, draft.fresh))
    } catch (cause) {
      toast.error(t('mail:inlineComposePopOutFailed'), { description: errorText(cause) })
      return false
    }
    closeIf(draft)
    return true
  }), [canSkipFlush, client, closeIf, exclusive])

  const show = useCallback((
    draftId: string,
    fresh: boolean,
    surface: InlineComposerSurface = 'inline',
    initialScheduledAt: string | null = null,
  ) => {
    seq.current += 1
    setCurrent({ draftId, fresh, surface, key: seq.current, initialScheduledAt })
    if (surface === 'inline') callbacks.current.onShow()
  }, [setCurrent])

  const reveal = useCallback(() => {
    setMinimized(false)
    if (currentRef.current?.surface === 'inline') callbacks.current.onShow()
  }, [])
  const close = useCallback(() => setCurrent(null), [setCurrent])
  const draftId = useCallback(() => currentRef.current?.draftId ?? null, [])
  const surface = useCallback(() => currentRef.current?.surface ?? null, [])

  // Desktop has one main window. Each Web tab has its own renewable registration.
  const shownId = current?.draftId ?? null
  useEffect(() => {
    const send = (id: string | null) => { void client.setInlineComposer(id).catch(() => undefined) }
    if (transport !== 'http') {
      send(shownId)
      return
    }
    if (!shownId) return

    let released = false
    const report = () => { if (!released) send(shownId) }
    const release = () => {
      if (released) return
      released = true
      send(null)
    }
    const restore = () => {
      if (!released) return
      released = false
      report()
    }
    const onVisibility = () => { if (document.visibilityState === 'visible') report() }
    report()
    const timer = window.setInterval(report, WEB_EDITOR_HEARTBEAT_MS)
    const unsubscribe = client.onResync(report)
    document.addEventListener('visibilitychange', onVisibility)
    // pagehide also runs when the browser keeps this page in the back/forward cache.
    window.addEventListener('pagehide', release)
    window.addEventListener('pageshow', restore)
    return () => {
      window.clearInterval(timer)
      unsubscribe()
      document.removeEventListener('visibilitychange', onVisibility)
      window.removeEventListener('pagehide', release)
      window.removeEventListener('pageshow', restore)
      release()
    }
  }, [client, shownId])
  useEffect(() => () => {
    if (transport !== 'http') void client.setInlineComposer(null).catch(() => undefined)
  }, [client])

  // The account and its drafts are gone: close at once, nothing to save.
  useEffect(() => client.onAccountRemoved((report) => {
    const draft = currentRef.current
    if (draft && report.draftIds.includes(draft.draftId)) setCurrent(null)
  }), [client, setCurrent])
  useEffect(() => client.onDrafts((change) => {
    if (change.change === 'deleted' && change.draftId === currentRef.current?.draftId) {
      gone.current = true
      if (currentRef.current.surface === 'floating' && !pending.current) {
        // The editor may have already handled this event and stopped autosave.
        if (transport === 'http' && hasLocalInput(controllerRef.current)) return
        setCurrent(null)
      }
    }
  }), [client, setCurrent])

  // On Web, guard against closing or reloading the tab while edits are still unsaved.
  const hasDraft = current !== null
  useEffect(() => {
    if (!hasDraft || supports('windowChrome')) return
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      const controller = controllerRef.current
      if (!controller || !hasLocalInput(controller)) return
      if (!gone.current && !controller.isReadOnly()) void controller.flush()
      event.preventDefault()
      event.returnValue = ''
    }
    window.addEventListener('beforeunload', onBeforeUnload)
    return () => window.removeEventListener('beforeunload', onBeforeUnload)
  }, [hasDraft])

  // An explicit quit writes the draft like a composer window does; a failure
  // cancels the quit and keeps the editor. Blank drafts are kept until then
  // (desktop-lifecycle.md): the quit may still be cancelled elsewhere.
  useEffect(() => registerQuitSave(queryClient, async () => {
    const controller = controllerRef.current
    if (!currentRef.current || !controller) return
    if (controller.hasRemovedInput?.()) throw new InlineDraftUnsaved()
    if (canSkipFlush(controller)) return
    let ok: boolean
    try {
      ok = (await controller.flush()).ok
    } catch {
      ok = false
    }
    if (!ok) throw new InlineDraftUnsaved()
  }), [canSkipFlush, queryClient])

  return useMemo(
    () => ({ current, minimized, setMinimized, busy, controllerRef, draftId, surface, show, reveal, switchSurface, leave, popOut, close }),
    [busy, close, current, draftId, leave, minimized, popOut, reveal, show, surface, switchSurface],
  )
}
