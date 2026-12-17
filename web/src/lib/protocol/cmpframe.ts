// Comparison frame decoder (binary message type 2, docs/PROTOCOL-003.md).
// Mirrors the strict Rust decoder (`telemetry_server::comparison`).

export const CMP_VERSION = 2;
export const MSG_COMPARISON = 2;
export const CMP_HEADER_LEN = 36;
export const CMP_BLOCK_LEN = 12;
export const CMP_POINT_LEN = 26;
export const CMP_MAX_SLOTS = 4;
export const CMP_MAX_POINTS = 16;
export const CMP_FLAG_DECIMATED = 1;
export const CMP_BLOCK_DECIMATED = 1;

/** Alignment quality codes (ADR-0006 §5). */
export const Q = { unavailable: 0, provisional: 1, anchored: 2, normalized: 3, distance_only: 4, position: 5 } as const;

/** One comparison point; NaN = no value. */
export interface CmpPoint {
  t: number;
  u: number;
  delta: number;
  dv: number;
  h: number;
  q: number;
  r: number;
  /** Time / speed scale (snapshots and corrections only; NaN in frames). */
  st: number;
  sv: number;
}

export interface CmpBlock {
  slot: number;
  decimated: boolean;
  revision: number;
  tag: number;
  points: CmpPoint[];
}

export interface CmpFrame {
  flags: number;
  epoch: number;
  generation: number;
  seq: bigint;
  positionNs: number;
  blocks: CmpBlock[];
}

export class CmpFrameError extends Error {
  constructor(public readonly code: string) {
    super(`invalid comparison frame: ${code}`);
  }
}

export function isComparisonFrame(buf: ArrayBuffer): boolean {
  return buf.byteLength >= 2 && new DataView(buf).getUint8(1) === MSG_COMPARISON;
}

export function decodeCmpFrame(buf: ArrayBuffer): CmpFrame {
  const len = buf.byteLength;
  if (len < CMP_HEADER_LEN) throw new CmpFrameError('short');
  if (len > 1 << 20) throw new CmpFrameError('too_large');
  const dv = new DataView(buf);
  if (dv.getUint8(0) !== CMP_VERSION || dv.getUint8(1) !== MSG_COMPARISON) throw new CmpFrameError('version_or_type');
  const flags = dv.getUint16(2, true);
  if ((flags & ~CMP_FLAG_DECIMATED) !== 0 || dv.getUint16(34, true) !== 0) throw new CmpFrameError('flags');
  if (dv.getUint32(4, true) !== len) throw new CmpFrameError('length');
  const nb = dv.getUint16(32, true);
  if (nb > CMP_MAX_SLOTS) throw new CmpFrameError('blocks');
  const f: CmpFrame = {
    flags,
    epoch: dv.getUint32(8, true),
    generation: dv.getUint32(12, true),
    seq: dv.getBigUint64(16, true),
    positionNs: Number(dv.getBigInt64(24, true)),
    blocks: [],
  };
  let o = CMP_HEADER_LEN;
  const seen = new Set<number>();
  for (let b = 0; b < nb; b++) {
    if (len - o < CMP_BLOCK_LEN) throw new CmpFrameError('overrun');
    const slot = dv.getUint8(o);
    const bflags = dv.getUint8(o + 1);
    const n = dv.getUint16(o + 2, true);
    const revision = dv.getUint32(o + 4, true);
    const tag = dv.getUint32(o + 8, true);
    if (slot >= CMP_MAX_SLOTS || seen.has(slot)) throw new CmpFrameError('slot');
    seen.add(slot);
    if ((bflags & ~CMP_BLOCK_DECIMATED) !== 0) throw new CmpFrameError('flags');
    if (n === 0 || n > CMP_MAX_POINTS) throw new CmpFrameError('count');
    o += CMP_BLOCK_LEN;
    if (len - o < n * CMP_POINT_LEN) throw new CmpFrameError('overrun');
    const points: CmpPoint[] = [];
    let prev = -Infinity;
    for (let i = 0; i < n; i++) {
      const t = Number(dv.getBigInt64(o, true));
      if (t < prev) throw new CmpFrameError('time_order');
      prev = t;
      const u = dv.getFloat32(o + 8, true);
      const delta = dv.getFloat32(o + 12, true);
      const dvv = dv.getFloat32(o + 16, true);
      const h = dv.getFloat32(o + 20, true);
      const q = dv.getUint8(o + 24);
      const r = dv.getUint8(o + 25);
      if (q > 5 || r > 11) throw new CmpFrameError('enum');
      if ([u, delta, dvv, h].some((x) => x === Infinity || x === -Infinity)) throw new CmpFrameError('non_finite');
      points.push({ t, u, delta, dv: dvv, h, q, r, st: NaN, sv: NaN });
      o += CMP_POINT_LEN;
    }
    f.blocks.push({ slot, decimated: (bflags & CMP_BLOCK_DECIMATED) !== 0, revision, tag, points });
  }
  if (o !== len) throw new CmpFrameError('trailing');
  return f;
}

/** JSON point array `[t_ns, u_m, delta_s, dv_mps, h_m, quality, reason, sigma_t_s, sigma_v_mps]`. */
export function pointFromJson(a: unknown): CmpPoint | null {
  if (!Array.isArray(a) || a.length < 7) return null;
  const n = (x: unknown) => (typeof x === 'number' && Number.isFinite(x) ? x : NaN);
  const t = a[0];
  const q = a[5];
  const r = a[6];
  if (typeof t !== 'number' || !Number.isFinite(t) || typeof q !== 'number' || typeof r !== 'number' || q < 0 || q > 5 || r < 0 || r > 11) return null;
  return { t, u: n(a[1]), delta: n(a[2]), dv: n(a[3]), h: n(a[4]), q, r, st: n(a[7]), sv: n(a[8]) };
}
