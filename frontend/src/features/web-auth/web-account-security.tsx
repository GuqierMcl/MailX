import { useCallback, useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { toast } from '@/components/ui/toast'
import {
  createMcpToken,
  fetchTotpStatus,
  listMcpTokens,
  logoutWebSession,
  regenerateTotpRecoveryCodes,
  revokeMcpToken,
  type CreatedMcpToken,
  type McpTokensListResponse,
  type TotpStatusResponse,
  type WebAuthUser,
} from './auth-api'

export function WebRemoteMcpTokens() {
  const { t } = useTranslation('settings')
  const [data, setData] = useState<McpTokensListResponse | null>(null)
  const [loading, setLoading] = useState(true)
  const [tokenName, setTokenName] = useState('')
  const [creating, setCreating] = useState(false)
  const [createdOnce, setCreatedOnce] = useState<CreatedMcpToken | null>(null)
  const [revokingId, setRevokingId] = useState<string | null>(null)

  const reload = useCallback(async () => {
    try {
      const res = await listMcpTokens()
      setData(res)
    } catch {
      // Handled inline when null
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    let active = true
    void listMcpTokens()
      .then((res) => {
        if (active) setData(res)
      })
      .catch(() => undefined)
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [])

  const handleCreate = async () => {
    const trimmed = tokenName.trim()
    if (!trimmed || creating) return
    setCreating(true)
    try {
      const created = await createMcpToken({ name: trimmed, ttlDays: 90 })
      setCreatedOnce(created)
      setTokenName('')
      await reload()
      toast.success(t('webMcpTokenCreated'))
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('mcpActionFailed'))
    } finally {
      setCreating(false)
    }
  }

  const handleRevoke = async (id: string) => {
    if (revokingId) return
    setRevokingId(id)
    try {
      await revokeMcpToken(id)
      if (createdOnce?.item.id === id) {
        setCreatedOnce(null)
      }
      await reload()
      toast.success(t('webMcpTokenRevoked'))
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('mcpActionFailed'))
    } finally {
      setRevokingId(null)
    }
  }

  const copyText = async (value: string) => {
    try {
      await navigator.clipboard.writeText(value)
      toast.success(t('mcpCopied'))
    } catch {
      toast.error(t('mcpCopyFailed'))
    }
  }

  const endpoint = data?.endpoint ?? `${window.location.origin}/mcp`
  const activeTokens = (data?.tokens ?? []).filter((item) => item.revokedAt === null)

  return (
    <div className="flex flex-col gap-3 rounded-lg border border-border/70 bg-card/50 p-4">
      <div className="flex flex-col gap-1">
        <span className="text-sm font-medium">{t('webMcpTokensTitle')}</span>
        <span className="text-xs text-muted-foreground">{t('webMcpTokensHint')}</span>
        <code className="mt-1 rounded bg-muted px-2 py-1 font-mono text-xs select-all">{endpoint}</code>
      </div>

      <div className="flex items-center gap-2">
        <Input
          value={tokenName}
          onChange={(e) => setTokenName(e.target.value)}
          placeholder={t('webMcpTokenNamePlaceholder')}
          className="h-8 flex-1 text-xs"
          maxLength={64}
        />
        <Button
          size="sm"
          disabled={!tokenName.trim() || creating}
          onClick={() => void handleCreate()}
        >
          {creating ? t('mcpAgentWorking') : t('webMcpTokenCreate')}
        </Button>
      </div>

      {createdOnce && (
        <div className="flex flex-col gap-2 rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-xs">
          <span className="font-medium text-foreground">{t('webMcpTokenOnceNotice')}</span>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 break-all rounded bg-background px-2 py-1 font-mono select-all">
              {createdOnce.token}
            </code>
            <Button
              size="sm"
              variant="outline"
              onClick={() => void copyText(createdOnce.token)}
            >
              {t('mcpCopyShort')}
            </Button>
          </div>
          <div className="flex items-center justify-between gap-2 pt-1">
            <span className="text-muted-foreground">{t('webMcpConfigSnippetLabel')}</span>
            <Button
              size="sm"
              variant="outline"
              onClick={() =>
                void copyText(
                  JSON.stringify(
                    {
                      mcpServers: {
                        mailx: {
                          type: 'streamable-http',
                          url: endpoint,
                          headers: {
                            Authorization: `Bearer ${createdOnce.token}`,
                          },
                        },
                      },
                    },
                    null,
                    2,
                  ),
                )
              }
            >
              {t('mcpCopyConfig')}
            </Button>
          </div>
        </div>
      )}

      {loading ? (
        <span className="text-xs text-muted-foreground">{t('mcpAgentsLoading')}</span>
      ) : activeTokens.length === 0 ? (
        <span className="text-xs text-muted-foreground">{t('webMcpTokenEmpty')}</span>
      ) : (
        <ul className="divide-y divide-border/60 rounded-md border border-border/60">
          {activeTokens.map((tok) => (
            <li key={tok.id} className="flex items-center justify-between gap-2 px-3 py-2 text-xs">
              <div className="flex min-w-0 flex-col">
                <span className="truncate font-medium">{tok.name}</span>
                <span className="font-mono text-muted-foreground">{tok.tokenPrefix}…</span>
              </div>
              <Button
                size="sm"
                variant="ghost"
                className="text-destructive hover:text-destructive"
                disabled={revokingId === tok.id}
                onClick={() => void handleRevoke(tok.id)}
              >
                {t('webMcpTokenRevoke')}
              </Button>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}

export function WebAccountButton({
  user,
  oidcProviderName,
  onLoggedOut,
}: {
  user: WebAuthUser
  oidcProviderName?: string | null
  onLoggedOut: () => void
}) {
  const { t } = useTranslation('settings')
  const [open, setOpen] = useState(false)
  const [totpStatus, setTotpStatus] = useState<TotpStatusResponse | null>(null)
  const [newCodes, setNewCodes] = useState<string[] | null>(null)
  const [busy, setBusy] = useState(false)
  const providerLabel = user.provider === 'oidc'
    ? (oidcProviderName?.trim() || 'OIDC')
    : user.provider.toUpperCase()

  useEffect(() => {
    if (!open || !user.totpEnabled) return
    void fetchTotpStatus()
      .then(setTotpStatus)
      .catch(() => undefined)
  }, [open, user.totpEnabled])

  const handleLogout = async () => {
    if (busy) return
    setBusy(true)
    try {
      await logoutWebSession()
      setOpen(false)
      onLoggedOut()
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  const handleRegenerateCodes = async () => {
    if (busy) return
    setBusy(true)
    try {
      const codes = await regenerateTotpRecoveryCodes()
      setNewCodes(codes)
      setTotpStatus({ totpEnabled: true, remainingRecoveryCodes: codes.length })
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t('saveFailed'))
    } finally {
      setBusy(false)
    }
  }

  return (
    <>
      <Button
        variant="ghost"
        size="sm"
        data-window-no-drag=""
        className="h-7 max-w-44 gap-1.5 px-2 text-xs"
        onClick={() => setOpen(true)}
      >
        <span className="inline-flex size-4 shrink-0 items-center justify-center rounded-full bg-primary/15 text-[10px] font-semibold text-primary">
          {(user.displayName || user.email).slice(0, 1).toUpperCase()}
        </span>
        <span className="truncate">{user.displayName || user.email}</span>
      </Button>

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{t('webAccountTitle')}</DialogTitle>
            <DialogDescription>{user.email}</DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-4 py-2">
            <div className="flex items-center justify-between rounded-lg border border-border/70 p-3 text-xs">
              <div className="flex flex-col gap-0.5">
                <span className="font-medium">{user.displayName}</span>
                <span className="text-muted-foreground">
                  {providerLabel} · {user.role}
                </span>
              </div>
              <Button variant="outline" size="sm" disabled={busy} onClick={() => void handleLogout()}>
                {t('webSignOut')}
              </Button>
            </div>

            {user.totpEnabled && (
              <div className="flex flex-col gap-2 rounded-lg border border-border/70 p-3 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex flex-col">
                    <span className="font-medium">{t('webTotpSectionTitle')}</span>
                    {totpStatus && (
                      <span className="text-muted-foreground">
                        {t('webTotpRemainingCodes', { count: totpStatus.remainingRecoveryCodes })}
                      </span>
                    )}
                  </div>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => void handleRegenerateCodes()}
                  >
                    {t('webTotpRegenerate')}
                  </Button>
                </div>
                {newCodes && (
                  <div className="mt-2 grid grid-cols-2 gap-1.5 rounded bg-muted p-2.5 font-mono text-xs select-all">
                    {newCodes.map((code) => (
                      <span key={code}>{code}</span>
                    ))}
                  </div>
                )}
              </div>
            )}

            <WebRemoteMcpTokens />
          </div>
        </DialogContent>
      </Dialog>
    </>
  )
}
