import { CLASSIC_AMBIENT_GROUP, CLASSIC_AMBIENT_SCENES } from './themes/classic'
import { GLOW_AMBIENT_GROUP, GLOW_AMBIENT_SCENES } from './themes/glow'
import { SEASONAL_AMBIENT_GROUP, SEASONAL_AMBIENT_SCENES } from './themes/seasonal'
import type { AmbientGroupDefinition, AmbientSceneDefinition } from './types'

/**
 * Single source of truth for all Now-page ambient scene groups and scenes.
 * Adding a new backdrop theme only requires adding its group/scenes here;
 * the host (`NowAmbient`), Settings picker (`NowPane`), onboarding stage, and
 * preference persistence all discover scenes through this registry.
 */
export const AMBIENT_GROUPS: readonly AmbientGroupDefinition[] = [
  CLASSIC_AMBIENT_GROUP,
  SEASONAL_AMBIENT_GROUP,
  GLOW_AMBIENT_GROUP,
]

export const AMBIENT_SCENES: readonly AmbientSceneDefinition[] = [
  ...CLASSIC_AMBIENT_SCENES,
  ...SEASONAL_AMBIENT_SCENES,
  ...GLOW_AMBIENT_SCENES,
]

export const DEFAULT_AMBIENT_SCENE_ID = 'auto'

const SCENES_BY_ID = new Map<string, AmbientSceneDefinition>(
  AMBIENT_SCENES.map((scene) => [scene.id, scene]),
)

const DEFAULT_SCENE = SCENES_BY_ID.get(DEFAULT_AMBIENT_SCENE_ID)!

export function isRegisteredAmbientScene(id: string): boolean {
  return SCENES_BY_ID.has(id)
}

/** Returns the registered scene definition for `id`, falling back to the default scene. */
export function getAmbientScene(id: string): AmbientSceneDefinition {
  return SCENES_BY_ID.get(id) ?? DEFAULT_SCENE
}

/** Returns all scenes registered under `groupId`, preserving registration order. */
export function scenesInGroup(groupId: string): readonly AmbientSceneDefinition[] {
  return AMBIENT_SCENES.filter((scene) => scene.group === groupId)
}

/**
 * Picks the scene to use on the onboarding stage: honours the user's choice
 * when the scene opts into onboarding support, otherwise falls back to default.
 */
export function resolveOnboardingScene(id: string): AmbientSceneDefinition {
  const scene = getAmbientScene(id)
  return scene.capabilities?.onboarding ? scene : DEFAULT_SCENE
}
