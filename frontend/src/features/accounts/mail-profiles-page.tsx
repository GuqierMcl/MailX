import { useLayoutEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, ArrowDown01Icon, ArrowUp01Icon, PencilEdit02Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import { profileShortcutPrefix } from '@/features/mail/profile-shortcuts'
import { SETTINGS_CARD_CLASS, SettingsPage } from '@/features/settings/settings-layout'
import type { Account, MailProfile } from '@/generated/accounts'
import { errorText } from '@/i18n/errors'

export type MailProfilesManager = {
  items: readonly MailProfile[]
  shortcutSlots?: readonly (string | null)[]
  busy: boolean
  onNew: () => void
  onEdit: (id: string) => void
  onReorder: (items: MailProfile[]) => Promise<unknown>
}

export function MailProfilesPage({ accounts, manager }: { accounts: readonly Account[]; manager: MailProfilesManager }) {
  const { t } = useTranslation('profiles')
  const { items, shortcutSlots, busy } = manager
  const [ordering, setOrdering] = useState(false)
  const reordering = ordering && items.length > 1
  const [announcement, setAnnouncement] = useState('')
  const moveButton = useRef<HTMLButtonElement | null>(null)
  // Moving a keyed row can detach the focused button. Keep the keyboard on the same profile.
  useLayoutEffect(() => {
    if (moveButton.current?.isConnected && document.activeElement === document.body) moveButton.current.focus()
    moveButton.current = null
  }, [items])

  const move = async (index: number, offset: -1 | 1, button: HTMLButtonElement) => {
    const destination = index + offset
    if (busy || destination < 0 || destination >= items.length) return
    const next = [...items]
    const item = items[index]
    next.splice(index, 1)
    next.splice(destination, 0, item)
    moveButton.current = button
    try {
      await manager.onReorder(next)
      setAnnouncement(t('position', { name: item.name, position: destination + 1, count: next.length }))
    } catch (cause) {
      toast.error(t('reorderFailed'), { description: errorText(cause) })
    }
  }

  const names = new Set<string>()
  const ambiguous = new Set<string>()
  for (const { displayName } of accounts) {
    if (names.has(displayName)) ambiguous.add(displayName)
    names.add(displayName)
  }

  return (
    <SettingsPage>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-base font-semibold">{t('title')}</h2>
        <div className="flex items-center gap-2">
          {items.length > 1 && <Button type="button" variant="ghost" size="sm" aria-pressed={reordering}
            onClick={() => setOrdering(!reordering)}>{t(reordering ? 'done' : 'reorder')}</Button>}
          <Button type="button" variant="outline" size="sm" disabled={busy || !accounts.length} onClick={manager.onNew}>
            <HugeiconsIcon icon={Add01Icon} aria-hidden />{t('newProfile')}
          </Button>
        </div>
      </div>
      {items.length ? (
        <ul aria-label={t('title')} className={`${SETTINGS_CARD_CLASS} px-1.5 py-1`}>
          {items.map((profile, index) => {
            const members = accounts.filter(({ id }) => profile.accountIds.includes(id))
            const membership = members.map(({ displayName, emailAddress }) => ambiguous.has(displayName) ? emailAddress || displayName : displayName).join(' · ') || t('noAccounts')
            const slot = (shortcutSlots?.indexOf(profile.id) ?? -1) + 1
            const detailId = `profile-summary-${profile.id}`
            const label = <>
              <span aria-hidden className="mx-1 h-6 w-1 shrink-0 rounded-full" style={{ backgroundColor: profile.color }} />
              <span className="min-w-0 flex-1">
                <span className="block text-sm leading-5 font-medium wrap-anywhere">{profile.name}</span>
                <span id={detailId} className="block text-xs leading-4 text-muted-foreground wrap-anywhere">
                  {membership}{shortcutSlots && <span className="sr-only">{' · '}{t('shortcut')} · {slot ? profileShortcutPrefix() + slot : t('noShortcut')}</span>}
                </span>
              </span>
              {slot > 0 && <kbd aria-hidden className="rounded border border-(--settings-divider) px-1.5 py-0.5 font-sans text-xs leading-none whitespace-nowrap text-muted-foreground tabular-nums">
                {profileShortcutPrefix()}{slot}
              </kbd>}
            </>
            return (
              <li key={profile.id} className="relative after:absolute after:inset-x-2.5 after:bottom-0 after:h-px after:bg-(--settings-divider) last:after:hidden">
                {reordering ? (
                  <div className="flex items-center gap-3 px-2.5 py-2">
                    {label}
                    <div className="flex shrink-0 items-center gap-0.5">
                      {([-1, 1] as const).map((offset) => <Button key={offset} type="button" variant="ghost" size="icon-sm"
                        aria-label={t(offset === -1 ? 'moveUp' : 'moveDown', { name: profile.name })}
                        aria-disabled={busy || !items[index + offset]} className="aria-disabled:opacity-35"
                        onClick={(event) => void move(index, offset, event.currentTarget)}>
                        <HugeiconsIcon icon={offset === -1 ? ArrowUp01Icon : ArrowDown01Icon} aria-hidden />
                      </Button>)}
                    </div>
                  </div>
                ) : (
                  <button type="button" aria-label={t('editProfile', { name: profile.name })} aria-describedby={detailId}
                    aria-disabled={busy} onClick={() => { if (!busy) manager.onEdit(profile.id) }}
                    className="flex w-full items-center gap-3 rounded-lg px-2.5 py-2 text-left outline-none hover:bg-foreground/[0.035] focus-visible:bg-foreground/[0.035] focus-visible:ring-2 focus-visible:ring-ring">
                    {label}
                    <HugeiconsIcon icon={PencilEdit02Icon} aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
                  </button>
                )}
              </li>
            )
          })}
        </ul>
      ) : <p className={`${SETTINGS_CARD_CLASS} px-4 py-5 text-sm text-muted-foreground`}>{t('emptyList')}</p>}
      <span role="status" className="sr-only">{announcement}</span>
    </SettingsPage>
  )
}
