import { createStreamedChatChannel, STREAMED_CHAT_COMMANDS, type StreamedChatChannel } from '../../../services/chat/streamedChatChannel'

/*
 * The chat of a published Task Manager. The page runs the same chat client
 * as the app (`startChatTurn`), and its three commands go to the
 * publication server: `/ai/stream` runs the turn in Rust and streams, line
 * by line, the events the app's window would receive; `/ai/answer` and
 * `/ai/cancel` answer or stop it. The server decides the user, the boards
 * and the tools; nothing is saved, so each turn sends the conversation.
 */

export const PUBLISHED_CHAT_COMMANDS = STREAMED_CHAT_COMMANDS

export type PublishedChatChannel = StreamedChatChannel

export function createPublishedChatChannel(
  publicationPath: string,
  fetchImpl: typeof fetch = (input, init) => fetch(input, init),
): PublishedChatChannel {
  return createStreamedChatChannel({
    stream: `${publicationPath}/ai/stream`,
    answer: `${publicationPath}/ai/answer`,
    cancel: `${publicationPath}/ai/cancel`,
    streamBody: (payload) => {
      const messages = Array.isArray(payload.chat?.messages) ? payload.chat.messages : []
      return {
        requestId: payload.requestId,
        message: payload.message,
        previousMessages: messages.map((message: { role?: unknown; content?: unknown }) => ({ role: message.role, content: message.content })),
      }
    },
  }, fetchImpl)
}
