const confirmationHash = '#confirm-access'

export function isAccessConfirmation() {
  return window.location.pathname === '/' && window.location.hash === confirmationHash
}

export function leaveAccessConfirmation() {
  if (isAccessConfirmation()) {
    window.history.replaceState(window.history.state, '', window.location.pathname + window.location.search)
  }
}

export function parseAccessOrigin(origin: string) {
  if (!/^https?:\/\/[^\s/?#@\\]+\/?$/i.test(origin) || /:\/?$/.test(origin)) return null
  try {
    const url = new URL(origin)
    return url.port === '0' ? null : url
  } catch {
    return null
  }
}

// Use the server's confirmation origin only. Never copy the current query or session to it.
export function accessConfirmationUrl(origin: string) {
  const url = parseAccessOrigin(origin)
  if (url) url.hash = confirmationHash
  return url
}
