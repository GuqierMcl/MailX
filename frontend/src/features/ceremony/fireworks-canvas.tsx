import { useEffect, useRef } from 'react'
import type { CeremonyPalette } from './types'

type Particle = {
  x: number
  y: number
  r: number
  vx: number
  vy: number
  phase: number
  twinkle: number
  secondary: boolean
  star: boolean
}

type Rocket = {
  x: number
  y: number
  vx: number
  vy: number
  gravity: number
  targetY: number
  age: number
  maxAge: number
  color: string
  palette: readonly string[]
  style: 'willow' | 'peony' | 'crown'
  scale: number
  alphaScale: number
  trail: Array<{ x: number; y: number }>
}

type Spark = {
  x: number
  y: number
  vx: number
  vy: number
  drag: number
  gravity: number
  alpha: number
  alphaScale: number
  decay: number
  size: number
  color: string
  twinkle: boolean
  starTip: boolean
  phase: number
  trail: Array<{ x: number; y: number }>
  maxTrail: number
}

type Flash = {
  x: number
  y: number
  color: string
  radius: number
  alpha: number
}

const MAX_ROCKETS = 4
const MAX_SPARKS = 320
const STARDUST_COUNT = 24

function drawFourPointStar(ctx: CanvasRenderingContext2D, x: number, y: number, size: number) {
  ctx.beginPath()
  ctx.moveTo(x, y - size)
  ctx.quadraticCurveTo(x, y, x + size, y)
  ctx.quadraticCurveTo(x, y, x, y + size)
  ctx.quadraticCurveTo(x, y, x - size, y)
  ctx.quadraticCurveTo(x, y, x, y - size)
  ctx.fill()
}

/**
 * Lightweight, zero-dependency Canvas renderer for drifting stardust and
 * tapered-silk physics fireworks framing the left/right sky flanks.
 *
 * Performance & visual continuity guarantees:
 * - Mounted only while `<CeremonyStage>` is open; completely torn down on exit.
 * - Pausing (`paused: true` on blur/hidden/leaving) stops rAF & salvo timers
 *   WITHOUT clearing the canvas bitmap or resetting simulation state, so exit
 *   fade-outs stay seamless and blur->focus resumes without re-firing salvos.
 * - Clamps DPR <= 2, caps rockets <= 4 & sparks <= 320, avoids `shadowBlur`.
 */
