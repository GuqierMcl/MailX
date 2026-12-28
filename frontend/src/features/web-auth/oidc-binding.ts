export type OidcBindingReturn = 'pending' | 'failed'

// Only the return screen survives a reload. The server owns the candidate and its lifetime.
export function oidcBindingReturn(): OidcBindingReturn | null {
  if (window.location.pathname !== '/') return null
  if (window.location.hash === '#oidc-binding') return 'pending'
  if (window.location.hash === '#oidc-binding-failed') return 'failed'
  if (window.location.hash) return null
  const result = window.history.state?.oidcBinding
  return result === 'pending' || result === 'failed' ? result : null
}

export function consumeOidcReturn() {
  const result = oidcBindingReturn()
  if (result && window.location.hash) {
    window.history.replaceState({ ...window.history.state, oidcBinding: result }, '', '/')
  }
}

export function dismissOidcReturn() {
  if (!window.history.state?.oidcBinding) return
  const state = { ...window.history.state }
  delete state.oidcBinding
  window.history.replaceState(state, '')
}
