import { describe, expect, it } from 'vitest'
import { freeIdePath, ideLanguage, ideProjectLabel, ideTree, parseIdeProjects, writeIde, type IdeFile, type IdeTreeNode } from './codeIde'

const file = (path: string, language = '', code = ''): IdeFile => ({ path, language, code })

function names(nodes: IdeTreeNode[]): string[] {
  return nodes.map((node) => (node.kind === 'folder' ? `${node.name}/[${names(node.children).join(',')}]` : `${node.name}#${node.index}`))
}

describe('IDE block files', () => {
  // The same tree Rust writes for the site (render/ide.rs).
  it('puts folders first and sorts by name, like the site', () => {
    const files = [file('src/Main.java'), file('README.md'), file('src/util/Texto.java'), file('build.gradle'), file('src/App.java'), file('')]
    expect(names(ideTree(files))).toEqual(['src/[util/[Texto.java#2],App.java#4,Main.java#0]', 'build.gradle#3', 'README.md#1', 'Sin nombre#5'])
  })

  it('names languages like the selector and keeps unknown ones', () => {
    expect(ideLanguage('C++')).toMatchObject({ id: 'cpp', label: 'C++', monaco: 'cpp' })
    expect(ideLanguage('php').label).toBe('PHP')
    expect(ideLanguage('sh')).toMatchObject({ id: 'bash', monaco: 'shell' })
    expect(ideLanguage('')).toMatchObject({ label: 'Texto', monaco: 'plaintext' })
    expect(ideLanguage('cobol')).toMatchObject({ id: 'cobol', label: 'cobol', monaco: 'plaintext' })
  })

  it('writes each file as a code frame with a fence longer than its backticks', () => {
    expect(writeIde('Ej "1"', [{ name: '', files: [file('src//a.md', 'markdown', 'uno\n```\ndos\n'), file('b.c', 'c', 'int x;')] }])).toBe([
      '{% ide title="Ej &quot;1&quot;" %}',
      '{% code title="src/a.md" %}',
      '````markdown',
      'uno',
      '```',
      'dos',
      '````',
      '{% endcode %}',
      '{% code title="b.c" %}',
      '```c',
      'int x;',
      '```',
      '{% endcode %}',
      '{% endide %}',
    ].join('\n'))
  })

  it('writes each variant in its tag, a single named one too', () => {
    expect(writeIde('', [{ name: 'Java', files: [file('Main.java', 'java', 'class Main {}')] }, { name: ' C ', files: [file('main.c', 'c', 'int main;')] }])).toBe([
      '{% ide %}',
      '{% variant title="Java" %}',
      '{% code title="Main.java" %}',
      '```java',
      'class Main {}',
      '```',
      '{% endcode %}',
      '{% endvariant %}',
      '{% variant title="C" %}',
      '{% code title="main.c" %}',
      '```c',
      'int main;',
      '```',
      '{% endcode %}',
      '{% endvariant %}',
      '{% endide %}',
    ].join('\n'))
    expect(writeIde('', [{ name: 'Java', files: [] }])).toBe('{% ide %}\n{% variant title="Java" %}\n{% endvariant %}\n{% endide %}')
  })

  it('names a variant without a name by its number', () => {
    expect(ideProjectLabel({ name: ' ', files: [] }, 1)).toBe('Variante 2')
    expect(ideProjectLabel({ name: '.NET', files: [] }, 0)).toBe('.NET')
  })

  it('finds a free path next to the open file', () => {
    expect(freeIdePath([file('src/nuevo.java'), file('src/Main.java')], 'src/Main.java', 'nuevo', 'java')).toBe('src/nuevo-2.java')
    expect(freeIdePath([], '', 'nuevo', 'txt')).toBe('nuevo.txt')
  })

  it('reads only well-formed variants and files from the attribute', () => {
    expect(parseIdeProjects('[{"name":"C","files":[{"path":"a","language":"c","code":"x"},3,{"path":1}]},7,{"files":"no"}]')).toEqual([
      { name: 'C', files: [file('a', 'c', 'x'), file('', '', '')] },
      { name: '', files: [] },
    ])
    expect(parseIdeProjects('roto')).toEqual([])
  })
})
