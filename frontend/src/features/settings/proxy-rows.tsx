import { useRef, useState, type FormEvent, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Alert02Icon, CheckmarkCircle02Icon, MinusSignIcon } from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import type {
  NetworkRouteTestResult,
  NetworkTestFailureKind,
  NetworkTestStepResult,
  ProxyKind,
  ServiceRoute,
} from '@/generated/accounts'
import { SettingsRow } from './settings-layout'

export type ProxyDraftInput = {
  proxyKind: ProxyKind
  host: string
  port: number
  username: string
}

type RouteTestState =
  | { kind: 'idle' }
  | { kind: 'running'; runId: number }
  | { kind: 'done'; result: NetworkRouteTestResult }
  | { kind: 'error'; reason: string }

function formatFailureReason(failure: NetworkTestFailureKind | null, httpStatus: number | null): string {
  const key = failure ? (`settings:networkTestFail_${failure}` as const) : ('settings:networkTestFail_connectFailed' as const)
  const reason = t(key)
  return httpStatus !== null ? t('settings:networkTestFailWithHttp', { reason, status: httpStatus }) : reason
}

function stepLabel(step: NetworkTestStepResult, target: string): string {
  return step.step === 'proxyConnect'
    ? t('settings:networkTestStepProxy')
    : t('settings:networkTestStepTarget', { target })
}

/**
 * Reusable connectivity diagnostic button + step-by-step result panel.
 * Must be placed inside a `SettingsGroup` / `SettingsDisclosure` body so
 * `data-settings-notice` tucks cleanly under the action row.
 */
export function NetworkRouteTestRows({
  buttonId,
  buttonLabel,
  buttonAriaLabel,
  canTest,
  resetKey,
  onTest,
  note,
}: {
  buttonId?: string
  buttonLabel?: string
  buttonAriaLabel?: string
  canTest: boolean
  resetKey: string
  onTest: () => Promise<NetworkRouteTestResult>
  note?: ReactNode
}) {
  useTranslation()
  const runIdRef = useRef(0)
  const [state, setState] = useState<RouteTestState>({ kind: 'idle' })
  const [lastResetKey, setLastResetKey] = useState(resetKey)
  if (resetKey !== lastResetKey) {
    setLastResetKey(resetKey)
    if (state.kind !== 'idle') setState({ kind: 'idle' })
  }

  const run = () => {
    if (!canTest || state.kind === 'running') return
    const runId = ++runIdRef.current
    setState({ kind: 'running', runId })
    onTest().then(
      (result) => {
        setState((prev) =>
          prev.kind === 'running' && prev.runId === runId ? { kind: 'done', result } : prev,
        )
      },
      (error: unknown) => {
        setState((prev) =>
          prev.kind === 'running' && prev.runId === runId
            ? { kind: 'error', reason: errorText(error) }
            : prev,
        )
      },
    )
  }

  const target =
    state.kind === 'done' ? `${state.result.targetHost}:${state.result.targetPort}` : ''

  return (
    <>
      <SettingsRow
        label={t('settings:networkTestLabel')}
        description={t('settings:networkTestDesc')}
      >
        <Button
          id={buttonId}
          type="button"
          variant="outline"
          size="sm"
          aria-label={buttonAriaLabel}
          disabled={!canTest || state.kind === 'running'}
          onClick={run}
        >
          {state.kind === 'running' ? (
            <>
              <Spinner className="size-3.5" aria-hidden="true" role="presentation" />
              {t('settings:networkTestRunning')}
            </>
          ) : (
            (buttonLabel ?? t('settings:networkTestProxyRun'))
          )}
        </Button>
      </SettingsRow>
      {state.kind === 'done' && (
        <div
          data-settings-notice=""
          role={state.result.ok ? 'status' : 'alert'}
          className="flex flex-col gap-2"
        >
          <div className="flex flex-col gap-1.5 rounded-lg bg-foreground/[0.03] px-3 py-2.5 text-xs select-text dark:bg-white/[0.04]">
            {state.result.checkedSystemProxy && (
              <p className="text-muted-foreground">
                {state.result.detectedSystemProxy
                  ? t('settings:networkTestSystemDetected', {
                      kind: state.result.detectedSystemProxy.proxyKind === 'socks5' ? 'SOCKS5' : 'HTTP',
                      host:
                        state.result.detectedSystemProxy.host.includes(':') &&
                        !state.result.detectedSystemProxy.host.startsWith('[')
                          ? `[${state.result.detectedSystemProxy.host}]`
                          : state.result.detectedSystemProxy.host,
                      port: state.result.detectedSystemProxy.port,
                    })
                  : t('settings:networkTestSystemNone')}
              </p>
            )}
            <ul className="flex flex-col gap-1.5">
              {state.result.steps.map((step) => (
                <li key={step.step} className="flex items-start justify-between gap-3">
                  <div className="flex min-w-0 items-center gap-2">
                    {step.status === 'passed' ? (
                      <HugeiconsIcon
                        icon={CheckmarkCircle02Icon}
                        strokeWidth={2}
                        aria-hidden
                        className="size-3.5 shrink-0 text-emerald-600 dark:text-emerald-400"
                      />
                    ) : step.status === 'failed' ? (
                      <HugeiconsIcon
                        icon={Alert02Icon}
                        strokeWidth={2}
                        aria-hidden
                        className="size-3.5 shrink-0 text-destructive"
                      />
                    ) : (
                      <HugeiconsIcon
                        icon={MinusSignIcon}
                        strokeWidth={2}
                        aria-hidden
                        className="size-3.5 shrink-0 text-muted-foreground"
                      />
                    )}
                    <span
                      className={
                        step.status === 'skipped'
                          ? 'text-muted-foreground'
                          : 'font-medium text-foreground'
                      }
                    >
                      {stepLabel(step, target)}
                    </span>
                  </div>
                  <div className="flex shrink-0 items-center gap-2 text-right">
                    {step.status === 'passed' && (
                      <span className="sr-only">{t('settings:networkTestPassed')}</span>
                    )}
                    {step.status === 'failed' && (
                      <span className="text-destructive">
                        {formatFailureReason(step.failure, step.httpStatus)}
                      </span>
                    )}
                    {step.status === 'skipped' ? (
                      <span className="text-muted-foreground">
                        {t('settings:networkTestSkipped')}
                      </span>
                    ) : (
                      step.durationMs !== null && (
                        <span className="tabular-nums text-muted-foreground">
                          {t('settings:networkTestDurationMs', { ms: step.durationMs })}
                        </span>
                      )
                    )}
                  </div>
                </li>
              ))}
            </ul>
            {state.result.ok && note && <p className="text-muted-foreground">{note}</p>}
          </div>
        </div>
      )}
      {state.kind === 'error' && (
        <div data-settings-notice="">
          <ErrorNotice message={t('settings:networkTestFailed')} detail={state.reason} />
        </div>
      )}
    </>
  )
}

