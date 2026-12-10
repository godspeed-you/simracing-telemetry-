import { execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { simtelBin } from './bin';

/** Build a synthetic store: the dashboard fixture plus the small fixture (different channel names). */
export default function globalSetup(): void {
  const dir = mkdtempSync(join(tmpdir(), 'simtel-e2e-'));
  const bin = simtelBin();
  const store = join(dir, 'store');
  execFileSync(bin, ['synth-ld', '--out', join(dir, 'dash.ld'), '--profile', 'dashboard'], { stdio: 'pipe' });
  execFileSync(bin, ['synth-ld', '--out', join(dir, 'small.ld'), '--profile', 'small'], { stdio: 'pipe' });
  execFileSync(bin, ['import', join(dir, 'dash.ld'), '--store', store], { stdio: 'pipe' });
  execFileSync(bin, ['import', join(dir, 'small.ld'), '--store', store], { stdio: 'pipe' });
  const list = JSON.parse(execFileSync(bin, ['list', '--store', store, '--json'], { encoding: 'utf8' })) as unknown;
  const items = (Array.isArray(list) ? list : (list as { sessions: unknown[] }).sessions) as { id: string; channel_count?: number }[];
  writeFileSync(join(dir, 'fixture.json'), JSON.stringify({ store, sessions: items.map((s) => s.id) }));
  process.env.SIMTEL_E2E_DIR = dir;
}
