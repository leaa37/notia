// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { PublicSpaceApp } from './PublicSpaceApp'

vi.mock('../services/articleEnhancer', () => ({ enhanceArticle: vi.fn(async () => {}) }))
// The app's editor is heavy; the site only needs to know it opened.
vi.mock('../editor/OwnerPageEditor', () => ({
  default: ({ path, onPendingChange }: { path: string; onPendingChange: (pending: boolean) => void }) => (
    <>
      <div data-testid="owner-editor">{path}</div>
      <button type="button" onClick={() => onPendingChange(true)}>Escribir</button>
    </>
  ),
}))

// The AI chat runs the app's chat; the site only places it and hears it.
vi.mock('../editor/WikiAssistantChat', () => ({
  default: ({ openPage, onDataChanged, onClose }: { openPage: string | null; onDataChanged: () => void; onClose: () => void }) => (
    <>
      <div data-testid="wiki-chat">{openPage}</div>
      <button type="button" onClick={onDataChanged}>La IA cambió la wiki</button>
      <button type="button" onClick={onClose}>Cerrar chat</button>
    </>
  ),
}))

const OWNER_SPACE = {
  name: 'Curso',
  home: '/Curso/Indice',
  pageCount: 2,
  roots: ['Curso'],
  groups: [
    {
      title: null,
      folder: null,
      entries: [
        { url: '/Curso/Indice', title: 'Índice', children: [], draft: false },
        { url: '/Curso/Borrador', title: 'Borrador', children: [], draft: true },
      ],
    },
  ],
}

/** The Owner's index with paths: two loose pages and a group. */
const MOVABLE_SPACE = {
  ...OWNER_SPACE,
  groups: [
    {
      title: null,
      folder: null,
      entries: [
        { url: '/Curso/Indice', title: 'Índice', children: [], draft: false, path: 'Curso/Indice.md' },
        { url: '/Curso/Borrador', title: 'Borrador', children: [], draft: true, path: 'Curso/Borrador.md' },
      ],
    },
    { title: 'Guías', folder: 'Curso/Guias', entries: [{ url: '/Curso/Guias/Uno', title: 'Uno', children: [], draft: false, path: 'Curso/Guias/Uno.md' }] },
  ],
}

/** The movable index with a second group, to order the groups. */
const TWO_GROUPS_SPACE = {
  ...MOVABLE_SPACE,
  groups: [
    ...MOVABLE_SPACE.groups,
    { title: 'Temas', folder: 'Curso/Temas', entries: [{ url: '/Curso/Temas/Dos', title: 'Dos', children: [], draft: false, path: 'Curso/Temas/Dos.md' }] },
  ],
}

const METRICS = {
  visitors: 2,
  visits: 5,
  pageCount: 4,
  averageCoverage: 63,
  places: [
    { country: 'AR', region: 'Mendoza', visitors: 1, visits: 4 },
    { country: null, region: null, visitors: 1, visits: 1 },
  ],
  devices: {
    kinds: [{ label: 'Teléfono', visitors: 1, visits: 4 }, { label: 'Computadora', visitors: 1, visits: 1 }],
    systems: [{ label: 'Android', visitors: 1, visits: 4 }, { label: 'Windows', visitors: 1, visits: 1 }],
    browsers: [{ label: 'Chrome', visitors: 2, visits: 5 }],
  },
  readers: [
    { id: 'a1b2c3d4e5f60718', tag: 'a1b2c3d4', note: 'Ana, del curso', country: 'AR', region: 'Mendoza', device: 'Teléfono', system: 'Android', browser: 'Chrome', visits: 4, firstSeen: 0, lastSeen: 1_700_000_000_000, pagesRead: 3, coverage: 75 },
    { id: 'ffeeddccbbaa0099', tag: 'ffeeddcc', note: null, country: null, region: null, device: 'Computadora', system: 'Windows', browser: 'Chrome', visits: 1, firstSeen: 0, lastSeen: 1_600_000_000_000, pagesRead: 2, coverage: 50 },
  ],
  matching: 2,
}

