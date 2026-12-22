import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from 'react'

interface DialogFrameProps {
  title: string
  onClose: () => void
  children: ReactNode
}

function DialogFrame({ title, onClose, children }: DialogFrameProps) {
  const titleId = useId()
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [onClose])
  return (
    <div className="ps-dialog-backdrop" onMouseDown={(event) => { if (event.target === event.currentTarget) onClose() }}>
      <div className="ps-dialog" role="dialog" aria-modal="true" aria-labelledby={titleId}>
        <h2 id={titleId} className="ps-dialog-title">{title}</h2>
        {children}
      </div>
    </div>
  )
}

/** Runs `action`; while it runs the buttons wait, and its error stays in the dialog. */
function useSubmit(action: () => Promise<void>) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const submit = async (event?: FormEvent) => {
    event?.preventDefault()
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await action()
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : 'No se pudo completar la acción.')
      setBusy(false)
    }
  }
  return { busy, error, submit }
}

interface LoginDialogProps {
  /** The username the server remembers for this computer, if any. */
  rememberedUsername: string | null
  onSignIn: (username: string, password: string, remember: boolean) => Promise<void>
  onClose: () => void
}

/** Sign-in of the library's Owner, from the computer that runs Notia. The
 * password is left to the browser's password manager. */
export function LoginDialog({ rememberedUsername, onSignIn, onClose }: LoginDialogProps) {
  const [username, setUsername] = useState(rememberedUsername ?? '')
  const [password, setPassword] = useState('')
  const [remember, setRemember] = useState(Boolean(rememberedUsername))
  const { busy, error, submit } = useSubmit(() => onSignIn(username.trim(), password, remember))
  return (
    <DialogFrame title="Iniciar sesión para editar" onClose={onClose}>
      <form className="ps-dialog-form" onSubmit={(event) => void submit(event)}>
        <p className="ps-dialog-text">Solo el Owner de la biblioteca edita la wiki, y solo desde esta computadora.</p>
        <label className="ps-field">
          <span>Usuario</span>
          <input autoFocus={!rememberedUsername} name="username" autoComplete="username" value={username} onChange={(event) => setUsername(event.target.value)} maxLength={64} required />
        </label>
        <label className="ps-field">
          <span>Contraseña</span>
          <input autoFocus={Boolean(rememberedUsername)} type="password" name="password" autoComplete="current-password" value={password} onChange={(event) => setPassword(event.target.value)} maxLength={256} required />
        </label>
        <label className="ps-check">
          <input type="checkbox" checked={remember} onChange={(event) => setRemember(event.target.checked)} />
          <span>
            Recordarme en esta computadora
            <small>Guarda el usuario y mantiene la sesión abierta 30 días, aunque cierres el navegador o Notia.</small>
          </span>
        </label>
        {error ? <p className="ps-dialog-error" role="alert">{error}</p> : null}
        <div className="ps-dialog-actions">
          <button type="button" className="ps-button" onClick={onClose} disabled={busy}>Cancelar</button>
          <button type="submit" className="ps-button ps-button--primary" disabled={busy || !username.trim() || !password}>{busy ? 'Entrando…' : 'Entrar'}</button>
        </div>
      </form>
    </DialogFrame>
  )
}

interface NameDialogProps {
  title: string
  label: string
  confirmLabel: string
  /** Explains where it goes. */
  hint?: string
  /** The name it starts with (the current one, to rename). */
  initialName?: string
  /** What the confirm button says while it runs. */
  busyLabel?: string
  onSubmit: (name: string) => Promise<void>
  onClose: () => void
}

/** Asks the name of a new page, group or folder, or the new name of a page. */
export function NameDialog({ title, label, confirmLabel, hint, initialName = '', busyLabel = 'Creando…', onSubmit, onClose }: NameDialogProps) {
  const [name, setName] = useState(initialName)
  const { busy, error, submit } = useSubmit(() => onSubmit(name.trim()))
  return (
    <DialogFrame title={title} onClose={onClose}>
      <form className="ps-dialog-form" onSubmit={(event) => void submit(event)}>
        {hint ? <p className="ps-dialog-text">{hint}</p> : null}
        <label className="ps-field">
          <span>{label}</span>
          <input autoFocus onFocus={(event) => event.currentTarget.select()} value={name} onChange={(event) => setName(event.target.value)} maxLength={120} required />
        </label>
        {error ? <p className="ps-dialog-error" role="alert">{error}</p> : null}
        <div className="ps-dialog-actions">
          <button type="button" className="ps-button" onClick={onClose} disabled={busy}>Cancelar</button>
          <button type="submit" className="ps-button ps-button--primary" disabled={busy || !name.trim() || name.trim() === initialName.trim()}>{busy ? busyLabel : confirmLabel}</button>
        </div>
      </form>
    </DialogFrame>
  )
}

interface ConfirmDialogProps {
  title: string
  message: string
  confirmLabel: string
  /** What the confirm button says while it runs. */
  busyLabel?: string
  /** `danger` for what cannot be undone from the site. */
  tone?: 'danger' | 'primary'
  onConfirm: () => Promise<void>
  onClose: () => void
}

/** Asks before something that cannot be undone from the site. */
export function ConfirmDialog({ title, message, confirmLabel, busyLabel = 'Eliminando…', tone = 'danger', onConfirm, onClose }: ConfirmDialogProps) {
  const { busy, error, submit } = useSubmit(onConfirm)
  const confirmRef = useRef<HTMLButtonElement>(null)
  useEffect(() => confirmRef.current?.focus(), [])
  return (
    <DialogFrame title={title} onClose={onClose}>
      <p className="ps-dialog-text">{message}</p>
      {error ? <p className="ps-dialog-error" role="alert">{error}</p> : null}
      <div className="ps-dialog-actions">
        <button type="button" className="ps-button" onClick={onClose} disabled={busy}>Cancelar</button>
        <button ref={confirmRef} type="button" className={`ps-button ps-button--${tone}`} disabled={busy} onClick={() => void submit()}>{busy ? busyLabel : confirmLabel}</button>
      </div>
    </DialogFrame>
  )
}

interface NoteDialogProps {
  /** The reader's tag. */
  tag: string
  initialNote: string
  onSubmit: (note: string) => Promise<void>
  onClose: () => void
}

/** The Owner's note of a wiki reader, to know who they are. */
export function NoteDialog({ tag, initialNote, onSubmit, onClose }: NoteDialogProps) {
  const [note, setNote] = useState(initialNote)
  const { busy, error, submit } = useSubmit(() => onSubmit(note.trim()))
  return (
    <DialogFrame title={`Nota del lector ${tag}`} onClose={onClose}>
      <form className="ps-dialog-form" onSubmit={(event) => void submit(event)}>
        <p className="ps-dialog-text">Solo vos la ves. Sirve para recordar quién es («Ana, del curso de C») y para encontrarlo con la búsqueda. Dejala vacía para borrarla.</p>
        <label className="ps-field">
          <span>Nota</span>
          <textarea autoFocus value={note} onChange={(event) => setNote(event.target.value)} maxLength={500} rows={4} />
        </label>
        {error ? <p className="ps-dialog-error" role="alert">{error}</p> : null}
        <div className="ps-dialog-actions">
          <button type="button" className="ps-button" onClick={onClose} disabled={busy}>Cancelar</button>
          <button type="submit" className="ps-button ps-button--primary" disabled={busy || note.trim() === initialNote.trim()}>{busy ? 'Guardando…' : 'Guardar'}</button>
        </div>
      </form>
    </DialogFrame>
  )
}
