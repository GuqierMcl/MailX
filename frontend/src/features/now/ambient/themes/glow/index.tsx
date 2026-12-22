import { t } from '@/i18n'
import type { DaySegment } from '../../../greeting'
import type { AmbientGroupDefinition, AmbientSceneDefinition } from '../../types'
import { GlowAmbientSceneArt, type GlowSceneId } from './art'

/** Maps each part of the day to its matching radial glow palette. */
export function resolveGlowScene(segment: DaySegment): GlowSceneId {
  switch (segment) {
    case 'earlyMorning': return 'glowDawn'
    case 'morning': return 'glowMorning'
    case 'noon': return 'glowNoon'
    case 'afternoon': return 'glowAfternoon'
    case 'evening': return 'glowDusk'
    case 'night': return 'glowNight'
  }
}

function fixedGlowScene(
  id: Exclude<GlowSceneId, 'glowNoon'>,
  previewSegment: DaySegment,
): AmbientSceneDefinition {
  return {
    id,
    group: 'glow',
    label: () => t(`settings:nowAmbientScenes.${id}`),
    transitionKey: () => id,
    previewContext: (context) => ({ ...context, segment: previewSegment }),
    capabilities: { onboarding: true },
    render: ({ animate, preview }) => (
      <GlowAmbientSceneArt scene={id} animate={animate} preview={preview} />
    ),
  }
}

export const GLOW_AMBIENT_GROUP: AmbientGroupDefinition = {
  id: 'glow',
  label: () => t('settings:nowAmbientGroupGlow'),
}

export const GLOW_AMBIENT_SCENES: readonly AmbientSceneDefinition[] = [
  {
    id: 'glow',
    group: 'glow',
    label: () => t('settings:nowAmbientScenes.glow'),
    badge: () => t('settings:nowAmbientSceneAutoBadge'),
    resolveSceneId: (context) => resolveGlowScene(context.segment),
    transitionKey: (context) => resolveGlowScene(context.segment),
    capabilities: { onboarding: true },
    render: ({ context, animate, preview }) => (
      <GlowAmbientSceneArt
        scene={resolveGlowScene(context.segment)}
        animate={animate}
        preview={preview}
      />
    ),
  },
  fixedGlowScene('glowDawn', 'earlyMorning'),
  fixedGlowScene('glowMorning', 'morning'),
  fixedGlowScene('glowAfternoon', 'afternoon'),
  fixedGlowScene('glowDusk', 'evening'),
  fixedGlowScene('glowNight', 'night'),
]
