<script lang="ts">
  import { useApp } from '../app.svelte';
  import { COLUMNS, MAX_ROWS, fits, maxRow, splitSidebar, type Variant, type WidgetInstance } from '../layout/schema';
  import { defOf, REGISTRY } from '../widgets/registry';
  import WidgetHost from './WidgetHost.svelte';

  /**
   * `all`: the whole 12-column layout (sidebar expanded, or editing);
   * `main`: everything right of the sidebar, stretched to the full width
   * (sidebar collapsed or in a drawer); `side`: only the sidebar widgets.
   */
  let { variant, region = 'all', id }: { variant: Variant; region?: 'all' | 'main' | 'side'; id?: string } = $props();
  const app = useApp();
  const editor = $derived(region === 'all' ? app.editor : null);
  const sb = $derived(variant.sidebar ?? 0);
  const part = $derived.by(() => {
    if (region === 'all' || !sb) return { cols: COLUMNS, offset: 0, widgets: variant.widgets };
    const { side, main } = splitSidebar(variant);
    return region === 'side' ? { cols: sb, offset: 0, widgets: side } : { cols: COLUMNS - sb, offset: sb, widgets: main };
  });

  // Rows are layout units, not text lines: widgets span several rows.
  const MIN_FIT_ROW = 8;
  let box: HTMLDivElement | undefined = $state();
  let size = $state({ w: 0, h: 0 });
  const GAP = $derived(size.w < 1200 ? 4 : 6);

  $effect(() => {
    if (!box) return;
    const ro = new ResizeObserver((e) => {
      const r = e[e.length - 1]?.contentRect;
      if (r) size = { w: r.width, h: r.height };
    });
    ro.observe(box);
    return () => ro.disconnect();
  });

  // Fit layouts fill the available height; if rows would get unreadably
  // small they fall back to an explicitly scrollable grid.
  const geom = $derived.by(() => {
    // The sidebar drawer shows only as many rows as its widgets need.
    const rows = region === 'side' ? Math.max(1, maxRow(part.widgets)) : variant.rows;
    const colW = (size.w - GAP * (part.cols - 1)) / part.cols;
    const fitRow = (size.h - GAP * (rows - 1)) / rows;
    if (variant.mode === 'fit' && fitRow >= MIN_FIT_ROW) return { rows, rowH: fitRow, colW, scroll: false };
    const rowH = variant.mode === 'fit' ? MIN_FIT_ROW : size.w < 1200 ? 22 : 28;
    return { rows: editor && variant.mode === 'scroll' ? Math.min(MAX_ROWS, rows + 4) : rows, rowH, colW, scroll: true };
  });

  // ------------------------------------------------------------ editing
  type Drag = { id: string; kind: 'move' | 'resize'; x0: number; y0: number; orig: WidgetInstance; rect: { x: number; y: number; w: number; h: number }; ok: boolean };
  let drag = $state<Drag | null>(null);

  function startDrag(ev: PointerEvent, w: WidgetInstance, kind: 'move' | 'resize') {
    if (!editor) return;
    ev.preventDefault();
    ev.stopPropagation();
    try {
      (ev.currentTarget as HTMLElement).setPointerCapture(ev.pointerId);
    } catch {
      /* synthetic or already-released pointer: drag still works while over the handle */
    }
    editor.selected = w.id;
    drag = { id: w.id, kind, x0: ev.clientX, y0: ev.clientY, orig: w, rect: { x: w.x, y: w.y, w: w.w, h: w.h }, ok: true };
  }

  function moveDrag(ev: PointerEvent) {
    if (!drag || !editor) return;
    const dc = Math.round((ev.clientX - drag.x0) / (geom.colW + GAP));
    const dr = Math.round((ev.clientY - drag.y0) / (geom.rowH + GAP));
    const o = drag.orig;
    const rect = drag.kind === 'move' ? { x: o.x + dc, y: o.y + dr, w: o.w, h: o.h } : { x: o.x, y: o.y, w: o.w + dc, h: o.h + dr };
    const def = defOf(o);
    const min = def?.min ?? { w: 1, h: 1 };
    const max = def?.max ?? { w: COLUMNS, h: MAX_ROWS };
    const rows = variant.mode === 'scroll' ? MAX_ROWS : variant.rows;
    const ok = rect.w >= min.w && rect.h >= min.h && rect.w <= max.w && rect.h <= max.h && fits(variant.widgets, rect, rows, o.id, variant.sidebar);
    drag = { ...drag, rect, ok };
  }

  function endDrag() {
    if (!drag || !editor) return;
    const d = drag;
    drag = null;
    if (d.ok) editor.place(d.id, d.rect);
    else editor.message = 'Invalid position: the widget was returned to its original place.';
  }

  function onKey(ev: KeyboardEvent, w: WidgetInstance) {
    if (!editor) return;
    const dir: Record<string, [number, number]> = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    const d = dir[ev.key];
    if (d) {
      ev.preventDefault();
      if (ev.shiftKey) editor.resize(w.id, d[0], d[1]);
      else editor.move(w.id, d[0], d[1]);
    } else if (ev.key === 'Delete' || ev.key === 'Backspace') {
      ev.preventDefault();
      editor.remove(w.id);
    } else if (ev.key === 'Enter' || ev.key === ' ') {
      ev.preventDefault();
      editor.selected = w.id;
    }
  }
</script>

<div class="grid-scroll" class:scroll={geom.scroll} class:editing={!!editor} bind:this={box} {id} data-region={region}>
  <div
    class="grid"
    style:grid-template-columns="repeat({part.cols}, minmax(0, 1fr))"
    style:grid-template-rows="repeat({geom.rows}, {geom.rowH}px)"
    style:--gap="{GAP}px"
    style:--row-h="{geom.rowH}px"
    style:--col-w="{geom.colW}px"
  >
    {#each part.widgets as w (w.id)}
      <div class="cell" class:selected={editor?.selected === w.id} class:sidebar-cell={w.x < sb} style:grid-column="{w.x - part.offset + 1} / span {w.w}" style:grid-row="{w.y + 1} / span {w.h}">
        <WidgetHost inst={w} />
        {#if editor}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
          <div
            class="edit-overlay"
            role="group"
            tabindex="0"
            aria-label="{REGISTRY.get(w.type)?.title ?? w.type} at column {w.x + 1}, row {w.y + 1}, {w.w} by {w.h}. Arrow keys move, Shift+arrows resize, Delete removes, Enter selects."
            onkeydown={(e) => onKey(e, w)}
            onclick={() => editor && (editor.selected = w.id)}
          >
            <div class="edit-bar">
              <button class="handle move" aria-label="Drag to move" onpointerdown={(e) => startDrag(e, w, 'move')} onpointermove={moveDrag} onpointerup={endDrag} onpointercancel={() => (drag = null)}>⠿</button>
              <span class="edit-title">{REGISTRY.get(w.type)?.title ?? w.type} <small>{w.w}×{w.h}</small></span>
              <button class="handle resize" aria-label="Drag to resize" onpointerdown={(e) => startDrag(e, w, 'resize')} onpointermove={moveDrag} onpointerup={endDrag} onpointercancel={() => (drag = null)}>◢</button>
            </div>
          </div>
        {/if}
      </div>
    {/each}
    {#if drag}
      <div class="ghost" class:bad={!drag.ok} style:grid-column="{Math.max(1, drag.rect.x + 1)} / span {Math.max(1, Math.min(COLUMNS, drag.rect.w))}" style:grid-row="{Math.max(1, drag.rect.y + 1)} / span {Math.max(1, drag.rect.h)}" aria-hidden="true"></div>
    {/if}
  </div>
</div>