/**
 * A secret typed once: not saved, a password field and Save; saved, only "Saved" with Replace and Remove.
 * The value never outlives the save attempt in the page, and a failed save keeps nothing in the field.
 * A key is trimmed; a password is stored as typed.
 */
export function StoredSecretRow({ id, label, description, placeholder, configured, trim = false, disabled = false, onSave, onRemove, anchor }: {
  id: string; label: string; description?: string; placeholder: string; configured: boolean; trim?: boolean; disabled?: boolean
  onSave: (value: string) => Promise<unknown>; onRemove: () => Promise<unknown>; anchor?: string
}) {
  useTranslation()
  const [replacing, setReplacing] = useState(false)
  const [value, setValue] = useState('')
  const [busy, setBusy] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const ready = (trim ? value.trim() : value) !== ''
  const save = (event: FormEvent) => {
    event.preventDefault()
    if (!ready || busy || disabled) return
    setBusy(true)
    setFailure(null)
    onSave(trim ? value.trim() : value).then(() => setReplacing(false), (error: unknown) => setFailure(errorText(error))).finally(() => { setValue(''); setBusy(false) })
  }
  const remove = () => {
    setBusy(true)
    setFailure(null)
    onRemove().catch((error: unknown) => setFailure(errorText(error))).finally(() => setBusy(false))
  }
  const showSaved = configured && !replacing
  return <SettingsRow label={label} htmlFor={showSaved ? undefined : id} description={description} stack={!showSaved} anchor={anchor}>
    <div className={showSaved ? 'flex flex-col items-end gap-1' : 'flex w-full min-w-0 flex-col gap-1'}>
      {showSaved ? (
        <div className="flex items-center gap-2">
          <span className="text-xs text-muted-foreground">{t('settings:translationKeySaved')}</span>
          <Button variant="outline" size="sm" disabled={busy || disabled} onClick={() => setReplacing(true)}>{t('settings:translationKeyReplace')}</Button>
          <Button variant="outline" size="sm" disabled={busy} onClick={remove}>{t('settings:translationKeyRemove')}</Button>
        </div>
      ) : (
        <form className="flex w-full min-w-0 flex-wrap items-center gap-2" onSubmit={save}>
          <Input id={id} type="password" autoComplete="off" spellCheck={false} className="min-w-0 flex-1 sm:max-w-64" value={value} disabled={busy || disabled}
            placeholder={placeholder} aria-invalid={failure !== null || undefined} onChange={(event) => setValue(event.target.value)} />
          <Button type="submit" variant="outline" className="shrink-0" disabled={busy || disabled || !ready}>{t('settings:translationKeySave')}</Button>
          {replacing && <Button type="button" variant="ghost" className="shrink-0" disabled={busy} onClick={() => { setReplacing(false); setValue(''); setFailure(null) }}>{t('settings:translationKeyCancel')}</Button>}
        </form>
      )}
      {failure && <p role="alert" className={showSaved ? 'max-w-72 text-right text-xs text-destructive' : 'text-xs text-destructive'}>{failure}</p>}
    </div>
  </SettingsRow>
}

