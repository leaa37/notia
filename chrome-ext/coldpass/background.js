// Notia ColdPass: the only part of the extension that talks to Notia, the
// Host mode server of this computer or of another one of the same local
// network (plain HTTP). There is no sign-in: Notia serves these routes only
// to this computer and the local network, and uses the vault while the
// Owner is signed in to Notia on that computer (otherwise it answers
// `423 Locked`). Web pages and their content scripts never reach Notia
// directly. Notia decides which credentials belong to a page from the
// address Chrome reports for the frame that asks (`sender.url`), never from
// what the page says.

importScripts('address.js')

const OFFER_TTL_MS = 3 * 60 * 1000
const IDENTIFIER_TTL_MS = 5 * 60 * 1000

async function address() {
  const { host, port } = await chrome.storage.local.get(['host', 'port'])
  const parsed = parseAddress(host, port)
  return parsed.error ? { host: DEFAULT_HOST, port: DEFAULT_PORT } : parsed
}

/** POSTs to Notia's extension routes: `{ data }`, `{ locked }`, `{ unreachable }` or `{ error }`. */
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
  if (response.status === 423) return { locked: true, error: data.error }
  if (!response.ok) return { error: data.error || 'Notia no pudo completar la operación.' }
  return { data }
}

/** Keeps the address of Notia; the popup already asked Chrome to allow it. */
async function configure({ host, port }) {
  const parsed = parseAddress(host, port)
  if (parsed.error) return { error: parsed.error }
  await chrome.storage.local.set(parsed)
  return { data: parsed }
}

/** What the popup shows: the address, the library and whether its vault is open. */
async function popupStatus() {
  const where = await address()
  if (!(await chrome.permissions.contains({ origins: [originPattern(where.host)] }))) {
    return { data: { ...where, connected: false, needsPermission: true } }
  }
  const result = await call('/api/browser/status')
  if (!result.data) return { data: { ...where, connected: false, unreachable: Boolean(result.unreachable), error: result.error || '' } }
  return { data: { ...where, connected: true, library: result.data.library || '', unlocked: Boolean(result.data.unlocked) } }
}

const offerKey = (tabId) => `offer:${tabId}`
const identifierKey = (tabId) => `identifier:${tabId}`

async function readFresh(key, ttl) {
  const stored = (await chrome.storage.session.get(key))[key]
  if (!stored || Date.now() - stored.at > ttl) {
    if (stored) await chrome.storage.session.remove(key)
    return null
  }
  return stored
}

function hostOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
}

/** A sign-in the page just used: Notia says whether to offer saving it. */
async function captured(sender, { username, password }) {
  const tabId = sender.tab.id
  let user = String(username || '').trim()
  if (!user) {
    // Two-step sign-ins ask the user first and the password on the next page.
    user = (await readFresh(identifierKey(tabId), IDENTIFIER_TTL_MS))?.username || ''
  }
  const result = await call('/api/browser/offer', { pageUrl: sender.url, username: user, password })
  if (!result.data?.offer) return { data: { offer: false } }
  const offer = { pageUrl: sender.url, host: hostOf(sender.url), username: user, password, at: Date.now() }
  await chrome.storage.session.set({ [offerKey(tabId)]: offer })
  chrome.tabs.sendMessage(tabId, { type: 'show-offer' }, { frameId: 0 }).catch(() => undefined)
  return { data: { offer: true } }
}

async function pendingOffer(sender) {
  const offer = await readFresh(offerKey(sender.tab.id), OFFER_TTL_MS)
  return { data: offer ? { host: offer.host, username: offer.username } : null }
}

async function answerOffer(sender, { save }) {
  const key = offerKey(sender.tab.id)
  const offer = await readFresh(key, OFFER_TTL_MS)
  await chrome.storage.session.remove(key)
  if (!offer || !save) return { data: { saved: false } }
  const result = await call('/api/browser/save', { pageUrl: offer.pageUrl, username: offer.username, password: offer.password })
  return result.data ? { data: { saved: true } } : result
}

const fromPopup = {
  status: () => popupStatus(),
  configure: (message) => configure(message),
}

const fromPage = {
  credentials: (sender) => call('/api/browser/credentials', { pageUrl: sender.url }),
  generate: () => call('/api/browser/generate'),
  identifier: async (sender, message) => {
    const username = String(message.username || '').trim()
    if (username) await chrome.storage.session.set({ [identifierKey(sender.tab.id)]: { username, at: Date.now() } })
    return { data: { ok: true } }
  },
  captured: (sender, message) => captured(sender, message),
  'pending-offer': (sender) => (sender.frameId === 0 ? pendingOffer(sender) : { data: null }),
  'answer-offer': (sender, message) => (sender.frameId === 0 ? answerOffer(sender, message) : { data: { saved: false } }),
}

chrome.runtime.onMessage.addListener((message, sender, reply) => {
  if (sender.id !== chrome.runtime.id || !message || typeof message.type !== 'string') return false
  // The extension's own pages (the popup, also when opened in a tab) or a
  // content script in a web page.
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
  void chrome.storage.session.remove([offerKey(tabId), identifierKey(tabId)])
})
