import { readFile, readdir } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import path from 'node:path'

const defaultDirectory = fileURLToPath(new URL('../locales/', import.meta.url))

// Canonical UI language order: zh-CN, en, zh-TW, ja (future: ko).
// Base languages enforce 100% key parity on every PR; extended languages allow
// missing keys (handled via runtime fallback to zh-CN / en) unless `--strict` is set.
export const BASE_LANGUAGES = ['zh-CN', 'en']
export const EXTENDED_LANGUAGES = ['zh-TW', 'ja']

const RUST_CONTRACTS = {
  'notifications.json': {
    noSubject: [],
    newMail: ['count'],
    newMailFrom: ['count', 'senders', 'more'],
    moreSenders: [],
    sent: [],
    failed: [],
    unknown: [],
    test: [],
    verificationCode: ['code'],
    copyVerificationCode: [],
    copyCodeUnavailable: [],
    copyCodeOpenMail: [],
    codeCopiedAndTrashed: [],
    codeUndoHint: [],
    codeUndo: [],
    codeUndoFailed: [],
    codeUndoFailedHint: [],
    codeCopiedMailKept: [],
    codeCleanupFailedHint: [],
    codeUndoUnavailable: [],
    codeUndoUnavailableHint: [],
  },
  'composeTemplates.json': {
    newMailTitle: [],
    imageAlt: ['alt'],
    replyIntro: ['date', 'sender'],
    forwardHeader: ['date', 'sender', 'subject', 'recipients'],
  },
}

const DESKTOP_PLAIN_KEYS = ['open', 'compose', 'sync', 'settings', 'quit']

function flatten(value, context, errors, prefix = '', output = {}) {
  for (const [key, entry] of Object.entries(value)) {
    const name = prefix ? `${prefix}.${key}` : key
    if (typeof entry === 'string' && entry.trim()) output[name] = entry
    else if (entry && typeof entry === 'object' && !Array.isArray(entry)) flatten(entry, context, errors, name, output)
    else errors.push(`${context}:${name}: invalid message`)
  }
  return output
}

function messages(catalog, language, context, errors) {
  const result = new Map()
  const plurals = new Intl.PluralRules(language).resolvedOptions().pluralCategories
  for (const [key, value] of Object.entries(flatten(catalog, context, errors))) {
    const plural = /_(zero|one|two|few|many|other)$/.exec(key)
    const name = plural ? key.slice(0, plural.index) : key
    const entry = result.get(name) ?? { parameters: new Set(), branches: new Set() }
    if (plural) {
      entry.branches.add(plural[1])
      entry.parameters.add('count')
      if (!plurals.includes(plural[1])) errors.push(`${context}:${key}: unexpected plural branch`)
    }
    for (const match of value.matchAll(/{{\s*([a-zA-Z][a-zA-Z0-9]*)\s*}}/g)) entry.parameters.add(match[1])
    if (/{{|}}/.test(value.replace(/{{\s*[a-zA-Z][a-zA-Z0-9]*\s*}}/g, ''))) {
      errors.push(`${context}:${key}: malformed interpolation`)
    }
    result.set(name, entry)
  }
  for (const [key, entry] of result) {
    if (entry.branches.size) {
      for (const branch of plurals) {
        if (!entry.branches.has(branch)) errors.push(`${context}:${key}: missing ${branch} plural branch`)
      }
    }
  }
  return result
}

async function listLocaleFiles(dir, language, errors) {
  let entries
  try {
    entries = await readdir(dir, { withFileTypes: true })
  } catch (error) {
    if (error && typeof error === 'object' && error.code === 'ENOENT') return null
    throw error
  }
  const files = []
  for (const entry of entries) {
    if (entry.name.startsWith('.')) continue
    if (!entry.isFile() || !entry.name.endsWith('.json')) {
      errors.push(`${language}:${entry.name}: unexpected non-JSON file`)
      continue
    }
    files.push(entry.name)
  }
  return files.sort()
}

async function readCatalog(filePath, language, name, errors) {
  try {
    const parsed = JSON.parse(await readFile(filePath, 'utf8'))
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      errors.push(`${language}:${name}: catalog root must be a JSON object`)
      return null
    }
    return parsed
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    errors.push(`${language}:${name}: invalid JSON (${detail})`)
    return null
  }
}

