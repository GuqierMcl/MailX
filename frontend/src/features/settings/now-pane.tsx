import { createElement, useEffect, useId, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { DragDropProvider } from '@dnd-kit/react'
import { isSortable, useSortable } from '@dnd-kit/react/sortable'
import { Accessibility } from '@dnd-kit/dom'
import { OptimisticSortingPlugin } from '@dnd-kit/dom/sortable'
import { move } from '@dnd-kit/helpers'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, ArrowUp01Icon, DragDropVerticalIcon } from '@hugeicons/core-free-icons'
import { Radio } from '@base-ui/react/radio'
import { RadioGroup } from '@base-ui/react/radio-group'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import type { NowArrangement, NowSettings } from '@/generated/accounts'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'
import type { MailxClient } from '@/lib/mailx-client'
import { fixedOrder } from '@/features/now/modules/arrange'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { HIDEABLE_MODULES, moduleById } from '@/features/now/modules/registry'
import type { NowModuleId } from '@/features/now/modules/types'
import { useAmbientContext } from '@/features/now/ambient/context'
import { useFestiveCeremonyEnabled } from '@/features/ceremony/preference'
import { useNowAmbientMode, useNowAmbientScene } from '@/features/now/ambient/preference'
import { AMBIENT_GROUPS, scenesInGroup } from '@/features/now/ambient/registry'
import type { AmbientMode } from '@/features/now/ambient/types'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateNow } from './settings-queries'

const controlledSorting: NonNullable<Parameters<typeof useSortable>[0]['plugins']> =
  (defaults) => defaults.filter((plugin) => plugin !== OptimisticSortingPlugin)

const title = (id: string) => moduleById(id as NowModuleId).title()

/** Settings → Now: how the page arranges its modules and which ones it shows. */
export function NowPane({ client }: { client: MailxClient }) {
  useTranslation()
  const settings = useSettings(client)
  if (settings.isPending) {
    return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5 text-muted-foreground" /></div></Delayed>
  }
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />
  return (
    <SettingsPage>
      <AmbientGroup client={client} />
      <NowGroup client={client} now={settings.data.settings.now} />
    </SettingsPage>
  )
}

function AmbientGroup({ client }: { client: MailxClient }) {
  const context = useAmbientContext()
  const [mode, setMode] = useNowAmbientMode()
  const [scene, setScene] = useNowAmbientScene()
  const [ceremonyEnabled, setCeremonyEnabled] = useFestiveCeremonyEnabled()
  const updateNow = useUpdateNow(client)
  const sceneLabelId = useId()
  const options: { value: AmbientMode; label: string }[] = [
    { value: 'full', label: t('settings:nowAmbientFull') },
    { value: 'static', label: t('settings:nowAmbientStatic') },
    { value: 'off', label: t('settings:nowAmbientOff') },
  ]
  return (
    <SettingsGroup title={t('settings:nowAmbientGroup')}>
      <SettingsRow label={t('settings:nowAmbient')} description={t('settings:nowAmbientDescription')} anchor="now.ambient">
        <RadioGroup
          aria-label={t('settings:nowAmbient')}
          value={mode}
          onValueChange={(next) => {
            const nextMode = next as AmbientMode
            setMode(nextMode)
            updateNow.mutate({ ambientMode: nextMode })
          }}
          className="inline-flex rounded-lg bg-muted p-0.5"
        >
          {options.map((option) => (
            <Radio.Root key={option.value} value={option.value}
              className="inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50 data-checked:bg-background data-checked:text-foreground data-checked:shadow-sm">
              {option.label}
            </Radio.Root>
          ))}
        </RadioGroup>
      </SettingsRow>
      {mode !== 'off' && (
        <div role="group" aria-labelledby={sceneLabelId} data-settings-anchor="now.ambientScene" className="flex flex-col gap-2.5 border-t border-(--settings-divider)">
          <div className="flex flex-col gap-0.5">
            <p id={sceneLabelId} className="text-sm font-medium">{t('settings:nowAmbientScene')}</p>
            <p className="text-xs text-muted-foreground">{t('settings:nowAmbientSceneDescription')}</p>
          </div>
          <RadioGroup
            aria-label={t('settings:nowAmbientScene')}
            value={scene}
            onValueChange={(next) => {
              const nextScene = String(next)
              setScene(nextScene)
              updateNow.mutate({ ambientScene: nextScene })
            }}
            className="flex flex-col gap-3"
          >
            {AMBIENT_GROUPS.map((group) => (
              <div key={group.id} className="flex flex-col gap-1.5">
                <p className="text-xs font-medium text-muted-foreground">{group.label()}</p>
                <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-3">
                  {scenesInGroup(group.id).map((item) => {
                    const previewContext = item.previewContext ? item.previewContext(context) : context
                    const badge = item.badge?.(context) ?? null
                    return (
                      <Radio.Root
                        key={item.id}
                        value={item.id}
                        className="group/scene flex flex-col gap-1.5 rounded-xl bg-muted/45 p-1.5 text-left outline-none transition-colors hover:bg-muted/70 focus-visible:ring-2 focus-visible:ring-ring data-checked:bg-muted/80 data-checked:ring-2 data-checked:ring-primary"
                      >
                        <div className="relative h-16 w-full overflow-hidden rounded-lg bg-(--settings-card)">
                          {createElement(item.render, { context: previewContext, animate: false, preview: true })}
                          {badge && (
                            <span className="absolute top-1.5 left-1.5 rounded-full bg-background/85 px-1.5 py-px text-[10px] font-medium text-foreground">
                              {badge}
                            </span>
                          )}
                        </div>
                        <span className="px-1 text-xs font-medium text-muted-foreground group-data-checked/scene:text-foreground">
                          {item.label()}
                        </span>
                      </Radio.Root>
                    )
                  })}
                </div>
              </div>
            ))}
          </RadioGroup>
        </div>
      )}
      <SettingsRow label={t('settings:nowCeremony')} description={t('settings:nowCeremonyDescription')} anchor="now.ceremony">
        <Switch
          aria-label={t('settings:nowCeremony')}
          checked={ceremonyEnabled}
          onCheckedChange={setCeremonyEnabled}
        />
      </SettingsRow>
    </SettingsGroup>
  )
}

