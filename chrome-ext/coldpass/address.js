// Where Notia runs in Host mode: this computer (127.0.0.1) or another one of
// the same local network (its IP, as Notia shows it in Host mode). The
// extension talks to it over plain HTTP and without signing in, so only
// addresses of the local network are accepted: Notia refuses any other one
// too. Shared by the popup and the background worker.

const DEFAULT_HOST = '127.0.0.1'
const DEFAULT_PORT = 52480

function isLocalIpv4(host) {
  const parts = host.split('.')
  if (parts.length !== 4 || !parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255)) return false
  const [a, b] = parts.map(Number)
  return a === 127 || a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254)
}

/** Whether `host` names this computer or one of the local network. */
function isLocalHost(host) {
  return host === 'localhost' || isLocalIpv4(host) || /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.local$/.test(host)
}

/** `{ host, port }` from what the person typed (empty takes the defaults), or `{ error }`. */
function parseAddress(hostText, portText) {
  let host = String(hostText ?? '').trim().toLowerCase().replace(/^https?:\/\//, '').replace(/\/.*$/, '')
  let port = String(portText ?? '').trim()
  const withPort = host.match(/^([^:]+):(\d+)$/)
  if (withPort) [, host, port] = withPort
  host = host || DEFAULT_HOST
  if (!isLocalHost(host)) {
    return { error: 'Usá la IP de una computadora de tu red (por ejemplo 192.168.1.20), 127.0.0.1 para esta o un nombre .local.' }
  }
  const number = port ? Number(port) : DEFAULT_PORT
  if (!Number.isInteger(number) || number < 1 || number > 65535) return { error: 'El puerto tiene que ser un número entre 1 y 65535.' }
  return { host, port: number }
}

/** What Chrome must allow the extension to reach (any port of `host`). */
const originPattern = (host) => `http://${host}/*`
const baseUrl = ({ host, port }) => `http://${host}:${port}`
