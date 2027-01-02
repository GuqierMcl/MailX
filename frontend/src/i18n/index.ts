import i18next from 'i18next'
import { initReactI18next } from 'react-i18next'

const resources: Record<string, Record<string, Record<string, unknown>>> = {}
// Eagerly bundle only the two base/fallback languages; additional locales load on demand.
const eagerCatalogs = import.meta.glob('../../../locales/{zh-CN,en}/*.json', { eager: true, import: 'default' })
const lazyCatalogs = import.meta.glob(
  ['../../../locales/*/*.json', '!../../../locales/{zh-CN,en}/*.json'],
  { import: 'default' },
)

for (const [path, catalog] of Object.entries(eagerCatalogs)) {
  const match = /\/([^/]+)\/([^/]+)\.json$/.exec(path)
  if (match) (resources[match[1]] ??= {})[match[2]] = catalog as Record<string, unknown>
}

export const i18n = i18next.createInstance()
void i18n.use(initReactI18next).init({
  resources,
  lng: 'zh-CN',
  supportedLngs: ['zh-CN', 'en', 'zh-TW', 'ja'],
  fallbackLng: {
    'zh-TW': ['zh-CN', 'en'],
    default: ['en'],
  },
  defaultNS: 'common',
  initAsync: false,
  interpolation: { escapeValue: false },
  react: { useSuspense: false },
})

const loadedLocales = new Set<string>(['zh-CN', 'en'])
const pendingLocales = new Map<string, Promise<void>>()

export function isLocaleLoaded(locale: string): boolean {
  return loadedLocales.has(locale)
}

export function ensureLocaleLoaded(locale: string): Promise<void> {
  if (loadedLocales.has(locale)) return Promise.resolve()
  const existing = pendingLocales.get(locale)
  if (existing) return existing
  const loaders: Array<Promise<void>> = []
  for (const [path, load] of Object.entries(lazyCatalogs)) {
    const match = /\/([^/]+)\/([^/]+)\.json$/.exec(path)
    if (!match || match[1] !== locale) continue
    const ns = match[2]
    loaders.push(
      (load as () => Promise<Record<string, unknown>>)().then((catalog) => {
        i18n.addResourceBundle(locale, ns, catalog, true, true)
      }),
    )
  }
  if (loaders.length === 0) return Promise.resolve()
  const promise = Promise.all(loaders)
    .then(() => {
      loadedLocales.add(locale)
    })
    .finally(() => {
      pendingLocales.delete(locale)
    })
  pendingLocales.set(locale, promise)
  return promise
}

const rawChangeLanguage = i18n.changeLanguage.bind(i18n)
i18n.changeLanguage = ((lng?: string, callback?: Parameters<typeof rawChangeLanguage>[1]) => {
  if (!lng || isLocaleLoaded(lng)) return rawChangeLanguage(lng, callback)
  return ensureLocaleLoaded(lng).then(() => rawChangeLanguage(lng, callback))
}) as typeof i18n.changeLanguage

// Resolve at invocation time, including calls outside React event handlers.
export const t: typeof i18n.t = i18n.t.bind(i18n)
