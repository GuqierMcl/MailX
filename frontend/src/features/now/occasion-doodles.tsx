import { useId, type ReactNode } from 'react'
import { cn } from '@/lib/utils'
import type { AmbientOccasion } from './ambient-occasions'
import type { DaySegment } from './greeting'
import { resolveOccasionSpec, type OccasionAccent, type OccasionMotif } from './occasion-doodle-specs'

const SNOW_DOTS = [
  { cx: 812, cy: 84, r: 3.1 },
  { cx: 902, cy: 62, r: 2.2 },
  { cx: 1018, cy: 96, r: 2.8 },
  { cx: 1094, cy: 148, r: 2.0 },
  { cx: 856, cy: 204, r: 2.4 },
]

const RAIN_DROPS = [
  { x: 830, y: 120, len: 18 },
  { x: 882, y: 142, len: 22 },
  { x: 944, y: 126, len: 16 },
  { x: 1016, y: 148, len: 20 },
  { x: 1072, y: 132, len: 15 },
]

const STAR_POINTS = [
  { x: 816, y: 84, r: 6 },
  { x: 904, y: 58, r: 4.5 },
  { x: 1074, y: 92, r: 5.5 },
  { x: 1110, y: 174, r: 4 },
]

const PETAL_POINTS = [
  { x: 822, y: 118, rot: -24 },
  { x: 896, y: 86, rot: 18 },
  { x: 1034, y: 134, rot: 42 },
  { x: 1086, y: 204, rot: -15 },
]

function fourPointStar(cx: number, cy: number, size: number): string {
  const inner = Number((size * 0.2).toFixed(2))
  return `M${cx},${cy - size} Q${cx + inner},${cy - inner} ${cx + size},${cy} Q${cx + inner},${cy + inner} ${cx},${cy + size} Q${cx - inner},${cy + inner} ${cx - size},${cy} Q${cx - inner},${cy - inner} ${cx},${cy - size}Z`
}

function renderAccent(accent: OccasionAccent, animate: boolean) {
  switch (accent) {
    case 'none':
      return null
    case 'snow':
      return (
        <g className={cn(animate && 'now-ambient-fall')}>
          {SNOW_DOTS.map((dot, idx) => (
            <circle key={idx} cx={dot.cx} cy={dot.cy} r={dot.r} fill="var(--doodle-a)" fillOpacity="0.45" />
          ))}
        </g>
      )
    case 'rain':
      return (
        <g stroke="var(--doodle-a)" strokeWidth="2.1" strokeLinecap="round" strokeOpacity="0.38" className={cn(animate && 'now-ambient-fall')}>
          {RAIN_DROPS.map((drop, idx) => (
            <line key={idx} x1={drop.x} y1={drop.y} x2={drop.x - 5} y2={drop.y + drop.len} />
          ))}
        </g>
      )
    case 'petals':
      return (
        <g className={cn(animate && 'now-ambient-float')}>
          {PETAL_POINTS.map((petal, idx) => (
            <ellipse
              key={idx}
              cx={petal.x}
              cy={petal.y}
              rx="6.5"
              ry="3.2"
              transform={`rotate(${petal.rot} ${petal.x} ${petal.y})`}
              fill="var(--doodle-accent)"
              fillOpacity="0.48"
            />
          ))}
        </g>
      )
    case 'fireflies':
      return (
        <g className={cn(animate && 'now-ambient-twinkle')}>
          {STAR_POINTS.map((pt, idx) => (
            <circle key={idx} cx={pt.x} cy={pt.y + 42} r={pt.r * 0.65} fill="var(--doodle-accent)" fillOpacity="0.65" />
          ))}
        </g>
      )
    case 'stars':
    case 'sparkles':
      return (
        <g className={cn(animate && 'now-ambient-twinkle')}>
          {STAR_POINTS.map((pt, idx) => (
            <path
              key={idx}
              d={fourPointStar(pt.x, pt.y, pt.r)}
              fill={accent === 'sparkles' ? 'var(--doodle-accent)' : 'var(--doodle-b)'}
              fillOpacity="0.58"
            />
          ))}
        </g>
      )
  }
}

