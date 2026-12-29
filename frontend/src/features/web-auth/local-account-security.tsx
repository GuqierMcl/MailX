import { useContext, useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { SettingsGroup, SettingsRow } from '@/features/settings/settings-layout'
import { randomUuid } from '@/lib/uuid'
import {
  changeLocalPassword,
  completeTotpEnable,
  disableTotp,
  fetchTotpStatus,
  prepareTotpEnable,
  regenerateTotpRecoveryCodes,
  resolveWebBrandName,
  revokeOtherSessions,
  revokeSession,
  type BrowserSession,
  WebAuthApiError,
  type AuthSessionResponse,
  type PreparedTotp,
  type RecoveryCodesResult,
} from './auth-api'
import { authErrorKey, localPasswordError, type AuthErrorKey } from './auth-errors'
import { RecoveryCodes, TotpEnrollment } from './totp-enrollment'
import { WebInstanceSecurityContext, type WebSession } from './web-instance-security-context'
import { LoginHistory } from './login-history'
import { ActiveSessions, SessionTarget } from './active-sessions'
import { useActiveSessions } from './use-active-sessions'
import { useSessionWrite } from './use-session-write'

const actions = {
  password: { title: 'webChangePassword', hint: 'webChangePasswordHint' },
  enable: { title: 'webTotpEnable', hint: 'webTotpEnableHint' },
  disable: { title: 'webTotpDisable', hint: 'webTotpDisableHint' },
  regenerate: { title: 'webTotpRegenerate', hint: 'webTotpRegenerateHint' },
  revoke: { title: 'webRevokeOthers', hint: 'webRevokeOthersHint' },
} as const

type Action = keyof typeof actions

export function WebSessionDetails({ session }: { session: WebSession }) {
  const { t } = useTranslation('settings')
  const { owner } = session
  const [action, setAction] = useState<Action | null>(null)
  const [notice, setNotice] = useState<'webPasswordChanged' | 'webSessionChanged' | null>(null)
  const [remaining, setRemaining] = useState<number | null>(null)
  const [target, setTarget] = useState<BrowserSession>()
  const [revision, setRevision] = useState(0)
  const [revoked, setRevoked] = useState<{ generation: number; count: number } | null>(null)
  const list = useActiveSessions(session.sessionGeneration, revision)
  const refresh = () => setRevision(n => n + 1)
  const selected = target && list.items.find(item => item.id === target.id)

  useEffect(() => {
    if (!owner.totpEnabled || action) return
    let active = true
    void fetchTotpStatus().then((status) => {
      if (active) setRemaining(status.remainingRecoveryCodes)
    }).catch(() => {
      if (active) setRemaining(null)
    })
    return () => { active = false }
  }, [owner, action])

  function openAction(next: Action) {
    setNotice(null)
    setAction(next)
  }

  function rotate(next: AuthSessionResponse, rotationId: string) {
    const passwordChanged = action === 'password'
    session.updateSession(next, { rotationId, event: passwordChanged ? 'refresh' : 'recovery-codes-changed' })
    if (passwordChanged) setNotice('webPasswordChanged')
    setRevoked(null)
    setRemaining(null)
  }

  const toggle = owner.totpEnabled ? 'disable' : 'enable'
  return (
    <>
      <SettingsGroup title={t('webLocalSecurity')}>
        {notice === 'webSessionChanged' && <ErrorNotice message={t(notice)} />}
        <SettingsRow
          label={t('webPasswordPlaceholder')}
          description={notice === 'webPasswordChanged' && <span role="status">{t(notice)}</span>}
          anchor="webAccount.password"
        >
          <Button size="sm" variant="outline" onClick={() => openAction('password')}>{t('webChangePassword')}</Button>
        </SettingsRow>
        <SettingsRow
          label={t('webTotpSectionTitle')}
          description={t(owner.totpEnabled ? 'webCapabilityEnabled' : 'webCapabilityDisabled')}
          anchor="webAccount.totp"
        >
          <Button size="sm" variant="outline" onClick={() => openAction(toggle)}>{t(actions[toggle].title)}</Button>
        </SettingsRow>
        {owner.totpEnabled && (
          <SettingsRow
            label={t('webRecoveryCodes')}
            description={remaining != null ? t('webTotpRemainingCodes', { count: remaining }) : undefined}
          >
            <Button size="sm" variant="outline" onClick={() => openAction('regenerate')}>{t('webTotpRegenerate')}</Button>
          </SettingsRow>
        )}
      </SettingsGroup>
      <ActiveSessions key={session.sessionGeneration} session={session} list={list} onRefresh={refresh}
        revoked={revoked?.generation === session.sessionGeneration ? revoked.count : null}
        onRevoke={item => { setTarget(item); setRevoked(null); openAction('revoke') }} />
      <LoginHistory key={'history-' + session.sessionGeneration} revision={revision} />
      {action && (
        <SecurityDialog
          action={action}
          target={action === 'revoke' ? selected ?? target : undefined}
          ended={!!target && !selected}
          count={list.error ? null : list.others}
          refresh={refresh}
          session={session}
          onRotate={rotate}
          onCodes={setRemaining}
          onRevoked={count => setRevoked({ generation: session.sessionGeneration, count })}
          onSessionChanged={() => setNotice('webSessionChanged')}
          onClose={() => { setAction(null); setTarget(undefined) }}
        />
      )}
    </>
  )
}

export function LocalProofFields({ password, setPassword, code, setCode, totpEnabled, busy, children }: {
  password: string
  setPassword: (value: string) => void
  code: string
  setCode: (value: string) => void
  totpEnabled: boolean
  busy: boolean
  children?: ReactNode
}) {
  const { t } = useTranslation('settings')
  return (
    <>
      <Input
        required
        type="password"
        autoComplete="current-password"
        aria-label={t('webCurrentPassword')}
        placeholder={t('webCurrentPassword')}
        disabled={busy}
        value={password}
        onChange={(event) => setPassword(event.target.value)}
      />
      {children}
      {totpEnabled && (
        <Input
          required
          autoComplete="one-time-code"
          aria-label={t('webTotpPlaceholder')}
          placeholder={t('webTotpPlaceholder')}
          disabled={busy}
          value={code}
          onChange={(event) => setCode(event.target.value)}
        />
      )}
    </>
  )
}

function SecurityDialog({ action, target, ended, count, refresh, session, onRotate, onCodes, onRevoked, onSessionChanged, onClose }: {
  action: Action
  target?: BrowserSession
  ended: boolean
  count: number | null
  refresh: () => void
  session: WebSession
  onRotate: (next: AuthSessionResponse, rotationId: string) => void
  onCodes: (remaining: number) => void
  onRevoked: (count: number) => void
  onSessionChanged: () => void
  onClose: () => void
}) {
  const { t } = useTranslation(['settings', 'common'])
  const security = useContext(WebInstanceSecurityContext)
  const { owner, recoveryCodesInvalidation: invalidation } = session
  const [initialTotpEnabled] = useState(owner.totpEnabled)
  const [initialCsrfToken] = useState(security?.csrfToken)
  const [password, setPassword] = useState('')
  const [newPassword, setNewPassword] = useState('')
  const [confirmation, setConfirmation] = useState('')
  const [code, setCode] = useState('')
  const [prepared, setPrepared] = useState<PreparedTotp | null>(null)
  const [codes, setCodes] = useState<(RecoveryCodesResult & { invalidation?: number }) | null>(null)
  const [error, setError] = useState<AuthErrorKey | null>(null)
  const [saving, setSaving] = useState(false)

  // Credentials belong to the session that opened the form. Issued codes use their own version.
  const sessionChanged = !codes && initialCsrfToken !== security?.csrfToken
  const invalidated = codes
    ? !owner.totpEnabled || (codes.recoveryCodesVersion === undefined && codes.invalidation !== invalidation)
    : sessionChanged || owner.totpEnabled !== initialTotpEnabled
  const revoke = useSessionWrite(refresh, invalidated)
  const busy = saving || revoke.busy
  const unavailable = !!target && !busy && (ended || revoke.error === 'webSessionUnavailable')
  const empty = action === 'revoke' && !target && count === 0
  useEffect(() => {
    if (sessionChanged) onSessionChanged()
    if (invalidated) onClose()
  }, [invalidated, onClose, sessionChanged, onSessionChanged])

  if (invalidated) return null

  function showCodes({ recoveryCodes, recoveryCodesVersion }: RecoveryCodesResult) {
    setPrepared(null)
    setPassword('')
    setCode('')
    setCodes({ recoveryCodes, recoveryCodesVersion, invalidation })
    onCodes(recoveryCodes.length)
  }

  async function rotateSession<T extends { session: AuthSessionResponse }>(change: () => Promise<T>) {
    const rotationId = randomUuid()
    session.notifyOtherTabs({ rotationId, event: 'rotation-started' })
    try {
      const result = await change()
      onRotate(result.session, rotationId)
      return result
    } catch (err) {
      session.notifyOtherTabs({ rotationId, event: 'refresh' })
      throw err
    }
  }

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (busy || unavailable || empty) return
    if (action === 'password') {
      const validation = localPasswordError(newPassword, confirmation)
      if (validation) {
        setError(validation)
        return
      }
    }
    const totpCode = code.trim()
    const proof = { password, totpCode: owner.totpEnabled ? totpCode : undefined }
    if (action === 'revoke') {
      await revoke.run(signal => target ? revokeSession(target.id, proof, signal) : revokeOtherSessions(proof, signal),
        result => {
          onRevoked(result.revokedCount)
          session.notifyOtherTabs()
          onClose()
        }, reason => {
          setCode('')
          if (reason === 'webSessionWriteUnknown' || reason === 'webSessionUnavailable') setPassword('')
        })
      return
    }
    setSaving(true)
    setError(null)
    try {
      switch (action) {
        case 'password':
          await rotateSession(() => changeLocalPassword({ ...proof, newPassword }))
          break
        case 'enable': {
          if (!prepared) {
            setPrepared(await prepareTotpEnable({ password }))
            setPassword('')
            return
          }
          const result = await rotateSession(() => completeTotpEnable({ prepareToken: prepared.prepareToken, totpCode }))
          showCodes(result)
          return
        }
        case 'disable':
          await rotateSession(() => disableTotp({ password, totpCode }))
          break
        case 'regenerate': {
          const result = await regenerateTotpRecoveryCodes({ password, totpCode })
          showCodes(result)
          session.notifyOtherTabs('recovery-codes-changed')
          return
        }
      }
      onClose()
    } catch (err) {
      setCode('')
      if (err instanceof WebAuthApiError && err.code === 'invalid_prepare_token') setPrepared(null)
      setError(authErrorKey(err, prepared ? 'enrollment' : 'security'))
    } finally {
      setSaving(false)
    }
  }

  const locked = busy || !!codes
  const issue = action === 'revoke' ? revoke.error : error
  const title = target ? 'webRevokeOne' : actions[action].title
  const description = target ? 'webRevokeOneHint' : codes ? 'webSetupCompleteHint' : prepared ? 'webSetupTotpSubtitle' : actions[action].hint
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !locked) onClose() }}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md" showCloseButton={!locked && !unavailable}>
        <DialogHeader className="pr-7">
          <DialogTitle>{t(codes ? 'webSaveRecoveryCodes' : title)}</DialogTitle>
          <DialogDescription>
            {target && <SessionTarget item={target} />}
            {action === 'revoke' && !target && <span className="block" role="status">
              {count != null && (empty ? t('webRevokeEmpty') : t('webRevokeCount', { count }))}
            </span>}
            {unavailable ? <span role="status">{t('webRevokeEnded')}</span> : !empty && t(description)}
            {action === 'password' && error !== 'webPasswordLength' && <> {t('webPasswordLength')}</>}
          </DialogDescription>
        </DialogHeader>
        {unavailable ? <Button onClick={onClose}>{t('common:close')}</Button> : codes ? (
          <RecoveryCodes
            codes={codes.recoveryCodes}
            version={codes.recoveryCodesVersion}
            invalidation={invalidation}
            onInvalidated={onClose}
            email={owner.email}
            brandName={resolveWebBrandName(security?.branding)}
            continueLabel={t('common:close')}
            onSaved={onClose}
          />
        ) : (
          <form className="flex flex-col gap-3" onSubmit={submit}>
            {prepared ? (
              <TotpEnrollment prepared={prepared} code={code} onChange={setCode} busy={busy} />
            ) : (
              <LocalProofFields password={password} setPassword={setPassword} code={code} setCode={setCode}
                totpEnabled={owner.totpEnabled} busy={busy}>
                {action === 'password' && (
                  <>
                    <Input
                      required
                      type="password"
                      autoComplete="new-password"
                      aria-label={t('webNewPassword')}
                      placeholder={t('webNewPassword')}
                      disabled={busy}
                      value={newPassword}
                      onChange={(event) => setNewPassword(event.target.value)}
                    />
                    <Input
                      required
                      type="password"
                      autoComplete="new-password"
                      aria-label={t('webConfirmPassword')}
                      placeholder={t('webConfirmPassword')}
                      disabled={busy}
                      value={confirmation}
                      onChange={(event) => setConfirmation(event.target.value)}
                    />
                  </>
                )}
              </LocalProofFields>
            )}
            {issue && <ErrorNotice message={t(issue)} />}
            <Button type="submit" disabled={busy || empty} variant={action === 'disable' ? 'destructive' : 'default'}>
              {busy ? t('mcpAgentWorking') : t(action === 'enable' && !prepared ? 'webSetupNextTotp' : title)}
            </Button>
          </form>
        )}
      </DialogContent>
    </Dialog>
  )
}
