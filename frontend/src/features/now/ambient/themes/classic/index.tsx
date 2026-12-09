import { t } from '@/i18n'
import type { DaySegment } from '../../../greeting'
import type { AmbientContext, AmbientGroupDefinition, AmbientOccasion, AmbientSceneDefinition } from '../../types'
import { ClassicAmbientSceneArt, type ClassicSceneId } from './art'
import { ClassicOccasionOverlay, type ClassicOccasionEffect } from './overlay'

/** Maps each part of the day to its natural matching classic scene in automatic mode. */
export function resolveClassicScene(segment: DaySegment): ClassicSceneId {
  switch (segment) {
    case 'earlyMorning': return 'peaks'
    case 'morning':
    case 'noon':
    case 'afternoon': return 'window'
    case 'evening': return 'sea'
    case 'night': return 'orbit'
  }
}

function classicOccasionEffect(occasion: AmbientOccasion | null): ClassicOccasionEffect | null {
  if (!occasion) return null
  if (occasion.kind === 'holiday') {
    if (occasion.holiday === 'midAutumn' || occasion.holiday === 'lantern' || occasion.holiday === 'halloween') {
      return 'fullMoon'
    }
    if (occasion.holiday === 'christmas') return 'snow'
    if (
      occasion.holiday === 'springFestival' ||
      occasion.holiday === 'springFestivalEve' ||
      occasion.holiday === 'newYear' ||
      occasion.holiday === 'newYearEve' ||
      occasion.holiday === 'nationalDayCN' ||
      occasion.holiday === 'independenceDayUS' ||
      occasion.holiday === 'canadaDay' ||
      occasion.holiday === 'bastilleDay' ||
      occasion.holiday === 'germanUnityDay' ||
      occasion.holiday === 'singaporeNationalDay' ||
      occasion.holiday === 'australiaDay' ||
      occasion.holiday === 'indiaIndependenceDay'
    ) {
      return 'festive'
    }
    return null
  }
  switch (occasion.term) {
    case 'xiaoxue':
    case 'daxue':
    case 'xiaohan':
    case 'dahan':
    case 'dongzhi':
      return 'snow'
    case 'yushui':
    case 'qingming':
    case 'guyu':
      return 'rain'
    default:
      return null
  }
}

function activeClassicOccasionKey(context: AmbientContext): string | null {
  return classicOccasionEffect(context.occasion) ? context.occasionKey : null
}

function renderClassic(scene: ClassicSceneId, context: AmbientContext, animate: boolean, preview = false) {
  const effect = preview ? null : classicOccasionEffect(context.occasion)
  return (
    <>
      <ClassicAmbientSceneArt scene={scene} segment={context.segment} animate={animate} preview={preview} />
      <ClassicOccasionOverlay effect={effect} animate={animate} />
    </>
  )
}

function fixedClassicScene(id: ClassicSceneId, previewSegment: DaySegment): AmbientSceneDefinition {
  return {
    id,
    group: 'classic',
    label: () => t(`settings:nowAmbientScenes.${id}`),
    activeOccasionKey: activeClassicOccasionKey,
    transitionKey: (context) => `${id}:${context.segment}:${activeClassicOccasionKey(context) ?? 'none'}`,
    previewContext: (context) => ({ ...context, segment: previewSegment }),
    capabilities: { onboarding: true },
    render: ({ context, animate, preview }) => renderClassic(id, context, animate, preview),
  }
}

export const CLASSIC_AMBIENT_GROUP: AmbientGroupDefinition = {
  id: 'classic',
  label: () => t('settings:nowAmbientGroupClassic'),
}

export const CLASSIC_AMBIENT_SCENES: readonly AmbientSceneDefinition[] = [
  {
    id: 'auto',
    group: 'classic',
    label: () => t('settings:nowAmbientScenes.auto'),
    badge: () => t('settings:nowAmbientSceneAutoBadge'),
    resolveSceneId: (context) => resolveClassicScene(context.segment),
    activeOccasionKey: activeClassicOccasionKey,
    transitionKey: (context) => `${resolveClassicScene(context.segment)}:${context.segment}:${activeClassicOccasionKey(context) ?? 'none'}`,
    capabilities: { onboarding: true },
    render: ({ context, animate, preview }) => renderClassic(resolveClassicScene(context.segment), context, animate, preview),
  },
  fixedClassicScene('peaks', 'earlyMorning'),
  fixedClassicScene('window', 'afternoon'),
  fixedClassicScene('sea', 'evening'),
  fixedClassicScene('orbit', 'night'),
]
