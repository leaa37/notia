import type * as MonacoApi from 'monaco-editor/esm/vs/editor/editor.api.js'

/*
 * Monaco for the IDE blocks, shared by the note editor and the public page.
 * It loads on first use, with only the languages the selector offers
 * (`IDE_LANGUAGES`) and its own worker served from the same origin, so the
 * site's policy (`script-src 'self'`) and the app's let it run. Its colours
 * come from the palette: the block's element states them as `--ide-*`
 * properties (`gitbook.css`, `publicSpace.css`) and `applyIdeTheme` reads them.
 */

export type Monaco = typeof MonacoApi

let monacoPromise: Promise<Monaco> | null = null

function loadLanguages(): Promise<unknown[]> {
  return Promise.all([
    import('monaco-editor/esm/vs/basic-languages/cpp/cpp.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/csharp/csharp.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/java/java.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/kotlin/kotlin.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/php/php.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/python/python.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/javascript/javascript.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/typescript/typescript.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/go/go.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/rust/rust.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/swift/swift.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/ruby/ruby.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/dart/dart.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/scala/scala.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/sql/sql.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/html/html.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/css/css.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/scss/scss.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/yaml/yaml.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/xml/xml.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/markdown/markdown.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/shell/shell.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/powershell/powershell.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/dockerfile/dockerfile.contribution.js'),
    import('monaco-editor/esm/vs/basic-languages/ini/ini.contribution.js'),
  ])
}

/** Monaco with the IDE languages, loaded once. */
export function loadMonaco(): Promise<Monaco> {
  monacoPromise ??= (async () => {
    const { default: EditorWorker } = await import('monaco-editor/esm/vs/editor/editor.worker.js?worker')
    ;(self as unknown as { MonacoEnvironment?: { getWorker: () => Worker } }).MonacoEnvironment = {
      getWorker: () => new EditorWorker(),
    }
    const monaco = await import('monaco-editor/esm/vs/editor/editor.api.js')
    await loadLanguages()
    return monaco
  })()
  // A failed load (offline chunk, blocked worker) can be tried again later.
  monacoPromise.catch(() => { monacoPromise = null })
  return monacoPromise
}

/**
 * Monaco's language for a selector entry. JSON has no tokenizer of its own
 * without its language service, so it is coloured as JavaScript.
 */
export function monacoLanguageOf(monacoId: string): string {
  return monacoId === 'json' ? 'javascript' : monacoId
}

/** `#RRGGBB` of a colour the browser computed (`#abc`, `#aabbcc`, `rgb()`), or `null`. */
export function hexColour(value: string): string | null {
  const text = value.trim()
  const short = /^#([0-9a-f])([0-9a-f])([0-9a-f])$/i.exec(text)
  if (short) return `#${short.slice(1).map((digit) => `${digit}${digit}`).join('')}`.toLowerCase()
  if (/^#[0-9a-f]{6}$/i.test(text)) return text.toLowerCase()
  const rgb = /^rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)/i.exec(text)
  if (!rgb) return null
  return `#${rgb.slice(1, 4).map((part) => Number(part).toString(16).padStart(2, '0')).join('')}`
}

function isDark(hex: string): boolean {
  const [red, green, blue] = [1, 3, 5].map((start) => Number.parseInt(hex.slice(start, start + 2), 16) / 255)
  return 0.2126 * (red ?? 0) + 0.7152 * (green ?? 0) + 0.0722 * (blue ?? 0) < 0.5
}

const THEME = 'notia-ide'

/** Defines and applies the theme with the colours `host` states (`--ide-*`). */
export function applyIdeTheme(monaco: Monaco, host: HTMLElement): void {
  const style = getComputedStyle(host)
  const colour = (name: string, fallback: string) => hexColour(style.getPropertyValue(`--ide-${name}`)) ?? fallback
  const background = colour('bg', '#161d2e')
  const text = colour('text', '#edf0f5')
  const muted = colour('muted', '#8892a6')
  const hairline = colour('hairline', '#29334a')
  const accent = colour('accent', '#4fd1c5')
  const token = (name: string, fallback: string) => colour(name, fallback).slice(1)
  monaco.editor.defineTheme(THEME, {
    base: isDark(background) ? 'vs-dark' : 'vs',
    inherit: true,
    rules: [
      { token: '', foreground: text.slice(1) },
      { token: 'comment', foreground: muted.slice(1), fontStyle: 'italic' },
      { token: 'keyword', foreground: token('keyword', '#6c8eff') },
      { token: 'string', foreground: token('string', '#6fcf97') },
      { token: 'number', foreground: token('number', '#ffb86b') },
      { token: 'type', foreground: token('type', '#a78bfa') },
      { token: 'tag', foreground: token('type', '#a78bfa') },
      { token: 'attribute.name', foreground: token('property', '#f28cb1') },
      { token: 'attribute.value', foreground: token('string', '#6fcf97') },
      { token: 'variable', foreground: text.slice(1) },
      { token: 'delimiter', foreground: muted.slice(1) },
      { token: 'operator', foreground: muted.slice(1) },
      { token: 'annotation', foreground: accent.slice(1) },
    ],
    colors: {
      'editor.background': background,
      'editor.foreground': text,
      'editorLineNumber.foreground': muted,
      'editorLineNumber.activeForeground': text,
      'editorCursor.foreground': accent,
      'editor.selectionBackground': `${accent}40`,
      'editor.inactiveSelectionBackground': `${accent}26`,
      'editor.lineHighlightBackground': `${hairline}66`,
      'editor.lineHighlightBorder': '#00000000',
      'editorIndentGuide.background1': `${hairline}`,
      'editorWidget.background': background,
      'editorWidget.border': hairline,
      'editorGutter.background': background,
      'focusBorder': accent,
      'scrollbarSlider.background': `${hairline}99`,
      'scrollbarSlider.hoverBackground': `${muted}66`,
    },
  })
  monaco.editor.setTheme(THEME)
}

/** What both the editor and the page give every IDE editor. */
export const IDE_EDITOR_OPTIONS: MonacoApi.editor.IStandaloneEditorConstructionOptions = {
  automaticLayout: true,
  minimap: { enabled: false },
  scrollBeyondLastLine: false,
  fontSize: 13,
  lineNumbers: 'on',
  renderLineHighlight: 'line',
  tabSize: 4,
  fixedOverflowWidgets: true,
  // The page keeps scrolling when the wheel or a finger reaches the editor's end.
  scrollbar: { alwaysConsumeMouseWheel: false, useShadows: false },
  overviewRulerLanes: 0,
  contextmenu: false,
  theme: THEME,
}
