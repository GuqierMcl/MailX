import { createContext, type ReactNode } from 'react'

export type TitleBarSide = 'leading' | 'center' | 'trailing'
export type TitleBarSlotElements = Record<TitleBarSide, HTMLElement | null>
export type TitleBarOverflowSeverity = 'error' | 'warning' | 'info' | 'success'

export type TitleBarOverflowItem = {
  id: string
  order: number
  /** Lower priority collapses into the `···` menu earlier when space tightens. */
  priority: number
  label: string
  icon: ReactNode
  dot?: string | null
  dotSeverity?: TitleBarOverflowSeverity
  onSelect: () => void
}

/** DOM nodes and overflow registry the title bar exposes for page actions. */
export const TitleBarSlotsContext = createContext<{
  slots: TitleBarSlotElements
  register: (side: TitleBarSide, element: HTMLElement | null) => void
  overflowItems: readonly TitleBarOverflowItem[]
  collapsedIds: ReadonlySet<string>
  registerOverflow: (item: TitleBarOverflowItem) => () => void
  setCollapsedIds: (ids: ReadonlySet<string>) => void
  getLatestOverflowItem: (id: string) => TitleBarOverflowItem | undefined
} | null>(null)
