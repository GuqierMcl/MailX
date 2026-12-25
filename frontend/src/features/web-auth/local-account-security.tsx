import { useContext, useEffect, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { SettingsGroup, SettingsRow } from '@/features/settings/settings-layout'
import {
  completeTotpEnable,
  disableTotp,
  fetchTotpStatus,
  prepareTotpEnable,
  regenerateTotpRecoveryCodes,
  resolveWebBrandName,
  revokeOtherSessions,
  WebAuthApiError,
  type AuthSessionResponse,
  type PreparedTotp,
  type RecoveryCodesResult,
  type WebAuthUser,
} from './auth-api'
import { authErrorKey } from './auth-errors'
import { RecoveryCodes, TotpEnrollment } from './totp-enrollment'
import { WebInstanceSecurityContext, WebUserSessionContext } from './web-instance-security-context'

const actions = {
  enable: { title: 'webTotpEnable', hint: 'webTotpEnableHint' },
  disable: { title: 'webTotpDisable', hint: 'webTotpDisableHint' },
  regenerate: { title: 'webTotpRegenerate', hint: 'webTotpRegenerateHint' },
  revoke: { title: 'webRevokeOthers', hint: 'webRevokeOthersHint' },
} as const

type Action = keyof typeof actions

export function WebSessionDetails({ user }: { user: WebAuthUser }) {
  const { t, i18n } = useTranslation('settings')
  const session = useContext(WebUserSessionContext)
  const localEnabled = useContext(WebInstanceSecurityContext)?.localEnabled
  const deadline = session?.expiresAt == null ? null : new Date(session.expiresAt * 1000)
  return (
    <>
      {deadline && (
        <SettingsGroup title={t('webCurrentSession')}>
          <SettingsRow label={t('webSessionExpires')}>
            <time className="text-xs select-text" dateTime={deadline.toISOString()}>
              {deadline.toLocaleString(i18n.language)}
            </time>
          </SettingsRow>
        </SettingsGroup>
      )}
      {user.provider === 'local' && localEnabled !== false && <LocalAccountSecurity key={user.id} user={user} />}
    </>
  )
}

function LocalAccountSecurity({ user }: { user: WebAuthUser }) {
  const { t } = useTranslation('settings')
  const session = useContext(WebUserSessionContext)
  const [standaloneUser, setStandaloneUser] = useState<WebAuthUser | null>(null)
  const current = standaloneUser ?? user
  const [action, setAction] = useState<Action | null>(null)
  const [remaining, setRemaining] = useState<number | null>(null)
  const [revoked, setRevoked] = useState<number | null>(null)

  useEffect(() => {
    if (!current.totpEnabled || action) return
    let active = true
    void fetchTotpStatus().then((status) => {
      if (active) setRemaining(status.remainingRecoveryCodes)
    }).catch(() => {
      if (active) setRemaining(null)
    })
    return () => { active = false }
  }, [current, action])

  function rotate(next: AuthSessionResponse) {
    if (session?.updateSession) {
      session.updateSession(next, 'recovery-codes-changed')
    } else {
      // The standalone account dialog can also be mounted outside the workbench.
      setStandaloneUser(next.user)
    }
    setRemaining(null)
  }

  const toggle = current.totpEnabled ? 'disable' : 'enable'
  return (
    <SettingsGroup title={t('webLocalSecurity')}>
      <SettingsRow
        label={t('webTotpSectionTitle')}
        description={t(current.totpEnabled ? 'webCapabilityEnabled' : 'webCapabilityDisabled')}
      >
        <Button size="sm" variant="outline" onClick={() => setAction(toggle)}>{t(actions[toggle].title)}</Button>
      </SettingsRow>
      {current.totpEnabled && (
        <SettingsRow
          label={t('webRecoveryCodes')}
          description={remaining != null ? t('webTotpRemainingCodes', { count: remaining }) : undefined}
        >
          <Button size="sm" variant="outline" onClick={() => setAction('regenerate')}>{t('webTotpRegenerate')}</Button>
        </SettingsRow>
      )}
      <SettingsRow
        label={t('webOtherSessions')}
        description={revoked != null && <span role="status">{t('webSessionsRevoked', { count: revoked })}</span>}
      >
        <Button size="sm" variant="outline" onClick={() => setAction('revoke')}>{t('webRevokeOthers')}</Button>
      </SettingsRow>
      {action && (
        <SecurityDialog
          action={action}
          user={current}
          onRotate={rotate}
          onCodes={setRemaining}
          onRevoked={setRevoked}
          onClose={() => setAction(null)}
        />
      )}
    </SettingsGroup>
  )
}

function SecurityDialog({ action, user, onRotate, onCodes, onRevoked, onClose }: {
  action: Action
  user: WebAuthUser
  onRotate: (next: AuthSessionResponse) => void
  onCodes: (remaining: number) => void
  onRevoked: (count: number) => void
  onClose: () => void
}) {
  const { t } = useTranslation(['settings', 'common'])
  const branding = useContext(WebInstanceSecurityContext)?.branding
  const session = useContext(WebUserSessionContext)
  const invalidation = session?.recoveryCodesInvalidation
  const [initialTotpEnabled] = useState(user.totpEnabled)
  const [password, setPassword] = useState('')
  const [code, setCode] = useState('')
  const [prepared, setPrepared] = useState<PreparedTotp | null>(null)
  const [codes, setCodes] = useState<(RecoveryCodesResult & { invalidation?: number }) | null>(null)
  const [error, setError] = useState<ReturnType<typeof authErrorKey> | null>(null)
  const [busy, setBusy] = useState(false)

  // Enabling TOTP here advances to recovery codes. A change in another tab invalidates the form.
  const invalidated = codes
    ? !user.totpEnabled || (codes.recoveryCodesVersion === undefined && codes.invalidation !== invalidation)
    : user.totpEnabled !== initialTotpEnabled
  useEffect(() => {
    if (invalidated) onClose()
  }, [invalidated, onClose])

  if (invalidated) return null

  function showCodes({ recoveryCodes, recoveryCodesVersion }: RecoveryCodesResult) {
    setPrepared(null)
    setPassword('')
    setCode('')
    setCodes({ recoveryCodes, recoveryCodesVersion, invalidation })
    onCodes(recoveryCodes.length)
  }

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (busy) return
    const totpCode = code.trim()
    setBusy(true)
    setError(null)
    try {
      switch (action) {
        case 'enable': {
          if (!prepared) {
            setPrepared(await prepareTotpEnable({ password }))
            setPassword('')
            return
          }
          const result = await completeTotpEnable({ prepareToken: prepared.prepareToken, totpCode })
          onRotate(result.session)
          showCodes(result)
          return
        }
        case 'disable': {
          const result = await disableTotp({ password, totpCode })
          onRotate(result.session)
          break
        }
        case 'regenerate': {
          const result = await regenerateTotpRecoveryCodes({ password, totpCode })
          showCodes(result)
          session?.notifyOtherTabs?.('recovery-codes-changed')
          return
        }
        case 'revoke': {
          const result = await revokeOtherSessions({ password, totpCode: user.totpEnabled ? totpCode : undefined })
          onRevoked(result.revokedCount)
          session?.notifyOtherTabs?.()
          break
        }
      }
      onClose()
    } catch (err) {
      setCode('')
      if (err instanceof WebAuthApiError && err.code === 'invalid_prepare_token') setPrepared(null)
      setError(authErrorKey(err, prepared ? 'enrollment' : 'security'))
    } finally {
      setBusy(false)
    }
  }

  const locked = busy || !!codes
  const description = codes ? 'webSetupCompleteHint' : prepared ? 'webSetupTotpSubtitle' : actions[action].hint
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !locked) onClose() }}>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md" showCloseButton={!locked}>
        <DialogHeader className="pr-7">
          <DialogTitle>{t(codes ? 'webSaveRecoveryCodes' : actions[action].title)}</DialogTitle>
          <DialogDescription>{t(description)}</DialogDescription>
        </DialogHeader>
        {codes ? (
          <RecoveryCodes
            codes={codes.recoveryCodes}
            version={codes.recoveryCodesVersion}
            invalidation={invalidation}
            onInvalidated={onClose}
            email={user.email}
            brandName={resolveWebBrandName(branding)}
            continueLabel={t('common:close')}
            onSaved={onClose}
          />
        ) : (
          <form className="flex flex-col gap-3" onSubmit={submit}>
            {prepared ? (
              <TotpEnrollment prepared={prepared} code={code} onChange={setCode} busy={busy} />
            ) : (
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
                {user.totpEnabled && (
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
            )}
            {error && <ErrorNotice message={t(error)} />}
            <Button type="submit" disabled={busy} variant={action === 'disable' ? 'destructive' : 'default'}>
              {busy ? t('mcpAgentWorking') : t(action === 'enable' && !prepared ? 'webSetupNextTotp' : actions[action].title)}
            </Button>
          </form>
        )}
      </DialogContent>
    </Dialog>
  )
}