function validateRustContracts(name, language, catalog, set, errors, requireAll) {
  const required = RUST_CONTRACTS[name]
  if (required) {
    for (const [key, parameters] of Object.entries(required)) {
      const entry = set.get(key)
      if (!entry) {
        if (requireAll) errors.push(`${language}:${name}:${key}: Rust resource contract mismatch`)
        continue
      }
      if (JSON.stringify([...entry.parameters].sort()) !== JSON.stringify([...parameters].sort())) {
        errors.push(`${language}:${name}:${key}: Rust resource contract mismatch`)
      }
    }
    return
  }
  if (name === 'desktop.json') {
    for (const key of DESKTOP_PLAIN_KEYS) {
      const entry = set.get(key)
      if (!entry) {
        if (requireAll) errors.push(`${language}:${name}:${key}: Rust desktop contract mismatch`)
        continue
      }
      if (entry.parameters.size > 0) {
        errors.push(`${language}:${name}:${key}: Rust desktop contract mismatch`)
      }
    }
    if (requireAll || catalog.unread !== undefined) {
      if (typeof catalog.unread !== 'string' || !catalog.unread.includes('{count}')) {
        errors.push(`${language}:${name}:unread: missing {count} placeholder`)
      }
    }
  }
}

export async function checkI18n({ directory = defaultDirectory, strict = false } = {}) {
  const errors = []
  const knownLanguages = new Set([...BASE_LANGUAGES, ...EXTENDED_LANGUAGES])

  const rootEntries = await readdir(directory, { withFileTypes: true })
  for (const entry of rootEntries) {
    if (entry.name.startsWith('.')) continue
    if (entry.isDirectory() && !knownLanguages.has(entry.name)) {
      errors.push(`Unexpected locale directory: ${entry.name}`)
    }
  }

  const baseFiles = await Promise.all(
    BASE_LANGUAGES.map((language) => listLocaleFiles(path.join(directory, language), language, errors)),
  )
  for (let i = 0; i < BASE_LANGUAGES.length; i++) {
    if (baseFiles[i] === null) errors.push(`${BASE_LANGUAGES[i]}: missing base locale directory`)
  }
  if (baseFiles.some((list) => list === null)) {
    return { ok: false, errors, total: 0, namespaces: 0, extended: [] }
  }
  if (baseFiles.some((list) => JSON.stringify(list) !== JSON.stringify(baseFiles[0]))) {
    errors.push('Base languages have different namespaces')
  }

  const commonNamespaces = baseFiles[0].filter((name) => baseFiles.every((list) => list.includes(name)))
  const baseNamespaceSet = new Set(baseFiles[0])
  const baseNamespaceMap = new Map()
  let total = 0

  for (const name of commonNamespaces) {
    const catalogs = await Promise.all(
      BASE_LANGUAGES.map((language) => readCatalog(path.join(directory, language, name), language, name, errors)),
    )
    if (catalogs.some((catalog) => catalog === null)) continue
    const sets = catalogs.map((catalog, i) => messages(catalog, BASE_LANGUAGES[i], `${BASE_LANGUAGES[i]}:${name}`, errors))
    const keys = new Set(sets.flatMap((set) => [...set.keys()]))
    const entriesByKey = new Map()
    for (const key of keys) {
      const entries = sets.map((set, i) => [BASE_LANGUAGES[i], set.get(key)])
      const missing = entries.filter(([, entry]) => !entry)
      if (missing.length) {
        for (const [language] of missing) errors.push(`${language}:${name}:${key}: missing translation`)
        continue
      }
      const [, base] = entries[0]
      for (const [language, entry] of entries.slice(1)) {
        if (JSON.stringify([...base.parameters].sort()) !== JSON.stringify([...entry.parameters].sort())) {
          errors.push(`${language}:${name}:${key}: different parameters`)
        } else if (Boolean(base.branches.size) !== Boolean(entry.branches.size)) {
          errors.push(`${language}:${name}:${key}: inconsistent plural message`)
        }
      }
      entriesByKey.set(key, base)
      total += 1
    }
    for (let i = 0; i < BASE_LANGUAGES.length; i++) {
      validateRustContracts(name, BASE_LANGUAGES[i], catalogs[i], sets[i], errors, true)
    }
    baseNamespaceMap.set(name, { keys, entries: entriesByKey })
  }

  const extended = []
  for (const language of EXTENDED_LANGUAGES) {
    const coverage = { language, translated: 0, total, missing: [] }
    const extFiles = await listLocaleFiles(path.join(directory, language), language, errors)
    if (extFiles === null) {
      for (const [name, { keys }] of baseNamespaceMap) {
        for (const key of keys) {
          coverage.missing.push(`${name}:${key}`)
          if (strict) errors.push(`${language}:${name}:${key}: missing translation`)
        }
      }
      if (strict) errors.push(`${language}: missing extended locale directory`)
      extended.push(coverage)
      continue
    }

    for (const file of extFiles) {
      if (!baseNamespaceSet.has(file)) {
        errors.push(`${language}:${file}: unknown namespace not in base locales`)
      }
    }
    const extFileSet = new Set(extFiles)

    for (const [name, { keys: baseKeys, entries: baseEntries }] of baseNamespaceMap) {
      if (!extFileSet.has(name)) {
        for (const key of baseKeys) {
          coverage.missing.push(`${name}:${key}`)
          if (strict) errors.push(`${language}:${name}:${key}: missing translation`)
        }
        continue
      }
      const catalog = await readCatalog(path.join(directory, language, name), language, name, errors)
      if (!catalog) continue
      const extSet = messages(catalog, language, `${language}:${name}`, errors)

      for (const key of extSet.keys()) {
        if (!baseKeys.has(key)) {
          errors.push(`${language}:${name}:${key}: unknown key not in base locales`)
        }
      }

      for (const key of baseKeys) {
        const extEntry = extSet.get(key)
        if (!extEntry) {
          coverage.missing.push(`${name}:${key}`)
          if (strict) errors.push(`${language}:${name}:${key}: missing translation`)
          continue
        }
        coverage.translated += 1
        const baseEntry = baseEntries.get(key)
        if (baseEntry) {
          if (JSON.stringify([...baseEntry.parameters].sort()) !== JSON.stringify([...extEntry.parameters].sort())) {
            errors.push(`${language}:${name}:${key}: different parameters`)
          } else if (Boolean(baseEntry.branches.size) !== Boolean(extEntry.branches.size)) {
            errors.push(`${language}:${name}:${key}: inconsistent plural message`)
          }
        }
      }

      validateRustContracts(name, language, catalog, extSet, errors, false)
    }

    extended.push(coverage)
  }

  return {
    ok: errors.length === 0,
    errors,
    total,
    namespaces: commonNamespaces.length,
    extended,
  }
}

