import exportSettingsSource from '../attachment-export/export-settings.tsx?raw'
import { describe, expect, it } from 'vitest'
import enSettings from '../../../../locales/en/settings.json'
import enUpdater from '../../../../locales/en/updater.json'
import zhSettings from '../../../../locales/zh-CN/settings.json'
import zhUpdater from '../../../../locales/zh-CN/updater.json'
import { SETTINGS_SEARCH_ENTRIES } from './settings-search-index'
import {
  SETTINGS_NAV_GROUPS,
  SETTINGS_SECTION_IDS,
  settingsSectionGroupKey,
  settingsSectionNameKey,
} from './settings-sections'

type Catalog = Record<string, unknown>

function readPath(catalog: Catalog, key: string): string | undefined {
  let current: unknown = catalog
  for (const segment of key.split('.')) {
    if (!current || typeof current !== 'object') return undefined
    current = (current as Catalog)[segment]
  }
  return typeof current === 'string' && current.trim() !== '' ? current : undefined
}

function resolve(language: 'en' | 'zh-CN', key: string): string | undefined {
  const separator = key.indexOf(':')
  const namespace = separator >= 0 ? key.slice(0, separator) : 'settings'
  const path = separator >= 0 ? key.slice(separator + 1) : key
  const catalogs: Record<string, Catalog> = language === 'en'
    ? { settings: enSettings as Catalog, updater: enUpdater as Catalog }
    : { settings: zhSettings as Catalog, updater: zhUpdater as Catalog }
  const catalog = catalogs[namespace]
  return catalog ? readPath(catalog, path) : undefined
}

// Vitest runs from `frontend/`, so the directory is stable across platforms and CI working directories.
/**
 * Raw source of every file that can render a `data-settings-anchor` (or pass an
 * `anchor` prop to a row). Vite inlines the text, so the test needs no Node APIs.
 */
const anchorSources = Object.entries(import.meta.glob(
  ['./*.tsx', '!./*.test.tsx', '../updater/about-updates.tsx', '../web-auth/web-account-security.tsx', '../web-auth/local-account-security.tsx',
    '../web-auth/active-sessions.tsx', '../web-auth/login-history.tsx', '../mail-backup/manager.tsx'],
  { query: '?raw', import: 'default', eager: true },
) as Record<string, string>)
  .filter(([file]) => !file.includes('.test.'))
  .map(([, source]) => source)
  .concat(exportSettingsSource)
  .join('\n')

describe('settings search index', () => {
  it('covers every settings section, including the ones outside the navigation', () => {
    for (const section of SETTINGS_SECTION_IDS) {
      expect(SETTINGS_SEARCH_ENTRIES.some((entry) => entry.section === section), section).toBe(true)
    }
    for (const group of SETTINGS_NAV_GROUPS) {
      for (const item of group.items) {
        expect(SETTINGS_SEARCH_ENTRIES.some((entry) => entry.section === item.id), item.id).toBe(true)
      }
    }
  })

  it('gives every section a name and every navigation group a heading in both locales', () => {
    for (const section of SETTINGS_SECTION_IDS) {
      const key = `settings:${settingsSectionNameKey(section)}`
      expect(resolve('en', key), `${section} en`).toBeDefined()
      expect(resolve('zh-CN', key), `${section} zh-CN`).toBeDefined()
    }
    for (const group of SETTINGS_NAV_GROUPS) {
      expect(resolve('en', `settings:${group.headingKey}`)).toBeDefined()
      expect(resolve('zh-CN', `settings:${group.headingKey}`)).toBeDefined()
    }
    for (const section of SETTINGS_SECTION_IDS) {
      const group = settingsSectionGroupKey(section)
      if (group) expect(SETTINGS_NAV_GROUPS.some((entry) => entry.headingKey === group)).toBe(true)
    }
  })

  it('keeps entry ids unique', () => {
    const ids = SETTINGS_SEARCH_ENTRIES.map((entry) => entry.id)
    expect(new Set(ids).size).toBe(ids.length)
  })

  it('points every label and description at a real locale string in both languages', () => {
    for (const entry of SETTINGS_SEARCH_ENTRIES) {
      expect(resolve('en', entry.labelKey), `${entry.id} en label ${entry.labelKey}`).toBeDefined()
      expect(resolve('zh-CN', entry.labelKey), `${entry.id} zh-CN label ${entry.labelKey}`).toBeDefined()
      if (entry.descriptionKey) {
        expect(resolve('en', entry.descriptionKey), `${entry.id} en description ${entry.descriptionKey}`).toBeDefined()
        expect(resolve('zh-CN', entry.descriptionKey), `${entry.id} zh-CN description ${entry.descriptionKey}`).toBeDefined()
      }
    }
  })

  it('renders every anchor in a pane, so no result can jump to nothing', () => {
    for (const entry of SETTINGS_SEARCH_ENTRIES) {
      expect(anchorSources.includes(`"${entry.id}"`) || anchorSources.includes(`'${entry.id}'`), `${entry.id} anchor`).toBe(true)
    }
  })

  it('stays aligned with the navigation definition', () => {
    const navSections = SETTINGS_NAV_GROUPS.flatMap((group) => group.items.map((item) => item.id))
    expect(new Set(navSections).size).toBe(navSections.length)
    for (const section of navSections) expect(SETTINGS_SECTION_IDS).toContain(section)
  })
})
