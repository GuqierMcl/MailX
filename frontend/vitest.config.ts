import { readdirSync, readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { configDefaults, defineConfig, mergeConfig } from 'vitest/config'
import viteConfig from './vite.config.ts'

const TEST_FILE = /\.test\.tsx?$/
const NEEDS_ISOLATION = /\bvi\.(mock|doMock|hoisted|stubGlobal|stubEnv|resetModules)\s*\(/
const EXTRA_ISOLATED_TESTS: readonly string[] = [
  // Asserts @base-ui/react's one-time <style> injection into document.head, which
  // shares module-level state across files in `isolate: false` workers.
  'src/lib/csp.test.tsx',
]

function discoverIsolatedTests(): string[] {
  const srcRoot = fileURLToPath(new URL('./src', import.meta.url))
  const isolated = new Set<string>(EXTRA_ISOLATED_TESTS)
  for (const entry of readdirSync(srcRoot, { recursive: true, encoding: 'utf8' })) {
    const normalized = entry.replaceAll('\\', '/')
    if (!TEST_FILE.test(normalized)) continue
    const content = readFileSync(`${srcRoot}/${normalized}`, 'utf8')
    if (NEEDS_ISOLATION.test(content)) isolated.add(`src/${normalized}`)
  }
  return [...isolated].sort()
}

const isolatedTests = discoverIsolatedTests()

export default mergeConfig(viteConfig, defineConfig({
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test/setup.ts'],
    restoreMocks: true,
    // Whole-workbench tests take 2–4 s alone and run many at once; 5 s (the default)
    // made them fail on busy machines and CI runners without anything being wrong.
    testTimeout: 15_000,
    // Keep TZ explicitly defined so `vi.unstubAllEnvs()` restores a concrete IANA
    // zone instead of deleting process.env.TZ and stranding V8's cached timezone on Windows.
    env: {
      TZ: process.env.TZ || Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC',
    },
    // Vitest blanks CSS by default, ?raw included; dnd-kit.test.tsx and
    // signature-dialog.test.tsx read these (the editor one only as ?raw, so the
    // components that import it stay unstyled in jsdom). index-css.test.ts reads
    // the root stylesheet as ?raw to guard the 1x text-weight rule.
    css: { include: [/styles\/dnd-kit\.css/, /composer\/mail-body-editor\.css\?raw$/, /index\.css\?raw$/] },
    // Do not set root `test.include`: `extends: true` concatenates array fields,
    // which would make `isolated` run every test file twice. Both inline projects
    // inherit the root Vite config and reuse a single shared Vite server.
    projects: [
      {
        extends: true,
        test: {
          name: 'isolated',
          isolate: true,
          include: isolatedTests,
          benchmark: {
            include: [],
          },
        },
      },
      {
        extends: true,
        test: {
          name: 'shared',
          isolate: false,
          include: ['src/**/*.test.{ts,tsx}'],
          exclude: [...configDefaults.exclude, ...isolatedTests],
          benchmark: {
            include: ['src/**/*.bench.{ts,tsx}'],
          },
        },
      },
    ],
  },
}))
