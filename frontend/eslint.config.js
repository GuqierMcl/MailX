import js from '@eslint/js'
import globals from 'globals'
import reactHooks from 'eslint-plugin-react-hooks'
import reactRefresh from 'eslint-plugin-react-refresh'
import tseslint from 'typescript-eslint'
import { defineConfig, globalIgnores } from 'eslint/config'

export default defineConfig([
  globalIgnores(['dist']),
  {
    files: ['**/*.{ts,tsx}'],
    extends: [
      js.configs.recommended,
      tseslint.configs.recommended,
      reactHooks.configs.flat.recommended,
      reactRefresh.configs.vite,
    ],
    languageOptions: {
      globals: globals.browser,
    },
  },
  {
    files: ['src/**/*.{ts,tsx}'],
    ignores: [
      'src/**/*.test.{ts,tsx}',
      'src/test/**',
      'src/lib/uuid.ts',
      'src/lib/clipboard.ts',
      'src/features/app-menu/edit.ts',
    ],
    rules: {
      'no-restricted-properties': [
        'error',
        {
          property: 'randomUUID',
          message: "Use randomUuid() from '@/lib/uuid' so plain-HTTP non-secure contexts remain functional.",
        },
        {
          property: 'clipboard',
          message: "Use writeClipboardText() from '@/lib/clipboard' (or host clipboard IPC) so plain-HTTP non-secure contexts remain functional.",
        },
      ],
    },
  },
  {
    files: ['src/**/*.{ts,tsx}'],
    ignores: ['src/lib/query-client.ts'],
    rules: {
      'no-restricted-syntax': [
        'error',
        {
          selector: 'ArrayExpression > SpreadElement > MemberExpression[object.name="mailKeys"][property.name="all"]',
          message: "Add a builder to mailKeys in '@/lib/query-client' instead, so MAIL_AFTER_SYNC says what a sync does to this data.",
        },
      ],
    },
  },
  {
    files: ['src/components/ui/**/*.{ts,tsx}'],
    rules: {
      // shadcn components intentionally export their variant definitions beside the component.
      'react-refresh/only-export-components': 'off',
    },
  },
])
