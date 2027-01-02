import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";
import tailwindcss from "@tailwindcss/vite";
import { readFileSync } from "node:fs";

const configDirectory = dirname(fileURLToPath(import.meta.url));
// The root package.json is the workspace version source.
const appVersion = JSON.parse(readFileSync(resolve(configDirectory, "../package.json"), "utf8")).version;

// https://vite.dev/config/
export default defineConfig({
  plugins: [react(), tailwindcss(), {
    name: 'mailx-web-push',
    apply: 'build',
    buildStart() {
      if (process.env.TAURI_ENV_PLATFORM) return
      const fileName = 'mailx-push.js'
      this.emitFile({ type: 'asset', fileName, source: readFileSync(resolve(configDirectory, fileName)) })
    },
  }],
  define: { __APP_VERSION__: JSON.stringify(appVersion) },
  server: {
    // Prepare this lazy module on dev-server startup, before the first composer
    // asks for it. Production keeps the editor in its own dynamically loaded chunk.
    warmup: { clientFiles: ['./src/features/composer/mail-body-editor.tsx'] },
  },
  build: {
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: 'vendor-react', test: /[\\/]node_modules[\\/](react|react-dom|scheduler|use-sync-external-store)[\\/]/, priority: 30 },
            // Keep `marked` above `vendor-editor`: both the eager AI markdown renderer and
            // lazy `@tiptap/markdown` import it, so without higher priority Rolldown's
            // recursive dependency inclusion would pull `vendor-editor` into the initial entry.
            { name: 'vendor-data', test: /[\\/]node_modules[\\/](@tanstack|i18next|react-i18next|@tauri-apps|marked)[\\/]/, priority: 26 },
            { name: 'vendor-ui', test: /[\\/]node_modules[\\/](@base-ui|@floating-ui|tabbable|cmdk|react-resizable-panels)[\\/]/, priority: 24 },
            { name: 'vendor-dnd', test: /[\\/]node_modules[\\/]@dnd-kit[\\/]/, priority: 22 },
            { name: 'vendor-icons', test: /[\\/]node_modules[\\/]@hugeicons[\\/]/, priority: 20 },
            { name: 'vendor-editor', test: /[\\/]node_modules[\\/](@tiptap[\\/]|prosemirror-)/, priority: 10 },
          ],
        },
      },
    },
  },
  resolve: {
    alias: {
      "@": resolve(configDirectory, "./src"),
    },
  },
});
