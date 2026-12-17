<script lang="ts">
  // track.map (ADR-0010): static geometry and live vehicle positions from
  // the track-1 stream. Never draws positions that the source does not
  // provide; real MoTeC recordings show an explicit unavailable state.
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { prepare } from '../plot/draw';
  import { observe, plotTheme } from '../plot/observe';
  import { cfgNum, cfgStr } from './common';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const tel = app.tel;
  const view = app.view;
  const track = tel.track;
  let box: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let size = $state({ w: 0, h: 0 });
  let visible = $state(true);

  const cfgMode = $derived(cfgStr(inst.config, 'view', 'full'));
  const cfgZoom = $derived(cfgNum(inst.config, 'zoom', 4));
  const orientation = $derived(cfgStr(inst.config, 'orientation', 'fixed'));
  const showOpp = $derived(inst.config.opponents !== false);
  const markerPx = $derived(cfgNum(inst.config, 'marker_size', 7));
  const labels = $derived(inst.config.labels !== false);
  const trailMode = $derived(cfgStr(inst.config, 'trail', 'own'));
  const trailS = $derived(cfgNum(inst.config, 'trail_s', 20));
  const showPit = $derived(inst.config.show_pit !== false);
  const contrast = $derived(cfgStr(inst.config, 'contrast', 'normal'));
  // local view toggles (this browser; the configured values are defaults)
  let modeLocal = $state<string | null>(null);
  let zoomLocal = $state<number | null>(null);
  const mode = $derived(modeLocal ?? cfgMode);
  const zoom = $derived(zoomLocal ?? cfgZoom);

  const st = $derived(track.state);
  const g = $derived(track.geometry);
  const synthetic = $derived(st?.geometry?.provenance.kind === 'synthetic' || st?.source?.quality === 'synthetic');
  let ownState = $state<'none' | 'live' | 'stale' | 'unavailable'>('none');
  let headingNote = $state(false);
  // test hooks (e2e geometry verification): drawn own position in map and
  // CSS pixel coordinates, number of drawn vehicles, cursor marker
  let hookXY = $state('');
  let hookPx = $state('');
  let hookN = $state(0);
  let hookCursor = $state(false);
  let lastTransform: { inv: (px: number, py: number) => [number, number]; scale: number } | null = null;

  const status = $derived.by(() => {
    if (tel.conn !== 'live') return { kind: 'wait', title: 'Not connected', text: '' };
    if (!st || st.status === 'inactive') return { kind: 'wait', title: 'No session', text: 'Select a session to see its map.' };
    if (st.status === 'unavailable')
      return { kind: 'unavailable', title: 'Position data unavailable', text: st.reason ?? 'This recording contains no world coordinates or verified track-position channel.' };
    if (track.geometryError) return { kind: 'unavailable', title: 'Map unavailable', text: track.geometryError };
    if (!g) return { kind: 'wait', title: 'Loading track…', text: '' };
    return null;
  });

  function draw() {
    if (!canvas || !visible) return;
    const c = prepare(canvas, size.w, size.h);
    if (!c) return;
    lastTransform = null;
    // drawn-vehicle count is accumulated locally (reading a $state inside
    // this effect would make it depend on its own output)
    let drawn = 0;
    hookXY = '';
    hookPx = '';
    hookN = 0;
    hookCursor = false;
    if (status || !g || !st) {
      ownState = 'none';
      return;
    }
    const th = plotTheme();
    const hi = contrast === 'high';
    const ctx = c.ctx;
    const now = performance.now();
    const interval = 1000 / Math.max(1, st.rate_hz);
    const b = st.geometry!.bounds;
    const pad = 10;
    const bw = Math.max(1, b.max[0] - b.min[0]);
    const bh = Math.max(1, b.max[1] - b.min[1]);
    const fit = Math.min((size.w - 2 * pad) / bw, (size.h - 2 * pad) / bh);
    const vehicles = [...track.vehicles.values()];
    const own = vehicles.find((v) => v.own);
    const ownPos = own ? track.render(own, now, interval) : null;
    ownState = !own ? 'none' : !ownPos ? 'unavailable' : ownPos.stale ? 'stale' : 'live';
    // view transform: map (x east, y north) -> canvas
    let cx0 = (b.min[0] + b.max[0]) / 2;
    let cy0 = (b.min[1] + b.max[1]) / 2;
    let scale = fit;
    let rot = 0;
    headingNote = false;
    if (mode === 'player' && ownPos) {
      cx0 = ownPos.x;
      cy0 = ownPos.y;
      scale = fit * Math.max(1, zoom);
      if (orientation === 'heading') {
        if (ownPos.h !== null && !ownPos.stale) rot = Math.PI / 2 - ownPos.h;
        else headingNote = true;
      }
    }
    const cos = Math.cos(rot);
    const sin = Math.sin(rot);
    const ox = size.w / 2;
    const oy = size.h / 2;
    const X = (x: number, y: number) => ox + scale * ((x - cx0) * cos - (y - cy0) * sin);
    const Y = (x: number, y: number) => oy - scale * ((x - cx0) * sin + (y - cy0) * cos);
    lastTransform = {
      scale,
      inv: (px, py) => {
        const u = (px - ox) / scale;
        const v = (oy - py) / scale;
        return [cx0 + u * cos + v * sin, cy0 - u * sin + v * cos];
      },
    };
    // sections (open sections are never closed)
    for (const s of g.sections) {
      if (s.kind === 'pit' && !showPit) continue;
      if (s.points.length < 2) continue;
      ctx.beginPath();
      s.points.forEach(([x, y], k) => (k ? ctx.lineTo(X(x, y), Y(x, y)) : ctx.moveTo(X(x, y), Y(x, y))));
      if (s.closed) ctx.closePath();
      ctx.lineJoin = 'round';
      if (s.kind === 'racing') {
        ctx.strokeStyle = hi ? '#ffffff' : '#5b6b80';
        ctx.lineWidth = Math.max(3, Math.min(10, 12 * scale));
        ctx.setLineDash([]);
      } else {
        ctx.strokeStyle = hi ? '#c0c8d4' : '#3d4858';
        ctx.lineWidth = Math.max(2, Math.min(6, 6 * scale));
        ctx.setLineDash([4, 4]);
      }
      ctx.stroke();
    }
    ctx.setLineDash([]);
    for (const m of g.markers) {
      ctx.strokeStyle = m.kind === 'start_finish' ? '#f2f2f2' : '#c9a227';
      ctx.lineWidth = 3;
      ctx.beginPath();
      ctx.moveTo(X(m.a[0], m.a[1]), Y(m.a[0], m.a[1]));
      ctx.lineTo(X(m.b[0], m.b[1]), Y(m.b[0], m.b[1]));
      ctx.stroke();
    }
    // trails: broken at every gap; bounded by time
    if (trailMode !== 'off' && trailS > 0) {
      for (const v of vehicles) {
        if (!v.own && (trailMode !== 'all' || !showOpp)) continue;
        const t0 = v.lastT - trailS * 1e9;
        ctx.strokeStyle = v.own ? 'rgba(74,163,255,0.85)' : 'rgba(255,190,90,0.45)';
        ctx.lineWidth = v.own ? 2.5 : 1.5;
        ctx.beginPath();
        let open = false;
        for (const p of v.trail) {
          if (p.t < t0) continue;
          if (p.gap || !open) {
            ctx.moveTo(X(p.x, p.y), Y(p.x, p.y));
            open = true;
          } else ctx.lineTo(X(p.x, p.y), Y(p.x, p.y));
        }
        ctx.stroke();
      }
    }
    // opponents
    ctx.font = hi ? 'bold 12px system-ui, sans-serif' : '11px system-ui, sans-serif';
    if (showOpp) {
      for (const v of vehicles) {
        if (v.own) continue;
        const p = track.render(v, now, interval);
        if (!p) continue;
        drawn++;
        const px = X(p.x, p.y);
        const py = Y(p.x, p.y);
        const r = markerPx * 0.75;
        ctx.beginPath();
        ctx.arc(px, py, r, 0, Math.PI * 2);
        if (p.stale) {
          ctx.strokeStyle = '#ffbe5a';
          ctx.lineWidth = 1.5;
          ctx.stroke();
        } else {
          ctx.fillStyle = '#ffbe5a';
          ctx.fill();
        }
        if (labels && v.last.racePos !== null) {
          ctx.fillStyle = hi ? '#ffffff' : th.text;
          ctx.textAlign = 'left';
          ctx.textBaseline = 'middle';
          ctx.fillText(`P${v.last.racePos}`, px + r + 2, py);
        }
      }
    }
    // cursor link: own position at the plot cursor time (from the trail)
    const cur = view.cursor;
    if (cur) {
      const q = track.ownAt(cur.t);
      if (q) {
        hookCursor = true;
        const px = X(q.x, q.y);
        const py = Y(q.x, q.y);
        ctx.strokeStyle = cur.pinned ? th.pinned : th.cursor;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(px, py - 7);
        ctx.lineTo(px + 7, py);
        ctx.lineTo(px, py + 7);
        ctx.lineTo(px - 7, py);
        ctx.closePath();
        ctx.stroke();
      }
    }
    // own vehicle last (on top)
    if (own && ownPos) {
      const px = X(ownPos.x, ownPos.y);
      const py = Y(ownPos.x, ownPos.y);
      drawn++;
      hookXY = `${ownPos.x.toFixed(2)},${ownPos.y.toFixed(2)}`;
      hookPx = `${px.toFixed(2)},${py.toFixed(2)}`;
      const r = markerPx + 2;
      ctx.lineWidth = 2;
      ctx.strokeStyle = '#ffffff';
      ctx.fillStyle = '#4aa3ff';
      if (ownPos.h !== null && !ownPos.stale) {
        // arrow along the heading (rotated with the view)
        const a = -(ownPos.h + rot);
        const tip = [px + Math.cos(a) * r * 1.6, py + Math.sin(a) * r * 1.6];
        const l = [px + Math.cos(a + 2.5) * r, py + Math.sin(a + 2.5) * r];
        const rr = [px + Math.cos(a - 2.5) * r, py + Math.sin(a - 2.5) * r];
        ctx.beginPath();
        ctx.moveTo(tip[0]!, tip[1]!);
        ctx.lineTo(l[0]!, l[1]!);
        ctx.lineTo(rr[0]!, rr[1]!);
        ctx.closePath();
        ctx.fill();
        ctx.stroke();
      } else {
        ctx.beginPath();
        ctx.arc(px, py, r, 0, Math.PI * 2);
        if (ownPos.stale) ctx.stroke();
        else {
          ctx.fill();
          ctx.stroke();
        }
      }
    }
    hookN = drawn;
  }

  $effect(() => {
    if (!box) return;
    return observe(box, (w, h) => (size = { w, h }), (v) => (visible = v));
  });
  $effect(() => {
    void tel.tick;
    void track.version;
    void g;
    void st;
    void size;
    void visible;
    void mode;
    void zoom;
    void orientation;
    void view.cursor;
    draw();
  });

  // selecting a point of the own trail sets the shared plot cursor
  function onClick(ev: MouseEvent) {
    if (!lastTransform || !canvas) return;
    const r = canvas.getBoundingClientRect();
    const [x, y] = lastTransform.inv(ev.clientX - r.left, ev.clientY - r.top);
    const t = track.ownTimeNear(x, y, 25 / Math.min(1, lastTransform.scale));
    if (t === null) return;
    view.cursor = { t, pinned: true };
  }

  const summary = $derived(
    status
      ? `${status.title}. ${status.text}`
      : `${st?.geometry?.identity.display_name ?? 'Track'} map, ${mode === 'player' ? 'following the own vehicle' : 'full track'}; own position ${ownState === 'live' ? 'current' : ownState}.`,
  );
