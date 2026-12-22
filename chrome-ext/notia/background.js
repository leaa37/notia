// NotIA: sends who is speaking in a Microsoft Teams call to Notia's Meeting
// while it records, through the Host mode server of this computer or of
// another one of the same local network (plain HTTP). There is no sign-in:
// Notia serves these routes only to this computer and the local network.

importScripts('address.js')

// How long a known recording is trusted before asking Notia again.
const STATUS_TTL_MS = 5000

async function address() {
  const { host, port } = await chrome.storage.local.get(['host', 'port'])
  const parsed = parseAddress(host, port)
  return parsed.error ? { host: DEFAULT_HOST, port: DEFAULT_PORT } : parsed
}

/** POSTs to Notia's NotIA routes: `{ data }`, `{ unreachable }` or `{ error }`. */
async function call(path, body = {}) {
  let response
  try {
    response = await fetch(`${baseUrl(await address())}${path}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
      cache: 'no-store',
      credentials: 'omit',
    })
  } catch {
    return { unreachable: true }
  }
  const data = await response.json().catch(() => ({}))
  if (!response.ok) return { error: data.error || 'Notia no pudo completar la operación.' }
  return { data }
}

/** The recording Notia is making now, asked again after a few seconds. */
async function recording(fresh = false) {
  const { recording: known } = await chrome.storage.session.get('recording')
  if (known && !fresh && Date.now() - known.at < STATUS_TTL_MS) return known
  const result = await call('/api/meeting-call/status')
  const next = result.data
    ? {
        recording: Boolean(result.data.recording),
        meetingId: result.data.meetingId || null,
        title: result.data.title || '',
        library: result.data.library || '',
        at: Date.now(),
      }
    : { recording: false, meetingId: null, title: '', library: '', at: Date.now(), unreachable: Boolean(result.unreachable), error: result.error || '' }
  await chrome.storage.session.set({ recording: next })
  return next
}

/** Keeps the address of Notia; the popup already asked Chrome to allow it. */
async function configure({ host, port }) {
  const parsed = parseAddress(host, port)
  if (parsed.error) return { error: parsed.error }
  await chrome.storage.local.set(parsed)
  await chrome.storage.session.remove('recording')
  return { data: parsed }
}

/** What the popup shows: the address, Notia's recording and the call of each Teams tab. */
async function popupStatus() {
  const where = await address()
  const calls = Object.values(await chrome.storage.session.get(null))
    .filter((value) => value && value.kind === 'call')
    .sort((a, b) => b.at - a.at)
  const base = { ...where, call: calls[0] || null }
  if (!(await chrome.permissions.contains({ origins: [originPattern(where.host)] }))) {
    return { data: { ...base, connected: false, needsPermission: true } }
  }
  const now = await recording(true)
  const connected = !now.unreachable && !now.error
  return { data: { ...base, connected, unreachable: now.unreachable, error: now.error, library: now.library, recording: now } }
}

/** A Teams tab reports who spoke: sent to the recording in progress, if any. */
async function speech(sender, items) {
  const clean = (Array.isArray(items) ? items : [])
    .filter((item) => item && typeof item.name === 'string' && Number.isFinite(item.startedAt) && Number.isFinite(item.endedAt))
    .slice(0, 200)
  if (clean.length === 0) return { data: { recording: false } }
  let now = await recording()
  if (!now.recording) return { data: { recording: false } }
  // `sentAt` lets Notia correct the difference between this computer's clock and its own.
  let result = await call('/api/meeting-call/speech', { meetingId: now.meetingId, sentAt: Date.now(), speech: clean })
  if (result.data && !result.data.recording) {
    // That recording ended; another may have started.
    now = await recording(true)
    if (now.recording) result = await call('/api/meeting-call/speech', { meetingId: now.meetingId, sentAt: Date.now(), speech: clean })
  }
  return result.data ? { data: { recording: Boolean(result.data.recording) } } : result
}

async function callState(sender, message) {
  const key = `call:${sender.tab.id}`
  if (!message.inCall) {
    await chrome.storage.session.remove(key)
    return { data: { ok: true } }
  }
  await chrome.storage.session.set({
    [key]: { kind: 'call', source: message.source || null, speaker: message.speaker || '', at: Date.now() },
  })
  return { data: { ok: true } }
}

const fromPopup = {
  status: () => popupStatus(),
  configure: (message) => configure(message),
}

const fromPage = {
  speech: (sender, message) => speech(sender, message.items),
  'call-state': (sender, message) => callState(sender, message),
}

chrome.runtime.onMessage.addListener((message, sender, reply) => {
  if (sender.id !== chrome.runtime.id || !message || typeof message.type !== 'string') return false
  const ownPage = String(sender.url || '').startsWith(chrome.runtime.getURL(''))
  const handler = ownPage ? fromPopup[message.type] : sender.tab ? fromPage[message.type] : null
  if (!handler) return false
  Promise.resolve(ownPage ? handler(message) : handler(sender, message))
    .then(reply, () => reply({ error: 'La extensión no pudo completar la operación.' }))
  return true
})

chrome.runtime.onInstalled.addListener(() => {
  // Versions with a sign-in kept the Owner's user name and a session token.
  void chrome.storage.local.remove('username')
  void chrome.storage.session.remove(['token', 'library'])
})

chrome.tabs.onRemoved.addListener((tabId) => {
  void chrome.storage.session.remove(`call:${tabId}`)
})
