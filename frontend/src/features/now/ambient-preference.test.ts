import { afterEach, describe, expect, it } from 'vitest'
import {
  AMBIENT_SCENES,
  NOW_AMBIENT_SCENE_KEY,
  isClassicScene,
  readNowAmbientScene,
  resolveAmbientScene,
  writeNowAmbientScene,
} from './ambient-preference'

afterEach(() => {
  localStorage.clear()
})

describe('ambient scene preferences (coexistence & legacy preservation)', () => {
  it('preserves every classic and seasonal scene value without silently resetting legacy settings', () => {
    for (const scene of AMBIENT_SCENES) {
      writeNowAmbientScene(scene)
      expect(readNowAmbientScene()).toBe(scene)
    }

    localStorage.setItem(NOW_AMBIENT_SCENE_KEY, 'unknown-future-scene')
    expect(readNowAmbientScene()).toBe('auto')
  })

  it('resolves classic auto mode by day segment while keeping explicit classic and seasonal scenes intact', () => {
    expect(resolveAmbientScene('auto', 'earlyMorning')).toBe('peaks')
    expect(resolveAmbientScene('auto', 'morning')).toBe('window')
    expect(resolveAmbientScene('auto', 'evening')).toBe('sea')
    expect(resolveAmbientScene('auto', 'night')).toBe('orbit')

    expect(resolveAmbientScene('orbit', 'morning')).toBe('orbit')
    expect(resolveAmbientScene('seasonal', 'night')).toBe('seasonal')
    expect(resolveAmbientScene('winter', 'noon')).toBe('winter')
    expect(resolveAmbientScene('minimal', 'afternoon')).toBe('minimal')
  })

  it('distinguishes classic scenes from seasonal scenes for onboarding fallback', () => {
    expect(isClassicScene('auto')).toBe(true)
    expect(isClassicScene('peaks')).toBe(true)
    expect(isClassicScene('window')).toBe(true)
    expect(isClassicScene('sea')).toBe(true)
    expect(isClassicScene('orbit')).toBe(true)

    expect(isClassicScene('seasonal')).toBe(false)
    expect(isClassicScene('spring')).toBe(false)
    expect(isClassicScene('minimal')).toBe(false)
  })
})
