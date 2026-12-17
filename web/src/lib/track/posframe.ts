// Position frame (binary message type 3, protocol v2 extension track-1,
// docs/PROTOCOL-003.md §7). Strict decoder mirroring
// crates/telemetry-track/src/position.rs; golden vectors in
// crates/telemetry-track/testdata/position-vectors.json.

export const POS_VERSION = 2;
export const MSG_POSITIONS = 3;
export const POS_HEADER_LEN = 36;
export const POS_VEHICLE_LEN = 24;
export const MAX_VEHICLES = 60;
const FRAME_RESET = 1;

export type PosQuality = 0 | 1 | 2 | 3; // unavailable, synthetic, unverified, verified

export interface VehiclePos {
  id: number;
  /** Map coordinates (m); null when unavailable (never zero). */
  xy: [number, number] | null;
  heading: number | null;
  progress: number | null;
  racePos: number | null;
  inPit: boolean | null;
  ageMs: number;
  stale: boolean;
  discontinuity: boolean;
  quality: PosQuality;
}

export interface PositionFrame {
  epoch: number;
  geometryTag: number;
  seq: bigint;
  tNs: number;
  reset: boolean;
  own: number | null;
  vehicles: VehiclePos[];
}

export class PosFrameError extends Error {
  constructor(public code: string) {
    super(`position frame: ${code}`);
  }
}

export function isPositionFrame(buf: ArrayBuffer): boolean {
  if (buf.byteLength < 2) return false;
  const b = new Uint8Array(buf, 0, 2);
  return b[1] === MSG_POSITIONS;
}

export function decodePosFrame(buf: ArrayBuffer): PositionFrame {
  const len = buf.byteLength;
  if (len < POS_HEADER_LEN) throw new PosFrameError('Short');
  if (len > POS_HEADER_LEN + MAX_VEHICLES * POS_VEHICLE_LEN) throw new PosFrameError('Length');
  const dv = new DataView(buf);
  if (dv.getUint8(0) !== POS_VERSION) throw new PosFrameError('Version');
  if (dv.getUint8(1) !== MSG_POSITIONS) throw new PosFrameError('Type');
  const flags = dv.getUint16(2, true);
  if ((flags & ~FRAME_RESET) !== 0) throw new PosFrameError('Flags');
  const n = dv.getUint8(32);
  if (n > MAX_VEHICLES) throw new PosFrameError('TooMany');
  if (dv.getUint32(4, true) !== len || len !== POS_HEADER_LEN + n * POS_VEHICLE_LEN) throw new PosFrameError('Length');
  const ownRaw = dv.getUint8(33);
  let own: number | null = null;
  if (ownRaw !== 255) {
    if (ownRaw >= n) throw new PosFrameError('Own');
    own = ownRaw;
  }
  if (dv.getUint16(34, true) !== 0) throw new PosFrameError('Reserved');
  const vehicles: VehiclePos[] = [];
  for (let k = 0; k < n; k++) {
    const o = POS_HEADER_LEN + k * POS_VEHICLE_LEN;
    const fl = dv.getUint8(o + 1);
    const q = dv.getUint8(o + 3);
    if (q > 3) throw new PosFrameError('Quality');
    const x = dv.getFloat32(o + 4, true);
    const y = dv.getFloat32(o + 8, true);
    let xy: [number, number] | null = null;
    if (fl & 1) {
      if (!Number.isFinite(x) || !Number.isFinite(y)) throw new PosFrameError('Invalid');
      xy = [x, y];
    }
    const opt = (bit: number, v: number): number | null => {
      if (!(fl & bit)) return null;
      if (!Number.isFinite(v)) throw new PosFrameError('Invalid');
      return v;
    };
    vehicles.push({
      id: dv.getUint8(o),
      xy,
      heading: opt(8, dv.getFloat32(o + 12, true)),
      progress: opt(16, dv.getFloat32(o + 16, true)),
      racePos: fl & 32 ? dv.getUint8(o + 2) : null,
      inPit: fl & 64 ? (fl & 128) !== 0 : null,
      ageMs: dv.getUint32(o + 20, true),
      stale: (fl & 2) !== 0,
      discontinuity: (fl & 4) !== 0,
      quality: q as PosQuality,
    });
  }
  return {
    epoch: dv.getUint32(8, true),
    geometryTag: dv.getUint32(12, true),
    seq: dv.getBigUint64(16, true),
    tNs: Number(dv.getBigInt64(24, true)),
    reset: (flags & FRAME_RESET) !== 0,
    own,
    vehicles,
  };
}
