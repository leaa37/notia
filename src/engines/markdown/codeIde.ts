/*
 * The files of an IDE block (`{% ide %}`): an example of code in several
 * files, each one a `{% code title="ruta/archivo" %}` frame with its fenced
 * code. The block may hold variants of the same example in other languages
 * (`{% variant title="Java" %}`…`{% endvariant %}`, like the tabs of a
 * multicode), each one with its own files. The editor and the public page
 * show the same thing: a tab per variant, a tree of folders and files
 * (folders first, then by name) and the code of one file at a time. Rust
 * writes the site's tree with the same rules (`public_spaces/render/ide.rs`).
 */

export interface IdeFile {
  /** Path inside the example, as the tree shows it: `src/Main.java`. */
  path: string
  /** Language of the fence: `java`, `c`, `php`…; empty for plain text. */
  language: string
  code: string
}

/** One variant of the example: its name (`Java`, `.NET`…) and its files. */
export interface IdeProject {
  /** Empty for an example without variants. */
  name: string
  files: IdeFile[]
}

export interface IdeLanguage {
  /** What the fence says. */
  id: string
  label: string
  /** Monaco's language for it. */
  monaco: string
}

/** The languages the selector offers, in its order. */
export const IDE_LANGUAGES: readonly IdeLanguage[] = [
  { id: 'c', label: 'C', monaco: 'c' },
  { id: 'cpp', label: 'C++', monaco: 'cpp' },
  { id: 'csharp', label: 'C#', monaco: 'csharp' },
  { id: 'java', label: 'Java', monaco: 'java' },
  { id: 'kotlin', label: 'Kotlin', monaco: 'kotlin' },
  { id: 'php', label: 'PHP', monaco: 'php' },
  { id: 'python', label: 'Python', monaco: 'python' },
  { id: 'javascript', label: 'JavaScript', monaco: 'javascript' },
  { id: 'typescript', label: 'TypeScript', monaco: 'typescript' },
  { id: 'go', label: 'Go', monaco: 'go' },
  { id: 'rust', label: 'Rust', monaco: 'rust' },
  { id: 'swift', label: 'Swift', monaco: 'swift' },
  { id: 'ruby', label: 'Ruby', monaco: 'ruby' },
  { id: 'dart', label: 'Dart', monaco: 'dart' },
  { id: 'scala', label: 'Scala', monaco: 'scala' },
  { id: 'sql', label: 'SQL', monaco: 'sql' },
  { id: 'html', label: 'HTML', monaco: 'html' },
  { id: 'css', label: 'CSS', monaco: 'css' },
  { id: 'scss', label: 'SCSS', monaco: 'scss' },
  { id: 'json', label: 'JSON', monaco: 'json' },
  { id: 'yaml', label: 'YAML', monaco: 'yaml' },
  { id: 'xml', label: 'XML', monaco: 'xml' },
  { id: 'markdown', label: 'Markdown', monaco: 'markdown' },
  { id: 'bash', label: 'Shell', monaco: 'shell' },
  { id: 'powershell', label: 'PowerShell', monaco: 'powershell' },
  { id: 'dockerfile', label: 'Dockerfile', monaco: 'dockerfile' },
  { id: 'ini', label: 'INI', monaco: 'ini' },
  { id: '', label: 'Texto', monaco: 'plaintext' },
]

/** Other names a fence uses for the same language. */
const LANGUAGE_ALIASES: Record<string, string> = {
  'c++': 'cpp', cc: 'cpp', cs: 'csharp', 'c#': 'csharp', kt: 'kotlin', py: 'python',
  js: 'javascript', jsx: 'javascript', ts: 'typescript', tsx: 'typescript', golang: 'go', rs: 'rust',
  rb: 'ruby', htm: 'html', yml: 'yaml', md: 'markdown', sh: 'bash', shell: 'bash', zsh: 'bash',
  ps1: 'powershell', docker: 'dockerfile', text: '', txt: '', plaintext: '',
}

/** The language of a fence; one the selector does not list keeps its name and shows as text. */
export function ideLanguage(fence: string): IdeLanguage {
  const lower = fence.trim().toLowerCase()
  const id = lower in LANGUAGE_ALIASES ? LANGUAGE_ALIASES[lower] as string : lower
  return IDE_LANGUAGES.find((language) => language.id === id) ?? { id: fence.trim(), label: fence.trim(), monaco: 'plaintext' }
}

function readFiles(value: unknown): IdeFile[] {
  if (!Array.isArray(value)) return []
  return value.flatMap((item) => {
    if (!item || typeof item !== 'object') return []
    const { path, language, code } = item as Record<string, unknown>
    return [{ path: typeof path === 'string' ? path : '', language: typeof language === 'string' ? language : '', code: typeof code === 'string' ? code : '' }]
  })
}