function NowGroup({ client, now }: { client: MailxClient; now: NowSettings }) {
  useTranslation()
  const update = useUpdateNow(client)
  const fixed = now.arrangement === 'fixed'
  const ids = HIDEABLE_MODULES.map((module) => module.id)
  const listed = fixed ? fixedOrder(ids, now.order) : ids
  const isDefault = now.arrangement === DEFAULT_NOW.arrangement && now.order.length === 0 && now.hidden.length === 0
  const nameId = useId()

  const show = (id: string, shown: boolean) => {
    const hidden = now.hidden.filter((other) => other !== id)
    update.mutate({ hidden: shown ? hidden : [...hidden, id] })
  }
  /** The new order of the listed modules; ids this version does not know keep their place after them. */
  const reorder = (next: string[]) => update.mutate({ order: [...next, ...now.order.filter((id) => !next.includes(id))] })

  return (
    <SettingsGroup title={t('settings:nowGroup')}>
      <SettingsRow label={t('settings:nowArrangement')} description={t('settings:nowArrangementDescription')} anchor="now.arrangement">
        <ArrangementChoice value={now.arrangement} onChange={(arrangement) => update.mutate({ arrangement })} />
      </SettingsRow>
      <div role="group" aria-labelledby={nameId} data-settings-anchor="now.modules" className="flex flex-col gap-2 border-t border-(--settings-divider)">
        <p id={nameId} className="text-sm font-medium">{t('settings:nowModules')}</p>
        {fixed && <p className="text-xs text-muted-foreground">{t('settings:nowModuleOrderHint')}</p>}
        {fixed
          ? <SortableModules ids={listed} hidden={now.hidden} onShow={show} onReorder={reorder} />
          : (
            <ul className="flex flex-col gap-0.5">
              {listed.map((id) => (
                <li key={id} className="flex items-center gap-2 rounded-lg px-2 py-1.5">
                  <ModuleSwitch id={id} hidden={now.hidden} onShow={show} />
                </li>
              ))}
            </ul>
          )}
      </div>
      <div>
        <Button variant="outline" aria-label={t('settings:nowResetLabel')} disabled={isDefault} onClick={() => update.mutate(DEFAULT_NOW)}>{t('settings:nowReset')}</Button>
      </div>
      <SettingsSaveError update={update} message={t('settings:saveFailed')} />
    </SettingsGroup>
  )
}

function ArrangementChoice({ value, onChange }: { value: NowArrangement; onChange: (arrangement: NowArrangement) => void }) {
  useTranslation()
  const options: { value: NowArrangement; label: string }[] = [
    { value: 'auto', label: t('settings:nowAuto') },
    { value: 'fixed', label: t('settings:nowFixed') },
  ]
  return (
    <RadioGroup aria-label={t('settings:nowArrangement')} value={value} onValueChange={(next) => onChange(next as NowArrangement)}
      className="inline-flex rounded-lg bg-muted p-0.5">
      {options.map((option) => (
        <Radio.Root key={option.value} value={option.value}
          className="inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50 data-checked:bg-background data-checked:text-foreground data-checked:shadow-sm">
          {option.label}
        </Radio.Root>
      ))}
    </RadioGroup>
  )
}

/** The name and its switch; the switch is named by the module, not by the row. */
function ModuleSwitch({ id, hidden, onShow }: { id: string; hidden: string[]; onShow: (id: string, shown: boolean) => void }) {
  const switchId = `now-module-${id}`
  return (
    <>
      <label htmlFor={switchId} className="min-w-0 flex-1 truncate text-sm">{title(id)}</label>
      <Switch id={switchId} checked={!hidden.includes(id)} onCheckedChange={(shown) => onShow(id, shown)} />
    </>
  )
}

