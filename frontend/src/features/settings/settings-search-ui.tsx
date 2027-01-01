import { useEffect, type RefObject } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, Cancel01Icon, Search01Icon } from '@hugeicons/core-free-icons'
import { Input } from '@/components/ui/input'
import { cn } from '@/lib/utils'
import type { SettingsSearchState } from './settings-search-state'

/** The fixed combobox at the top of the settings navigation. */
export function SettingsSearchField({ state, inputRef, statusText }: {
  state: SettingsSearchState
  inputRef: RefObject<HTMLInputElement | null>
  statusText: string
}) {
  const { t } = useTranslation('settings')
  const { query, setQuery, clear, reopen, expanded, active, hits, onKeyDown, listboxId, optionId } = state
  const hasList = expanded && hits.length > 0
  return (
    <div className="min-w-0 flex-1 md:w-full">
      <div className="relative min-w-0">
        <HugeiconsIcon
          icon={Search01Icon}
          strokeWidth={2}
          aria-hidden
          className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground"
        />
        <Input
          ref={inputRef}
          type="text"
          role="combobox"
          aria-label={t('searchLabel')}
          aria-autocomplete="list"
          aria-expanded={expanded}
          aria-controls={hasList ? listboxId : undefined}
          aria-activedescendant={hasList && active >= 0 ? optionId(active) : undefined}
          placeholder={t('searchPlaceholder')}
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          enterKeyHint="go"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onClick={reopen}
          onKeyDown={onKeyDown}
          className="h-8 pr-7 pl-7 text-[0.8125rem]"
        />
        {query !== '' && (
          <button
            type="button"
            aria-label={t('searchClear')}
            onClick={() => {
              clear()
              inputRef.current?.focus()
            }}
            className="absolute top-1/2 right-1 inline-flex size-6 -translate-y-1/2 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            <HugeiconsIcon icon={Cancel01Icon} strokeWidth={2} aria-hidden className="size-3.5" />
          </button>
        )}
      </div>
      {/* A live region kept mounted so count changes are announced; no `status` role, which would read as a second status message. */}
      <span aria-live="polite" aria-atomic="true" data-testid="settings-search-status" className="sr-only">
        {statusText}
      </span>
    </div>
  )
}

function HighlightedLabel({ text, range }: { text: string; range: [number, number] | null }) {
  if (!range) return <>{text}</>
  const [start, end] = range
  return (
    <>
      {text.slice(0, start)}
      <mark className="bg-transparent font-semibold text-foreground">{text.slice(start, end)}</mark>
      {text.slice(end)}
    </>
  )
}

/** The listbox panel: concrete settings with their page breadcrumb, or a clear empty state. */
export function SettingsSearchResults({ state }: { state: SettingsSearchState }) {
  const { t } = useTranslation('settings')
  const { expanded, hits, active, setActive, optionId, listboxId, pick } = state
  const activeId = expanded && active >= 0 ? optionId(active) : null
  useEffect(() => {
    if (!activeId) return
    document.getElementById(activeId)?.scrollIntoView?.({ block: 'nearest' })
  }, [activeId])
  if (!expanded) return null
  if (hits.length === 0) {
    return (
      <div data-testid="settings-search-empty" className="flex flex-col items-center gap-1 px-4 py-7 text-center">
        <span className="text-sm font-medium">{t('searchNoResults')}</span>
        <span className="text-xs text-muted-foreground">{t('searchNoResultsHint')}</span>
      </div>
    )
  }
  return (
    <ul
      id={listboxId}
      role="listbox"
      aria-label={t('searchResultsLabel')}
      data-testid="settings-search-list"
      className="flex flex-col gap-0.5 p-1.5"
    >
      {hits.map((hit, index) => (
        <li
          key={hit.entry.id}
          id={optionId(index)}
          role="option"
          aria-selected={index === active}
          data-settings-search-option={hit.entry.id}
          onMouseEnter={() => setActive(index)}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => pick(hit.entry)}
          className={cn(
            'flex cursor-pointer items-start gap-2 rounded-lg px-2.5 py-2 text-left outline-none transition-colors',
            index === active ? 'bg-sidebar-accent text-sidebar-accent-foreground' : 'hover:bg-sidebar-accent/60',
          )}
        >
          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="text-[0.8125rem] leading-snug font-medium break-words">
              <HighlightedLabel text={hit.label} range={hit.labelRange} />
            </span>
            <span className="truncate text-[11px] leading-snug text-muted-foreground">
              {hit.group ? `${hit.group} › ${hit.category}` : hit.category}
            </span>
          </span>
          <HugeiconsIcon
            icon={ArrowRight01Icon}
            strokeWidth={2}
            aria-hidden
            className={cn('mt-0.5 size-3.5 shrink-0', index === active ? 'text-sidebar-accent-foreground/70' : 'text-muted-foreground/60')}
          />
        </li>
      ))}
    </ul>
  )
}
