<script lang="ts">
  // reference.trace v1 (ADR-0008): comparison against reference distance.
  // Delta mode plots the estimated delta of every slot; speed mode plots
  // each reference's speed (dashed / dotted ...) and the current speed
  // reconstructed from the speed delta (solid). Lines break where the
  // comparison is unavailable; provisional parts are drawn faint; recently
  // revised spans are marked. Optional lookahead shows reference data ahead
  // of the current position (never future current samples).
  import { api2 } from '../api';
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { niceTicks, prepare } from '../plot/draw';
  import { observe, plotTheme } from '../plot/observe';
  import { seriesColor } from '../plot/palette';
  import { Q, type CmpPoint } from '../protocol/cmpframe';
  import { SLOT_DASH, SLOT_NAMES } from '../reference/format';
  import { cfgNum, cfgStr } from './common';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  let box: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let size = $state({ w: 0, h: 0 });
  let visible = $state(true);
  let hoverX = $state<number | null>(null);
  let readout = $state('');

  const metric = $derived(cfgStr(inst.config, 'metric', 'delta'));
  const windowM = $derived(cfgNum(inst.config, 'window_m', 1500));
  const lookM = $derived(cfgNum(inst.config, 'lookahead_m', 0));
  const showOverlays = $derived(inst.config.show_overlays !== false);

  // reference speed traces (reference data only; cached per reference)
  const traces = new Map<string, { d: number[]; v: number[] } | 'loading' | 'failed'>();
  let traceNonce = $state(0);
  function refSpeed(id: string): { d: number[]; v: number[] } | null {
    const t = traces.get(id);
    if (t === undefined) {
      traces.set(id, 'loading');
      api2
        .trace(id, ['speed'])
        .then((r) => {
          const c = r.channels.find((x) => x.role === 'speed');
          traces.set(id, c?.d_m && c.v ? { d: c.d_m, v: c.v } : 'failed');
          traceNonce++;
        })
        .catch(() => {
          traces.set(id, 'failed');
          traceNonce++;
        });
      return null;
    }
    return typeof t === 'object' ? t : null;
  }
  function interp(t: { d: number[]; v: number[] }, u: number): number {
    const d = t.d;
    let lo = 0;
    let hi = d.length - 1;
    if (!(u >= d[0]! && u <= d[hi]!)) return NaN;
    while (hi - lo > 1) {
      const m = (lo + hi) >> 1;
      if (d[m]! <= u) lo = m;
      else hi = m;
    }
    const f = d[hi]! > d[lo]! ? (u - d[lo]!) / (d[hi]! - d[lo]!) : 0;
    return t.v[lo]! + f * (t.v[hi]! - t.v[lo]!);
  }

  const slots = $derived.by(() => {
    void app.tel.tick;
    void traceNonce;
    const st = app.tel.cmp.state;
    return (st?.slots ?? []).filter((s) => s.status === 'active' && (showOverlays || s.slot === 0));
  });

  function draw() {
    if (!canvas || !visible) return;
    const c = prepare(canvas, size.w, size.h);
    if (!c) return;
    const th = plotTheme();
    const ctx = c.ctx;
    ctx.font = th.font;
    const cmp = app.tel.cmp;
    const prim = slots.find((s) => s.slot === 0) ?? slots[0];
    if (!prim) return;
    // the newest point with a known reference position (the very newest
    // may be unavailable, e.g. beyond the provisional horizon)
    const pp = cmp.slots[prim.slot]?.points ?? [];
    let uNow = 0;
    for (let i = pp.length - 1; i >= 0; i--) {
      if (Number.isFinite(pp[i]!.u)) {
        uNow = pp[i]!.u;
        break;
      }
    }
    const x0 = Math.max(0, uNow - windowM);
    const x1 = uNow + (metric === 'speed' ? lookM : 0) || x0 + windowM;
    const r = { x: 40, y: 6, w: size.w - 48, h: size.h - 24 };
    if (r.w < 20 || r.h < 20) return;
    // collect lines
    type Line = { color: string; dash: number[]; pts: { x: number; y: number; faint: boolean }[]; breaks: Set<number> };
    const lines: Line[] = [];
    for (const s of slots) {
      const data: CmpPoint[] = cmp.slots[s.slot]?.points ?? [];
      const color = seriesColor('', s.slot + 1, app.prefs.safePalette);
      const ref = metric === 'speed' ? refSpeed(s.reference_id) : null;
      const pts: Line['pts'] = [];
      const breaks = new Set<number>();
      for (const p of data) {
        if (!Number.isFinite(p.u) || p.u < x0 || p.u > x1) continue;
        let y = NaN;
        if (metric === 'speed') {
          if (s.slot === prim.slot && ref) y = (interp(ref, p.u) + p.dv) * 3.6;
        } else y = p.delta;
        if (p.q === Q.unavailable || !Number.isFinite(y)) {
          breaks.add(pts.length);
          continue;
        }
        pts.push({ x: p.u, y, faint: p.q !== Q.anchored });
      }
      if (metric === 'speed') {
        if (ref) {
          // reference speed (reference data, may extend into the lookahead)
          const rp: Line['pts'] = [];
          for (let i = 0; i < ref.d.length; i++) if (ref.d[i]! >= x0 && ref.d[i]! <= x1) rp.push({ x: ref.d[i]!, y: ref.v[i]! * 3.6, faint: false });
          lines.push({ color, dash: SLOT_DASH[s.slot]!, pts: rp, breaks: new Set() });
        }
        if (s.slot === prim.slot) lines.push({ color: seriesColor('motec.SPEED', 0, app.prefs.safePalette), dash: [], pts, breaks });
      } else {
        lines.push({ color, dash: SLOT_DASH[s.slot]!, pts, breaks });
      }
    }
    let lo = Infinity;
    let hi = -Infinity;
    for (const l of lines) for (const p of l.pts) {
      lo = Math.min(lo, p.y);
      hi = Math.max(hi, p.y);
    }
    if (!Number.isFinite(lo)) {
      lo = metric === 'speed' ? 0 : -1;
      hi = metric === 'speed' ? 100 : 1;
    }
    if (metric === 'delta') {
      const m = Math.max(0.5, Math.abs(lo), Math.abs(hi)) * 1.1;
      lo = -m;
      hi = m;
    } else {
      const pad = Math.max(1, (hi - lo) * 0.08);
      lo -= pad;
      hi += pad;
    }
    const X = (u: number) => r.x + ((u - x0) / Math.max(1, x1 - x0)) * r.w;
    const Y = (v: number) => r.y + r.h - ((v - lo) / (hi - lo)) * r.h;
    ctx.strokeStyle = th.grid;
    ctx.fillStyle = th.text;
    ctx.lineWidth = 1;
    for (const v of niceTicks(lo, hi, 4)) {
      ctx.beginPath();
      ctx.moveTo(r.x, Y(v));
      ctx.lineTo(r.x + r.w, Y(v));
      ctx.stroke();
      ctx.textAlign = 'right';
      ctx.textBaseline = 'middle';
      ctx.fillText(String(Math.round(v * 100) / 100), r.x - 4, Y(v));
    }
    for (const v of niceTicks(x0, x1, 5)) {
      ctx.textAlign = 'center';
      ctx.textBaseline = 'top';
      ctx.fillText(`${Math.round(v)} m`, X(v), r.y + r.h + 3);
    }
    ctx.strokeStyle = th.axis;
    ctx.strokeRect(r.x + 0.5, r.y + 0.5, r.w - 1, r.h - 1);
    if (metric === 'delta') {
      ctx.strokeStyle = th.axis;
      ctx.beginPath();
      ctx.moveTo(r.x, Y(0));
      ctx.lineTo(r.x + r.w, Y(0));
      ctx.stroke();
    }
    // revised spans of the primary (time ranges mapped through its points)
    const ps = cmp.slots[prim.slot];
    if (ps) {
      ctx.fillStyle = th.pinned;
      for (const rv of ps.revised.slice(-8)) {
        const a = ps.points.find((p) => p.t >= rv.from);
        const b = [...ps.points].reverse().find((p) => p.t <= rv.to);
        if (!a || !b || !Number.isFinite(a.u) || !Number.isFinite(b.u)) continue;
        const xa = Math.max(r.x, X(a.u));
        const xb = Math.min(r.x + r.w, X(b.u));
        if (xb > xa) ctx.fillRect(xa, r.y + r.h - 3, xb - xa, 3);
      }
    }
    ctx.save();
    ctx.beginPath();
    ctx.rect(r.x, r.y, r.w, r.h);
    ctx.clip();
    for (const l of lines) {
      ctx.strokeStyle = l.color;
      ctx.setLineDash(l.dash);
      ctx.lineWidth = 1.6;
      for (let i = 1; i < l.pts.length; i++) {
        if (l.breaks.has(i)) continue;
        const a = l.pts[i - 1]!;
        const b = l.pts[i]!;
        ctx.globalAlpha = a.faint || b.faint ? 0.4 : 1;
        ctx.beginPath();
        ctx.moveTo(X(a.x), Y(a.y));
        ctx.lineTo(X(b.x), Y(b.y));
        ctx.stroke();
      }
    }
    ctx.globalAlpha = 1;
    ctx.setLineDash([]);
    // current position
    ctx.strokeStyle = th.cursor;
    ctx.beginPath();
    ctx.moveTo(X(uNow), r.y);
    ctx.lineTo(X(uNow), r.y + r.h);
    ctx.stroke();
    if (hoverX !== null && hoverX >= r.x && hoverX <= r.x + r.w) {
      const u = x0 + ((hoverX - r.x) / r.w) * (x1 - x0);
      ctx.strokeStyle = th.pinned;
      ctx.beginPath();
      ctx.moveTo(hoverX, r.y);
      ctx.lineTo(hoverX, r.y + r.h);
      ctx.stroke();
      const near = (cmp.slots[prim.slot]?.points ?? []).reduce<CmpPoint | null>((best, p) => (Number.isFinite(p.u) && (!best || Math.abs(p.u - u) < Math.abs(best.u - u)) ? p : best), null);
      readout = near ? `${Math.round(u)} m · Δ ${Number.isFinite(near.delta) ? near.delta.toFixed(2) + ' s' : '—'} (${near.q === Q.anchored ? 'anchored estimate' : near.q === Q.provisional ? 'provisional' : 'unavailable'})` : '';
    } else readout = '';
    ctx.restore();
  }

  $effect(() => {
    if (!box) return;
    return observe(box, (w, h) => (size = { w, h }), (v) => (visible = v));
  });
  $effect(() => {
    void app.tel.tick;
    void size;
    void visible;
    void slots;
    void hoverX;
    void metric;
    draw();
  });