/** Drag, or the arrows, to reorder; the library handles pointer and keyboard input and the sorting feedback. */
function SortableModules({ ids, hidden, onShow, onReorder }: { ids: string[]; hidden: string[]; onShow: (id: string, shown: boolean) => void; onReorder: (ids: string[]) => void }) {
  useTranslation()
  const reducedMotion = usePrefersReducedMotion()
  const startedWith = useRef<string[]>([])
  const [preview, setPreview] = useState<string[] | null>(null)
  const displayed = preview ?? ids
  const instructionsId = useId()
  const latest = useRef(ids)
  useEffect(() => { latest.current = ids }, [ids])
  const name = (id: string) => title(id)
  const accessibility = useMemo<NonNullable<ConstructorParameters<typeof Accessibility>[1]>>(() => ({
    screenReaderInstructions: { draggable: t('settings:nowReorderInstructions') },
    announcements: {
      dragstart: ({ operation: { source } }) => source ? t('settings:nowReorderStarted', {
        module: name(String(source.id)), position: isSortable(source) ? source.initialIndex + 1 : 1, count: latest.current.length,
      }) : undefined,
      dragover: ({ operation: { source } }) => source && isSortable(source) ? t('settings:nowReorderMoved', {
        module: name(String(source.id)), position: source.index + 1, count: latest.current.length,
      }) : undefined,
      dragend: ({ operation: { source }, canceled }) => source ? t(canceled ? 'settings:nowReorderCanceled' : 'settings:nowReorderFinished', {
        module: name(String(source.id)), position: isSortable(source) ? source.index + 1 : 1, count: latest.current.length,
      }) : undefined,
    },
  }), [])

  const moveBy = (id: string, offset: number) => {
    const from = ids.indexOf(id)
    const to = from + offset
    if (from < 0 || to < 0 || to >= ids.length) return
    const next = [...ids]
    next.splice(to, 0, next.splice(from, 1)[0])
    onReorder(next)
  }

  return (
    <DragDropProvider
      plugins={(defaults) => defaults.map((plugin) => plugin === Accessibility ? {
        plugin: Accessibility,
        options: accessibility,
      } : plugin)}
      onDragStart={() => { startedWith.current = ids }}
      onDragOver={(event) => setPreview((current) => move(current ?? ids, event))}
      onDragEnd={(event) => {
        // A change of the list from outside (another window) invalidates the drag's indices.
        if (event.canceled || startedWith.current.length !== ids.length || startedWith.current.some((id, index) => id !== ids[index])) {
          setPreview(null)
          return
        }
        const next = preview ?? ids
        if (next.some((id, index) => id !== ids[index])) onReorder(next)
        setPreview(null)
      }}
    >
      <span id={instructionsId} className="sr-only">{t('settings:nowReorderInstructions')}</span>
      <ul className="flex flex-col gap-0.5">
        {displayed.map((id, index) => (
          <SortableRow key={id} id={id} index={index} count={displayed.length} hidden={hidden} instructionsId={instructionsId} reducedMotion={reducedMotion}
            onShow={onShow} onMove={moveBy} />
        ))}
      </ul>
    </DragDropProvider>
  )
}

function SortableRow({ id, index, count, hidden, instructionsId, reducedMotion, onShow, onMove }: {
  id: string; index: number; count: number; hidden: string[]; instructionsId: string; reducedMotion: boolean
  onShow: (id: string, shown: boolean) => void; onMove: (id: string, offset: number) => void
}) {
  const { ref, handleRef, isDragging } = useSortable({ id, index, transition: reducedMotion ? null : undefined, plugins: controlledSorting })
  const module = title(id)
  return (
    <li ref={ref} data-dragging={isDragging} className={cn('flex items-center gap-1 rounded-lg bg-transparent px-1 py-1 data-[dragging=true]:z-10 data-[dragging=true]:bg-(--settings-card) data-[dragging=true]:shadow-md data-[dragging=true]:ring-1 data-[dragging=true]:ring-foreground/10')}>
      <button ref={handleRef} type="button" aria-describedby={instructionsId}
        aria-label={t('settings:nowReorderModule', { module })} aria-roledescription={t('settings:nowReorderRoleDescription')}
        className="flex size-7 shrink-0 touch-none cursor-grab items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 active:cursor-grabbing">
        <HugeiconsIcon icon={DragDropVerticalIcon} className="size-4" aria-hidden />
      </button>
      <ModuleSwitch id={id} hidden={hidden} onShow={onShow} />
      <Button variant="ghost" size="icon-sm" aria-label={t('settings:nowMoveUp', { module })} disabled={index === 0} onClick={() => onMove(id, -1)}>
        <HugeiconsIcon icon={ArrowUp01Icon} />
      </Button>
      <Button variant="ghost" size="icon-sm" aria-label={t('settings:nowMoveDown', { module })} disabled={index === count - 1} onClick={() => onMove(id, 1)}>
        <HugeiconsIcon icon={ArrowDown01Icon} />
      </Button>
    </li>
  )
}
