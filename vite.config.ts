import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { resolve } from 'node:path'
import { readFileSync } from 'node:fs'
import { gzipSync } from 'node:zlib'
import type { Plugin } from 'vite'

const host = process.env.TAURI_DEV_HOST || '127.0.0.1'
const packageJsonPath = resolve(__dirname, 'package.json')
const packageJson = JSON.parse(readFileSync(packageJsonPath, 'utf8')) as { version?: string }
const appVersion = typeof packageJson.version === 'string' && packageJson.version.trim().length > 0
  ? packageJson.version.trim()
  : '0.0.0'

/** The Iconify packs Mermaid draws and its icon palette lists. */
const ICONIFY_PACKS = ['fa', 'fa-solid', 'fa-brands', 'gcp', 'simple-icons'] as const
const ICONIFY_MODULE = 'virtual:notia-iconify-packs'

/*
 * The Iconify packs weigh 6.4 MB as JavaScript and are only needed when a
 * diagram uses an icon. The build ships them gzipped (2.5 MB) as assets the
 * page inflates with DecompressionStream; the dev server imports them as
 * modules.
 */
function iconifyPacks(): Plugin {
  let building = false
  return {
    name: 'notia-iconify-packs',
    configResolved(config) {
      building = config.command === 'build'
    },
    resolveId(id) {
      return id === ICONIFY_MODULE ? `\0${ICONIFY_MODULE}` : undefined
    },
    load(id) {
      if (id !== `\0${ICONIFY_MODULE}`) return undefined
      if (!building) {
        const loaders = ICONIFY_PACKS.map((pack) => (
          `${JSON.stringify(pack)}: () => import(${JSON.stringify(`@iconify-json/${pack}`)}).then((module) => module.icons)`
        ))
        return `const loaders = {${loaders.join(',')}}
export function loadIconifyPack(pack) {
  const loader = loaders[pack]
  return loader ? loader().catch(() => null) : Promise.resolve(null)
}`
      }
      const urls = ICONIFY_PACKS.map((pack) => {
        const reference = this.emitFile({
          type: 'asset',
          name: `iconify-${pack}.gz`,
          source: gzipSync(readFileSync(resolve(__dirname, `node_modules/@iconify-json/${pack}/icons.json`)), { level: 9 }),
        })
        return `${JSON.stringify(pack)}: import.meta.ROLLUP_FILE_URL_${reference}`
      })
      return `const urls = {${urls.join(',')}}
export async function loadIconifyPack(pack) {
  const url = urls[pack]
  if (!url) return null
  try {
    const response = await fetch(url)
    if (!response.ok || !response.body) return null
    const inflated = response.body.pipeThrough(new DecompressionStream('gzip'))
    return JSON.parse(await new Response(inflated).text())
  } catch {
    return null
  }
}`
    },
  }
}

/*
 * KaTeX lists each font as woff2, woff and ttf. Every WebView Notia runs in
 * (WebView2, Android System WebView, the browsers that open a publication)
 * reads woff2, so the other two are dropped from the stylesheets and the
 * build. A PostCSS plugin, because Milkdown reaches KaTeX's stylesheet
 * through an @import that Vite inlines before any transform sees it.
 */
const KATEX_FALLBACK_FONTS = /,\s*url\([^)]*\.(?:woff|ttf)\)\s*format\(["'](?:woff|truetype)["']\)/g

interface CssDeclaration { prop: string; value: string }
interface CssRoot { walkDecls(callback: (declaration: CssDeclaration) => void): void }

// `Once`, not `Declaration`: Vite rewrites the urls in its own `Once`, which
// runs before any per-declaration visitor and leaves no extension behind.
const katexWoff2Only = {
  postcssPlugin: 'notia-katex-woff2-only',
  Once(root: CssRoot) {
    root.walkDecls((declaration) => {
      if (declaration.prop !== 'src' || !declaration.value.includes('KaTeX_')) return
      declaration.value = declaration.value.replace(KATEX_FALLBACK_FONTS, '')
    })
  },
}

export default defineConfig(() => ({
  plugins: [
    react(),
    iconifyPacks(),
  ],
  css: {
    postcss: { plugins: [katexWoff2Only] },
  },
  resolve: {
    alias: {
      settings: resolve(__dirname, 'src/modules/inkmath/settings.ts'),
    },
  },
  define: {
    __NOTIA_APP_VERSION__: JSON.stringify(appVersion),
  },
  clearScreen: false,
  test: {
    globals: true,
    environment: 'node',
    include: ['src/**/*.test.ts', 'src/**/*.test.tsx'],
    exclude: ['node_modules', 'dist'],
  },
  server: {
    port: 1420,
    strictPort: true,
    host: host,
    hmr: {
      protocol: 'ws',
      host: host,
      port: 1421,
    },
    watch: {
      ignored: [
        '**/src-tauri/**',
      ],
    },
  },
  optimizeDeps: {
    entries: ['index.html'],
    // The scan does not see the imports of the virtual Iconify module: they
    // are prepared at start, so the server never re-optimizes with the page
    // open (504 «Outdated Optimize Dep» and a blank window).
    include: ICONIFY_PACKS.map((pack) => `@iconify-json/${pack}`),
  },
  experimental: {
    // The published Task Manager serves the bundle under /task-manager/assets/
    // and its session cookie only reaches that path. Lazy chunks preload their
    // dependencies, and stylesheets their fonts, relative to the importing file
    // instead of from /assets/ at the root.
    renderBuiltUrl: (_filename: string, { hostType }: { hostType: 'js' | 'css' | 'html' }) => (
      hostType === 'html' ? undefined : { relative: true }
    ),
  },
  build: {
    chunkSizeWarningLimit: 600,
    modulePreload: {
      // Heavy editor dependencies must stay lazy. Vite otherwise emits
      // modulepreload links for dynamic-import dependencies in index.html,
      // making WebView2 parse Milkdown/Mermaid before a document is opened.
      resolveDependencies: (_filename: string, dependencies: string[]) => dependencies.filter((dependency) => {
        return !/(?:vendor-(?:milkdown|mermaid|katex|cytoscape|monaco)-)/.test(dependency)
      }),
    },
    rollupOptions: {
      input: {
        main: resolve(__dirname, 'index.html'),
        'public-task-manager': resolve(__dirname, 'public-task-manager.html'),
        'public-space': resolve(__dirname, 'public-space.html'),
        // The frame a public page draws each XGraph board in.
        'public-space-xgraph': resolve(__dirname, 'public-space-xgraph.html'),
      },
      output: {
        manualChunks(id: string | undefined) {
          if (!id) return undefined
          // Vite's preload helper on its own: Monaco's lazy languages use it, and
          // inside vendor-monaco every entry would load Monaco to reach it.
          if (id.includes('vite/preload-helper')) return 'vite-preload'
          // React on its own: the public site needs it without MUI or the icons.
          if (/node_modules\/(react|react-dom|scheduler)\//.test(id)) return 'vendor-react'
          if (id.includes('node_modules/@mui/material')) return 'vendor-mui'
          if (id.includes('node_modules/lucide-react/')) return 'vendor-lucide'
          if (id.includes('node_modules/@monaco-editor/') || id.includes('node_modules/monaco-editor/')) {
            return 'vendor-monaco'
          }
          // Keep editor/rendering engines in their lazy view chunks. Assigning
          // them to shared manual chunks makes Rollup import them from main
          // through the preload helper, defeating React.lazy on WebView2.
          return undefined
        },
      },
    },
  },
}))