function page(url: string, title: string, extra: Record<string, unknown> = {}) {
  return { url, title, description: null, html: `<p>Texto de ${title}</p>`, outline: [], trail: [], previous: null, next: null, modifiedAt: null, ...extra }
}

function respond(body: unknown, status = 200) {
  return Promise.resolve(new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }))
}

interface Call { path: string; body: unknown }

/** A site whose `/api/owner/session` answers `session`; records the POSTs. */
function serveSite(session: { available: boolean; owner: boolean; username?: string | null }, space: unknown = OWNER_SPACE, answers: Record<string, Array<() => Promise<Response>>> = {}) {
  const posts: Call[] = []
  vi.stubGlobal('fetch', vi.fn((input: string, init?: RequestInit) => {
    const url = new URL(input, 'http://space')
    if (init?.method === 'POST') {
      posts.push({ path: url.pathname, body: JSON.parse(String(init.body)) })
      const answer = answers[url.pathname]?.shift()
      if (answer) return answer()
      if (url.pathname === '/api/owner/create') return respond({ url: '/Curso/Siguiente', path: 'Curso/Siguiente.md' })
      if (url.pathname === '/api/owner/login') return respond({ error: 'Usuario o contraseña incorrectos.' }, 401)
      return respond({})
    }
    if (url.pathname === '/api/owner/session') return respond(session)
    if (url.pathname === '/api/owner/metrics') {
      const query = url.searchParams.get('q') ?? ''
      return respond({ ...METRICS, readers: METRICS.readers.filter((reader) => reader.tag.startsWith(query) || reader.note?.includes(query)) })
    }
    if (url.pathname === '/api/space') return respond(space)
    if (url.pathname === '/api/page') {
      const path = url.searchParams.get('path')
      if (path === '/Curso/Indice') return respond(page('/Curso/Indice', 'Índice', session.owner ? { path: 'Curso/Indice.md', draft: false, folder: 'Curso', pending: false } : {}))
      if (path === '/Curso/Borrador' && session.owner) return respond(page('/Curso/Borrador', 'Borrador', { path: 'Curso/Borrador.md', draft: true, folder: 'Curso' }))
      if (path === '/Curso/Siguiente' && session.owner) return respond(page('/Curso/Siguiente', 'Siguiente', { path: 'Curso/Siguiente.md', draft: true, folder: 'Curso' }))
      return respond({ error: 'Esa página no está publicada.' }, 404)
    }
    return respond({}, 404)
  }))
  return posts
}

