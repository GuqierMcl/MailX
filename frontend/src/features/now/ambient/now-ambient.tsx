import { createElement, useEffect, useState } from 'react'
import { usePrefersReducedMotion } from '@/hooks/use-reduced-motion'
import { cn } from '@/lib/utils'
import { DEFAULT_AMBIENT_SCENE_ID, getAmbientScene } from './registry'
import type { AmbientContext, AmbientMode, AmbientSceneDefinition } from './types'

const SWAP_MS = 1200

/**
 * True while the window is hidden, minimised or in the background behind another app.
 * Animations inside the SVG art repaint the whole backdrop on every frame, so the
 * scene holds still whenever nobody is looking at it. Starts as focused and only a
 * `blur` that really leaves the document (not focus moving into a child frame) pauses it.
 */
function useWindowInactive() {
  const [hidden, setHidden] = useState(() => (typeof document !== 'undefined' ? document.hidden : false))
  const [focused, setFocused] = useState(true)
  useEffect(() => {
    if (typeof document === 'undefined') return
    const onVisibility = () => setHidden(document.hidden)
    const onFocus = () => setFocused(true)
    const onBlur = () => setFocused(document.hasFocus())
    document.addEventListener('visibilitychange', onVisibility)
    window.addEventListener('focus', onFocus)
    window.addEventListener('blur', onBlur)
    return () => {
      document.removeEventListener('visibilitychange', onVisibility)
      window.removeEventListener('focus', onFocus)
      window.removeEventListener('blur', onBlur)
    }
  }, [])
  return hidden || !focused
}

type RenderSnapshot = {
  key: string
  definition: AmbientSceneDefinition
  context: AmbientContext
}

/**
 * Generic ambient backdrop host for the Now page and onboarding stage.
 * Owns lifecycle concerns (mode, reduced-motion, hidden / unfocused pause, dimming,
 * narrow-viewport softening, and 1.2s cross-fades) while delegating visual
 * rendering to the registered `AmbientSceneDefinition`.
 */
export function NowAmbient({
  context,
  scene = DEFAULT_AMBIENT_SCENE_ID,
  mode = 'full',
  dimmed = false,
}: {
  context: AmbientContext
  /** Registered scene id or an explicit scene definition. */
  scene?: string | AmbientSceneDefinition
  mode?: AmbientMode
  /** Softly recedes while the AI conversation covers the page, keeping long text crisp. */
  dimmed?: boolean
}) {
  const reduced = usePrefersReducedMotion()
  const inactive = useWindowInactive()
  const definition = typeof scene === 'string' ? getAmbientScene(scene) : scene
  const resolvedSceneId = definition.resolveSceneId ? definition.resolveSceneId(context) : definition.id
  const activeOccasionKey = definition.activeOccasionKey ? definition.activeOccasionKey(context) : null
  const transitionKey = `${definition.group}|${resolvedSceneId}|${definition.transitionKey(context)}`

  const [current, setCurrent] = useState<RenderSnapshot>(() => ({
    key: transitionKey,
    definition,
    context,
  }))
  const [previous, setPrevious] = useState<RenderSnapshot | null>(null)

  const suppressCrossFade = mode === 'off' || reduced

  if (transitionKey !== current.key) {
    setPrevious(suppressCrossFade ? null : current)
    setCurrent({ key: transitionKey, definition, context })
  } else if (definition !== current.definition || context !== current.context) {
    setCurrent({ key: transitionKey, definition, context })
  }
  if (suppressCrossFade && previous !== null) {
    setPrevious(null)
  }

  useEffect(() => {
    if (previous === null) return
    const timer = setTimeout(() => setPrevious(null), SWAP_MS)
    return () => clearTimeout(timer)
  }, [previous])

  const animate = mode === 'full' && !reduced
  const paused = !animate || inactive || dimmed

  if (mode === 'off') {
    return (
      <div
        aria-hidden
        data-slot="now-ambient"
        data-segment={context.segment}
        data-scene={resolvedSceneId}
        data-mode="off"
        className="pointer-events-none absolute inset-0 overflow-hidden [contain:strict]"
      />
    )
  }

  const dimOnNarrow = Boolean(definition.capabilities?.dimOnNarrow)
  const prevDimOnNarrow = Boolean(previous?.definition.capabilities?.dimOnNarrow)

  return (
    <div
      aria-hidden
      data-slot="now-ambient"
      data-segment={context.segment}
      data-scene={resolvedSceneId}
      data-mode={mode}
      data-occasion={activeOccasionKey ?? undefined}
      data-paused={paused ? 'true' : undefined}
      data-dimmed={dimmed ? 'true' : undefined}
      className={cn(
        'pointer-events-none absolute inset-0 overflow-hidden transition-opacity duration-300 ease-out [contain:strict] motion-reduce:transition-none',
        !reduced && 'now-ambient-enter',
        dimmed && 'opacity-25',
      )}
    >
      {/* Outgoing scene during a smooth cross-fade; unmounted once the swap ends. */}
      {previous && !reduced && (
        <div
          key={`prev-${previous.key}`}
          data-slot="now-ambient-outgoing"
          className={cn(
            'animate-now-text-out absolute inset-0 [animation-duration:1200ms]',
            prevDimOnNarrow && 'opacity-55 transition-opacity duration-300 motion-reduce:transition-none sm:opacity-100',
          )}
        >
          {createElement(previous.definition.render, { context: previous.context, animate: false })}
        </div>
      )}

      {/* Active scene. */}
      <div
        key={`cur-${current.key}`}
        data-slot="now-ambient-active"
        className={cn(
          'absolute inset-0',
          dimOnNarrow && 'opacity-55 transition-opacity duration-300 motion-reduce:transition-none sm:opacity-100',
          previous && !reduced && 'animate-now-text-in [animation-duration:1200ms]',
        )}
      >
        {createElement(definition.render, { context, animate })}
      </div>
    </div>
  )
}
