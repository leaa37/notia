import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react'
import { createPortal } from 'react-dom'
import { X } from 'lucide-react'
import { NotiaModalShell } from '../../NotiaModalShell'
import { NotiaButton } from '../../../common/NotiaButton'
import type { StoredChatAttachment } from '../../../../services/chat/chatDocumentStorage'

/**
 * The chat message that edits an image: the `/image` command with the
 * prompt, sent with the image attached. Rust reads the command and edits the
 * first attached image with the image model, without the chat agent.
 */
function imageEditCommand(prompt: string): string {
  return `/image ${prompt.trim()}`
}

interface ChatImageEditModalProps {
  image: StoredChatAttachment | null
  onCancel: () => void
  /** The chat message that asks for the edit (`/image` and the prompt). */
  onSubmit: (message: string) => void
}

/** Asks how to change an image of the chat. */
export function ChatImageEditModal({ image, onCancel, onSubmit }: ChatImageEditModalProps) {
  const [prompt, setPrompt] = useState('')
  const fieldRef = useRef<HTMLTextAreaElement | null>(null)

  useEffect(() => {
    if (!image) return
    setPrompt('')
    fieldRef.current?.focus()
  }, [image])

  if (!image) return null

  const canSubmit = prompt.trim().length > 0
  const submit = () => {
    if (canSubmit) onSubmit(imageEditCommand(prompt))
  }
  const onKeyDown = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    // Enter alone writes a new line; with Ctrl or ⌘ it sends.
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
      event.preventDefault()
      submit()
    }
  }

  const dialog = (
    <NotiaModalShell open onClose={onCancel} size="md" panelClassName="notia-confirm-dialog notia-chat-image-edit">
      <div className="notia-confirm-dialog-header">
        <h2>Editar imagen</h2>
        <NotiaButton size="icon" variant="ghost" className="notia-settings-close" title="Cerrar" onClick={onCancel}>
          <X size={16} />
        </NotiaButton>
      </div>
      <div className="notia-confirm-dialog-body notia-chat-image-edit-body">
        <img
          className="notia-chat-image-edit-preview"
          src={`data:${image.mimeType};base64,${image.base64}`}
          alt={image.name}
        />
        <label htmlFor="notia-chat-image-edit-prompt">¿Qué le cambio?</label>
        <textarea
          id="notia-chat-image-edit-prompt"
          ref={fieldRef}
          className="notia-chat-image-edit-prompt"
          rows={3}
          value={prompt}
          placeholder="Por ejemplo: sacale el fondo y poné un cielo al atardecer"
          onChange={(event) => setPrompt(event.target.value)}
          onKeyDown={onKeyDown}
        />
        <p className="notia-chat-image-edit-hint">
          Va directo al modelo de imágenes, como <code>/image</code>. Podés empezar con una proporción, por ejemplo <code>16:9</code>.
        </p>
      </div>
      <div className="notia-confirm-dialog-actions">
        <NotiaButton variant="secondary" className="notia-confirm-dialog-button" onClick={onCancel}>
          Cancelar
        </NotiaButton>
        <NotiaButton variant="primary" className="notia-confirm-dialog-button notia-confirm-dialog-button--primary" disabled={!canSubmit} onClick={submit}>
          Editar
        </NotiaButton>
      </div>
    </NotiaModalShell>
  )

  const appShell = document.querySelector('.notia-app-shell')
  return appShell ? createPortal(dialog, appShell) : dialog
}
