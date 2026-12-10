import { existsSync } from 'node:fs';
import { resolve } from 'node:path';

export function simtelBin(): string {
  if (process.env.SIMTEL_BIN) return process.env.SIMTEL_BIN;
  const exe = process.platform === 'win32' ? 'simtel.exe' : 'simtel';
  for (const p of [resolve('..', 'target', 'debug', exe), resolve('..', 'target', 'release', exe)]) if (existsSync(p)) return p;
  throw new Error('simtel binary not found; build it (cargo build -p telemetry-cli) or set SIMTEL_BIN');
}
