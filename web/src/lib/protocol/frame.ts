// Telemetry frame decoder (docs/PROTOCOL-002.md §5; protocol 2 frames are
// identical with version byte 2, docs/PROTOCOL-003.md). Mirrors the strict
// Rust decoder: every length and index is validated before use.

export const PROTOCOL_VERSION = 1;
/** Versions this dashboard negotiates, highest first. */
export const SUPPORTED_PROTOCOLS = [2, 1] as const;
export const MSG_FRAME = 1;
export const HEADER_LEN = 48;
export const BLOCK_HEADER_LEN = 12;
export const SAMPLE_LEN = 17;
export const MAX_BLOCK_SAMPLES = 64;
export const MAX_BLOCKS = 256;
export const MAX_MESSAGE = 1 << 20;
export const FLAG_DECIMATED = 1;
export const BLOCK_DECIMATED = 1;

export const V_VALID = 0;
export const V_INVALID = 1;
export const V_STALE = 2;
export const V_GAP = 3;

export interface FrameBlock {
  channel: number;
  decimated: boolean;
  represented: number;
  /** Session time in ns (exact as bigint is unnecessary: < 2^53 ns ≈ 104 days). */
  t: Float64Array;
  v: Float64Array;
  validity: Uint8Array;
}

export interface Frame {
  flags: number;
  epoch: number;
  rateHz: number;
  seq: bigint;
  positionNs: number;
  flushUs: number;
  oldestIngestUs: number;
  blocks: FrameBlock[];
}

export class FrameError extends Error {
  constructor(public readonly code: string) {
    super(`invalid frame: ${code}`);
  }
}

function i64(dv: DataView, o: number): number {
  return Number(dv.getBigInt64(o, true));
}
function u64n(dv: DataView, o: number): number {
  return Number(dv.getBigUint64(o, true));
}

/** Strict decode. `channelCount` is the number of channels in the schema;
 * `version` the negotiated protocol (the version byte must match). */
export function decodeFrame(buf: ArrayBuffer, channelCount: number, version = PROTOCOL_VERSION): Frame {
  const len = buf.byteLength;
  if (len > MAX_MESSAGE) throw new FrameError('TooLarge');
  if (len < HEADER_LEN) throw new FrameError('Short');
  const dv = new DataView(buf);
  const ver = dv.getUint8(0);
  if (ver !== version) throw new FrameError('Version');
  const typ = dv.getUint8(1);
  if (typ !== MSG_FRAME) throw new FrameError('Type');
  const flags = dv.getUint16(2, true);
  if ((flags & ~FLAG_DECIMATED) !== 0) throw new FrameError('Flags');
  const declared = dv.getUint32(4, true);
  if (declared !== len) throw new FrameError('Length');
  const nblocks = dv.getUint16(14, true);
  if (nblocks > MAX_BLOCKS) throw new FrameError('TooManyBlocks');
  const frame: Frame = {
    flags,
    epoch: dv.getUint32(8, true),
    rateHz: dv.getUint16(12, true),
    seq: dv.getBigUint64(16, true),
    positionNs: i64(dv, 24),
    flushUs: u64n(dv, 32),
    oldestIngestUs: u64n(dv, 40),
    blocks: [],
  };
  let o = HEADER_LEN;
  for (let b = 0; b < nblocks; b++) {
    if (len - o < BLOCK_HEADER_LEN) throw new FrameError('BlockOverrun');
    const channel = dv.getUint32(o, true);
    const n = dv.getUint16(o + 4, true);
    const bflags = dv.getUint8(o + 6);
    const reserved = dv.getUint8(o + 7);
    const represented = dv.getUint32(o + 8, true);
    if (channel >= channelCount) throw new FrameError('Channel');
    if (n === 0 || n > MAX_BLOCK_SAMPLES) throw new FrameError('SampleCount');
    if ((bflags & ~BLOCK_DECIMATED) !== 0 || reserved !== 0) throw new FrameError('Flags');
    if (represented < n) throw new FrameError('Represented');
    o += BLOCK_HEADER_LEN;
    if (len - o < n * SAMPLE_LEN) throw new FrameError('BlockOverrun');
    const t = new Float64Array(n);
    const v = new Float64Array(n);
    const validity = new Uint8Array(n);
    let prev = -Infinity;
    for (let i = 0; i < n; i++) {
      const tn = i64(dv, o);
      const val = dv.getFloat64(o + 8, true);
      const vy = dv.getUint8(o + 16);
      if (tn < prev) throw new FrameError('TimeOrder');
      prev = tn;
      if (vy > V_GAP) throw new FrameError('Validity');
      if ((vy === V_VALID || vy === V_STALE) && !Number.isFinite(val)) throw new FrameError('NonFinite');
      t[i] = tn;
      v[i] = val;
      validity[i] = vy;
      o += SAMPLE_LEN;
    }
    frame.blocks.push({ channel, decimated: (bflags & BLOCK_DECIMATED) !== 0, represented, t, v, validity });
  }
  if (o !== len) throw new FrameError('Trailing');
  return frame;
}
