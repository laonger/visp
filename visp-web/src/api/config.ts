let _apiBase = '/api'
let _wsBase: string

function defaultWsBase(): string {
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
  return `${proto}//${window.location.host}/api/chat`
}

_wsBase = defaultWsBase()

export function getApiBase(): string {
  return _apiBase
}

export function getWsBase(): string {
  return _wsBase
}

/**
 * Initialize server URL for Tauri desktop mode.
 * Called before Vue app mount when running inside Tauri.
 */
export function initServerUrl(url: string): void {
  _apiBase = `${url}/api`
  const wsProto = url.startsWith('https') ? 'wss:' : 'ws:'
  const wsHost = url.replace(/^https?:\/\//, '')
  _wsBase = `${wsProto}//${wsHost}/api/chat`
}
