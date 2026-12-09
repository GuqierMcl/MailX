import { t } from '@/i18n'
import type { DaySegment } from '../../../greeting'
import { ambientOccasionLabel } from '../../context'
import type { AmbientGroupDefinition, AmbientSceneDefinition, AmbientSeason } from '../../types'
import { MinimalSkyArt, SeasonalMinimalArt } from './art'
import { OccasionDoodleArt } from './doodles'

const SEASONAL_CAPABILITIES = {
  onboarding: false,
  dimOnNarrow: true,
} as const

function fixedSeasonScene(season: AmbientSeason, previewSegment: DaySegment): AmbientSceneDefinition {
  return {
    id: season,
    group: 'seasonal',
    label: () => t(`settings:nowAmbientScenes.${season}`),
    transitionKey: (context) => `${season}:${context.segment}`,
    previewContext: (context) => ({ ...context, segment: previewSegment }),
    capabilities: SEASONAL_CAPABILITIES,
    render: ({ context, animate, preview }) => (
      <SeasonalMinimalArt
        scene={season}
        season={season}
        segment={context.segment}
        animate={animate}
        preview={preview}
      />
    ),
  }
}

export const SEASONAL_AMBIENT_GROUP: AmbientGroupDefinition = {
  id: 'seasonal',
  label: () => t('settings:nowAmbientGroupSeasonal'),
}

export const SEASONAL_AMBIENT_SCENES: readonly AmbientSceneDefinition[] = [
  {
    id: 'seasonal',
    group: 'seasonal',
    label: () => t('settings:nowAmbientScenes.seasonal'),
    badge: (context) => (
      context.occasion
        ? ambientOccasionLabel(context.occasion)
        : t('settings:nowAmbientSceneSeasonalBadge')
    ),
    activeOccasionKey: (context) => context.occasionKey,
    transitionKey: (context) => `seasonal:${context.segment}:${context.season}:${context.occasionKey ?? 'none'}`,
    capabilities: SEASONAL_CAPABILITIES,
    render: ({ context, animate, preview }) => (
      context.occasion
        ? <OccasionDoodleArt occasion={context.occasion} segment={context.segment} animate={animate} preview={preview} />
        : (
          <SeasonalMinimalArt
            scene="seasonal"
            season={context.season}
            segment={context.segment}
            animate={animate}
            preview={preview}
          />
        )
    ),
  },
  fixedSeasonScene('spring', 'morning'),
  fixedSeasonScene('summer', 'noon'),
  fixedSeasonScene('autumn', 'afternoon'),
  fixedSeasonScene('winter', 'earlyMorning'),
  {
    id: 'minimal',
    group: 'seasonal',
    label: () => t('settings:nowAmbientScenes.minimal'),
    transitionKey: (context) => `minimal:${context.segment}`,
    previewContext: (context) => ({ ...context, segment: 'morning' }),
    capabilities: SEASONAL_CAPABILITIES,
    render: ({ context, animate, preview }) => (
      <MinimalSkyArt segment={context.segment} animate={animate} preview={preview} />
    ),
  },
]
