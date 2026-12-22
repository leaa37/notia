// Popup: shows whether ColdPass is ready and where Notia runs (this computer
// or another one of the same local network). There is no sign-in: the vault
// is open while the Owner is signed in to Notia on that computer.

const $ = (id) => document.getElementById(id)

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
  if (needsPermission) return `Chrome todavía no permite a ColdPass conectarse con ${host}. Tocá «Guardar» para permitirlo.`
  if (unreachable) return `No se pudo conectar con Notia en ${host}:${port}. Revisá que esté abierto en modo Host en esa computadora y que estén en la misma red.`
  return error || 'No se pudo conectar con Notia.'
}

function show(status) {
  const { connected, unlocked, library, host, port } = status
  $('where-label').textContent = host ? `${host}:${port}` : ''
  if (!editing) {
    $('host').value = host || ''
    $('port').value = port || ''
  }
  $('library').textContent = connected && library ? `Biblioteca: ${library}` : 'Notia'
  $('ready').hidden = !(connected && unlocked)
  if (!connected) {
    setState('offline', status.needsPermission ? 'Sin permiso' : 'Sin conexión')
    showError(problemOf(status))
    if (!opened) $('where').open = true
    opened = true
    return
  }
  if (!unlocked) {
    setState('locked', 'Bloqueado')
    showError(library
      ? 'Iniciá sesión con el Owner en Notia, en la computadora host, para usar ColdPass.'
      : 'Notia no tiene una biblioteca abierta.')
    return
  }
  setState('unlocked', 'Listo')
  showError('')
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
      showError(`Sin el permiso de Chrome, ColdPass no puede conectarse con ${parsed.host}.`)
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
