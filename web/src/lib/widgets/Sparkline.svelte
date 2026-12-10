<script lang="ts">
  import { useApp } from '../app.svelte';
  import { drawSeries, prepare, yRange } from '../plot/draw';
  import { observe, plotTheme } from '../plot/observe';
  import type { Ring } from '../stream/ring';

  let { ring, conv, windowNs, label }: { ring: Ring | undefined; conv: (v: number) => number; windowNs: number; label: string } = $props();
  const app = useApp();
  let box: HTMLDivElement | undefined = $state();
  let canvas: HTMLCanvasElement | undefined = $state();
  let size = $state({ w: 0, h: 0 });
  let visible = $state(true);

  $effect(() => {
    if (!box) return;
    return observe(box, (w, h) => (size = { w, h }), (v) => (visible = v));
  });
  $effect(() => {
    void app.tel.tick;
    void size;
    if (!canvas || !visible) return;
    const c = prepare(canvas, size.w, size.h);
    if (!c || !ring) return;
    const t1 = app.view.endNs(app.tel);
    const t0 = t1 - windowNs;
    const s = { ring, conv, color: '#9aa7b8', dash: [], step: false };
    const y = yRange([s], t0, t1) ?? [0, 1];
    drawSeries(c, { x: 0, y: 1, w: size.w, h: size.h - 2 }, s, t0, t1, y[0], y[1], plotTheme());
  });
</script>

<div class="spark" bind:this={box}><canvas bind:this={canvas} aria-label="{label} trend"></canvas></div>
