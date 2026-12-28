import { useContext, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Input } from '@/components/ui/input'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import type {
  AiState,
  DefaultNetworkRoute,
  E2eeSyncStatus,
  NetworkProxyPasswordState,
  ProxyKind,
  TranslationProxyPasswordState,
} from '@/generated/accounts'
import { AI_PROVIDER } from '@/features/mail/translation/languages'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { useInstanceSettings } from './instance-settings'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys, e2eeSyncKeys, networkKeys, translationKeys } from '@/lib/query-client'
import { useAiState } from './ai-queries'
import { NetworkRouteTestRows, ProxyPasswordFields, ProxyRows } from './proxy-rows'
import { backendSummaryToInput, formatServiceRouteSummary } from './route-summary'
import type { SettingsSection } from './settings-dialog'
import {
  SettingsGroup,
  SettingsLoadError,
  SettingsPage,
  SettingsRow,
  SettingsSaveError,
} from './settings-layout'
import {
  useSettings,
  useUpdateNetwork,
  useUpdateTranslation,
} from './settings-queries'

type DefaultRouteEdit = {
  mode?: DefaultNetworkRoute['kind']
  proxyKind?: ProxyKind
  host?: string
  port?: string
  username?: string
  imageProxyDns?: boolean
}

export function NetworkPane({
  client,
  onNavigate,
  onOpenAccounts,
}: {
  client: MailxClient
  onNavigate?: (section: SettingsSection) => void
  onOpenAccounts?: () => void
}) {
  useTranslation()
  const settings = useSettings(client)
  const updateNetwork = useUpdateNetwork(client)
  const updateTranslation = useUpdateTranslation(client)

  if (settings.isPending) {
    return (
      <Delayed>
        <div className="flex justify-center p-10">
          <Spinner className="size-5" />
        </div>
      </Delayed>
    )
  }
  if (settings.isError) {
    return (
      <SettingsLoadError
        error={settings.error}
        onRetry={() => void settings.refetch()}
        disabled={settings.isFetching}
      />
    )
  }

  const network = settings.data.settings.network
  const translation = settings.data.settings.translation

  return (
    <SettingsPage>
      <DefaultRouteGroup
        client={client}
        route={network.route}
        update={updateNetwork}
        onNavigate={onNavigate}
      />
      <FeaturesRouteGroup
        client={client}
        defaultRoute={network.route}
        translation={translation}
        updateTranslation={updateTranslation}
        onNavigate={onNavigate}
        onOpenAccounts={onOpenAccounts}
      />
      <CrossDeviceSyncGroup client={client} />
    </SettingsPage>
  )
}

