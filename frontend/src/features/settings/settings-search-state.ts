import { createContext, useCallback, useId, useMemo, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useIsMobile } from '@/hooks/use-mobile'
import enSettings from '../../../../locales/en/settings.json'
import enUpdater from '../../../../locales/en/updater.json'
import jaSettings from '../../../../locales/ja/settings.json'
import jaUpdater from '../../../../locales/ja/updater.json'
import zhSettings from '../../../../locales/zh-CN/settings.json'
import zhUpdater from '../../../../locales/zh-CN/updater.json'
import zhTwSettings from '../../../../locales/zh-TW/settings.json'
import zhTwUpdater from '../../../../locales/zh-TW/updater.json'
import { isSupportedLocale, type SupportedLocale } from '@/i18n/locale'
import type { SettingsSearchEntry } from './settings-search-index'
import { settingsSectionGroupKey, settingsSectionNameKey } from './settings-sections'
import { filterSettingsSearch, type SettingsSearchDocument } from './settings-search'

type Language = SupportedLocale
type Catalog = Record<string, unknown>

const CATALOGS: Record<Language, Record<string, Catalog>> = {
  'zh-CN': { settings: zhSettings as Catalog, updater: zhUpdater as Catalog },
  en: { settings: enSettings as Catalog, updater: enUpdater as Catalog },
  'zh-TW': { settings: zhTwSettings as Catalog, updater: zhTwUpdater as Catalog },
  ja: { settings: jaSettings as Catalog, updater: jaUpdater as Catalog },
}

function readPath(catalog: Catalog, path: string): string {
  let current: unknown = catalog
  for (const segment of path.split('.')) {
    if (!current || typeof current !== 'object') return ''
    current = (current as Catalog)[segment]
  }
  return typeof current === 'string' ? current : ''
}

function readKey(language: Language, key: string): string {
  const separator = key.indexOf(':')
  const namespace = separator >= 0 ? key.slice(0, separator) : 'settings'
  const path = separator >= 0 ? key.slice(separator + 1) : key
  const catalog = CATALOGS[language][namespace]
  return catalog ? readPath(catalog, path) : ''
}

/** Resolves the same locale keys the panes render, in the active and alternate languages. */
export function buildSettingsSearchDocuments(entries: readonly SettingsSearchEntry[], language: Language): SettingsSearchDocument[] {
  const others: Language[] = language === 'en' ? ['zh-CN'] : language === 'zh-CN' ? ['en'] : ['en', 'zh-CN']
  return entries.map((entry) => {
    const sectionKey = `settings:${settingsSectionNameKey(entry.section)}`
    const groupKey = settingsSectionGroupKey(entry.section)
    const groupKeyPath = groupKey ? `settings:${groupKey}` : null
    const descriptionKey = entry.descriptionKey
    return {
      entry,
      label: readKey(language, entry.labelKey),
      description: descriptionKey ? readKey(language, descriptionKey) : '',
      category: readKey(language, sectionKey),
      group: groupKeyPath ? readKey(language, groupKeyPath) : '',
      keywords: entry.keywords ?? '',
      alternateShort: others.flatMap((other) => [
        readKey(other, entry.labelKey),
        readKey(other, sectionKey),
        groupKeyPath ? readKey(other, groupKeyPath) : '',
      ]).filter(Boolean),
      alternateLong: descriptionKey ? others.map((other) => readKey(other, descriptionKey)).filter(Boolean) : [],
    }
  })
}

/**
 * Query state, ranked results and the combobox keyboard contract for the settings
 * search field. Keeps the selected section untouched: only activating a result
 * asks the dialog to navigate. The query survives that, so the next match is one
 * click away. In narrow windows the results lie over the page, so they fold away
 * after a pick to show the setting, until the field is clicked or an arrow key pressed.
 */
export function useSettingsSearch(entries: readonly SettingsSearchEntry[], onPick: (entry: SettingsSearchEntry) => void) {
  const { i18n } = useTranslation('settings')
  const language: Language = isSupportedLocale(i18n.language) ? i18n.language : 'zh-CN'
  const [query, setQueryState] = useState('')
  const [activeIndex, setActiveIndex] = useState(0)
  const [picked, setPicked] = useState(false)
  const narrow = useIsMobile()
  const listboxId = useId()
  const documents = useMemo(() => buildSettingsSearchDocuments(entries, language), [entries, language])
  const hits = useMemo(() => filterSettingsSearch(documents, query), [documents, query])
  const hasQuery = query.trim().length > 0
  const expanded = hasQuery && !(picked && narrow)
  const active = hits.length === 0 ? -1 : Math.min(activeIndex, hits.length - 1)
  const optionId = useCallback((index: number) => `${listboxId}-option-${index}`, [listboxId])
  const setQuery = useCallback((next: string) => {
    setQueryState(next)
    setActiveIndex(0)
    setPicked(false)
  }, [])
  const clear = useCallback(() => {
    setQueryState('')
    setActiveIndex(0)
    setPicked(false)
  }, [])
  const reopen = useCallback(() => setPicked(false), [])
  const pick = useCallback((entry: SettingsSearchEntry) => {
    onPick(entry)
    // A click without a pointer over the row, as from a screen reader, must mark it too.
    setActiveIndex(hits.findIndex((hit) => hit.entry === entry))
    setPicked(true)
  }, [hits, onPick])
  const onKeyDown = useCallback((event: KeyboardEvent<HTMLInputElement>) => {
    // keyCode 229: some WebViews report the key that ends a composition without `isComposing`.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return
    if (!hasQuery) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      if (!expanded) {
        reopen()
        return
      }
      if (hits.length === 0) return
      const step = event.key === 'ArrowDown' ? 1 : -1
      setActiveIndex(active < 0 ? (step > 0 ? 0 : hits.length - 1) : (active + step + hits.length) % hits.length)
      return
    }
    if (event.key === 'Enter') {
      const hit = expanded && active >= 0 ? hits[active] : undefined
      if (hit) {
        event.preventDefault()
        pick(hit.entry)
      }
      return
    }
    if (event.key === 'Escape') {
      // Only the search closes: the dialog itself and any parent handler must not see this Esc.
      event.preventDefault()
      event.stopPropagation()
      event.nativeEvent.stopPropagation()
      clear()
    }
  }, [active, clear, expanded, hasQuery, hits, pick, reopen])

  return { query, setQuery, clear, reopen, expanded, hits, active, setActive: setActiveIndex, onKeyDown, listboxId, optionId, pick }
}

export type SettingsSearchState = ReturnType<typeof useSettingsSearch>

/** Active search-jump target so folded disclosures can expand automatically when a nested setting is chosen. */
export const SettingsAnchorContext = createContext<{ anchor: string; nonce: number } | null>(null)
