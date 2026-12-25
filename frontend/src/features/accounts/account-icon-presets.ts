import {
  Airplane01Icon,
  Book02Icon,
  Bookmark01Icon,
  Briefcase01Icon,
  Building03Icon,
  Camera01Icon,
  CloudIcon,
  CodeIcon,
  Coffee01Icon,
  CommandLineIcon,
  CreditCardIcon,
  FavouriteIcon,
  FireIcon,
  FlashIcon,
  GameController01Icon,
  Globe02Icon,
  Home01Icon,
  Leaf01Icon,
  LockIcon,
  Mail01Icon,
  Mortarboard01Icon,
  MusicNote01Icon,
  Notification01Icon,
  PackageIcon,
  PaintBoardIcon,
  Rocket01Icon,
  Shield01Icon,
  ShoppingBag01Icon,
  SparklesIcon,
  StarIcon,
  UserIcon,
  Wallet01Icon,
} from '@hugeicons/core-free-icons'
import type { IconSvgElement } from '@hugeicons/react'

export type PresetAccountIconEntry = {
  id: string
  icon: IconSvgElement
}

/**
 * Curated whitelist of built-in semantic account icons.
 * Must stay in sync with `PRESET_ICON_IDS` in `core/src/accounts/icon.rs`.
 */
export const PRESET_ACCOUNT_ICONS: readonly PresetAccountIconEntry[] = [
  { id: 'briefcase', icon: Briefcase01Icon },
  { id: 'building', icon: Building03Icon },
  { id: 'user', icon: UserIcon },
  { id: 'home', icon: Home01Icon },
  { id: 'graduation', icon: Mortarboard01Icon },
  { id: 'book', icon: Book02Icon },
  { id: 'code', icon: CodeIcon },
  { id: 'terminal', icon: CommandLineIcon },
  { id: 'credit-card', icon: CreditCardIcon },
  { id: 'wallet', icon: Wallet01Icon },
  { id: 'shopping-bag', icon: ShoppingBag01Icon },
  { id: 'package', icon: PackageIcon },
  { id: 'globe', icon: Globe02Icon },
  { id: 'cloud', icon: CloudIcon },
  { id: 'shield', icon: Shield01Icon },
  { id: 'lock', icon: LockIcon },
  { id: 'star', icon: StarIcon },
  { id: 'heart', icon: FavouriteIcon },
  { id: 'bookmark', icon: Bookmark01Icon },
  { id: 'bell', icon: Notification01Icon },
  { id: 'rocket', icon: Rocket01Icon },
  { id: 'plane', icon: Airplane01Icon },
  { id: 'music', icon: MusicNote01Icon },
  { id: 'game', icon: GameController01Icon },
  { id: 'camera', icon: Camera01Icon },
  { id: 'palette', icon: PaintBoardIcon },
  { id: 'coffee', icon: Coffee01Icon },
  { id: 'leaf', icon: Leaf01Icon },
  { id: 'flame', icon: FireIcon },
  { id: 'bolt', icon: FlashIcon },
  { id: 'mail', icon: Mail01Icon },
  { id: 'sparkles', icon: SparklesIcon },
] as const

const PRESET_MAP = new Map<string, IconSvgElement>(
  PRESET_ACCOUNT_ICONS.map((entry) => [entry.id, entry.icon]),
)

export function presetAccountIconById(id: string): IconSvgElement | undefined {
  return PRESET_MAP.get(id)
}

export const QUICK_EMOJI_ICONS: readonly string[] = [
  // Work & office
  '💼', '🏢', '📊', '📈', '📁', '📌', '🗓️', '🧾',
  // Study & tech
  '🎓', '📚', '📝', '💻', '🖥️', '⚙️', '🧪', '🤖',
  // Finance & shopping
  '💳', '💰', '🏦', '🛒', '🛍️', '📦', '🏷️', '🎁',
  // Home & daily life
  '🏠', '🏡', '👨‍👩‍👧', '🔑', '✉️', '📮', '📞', '🩺',
  // Travel & world
  '🌍', '✈️', '🚆', '🚗', '🏖️', '⛰️', '🧭', '🗺️',
  // Food & drink
  '☕', '🍵', '🍜', '🍕', '🍰', '🍺', '🍎', '🌿',
  // Hobbies & creative
  '🎵', '🎧', '🎮', '📷', '🎨', '🎬', '⚽', '🏃',
  // Nature & animals
  '🐱', '🐶', '🦊', '🐼', '🦋', '🌸', '🌈', '🌙',
  // Symbols & highlights
  '⭐', '✨', '🔥', '⚡', '❤️', '🛡️', '🚀', '🔔',
] as const
