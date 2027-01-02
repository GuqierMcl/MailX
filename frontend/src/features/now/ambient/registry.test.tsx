import { act, fireEvent, render } from '@/test/render'
import { useId } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { buildAmbientContext } from './context'
import { AMBIENT_IDLE_MS, NowAmbient } from './now-ambient'
import { NOW_AMBIENT_SCENE_KEY, readNowAmbientScene, writeNowAmbientScene } from './preference'
import {
  AMBIENT_GROUPS,
  AMBIENT_SCENES,
  DEFAULT_AMBIENT_SCENE_ID,
  getAmbientScene,
  resolveOnboardingScene,
  scenesInGroup,
} from './registry'
import { resolveClassicScene } from './themes/classic'
import { resolveGlowScene } from './themes/glow'
import type { AmbientSceneDefinition } from './types'

afterEach(() => {
  localStorage.clear()
  vi.useRealTimers()
})

describe('ambient registry & preferences', () => {
  it('registers unique scene ids and valid group memberships', () => {
    const groupIds = new Set(AMBIENT_GROUPS.map((group) => group.id))
    const sceneIds = AMBIENT_SCENES.map((scene) => scene.id)
    expect(new Set(sceneIds).size).toBe(sceneIds.length)
    for (const scene of AMBIENT_SCENES) {
      expect(groupIds.has(scene.group)).toBe(true)
    }
    for (const group of AMBIENT_GROUPS) {
      expect(scenesInGroup(group.id).length).toBeGreaterThan(0)
    }
  })

  it('preserves every registered scene preference and falls back on unknown ids', () => {
    for (const scene of AMBIENT_SCENES) {
      writeNowAmbientScene(scene.id)
      expect(readNowAmbientScene()).toBe(scene.id)
    }

    localStorage.setItem(NOW_AMBIENT_SCENE_KEY, 'unknown-future-scene')
    expect(readNowAmbientScene()).toBe(DEFAULT_AMBIENT_SCENE_ID)
    expect(getAmbientScene('unknown-future-scene').id).toBe(DEFAULT_AMBIENT_SCENE_ID)
  })

  it('resolves classic auto scene by day segment while keeping explicit scenes intact', () => {
    expect(resolveClassicScene('earlyMorning')).toBe('peaks')
    expect(resolveClassicScene('morning')).toBe('window')
    expect(resolveClassicScene('evening')).toBe('sea')
    expect(resolveClassicScene('night')).toBe('orbit')

    const nightCtx = buildAmbientContext(new Date('2026-01-20T14:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    expect(getAmbientScene('auto').resolveSceneId?.(nightCtx)).toBe('orbit')
    expect(getAmbientScene('peaks').resolveSceneId).toBeUndefined()
    expect(getAmbientScene('seasonal').resolveSceneId).toBeUndefined()
  })

  it('resolves glow auto scene across all six day segments', () => {
    expect(resolveGlowScene('earlyMorning')).toBe('glowDawn')
    expect(resolveGlowScene('morning')).toBe('glowMorning')
    expect(resolveGlowScene('noon')).toBe('glowNoon')
    expect(resolveGlowScene('afternoon')).toBe('glowAfternoon')
    expect(resolveGlowScene('evening')).toBe('glowDusk')
    expect(resolveGlowScene('night')).toBe('glowNight')

    const nightCtx = buildAmbientContext(new Date('2026-01-20T14:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    expect(getAmbientScene('glow').resolveSceneId?.(nightCtx)).toBe('glowNight')
    expect(getAmbientScene('glowDusk').resolveSceneId).toBeUndefined()
  })

  it('uses scene capabilities to decide onboarding eligibility instead of hardcoded lists', () => {
    for (const scene of scenesInGroup('classic')) {
      expect(resolveOnboardingScene(scene.id).id).toBe(scene.id)
    }
    for (const scene of scenesInGroup('glow')) {
      expect(resolveOnboardingScene(scene.id).id).toBe(scene.id)
    }
    for (const scene of scenesInGroup('seasonal')) {
      expect(resolveOnboardingScene(scene.id).id).toBe(DEFAULT_AMBIENT_SCENE_ID)
    }
  })

  it('mounts custom scenes as real React components so hooks inside render work safely across transitions', () => {
    const HookedScene: AmbientSceneDefinition['render'] = ({ context, animate }) => {
      const uid = useId()
      return (
        <div
          data-testid="custom-ink-art"
          data-uid={uid}
          data-region={context.region}
          data-season={context.season}
          data-hemisphere={context.hemisphere}
          data-animate={String(animate)}
        />
      )
    }

    const customScene: AmbientSceneDefinition = {
      id: 'custom-ink',
      group: 'custom',
      label: () => 'Custom Ink',
      activeOccasionKey: (ctx) => ctx.occasionKey,
      transitionKey: (ctx) => `${ctx.season}:${ctx.segment}`,
      render: HookedScene,
    }

    const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    const { getByTestId, container, rerender } = render(
      <NowAmbient context={ctx} scene={customScene} mode="full" />,
    )

    const host = container.querySelector('[data-slot="now-ambient"]')
    expect(host).toHaveAttribute('data-scene', 'custom-ink')
    expect(host).toHaveAttribute('data-occasion', 'solarTerm:dahan')
    expect(getByTestId('custom-ink-art')).toHaveAttribute('data-region', 'CN')
    expect(getByTestId('custom-ink-art')).toHaveAttribute('data-season', 'winter')
    expect(getByTestId('custom-ink-art')).toHaveAttribute('data-hemisphere', 'north')

    // Switching from a hook-using custom scene to a built-in scene must not trigger hook-count errors.
    rerender(<NowAmbient context={ctx} scene="seasonal" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient"]')).toHaveAttribute('data-scene', 'seasonal')
  })
})

describe('NowAmbient lifecycle', () => {
  it('avoids a redundant cross-fade when switching between auto and its active classic scene', () => {
    const nightCtx = buildAmbientContext(new Date('2026-01-20T14:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    const { container, rerender } = render(<NowAmbient context={nightCtx} scene="auto" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient"]')).toHaveAttribute('data-scene', 'orbit')
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).toBeNull()

    rerender(<NowAmbient context={nightCtx} scene="orbit" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).toBeNull()
  })

  it('avoids a redundant cross-fade between dynamic glow and its active fixed glow scene, and toggles animated vs static layers', () => {
    const nightCtx = buildAmbientContext(new Date('2026-01-20T14:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    const { container, rerender } = render(<NowAmbient context={nightCtx} scene="glow" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient"]')).toHaveAttribute('data-scene', 'glowNight')
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).toBeNull()
    expect(container.querySelectorAll('[data-slot="now-ambient-glow-layer"]').length).toBe(3)
    expect(container.querySelector('[data-slot="now-ambient-glow-static"]')).toBeNull()

    rerender(<NowAmbient context={nightCtx} scene="glowNight" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).toBeNull()

    rerender(<NowAmbient context={nightCtx} scene="glowNight" mode="static" />)
    expect(container.querySelectorAll('[data-slot="now-ambient-glow-layer"]').length).toBe(0)
    expect(container.querySelector('[data-slot="now-ambient-glow-static"]')).not.toBeNull()
  })

  it('cross-fades on scene change, cleans up after 1200ms, and suppresses cross-fades while off', () => {
    vi.useFakeTimers()
    const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    const { container, rerender } = render(<NowAmbient context={ctx} scene="peaks" mode="full" />)

    rerender(<NowAmbient context={ctx} scene="seasonal" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).not.toBeNull()

    act(() => { vi.advanceTimersByTime(1200) })
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).toBeNull()

    // Changing scene while mode="off" must not produce a ghost cross-fade when turned back on.
    rerender(<NowAmbient context={ctx} scene="seasonal" mode="off" />)
    rerender(<NowAmbient context={ctx} scene="sea" mode="off" />)
    rerender(<NowAmbient context={ctx} scene="sea" mode="full" />)
    expect(container.querySelector('[data-slot="now-ambient-outgoing"]')).toBeNull()
  })

  it('pauses animations when dimmed or static', () => {
    const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
    const { container, rerender } = render(<NowAmbient context={ctx} scene="peaks" mode="full" dimmed />)
    const host = container.querySelector('[data-slot="now-ambient"]')
    expect(host).toHaveAttribute('data-dimmed', 'true')
    expect(host).toHaveAttribute('data-paused', 'true')

    rerender(<NowAmbient context={ctx} scene="peaks" mode="static" dimmed={false} />)
    expect(container.querySelector('[data-slot="now-ambient"]')).toHaveAttribute('data-paused', 'true')
  })

  it('pauses while the window is in the background and resumes when it is focused again', () => {
    const hasFocus = vi.spyOn(document, 'hasFocus')
    try {
      const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
      const { container } = render(<NowAmbient context={ctx} scene="peaks" mode="full" />)
      const host = () => container.querySelector('[data-slot="now-ambient"]')
      expect(host()).not.toHaveAttribute('data-paused')

      hasFocus.mockReturnValue(false)
      act(() => { window.dispatchEvent(new Event('blur')) })
      expect(host()).toHaveAttribute('data-paused', 'true')

      hasFocus.mockReturnValue(true)
      act(() => { window.dispatchEvent(new Event('focus')) })
      expect(host()).not.toHaveAttribute('data-paused')
    } finally {
      hasFocus.mockRestore()
    }
  })

  it('keeps playing when focus only moves into a child frame', () => {
    const hasFocus = vi.spyOn(document, 'hasFocus').mockReturnValue(true)
    try {
      const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
      const { container } = render(<NowAmbient context={ctx} scene="peaks" mode="full" />)
      act(() => { window.dispatchEvent(new Event('blur')) })
      expect(container.querySelector('[data-slot="now-ambient"]')).not.toHaveAttribute('data-paused')
    } finally {
      hasFocus.mockRestore()
    }
  })

  it('pauses while the document is hidden', () => {
    let hidden = false
    const descriptor = vi.spyOn(document, 'hidden', 'get').mockImplementation(() => hidden)
    try {
      const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
      const { container } = render(<NowAmbient context={ctx} scene="peaks" mode="full" />)
      const host = () => container.querySelector('[data-slot="now-ambient"]')
      expect(host()).not.toHaveAttribute('data-paused')

      hidden = true
      act(() => { document.dispatchEvent(new Event('visibilitychange')) })
      expect(host()).toHaveAttribute('data-paused', 'true')

      hidden = false
      act(() => { document.dispatchEvent(new Event('visibilitychange')) })
      expect(host()).not.toHaveAttribute('data-paused')
    } finally {
      descriptor.mockRestore()
    }
  })

  describe('when nobody uses the focused window', () => {
    const renderPlaying = () => {
      vi.useFakeTimers()
      const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
      const { container } = render(<NowAmbient context={ctx} scene="peaks" mode="full" />)
      return () => container.querySelector('[data-slot="now-ambient"]')
    }
    const wait = (ms: number) => act(() => { vi.advanceTimersByTime(ms) })

    it('pauses after a while', () => {
      const host = renderPlaying()
      wait(AMBIENT_IDLE_MS - 1)
      expect(host()).not.toHaveAttribute('data-paused')
      wait(1)
      expect(host()).toHaveAttribute('data-paused', 'true')
    })

    it('keeps playing while there is input', () => {
      const host = renderPlaying()
      wait(AMBIENT_IDLE_MS - 1000)
      fireEvent.keyDown(window, { key: 'j' })
      wait(AMBIENT_IDLE_MS - 1000)
      expect(host()).not.toHaveAttribute('data-paused')
      wait(1000)
      expect(host()).toHaveAttribute('data-paused', 'true')
    })

    it.each([
      ['pointer move', () => fireEvent(window, new MouseEvent('pointermove', { screenX: 5, screenY: 5 }))],
      ['press', () => fireEvent.pointerDown(window)],
      ['wheel', () => fireEvent.wheel(window)],
      ['key', () => fireEvent.keyDown(window, { key: 'j' })],
      ['window focus', () => fireEvent.focus(window)],
    ])('resumes on %s and pauses again later', (_, input) => {
      const host = renderPlaying()
      wait(AMBIENT_IDLE_MS)
      expect(host()).toHaveAttribute('data-paused', 'true')
      input()
      expect(host()).not.toHaveAttribute('data-paused')
      wait(AMBIENT_IDLE_MS)
      expect(host()).toHaveAttribute('data-paused', 'true')
    })

    it('ignores repeated moves of a resting pointer', () => {
      const host = renderPlaying()
      const move = () => fireEvent(window, new MouseEvent('pointermove', { screenX: 5, screenY: 5 }))
      move()
      wait(AMBIENT_IDLE_MS)
      move()
      expect(host()).toHaveAttribute('data-paused', 'true')
    })

    it('resets idle state when animation mode is toggled off and back on', () => {
      vi.useFakeTimers()
      const ctx = buildAmbientContext(new Date('2026-01-20T04:00:00Z'), 'zh-CN', 'Asia/Shanghai')
      const { container, rerender } = render(<NowAmbient context={ctx} scene="peaks" mode="full" />)
      const host = () => container.querySelector('[data-slot="now-ambient"]')

      wait(AMBIENT_IDLE_MS)
      expect(host()).toHaveAttribute('data-paused', 'true')

      rerender(<NowAmbient context={ctx} scene="peaks" mode="static" />)
      expect(host()).toHaveAttribute('data-paused', 'true')

      rerender(<NowAmbient context={ctx} scene="peaks" mode="full" />)
      expect(host()).not.toHaveAttribute('data-paused')

      wait(AMBIENT_IDLE_MS - 1000)
      fireEvent.keyDown(window, { key: 'j' })
      wait(AMBIENT_IDLE_MS - 1000)
      expect(host()).not.toHaveAttribute('data-paused')

      wait(1000)
      expect(host()).toHaveAttribute('data-paused', 'true')
    })

    it('resumes when returning from a hidden document without a focus event', () => {
      let hidden = false
      const descriptor = vi.spyOn(document, 'hidden', 'get').mockImplementation(() => hidden)
      try {
        const host = renderPlaying()
        wait(AMBIENT_IDLE_MS)
        expect(host()).toHaveAttribute('data-paused', 'true')

        hidden = true
        act(() => { document.dispatchEvent(new Event('visibilitychange')) })
        wait(AMBIENT_IDLE_MS)
        expect(host()).toHaveAttribute('data-paused', 'true')

        hidden = false
        act(() => { document.dispatchEvent(new Event('visibilitychange')) })
        expect(host()).not.toHaveAttribute('data-paused')

        wait(AMBIENT_IDLE_MS)
        expect(host()).toHaveAttribute('data-paused', 'true')
      } finally {
        descriptor.mockRestore()
      }
    })

    it('resumes on clientX/clientY pointer moves while ignoring repeated stationary coordinates', () => {
      const host = renderPlaying()
      const move = () => fireEvent(window, new MouseEvent('pointermove', { clientX: 12, clientY: 24 }))

      wait(AMBIENT_IDLE_MS)
      expect(host()).toHaveAttribute('data-paused', 'true')

      move()
      expect(host()).not.toHaveAttribute('data-paused')

      wait(AMBIENT_IDLE_MS)
      expect(host()).toHaveAttribute('data-paused', 'true')

      move()
      expect(host()).toHaveAttribute('data-paused', 'true')
    })
  })
})
