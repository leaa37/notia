// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { ChatImageEditModal } from './ChatImageEditModal'
import type { StoredChatAttachment } from '../../../../services/chat/chatDocumentStorage'

const image: StoredChatAttachment = { name: 'faro.png', mimeType: 'image/png', base64: 'aW1hZ2Vu', kind: 'image' }

afterEach(cleanup)

describe('ChatImageEditModal', () => {
  it('sends the prompt as a /image message', () => {
    const onSubmit = vi.fn()
    render(<ChatImageEditModal image={image} onCancel={vi.fn()} onSubmit={onSubmit} />)
    const edit = screen.getByRole('button', { name: 'Editar' }) as HTMLButtonElement
    expect(edit.disabled).toBe(true)
    fireEvent.change(screen.getByLabelText('¿Qué le cambio?'), { target: { value: '  sacale el fondo  ' } })
    fireEvent.click(edit)
    expect(onSubmit).toHaveBeenCalledWith('/image sacale el fondo')
  })

  it('sends with Ctrl+Enter and closes without an image', () => {
    const onSubmit = vi.fn()
    const { rerender } = render(<ChatImageEditModal image={image} onCancel={vi.fn()} onSubmit={onSubmit} />)
    const field = screen.getByLabelText('¿Qué le cambio?')
    fireEvent.change(field, { target: { value: '16:9 más ancho' } })
    fireEvent.keyDown(field, { key: 'Enter' })
    expect(onSubmit).not.toHaveBeenCalled()
    fireEvent.keyDown(field, { key: 'Enter', ctrlKey: true })
    expect(onSubmit).toHaveBeenCalledWith('/image 16:9 más ancho')
    rerender(<ChatImageEditModal image={null} onCancel={vi.fn()} onSubmit={onSubmit} />)
    expect(screen.queryByLabelText('¿Qué le cambio?')).toBeNull()
  })
})
