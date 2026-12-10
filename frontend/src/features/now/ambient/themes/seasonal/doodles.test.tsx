import { render } from '@/test/render'
import { describe, expect, it } from 'vitest'
import { REGIONAL_HOLIDAYS, SOLAR_TERMS } from '../../occasions'
import type { AmbientOccasion } from '../../types'
import { resolveOccasionSpec } from './doodle-specs'
import { OccasionDoodleArt } from './doodles'

describe('occasion doodles', () => {
  it('provides a dedicated minimalist doodle spec for all 24 solar terms and all regional holidays', () => {
    for (const term of SOLAR_TERMS) {
      const occasion: AmbientOccasion = { kind: 'solarTerm', term }
      const spec = resolveOccasionSpec(occasion)
      expect(spec.key).toBe(`solarTerm:${term}`)
      const { container, unmount } = render(
        <OccasionDoodleArt occasion={occasion} segment="morning" animate={false} />,
      )
      const svg = container.querySelector('[data-slot="now-ambient-svg"]')
      expect(svg).toHaveAttribute('data-scene', 'seasonal')
      expect(svg).toHaveAttribute('data-occasion', `solarTerm:${term}`)
      expect(svg).toHaveAttribute('data-motif', spec.motif)
      expect(container.querySelector('[class*="now-ambient-"]')).toBeNull()
      unmount()
    }

    for (const holiday of REGIONAL_HOLIDAYS) {
      const occasion: AmbientOccasion = { kind: 'holiday', holiday }
      const spec = resolveOccasionSpec(occasion)
      expect(spec.key).toBe(`holiday:${holiday}`)
      const { container, unmount } = render(
        <OccasionDoodleArt occasion={occasion} segment="evening" animate={false} />,
      )
      const svg = container.querySelector('[data-slot="now-ambient-svg"]')
      expect(svg).toHaveAttribute('data-scene', 'seasonal')
      expect(svg).toHaveAttribute('data-occasion', `holiday:${holiday}`)
      expect(svg).toHaveAttribute('data-motif', spec.motif)
      expect(container.querySelector('[class*="now-ambient-"]')).toBeNull()
      unmount()
    }
  })

  it('maps key Chinese festivals and solar terms to their distinctive motifs', () => {
    expect(resolveOccasionSpec({ kind: 'solarTerm', term: 'dahan' }).motif).toBe('plumSnow')
    expect(resolveOccasionSpec({ kind: 'holiday', holiday: 'springFestival' }).motif).toBe('redLantern')
    expect(resolveOccasionSpec({ kind: 'holiday', holiday: 'midAutumn' }).motif).toBe('midAutumnMoon')
  })
})
