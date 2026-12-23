import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Archive03Icon,
  AtSignIcon,
  Clock01Icon,
  Delete02Icon,
  File01Icon,
  Folder01Icon,
  InboxIcon,
  Mail01Icon,
  MailUpload01Icon,
  MoreHorizontalIcon,
  PencilEdit02Icon,
  SentIcon,
  Settings01Icon,
  SpamIcon,
  StarIcon,
  SunriseIcon,
  Tag01Icon,
  UnavailableIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import './sidebar-icon.css'

// Name the individual paths once, not on every render of a large folder tree.
// Keep all original paths (including any new ones after a library update).
const icons = new Map<IconSvgElement, { name: string; paths: IconSvgElement }>()

function register(icon: IconSvgElement, name: string, parts: string[], extras: IconSvgElement = []) {
  const paths: IconSvgElement = icon.map(([tag, attrs], i) => {
    const className = parts[i]
    const draw = className?.startsWith('si-file-line') || className === 'si-unavailable-slash'
    return [tag, { ...attrs, className, ...(draw && { pathLength: 1 }) }]
  })
  icons.set(icon, { name, paths: [...paths, ...extras] })
}

// Temporary details have no ink outside the hover gesture.
function detail(className: string, d: string): IconSvgElement[number] {
  return ['path', {
    className, d, key: className, pathLength: 1, opacity: 0, stroke: 'currentColor',
    strokeWidth: 1.5, strokeLinecap: 'round', strokeLinejoin: 'round',
  }]
}

register(PencilEdit02Icon, 'pencil-edit-02', ['si-pencil-pen', 'si-pencil-page'], [
  detail('si-pencil-ink', 'M6.9 17.35C8.15 16.8 9.25 17.65 10.4 17.15C10.85 16.95 11.25 16.95 11.75 17.05'),
])
register(SunriseIcon, 'sunrise', [
  'si-sun-arrow', 'si-sun-ray si-sun-ray-1', 'si-sun-ray si-sun-ray-2',
  'si-sun-ray si-sun-ray-3', 'si-sun-ray si-sun-ray-4', 'si-sun-horizon', 'si-sun-dome',
])
register(UserMultiple02Icon, 'user-multiple-02', ['si-users-front', 'si-users-back', 'si-users-front', 'si-users-back'])
register(InboxIcon, 'inbox', ['si-inbox-box', 'si-inbox-tray'], [
  detail('si-inbox-letter', 'M9.8 4.2H14.2Q15.3 4.2 15.3 5.3V7.9Q15.3 9 14.2 9H9.8Q8.7 9 8.7 7.9V5.3Q8.7 4.2 9.8 4.2Z M9.35 5.25L12 7.55L14.65 5.25'),
])
register(Mail01Icon, 'mail-01', ['si-mail-flap', 'si-mail-body'])
register(StarIcon, 'star', ['si-star-shape'], [detail('si-star-glint', 'M12 9.15V14.85 M9.15 12H14.85')])
register(Clock01Icon, 'clock-01', ['si-clock-face', 'si-clock-hands'])
register(File01Icon, 'file-01', ['si-file-line si-file-line-1', 'si-file-line si-file-line-2', 'si-file-page'])
register(SentIcon, 'sent', ['si-sent-plane', 'si-sent-plane'])
register(MailUpload01Icon, 'mail-upload-01', ['si-upload-envelope', 'si-upload-envelope', 'si-upload-arrow'])
register(Archive03Icon, 'archive-03', ['si-archive-box', 'si-archive-lid', 'si-archive-arrow'], [
  detail('si-archive-sheet', 'M9.4 1.5H13.3L14.6 2.8V7.2H9.4Z M10.8 4.6H13.2'),
])
register(Delete02Icon, 'delete-02', ['si-trash-body', 'si-trash-lid', 'si-trash-slot', 'si-trash-slot'])
register(Folder01Icon, 'folder-01', ['si-folder-shape'], [
  detail('si-folder-flap', 'M3.1 18.5L5 10.7Q5.4 9 7.4 9H20Q22.8 9 22 11.8L20.5 18.6'),
])
register(Settings01Icon, 'settings-01', ['si-settings-gear', 'si-settings-core'])
register(AtSignIcon, 'at-sign', ['si-at-loop', 'si-at-ring'])
register(SpamIcon, 'spam', ['si-spam-octagon', 'si-spam-stem', 'si-spam-dot'])
register(UnavailableIcon, 'unavailable', ['si-unavailable-slash', 'si-unavailable-circle'])
register(Tag01Icon, 'tag-01', ['si-tag-hole', 'si-tag-body', 'si-tag-body'])

// Hugeicons stores the three strokes followed by the three outlines.
const dots = String(MoreHorizontalIcon[0][1].d).split(/(?=M)/)
if (dots.length === 6) {
  register(MoreHorizontalIcon, 'more-horizontal', ['si-more-base'],
    ['left', 'right', 'center'].map((side, i) => detail('si-more-dot si-more-dot-' + side, dots[i] + dots[i + 3])))
}

export function SidebarIcon({ icon, className = '' }: { icon: IconSvgElement; className?: string }) {
  const mark = icons.get(icon)
  return <HugeiconsIcon icon={mark?.paths ?? icon} size={16} aria-hidden="true" className={`sidebar-nav-icon ${className}`} data-nav-icon={mark?.name} />
}