function renderMotifArt(motif: OccasionMotif, animate: boolean): ReactNode {
  switch (motif) {
    case 'plumSnow':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '1040px 185px' }}>
          <path d="M1135,148 C1050,154 975,188 898,176 C862,170 838,154 824,136" fill="none" stroke="var(--doodle-b)" strokeWidth="4.5" strokeLinecap="round" strokeOpacity="0.62" />
          <path d="M982,166 C958,136 936,120 914,112" fill="none" stroke="var(--doodle-b)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.54" />
          {[
            { cx: 882, cy: 170, r: 10 },
            { cx: 942, cy: 130, r: 8.5 },
            { cx: 1018, cy: 158, r: 11 },
            { cx: 834, cy: 142, r: 7 },
          ].map((blossom, i) => (
            <g key={i}>
              <circle cx={blossom.cx} cy={blossom.cy} r={blossom.r} fill="var(--doodle-accent)" fillOpacity="0.72" />
              <circle cx={blossom.cx} cy={blossom.cy} r={blossom.r * 0.34} fill="var(--background)" fillOpacity="0.9" />
            </g>
          ))}
        </g>
      )
    case 'iceCrystal':
    case 'lightSnow':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '965px 158px' }}>
          {[0, 60, 120].map((deg) => (
            <g key={deg} transform={`rotate(${deg} 965 158)`}>
              <line x1="965" y1="98" x2="965" y2="218" stroke="var(--doodle-a)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.55" />
              <path d="M952,116 L965,128 L978,116 M952,200 L965,188 L978,200" fill="none" stroke="var(--doodle-b)" strokeWidth="2.4" strokeLinecap="round" strokeOpacity="0.48" />
            </g>
          ))}
          <circle cx="965" cy="158" r="10" fill="var(--doodle-accent)" fillOpacity="0.45" />
        </g>
      )
    case 'heavySnow':
    case 'earlyWinter':
      return (
        <g>
          <path d="M815,235 L905,126 L972,202 L1026,144 L1112,235 Z" fill="var(--doodle-a)" fillOpacity="0.24" stroke="var(--doodle-b)" strokeWidth="2.6" strokeLinejoin="round" strokeOpacity="0.46" />
          <path d="M878,158 L905,126 L932,158 L916,152 L905,162 L894,152 Z" fill="var(--background)" fillOpacity="0.82" />
          <path d="M1004,168 L1026,144 L1048,168 L1035,163 L1026,171 L1017,163 Z" fill="var(--background)" fillOpacity="0.82" />
        </g>
      )
    case 'winterSolstice':
      return (
        <g>
          <circle cx="970" cy="138" r="44" fill="var(--doodle-accent)" fillOpacity="0.32" className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '970px 138px' }} />
          <path d="M830,226 Q965,204 1105,226" fill="none" stroke="var(--doodle-a)" strokeWidth="3" strokeLinecap="round" strokeOpacity="0.45" />
          <path d="M915,216 L940,152 L965,216 Z" fill="var(--doodle-b)" fillOpacity="0.4" />
          <circle cx="998" cy="196" r="14" fill="var(--doodle-accent)" fillOpacity="0.6" />
        </g>
      )
    case 'springSwallow':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '965px 110px' }}>
          <path d="M845,86 Q965,122 1095,88" fill="none" stroke="var(--doodle-a)" strokeWidth="3" strokeLinecap="round" strokeOpacity="0.52" />
          <ellipse cx="892" cy="134" rx="5.5" ry="12" fill="var(--doodle-a)" fillOpacity="0.48" />
          <ellipse cx="944" cy="144" rx="5" ry="11" fill="var(--doodle-b)" fillOpacity="0.44" />
          <path d="M998,136 Q1022,114 1044,132 Q1066,112 1088,136 Q1060,142 1044,154 Q1026,142 998,136 Z" fill="var(--doodle-b)" fillOpacity="0.68" />
        </g>
      )
    case 'springRain':
    case 'grainRain':
      return (
        <g>
          <path d="M876,136 A30,30 0 0,1 934,116 A36,36 0 0,1 1004,122 A26,26 0 0,1 1048,144 Q1048,164 1026,164 L886,164 Q864,164 864,148 Q864,138 876,136 Z" fill="var(--doodle-a)" fillOpacity="0.28" stroke="var(--doodle-a)" strokeWidth="2.5" strokeOpacity="0.5" />
          <path d="M956,220 C956,192 976,176 994,174 C990,196 978,212 956,220 Z" fill="var(--doodle-b)" fillOpacity="0.56" />
        </g>
      )
    case 'awakening':
      return (
        <g>
          <circle cx="966" cy="158" r="50" fill="var(--doodle-a)" fillOpacity="0.16" />
          <path d="M966,222 L966,154" stroke="var(--doodle-a)" strokeWidth="3.5" strokeLinecap="round" strokeOpacity="0.62" />
          <path d="M966,174 C934,164 926,136 952,130 C966,138 966,156 966,174 Z" fill="var(--doodle-a)" fillOpacity="0.6" />
          <path d="M966,162 C998,150 1006,124 980,118 C966,128 966,146 966,162 Z" fill="var(--doodle-b)" fillOpacity="0.54" />
        </g>
      )
    case 'equinoxSpring':
    case 'equinoxAutumn':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '965px 156px' }}>
          <circle cx="965" cy="156" r="56" fill="none" stroke="var(--doodle-a)" strokeWidth="2.5" strokeOpacity="0.42" strokeDasharray="4 6" />
          <path d="M965,112 A44,44 0 0,0 965,200 Z" fill="var(--doodle-a)" fillOpacity="0.5" />
          <path d="M965,112 A44,44 0 0,1 965,200 Z" fill="var(--doodle-accent)" fillOpacity="0.46" />
        </g>
      )
    case 'qingmingKite':
      return (
        <g className={cn(animate && 'now-ambient-float')}>
          <polygon points="972,88 1022,126 972,178 922,126" fill="var(--doodle-accent)" fillOpacity="0.55" stroke="var(--doodle-a)" strokeWidth="2.5" strokeLinejoin="round" strokeOpacity="0.65" />
          <line x1="972" y1="88" x2="972" y2="178" stroke="var(--background)" strokeWidth="2" strokeOpacity="0.7" />
          <line x1="922" y1="126" x2="1022" y2="126" stroke="var(--background)" strokeWidth="2" strokeOpacity="0.7" />
          <path d="M972,178 Q952,208 978,228 Q998,242 976,262" fill="none" stroke="var(--doodle-b)" strokeWidth="2.4" strokeLinecap="round" strokeOpacity="0.56" />
        </g>
      )
    case 'earlySummer':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '960px 160px' }}>
          <path d="M876,120 Q968,144 1054,114" fill="none" stroke="var(--doodle-b)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.58" />
          <circle cx="932" cy="166" r="20" fill="var(--doodle-a)" fillOpacity="0.62" />
          <circle cx="988" cy="156" r="16" fill="var(--doodle-b)" fillOpacity="0.56" />
          <path d="M956,126 C978,108 1004,114 996,136 C976,142 962,138 956,126 Z" fill="var(--doodle-a)" fillOpacity="0.5" />
        </g>
      )
    case 'wheatFull':
    case 'goldenWheat':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '965px 236px' }}>
          {[932, 966, 1000].map((x, idx) => (
            <g key={x} transform={`rotate(${(idx - 1) * 11} ${x} 236)`}>
              <line x1={x} y1="236" x2={x} y2="112" stroke="var(--doodle-a)" strokeWidth="2.6" strokeLinecap="round" strokeOpacity="0.62" />
              {[124, 144, 164].map((y) => (
                <g key={y}>
                  <ellipse cx={x - 7} cy={y} rx="6" ry="3.2" transform={`rotate(-35 ${x - 7} ${y})`} fill="var(--doodle-accent)" fillOpacity="0.58" />
                  <ellipse cx={x + 7} cy={y + 4} rx="6" ry="3.2" transform={`rotate(35 ${x + 7} ${y + 4})`} fill="var(--doodle-a)" fillOpacity="0.58" />
                </g>
              ))}
            </g>
          ))}
        </g>
      )
    case 'summerLotus':
    case 'summerFirefly':
      return (
        <g>
          <path d="M886,196 A80,26 0 1,0 1046,196 L966,196 Z" fill="var(--doodle-a)" fillOpacity="0.34" />
          <path d="M966,118 C986,142 986,174 966,190 C946,174 946,142 966,118 Z" fill="var(--doodle-accent)" fillOpacity="0.68" />
          <path d="M942,132 C956,154 958,176 966,190 C940,184 926,162 942,132 Z" fill="var(--doodle-accent)" fillOpacity="0.46" />
          <path d="M990,132 C976,154 974,176 966,190 C992,184 1006,162 990,132 Z" fill="var(--doodle-accent)" fillOpacity="0.46" />
        </g>
      )
    case 'summerFan':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '965px 222px' }}>
          <path d="M965,222 L890,138 A106,106 0 0,1 1040,138 Z" fill="var(--doodle-a)" fillOpacity="0.34" stroke="var(--doodle-b)" strokeWidth="2.6" strokeLinejoin="round" strokeOpacity="0.56" />
          <line x1="965" y1="222" x2="965" y2="108" stroke="var(--doodle-b)" strokeWidth="2" strokeOpacity="0.42" />
          <line x1="965" y1="222" x2="924" y2="122" stroke="var(--doodle-b)" strokeWidth="1.8" strokeOpacity="0.36" />
          <line x1="965" y1="222" x2="1006" y2="122" stroke="var(--doodle-b)" strokeWidth="1.8" strokeOpacity="0.36" />
          <line x1="965" y1="222" x2="965" y2="246" stroke="var(--doodle-accent)" strokeWidth="4" strokeLinecap="round" strokeOpacity="0.6" />
        </g>
      )
    case 'autumnLeaf':
    case 'harvestLeaf':
      return (
        <g className={cn(animate && 'now-ambient-float')}>
          <path d="M966,94 C1012,116 1024,176 966,214 C908,176 920,116 966,94 Z" fill="var(--doodle-a)" fillOpacity="0.55" />
          <path d="M966,104 L966,232" stroke="var(--doodle-b)" strokeWidth="2.8" strokeLinecap="round" strokeOpacity="0.65" />
          <path d="M966,142 L992,126 M966,168 L940,152" stroke="var(--background)" strokeWidth="2" strokeLinecap="round" strokeOpacity="0.72" />
        </g>
      )
    case 'endOfHeat':
      return (
        <g>
          <circle cx="966" cy="170" r="46" fill="var(--doodle-a)" fillOpacity="0.36" className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '966px 170px' }} />
          <path d="M840,214 L1094,214" stroke="var(--doodle-b)" strokeWidth="2.4" strokeLinecap="round" strokeOpacity="0.42" />
          <path d="M884,118 Q896,108 908,118 Q920,108 932,118" fill="none" stroke="var(--doodle-b)" strokeWidth="2.5" strokeLinecap="round" strokeOpacity="0.6" />
          <path d="M1010,102 Q1018,95 1026,102 Q1034,95 1042,102" fill="none" stroke="var(--doodle-b)" strokeWidth="2.2" strokeLinecap="round" strokeOpacity="0.52" />
        </g>
      )
    case 'whiteDew':
      return (
        <g>
          <path d="M902,232 Q934,160 990,108" fill="none" stroke="var(--doodle-b)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.55" />
          <path d="M926,232 Q968,184 1034,154" fill="none" stroke="var(--doodle-a)" strokeWidth="2.6" strokeLinecap="round" strokeOpacity="0.46" />
          <circle cx="964" cy="134" r="14" fill="var(--doodle-accent)" fillOpacity="0.46" className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '964px 134px' }} />
          <circle cx="959" cy="129" r="3.6" fill="var(--background)" fillOpacity="0.88" />
        </g>
      )
    case 'chrysanthemum':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '965px 156px' }}>
          {[0, 30, 60, 90, 120, 150].map((deg) => (
            <ellipse key={deg} cx="965" cy="156" rx="50" ry="12" transform={`rotate(${deg} 965 156)`} fill="var(--doodle-a)" fillOpacity="0.28" />
          ))}
          <circle cx="965" cy="156" r="16" fill="var(--doodle-accent)" fillOpacity="0.72" />
        </g>
      )
    case 'frostMaple':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '966px 190px' }}>
          <path d="M966,94 L980,126 L1016,114 L998,148 L1026,166 L986,178 L992,202 L966,188 L940,202 L946,178 L906,166 L934,148 L916,114 L952,126 Z" fill="var(--doodle-accent)" fillOpacity="0.58" />
          <line x1="966" y1="186" x2="966" y2="232" stroke="var(--doodle-b)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.62" />
        </g>
      )
    case 'redLantern':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '966px 56px' }}>
          <line x1="966" y1="56" x2="966" y2="96" stroke="var(--doodle-b)" strokeWidth="3" strokeOpacity="0.68" />
          <rect x="942" y="96" width="48" height="10" rx="4" fill="var(--doodle-b)" fillOpacity="0.78" />
          <ellipse cx="966" cy="152" rx="52" ry="48" fill="var(--doodle-a)" fillOpacity="0.68" />
          <ellipse cx="966" cy="152" rx="28" ry="48" fill="none" stroke="var(--doodle-b)" strokeWidth="2.2" strokeOpacity="0.62" />
          <rect x="942" y="198" width="48" height="10" rx="4" fill="var(--doodle-b)" fillOpacity="0.78" />
          <line x1="966" y1="208" x2="966" y2="250" stroke="var(--doodle-accent)" strokeWidth="3.4" strokeLinecap="round" strokeOpacity="0.68" />
          <line x1="956" y1="210" x2="950" y2="244" stroke="var(--doodle-b)" strokeWidth="2.2" strokeLinecap="round" strokeOpacity="0.58" />
          <line x1="976" y1="210" x2="982" y2="244" stroke="var(--doodle-b)" strokeWidth="2.2" strokeLinecap="round" strokeOpacity="0.58" />
        </g>
      )
    case 'eveFireworks':
    case 'midnightSparkle':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '966px 152px' }}>
          {[0, 45, 90, 135, 180, 225, 270, 315].map((deg) => {
            const rad = (deg * Math.PI) / 180
            const x1 = Number((966 + Math.cos(rad) * 20).toFixed(1))
            const y1 = Number((152 + Math.sin(rad) * 20).toFixed(1))
            const x2 = Number((966 + Math.cos(rad) * 58).toFixed(1))
            const y2 = Number((152 + Math.sin(rad) * 58).toFixed(1))
            return <line key={deg} x1={x1} y1={y1} x2={x2} y2={y2} stroke={deg % 90 === 0 ? 'var(--doodle-a)' : 'var(--doodle-b)'} strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.62" />
          })}
          <circle cx="966" cy="152" r="10" fill="var(--doodle-accent)" fillOpacity="0.75" />
        </g>
      )
    case 'skyLantern':
      return (
        <g className={cn(animate && 'now-ambient-float')}>
          <circle cx="1028" cy="118" r="34" fill="var(--doodle-b)" fillOpacity="0.34" />
          <path d="M916,120 Q950,96 984,120 L974,196 L926,196 Z" fill="var(--doodle-a)" fillOpacity="0.66" stroke="var(--doodle-b)" strokeWidth="2.4" strokeLinejoin="round" strokeOpacity="0.6" />
          <ellipse cx="950" cy="196" rx="24" ry="6" fill="var(--doodle-b)" fillOpacity="0.72" />
        </g>
      )
    case 'dragonBoat':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '965px 190px' }}>
          <path d="M862,178 Q965,214 1068,176 L1046,204 Q965,224 884,204 Z" fill="var(--doodle-a)" fillOpacity="0.6" />
          <path d="M906,184 L924,138 L948,186 Z" fill="var(--doodle-b)" fillOpacity="0.66" />
          <path d="M956,186 L982,126 L1010,184 Z" fill="var(--doodle-accent)" fillOpacity="0.56" />
          <path d="M846,220 Q906,210 966,220 Q1026,230 1086,218" fill="none" stroke="var(--doodle-a)" strokeWidth="2.6" strokeLinecap="round" strokeOpacity="0.44" />
        </g>
      )
    case 'magpieBridge':
      return (
        <g>
          <path d="M826,206 Q966,112 1106,206" fill="none" stroke="var(--doodle-a)" strokeWidth="3.2" strokeDasharray="5 7" strokeLinecap="round" strokeOpacity="0.54" />
          <circle cx="928" cy="134" r="14" fill="var(--doodle-b)" fillOpacity="0.62" />
          <circle cx="1004" cy="134" r="14" fill="var(--doodle-accent)" fillOpacity="0.58" />
        </g>
      )
    case 'midAutumnMoon':
      return (
        <g>
          <circle cx="974" cy="148" r="52" fill="var(--doodle-b)" fillOpacity="0.52" className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '974px 148px' }} />
          <path d="M852,192 A22,22 0 0,1 892,180 A28,28 0 0,1 946,184 A20,20 0 0,1 974,202 Q974,212 960,212 L862,212 Q846,212 846,200 Z" fill="var(--background)" fillOpacity="0.72" stroke="var(--doodle-a)" strokeWidth="2.2" strokeOpacity="0.4" />
        </g>
      )
    case 'newYearSun':
    case 'sunburstCraft':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '966px 168px' }}>
          <path d="M902,198 A64,64 0 0,1 1030,198 Z" fill="var(--doodle-b)" fillOpacity="0.58" />
          <path d="M852,202 L1080,202" stroke="var(--doodle-a)" strokeWidth="3.4" strokeLinecap="round" strokeOpacity="0.55" />
          {[-55, -28, 0, 28, 55].map((deg) => {
            const rad = ((deg - 90) * Math.PI) / 180
            const x1 = Number((966 + Math.cos(rad) * 76).toFixed(1))
            const y1 = Number((198 + Math.sin(rad) * 76).toFixed(1))
            const x2 = Number((966 + Math.cos(rad) * 96).toFixed(1))
            const y2 = Number((198 + Math.sin(rad) * 96).toFixed(1))
            return <line key={deg} x1={x1} y1={y1} x2={x2} y2={y2} stroke="var(--doodle-accent)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.6" />
          })}
        </g>
      )
    case 'celebrationRibbon':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '966px 156px' }}>
          <path d="M846,186 C894,122 938,122 966,162 C994,202 1038,202 1086,136" fill="none" stroke="var(--doodle-a)" strokeWidth="10" strokeLinecap="round" strokeOpacity="0.54" />
          <path d="M862,140 C910,198 954,198 982,158 C1010,118 1044,122 1084,174" fill="none" stroke="var(--doodle-b)" strokeWidth="7" strokeLinecap="round" strokeOpacity="0.54" />
          <circle cx="966" cy="112" r="10" fill="var(--doodle-accent)" fillOpacity="0.72" />
        </g>
      )
    case 'valentineHeart':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '966px 156px' }}>
          <path d="M966,208 C920,176 896,144 912,118 C926,98 954,104 966,124 C978,104 1006,98 1020,118 C1036,144 1012,176 966,208 Z" fill="var(--doodle-a)" fillOpacity="0.56" />
          <path d="M1006,184 C984,168 972,152 980,140 C988,130 1002,134 1006,144 C1010,134 1024,130 1032,140 C1040,152 1028,168 1006,184 Z" fill="var(--doodle-b)" fillOpacity="0.62" />
        </g>
      )
    case 'easterEgg':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '966px 206px' }}>
          <path d="M966,102 C994,102 1012,138 1012,168 C1012,196 992,212 966,212 C940,212 920,196 920,168 C920,138 938,102 966,102 Z" fill="var(--doodle-a)" fillOpacity="0.34" stroke="var(--doodle-a)" strokeWidth="2.8" strokeOpacity="0.58" />
          <path d="M926,156 L946,144 L966,158 L986,144 L1006,156" fill="none" stroke="var(--doodle-accent)" strokeWidth="3.2" strokeLinecap="round" strokeLinejoin="round" strokeOpacity="0.68" />
          <path d="M924,182 Q966,194 1008,182" fill="none" stroke="var(--doodle-b)" strokeWidth="3.2" strokeLinecap="round" strokeOpacity="0.62" />
        </g>
      )
    case 'earthGlobe':
      return (
        <g className={cn(animate && 'now-ambient-breathe')} style={{ transformOrigin: '966px 156px' }}>
          <circle cx="966" cy="156" r="54" fill="var(--doodle-a)" fillOpacity="0.28" stroke="var(--doodle-a)" strokeWidth="2.8" strokeOpacity="0.56" />
          <path d="M936,128 C954,122 968,136 958,154 C948,172 932,166 928,148 Z" fill="var(--doodle-b)" fillOpacity="0.54" />
          <path d="M976,146 C996,138 1010,158 1000,180 C988,194 972,184 970,166 Z" fill="var(--doodle-b)" fillOpacity="0.54" />
        </g>
      )
    case 'koinobori':
      return (
        <g className={cn(animate && 'now-ambient-sway')} style={{ transformOrigin: '892px 156px' }}>
          <line x1="892" y1="88" x2="892" y2="232" stroke="var(--doodle-b)" strokeWidth="3.5" strokeLinecap="round" strokeOpacity="0.62" />
          <path d="M896,108 L1022,120 L1006,138 L1022,154 L896,148 Z" fill="var(--doodle-a)" fillOpacity="0.58" />
          <path d="M896,162 L994,172 L982,186 L994,200 L896,196 Z" fill="var(--doodle-b)" fillOpacity="0.54" />
          <circle cx="916" cy="128" r="4" fill="var(--background)" fillOpacity="0.86" />
        </g>
      )
    case 'halloweenMoon':
      return (
        <g>
          <path d="M990,104 A52,52 0 1,0 1022,196 A40,40 0 1,1 990,104 Z" fill="var(--doodle-b)" fillOpacity="0.62" />
          <circle cx="908" cy="196" r="24" fill="var(--doodle-accent)" fillOpacity="0.48" />
          <rect x="904" y="166" width="8" height="10" rx="2" fill="var(--doodle-a)" fillOpacity="0.6" />
        </g>
      )
    case 'christmasPine':
      return (
        <g>
          <polygon points="966,94 920,152 1012,152" fill="var(--doodle-a)" fillOpacity="0.52" />
          <polygon points="966,130 906,196 1026,196" fill="var(--doodle-a)" fillOpacity="0.62" />
          <rect x="958" y="196" width="16" height="22" rx="3" fill="var(--doodle-b)" fillOpacity="0.62" />
          <path d={fourPointStar(966, 86, 12)} fill="var(--doodle-accent)" fillOpacity="0.82" className={cn(animate && 'now-ambient-twinkle')} />
        </g>
      )
  }
}