function DefaultRouteGroup({
  client,
  route,
  update,
  onNavigate,
}: {
  client: MailxClient
  route: DefaultNetworkRoute
  update: ReturnType<typeof useUpdateNetwork>
  onNavigate?: (section: SettingsSection) => void
}) {
  useTranslation()
  const webSecurity = useContext(WebInstanceSecurityContext)
  const instance = useInstanceSettings()
  const customProxyDisallowed = webSecurity !== null && !instance.data?.allowCustomProxies
  const queryClient = useQueryClient()
  const [mode, setMode] = useState<DefaultNetworkRoute['kind']>(route.kind)
  const [proxyKind, setProxyKind] = useState<ProxyKind>(
    route.kind === 'custom' ? route.proxyKind : 'socks5',
  )
  const [host, setHost] = useState(route.kind === 'custom' ? route.host : '')
  const [port, setPort] = useState(route.kind === 'custom' ? String(route.port) : '')
  const [username, setUsername] = useState(route.kind === 'custom' ? route.username : '')
  const [imageProxyDns, setImageProxyDns] = useState(
    route.kind === 'custom' ? route.imageProxyDns : false,
  )
  const [lastRoute, setLastRoute] = useState(route)
  const [pwVersion, setPwVersion] = useState(0)
  if (route !== lastRoute) {
    setLastRoute(route)
    setMode(route.kind)
    if (route.kind === 'custom') {
      setProxyKind(route.proxyKind)
      setHost(route.host)
      setPort(String(route.port))
      setUsername(route.username)
      setImageProxyDns(route.imageProxyDns)
    }
  }

  const passwordState = useQuery({
    queryKey: networkKeys.proxyPassword(),
    queryFn: () => client.networkProxyPassword(),
    enabled: mode === 'custom' && !customProxyDisallowed,
  })
  const publishPassword = (next: NetworkProxyPasswordState) =>
    queryClient.setQueryData(networkKeys.proxyPassword(), next)

  const modes: Record<DefaultNetworkRoute['kind'], string> = {
    system: t('settings:networkModeSystem'),
    direct: t('settings:networkModeDirect'),
    custom: t('settings:networkModeCustom'),
  }
  const kinds: Record<ProxyKind, string> = {
    socks5: 'SOCKS5',
    httpConnect: 'HTTP',
  }
  const modeDescription =
    mode === 'system'
      ? webSecurity
        ? t('settings:networkModeSystemDescWeb')
        : t('settings:networkModeSystemDesc')
      : mode === 'direct'
        ? t('settings:networkModeDirectDesc')
        : t('settings:networkModeCustomDesc')

  const portNumber = /^\d{1,5}$/.test(port.trim()) ? Number(port.trim()) : 0
  const complete = host.trim() !== '' && portNumber >= 1 && portNumber <= 65535

  const commit = (next: DefaultRouteEdit) => {
    const kind = next.mode ?? mode
    if (kind === 'system') {
      update.mutate({ route: { kind: 'system' } })
      return
    }
    if (kind === 'direct') {
      update.mutate({ route: { kind: 'direct' } })
      return
    }
    const nextProxyKind = next.proxyKind ?? proxyKind
    const nextHost = (next.host ?? host).trim()
    const nextPortRaw = (next.port ?? port).trim()
    const nextPort = /^\d{1,5}$/.test(nextPortRaw) ? Number(nextPortRaw) : 0
    const nextUsername = (next.username ?? username).trim()
    const nextImageProxyDns = next.imageProxyDns ?? imageProxyDns
    if (nextHost && nextPort >= 1 && nextPort <= 65535) {
      if (
        route.kind === 'custom' &&
        route.proxyKind === nextProxyKind &&
        route.host === nextHost &&
        route.port === nextPort &&
        route.username === nextUsername &&
        route.imageProxyDns === nextImageProxyDns
      ) {
        return
      }
      update.mutate({
        route: {
          kind: 'custom',
          proxyKind: nextProxyKind,
          host: nextHost,
          port: nextPort,
          username: nextUsername,
          imageProxyDns: nextImageProxyDns,
        },
      })
    }
  }

  return (
    <SettingsGroup title={t('settings:networkDefaultTitle')}>
      {webSecurity && instance.isError && (
        <ErrorNotice message={t('settings:webServer.readFailed')} actionLabel={t('settings:retry')}
          onAction={() => void instance.refetch()} actionDisabled={instance.isFetching} />
      )}
      {customProxyDisallowed && instance.data && (
        <div data-settings-notice="" className="flex flex-wrap items-center gap-2 py-2 text-xs text-muted-foreground">
          {t('settings:webCustomProxyDisabledNotice')}
          {onNavigate && (
            <Button size="sm" variant="outline" onClick={() => onNavigate('server')}>{t('settings:webServer.open')}</Button>
          )}
        </div>
      )}
      <SettingsRow
        label={t('settings:networkModeLabel')}
        htmlFor="network.defaultMode"
        description={modeDescription}
        anchor="network.mode"
      >
        <Select
          value={mode}
          items={modes}
          onValueChange={(value: string | null) => {
            if (value !== 'system' && value !== 'direct' && value !== 'custom') return
            if (value === 'custom' && customProxyDisallowed) return
            setMode(value)
            commit({ mode: value })
          }}
        >
          <SelectTrigger id="network.defaultMode" className="w-56">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {Object.entries(modes).map(([value, label]) => (
              <SelectItem
                key={value}
                value={value}
                disabled={value === 'custom' && customProxyDisallowed && route.kind !== 'custom'}
              >
                {label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </SettingsRow>
      {mode === 'custom' && !customProxyDisallowed && (
        <>
          <SettingsRow label={t('settings:translationProxyType')} htmlFor="network.proxyKind" anchor="network.proxyKind">
            <Select
              value={proxyKind}
              items={kinds}
              onValueChange={(value: string | null) => {
                if (value !== 'socks5' && value !== 'httpConnect') return
                setProxyKind(value)
                commit({ proxyKind: value })
              }}
            >
              <SelectTrigger id="network.proxyKind" className="w-56">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(kinds).map(([value, label]) => (
                  <SelectItem key={value} value={value}>
                    {label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </SettingsRow>
          <SettingsRow label={t('settings:translationProxyHost')} htmlFor="network.proxyHost" anchor="network.proxyHost">
            <Input
              id="network.proxyHost"
              className="w-56"
              value={host}
              placeholder="127.0.0.1"
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setHost(event.target.value)}
              onBlur={() => commit({})}
            />
          </SettingsRow>
          <SettingsRow label={t('settings:translationProxyPort')} htmlFor="network.proxyPort" anchor="network.proxyPort">
            <div className="flex flex-col items-end gap-1">
              <Input
                id="network.proxyPort"
                className="w-24"
                inputMode="numeric"
                value={port}
                placeholder="7890"
                autoComplete="off"
                onChange={(event) => setPort(event.target.value)}
                onBlur={() => commit({})}
              />
              {!complete && (
                <p role="alert" className="max-w-56 text-right text-xs text-destructive">
                  {t('settings:translationProxyInvalid')}
                </p>
              )}
            </div>
          </SettingsRow>
          <SettingsRow
            label={t('settings:translationProxyUser')}
            htmlFor="network.proxyUser"
            description={t('settings:translationProxyUserDescription')}
            anchor="network.proxyUser"
          >
            <Input
              id="network.proxyUser"
              className="w-56"
              value={username}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setUsername(event.target.value)}
              onBlur={() => commit({})}
            />
          </SettingsRow>
          <ProxyPasswordFields
            id="network.proxyPassword"
            hasUsername={username.trim() !== ''}
            configured={passwordState.data?.configured ?? false}
            onSave={(value) =>
              client.setNetworkProxyPassword(value).then((next) => {
                publishPassword(next)
                setPwVersion((version) => version + 1)
              })
            }
            onRemove={() =>
              client.removeNetworkProxyPassword().then((next) => {
                publishPassword(next)
                setPwVersion((version) => version + 1)
              })
            }
          />
          <SettingsRow
            label={t('settings:networkImageProxyLabel')}
            htmlFor="network.imageProxyDns"
            description={t('settings:networkImageProxyDesc')}
            anchor="network.imageProxyDns"
          >
            <Switch
              id="network.imageProxyDns"
              checked={imageProxyDns}
              onCheckedChange={(checked) => {
                setImageProxyDns(checked)
                commit({ imageProxyDns: checked })
              }}
            />
          </SettingsRow>
        </>
      )}
      {(mode === 'system' || (mode === 'custom' && !customProxyDisallowed)) && (
        <NetworkRouteTestRows
          buttonId="network.testRoute"
          buttonLabel={
            mode === 'custom'
              ? t('settings:networkTestProxyRun')
              : t('settings:networkTestRun')
          }
          canTest={mode === 'system' || complete}
          resetKey={
            mode === 'system'
              ? 'system'
              : `custom:${proxyKind}:${host.trim()}:${portNumber}:${username.trim()}:${pwVersion}`
          }
          note={t('settings:networkTestMailNote')}
          onTest={() => {
            if (mode === 'system') {
              return client.testNetworkRoute({ kind: 'system' })
            }
            commit({})
            const trimmedUser = username.trim()
            return client.testNetworkRoute({
              kind: 'proxy',
              proxyKind,
              host: host.trim(),
              port: portNumber,
              username: trimmedUser,
              password: trimmedUser
                ? { kind: 'stored', scope: 'network' }
                : { kind: 'none' },
            })
          }}
        />
      )}
      <SettingsSaveError update={update} fields={['route']} />
    </SettingsGroup>
  )
}

function FeaturesRouteGroup({
  client,
  defaultRoute,
  translation,
  updateTranslation,
  onNavigate,
  onOpenAccounts,
}: {
  client: MailxClient
  defaultRoute: DefaultNetworkRoute
  translation: import('@/generated/accounts').TranslationSettings
  updateTranslation: ReturnType<typeof useUpdateTranslation>
  onNavigate?: (section: SettingsSection) => void
  onOpenAccounts?: () => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const accountsQuery = useQuery({
    queryKey: networkKeys.accountsSummary(),
    queryFn: () => client.listAccounts(),
    staleTime: 0,
  })
  const aiState = useAiState(client)
  const syncStatusQuery = useQuery({
    queryKey: e2eeSyncKeys.status(),
    queryFn: () => client.e2eeSyncStatus(),
  })
  const translationPwQuery = useQuery({
    queryKey: translationKeys.proxyPassword(),
    queryFn: () => client.translationProxyPassword(),
    enabled: translation.provider !== AI_PROVIDER && translation.route.kind === 'proxy',
  })
  const [aiError, setAiError] = useState<string | null>(null)
  const [translationPwVersion, setTranslationPwVersion] = useState(0)
  const [aiPwVersion, setAiPwVersion] = useState(0)

  const publishAi = (next: AiState) => queryClient.setQueryData(aiKeys.state(), next)
  const publishTranslationPw = (next: TranslationProxyPasswordState) =>
    queryClient.setQueryData(translationKeys.proxyPassword(), next)

  const remoteAccounts = (accountsQuery.data ?? []).filter(
    (account) => account.authentication.kind !== 'local',
  )
  const customAccountCount = remoteAccounts.filter(
    (account) => account.route.kind !== 'inherit',
  ).length
  const defaultAccountCount = remoteAccounts.length - customAccountCount
  const accountsSummary =
    remoteAccounts.length === 0
      ? t('settings:networkAccountsEmpty')
      : customAccountCount === 0
        ? t('settings:networkAccountsAllDefault', { count: remoteAccounts.length })
        : t('settings:networkAccountsSomeCustom', {
            defaultCount: defaultAccountCount,
            customCount: customAccountCount,
            count: customAccountCount,
          })

  const syncStatus = syncStatusQuery.data
  const syncRouteSummary =
    !syncStatus || syncStatus.phase === 'unconfigured'
      ? t('settings:networkSyncBackupUnconfigured')
      : formatServiceRouteSummary(syncStatus.route, defaultRoute)

  return (
    <SettingsGroup title={t('settings:networkFeaturesTitle')}>
      <SettingsRow
        label={t('settings:networkAccountsLabel')}
        description={accountsSummary}
        anchor="network.accountsRoute"
      >
        {onOpenAccounts && (
          <Button variant="outline" size="sm" onClick={onOpenAccounts}>
            {t('settings:networkAccountsManage')}
          </Button>
        )}
      </SettingsRow>

      {translation.provider === AI_PROVIDER ? (
        <SettingsRow
          label={t('settings:networkTranslationLabel')}
          description={t('settings:networkTranslationUsesAi')}
        >
          <span className="text-xs text-muted-foreground">
            {aiState.data
              ? formatServiceRouteSummary(aiState.data.route, defaultRoute)
              : ''}
          </span>
        </SettingsRow>
      ) : (
        <>
          <ProxyRows
            idPrefix="network.translation"
            anchor="network.translationRoute"
            label={t('settings:networkTranslationLabel')}
            route={translation.route}
            networkDescription={t('settings:translationNetworkDescription')}
            onRouteChange={(next) => updateTranslation.mutate({ route: next })}
            testResetKey={`${translationPwVersion}`}
            onTestProxy={(draft) =>
              client.testNetworkRoute({
                kind: 'proxy',
                proxyKind: draft.proxyKind,
                host: draft.host,
                port: draft.port,
                username: draft.username,
                password: draft.username
                  ? { kind: 'stored', scope: 'translation' }
                  : { kind: 'none' },
              })
            }
            password={(hasUsername) => (
              <ProxyPasswordFields
                id="network.translation.proxyPassword"
                hasUsername={hasUsername}
                configured={translationPwQuery.data?.configured ?? false}
                onSave={(value) =>
                  client.setTranslationProxyPassword(value).then((next) => {
                    publishTranslationPw(next)
                    setTranslationPwVersion((version) => version + 1)
                  })
                }
                onRemove={() =>
                  client.removeTranslationProxyPassword().then((next) => {
                    publishTranslationPw(next)
                    setTranslationPwVersion((version) => version + 1)
                  })
                }
              />
            )}
          />
          <SettingsSaveError update={updateTranslation} fields={['route']} />
        </>
      )}

      {aiState.data && (
        <>
          <ProxyRows
            idPrefix="network.ai"
            anchor="network.aiRoute"
            label={t('settings:networkAiLabel')}
            route={aiState.data.route}
            networkDescription={t('settings:aiNetworkDescription')}
            onRouteChange={(next) => {
              setAiError(null)
              client.aiSetRoute(next).then(publishAi, (error: unknown) => {
                setAiError(errorText(error))
              })
            }}
            testResetKey={`${aiPwVersion}`}
            onTestProxy={(draft) =>
              client.testNetworkRoute({
                kind: 'proxy',
                proxyKind: draft.proxyKind,
                host: draft.host,
                port: draft.port,
                username: draft.username,
                password: draft.username
                  ? { kind: 'stored', scope: 'ai' }
                  : { kind: 'none' },
              })
            }
            password={(hasUsername) => (
              <ProxyPasswordFields
                id="network.ai.proxyPassword"
                hasUsername={hasUsername}
                configured={aiState.data.proxyPasswordSet}
                onSave={(value) =>
                  client.aiSetProxyPassword(value).then((next) => {
                    publishAi(next)
                    setAiPwVersion((version) => version + 1)
                  })
                }
                onRemove={() =>
                  client.aiRemoveProxyPassword().then((next) => {
                    publishAi(next)
                    setAiPwVersion((version) => version + 1)
                  })
                }
              />
            )}
          />
          {aiError && (
            <ErrorNotice message={t('settings:saveFailedTitle')} detail={aiError} />
          )}
        </>
      )}

      <SettingsRow
        label={t('settings:networkSyncBackupLabel')}
        description={syncRouteSummary}
        anchor="network.syncBackupRoute"
      >
        {onNavigate && (
          <Button
            variant="outline"
            size="sm"
            onClick={() => onNavigate('syncBackup')}
          >
            {t('settings:networkSyncBackupOpen')}
          </Button>
        )}
      </SettingsRow>
    </SettingsGroup>
  )
}

function CrossDeviceSyncGroup({ client }: { client: MailxClient }) {
  useTranslation()
  const queryClient = useQueryClient()
  const statusQuery = useQuery({
    queryKey: e2eeSyncKeys.status(),
    queryFn: () => client.e2eeSyncStatus(),
  })
  const [saveError, setSaveError] = useState<string | null>(null)
  const toggleMutation = useMutation({
    mutationFn: async (checked: boolean) => {
      const current = statusQuery.data
      if (!current) return current
      return client.e2eeSyncSaveConfig({
        autoSync: current.autoSync,
        categories: { ...current.categories, networkRoutes: checked },
        backend: backendSummaryToInput(current.backend),
        route: current.route,
        routePassword: { action: 'keep' },
      })
    },
    onSuccess: (next: E2eeSyncStatus | undefined) => {
      setSaveError(null)
      if (next) queryClient.setQueryData(e2eeSyncKeys.status(), next)
    },
    onError: (error: unknown) => {
      setSaveError(errorText(error))
    },
  })

  const status = statusQuery.data
  const configured = Boolean(status && status.phase !== 'unconfigured')

  return (
    <SettingsGroup title={t('settings:networkCrossDeviceTitle')}>
      <SettingsRow
        label={t('settings:syncBackup.catNetworkRoutes')}
        description={
          configured
            ? t('settings:syncBackup.catNetworkRoutesDesc')
            : t('settings:networkCrossDeviceUnconfigured')
        }
        htmlFor="network.syncRoutes"
        anchor="network.syncRoutes"
      >
        <Switch
          id="network.syncRoutes"
          checked={status?.categories.networkRoutes ?? false}
          disabled={!configured || toggleMutation.isPending}
          onCheckedChange={(checked) => toggleMutation.mutate(checked)}
        />
      </SettingsRow>
      {saveError && (
        <ErrorNotice message={t('settings:saveFailedTitle')} detail={saveError} />
      )}
    </SettingsGroup>
  )
}
