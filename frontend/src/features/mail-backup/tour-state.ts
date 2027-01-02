import { createContext, createRef, useContext, useMemo, useRef, useState } from 'react'

function targets() {
  return {
    tasks: createRef<HTMLDivElement>(), cleanup: createRef<HTMLDivElement>(),
    cache: createRef<HTMLDivElement>(), prefetch: createRef<HTMLDivElement>(), clear: createRef<HTMLDivElement>(),
    destination: createRef<HTMLFieldSetElement>(), search: createRef<HTMLFormElement>(),
    folder: createRef<HTMLDivElement>(), exports: createRef<HTMLElement>(), reader: createRef<HTMLElement>(),
    policy: createRef<HTMLDivElement>(), mode: createRef<HTMLDivElement>(), details: createRef<HTMLDivElement>(),
    source: createRef<HTMLDivElement>(), library: createRef<HTMLDivElement>(),
    folders: createRef<HTMLDivElement>(), custom: createRef<HTMLDivElement>(), dates: createRef<HTMLDivElement>(),
    coverage: createRef<HTMLDivElement>(), once: createRef<HTMLButtonElement>(), auto: createRef<HTMLDivElement>(),
  }
}

export const topics = ['basic', 'batch', 'folders', 'automatic', 'find', 'tasks', 'cleanup', 'cache', 'history'] as const
export type Topic = typeof topics[number]
type Position = {
  topic: Topic; index: number; auto?: boolean; menu?: boolean; practice?: boolean
  library?: string; resume?: { index: number; auto?: boolean }
}
export function useBackupTour(enabled: boolean) {
  const anchors = useMemo(() => targets(), [])
  const trigger = useRef<HTMLButtonElement>(null)
  const [position, go] = useState<Position | null>(null)
  if (!enabled && position) go(null)
  function close() {
    go(null)
    requestAnimationFrame(() => requestAnimationFrame(() => trigger.current?.focus({ preventScroll: true })))
  }
  function choose(topic: Topic, index = 0, library?: string) {
    const resume = position?.topic === 'basic' ? { index: position.index, auto: position.auto } : position?.resume
    go({ topic, index, library, resume: topic === 'basic' ? undefined : resume })
  }
  function move(index: number) {
    if (position) go({ ...position, index, library: index ? position.library : undefined })
  }
  return { trigger, start: () => go({ topic: 'basic', index: 0 }), active: enabled && position ? { position, anchors, go, choose, move, close } : null }
}

export const BackupTourContext = createContext<ReturnType<typeof useBackupTour>['active']>(null)
export function useGuide() { return useContext(BackupTourContext) }