if (import.meta.main) {
  const args = process.argv.slice(2)
  const allowedFlags = new Set(['--strict', '--report'])
  const unknown = args.filter((arg) => !allowedFlags.has(arg))
  if (unknown.length) {
    console.error(`Unknown argument(s): ${unknown.join(', ')}. Supported flags: --strict, --report`)
    process.exitCode = 1
  } else {
    const strict = args.includes('--strict')
    const report = args.includes('--report')
    const result = await checkI18n({ strict })
    if (report) {
      let anyMissing = false
      for (const item of result.extended) {
        if (item.missing.length === 0) continue
        anyMissing = true
        console.log(`[${item.language}] ${item.missing.length} fallback key(s):`)
        for (const entry of item.missing) console.log(`  - ${entry}`)
      }
      if (!anyMissing) console.log('No missing extended-locale keys.')
    }
    if (!result.ok) {
      console.error(result.errors.join('\n'))
      process.exitCode = 1
    } else {
      const extendedSummary = result.extended
        .map((item) => `${item.language} ${item.translated}/${item.total} (${item.missing.length} fallback)`)
        .join(', ')
      console.log(
        `i18n resources valid: ${result.total} base messages across ${result.namespaces} namespaces (${BASE_LANGUAGES.join(', ')}); extended: ${extendedSummary}.`,
      )
    }
  }
}