/** The variants kept in the block's attribute; anything unreadable is left out. */
export function parseIdeProjects(json: unknown): IdeProject[] {
  if (typeof json !== 'string') return []
  try {
    const value = JSON.parse(json) as unknown
    if (!Array.isArray(value)) return []
    return value.flatMap((item) => {
      if (!item || typeof item !== 'object') return []
      const { name, files } = item as Record<string, unknown>
      return [{ name: typeof name === 'string' ? name : '', files: readFiles(files) }]
    })
  } catch {
    return []
  }
}

/** The tab of a variant: its name, or its number when it has none. */
export function ideProjectLabel(project: IdeProject, index: number): string {
  return project.name.trim() || `Variante ${index + 1}`
}

/** The folders and name of a path: `src\main//App.java` is `src`, `main` and `App.java`. */
export function pathSegments(path: string): string[] {
  return path.split(/[\\/]/).map((segment) => segment.trim()).filter(Boolean)
}

/** The name the tree shows for a file without a path. */
export const UNNAMED_FILE = 'Sin nombre'

export type IdeTreeNode =
  | { kind: 'folder'; name: string; path: string; children: IdeTreeNode[] }
  | { kind: 'file'; name: string; index: number }

function compareNames(left: string, right: string): number {
  const a = left.toLowerCase()
  const b = right.toLowerCase()
  if (a !== b) return a < b ? -1 : 1
  return left < right ? -1 : left > right ? 1 : 0
}

function sortTree(nodes: IdeTreeNode[]): IdeTreeNode[] {
  nodes.sort((left, right) => {
    if (left.kind !== right.kind) return left.kind === 'folder' ? -1 : 1
    return compareNames(left.name, right.name)
  })
  nodes.forEach((node) => {
    if (node.kind === 'folder') sortTree(node.children)
  })
  return nodes
}

/** The tree of the files: folders first, then files, each by name. */
export function ideTree(files: readonly IdeFile[]): IdeTreeNode[] {
  const root: IdeTreeNode[] = []
  files.forEach((file, index) => {
    const segments = pathSegments(file.path)
    const name = segments.pop() ?? UNNAMED_FILE
    let level = root
    let folderPath = ''
    for (const segment of segments) {
      folderPath = folderPath ? `${folderPath}/${segment}` : segment
      let folder = level.find((node): node is Extract<IdeTreeNode, { kind: 'folder' }> => node.kind === 'folder' && node.name === segment)
      if (!folder) {
        folder = { kind: 'folder', name: segment, path: folderPath, children: [] }
        level.push(folder)
      }
      level = folder.children
    }
    level.push({ kind: 'file', name, index })
  })
  return sortTree(root)
}

/** A path no other file has: `nuevo.txt`, then `nuevo-2.txt`… in the folder of `near`. */
export function freeIdePath(files: readonly IdeFile[], near = '', name = 'nuevo', extension = 'txt'): string {
  const folder = pathSegments(near).slice(0, -1).join('/')
  const taken = new Set(files.map((file) => pathSegments(file.path).join('/')))
  for (let number = 1; ; number += 1) {
    const candidate = `${folder ? `${folder}/` : ''}${name}${number === 1 ? '' : `-${number}`}.${extension}`
    if (!taken.has(candidate)) return candidate
  }
}

/** A fence longer than any run of backticks in the code. */
function fenceFor(code: string): string {
  const longest = Math.max(0, ...[...code.matchAll(/`+/g)].map((match) => match[0].length))
  return '`'.repeat(Math.max(3, longest + 1))
}

function attributeValue(value: string): string {
  return value.replace(/"/g, '&quot;')
}

function fileLines(files: readonly IdeFile[]): string[] {
  return files.flatMap((file) => {
    const fence = fenceFor(file.code)
    const code = file.code.endsWith('\n') ? file.code.slice(0, -1) : file.code
    return [`{% code title="${attributeValue(pathSegments(file.path).join('/'))}" %}`, `${fence}${file.language.trim()}`, code, fence, '{% endcode %}']
  })
}

/**
 * The block as it is written in the note. A single variant without a name
 * holds its files directly; otherwise each variant goes in its tag.
 */
export function writeIde(title: string, projects: readonly IdeProject[]): string {
  const lines = [`{% ide${title ? ` title="${attributeValue(title)}"` : ''} %}`]
  const [only] = projects
  if (projects.length === 1 && only && !only.name.trim()) {
    lines.push(...fileLines(only.files))
  } else {
    projects.forEach((project) => {
      lines.push(`{% variant title="${attributeValue(project.name.trim())}" %}`, ...fileLines(project.files), '{% endvariant %}')
    })
  }
  lines.push('{% endide %}')
  return lines.join('\n')
}
