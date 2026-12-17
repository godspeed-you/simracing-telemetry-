<script lang="ts">
  // reference.events v1 (ADR-0008): offline comparison of one interval of
  // the loaded session against the shared selection: segment times between
  // matched anchors and event differences, with the significance caveat.
  // Read-only for viewers (it never changes the shared comparison). Export
  // downloads the versioned report and CSV files.
  import { api2, ApiError, type IntervalInfo, type ReferenceInfo } from '../api';
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  type Seg = { id: string; ref_s: number | null; cur_s: number | null; diff_s: number | null; scale_s: number | null; directional: boolean; missing: string | null };
  type Ev = { window: string; event: string; diff_m: number | null; scale_m: number | null; quality: string; directional: boolean; missing: string | null; ref_value: number | null; cur_value: number | null };
  type Slot = { slot: number; available: boolean; unavailable_reason: string | null; reference: { id: string; label: string; version: number }; summary: { final_delta_s: number | null; final_delta_resolution_s: number | null; anchors_accepted: number; anchors_rejected: number; coverage: Record<string, number>; notes: string[] }; analysis: { segments: Seg[]; events: Ev[] } };

  const sessionId = $derived(app.tel.srcState?.session_id ?? null);
  let intervals = $state<IntervalInfo[]>([]);
  let chosen = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let result = $state<{ slots: Slot[]; type: string; current: { class: string; reasons: string[] } } | null>(null);
  let tab = $state<'events' | 'segments'>('events');
  // partial inspection (separate comparison type: a partial-inspection
  // reference and a user-selected current start; never a lap delta)
  let mode = $state<'interval' | 'partial'>('interval');
  let partialRefs = $state<ReferenceInfo[]>([]);
  let partialRef = $state('');
  let partialStartS = $state(0);
  const showAll = $derived(inst.config.show_insignificant !== false);

  $effect(() => {
    const id = sessionId;
    intervals = [];
    result = null;
    if (!id) return;
    api2
      .analysis(id)
      .then((a) => {
        intervals = a.analysis.intervals.filter((i) => i.start.source !== 'edge');
        // default: the latest finished marker-bounded interval, else the
        // first consistent one
        const full = intervals.filter((i) => i.start.source === 'ldx' && i.end.source === 'ldx');
        const done = full.filter((i) => i.end.t_ns <= app.tel.positionNs);
        chosen = (done[done.length - 1] ?? intervals.find((i) => i.class === 'consistent') ?? full[0] ?? intervals[0])?.key ?? '';
      })
      .catch((e: unknown) => (error = e instanceof ApiError ? e.message : 'analysis unavailable'));
  });

  $effect(() => {
    if (mode !== 'partial') return;
    api2
      .references()
      .then((r) => {
        partialRefs = r.references.filter((x) => x.kind === 'partial-inspection' && x.status === 'active');
        if (!partialRef && partialRefs[0]) partialRef = partialRefs[0].id;
      })
      .catch(() => (partialRefs = []));
  });
  const refs = $derived.by(() => {
    void app.tel.tick;
    return (app.tel.cmp.state?.slots ?? []).map((s) => s.reference_id);
  });

  async function run(): Promise<void> {
    const partial = mode === 'partial';
    if (!sessionId || !chosen || (partial ? !partialRef : !refs.length)) return;
    busy = true;
    error = null;
    try {
      const req = partial
        ? { session_id: sessionId, interval_key: chosen, references: [partialRef], partial_start_ns: Math.round(partialStartS * 1e9) }
        : { session_id: sessionId, interval_key: chosen, references: refs };
      const r = (await api2.compare(req)) as { payload: { slots: Slot[]; comparison_type: string; current: { class: string; reasons: string[] } } };
      result = { slots: r.payload.slots, type: r.payload.comparison_type, current: r.payload.current };
    } catch (e) {
      error = e instanceof ApiError ? `${e.code}: ${e.message}` : 'comparison failed';
    } finally {
      busy = false;
    }
  }

  function download(name: string, body: string, type: string): void {
    const url = URL.createObjectURL(new Blob([body], { type }));
    const a = document.createElement('a');
    a.href = url;
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  async function exportReport(): Promise<void> {
    if (!sessionId || !chosen || !refs.length) return;
    busy = true;
    error = null;
    try {
      const r = await api2.export({ session_id: sessionId, interval_key: chosen, references: refs });
      const base = `simtel-comparison-${sessionId}-${chosen.split(':')[0]}`;
      download(`${base}.json`, JSON.stringify(r.report, null, 2), 'application/json');
      download(`${base}-traces.csv`, r.traces_csv, 'text/csv');
      download(`${base}-events.csv`, r.events_csv, 'text/csv');
    } catch (e) {
      error = e instanceof ApiError ? `${e.code}: ${e.message}` : 'export failed';
    } finally {
      busy = false;
    }
  }

  const f = (x: number | null, d = 1) => (x === null || !Number.isFinite(x) ? '—' : `${x > 0 ? '+' : ''}${x.toFixed(d)}`);
  function evText(e: Ev): string {
    if (e.missing) return e.missing;
    if (e.diff_m === null) return 'not compared';
    if (!e.directional) return 'within estimated alignment uncertainty';
    return `current ${e.diff_m > 0 ? 'later' : 'earlier'} by ${Math.abs(Math.round(e.diff_m))} m (estimated)`;
  }
</script>

<div class="refevents" role="group" aria-label="Reference events and segments">
  <div class="head">
    <span class="label">Events · offline</span>
    <select aria-label="Interval" bind:value={chosen} disabled={!intervals.length}>
      {#each intervals as i (i.key)}
        <option value={i.key}>#{i.index} {i.class} · {(i.duration_ns / 1e9).toFixed(1)} s</option>
      {/each}
    </select>
    <select aria-label="Comparison type" bind:value={mode}>
      <option value="interval">Interval vs shared references</option>
      <option value="partial">Partial inspection</option>
    </select>
    {#if mode === 'partial'}
      <select aria-label="Partial-inspection reference" bind:value={partialRef}>
        {#each partialRefs as r (r.id)}<option value={r.id}>{r.label || r.id}</option>{:else}<option value="">no partial-inspection reference</option>{/each}
      </select>
      <label class="start">start <input type="number" min="0" step="0.1" aria-label="Current start (s since recording start)" bind:value={partialStartS} /> s</label>
    {/if}
    <button class="btn small" onclick={run} disabled={busy || !chosen || (mode === 'partial' ? !partialRef : !refs.length)}>{busy ? 'Working…' : 'Compare'}</button>
    <button class="btn small" onclick={exportReport} disabled={busy || !refs.length || !chosen}>Export</button>
  </div>
  {#if mode === 'interval' && !refs.length}
    <p class="note">Select a reference to compare.</p>
  {:else if mode === 'partial' && !result && !error}
    <p class="note">Partial inspection compares a user-selected span (a partial-inspection reference) from the chosen current start. It is a separate comparison type: no interval delta, no lap claim, no extrapolation.</p>
  {:else if error}
    <p class="note err">{error}</p>
  {:else if !result}
    <p class="note">Offline comparison of the whole interval (uses the full interval, unlike the live view). Durations are marker-to-marker, unverified.</p>
  {:else}
    <div class="tabs" role="tablist">
      <button role="tab" aria-selected={tab === 'events'} onclick={() => (tab = 'events')}>Events</button>
      <button role="tab" aria-selected={tab === 'segments'} onclick={() => (tab = 'segments')}>Segments</button>
    </div>
    <div class="scroll">
      {#each result.slots as s (s.slot)}
        <h4>{s.slot === 0 ? 'Primary' : `Overlay ${s.slot}`}: {s.reference.label || s.reference.id} v{s.reference.version}</h4>
        {#if !s.available}
          <p class="note">— {s.unavailable_reason}</p>
        {:else}
          <p class="note">
            interval Δ {s.summary.final_delta_s === null ? '—' : `${f(s.summary.final_delta_s)} s (estimated)`} · anchors {s.summary.anchors_accepted} matched, {s.summary.anchors_rejected} rejected
            {#each s.summary.notes as n (n)}<span> · {n}</span>{/each}
          </p>
          {#if tab === 'events'}
            <table>
              <thead><tr><th>Anchor</th><th>Event</th><th>Δ position</th><th>Scale</th><th>Result</th></tr></thead>
              <tbody>
                {#each s.analysis.events.filter((e) => showAll || e.directional) as e, k (k)}
                  <tr class:dir={e.directional}>
                    <td>{e.window}</td><td>{e.event.replace('_', ' ')}</td>
                    <td class="tabular">{e.diff_m === null ? '—' : `${f(e.diff_m, 0)} m`}</td>
                    <td class="tabular">{e.scale_m === null ? '—' : `±${e.scale_m.toFixed(0)} m`}</td>
                    <td>{evText(e)}{e.event === 'min_speed' && e.cur_value !== null && e.ref_value !== null ? ` · min ${(e.cur_value * 3.6).toFixed(0)} vs ${(e.ref_value * 3.6).toFixed(0)} km/h` : ''}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <table>
              <thead><tr><th>Segment</th><th>Reference</th><th>Current</th><th>Δ</th><th>Note</th></tr></thead>
              <tbody>
                {#each s.analysis.segments as g (g.id)}
                  <tr class:dir={g.directional}>
                    <td>{g.id}</td>
                    <td class="tabular">{g.ref_s === null ? '—' : g.ref_s.toFixed(2)} s</td>
                    <td class="tabular">{g.cur_s === null ? '—' : g.cur_s.toFixed(2)} s</td>
                    <td class="tabular">{g.diff_s === null ? '—' : `${f(g.diff_s, 2)} s`}</td>
                    <td>{g.missing ?? (g.directional ? 'estimated' : 'within estimated uncertainty')}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}
        {/if}
      {/each}
      <p class="note">Anchor IDs are matched curvature features, not corner names. Positions are estimated; heuristic scales are not confidence intervals. No personal best or official lap time is claimed.</p>
    </div>
  {/if}
</div>

<style>
  .refevents { display: flex; flex-direction: column; min-height: 0; height: 100%; }
  .refevents .head { display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
  .refevents select { max-width: 14em; }
  .refevents .start input { width: 5em; }
  .refevents .scroll { overflow: auto; min-height: 0; flex: 1 1 auto; -webkit-overflow-scrolling: touch; }
  .refevents table { border-collapse: collapse; width: 100%; font-size: 12px; }
  .refevents th, .refevents td { text-align: left; padding: 2px 6px; border-bottom: 1px solid var(--grid, #1f2733); white-space: nowrap; }
  .refevents tr.dir td { font-weight: 600; }
  .refevents h4 { margin: 6px 0 2px; font-size: 12px; }
  .refevents .tabs button[aria-selected='true'] { text-decoration: underline; }
  .err { color: var(--bad, #ff6b6b); }
</style>
