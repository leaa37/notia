// @vitest-environment happy-dom
import { describe, expect, it, vi } from 'vitest'
import { wireIdes } from './ideEnhancer'

/** What `render/ide.rs` writes for `src/Main.java` and `README.md`. */
const IDE = [
  '<div class="ps-ide" role="group" aria-label="Ejemplo"><div class="ps-ide-body"><nav class="ps-ide-files" aria-label="Archivos"><ul class="ps-ide-tree" role="tree">',
  '<li role="treeitem" aria-expanded="true"><button type="button" class="ps-ide-folder" data-folder="src" aria-expanded="true">src</button><ul role="group">',
  '<li role="treeitem" aria-selected="true"><button type="button" class="ps-ide-file" data-file="0" aria-current="true">Main.java</button></li></ul></li>',
  '<li role="treeitem" aria-selected="false"><button type="button" class="ps-ide-file" data-file="1">README.md</button></li></ul></nav>',
  '<div class="ps-ide-main">',
  '<div class="ps-ide-panel" data-file="0" data-language="java"><div class="ps-ide-bar"><button type="button" class="ps-ide-copy"><span>Copiar</span></button></div><div class="ps-code-block"><pre class="ps-code"><code><span class="ps-line">class Main {</span><span class="ps-line">}</span></code></pre></div></div>',
  '<div class="ps-ide-panel" data-file="1" data-language="markdown" hidden><div class="ps-ide-bar"><button type="button" class="ps-ide-copy"><span>Copiar</span></button></div><div class="ps-code-block"><pre class="ps-code"><code><span class="ps-line"># Hola</span></code></pre></div></div>',
  '</div></div></div>',
].join('')

function page() {
  const root = document.createElement('div')
  root.innerHTML = IDE
  document.body.append(root)
  return root
}

describe('IDE blocks of the public page', () => {
  it('opens a file of the tree and closes a folder', () => {
    const root = page()
    wireIdes(root, async () => true)
    root.querySelector<HTMLButtonElement>('[data-file="1"]')?.click()
    const panels = root.querySelectorAll<HTMLElement>('.ps-ide-panel')
    expect(panels[0]?.hidden).toBe(true)
    expect(panels[1]?.hidden).toBe(false)
    expect(root.querySelector('[data-file="1"]')?.getAttribute('aria-current')).toBe('true')
    expect(root.querySelector('[data-file="0"]')?.hasAttribute('aria-current')).toBe(false)
    const folder = root.querySelector<HTMLButtonElement>('.ps-ide-folder')
    folder?.click()
    expect(folder?.getAttribute('aria-expanded')).toBe('false')
    expect((folder?.nextElementSibling as HTMLElement).hidden).toBe(true)
  })

  it('keeps each variant with its own open file', () => {
    const body = (file: string) => [
      '<div class="ps-ide-body"><nav class="ps-ide-files"><ul class="ps-ide-tree" role="tree">',
      `<li><button type="button" class="ps-ide-file" data-file="0" aria-current="true">a.${file}</button></li>`,
      `<li><button type="button" class="ps-ide-file" data-file="1">b.${file}</button></li></ul></nav>`,
      '<div class="ps-ide-main"><div class="ps-ide-panel" data-file="0"></div><div class="ps-ide-panel" data-file="1" hidden></div></div></div>',
    ].join('')
    const root = document.createElement('div')
    root.innerHTML = [
      '<div class="ps-ide"><div class="ps-tabs ps-ide-variants"><div class="ps-tabs-list" role="tablist"></div>',
      `<div class="ps-tab-panel" data-tab="0">${body('java')}</div>`,
      `<div class="ps-tab-panel" data-tab="1" hidden>${body('cs')}</div>`,
      '</div></div>',
    ].join('')
    document.body.append(root)
    wireIdes(root, async () => true)
    const [java, cs] = Array.from(root.querySelectorAll<HTMLElement>('.ps-ide-body'))
    cs?.querySelector<HTMLButtonElement>('[data-file="1"]')?.click()
    expect(cs?.querySelector<HTMLElement>('.ps-ide-panel[data-file="1"]')?.hidden).toBe(false)
    expect(java?.querySelector<HTMLElement>('.ps-ide-panel[data-file="1"]')?.hidden).toBe(true)
    expect(java?.querySelector('[data-file="0"]')?.getAttribute('aria-current')).toBe('true')
  })

  it('copies the code of the open file, line by line', async () => {
    const root = page()
    const copy = vi.fn(async () => true)
    wireIdes(root, copy)
    root.querySelector<HTMLButtonElement>('.ps-ide-copy')?.click()
    expect(copy).toHaveBeenCalledWith('class Main {\n}')
  })
})