type NetworkEdit = { mode?: 'inherit' | 'direct' | 'proxy'; proxyKind?: ProxyKind; host?: string; port?: string; username?: string }

/**
 * The connection rows shared by translation, AI, and Sync & Backup: follow app
 * default, stay direct, or use a dedicated proxy.
 * `idPrefix` keeps the field ids apart; `password` renders the password row for the page's own store.
 */
export function ProxyRows({
  idPrefix,
  label,
  route,
  networkDescription,
  onRouteChange,
  password,
  onTestProxy,
  testResetKey,
  anchor,
}: {
  idPrefix: string
  label?: string
  route: ServiceRoute
  networkDescription?: string
  anchor?: string
  onRouteChange: (route: ServiceRoute) => void
  password: (hasUsername: boolean) => ReactNode
  onTestProxy?: (draft: ProxyDraftInput) => Promise<NetworkRouteTestResult>
  testResetKey?: string
}) {
  useTranslation()
  const [mode, setMode] = useState<'inherit' | 'direct' | 'proxy'>(route.kind)
  const [proxyKind, setProxyKind] = useState<ProxyKind>(route.kind === 'proxy' ? route.proxyKind : 'socks5')
  const [host, setHost] = useState(route.kind === 'proxy' ? route.host : '')
  const [port, setPort] = useState(route.kind === 'proxy' ? String(route.port) : '')
  const [username, setUsername] = useState(route.kind === 'proxy' ? route.username : '')
  const [lastRoute, setLastRoute] = useState(route)
  if (route !== lastRoute) {
    setLastRoute(route)
    setMode(route.kind)
    if (route.kind === 'proxy') {
      setProxyKind(route.proxyKind)
      setHost(route.host)
      setPort(String(route.port))
      setUsername(route.username)
    }
  }
  const modes: Record<string, string> = {
    inherit: t('settings:serviceRouteInherit'),
    direct: t('settings:serviceRouteDirect'),
    proxy: t('settings:serviceRouteProxy'),
  }
  const kinds: Record<string, string> = { socks5: 'SOCKS5', httpConnect: 'HTTP' }
  const portNumber = /^\d{1,5}$/.test(port.trim()) ? Number(port.trim()) : 0
  const complete = host.trim() !== '' && portNumber >= 1 && portNumber <= 65535
  // Nothing half-filled is ever saved: until the address and port are right, the saved route stays as it was.
  const commit = (next: NetworkEdit) => {
    const kind = next.mode ?? mode
    if (kind === 'inherit') {
      onRouteChange({ kind: 'inherit' })
      return
    }
    if (kind === 'direct') {
      onRouteChange({ kind: 'direct' })
      return
    }
    const nextProxyKind = next.proxyKind ?? proxyKind
    const nextHost = (next.host ?? host).trim()
    const nextPort = /^\d{1,5}$/.test((next.port ?? port).trim()) ? Number((next.port ?? port).trim()) : 0
    const nextUsername = (next.username ?? username).trim()
    if (nextHost && nextPort >= 1 && nextPort <= 65535) {
      if (
        route.kind === 'proxy' &&
        route.proxyKind === nextProxyKind &&
        route.host === nextHost &&
        route.port === nextPort &&
        route.username === nextUsername
      ) {
        return
      }
      onRouteChange({ kind: 'proxy', proxyKind: nextProxyKind, host: nextHost, port: nextPort, username: nextUsername })
    }
  }
  return <>
    <SettingsRow label={label ?? t('settings:translationNetwork')} htmlFor={`${idPrefix}.network`} description={networkDescription} anchor={anchor}>
      <Select value={mode} items={modes} onValueChange={(value: string | null) => {
        if (value !== 'inherit' && value !== 'direct' && value !== 'proxy') return
        setMode(value)
        commit({ mode: value })
      }}>
        <SelectTrigger id={`${idPrefix}.network`} className="w-56"><SelectValue /></SelectTrigger>
        <SelectContent>{Object.entries(modes).map(([value, text]) => <SelectItem key={value} value={value}>{text}</SelectItem>)}</SelectContent>
      </Select>
    </SettingsRow>
    {mode === 'proxy' && <>
      <SettingsRow label={t('settings:translationProxyType')} htmlFor={`${idPrefix}.proxyKind`}>
        <Select value={proxyKind} items={kinds} onValueChange={(value: string | null) => {
          if (value !== 'socks5' && value !== 'httpConnect') return
          setProxyKind(value)
          commit({ proxyKind: value })
        }}>
          <SelectTrigger id={`${idPrefix}.proxyKind`} className="w-56"><SelectValue /></SelectTrigger>
          <SelectContent>{Object.entries(kinds).map(([value, text]) => <SelectItem key={value} value={value}>{text}</SelectItem>)}</SelectContent>
        </Select>
      </SettingsRow>
      <SettingsRow label={t('settings:translationProxyHost')} htmlFor={`${idPrefix}.proxyHost`}>
        <Input id={`${idPrefix}.proxyHost`} className="w-56" value={host} autoComplete="off" spellCheck={false}
          onChange={(event) => setHost(event.target.value)} onBlur={() => commit({})} />
      </SettingsRow>
      <SettingsRow label={t('settings:translationProxyPort')} htmlFor={`${idPrefix}.proxyPort`}>
        <div className="flex flex-col items-end gap-1">
          <Input id={`${idPrefix}.proxyPort`} className="w-24" inputMode="numeric" value={port} autoComplete="off"
            onChange={(event) => setPort(event.target.value)} onBlur={() => commit({})} />
          {!complete && <p role="alert" className="max-w-56 text-right text-xs text-destructive">{t('settings:translationProxyInvalid')}</p>}
        </div>
      </SettingsRow>
      <SettingsRow label={t('settings:translationProxyUser')} htmlFor={`${idPrefix}.proxyUser`} description={t('settings:translationProxyUserDescription')}>
        <Input id={`${idPrefix}.proxyUser`} className="w-56" value={username} autoComplete="off" spellCheck={false}
          onChange={(event) => setUsername(event.target.value)} onBlur={() => commit({})} />
      </SettingsRow>
      {password(username.trim() !== '')}
      {onTestProxy && (
        <NetworkRouteTestRows
          buttonId={`${idPrefix}.testProxy`}
          buttonLabel={t('settings:networkTestProxyRun')}
          buttonAriaLabel={label ? t('settings:networkTestProxyFor', { label }) : undefined}
          canTest={complete}
          resetKey={`${proxyKind}:${host.trim()}:${portNumber}:${username.trim()}:${testResetKey ?? ''}`}
          onTest={() => {
            commit({})
            return onTestProxy({
              proxyKind,
              host: host.trim(),
              port: portNumber,
              username: username.trim(),
            })
          }}
        />
      )}
    </>}
  </>
}

/** The proxy password row: without a username it would not be used, so it cannot be set. */
export function ProxyPasswordFields({ id, hasUsername, configured, onSave, onRemove }: {
  id: string; hasUsername: boolean; configured: boolean
  onSave: (value: string) => Promise<unknown>; onRemove: () => Promise<unknown>
}) {
  useTranslation()
  return <StoredSecretRow id={id} label={t('settings:translationProxyPassword')}
    description={hasUsername ? undefined : t('settings:translationProxyPasswordNeedsUser')} placeholder={t('settings:translationProxyPasswordPlaceholder')}
    configured={configured} disabled={!hasUsername} onSave={onSave} onRemove={onRemove} />
}
