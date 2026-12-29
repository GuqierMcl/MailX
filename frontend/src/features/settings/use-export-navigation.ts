import { useLayoutEffect, useRef, useState, type Ref, type RefObject } from 'react'
import { useExportKey, type Config } from '@/features/attachment-export/api'

export type ExportTab = 'settings' | 'directories' | 'jobs' | 'files'
export type ExportPage = { tab: ExportTab; initial?: Config; jobId?: string }

// A child of Server, not a separate sidebar section. Only explicit Back restores
// the caller. Search and sidebar jumps to other sections own their own focus.
export function useExportNavigation(scroll: RefObject<HTMLDivElement | null>, contentRef?: Ref<HTMLDivElement>) {
  // A new session must not inherit a picker snapshot, proof or selected files.
  const session = JSON.stringify(useExportKey())
  const [selection, select] = useState<{ session: string; page: ExportPage }>()
  const page = selection?.session === session ? selection.page : undefined
  function setPage(next?: ExportPage) { select(next && { session, page: next }) }
  const origin = useRef<{ top: number; focus: HTMLElement | null }>(null)
  const returning = useRef(false)

  function open(initial?: Config) {
    origin.current = {
      top: scroll.current?.scrollTop ?? 0,
      focus: document.activeElement instanceof HTMLElement ? document.activeElement : null,
    }
    setPage({ tab: initial ? 'directories' : 'settings', initial })
  }
  function fromSearch(anchor: string) {
    const match = anchor.split('.').at(-1)
    setPage({ tab: match === 'directories' || match === 'jobs' || match === 'files' ? match : 'settings' })
  }
  function stepBack() {
    if (page?.tab === 'jobs' && page.jobId) setPage({ ...page, jobId: undefined })
    else if (page?.initial) setPage({ tab: 'settings' })
    else back()
  }
  function back() {
    returning.current = true
    setPage(undefined)
  }
  useLayoutEffect(() => {
    const container = scroll.current
    if (page && container) container.scrollTo?.(0, 0)
    if (returning.current && container) {
      const previous = origin.current
      const configure = container.querySelector<HTMLElement>('[data-export-configure]')
      if (previous) container.scrollTo?.(0, previous.top)
      else configure?.scrollIntoView?.({ block: 'center' })
      const target = previous?.focus && container.contains(previous.focus) ? previous.focus : configure
      target?.focus({ preventScroll: true })
    }
    if (!page) origin.current = null
    returning.current = false
  }, [page, scroll])
  return { session, page, contentRef, setPage, stepBack, open, fromSearch, back, reset: () => setPage(undefined) }
}

export type ExportNavigation = ReturnType<typeof useExportNavigation>
