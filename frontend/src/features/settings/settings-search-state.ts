import { createContext, useCallback, useId, useMemo, useState, type KeyboardEvent } from 'react'
import { useTranslation } from 'react-i18next'
import enSettings from '../../../../locales/en/settings.json'
import enUpdater from '../../../../locales/en/updater.json'
import jaSettings from '../../../../locales/ja/settings.json'
import jaUpdater from '../../../../locales/ja/updater.json'
import zhSettings from '../../../../locales/zh-CN/settings.json'
import zhUpdater from '../../../../locales/zh-CN/updater.json'
import type { SettingsSearchEntry } from './settings-search-index'
import { settingsSectionGroupKey, settingsSectionNameKey } from './settings-sections'
import { filterSettingsSearch, type SettingsSearchDocument } from './settings-search'

type Language = 'en' | 'zh-CN' | 'ja'
type Catalog = Record<string, unknown>

const CATALOGS: Record<Language, Record<string, Catalog>> = {
  en: { settings: enSettings as Catalog, updater: enUpdater as Catalog },
  'zh-CN': { settings: zhSettings as Catalog, updater: zhUpdater as Catalog },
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

/** Resolves the same locale keys the panes render, in the active and the other language. */
export function buildSettingsSearchDocuments(entries: readonly SettingsSearchEntry[], language: Language): SettingsSearchDocument[] {
  const others: Language[] = language === 'en' ? ['zh-CN'] : language === 'ja' ? ['en', 'zh-CN'] : ['en']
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
 * asks the dialog to navigate.
 */
export function useSettingsSearch(entries: readonly SettingsSearchEntry[], onPick: (entry: SettingsSearchEntry) => void) {
  const { i18n } = useTranslation('settings')
  const language: Language = i18n.language === 'en' ? 'en' : i18n.language === 'ja' ? 'ja' : 'zh-CN'
  const [query, setQueryState] = useState('')
  const [activeIndex, setActiveIndex] = useState(0)
  const listboxId = useId()
  const documents = useMemo(() => buildSettingsSearchDocuments(entries, language), [entries, language])
  const hits = useMemo(() => filterSettingsSearch(documents, query), [documents, query])
  const expanded = query.trim().length > 0
  const active = hits.length === 0 ? -1 : Math.min(activeIndex, hits.length - 1)
  const optionId = useCallback((index: number) => `${listboxId}-option-${index}`, [listboxId])
  const setQuery = useCallback((next: string) => {
    setQueryState(next)
    setActiveIndex(0)
  }, [])
  const clear = useCallback(() => {
    setQueryState('')
    setActiveIndex(0)
  }, [])
  const pick = useCallback((entry: SettingsSearchEntry) => {
    onPick(entry)
    clear()
  }, [clear, onPick])
  const onKeyDown = useCallback((event: KeyboardEvent<HTMLInputElement>) => {
    // keyCode 229: some WebViews report the key that ends a composition without `isComposing`.
    if (event.nativeEvent.isComposing || event.keyCode === 229) return
    if (!expanded) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      if (hits.length === 0) return
      const step = event.key === 'ArrowDown' ? 1 : -1
      setActiveIndex(active < 0 ? (step > 0 ? 0 : hits.length - 1) : (active + step + hits.length) % hits.length)
      return
    }
    if (event.key === 'Enter') {
      const hit = active >= 0 ? hits[active] : undefined
      if (hit) {
        event.preventDefault()
        pick(hit.entry)
      }
      return
    }
    if (event.key === 'Escape') {
      // Only the results close: the dialog itself and any parent handler must not see this Esc.
      event.preventDefault()
      event.stopPropagation()
      event.nativeEvent.stopPropagation()
      clear()
    }
  }, [active, clear, expanded, hits, pick])

  return { query, setQuery, clear, expanded, hits, active, setActive: setActiveIndex, onKeyDown, listboxId, optionId, pick }
}

export type SettingsSearchState = ReturnType<typeof useSettingsSearch>

/** Active search-jump target so folded disclosures can expand automatically when a nested setting is chosen. */
export const SettingsAnchorContext = createContext<{ anchor: string; nonce: number } | null>(null)