</script>

<div
  class="trackmap"
  data-state={status?.kind ?? 'available'}
  data-own={ownState}
  data-view={mode}
  data-own-xy={hookXY}
  data-own-px={hookPx}
  data-vehicles={hookN}
  data-cursor={hookCursor ? '1' : '0'}
>
  <div class="head">
    <span class="label">Track map</span>
    {#if synthetic && !status}<span class="badge synth" title="Synthetic geometry and positions (test data), not a real circuit">SYNTHETIC</span>{/if}
    {#if !status && g?.completeness === 'partial'}<span class="badge partial" title="The stored geometry covers only part of the layout">partial</span>{/if}
    {#if !status && ownState === 'stale'}<span class="badge stale" title="No position for more than {st?.stale_after_ms ?? 1000} ms">stale</span>{/if}
    {#if !status}
      <span class="tools">
        <button type="button" class="btn tiny" aria-pressed={mode === 'player'} onclick={() => (modeLocal = mode === 'player' ? 'full' : 'player')} title="Full track or follow the own vehicle">{mode === 'player' ? 'Follow' : 'Full'}</button>
        {#if mode === 'player'}
          <button type="button" class="btn tiny" aria-label="Zoom out" disabled={zoom <= 1} onclick={() => (zoomLocal = Math.max(1, zoom / 1.5))}>−</button>
          <button type="button" class="btn tiny" aria-label="Zoom in" disabled={zoom >= 20} onclick={() => (zoomLocal = Math.min(20, zoom * 1.5))}>+</button>
        {/if}
      </span>
    {/if}
  </div>
  <div class="area" bind:this={box}>
    <canvas bind:this={canvas} aria-hidden="true" onclick={onClick}></canvas>
    <span class="sr-only" role="status">{summary}</span>
    {#if status}
      <div class="overlay" class:unavailable={status.kind === 'unavailable'} data-testid="map-status">
        <strong>{status.title}</strong>
        {#if status.text}<span>{status.text}</span>{/if}
      </div>
    {:else if ownState === 'none' || ownState === 'unavailable'}
      <div class="corner">waiting for a position…</div>
    {/if}
    {#if headingNote}<div class="corner right">heading unavailable: north up</div>{/if}
  </div>
</div>

<style>
  .trackmap {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .head {
    display: flex;
    gap: 6px;
    align-items: center;
    min-height: 0;
  }
  .label {
    font-weight: 600;
    text-transform: uppercase;
    font-size: 12px;
    letter-spacing: 0.04em;
  }
  .badge.synth {
    border: 1px solid #c9a227;
    color: #c9a227;
    font-size: 10px;
    padding: 0 4px;
    border-radius: 4px;
  }
  .badge.partial {
    border: 1px solid var(--muted);
    color: var(--muted);
    font-size: 10px;
    padding: 0 4px;
    border-radius: 4px;
  }
  .badge.stale {
    color: #ffbe5a;
    font-size: 11px;
  }
  .tools {
    margin-left: auto;
    display: flex;
    gap: 4px;
  }
  .area {
    position: relative;
    flex: 1 1 auto;
    min-height: 0;
  }
  canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    touch-action: manipulation;
  }
  .overlay {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: 4px;
    padding: 6px;
    color: var(--muted);
    font-size: 12px;
    overflow: hidden;
  }
  .overlay strong {
    color: inherit;
    font-size: 13px;
  }
  .overlay.unavailable strong {
    color: var(--warn, #f5b041);
  }
  .corner {
    position: absolute;
    left: 4px;
    bottom: 2px;
    font-size: 11px;
    color: var(--muted);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  .corner.right {
    left: auto;
    right: 4px;
  }
</style>
