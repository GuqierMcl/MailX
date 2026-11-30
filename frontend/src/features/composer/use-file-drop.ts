import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import type { FileDragEvent, MailxClient } from '@/lib/mailx-client'
import type { MailBodyDropTarget, MailBodyEditorHandle } from './mail-body-editor'

/** What a drag over the composer would do if released now. */
export type FileDropPreview =
  | { kind: 'attachment' }
  | { kind: 'inline'; caret: MailBodyDropTarget['caret'] }

/** A drop the composer should add: as attachments, or as body images at `position`. */
export type FileDrop =
  | { dropId: string; folders: number; placement: 'attachment' }
  | { dropId: string; folders: number; placement: 'inline'; position: number }

type Target = { kind: 'attachment' } | { kind: 'inline'; target: MailBodyDropTarget } | null

/**
 * Follows the OS file drags the host reports (sending.md section 16.9). Only a drag over `region` counts; with
 * `anywhere` the whole window does (a composer window is all composer). A drag of images over the editable body
 * goes into the body at the point; anything else is attached. When the drag cannot be used (`enabled` is false, or
 * only folders), nothing is highlighted and a drop is passed on with nothing to add, so the caller can say why.
 */
export function useFileDrop({ client, enabled, anywhere, regionRef, bodyRef, onDrop }: {
  client: MailxClient
  enabled: boolean
  anywhere: boolean
  regionRef: RefObject<HTMLElement | null>
  bodyRef: RefObject<MailBodyEditorHandle | null>
  onDrop: (drop: FileDrop | { dropId: string; folders: number; placement: null }) => void
}): FileDropPreview | null {
  const [preview, setPreview] = useState<FileDropPreview | null>(null)
  const latest = useRef({ enabled, anywhere, onDrop })
  useLayoutEffect(() => { latest.current = { enabled, anywhere, onDrop } })

  useEffect(() => {
    let frame = 0
    let pending: FileDragEvent | null = null

    const over = (event: FileDragEvent) => latest.current.anywhere || contains(regionRef.current, event.position)
    const targetOf = (event: FileDragEvent): Target => {
      if (!latest.current.enabled || event.files === 0 || !over(event)) return null
      const point = event.position
      if (point && event.images) {
        // Anything going wrong while finding the spot just means "attach it".
        const target = safely(() => bodyRef.current?.dropTargetAt(point) ?? null)
        if (target) return { kind: 'inline', target }
      }
      return { kind: 'attachment' }
    }

    const show = (target: Target) => setPreview((current) => {
      const next: FileDropPreview | null = !target ? null : target.kind === 'inline' ? { kind: 'inline', caret: target.target.caret } : { kind: 'attachment' }
      if (current?.kind === next?.kind && (next?.kind !== 'inline' || (current?.kind === 'inline'
        && current.caret.left === next.caret.left && current.caret.top === next.caret.top && current.caret.height === next.caret.height))) return current
      return next
    })

    const flush = () => {
      frame = 0
      const event = pending
      pending = null
      if (event) show(targetOf(event))
    }

    const stop = client.onFilesDropped((event) => {
      if (event.phase === 'enter' || event.phase === 'over') {
        // Moves arrive faster than the screen repaints; only the last one per frame matters.
        pending = event
        if (!frame) frame = requestAnimationFrame(flush)
        return
      }
      if (frame) cancelAnimationFrame(frame)
      frame = 0
      pending = null
      setPreview(null)
      if (event.phase !== 'drop') return
      const target = targetOf(event)
      if (target?.kind === 'inline') latest.current.onDrop({ dropId: event.dropId, folders: event.folders, placement: 'inline', position: target.target.position })
      else if (target) latest.current.onDrop({ dropId: event.dropId, folders: event.folders, placement: 'attachment' })
      else if (event.files === 0 && event.folders > 0 && over(event)) {
        latest.current.onDrop({ dropId: event.dropId, folders: event.folders, placement: null })
      }
    })
    return () => {
      if (frame) cancelAnimationFrame(frame)
      stop()
    }
  }, [client, regionRef, bodyRef])

  return enabled ? preview : null
}

function contains(element: HTMLElement | null, point: FileDragEvent['position']) {
  const box = element?.getBoundingClientRect()
  return Boolean(point && box && point.x >= box.left && point.x <= box.right && point.y >= box.top && point.y <= box.bottom)
}

function safely<T>(read: () => T | null): T | null {
  try { return read() } catch { return null }
}