describe('PublicSpaceApp for the Owner', () => {
  afterEach(() => {
    cleanup()
    vi.unstubAllGlobals()
    window.history.replaceState(null, '', '/')
  })

  it('offers no sign-in to a reader on another device', async () => {
    serveSite({ available: false, owner: false }, { ...OWNER_SPACE, roots: undefined, groups: [{ title: null, entries: [{ url: '/Curso/Indice', title: 'Índice', children: [] }] }] })
    render(<PublicSpaceApp />)
    expect(await screen.findByRole('heading', { level: 1, name: 'Índice' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Iniciar sesión' })).toBeNull()
    expect(screen.queryByRole('toolbar', { name: 'Edición de la página' })).toBeNull()
    expect(screen.queryByRole('button', { name: /^Mover / })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Abrir el chat de IA' })).toBeNull()
  })

  it('opens the AI chat at the right for the Owner, for the whole wiki, and reads the site again after a change', async () => {
    serveSite({ available: true, owner: true })
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    const toggle = screen.getByRole('button', { name: 'Abrir el chat de IA' })
    fireEvent.click(toggle)
    expect((await screen.findByTestId('wiki-chat')).textContent).toBe('Curso/Indice.md')
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    const panel = screen.getByRole('complementary', { name: 'Chat de IA de la wiki' })
    const reads = () => (fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.filter(([input]) => String(input) === '/api/space').length
    const before = reads()
    fireEvent.click(screen.getByRole('button', { name: 'La IA cambió la wiki' }))
    await waitFor(() => expect(reads()).toBeGreaterThan(before))
    // Closed, it keeps its conversation and its turn: it only hides.
    fireEvent.click(screen.getByRole('button', { name: 'Cerrar chat' }))
    expect(panel.hidden).toBe(true)
    expect(screen.getByRole('button', { name: 'Abrir el chat de IA' }).getAttribute('aria-expanded')).toBe('false')
  })

  it('moves a page past its neighbour with the arrows of its grip', async () => {
    const posts = serveSite({ available: true, owner: true }, MOVABLE_SPACE)
    window.history.replaceState(null, '', '/Curso/Borrador')
    render(<PublicSpaceApp />)
    const grip = await screen.findByRole('button', { name: 'Mover Índice' })
    // The first page has nothing above it.
    fireEvent.keyDown(grip, { key: 'ArrowUp' })
    await act(async () => { fireEvent.keyDown(grip, { key: 'ArrowDown' }) })
    expect(posts).toEqual([{ path: '/api/owner/move', body: { path: 'Curso/Indice.md', placement: 'after', page: 'Curso/Borrador.md' } }])
    expect((await screen.findByText(/Página movida/)).textContent).toContain('la página siguiente y la anterior se actualizaron')
  })

  it('offers the grips only while editing, not in «Vista previa»', async () => {
    serveSite({ available: true, owner: true }, MOVABLE_SPACE)
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    const bar = screen.getByRole('toolbar', { name: 'Edición de la página' })
    expect(screen.getByRole('button', { name: 'Mover Índice' })).toBeTruthy()

    fireEvent.click(within(bar).getByRole('button', { name: 'Vista previa' }))
    await waitFor(() => expect(screen.queryByRole('button', { name: /^Mover / })).toBeNull())
    const index = screen.getByRole('navigation', { name: 'Índice' })
    expect(index.querySelector('[data-drop-page], [data-drop-folder]')).toBeNull()
    // Adding pages from the index stays available.
    expect(within(index).getByRole('button', { name: 'Nueva página' })).toBeTruthy()

    fireEvent.click(within(bar).getByRole('button', { name: 'Editar' }))
    expect(await screen.findByRole('button', { name: 'Mover Índice' })).toBeTruthy()
  })

  it('deletes a page from its right-click menu, only while editing', async () => {
    const posts = serveSite({ available: true, owner: true }, MOVABLE_SPACE, {
      '/api/owner/delete': [() => respond({ ok: true, url: '/Curso/Indice' })],
    })
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    const index = screen.getByRole('navigation', { name: 'Índice' })
    const borrador = within(index).getByRole('link', { name: 'Borrador' })

    // Escape closes the menu and gives the focus back.
    borrador.focus()
    expect(fireEvent.contextMenu(borrador, { clientX: 40, clientY: 60 })).toBe(false)
    const menu = screen.getByRole('menu', { name: 'Borrador' })
    expect(document.activeElement).toBe(within(menu).getByRole('menuitem', { name: 'Cambiar nombre' }))
    fireEvent.keyDown(document.activeElement as Element, { key: 'ArrowDown' })
    expect(document.activeElement).toBe(within(menu).getByRole('menuitem', { name: 'Eliminar página' }))
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(screen.queryByRole('menu', { name: 'Borrador' })).toBeNull()
    expect(document.activeElement).toBe(borrador)

    fireEvent.contextMenu(borrador, { clientX: 40, clientY: 60 })
    fireEvent.click(screen.getByRole('menuitem', { name: 'Eliminar página' }))
    const dialog = screen.getByRole('dialog', { name: 'Eliminar la página' })
    expect(dialog.textContent).toContain('«Borrador» se elimina de la biblioteca')
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Eliminar' })) })
    expect(posts.filter((post) => post.path.startsWith('/api/owner/delete'))).toEqual([{ path: '/api/owner/delete', body: { path: 'Curso/Borrador.md' } }])
    // Another page went: the open one stays.
    expect(window.location.pathname).toBe('/Curso/Indice')
    expect((await screen.findByText(/Página eliminada/)).textContent).toContain('la anterior y la siguiente quedaron unidas')

    // In «Vista previa» the browser keeps its own menu.
    fireEvent.click(within(screen.getByRole('toolbar', { name: 'Edición de la página' })).getByRole('button', { name: 'Vista previa' }))
    await waitFor(() => expect(index.querySelector('[data-entry-kind]')).toBeNull())
    expect(fireEvent.contextMenu(within(index).getByRole('link', { name: 'Índice' }))).toBe(true)
    expect(screen.queryByRole('menu')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Agregar en Guías' }))
    expect(screen.queryByRole('menuitem', { name: 'Eliminar carpeta' })).toBeNull()
  })

  it('renames a page from its right-click menu or from the bar of the open page', async () => {
    const posts = serveSite({ available: true, owner: true }, MOVABLE_SPACE, {
      '/api/owner/rename': [
        () => respond({ path: 'Curso/Borrador.md', url: '/Curso/Borrador' }),
        () => respond({ error: 'Ya hay una página con ese nombre en esa carpeta.' }, 409),
        () => respond({ path: 'Curso/Siguiente.md', url: '/Curso/Siguiente' }),
      ],
    })
    window.history.replaceState(null, '', '/Curso/Borrador')
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    const index = screen.getByRole('navigation', { name: 'Índice' })

    // The menu of another page: the name starts filled in, and an unchanged one is not sent.
    fireEvent.contextMenu(within(index).getByRole('link', { name: 'Índice' }), { clientX: 40, clientY: 60 })
    fireEvent.click(screen.getByRole('menuitem', { name: 'Cambiar nombre' }))
    let dialog = screen.getByRole('dialog', { name: 'Cambiar nombre' })
    const field = within(dialog).getByRole('textbox', { name: 'Nombre de la página' }) as HTMLInputElement
    expect(field.value).toBe('Índice')
    expect((within(dialog).getByRole('button', { name: 'Cambiar nombre' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(within(dialog).getByRole('button', { name: 'Cancelar' }))

    // From the bar of the open page: an error stays in the dialog.
    const bar = screen.getByRole('toolbar', { name: 'Edición de la página' })
    fireEvent.click(within(bar).getByRole('button', { name: 'Cambiar nombre' }))
    dialog = screen.getByRole('dialog', { name: 'Cambiar nombre' })
    fireEvent.change(within(dialog).getByRole('textbox'), { target: { value: 'Borrador final' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Cambiar nombre' })) })
    expect(posts.filter((post) => post.path === '/api/owner/rename')).toEqual([{ path: '/api/owner/rename', body: { path: 'Curso/Borrador.md', title: 'Borrador final' } }])
    expect(screen.queryByRole('dialog', { name: 'Cambiar nombre' })).toBeNull()
    expect(window.location.pathname).toBe('/Curso/Borrador')

    fireEvent.click(within(bar).getByRole('button', { name: 'Cambiar nombre' }))
    dialog = screen.getByRole('dialog', { name: 'Cambiar nombre' })
    fireEvent.change(within(dialog).getByRole('textbox'), { target: { value: 'Índice' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Cambiar nombre' })) })
    expect(within(dialog).getByRole('alert').textContent).toContain('Ya hay una página con ese nombre')

    // A new file name: the open page follows its new address.
    fireEvent.change(within(dialog).getByRole('textbox'), { target: { value: 'Siguiente' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Cambiar nombre' })) })
    await waitFor(() => expect(window.location.pathname).toBe('/Curso/Siguiente'))
    expect((await screen.findByText(/Nombre cambiado/)).textContent).toContain('la dirección de la página')
  })

  it('deletes a folder with all it holds from its visible menu or a right click', async () => {
    const posts = serveSite({ available: true, owner: true }, MOVABLE_SPACE, {
      '/api/owner/delete-folder': [() => respond({ ok: true, pages: 1, url: '/Curso/Indice' })],
    })
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    // The group's heading takes the right click too.
    const head = screen.getByRole('heading', { level: 2, name: 'Guías' })
    fireEvent.contextMenu(head, { clientX: 40, clientY: 60 })
    expect(screen.getByRole('menuitem', { name: 'Eliminar carpeta' })).toBeTruthy()
    fireEvent.pointerDown(document.body)
    expect(screen.queryByRole('menu', { name: 'Guías' })).toBeNull()

    // Without a right click: the folder's «+».
    fireEvent.click(screen.getByRole('button', { name: 'Agregar o eliminar en Guías' }))
    fireEvent.click(screen.getByRole('menuitem', { name: 'Eliminar carpeta' }))
    const dialog = screen.getByRole('dialog', { name: 'Eliminar la carpeta' })
    expect(dialog.textContent).toContain('con todo lo que tiene: sus páginas, sus subcarpetas y sus archivos')
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Eliminar carpeta' })) })
    expect(posts.filter((post) => post.path.startsWith('/api/owner/delete'))).toEqual([{ path: '/api/owner/delete-folder', body: { folder: 'Curso/Guias' } }])
    expect((await screen.findByText(/Carpeta eliminada/)).textContent).toBe('Carpeta eliminada con 1 página: la anterior y la siguiente quedaron unidas.')
  })

  it('goes to the page Rust names after deleting the open one', async () => {
    serveSite({ available: true, owner: true }, MOVABLE_SPACE, {
      '/api/owner/delete': [() => respond({ ok: true, url: '/Curso/Indice' })],
    })
    window.history.replaceState(null, '', '/Curso/Borrador')
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    fireEvent.click(within(screen.getByRole('toolbar', { name: 'Edición de la página' })).getByRole('button', { name: 'Eliminar' }))
    const dialog = screen.getByRole('dialog', { name: 'Eliminar la página' })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Eliminar' })) })
    await waitFor(() => expect(window.location.pathname).toBe('/Curso/Indice'))
  })

  it('drops a dragged page into a group and follows the open page to its new address', async () => {
    const posts = serveSite({ available: true, owner: true }, MOVABLE_SPACE, {
      '/api/owner/move': [() => respond({ path: 'Curso/Guias/Indice.md', url: '/Curso/Guias/Indice' })],
    })
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    // The Owner opens the page in the editor.
    expect((await screen.findByTestId('owner-editor')).textContent).toBe('Curso/Indice.md')
    const grip = screen.getByRole('button', { name: 'Mover Índice' })
    const group = screen.getByRole('heading', { level: 2, name: 'Guías' }).parentElement as HTMLElement
    vi.spyOn(document, 'elementFromPoint').mockReturnValue(group)
    fireEvent.pointerDown(grip, { button: 0, pointerId: 1, clientX: 10, clientY: 10 })
    fireEvent.pointerMove(grip, { pointerId: 1, clientX: 10, clientY: 60 })
    expect(group.dataset.drop).toBe('inside')
    await act(async () => { fireEvent.pointerUp(grip, { pointerId: 1, clientX: 10, clientY: 60 }) })
    expect(group.dataset.drop).toBeUndefined()
    expect(posts).toEqual([{ path: '/api/owner/move', body: { path: 'Curso/Indice.md', placement: 'inside', folder: 'Curso/Guias' } }])
    expect(window.location.pathname).toBe('/Curso/Guias/Indice')
  })

  it('drags a group before another one, and Rust orders the index', async () => {
    const posts = serveSite({ available: true, owner: true }, TWO_GROUPS_SPACE)
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    const grip = await screen.findByRole('button', { name: 'Mover la carpeta Temas' })
    const guides = screen.getByRole('heading', { level: 2, name: 'Guías' }).parentElement as HTMLElement
    vi.spyOn(document, 'elementFromPoint').mockReturnValue(guides)
    fireEvent.pointerDown(grip, { button: 0, pointerId: 1, clientX: 10, clientY: 90 })
    fireEvent.pointerMove(grip, { pointerId: 1, clientX: 10, clientY: 40 })
    // A folder goes next to the row, never inside it.
    expect(guides.dataset.drop).toBe('before')
    await act(async () => { fireEvent.pointerUp(grip, { pointerId: 1, clientX: 10, clientY: 40 }) })
    expect(guides.dataset.drop).toBeUndefined()
    expect(posts).toEqual([{ path: '/api/owner/move-folder', body: { folder: 'Curso/Temas', placement: 'before', target: 'Curso/Guias' } }])
    expect((await screen.findByText(/Carpeta movida/)).textContent).toContain('el orden de lectura se actualizó')
  })

  it('moves a group past its neighbour with the arrows of its grip', async () => {
    const posts = serveSite({ available: true, owner: true }, TWO_GROUPS_SPACE)
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    const first = await screen.findByRole('button', { name: 'Mover la carpeta Guías' })
    // Above the first group there are only the loose pages, which stay first.
    fireEvent.keyDown(first, { key: 'ArrowUp' })
    await act(async () => { fireEvent.keyDown(first, { key: 'ArrowDown' }) })
    expect(posts).toEqual([{ path: '/api/owner/move-folder', body: { folder: 'Curso/Guias', placement: 'after', target: 'Curso/Temas' } }])
  })

  it('tags the pages and the groups that wait for Merge or to be published', async () => {
    const space = {
      ...MOVABLE_SPACE,
      groups: [
        { ...MOVABLE_SPACE.groups[0], merge: true, unpublished: true, entries: [
          { ...MOVABLE_SPACE.groups[0].entries[0], merge: true, unpublished: false },
          { ...MOVABLE_SPACE.groups[0].entries[1], merge: false, unpublished: true },
        ] },
        { ...MOVABLE_SPACE.groups[1], merge: false, unpublished: false },
      ],
    }
    serveSite({ available: true, owner: true }, space)
    window.history.replaceState(null, '', '/Curso/Indice')
    render(<PublicSpaceApp />)
    const index = await screen.findByRole('navigation', { name: 'Índice' })
    const row = (name: string) => within(index).getByRole('link', { name }).closest('.ps-nav-row') as HTMLElement
    expect(within(row('Índice')).getByText('Merge').getAttribute('title')).toBe('Tiene cambios esperando Merge')
    expect(within(row('Índice')).queryByText('Sin publicar')).toBeNull()
    expect(within(row('Borrador')).getByText('Sin publicar')).toBeTruthy()
    // A group with nothing waiting has no tags.
    const guides = screen.getByRole('heading', { level: 2, name: 'Guías' }).parentElement as HTMLElement
    expect(guides.querySelector('.ps-nav-tag')).toBeNull()
  })

  it('opens the readers\' metrics in a page of their own from the button beside «Cerrar sesión»', async () => {
    window.history.replaceState(null, '', '/')
    serveSite({ available: true, owner: true })
    render(<PublicSpaceApp />)
    const button = await screen.findByRole('button', { name: 'Métricas de lectores' })
    await act(async () => { fireEvent.click(button) })
    expect(window.location.pathname).toBe('/.notia/metricas')
    expect(await screen.findByRole('heading', { level: 1, name: 'Métricas de lectores' })).toBeTruthy()
    expect(screen.queryByRole('dialog')).toBeNull()
    await screen.findByText('Lectores únicos', { selector: 'dt' })
    const tile = (label: string) => screen.getByText(label, { selector: 'dt' }).nextElementSibling?.textContent
    expect(tile('Lectores únicos')).toBe('2')
    expect(tile('Leído en promedio')).toBe('63 %')
    expect(within(screen.getByRole('table', { name: 'Lugar de origen' })).getByText('Sin datos')).toBeTruthy()
    expect(within(screen.getByRole('table', { name: 'Tipo' })).getByText('Teléfono')).toBeTruthy()
    expect(within(screen.getByRole('table', { name: 'Navegador' })).getByText('Chrome')).toBeTruthy()
    const readers = screen.getByRole('table', { name: 'Lectores' })
    expect(within(readers).getAllByRole('row')[1].textContent).toContain('Teléfono · Android · Chrome')
    expect(within(readers).getAllByRole('row')[1].textContent).toContain('75 % (3 de 4)')
  })

  it('finds a reader by tag and writes a note in Rust', async () => {
    window.history.replaceState(null, '', '/.notia/metricas')
    const posts = serveSite({ available: true, owner: true })
    render(<PublicSpaceApp />)
    const search = await screen.findByRole('searchbox', { name: 'Buscar por código o nota' })
    fireEvent.change(search, { target: { value: 'ffee' } })
    await waitFor(() => expect(within(screen.getByRole('table', { name: 'Lectores' })).getAllByRole('row')).toHaveLength(2))
    expect(vi.mocked(fetch).mock.calls.some(([input]) => String(input).endsWith('/api/owner/metrics?q=ffee'))).toBe(true)
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Agregar una nota del lector ffeeddcc' })) })
    const dialog = screen.getByRole('dialog', { name: 'Nota del lector ffeeddcc' })
    fireEvent.change(within(dialog).getByRole('textbox', { name: 'Nota' }), { target: { value: '  Luis  ' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Guardar' })) })
    expect(posts).toContainEqual({ path: '/api/owner/metrics/note', body: { id: 'ffeeddccbbaa0099', note: 'Luis' } })
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  })

  it('offers no metrics to a reader', async () => {
    serveSite({ available: false, owner: false })
    render(<PublicSpaceApp />)
    await screen.findByRole('heading', { level: 1, name: 'Índice' })
    expect(screen.queryByRole('button', { name: 'Métricas de lectores' })).toBeNull()
    cleanup()
    window.history.replaceState(null, '', '/.notia/metricas')
    render(<PublicSpaceApp />)
    expect(await screen.findByText(/Solo el Owner ve las métricas/)).toBeTruthy()
    window.history.replaceState(null, '', '/')
  })

  it('signs in from this computer and shows the server error', async () => {
    const posts = serveSite({ available: true, owner: false })
    render(<PublicSpaceApp />)
    fireEvent.click(await screen.findByRole('button', { name: 'Iniciar sesión' }))
    const dialog = screen.getByRole('dialog', { name: 'Iniciar sesión para editar' })
    fireEvent.change(within(dialog).getByLabelText('Usuario'), { target: { value: ' owner ' } })
    fireEvent.change(within(dialog).getByLabelText('Contraseña'), { target: { value: 'secreta' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Entrar' })) })
    expect(posts).toEqual([{ path: '/api/owner/login', body: { username: 'owner', password: 'secreta', remember: false } }])
    expect((await within(dialog).findByRole('alert')).textContent).toBe('Usuario o contraseña incorrectos.')
  })

  it('fills the remembered username and asks to keep remembering it', async () => {
    const posts = serveSite({ available: true, owner: false, username: 'gabriel' })
    render(<PublicSpaceApp />)
    fireEvent.click(await screen.findByRole('button', { name: 'Iniciar sesión' }))
    const dialog = screen.getByRole('dialog', { name: 'Iniciar sesión para editar' })
    expect((within(dialog).getByLabelText('Usuario') as HTMLInputElement).value).toBe('gabriel')
    const remember = within(dialog).getByRole('checkbox', { name: /Recordarme en esta computadora/ }) as HTMLInputElement
    expect(remember.checked).toBe(true)
    fireEvent.change(within(dialog).getByLabelText('Contraseña'), { target: { value: 'secreta' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Entrar' })) })
    expect(posts).toEqual([{ path: '/api/owner/login', body: { username: 'gabriel', password: 'secreta', remember: true } }])
  })

  it('edits a draft, marks it and adds the next page after it', async () => {
    window.history.replaceState(null, '', '/Curso/Borrador')
    const posts = serveSite({ available: true, owner: true })
    render(<PublicSpaceApp />)
    expect((await screen.findByTestId('owner-editor')).textContent).toBe('Curso/Borrador.md')
    const bar = screen.getByRole('toolbar', { name: 'Edición de la página' })
    expect(within(bar).getByText('Sin publicar')).toBeTruthy()
    expect(within(bar).getByRole('button', { name: 'Publicar' })).toBeTruthy()
    expect(screen.getByText('Owner')).toBeTruthy()
    // The draft stands out in the index.
    const index = screen.getByRole('navigation', { name: 'Índice' })
    expect(within(index).getByRole('link', { name: 'Borrador' }).className).toContain('ps-nav-link--draft')
    expect(within(index).getByRole('link', { name: 'Índice' }).className).not.toContain('ps-nav-link--draft')

    // The preview shows the article with the draft's title marked.
    fireEvent.click(within(bar).getByRole('button', { name: 'Vista previa' }))
    expect((await screen.findByRole('heading', { level: 1, name: 'Borrador' })).className).toContain('ps-article-title--draft')
    fireEvent.click(within(bar).getByRole('button', { name: 'Editar' }))

    await act(async () => { fireEvent.click(within(bar).getByRole('button', { name: '+ Página siguiente' })) })
    const dialog = screen.getByRole('dialog', { name: 'Nueva página siguiente' })
    fireEvent.change(within(dialog).getByLabelText('Título'), { target: { value: 'Siguiente' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Crear página' })) })
    expect(posts).toContainEqual({ path: '/api/owner/create', body: { kind: 'page', folder: 'Curso', title: 'Siguiente', after: 'Curso/Borrador.md' } })
    expect(window.location.pathname).toBe('/Curso/Siguiente')
    expect((await screen.findByTestId('owner-editor')).textContent).toBe('Curso/Siguiente.md')
  })

  it('creates a group from the index', async () => {
    const posts = serveSite({ available: true, owner: true })
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Nuevo grupo' })) })
    const dialog = screen.getByRole('dialog', { name: 'Nuevo grupo' })
    fireEvent.change(within(dialog).getByLabelText('Nombre del grupo'), { target: { value: 'Anexos' } })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Crear grupo' })) })
    expect(posts).toContainEqual({ path: '/api/owner/create', body: { kind: 'group', folder: 'Curso', title: 'Anexos' } })
  })

  it('warns of the changes of a published page and merges them, asking when Notia changed it', async () => {
    const merged = { path: 'Curso/Indice.md', content: '', revision: 'r2', pending: false, published: true, warning: null }
    const posts = serveSite({ available: true, owner: true }, OWNER_SPACE, {
      '/api/owner/merge': [
        () => respond({ error: 'La página cambió en Notia después de que empezaste a editarla en la wiki.' }, 409),
        () => respond(merged),
      ],
    })
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    expect(screen.queryByRole('button', { name: 'Merge' })).toBeNull()

    // Typing in a published page: the warning and Merge appear.
    fireEvent.click(screen.getByRole('button', { name: 'Escribir' }))
    expect(screen.getByText(/Los lectores siguen viendo la versión publicada/)).toBeTruthy()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Merge' })) })
    expect(posts).toContainEqual({ path: '/api/owner/merge', body: { path: 'Curso/Indice.md', force: false } })

    const dialog = screen.getByRole('dialog', { name: 'La página cambió en Notia' })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Reemplazar y publicar' })) })
    expect(posts).toContainEqual({ path: '/api/owner/merge', body: { path: 'Curso/Indice.md', force: true } })
    expect(screen.queryByRole('dialog')).toBeNull()
    expect(screen.getByText('Cambios publicados: los lectores ya ven esta versión.')).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'Merge' })).toBeNull()
  })

  it('opens a page with saved changes still pending and discards them', async () => {
    const restored = { path: 'Curso/Indice.md', content: '', revision: 'r1', pending: false, published: true }
    const posts = serveSite({ available: true, owner: true }, OWNER_SPACE, { '/api/owner/discard': [() => respond(restored)] })
    const base = vi.mocked(fetch).getMockImplementation() as (input: string, init?: RequestInit) => Promise<Response>
    vi.mocked(fetch).mockImplementation((input: string | URL | Request, init?: RequestInit) => {
      const url = new URL(String(input), 'http://space')
      if (url.pathname === '/api/page' && url.searchParams.get('path') === '/Curso/Indice') {
        return respond(page('/Curso/Indice', 'Índice', { path: 'Curso/Indice.md', draft: false, folder: 'Curso', pending: true }))
      }
      return base(String(input), init)
    })
    render(<PublicSpaceApp />)
    await screen.findByTestId('owner-editor')
    expect(await screen.findByRole('button', { name: 'Merge' })).toBeTruthy()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Descartar cambios' })) })
    const dialog = screen.getByRole('dialog', { name: 'Descartar los cambios' })
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Descartar' })) })
    expect(posts).toContainEqual({ path: '/api/owner/discard', body: { path: 'Curso/Indice.md' } })
    expect(screen.queryByRole('button', { name: 'Merge' })).toBeNull()
  })
})
