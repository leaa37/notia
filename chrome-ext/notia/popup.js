// Popup: shows whether Notia is recording and whether a Teams call is being
// followed, and where Notia runs (this computer or another one of the same
// local network). There is no sign-in.

const $ = (id) => document.getElementById(id)

const SOURCES = {
  captions: 'Hablantes por los subtítulos de Teams.',
  tiles: 'Hablantes por el contorno de los participantes. Activá los subtítulos para nombres exactos.',
}

let editing = false
// The address panel opens by itself only the first time Notia is not reachable.
let opened = false

function setState(state, text) {
  $('state').dataset.state = state
  $('state').textContent = text
}

function showError(message) {
  $('error').textContent = message || ''
  $('error').hidden = !message
}

function problemOf({ host, port, unreachable, needsPermission, error }) {
  if (needsPermission) return `Chrome todavía no permite a NotIA conectarse con ${host}. Tocá «Guardar» para permitirlo.`
  if (unreachable) return `No se pudo conectar con Notia en ${host}:${port}. Revisá que esté abierto en modo Host en esa computadora y que estén en la misma red.`
  return error || ''
}

function show(status) {
  const { connected, library, recording, call, host, port } = status
  $('where-label').textContent = host ? `${host}:${port}` : ''
  if (!editing) {
    $('host').value = host || ''
    $('port').value = port || ''
  }
  $('connected').hidden = !connected
  $('library').textContent = connected && library ? `Biblioteca: ${library}` : 'Hablantes de Teams en Meeting'
  if (!connected) {
    setState('offline', status.needsPermission ? 'Sin permiso' : 'Sin conexión')
    showError(problemOf(status))
    if (!opened) $('where').open = true
    opened = true
    return
  }
  showError('')
  const isRecording = Boolean(recording?.recording)
  setState(isRecording ? 'on' : 'idle', isRecording ? 'Marcando' : 'Conectado')
  $('recording-dot').dataset.on = String(isRecording)
  $('recording').textContent = isRecording ? `Grabando: ${recording.title}` : 'Sin grabación en curso'
  $('recording-hint').textContent = isRecording
    ? 'Cada vez que alguien habla queda marcado con su nombre.'
    : 'Empezá a grabar en Meeting para que se marquen los hablantes.'
  $('call-dot').dataset.on = String(Boolean(call))
  $('call').textContent = call ? (call.speaker ? `En llamada · habla ${call.speaker}` : 'En llamada de Teams') : 'Sin llamada de Teams'
  $('call-hint').textContent = call
    ? SOURCES[call.source] || 'Todavía no se detectó a nadie hablando.'
    : 'Abrí la reunión en Teams para la web, en Chrome.'
}

async function refresh() {
  const result = await chrome.runtime.sendMessage({ type: 'status' })
  show(result?.data || {})
}

$('host').addEventListener('input', () => { editing = true })
$('port').addEventListener('input', () => { editing = true })

$('address').addEventListener('submit', async (event) => {
  event.preventDefault()
  const parsed = parseAddress($('host').value, $('port').value)
  if (parsed.error) {
    showError(parsed.error)
    return
  }
  $('submit').disabled = true
  try {
    // Asked within the click: Chrome only shows its prompt then.
    const allowed = await chrome.permissions.request({ origins: [originPattern(parsed.host)] })
    if (!allowed) {
      showError(`Sin el permiso de Chrome, NotIA no puede conectarse con ${parsed.host}.`)
      return
    }
    const result = await chrome.runtime.sendMessage({ type: 'configure', ...parsed })
    if (result?.error) {
      showError(result.error)
      return
    }
    editing = false
    await refresh()
  } finally {
    $('submit').disabled = false
  }
})

void refresh()
setInterval(() => void refresh(), 3000)
