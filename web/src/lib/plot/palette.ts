// Series colors and line styles. Color never carries meaning alone: every
// series also has a label and a distinct dash pattern by position.

const SEMANTIC: Record<string, string> = {
  'motec.THROTTLE': 'throttle',
  'motec.BRAKE': 'brake',
  'motec.SPEED': 'speed',
  'motec.STEERANGLE': 'steer',
  'motec.CLUTCH': 'clutch',
};

const DEFAULT: Record<string, string> = {
  throttle: '#3ecf6e',
  brake: '#ff5a5f',
  speed: '#4aa3ff',
  steer: '#f5b041',
  clutch: '#b48cff',
};

// Okabe–Ito based color-safe palette.
const SAFE: Record<string, string> = {
  throttle: '#009e73',
  brake: '#d55e00',
  speed: '#56b4e9',
  steer: '#e69f00',
  clutch: '#cc79a7',
};

const SEQ_DEFAULT = ['#4aa3ff', '#f5b041', '#3ecf6e', '#ff5a5f', '#b48cff', '#5ad6d0'];
const SEQ_SAFE = ['#56b4e9', '#e69f00', '#009e73', '#d55e00', '#cc79a7', '#f0e442'];

export const DASHES: number[][] = [[], [7, 4], [2, 3], [9, 3, 2, 3]];
export const DASH_NAMES = ['solid', 'dashed', 'dotted', 'dash-dot'];

export function seriesColor(id: string, index: number, safe: boolean): string {
  const sem = SEMANTIC[id];
  if (sem) return (safe ? SAFE : DEFAULT)[sem]!;
  const seq = safe ? SEQ_SAFE : SEQ_DEFAULT;
  return seq[index % seq.length]!;
}

export function toneColor(tone: string, safe: boolean): string {
  return (safe ? SAFE : DEFAULT)[tone] ?? '#9aa4b2';
}
