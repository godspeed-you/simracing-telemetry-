<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { V_VALID } from '../protocol/frame';
  import { niceTicks, prepare } from '../plot/draw';
  import { observe, plotTheme } from '../plot/observe';
  import { formatNumber } from '../units';
  import { cfgNum, cfgStr } from './common';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const tel = app.tel;
  const view = app.view;
  let box: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let size = $state({ w: 0, h: 0 });
  let visible = $state(true);

  const latId = $derived(cfgStr(inst.config, 'lat'));
  const lonId = $derived(cfgStr(inst.config, 'lon'));
  const windowNs = $derived(cfgNum(inst.config, 'window_s', 10) * 1e9);
  const tolNs = $derived(cfgNum(inst.config, 'max_gap_ms', 25) * 1e6);
  const lat = $derived.by(() => (void tel.schema, tel.byId.get(latId)));
  const lon = $derived.by(() => (void tel.schema, tel.byId.get(lonId)));
  // ADR-0008 §4: values are never converted. With the explicit rule
  // acevo-motec-g-1 both axes are labelled as inferred g; otherwise the raw
  // source unit is shown as unverified. (SPEC-002 divided m/s² by 9.81,
  // which was wrong for exports whose values are already in g.)
  const interp = $derived(
    lat?.unit_interpretation?.unit === 'g' && lon?.unit_interpretation?.unit === 'g' ? lat.unit_interpretation : null,
  );
  const unitText = $derived(
    interp ? `g (inferred, export label ${lat?.source_unit ?? ''}, unverified)` : `source unit ${lat?.source_unit || '?'} (unverified)`,
  );
  const id = (v: number) => v;
  const problem = $derived(
    !tel.schema ? 'Waiting for session…'
    : !lat || !lon ? 'Acceleration channel not in this session'
    : lat.status !== 'available' || lon.status !== 'available' ? 'Acceleration channel unsupported'
    : lat.source_unit !== lon.source_unit ? 'The two channels have different source units'
    : null,
  );
  let pairs = $state(0);
  let latest = $state<{ x: number; y: number } | null>(null);

  /** Pair each lateral sample with the nearest longitudinal sample within tolerance. */
  function draw() {
    if (!canvas || !visible) return;
    const c = prepare(canvas, size.w, size.h);
    if (!c || problem || !lat || !lon) {
      pairs = 0;
      latest = null;
      return;
    }
    const th = plotTheme();
    const rx = view.ring(tel, lat.index);
    const ry = view.ring(tel, lon.index);
    if (!rx || !ry) return;
    const t1 = view.endNs(tel);
    const t0 = t1 - windowNs;
    const pts: { x: number; y: number; t: number }[] = [];
    for (let i = rx.lowerBound(t0); i < rx.length && pts.length < 4096; i++) {
      const t = rx.tAt(i);
      if (t > t1) break;
      if (rx.qAt(i) !== V_VALID) continue;
      const j = ry.lowerBound(t);
      let best = -1;
      let bd = Infinity;
      for (const k of [j - 1, j]) {
        if (k < 0 || k >= ry.length || ry.qAt(k) !== V_VALID) continue;
        const d = Math.abs(ry.tAt(k) - t);
        if (d <= tolNs && d < bd) {
          bd = d;
          best = k;
        }
      }
      if (best < 0) continue;
      const x = id(rx.vAt(i));
      const y = id(ry.vAt(best));
      if (Number.isFinite(x) && Number.isFinite(y)) pts.push({ x, y, t });
    }
    const last = pts.length ? pts[pts.length - 1]! : null;
    pairs = pts.length;
    latest = last;
    const m = Math.max(1, ...pts.map((p) => Math.max(Math.abs(p.x), Math.abs(p.y)))) * 1.1;
    const side = Math.min(size.w - 30, size.h - 22);
    if (side < 20) return;
    const ox = 26 + (size.w - 30 - side) / 2;
    const oy = 4;
    const X = (v: number) => ox + ((v + m) / (2 * m)) * side;
    const Y = (v: number) => oy + side - ((v + m) / (2 * m)) * side;
    const ctx = c.ctx;
    ctx.font = th.font;
    ctx.strokeStyle = th.grid;
    ctx.fillStyle = th.text;
    ctx.lineWidth = 1;
    for (const v of niceTicks(-m, m, 4)) {
      ctx.beginPath();
      ctx.moveTo(X(v), oy);
      ctx.lineTo(X(v), oy + side);
      ctx.moveTo(ox, Y(v));
      ctx.lineTo(ox + side, Y(v));
      ctx.stroke();
      ctx.textAlign = 'right';
      ctx.textBaseline = 'middle';
      ctx.fillText(String(v), ox - 3, Y(v));
      ctx.textAlign = 'center';
      ctx.textBaseline = 'top';
      ctx.fillText(String(v), X(v), oy + side + 3);
    }
    ctx.strokeStyle = th.axis;
    ctx.strokeRect(ox + 0.5, oy + 0.5, side - 1, side - 1);
    for (let k = 0; k < pts.length; k++) {
      const p = pts[k]!;
      const age = (t1 - p.t) / windowNs;
      ctx.fillStyle = `rgba(74,163,255,${(0.15 + 0.6 * (1 - age)).toFixed(2)})`;
      ctx.fillRect(X(p.x) - 1.5, Y(p.y) - 1.5, 3, 3);
    }
    if (last) {
      ctx.strokeStyle = th.cursor;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.arc(X(last.x), Y(last.y), 5, 0, Math.PI * 2);
      ctx.stroke();
    }
  }

  $effect(() => {
    if (!box) return;
    return observe(box, (w, h) => (size = { w, h }), (v) => (visible = v));
  });
  $effect(() => {
    void tel.tick;
    void view.frozen;
    void size;
    void visible;
    void problem;
    draw();
  });
</script>

<div class="gg" role="group" aria-label="G-G scatter">
  <div class="plot-head">
    <span class="label">G-G</span>
    <span class="lmeta">x {lat?.name ?? latId} · y {lon?.name ?? lonId} · {unitText} · source sign, unverified · pair ≤ {cfgNum(inst.config, 'max_gap_ms', 25)} ms</span>
  </div>
  <div class="plot-body" bind:this={box}>
    <canvas bind:this={canvas} aria-label="G-G scatter: {pairs} matched pairs{latest ? `, latest x ${formatNumber(latest.x, 2)} y ${formatNumber(latest.y, 2)} ${interp ? 'g (inferred)' : (lat?.source_unit ?? '')}` : ''}"></canvas>
    {#if problem}<p class="overlay">{problem}</p>{/if}
  </div>
</div>
