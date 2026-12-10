<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import type { ChannelInfo } from '../protocol/messages';
  import { drawAxes, drawCursor, drawSeries, nearestValid, prepare, yRange, type Rect, type Series } from '../plot/draw';
  import { observe, plotTheme } from '../plot/observe';
  import { DASHES, DASH_NAMES, seriesColor } from '../plot/palette';
  import { converter, formatNumber } from '../units';
  import { valueState } from '../stream/quality';
  import { cfgNum, cfgOptNum, cfgStr } from './common';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const tel = app.tel;
  const view = app.view;

  let box: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let size = $state({ w: 0, h: 0 });
  let visible = $state(true);

  const ids = $derived(Array.isArray(inst.config.channels) ? (inst.config.channels as string[]).slice(0, 4) : []);
  const windowNs = $derived(cfgNum(inst.config, 'window_s', 20) * 1e9);
  const title = $derived(cfgStr(inst.config, 'title'));
  const showLegend = $derived(inst.config.legend !== false);

  interface Line {
    id: string;
    ch: ChannelInfo | undefined;
    color: string;
    dash: number[];
    dashName: string;
    unit: string;
    conv: (v: number) => number;
    step: boolean;
    status: 'ok' | 'missing' | 'unsupported';
  }

  const lines = $derived.by((): Line[] => {
    void tel.schema;
    return ids.map((id, i) => {
      const ch = tel.byId.get(id);
      const c = converter(ch, '');
      return {
        id,
        ch,
        color: seriesColor(id, i, app.prefs.safePalette),
        dash: DASHES[i % DASHES.length]!,
        dashName: DASH_NAMES[i % DASH_NAMES.length]!,
        unit: c.raw ? (ch?.source_unit ? `${ch.source_unit} (raw)` : 'raw') : c.unit.label,
        conv: c.f,
        step: ch?.kind === 'discrete',
        status: !ch ? 'missing' : ch.status !== 'available' ? 'unsupported' : 'ok',
      };
    });
  });

  // One pane per display unit: unlike units never share a y-axis.
  const panes = $derived.by(() => {
    const m = new Map<string, Line[]>();
    for (const l of lines) if (l.status === 'ok') m.set(l.unit, [...(m.get(l.unit) ?? []), l]);
    return [...m.entries()].map(([unit, ls]) => ({ unit, lines: ls }));
  });

  function tolNs(ch: ChannelInfo | undefined): number {
    const hz = ch?.nominal_hz;
    return hz ? Math.max(2e9 / hz, 20e6) : 500e6;
  }

  const legend = $derived.by(() => {
    void tel.tick;
    const cur = view.cursor;
    const si = app.stateInputs();
    return lines.map((l) => {
      let text = '—';
      let note: string;
      if (l.status !== 'ok' || !l.ch) note = l.status === 'missing' ? 'not in session' : 'unsupported';
      else if (cur) {
        const ring = view.ring(tel, l.ch.index);
        const s = ring ? nearestValid(ring, cur.t, tolNs(l.ch)) : null;
        text = s ? formatNumber(l.conv(s.v), 2) : '—';
        note = s ? '' : 'no sample at cursor';
      } else {
        const st = valueState(l.ch, view.latest(tel, l.ch.index), si);
        text = ['valid', 'held', 'stale'].includes(st.kind) ? formatNumber(l.conv(st.value), 2) : '—';
        note = st.kind === 'valid' ? '' : st.label;
      }
      const ring = l.ch ? view.ring(tel, l.ch.index) : undefined;
      return { ...l, text, note, envelope: (ring?.merged ?? 0) > 0 };
    });
  });

  const PAD = { l: 44, r: 6, t: 4, b: 16, gap: 6 };
  let lastPlot: { rects: Rect[]; t0: number; t1: number } | null = null;

  function draw(): void {
    if (!canvas || !visible) return;
    const c = prepare(canvas, size.w, size.h);
    if (!c) return;
    const th = plotTheme();
    const t1 = view.endNs(tel);
    const t0 = t1 - view.span(windowNs);
    const n = Math.max(1, panes.length);
    const ph = (size.h - PAD.t - PAD.b - PAD.gap * (n - 1)) / n;
    const rects: Rect[] = [];
    if (ph < 8) return;
    if (!panes.length) {
      c.ctx.fillStyle = th.text;
      c.ctx.font = th.font;
      c.ctx.fillText(tel.schema ? 'No available channel to plot' : 'Waiting for session…', PAD.l, PAD.t + 14);
      return;
    }
    panes.forEach((p, i) => {
      const r: Rect = { x: PAD.l, y: PAD.t + i * (ph + PAD.gap), w: size.w - PAD.l - PAD.r, h: ph };
      rects.push(r);
      const series: Series[] = [];
      for (const l of p.lines) {
        const ring = view.ring(tel, l.ch!.index);
        if (ring) series.push({ ring, conv: l.conv, color: l.color, dash: l.dash, step: l.step });
      }
      let y: [number, number];
      const ymin = i === 0 ? cfgOptNum(inst.config, 'y_min') : null;
      const ymax = i === 0 ? cfgOptNum(inst.config, 'y_max') : null;
      if (ymin !== null && ymax !== null) y = [ymin, ymax];
      else if (p.unit === '%') y = [-3, 103];
      else {
        y = yRange(series, t0, t1) ?? [0, 1];
        if (ymin !== null) y[0] = ymin;
        if (ymax !== null) y[1] = ymax;
      }
      drawAxes(c, r, t0, t1, y[0], y[1], p.unit, th, i === n - 1);
      for (const s of series) drawSeries(c, r, s, t0, t1, y[0], y[1], th);
    });
    const cur = view.cursor;
    if (cur && cur.t >= t0 && cur.t <= t1) {
      for (const r of rects) drawCursor(c, r, r.x + ((cur.t - t0) / (t1 - t0)) * r.w, cur.pinned, th);
    }
    lastPlot = { rects, t0, t1 };
  }

  $effect(() => {
    if (!box) return;
    return observe(
      box,
      (w, h) => (size = { w, h }),
      (v) => (visible = v),
    );
  });

  $effect(() => {
    // Redraw at most once per animation frame (tick), or on view/size change.
    void tel.tick;
    void view.cursor;
    void view.frozen;
    void view.spanNs;
    void view.panEndNs;
    void size;
    void visible;
    void panes;
    draw();
  });

  function timeAt(ev: PointerEvent | MouseEvent): number | null {
    if (!lastPlot || !canvas) return null;
    const r = lastPlot.rects[0];
    if (!r) return null;
    const x = ev.clientX - canvas.getBoundingClientRect().left;
    if (x < r.x || x > r.x + r.w) return null;
    return lastPlot.t0 + ((x - r.x) / r.w) * (lastPlot.t1 - lastPlot.t0);
  }

  let touching = false;
  function onDown(ev: PointerEvent) {
    if (ev.pointerType === 'mouse') return;
    touching = true;
    view.setCursor(timeAt(ev));
  }
  function onMove(ev: PointerEvent) {
    if (ev.pointerType === 'mouse' || touching) view.setCursor(timeAt(ev));
  }
  function onEnd() {
    touching = false;
    view.clearTransient();
  }
  function onDbl(ev: MouseEvent) {
    if (view.cursor?.pinned) view.clearCursor();
    else {
      const t = timeAt(ev);
      if (t !== null) view.setCursor(t, true);
    }
  }
  function onKey(ev: KeyboardEvent) {
    const span = view.span(windowNs);
    const t1 = view.endNs(tel);
    if (ev.key === 'ArrowLeft' || ev.key === 'ArrowRight') {
      const base = view.cursor?.t ?? t1 - span / 2;
      view.setCursor(Math.max(t1 - span, Math.min(t1, base + (ev.key === 'ArrowLeft' ? -1 : 1) * span * 0.02)), true);
      ev.preventDefault();
    } else if (ev.key === 'Escape') {
      view.clearCursor();
    } else if (ev.key === '+' || ev.key === '=') {
      view.zoom(0.5, windowNs);
    } else if (ev.key === '-') {
      view.zoom(2, windowNs);
    }
  }

  $effect(() => {
    if (!canvas) return;
    const el = canvas;
    const wheel = (ev: WheelEvent) => {
      if (!ev.ctrlKey) return;
      ev.preventDefault();
      view.zoom(ev.deltaY > 0 ? 1.25 : 0.8, windowNs);
    };
    el.addEventListener('wheel', wheel, { passive: false });
    return () => el.removeEventListener('wheel', wheel);
  });

  const summary = $derived(legend.map((l) => `${l.ch?.name ?? l.id}: ${l.text} ${l.unit}${l.note ? ` (${l.note})` : ''}`).join('; '));
