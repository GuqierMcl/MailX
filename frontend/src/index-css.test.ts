import { describe, expect, it } from 'vitest'
import css from './index.css?raw'
import main from './main.tsx?raw'

/** The single block that restores glyph weight on 1x macOS screens. */
const densityRule = css.match(/@media \(min-resolution: 1dppx\) and \(max-resolution: 1\.5dppx\) \{[\s\S]*?\n\}/)?.[0] ?? ''
const emValues = [...densityRule.matchAll(/-webkit-text-stroke:\s*([\d.]+)em/g)].map((match) => Number(match[1]))
const windowsLowDpiRule = css.match(/@media \(min-resolution: 1dppx\) and \(max-resolution: 1\.3dppx\) \{[\s\S]*?\n\}/)?.[0] ?? ''
const baseLayer = css.match(/@layer base \{[\s\S]*?(?:\}\}|\n\})/)?.[0] ?? ''

describe('text weight at 1x', () => {
  // Grayscale smoothing is kept at every density: gating it by density made text
  // flash bolder after each fade-in, because animated layers skip stem darkening.
  it('keeps one smoothing mode for every screen density', () => {
    expect(css.match(/-webkit-font-smoothing:\s*antialiased/g)).toHaveLength(1)
    expect(densityRule).not.toContain('font-smoothing')
    expect(windowsLowDpiRule).not.toContain('font-smoothing')
  })

  it('compensates the weight macOS drops, and only for its 1x screens', () => {
    // Each text element, not the root: `em` and `currentColor` resolve where they
    // are declared, so a root rule outlines white-on-dark text in black.
    expect(densityRule).toMatch(/:root\[data-os='macos'\] \* \{ -webkit-text-stroke: [\d.]+em currentColor; \}/)
    expect(densityRule).toContain("[data-os='macos'].dark *")
    // White on a dark surface loses more of the darkening, so it needs more stroke.
    expect(emValues).toHaveLength(2)
    expect(emValues[1]).toBeGreaterThan(emValues[0])
    expect(emValues.every((value) => value > 0 && value < 0.05)).toBe(true)
  })

  it('keeps ClearType hinting on Windows low-DPI screens without text-stroke', () => {
    expect(css).toMatch(/:root\[data-os='windows'\] \{\s*--app-font-sans: "Inter Variable", "Microsoft YaHei UI"/)
    expect(windowsLowDpiRule).not.toContain('-webkit-text-stroke')
    expect(windowsLowDpiRule).toContain(":root[data-os='windows'] { --muted-foreground:")
    expect(windowsLowDpiRule).toContain(":root[data-os='windows'].dark { --muted-foreground:")
  })

  it('sets the attribute for the desktop shell before any text is painted', () => {
    expect(main).toMatch(/if \(host === 'desktop'\) document\.documentElement\.setAttribute\('data-os', os\)/)
    expect(main).toMatch(/import \{[^}]*\bos\b[^}]*\} from '\.\/lib\/host'/)
  })
})

describe('text selection policy', () => {
  // UI chrome must not turn blue when a control is clicked twice, while content
  // and diagnostic data have to stay copyable. The base layer disables selection
  // for everything; components opt back in per element.
  it('turns selection off for the interface at the base layer', () => {
    expect(baseLayer).toMatch(/html \{\s*-webkit-user-select: none;\s*user-select: none;\}/)
  })

  it('keeps form controls and editable regions selectable', () => {
    expect(baseLayer).toMatch(/input,\s*textarea,\s*select,\s*\[contenteditable\]:not\(\[contenteditable='false'\]\) \{\s*-webkit-user-select: text;\s*user-select: text;\}/)
  })

  it('keeps alerts and code selectable without a per-component opt-in', () => {
    expect(baseLayer).toMatch(/\[role='alert'\],\s*code,\s*pre \{\s*-webkit-user-select: text;\s*user-select: text;\}/)
  })
})

describe('mail row swipe surface', () => {
  // A 3D transform kept on every idle row gave each visible row a GPU layer of its own.
  it('leaves idle rows untransformed', () => {
    const idle = css.match(/\.mail-row\[data-swipe-id\] > \.mail-row-surface \{[^}]*\}/)?.[0] ?? ''
    expect(idle).toContain('background: var(--row-backing)')
    expect(idle).not.toContain('transform')
  })

  it('moves the surface while a swipe tracks, settles back or shows its action', () => {
    expect(css).toMatch(/\.mail-row\[data-swipe-id\]:is\(\[data-swiping\], \[data-swipe-side\]\) > \.mail-row-surface \{\s*transform: translate3d\(var\(--swipe-offset, 0px\), 0, 0\);\s*\}/)
    // Only the release animates, and only for people who have not asked for reduced motion.
    expect(css).toMatch(/@media \(prefers-reduced-motion: no-preference\) \{\s*\.mail-row\[data-swipe-side\]:not\(\[data-swiping\]\) > \.mail-row-surface \{\s*transition: transform 140ms ease-out;\s*\}\s*\}/)
  })
})
