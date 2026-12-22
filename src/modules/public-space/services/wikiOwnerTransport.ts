import { createStreamedChatChannel, STREAMED_CHAT_COMMANDS } from '../../../services/chat/streamedChatChannel'
import type { BackendTransport } from '../../../services/transport'
import { invokeOwnerCommand } from './publicSpaceClient'

/** What the app's editor may ask the wiki's server while the Owner edits a
 * page: the GitBook blocks of the page, its page links and the images of its
 * SVG blocks. The server checks each one against the space; the rest of the
 * editor's backend is not here and its features stay hidden (`supports`). */
const WIKI_EDITOR_COMMANDS = new Set(['markdown_blocks_resolve', 'backend_sync_page_link', 'markdown_svg_prepare'])

/** The Owner's AI chat of the wiki: its turns run in Rust behind the wiki's
 * server, which keeps the conversation and decides the context and the
 * tools. A turn names only the page the Owner has open (its `context`). */
const wikiChat = createStreamedChatChannel({
  stream: '/api/owner/assistant/stream',
  answer: '/api/owner/assistant/answer',
  cancel: '/api/owner/assistant/cancel',
  streamBody: (payload) => ({
    requestId: payload.requestId,
    message: payload.message,
    page: typeof payload.context === 'string' && payload.context ? payload.context : null,
  }),
})

/** A file of the library, by its logical path, as the site serves it. */
export function wikiFileUrl(path: string): string {
  return `/files/${path.split('/').map(encodeURIComponent).join('/')}`
}

const supports = (command: string) => WIKI_EDITOR_COMMANDS.has(command) || STREAMED_CHAT_COMMANDS.has(command)

/** Backend of the editor and the AI chat on the wiki's site, signed in as the Owner. */
export const wikiOwnerTransport: BackendTransport = {
  kind: 'published',
  platform: () => 'unknown',
  call<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
    if (STREAMED_CHAT_COMMANDS.has(command)) return wikiChat.call<T>(command, args)
    if (!WIKI_EDITOR_COMMANDS.has(command)) return Promise.reject(new Error('La wiki no ofrece esa operación.'))
    return invokeOwnerCommand<T>(command, args)
  },
  subscribe: <T,>(event: string, handler: (payload: T) => void) => Promise.resolve(wikiChat.subscribe(event, handler)),
  fileUrl: wikiFileUrl,
  supports,
}
