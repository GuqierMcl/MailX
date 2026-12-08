import { defineConfig, mergeConfig } from 'vitest/config'
import viteConfig from './vite.config.ts'

export default mergeConfig(viteConfig, defineConfig({
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test/setup.ts'],
    restoreMocks: true,
    include: ['src/**/*.test.{ts,tsx}'],
    // Whole-workbench tests take 2–4 s alone and run many at once; 5 s (the default)
    // made them fail on busy machines and CI runners without anything being wrong.
    testTimeout: 15_000,
    // Vitest blanks CSS by default, ?raw included; dnd-kit.test.tsx and
    // signature-dialog.test.tsx read these (the editor one only as ?raw, so the
    // components that import it stay unstyled in jsdom). index-css.test.ts reads
    // the root stylesheet as ?raw to guard the 1x text-weight rule.
    css: { include: [/styles\/dnd-kit\.css/, /composer\/mail-body-editor\.css\?raw$/, /index\.css\?raw$/] },
  },
}))
