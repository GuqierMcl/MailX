import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { t } from '@/i18n'
import type { ContactSuggestion } from '@/generated/accounts'
import { matchNameRange } from '@/lib/pinyin-match'
import { cn } from '@/lib/utils'

/** Where `query` matches an email address: prefers start, after `@`/punctuation, or CJK, falling back to first substring. */
function matchAddressAt(text: string, query: string): [number, number] | null {
  const lower = text.toLowerCase()
  const term = query.trim().toLowerCase()
  if (!term) return null
  for (let at = lower.indexOf(term); at >= 0; at = lower.indexOf(term, at + 1)) {
    if (at === 0 || /[\s.\-_@<"']/.test(lower[at - 1]) || /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u.test(term)) {
      return [at, at + term.length]
    }
  }
  const first = lower.indexOf(term)
  return first >= 0 ? [first, first + term.length] : null
}

function Highlighted({
  text,
  query,
  matchRange,
  mode = 'name',
}: {
  text: string
  query: string
  matchRange?: [number, number]
  mode?: 'name' | 'address'
}) {
  const validRange = matchRange
    && matchRange[0] >= 0
    && matchRange[0] < matchRange[1]
    && matchRange[1] <= text.length
    ? matchRange
    : null
  const range = validRange ?? (mode === 'address' ? matchAddressAt(text, query) : matchNameRange(text, query))
  if (!range) return <>{text}</>
  const [at, end] = range
  return <>{text.slice(0, at)}<strong className="font-semibold">{text.slice(at, end)}</strong>{text.slice(end)}</>
}

type SuggestionListProps = {
  id: string
  /** The row's text area: the list starts under it, aligned with the chips. */
  anchor: HTMLElement | null
  items: ContactSuggestion[]
  active: number
  query: string
  /** The trimmed query string that produced `items`, to guard against stale backend `nameMatch` spans during debounce. */
  resolvedQuery?: string
  optionId: (index: number) => string
  onHover: (index: number) => void
  onPick: (item: ContactSuggestion) => void
}

/**
 * The list under a recipient row. It is portalled to the page so the island's
 * overflow cannot clip it, and fixed below the anchor so it never covers the
 * input. Pressing an item keeps focus in the input (so the field does not blur
 * and close the list first); the click then picks it. Same surface as the
 * sender picker's list.
 */
export function SuggestionList({ id, anchor, items, active, query, resolvedQuery, optionId, onHover, onPick }: SuggestionListProps) {
  const [style, setStyle] = useState<CSSProperties | null>(null)
  const list = useRef<HTMLDivElement>(null)
  // Inside a modal Dialog, portal into the dialog popup itself so Base UI's
  // modal overlay and outside-press dismissal never block clicking a suggestion.
  const dialogRoot = anchor?.closest<HTMLElement>('[data-slot="dialog-content"]') ?? null
  const trustBackendMatch = resolvedQuery === undefined || resolvedQuery === query.trim()

  useLayoutEffect(() => {
    if (!anchor) return
    const place = () => {
      const rect = anchor.getBoundingClientRect()
      const width = Math.min(Math.max(rect.width, 240), 360)
      if (dialogRoot) {
        const rootRect = dialogRoot.getBoundingClientRect()
        const top = rect.bottom - rootRect.top + dialogRoot.scrollTop + 8
        const left = rect.left - rootRect.left + dialogRoot.scrollLeft
        setStyle({ top, left, width, maxHeight: Math.max(window.innerHeight - rect.bottom - 16, 96) })
      } else {
        // The anchor is the row's text area; the row's own padding sits below it.
        const top = rect.bottom + 8
        setStyle({ top, left: rect.left, width, maxHeight: Math.max(window.innerHeight - top - 8, 96) })
      }
    }
    place()
    window.addEventListener('resize', place)
    return () => window.removeEventListener('resize', place)
  }, [anchor, dialogRoot, items.length])

  useEffect(() => {
    list.current?.querySelector(`[id="${CSS.escape(optionId(active))}"]`)?.scrollIntoView?.({ block: 'nearest' })
  }, [active, optionId])

  if (!anchor || !style) return null
  return createPortal(
    <div
      ref={list}
      id={id}
      role="listbox"
      data-slot="recipient-suggestions"
      style={style}
      onPointerDown={(event) => event.preventDefault()}
      className={cn(
        dialogRoot ? 'absolute z-50' : 'fixed z-50',
        'animate-in overflow-y-auto rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10 duration-100 fade-in-0 motion-reduce:animate-none',
      )}
    >
      {items.map((item, index) => (
        <Option key={item.groupId ?? item.address} id={optionId(index)} selected={index === active} onHover={() => onHover(index)} onPick={() => onPick(item)}>
          {item.groupId ? (
            <>
              <span className="truncate text-sm"><Highlighted text={item.name ?? ''} query={query} matchRange={trustBackendMatch ? item.nameMatch : undefined} /></span>
              <span className="truncate text-xs text-muted-foreground group-aria-selected/option:text-accent-foreground/80">
                {t('composer:recipient.groupSuggestion', { count: item.groupMembers?.length ?? 0 })}
              </span>
            </>
          ) : item.name ? (
            <>
              <span className="truncate text-sm"><Highlighted text={item.name} query={query} matchRange={trustBackendMatch ? item.nameMatch : undefined} /></span>
              <span className="truncate text-xs text-muted-foreground group-aria-selected/option:text-accent-foreground/80"><Highlighted text={item.address} query={query} mode="address" /></span>
            </>
          ) : <span className="truncate text-sm"><Highlighted text={item.address} query={query} mode="address" /></span>}
        </Option>
      ))}
    </div>,
    dialogRoot ?? document.body,
  )
}

function Option({ id, selected, onHover, onPick, children }: { id: string; selected: boolean; onHover: () => void; onPick: () => void; children: ReactNode }) {
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      onPointerMove={onHover}
      onClick={onPick}
      className={cn('group/option flex min-w-0 cursor-default flex-col gap-0.5 rounded-md px-2 py-1.5 select-none', selected && 'bg-accent text-accent-foreground')}
    >
      {children}
    </div>
  )
}