</script>

<div class="plot" role="group" aria-label={title || 'Time-series plot'}>
  {#if title || showLegend}
    <div class="plot-head">
      {#if title}<span class="label">{title}</span>{/if}
      {#if showLegend}
        <ul class="legend">
          {#each legend as l (l.id)}
            <li class:dim={l.status !== 'ok'}>
              <span class="swatch dash-{l.dashName}" style:--c={l.color} aria-hidden="true"></span>
              <span class="lname">{l.ch?.name ?? l.id}</span>
              <span class="lval tabular">{l.text}</span>
              <span class="lunit">{l.unit}</span>
              {#if l.ch}<span class="lmeta">{l.ch.nominal_hz ? `${l.ch.nominal_hz} Hz` : l.ch.cadence} · {l.ch.provenance}{l.step ? ' · step' : ' · lines join samples'}{l.envelope ? ' · min/max envelope' : ''}</span>{/if}
              {#if l.note}<span class="badge">{l.note}</span>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  {/if}
  <div class="plot-body" bind:this={box}>
    <canvas
      bind:this={canvas}
      tabindex="0"
      aria-label="{title || 'Plot'}: {summary}"
      onpointerdown={onDown}
      onpointermove={onMove}
      onpointerup={(e) => e.pointerType !== 'mouse' && onEnd()}
      onpointercancel={onEnd}
      onpointerleave={onEnd}
      ondblclick={onDbl}
      onkeydown={onKey}
      onblur={() => view.clearTransient()}
    ></canvas>
    {#if view.cursor?.pinned}<span class="pin-flag">pinned cursor</span>{/if}
  </div>
</div>
