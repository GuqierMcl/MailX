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
import type { IconSvgElement } from '@hugeicons/react'
import { expect, it } from 'vitest'
import { render } from '@/test/render'
import { SidebarIcon } from './sidebar-icon'

type Circle = { cx: string; cy: string; r: string; transform?: string }
type Part = [className: string, geometry: string | RegExp | Circle]
type Contract = [name: string, icon: IconSvgElement, parts: Part[], details?: Part[]]

// Hugeicons 4.3.5. Match the landmarks that distinguish moving parts and their
// pivots, leaving unrelated Bézier control points free to change.
const contracts: Contract[] = [
  ['pencil-edit-02', PencilEdit02Icon, [
    ['si-pencil-pen', /^M16\.4249 4\.60509L.*L8 16L.*L19\.3949 7\.57506$/],
    ['si-pencil-page', /^M18\.9999 13\.5C.*3 13V12\.5C.*10\.5 5$/],
  ], [['si-pencil-ink', /^M6\.9 17\.35C.*11\.75 17\.05$/]]],
  ['sunrise', SunriseIcon, [
    ['si-sun-arrow', /^M9\.5 6\.5C.*M14\.5 6\.5C.*M12 4V10$/],
    ['si-sun-ray si-sun-ray-1', 'M18.3633 10.6357L16.9491 12.05'],
    ['si-sun-ray si-sun-ray-2', 'M3 17H5'],
    ['si-sun-ray si-sun-ray-3', 'M5.63657 10.6356L7.05078 12.0498'],
    ['si-sun-ray si-sun-ray-4', 'M21 17H19'],
    ['si-sun-horizon', 'M21 20H3'],
    ['si-sun-dome', /^M16 17C.*12 13C.*8 17$/],
  ]],
  ['user-multiple-02', UserMultiple02Icon, [
    ['si-users-front', /^M18\.5 7C.*14\.5 11C.*14\.5 3C.*Z$/],
    ['si-users-back', /^M8 11C.*5 8C.*8 5$/],
    ['si-users-front', /^M14\.5 14C.*7 19C.*22 19C.*Z$/],
    ['si-users-back', /^M4 19\.9992H3\.5C.*5\.5 14\.3613$/],
  ]],
  ['inbox', InboxIcon, [
    ['si-inbox-box', /^M2\.5 12C.*12 2\.5C.*21\.5 12C.*12 21\.5C.*Z$/],
    ['si-inbox-tray', /^M21\.5 13\.5H.*12 16\.5C.*H2\.5$/],
  ], [['si-inbox-letter', /^M9\.8 4\.2H14\.2Q.*Z M9\.35 5\.25L12 7\.55L14\.65 5\.25$/]]],
  ['mail-01', Mail01Icon, [
    ['si-mail-flap', /^M2 6L.*9\.91697L22 6$/],
    ['si-mail-body', /^M2\.01577 13\.4756C.*21\.9842 13\.4756C.*Z$/],
  ]],
  ['star', StarIcon, [
    ['si-star-shape', /^M13\.7276 3\.44418L.*L18\.8571 19\.3125C.*L10\.258 3\.44418C.*Z$/],
  ], [['si-star-glint', 'M12 9.15V14.85 M9.15 12H14.85']]],
  ['clock-01', Clock01Icon, [
    ['si-clock-face', { cx: '12', cy: '12', r: '10' }],
    ['si-clock-hands', 'M12 8V12L14 14'],
  ]],
  ['file-01', File01Icon, [
    ['si-file-line si-file-line-1', 'M8 7L16 7'],
    ['si-file-line si-file-line-2', 'M8 11L12 11'],
    ['si-file-page', /^M13 21\.5V21C.*H19\.5M20 13\.3431V10C.*Z$/],
  ]],
  ['sent', SentIcon, [
    ['si-sent-plane', /^M21\.0477 3\.05293C.*15\.2014 21\.4996C.*Z$/],
    ['si-sent-plane', 'M11.4999 12.5L14.9999 9'],
  ]],
  ['mail-upload-01', MailUpload01Icon, [
    ['si-upload-envelope', /^M13\.5 19\.4902C.*22 11$/],
    ['si-upload-envelope', /^M2 5L.*8\.92462L22 5$/],
    ['si-upload-arrow', /^M16 16C.*18\.5 13\.5M21 16C.*18\.5 13\.5M18\.5 13\.5V21\.5$/],
  ]],
  ['archive-03', Archive03Icon, [
    ['si-archive-box', /^M21 7H3V13C.*21H13C.*V7Z$/],
    ['si-archive-lid', /^M21 7H3L4\.2 5\.4C.*3H15C.*L21 7Z$/],
    ['si-archive-arrow', /^M12 17L12 10\.5M9 14\.5C.*12 17\.5C.*15 14\.5$/],
  ], [['si-archive-sheet', 'M9.4 1.5H13.3L14.6 2.8V7.2H9.4Z M10.8 4.6H13.2']]],
  ['delete-02', Delete02Icon, [
    ['si-trash-body', /^M19\.5 5\.5L.*11\.9927 22C.*L4\.5 5\.5$/],
    ['si-trash-lid', /^M3 5\.5H21M16\.0557 5\.5L.*L8\.05292 5\.5$/],
    ['si-trash-slot', 'M9.5 16.5L9.5 10.5'],
    ['si-trash-slot', 'M14.5 16.5L14.5 10.5'],
  ]],
  ['folder-01', Folder01Icon, [
    ['si-folder-shape', /^M8 7H16\.75C.*13\.25 21H12C.*L12 7$/],
  ], [['si-folder-flap', /^M3\.1 18\.5L.*9H20Q.*L20\.5 18\.6$/]]],
  ['settings-01', Settings01Icon, [
    ['si-settings-gear', /^M21\.3175 7\.14139L.*2\.00781H11\.5051C.*22\.0078H12\.6199C.*Z$/],
    ['si-settings-core', /^M15\.5195 12C.*8\.51953 12C.*Z$/],
  ]],
  ['at-sign', AtSignIcon, [
    ['si-at-loop', /^M12 16C.*16 12C.*12 8C.*8 12C.*Z$/],
    ['si-at-ring', /^M18 20\.0007C.*12 22C.*22 12V13C.*16 13V8$/],
  ]],
  ['spam', SpamIcon, [
    ['si-spam-octagon', /^M21\.5 12\.6863V11\.3137C.*2\.5 11\.3137V12\.6863C.*Z$/],
    ['si-spam-stem', 'M12 8V12'],
    ['si-spam-dot', /^M12\.125 15\.75H12M12\.25 15\.75C.*12 16C.*Z$/],
  ]],
  ['unavailable', UnavailableIcon, [
    ['si-unavailable-slash', 'M5.25 5L19.25 19'],
    ['si-unavailable-circle', /^M22\.25 12C.*12\.25 2C.*2\.25 12C.*12\.25 22C.*Z$/],
  ]],
  ['tag-01', Tag01Icon, [
    ['si-tag-hole', { cx: '1.5', cy: '1.5', r: '1.5', transform: 'matrix(1 0 0 -1 16 8.00024)' }],
    ['si-tag-body', /^M2\.77423 11\.1439C.*20\.9403 3\.05974C.*Z$/],
    ['si-tag-body', 'M7.00002 14.0002L10 17.0002'],
  ]],
  ['more-horizontal', MoreHorizontalIcon, [
    ['si-more-base', /^M6\.00449 12\.5V12M18\.0045 12\.5V12M12\.0045 12\.5V12M.*Z$/],
  ], [
    ['si-more-dot si-more-dot-left', /^M6\.00449 12\.5V12M7\.00449 12\.5C.*6\.00449 11\.5C.*6\.00449 13\.5C.*Z$/],
    ['si-more-dot si-more-dot-right', /^M18\.0045 12\.5V12M19\.0045 12\.5C.*18\.0045 11\.5C.*18\.0045 13\.5C.*Z$/],
    ['si-more-dot si-more-dot-center', /^M12\.0045 12\.5V12M13\.0045 12\.5C.*12\.0045 11\.5C.*12\.0045 13\.5C.*Z$/],
  ]],
]

