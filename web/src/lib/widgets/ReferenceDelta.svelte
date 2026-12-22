<script lang="ts">
  // reference.delta v2 (ADR-0008): estimated elapsed-time delta (primary
  // large, overlays small) and optional speed delta, always with its state
  // in text. No PB, no valid-lap wording, no green/red verdict.
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { deltaView, speedDeltaText, SLOT_NAMES } from '../reference/format';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const showSpeed = $derived(inst.config.show_speed !== false);
  const showOverlays = $derived(inst.config.show_overlays !== false);
  let details = $state(false);

  const rows = $derived.by(() => {
    void app.tel.tick;
    const st = app.tel.cmp.state;
    const live = app.tel.conn === 'live';
    const slots = st?.slots ?? [];
    // current speed (m/s, source unit of SPEED) for the time scale
    const sp = app.tel.latestOf('motec.SPEED');
    const vCur = sp && sp.q === 0 ? sp.v : undefined;
    if (!slots.length) {
      return [{ slot: 0, name: SLOT_NAMES[0]!, ref: '', view: deltaView(undefined, { selected: false, live }), speed: null as string | null }];
    }
    return slots.map((s) => {
      const p = app.tel.cmp.latest(s.slot);
      const view = deltaView(p, { selected: true, live, slotReason: s.status === 'active' ? null : (s.reason ?? 'unavailable'), status: st?.status, vCur });
      return { slot: s.slot, name: SLOT_NAMES[s.slot]!, ref: s.label || s.reference_id, view, speed: view.kind === 'anchored' || view.kind === 'provisional' || view.kind === 'lower' ? speedDeltaText(p) : null };
    });
  });
  const main = $derived(rows[0]!);
  const others = $derived(showOverlays ? rows.slice(1) : []);
  const lastEnd = $derived.by(() => {
    void app.tel.tick;
    const e = app.tel.cmp.lastEnd;
    const f = e?.final?.find((x) => x.slot === 0);
    return e && e.end_pair && f && f.delta_s !== null ? f : null;
  });
</script>

<div class="delta refdelta kind-{main.view.kind}" class:has-overlays={others.length > 0} role="group" aria-label="Estimated delta to {main.ref || 'reference'}: {main.view.main}, {main.view.label || main.view.kind}">
  <div class="head">
    <span class="label">Δ {main.ref ? main.ref : 'reference'}</span>
    <button type="button" class="badge state-{main.view.kind}" aria-expanded={details} onclick={() => (details = !details)} title={main.view.detail}>{main.view.label || 'no reference'}</button>
  </div>
  <div class="value" aria-live="off">
    {#if main.view.kind === 'unselected'}
      <span class="prompt">{app.isLive ? 'No reference comparison for the live source yet' : 'Select a reference'}</span>
    {:else}
      <span class="num tabular" class:muted={main.view.kind !== 'anchored'}>{main.view.main}</span>
    {/if}
  </div>
  <div class="meta">
    {#if main.view.direction}<span>{main.view.direction} than reference (estimated)</span>{:else if main.view.kind === 'anchored'}<span>within estimated alignment uncertainty</span>{:else if main.view.kind === 'unavailable' || main.view.kind === 'inactive'}<span class="why">{main.view.detail}</span>{/if}
    {#if showSpeed && main.speed}<span>speed {main.speed}</span>{/if}
    {#if lastEnd}<span>last interval {lastEnd.delta_s! > 0 ? '+' : ''}{lastEnd.delta_s!.toFixed(1)} s (marker-to-marker, unverified)</span>{/if}
  </div>
  {#if details}<p class="detail">{main.view.detail}</p>{/if}
  {#if others.length}
    <ul class="overlays" aria-label="Overlay deltas">
      {#each others as o (o.slot)}
        <li class="kind-{o.view.kind}"><span class="oname">{o.name}: {o.ref}</span> <span class="tabular">{o.view.main}</span> <small>{o.view.label}</small></li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .refdelta .prompt { color: var(--muted); font-size: clamp(13px, min(14cqh, 9cqw), 28px); }
  .refdelta .head button.badge { cursor: pointer; border: 1px solid var(--border, #2a3443); background: transparent; color: inherit; font: inherit; max-width: 60%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .refdelta .num.muted { opacity: 0.6; }
  .refdelta .meta { display: flex; flex-wrap: wrap; gap: 4px 10px; }
  .refdelta .detail { font-size: 12px; color: var(--muted); margin: 2px 0; }
  .refdelta .why { color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 100%; }
  /* Overlay rows keep their height; the primary value scales down instead
     of pushing them out of the widget. */
  .refdelta .overlays { list-style: none; margin: 0; padding: 0; font-size: 12px; overflow: hidden; flex: none; }
  .refdelta.has-overlays .num { font-size: clamp(18px, min(30cqh, 24cqw), 240px); }
  .refdelta .overlays li { display: flex; gap: 6px; align-items: baseline; white-space: nowrap; }
  .refdelta .oname { overflow: hidden; text-overflow: ellipsis; min-width: 0; flex: 1 1 auto; color: var(--muted); }
  .kind-provisional .num,
  .refdelta .overlays li.kind-provisional .tabular { font-style: italic; }
  /* Short widgets (small tablets, expanded control strip): overlays on one
     line, without the state labels (provisional values stay italic and
     unavailable ones show a dash). */
  @container (max-height: 150px) {
    .refdelta .overlays { display: flex; flex-wrap: wrap; gap: 0 10px; font-size: 11px; }
    .refdelta .overlays li { flex: 0 1 auto; min-width: 0; }
    .refdelta .overlays small { display: none; }
    .refdelta .oname { max-width: 9em; }
    .refdelta.has-overlays .num { font-size: clamp(16px, min(34cqh, 24cqw), 240px); }
  }
</style>
