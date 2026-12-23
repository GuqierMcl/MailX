import { describe, expect, it } from 'vitest'
import { isValidGoogleClientId, parseGoogleOAuthClientJson } from './google-oauth-client-json'

describe('parseGoogleOAuthClientJson', () => {
  it('extracts client_id and client_secret from a Desktop app (installed) JSON', () => {
    const raw = JSON.stringify({
      installed: {
        client_id: '  fixture-abcDEF_123.apps.googleusercontent.com  ',
        project_id: 'my-mailx-project',
        auth_uri: 'https://accounts.google.com/o/oauth2/auth',
        token_uri: 'https://oauth2.googleapis.com/token',
        client_secret: '  synthetic-example-secret  ',
        redirect_uris: ['http://localhost'],
      },
    })
    expect(parseGoogleOAuthClientJson(raw)).toEqual({
      ok: true,
      clientId: 'fixture-abcDEF_123.apps.googleusercontent.com',
      clientSecret: 'synthetic-example-secret',
    })
  })

  it('rejects a Web application JSON with webClient reason', () => {
    const raw = JSON.stringify({
      web: {
        client_id: 'fixture-web.apps.googleusercontent.com',
        client_secret: 'synthetic-web-secret',
      },
    })
    expect(parseGoogleOAuthClientJson(raw)).toEqual({
      ok: false,
      reason: 'webClient',
    })
  })

  it('rejects malformed, missing-field, or oversized JSON', () => {
    expect(parseGoogleOAuthClientJson('')).toEqual({ ok: false, reason: 'invalidFormat' })
    expect(parseGoogleOAuthClientJson('{bad')).toEqual({ ok: false, reason: 'invalidFormat' })
    expect(parseGoogleOAuthClientJson('[]')).toEqual({ ok: false, reason: 'invalidFormat' })
    expect(parseGoogleOAuthClientJson(JSON.stringify({ installed: { client_id: 'bad', client_secret: 'synthetic-1' } }))).toEqual({
      ok: false,
      reason: 'invalidFormat',
    })
    expect(parseGoogleOAuthClientJson(JSON.stringify({
      installed: { client_id: 'fixture-abc.apps.googleusercontent.com', client_secret: '' },
    }))).toEqual({ ok: false, reason: 'invalidFormat' })
    expect(parseGoogleOAuthClientJson('x'.repeat(70000))).toEqual({ ok: false, reason: 'invalidFormat' })
  })
})

describe('isValidGoogleClientId', () => {
  it('accepts valid Google OAuth client IDs and rejects invalid values', () => {
    expect(isValidGoogleClientId('fixture-abc_123.apps.googleusercontent.com')).toBe(true)
    expect(isValidGoogleClientId(' fixture-abc.APPS.GOOGLEUSERCONTENT.COM ')).toBe(true)
    expect(isValidGoogleClientId('')).toBe(false)
    expect(isValidGoogleClientId('.apps.googleusercontent.com')).toBe(false)
    expect(isValidGoogleClientId('fixture.example.com')).toBe(false)
    expect(isValidGoogleClientId('fixture/abc.apps.googleusercontent.com')).toBe(false)
  })
})