function expectPart(child: Element, [className, geometry]: Part) {
  expect(child).toHaveClass(className, { exact: true })
  if (typeof geometry === 'string' || geometry instanceof RegExp) {
    expect(child.localName).toBe('path')
    const d = child.getAttribute('d')
    if (typeof geometry === 'string') expect(d).toBe(geometry)
    else expect(d).toMatch(geometry)
  } else {
    expect(child.localName).toBe('circle')
    for (const [attr, value] of Object.entries(geometry)) expect(child).toHaveAttribute(attr, value)
  }
}

it.each(contracts)('maps %s geometry to its animation classes in drawing order', (name, icon, parts, details = []) => {
  const { container } = render(<SidebarIcon icon={icon} className="size-5" />)
  const svg = container.querySelector('svg')!
  expect(svg).toHaveAttribute('data-nav-icon', name)
  expect(svg).toHaveClass('sidebar-nav-icon', 'size-5')
  expect(svg).toHaveAttribute('viewBox', '0 0 24 24')
  expect(icon).toHaveLength(parts.length)
  expect(svg.children).toHaveLength(parts.length + details.length)

  // @hugeicons/react draws paths with an opacity attribute behind the main icon.
  for (const [index, detail] of details.entries()) {
    const child = svg.children[index]
    expectPart(child, detail)
    expect(child).toHaveAttribute('opacity', '0')
    expect(child).toHaveAttribute('stroke', 'currentColor')
    expect(child).toHaveAttribute('pathLength', '1')
  }
  for (const [index, part] of parts.entries()) {
    const child = svg.children[details.length + index]
    const [tag, attrs] = icon[index]
    expectPart(child, part)
    expect(child.localName).toBe(tag)
    expect(child).not.toHaveAttribute('opacity')
    if (tag === 'path') expect(child).toHaveAttribute('d', attrs.d)
    if (child.matches('.si-file-line, .si-unavailable-slash')) {
      expect(child).toHaveAttribute('pathLength', '1')
    }
  }
})

it('preserves all six original More subpaths in the three independently animated dots', () => {
  const { container } = render(<SidebarIcon icon={MoreHorizontalIcon} />)
  const dots = Array.from(container.querySelectorAll('.si-more-dot'), dot => {
    const subpaths = dot.getAttribute('d')!.match(/M[^M]+/g)!
    expect(subpaths).toHaveLength(2)
    return subpaths
  })
  expect(dots).toHaveLength(3)
  const strokes = dots.map(dot => dot[0])
  const outlines = dots.map(dot => dot[1])
  expect([...strokes, ...outlines]).toEqual(String(MoreHorizontalIcon[0][1].d).match(/M[^M]+/g))
})