</script>

<div class="reftrace" role="group" aria-label="Reference trace ({metric === 'speed' ? 'speed' : 'estimated delta'} over reference distance)">
  <div class="plot-head">
    <span class="label">{metric === 'speed' ? 'Speed vs reference' : 'Estimated delta'}</span>
    <span class="lmeta">
      {#if !slots.length}Select a reference{:else}
        {metric === 'speed' ? 'km/h · current solid (from Δv)' : 's · positive = slower'} ·
        {#each slots as s (s.slot)}<span class="leg" style:--c={seriesColor('', s.slot + 1, app.prefs.safePalette)}>{SLOT_NAMES[s.slot]}{s.slot === 0 ? ' dashed' : ''}: {s.label || s.reference_id}</span>{/each}
        · faint = provisional · bar = revised{#if lookM && metric === 'speed'} · lookahead {lookM} m (reference only){/if}
      {/if}
    </span>
  </div>
  <div class="plot-body" bind:this={box} role="presentation" onpointermove={(e) => (hoverX = e.offsetX)} onpointerleave={() => (hoverX = null)}>
    <canvas bind:this={canvas} aria-label="Reference trace{readout ? `: ${readout}` : ''}"></canvas>
    {#if !slots.length}<p class="overlay">{app.tel.cmp.state?.reasons?.[0] ?? 'Select a reference'}</p>{/if}
    {#if readout}<p class="readout tabular">{readout}</p>{/if}
  </div>
</div>

<style>
  .leg { border-bottom: 2px solid var(--c); margin-right: 6px; }
  .readout { position: absolute; right: 8px; top: 4px; margin: 0; font-size: 11px; background: var(--panel, #11161d); padding: 1px 4px; border-radius: 3px; }
  .plot-body { position: relative; }
</style>