export function CeremonyFireworksCanvas({
  palette,
  fireworks,
  particleDirection,
  paused,
  dark,
}: {
  palette: CeremonyPalette
  fireworks: boolean
  particleDirection: 'down' | 'up'
  paused: boolean
  dark: boolean
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const stateRef = useRef({ palette, fireworks, particleDirection, paused, dark })
  const loopControlRef = useRef<{ start: () => void; stop: () => void } | null>(null)

  useEffect(() => {
    stateRef.current = { palette, fireworks, particleDirection, paused, dark }
  }, [palette, fireworks, particleDirection, paused, dark])

  // Mount-scoped simulation lifecycle (never resets or blanks canvas when `paused` toggles).
  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    let ctx: CanvasRenderingContext2D | null = null
    try {
      ctx = canvas.getContext('2d')
    } catch {
      return
    }
    if (!ctx) return

    let width = 0
    let height = 0
    let particles: Particle[] = []
    let rockets: Rocket[] = []
    let sparks: Spark[] = []
    let flashes: Flash[] = []
    let launchSide = 0
    let nextLaunchAt = 0
    let openingSalvoStarted = false
    let rafId: number | null = null
    let salvoTimers: number[] = []

    const clearSalvos = () => {
      for (const id of salvoTimers) window.clearTimeout(id)
      salvoTimers = []
    }

    const resize = () => {
      const rect = canvas.getBoundingClientRect()
      const nextWidth = rect.width
      const nextHeight = rect.height
      if (nextWidth < 1 || nextHeight < 1) return
      const dpr = Math.min(window.devicePixelRatio || 1, 2)
      const targetW = Math.max(1, Math.floor(nextWidth * dpr))
      const targetH = Math.max(1, Math.floor(nextHeight * dpr))
      width = nextWidth
      height = nextHeight
      if (canvas.width !== targetW || canvas.height !== targetH) {
        canvas.width = targetW
        canvas.height = targetH
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
    }

    const seedParticles = () => {
      const w = Math.max(width, 320)
      const h = Math.max(height, 240)
      const dir = particleDirection === 'up' ? -1 : 1
      particles = Array.from({ length: STARDUST_COUNT }, (_, i) => ({
        x: Math.random() * w,
        y: Math.random() * h,
        r: 1.0 + Math.random() * 1.9,
        vx: (Math.random() - 0.5) * 0.2,
        vy: dir * (0.12 + Math.random() * 0.26),
        phase: Math.random() * Math.PI * 2,
        twinkle: 0.012 + Math.random() * 0.018,
        secondary: i % 3 === 0,
        star: i % 4 === 0,
      }))
    }

    const pickFireworkPalette = () => {
      const cur = stateRef.current
      const list = cur.dark ? cur.palette.fireworks.dark : cur.palette.fireworks.light
      return list[Math.floor(Math.random() * list.length)] ?? ['#d48a1c', '#f6c96c']
    }

    const launchFirework = (preferredSide?: number, depth: 'hero' | 'distant' = 'hero') => {
      if (stateRef.current.paused || !stateRef.current.fireworks) return
      if (width < 120 || height < 120 || rockets.length >= MAX_ROCKETS) return
      const isDistant = depth === 'distant'
      const side = preferredSide !== undefined ? preferredSide : (launchSide++ % 2)
      const targetX = side === 0
        ? width * (0.10 + Math.random() * 0.20)
        : width * (0.70 + Math.random() * 0.20)
      const targetY = height * (isDistant ? (0.15 + Math.random() * 0.20) : (0.18 + Math.random() * 0.25))
      const startX = targetX + (Math.random() - 0.5) * width * 0.07
      const startY = height + 12

      const travelFrames = (isDistant ? 34 : 40) + Math.random() * 12
      const gravity = 0.052
      const vx = (targetX - startX) / travelFrames
      const vy = (targetY - startY - 0.5 * gravity * travelFrames * travelFrames) / travelFrames
      const fwPalette = pickFireworkPalette()
      const roll = Math.random()
      const style: Rocket['style'] = roll < 0.48 ? 'willow' : (roll < 0.80 ? 'peony' : 'crown')

      rockets.push({
        x: startX,
        y: startY,
        vx,
        vy,
        gravity,
        targetY,
        age: 0,
        maxAge: travelFrames,
        color: fwPalette[0] ?? '#d48a1c',
        palette: fwPalette,
        style,
        scale: isDistant ? 0.68 : 1.0,
        alphaScale: isDistant ? 0.58 : 1.0,
        trail: [],
      })
    }

    const explodeRocket = (rocket: Rocket) => {
      const { x, y, palette: fwPalette, style, scale, alphaScale } = rocket
      const isDark = stateRef.current.dark
      flashes.push({
        x,
        y,
        color: fwPalette[0] ?? '#d48a1c',
        radius: (style === 'willow' ? 128 : 104) * scale,
        alpha: (isDark ? 0.24 : 0.14) * alphaScale,
      })

      const budget = Math.max(0, MAX_SPARKS - sparks.length)
      const desired = style === 'crown' ? 28 : style === 'willow' ? 50 : 56
      const count = Math.min(desired, budget)
      const baseSpeed = (style === 'willow' ? 3.55 : style === 'crown' ? 3.9 : 4.25) * scale

      for (let i = 0; i < count; i++) {
        const angle = style === 'crown'
          ? (i / count) * Math.PI * 2 + (Math.random() - 0.5) * 0.05
          : Math.random() * Math.PI * 2
        const speedRatio = style === 'crown'
          ? (0.90 + Math.random() * 0.16)
          : (0.28 + Math.pow(Math.random(), 0.55) * 0.82)
        const speed = baseSpeed * speedRatio
        sparks.push({
          x,
          y,
          vx: Math.cos(angle) * speed,
          vy: Math.sin(angle) * speed,
          drag: style === 'willow' ? 0.964 : 0.954,
          gravity: (style === 'willow' ? 0.052 : 0.034) * scale,
          alpha: 1,
          alphaScale,
          decay: style === 'willow' ? (0.008 + Math.random() * 0.0045) : (0.0115 + Math.random() * 0.006),
          size: (style === 'willow' ? 1.55 : 1.7) * scale,
          color: fwPalette[i % fwPalette.length] ?? '#d48a1c',
          twinkle: style === 'willow' ? Math.random() < 0.65 : Math.random() < 0.4,
          starTip: style === 'crown',
          phase: Math.random() * Math.PI * 2,
          trail: [{ x, y }],
          maxTrail: style === 'willow' ? 12 : 8,
        })
      }

      if (style === 'peony' || style === 'willow') {
        const innerCount = Math.min(16, Math.max(0, MAX_SPARKS - sparks.length))
        const coreColor = fwPalette[fwPalette.length - 1] ?? '#fff9e6'
        for (let i = 0; i < innerCount; i++) {
          const angle = (i / Math.max(1, innerCount)) * Math.PI * 2
          const speed = (1.55 + Math.random() * 0.45) * scale
          sparks.push({
            x,
            y,
            vx: Math.cos(angle) * speed,
            vy: Math.sin(angle) * speed,
            drag: 0.95,
            gravity: 0.024 * scale,
            alpha: 0.95,
            alphaScale,
            decay: 0.017 + Math.random() * 0.006,
            size: 1.3 * scale,
            color: coreColor,
            twinkle: true,
            starTip: false,
            phase: Math.random() * Math.PI * 2,
            trail: [{ x, y }],
            maxTrail: 5,
          })
        }
      }
    }

    const triggerOpeningSalvo = () => {
      if (openingSalvoStarted || !stateRef.current.fireworks || stateRef.current.paused) return
      openingSalvoStarted = true
      clearSalvos()
      salvoTimers.push(window.setTimeout(() => launchFirework(0, 'hero'), 220))
      salvoTimers.push(window.setTimeout(() => launchFirework(1, 'hero'), 640))
      salvoTimers.push(window.setTimeout(() => launchFirework(0, 'distant'), 1360))
      nextLaunchAt = performance.now() + 2500
    }

    const draw = (now: number) => {
      rafId = null
      if (stateRef.current.paused) return
      if (width < 1 || height < 1) resize()
      if (width >= 1 && height >= 1) {
        triggerOpeningSalvo()
        ctx.clearRect(0, 0, width, height)
        const cur = stateRef.current
        const theme = cur.dark ? cur.palette.dark : cur.palette.light

        // 1. Drifting stardust / lantern embers
        for (const p of particles) {
          p.x += p.vx
          p.y += p.vy
          p.phase += p.twinkle
          if (p.y > height + 12) p.y = -12
          if (p.y < -12) p.y = height + 12
          if (p.x < -12) p.x = width + 12
          if (p.x > width + 12) p.x = -12

          ctx.save()
          ctx.globalAlpha = 0.14 + 0.28 * (0.5 + 0.5 * Math.sin(p.phase))
          ctx.fillStyle = p.secondary ? theme.particle2 : theme.particle1
          if (p.star) {
            drawFourPointStar(ctx, p.x, p.y, p.r * 2.5)
          } else {
            ctx.beginPath()
            ctx.arc(p.x, p.y, p.r, 0, Math.PI * 2)
            ctx.fill()
          }
          ctx.restore()
        }

        // 2. Staggered periodic launches
        if (cur.fireworks && now >= nextLaunchAt && rockets.length < MAX_ROCKETS && sparks.length < MAX_SPARKS) {
          launchFirework(undefined, Math.random() < 0.35 ? 'distant' : 'hero')
          nextLaunchAt = now + (1700 + Math.random() * 1200)
        }

        // 3. Soft radial sky-bloom flashes
        for (let i = flashes.length - 1; i >= 0; i--) {
          const f = flashes[i]
          f.alpha *= 0.91
          f.radius += 1.5
          if (f.alpha < 0.008) {
            flashes.splice(i, 1)
            continue
          }
          const grad = ctx.createRadialGradient(f.x, f.y, 0, f.x, f.y, f.radius)
          grad.addColorStop(0, f.color)
          grad.addColorStop(1, 'transparent')
          ctx.save()
          ctx.globalAlpha = f.alpha
          ctx.fillStyle = grad
          ctx.beginPath()
          ctx.arc(f.x, f.y, f.radius, 0, Math.PI * 2)
          ctx.fill()
          ctx.restore()
        }

        // 4. Rising rockets & tapered silk trails
        ctx.save()
        ctx.globalCompositeOperation = cur.dark ? 'lighter' : 'source-over'
        for (let i = rockets.length - 1; i >= 0; i--) {
          const r = rockets[i]
          r.trail.push({ x: r.x, y: r.y })
          if (r.trail.length > 11) r.trail.shift()
          r.x += r.vx
          r.y += r.vy
          r.vy += r.gravity
          r.age += 1

          for (let j = 1; j < r.trail.length; j++) {
            const frac = j / r.trail.length
            ctx.beginPath()
            ctx.moveTo(r.trail[j - 1].x, r.trail[j - 1].y)
            ctx.lineTo(r.trail[j].x, r.trail[j].y)
            ctx.strokeStyle = r.color
            ctx.globalAlpha = frac * frac * (cur.dark ? 0.65 : 0.45) * r.alphaScale
            ctx.lineWidth = frac * 2.2 * r.scale
            ctx.lineCap = 'round'
            ctx.stroke()
          }

          ctx.beginPath()
          ctx.arc(r.x, r.y, 2.2 * r.scale, 0, Math.PI * 2)
          ctx.fillStyle = cur.dark ? '#fff8e1' : r.color
          ctx.globalAlpha = 0.88 * r.alphaScale
          ctx.fill()

          if (r.age >= r.maxAge || r.y <= r.targetY) {
            explodeRocket(r)
            rockets.splice(i, 1)
          }
        }

        for (let i = sparks.length - 1; i >= 0; i--) {
          const s = sparks[i]
          s.vx *= s.drag
          s.vy = s.vy * s.drag + s.gravity
          s.x += s.vx
          s.y += s.vy
          s.alpha -= s.decay
          s.phase += 0.28

          if (s.alpha <= 0.015) {
            sparks.splice(i, 1)
            continue
          }

          s.trail.push({ x: s.x, y: s.y })
          if (s.trail.length > s.maxTrail) s.trail.shift()

          const flicker = s.twinkle && s.alpha < 0.58 ? (0.42 + 0.58 * Math.sin(s.phase)) : 1
          const baseAlpha = Math.max(0, Math.min(1, s.alpha * flicker * s.alphaScale * (cur.dark ? 0.94 : 0.78)))

          const len = s.trail.length
          for (let j = 1; j < len; j++) {
            const frac = j / len
            ctx.beginPath()
            ctx.moveTo(s.trail[j - 1].x, s.trail[j - 1].y)
            ctx.lineTo(s.trail[j].x, s.trail[j].y)
            ctx.strokeStyle = s.color
            ctx.globalAlpha = baseAlpha * frac * frac * 0.78
            ctx.lineWidth = Math.max(0.4, s.size * frac * 1.15)
            ctx.lineCap = 'round'
            ctx.stroke()
          }

          ctx.fillStyle = cur.dark && s.alpha > 0.6 ? '#fff9e6' : s.color
          ctx.globalAlpha = baseAlpha
          if (s.starTip && s.alpha < 0.75) {
            drawFourPointStar(ctx, s.x, s.y, s.size * 2.4 * (0.5 + 0.5 * s.alpha))
          } else {
            ctx.beginPath()
            ctx.arc(s.x, s.y, s.size * (0.5 + 0.5 * s.alpha), 0, Math.PI * 2)
            ctx.fill()
          }
        }
        ctx.restore()
      }
      rafId = window.requestAnimationFrame(draw)
    }

    const start = () => {
      if (rafId !== null || stateRef.current.paused) return
      rafId = window.requestAnimationFrame(draw)
    }

    const stop = () => {
      clearSalvos()
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId)
        rafId = null
      }
    }

    loopControlRef.current = { start, stop }

    resize()
    seedParticles()
    const observer = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(resize) : null
    observer?.observe(canvas)
    start()

    return () => {
      stop()
      loopControlRef.current = null
      observer?.disconnect()
      particles = []
      rockets = []
      sparks = []
      flashes = []
    }
  }, [fireworks, particleDirection])

  // Freeze/resume rAF cleanly without clearing the canvas bitmap or resetting particles.
  useEffect(() => {
    if (paused) loopControlRef.current?.stop()
    else loopControlRef.current?.start()
  }, [paused])

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      data-slot="ceremony-canvas"
      className="pointer-events-none absolute inset-0 size-full"
    />
  )
}