/**
 * Minimalist Google-Doodle style SVG illustration for holidays and solar terms.
 * Anchored in the upper-right whitespace so the reading and content column stays crisp.
 */
export function OccasionDoodleArt({
  occasion,
  segment,
  animate,
  preview = false,
}: {
  occasion: AmbientOccasion
  segment: DaySegment
  animate: boolean
  preview?: boolean
}) {
  const uid = useId().replace(/:/g, '')
  const spec = resolveOccasionSpec(occasion)
  const nightBoost = segment === 'night' ? 0.16 : 0.12

  return (
    <svg
      data-slot="now-ambient-svg"
      data-scene="seasonal"
      data-occasion={spec.key}
      data-motif={spec.motif}
      viewBox={preview ? '740 45 420 215' : '0 0 1200 720'}
      preserveAspectRatio={preview ? 'xMidYMid slice' : 'xMaxYMin slice'}
      className={cn('absolute inset-0 size-full', spec.palette.varsClass)}
    >
      <defs>
        <radialGradient id={`${uid}-glow`} cx="50%" cy="50%" r="50%">
          <stop offset="0%" stopColor="var(--doodle-glow)" stopOpacity={preview ? 0.34 : nightBoost} />
          <stop offset="62%" stopColor="var(--doodle-glow)" stopOpacity={preview ? 0.12 : 0.04} />
          <stop offset="100%" stopColor="var(--doodle-glow)" stopOpacity="0" />
        </radialGradient>
      </defs>

      <circle cx="966" cy="156" r={preview ? 185 : 230} fill={`url(#${uid}-glow)`} />
      {renderMotifArt(spec.motif, animate)}
      {renderAccent(spec.accent, animate)}
    </svg>
  )
}
