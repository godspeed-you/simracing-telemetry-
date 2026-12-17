<script lang="ts">
  // reference.select v1 (ADR-0008): the shared comparison selection
  // (primary + up to three overlays), the loaded session's intervals with
  // their classification evidence, and operator actions (create, select,
  // retire, layout assignment) with explicit confirmation. Viewers see the
  // same information read-only.
  import { api2, ApiError, type ReferenceInfo, type SessionAnalysis } from '../api';
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { SLOT_NAMES } from '../reference/format';

  let { inst }: { inst: WidgetInstance } = $props();
  const instType = $derived(inst.type);
  const app = useApp();
  const sessionId = $derived(app.tel.srcState?.session_id ?? null);
  const operator = $derived(!!app.auth?.control_enabled && app.isOperator);
  let refs = $state<ReferenceInfo[]>([]);
  let analysis = $state<SessionAnalysis | null>(null);
  const sharedIds = $derived((app.tel.cmp.state?.slots ?? []).map((s) => s.reference_id));
  // local draft of the selection; reset whenever the shared selection changes
  let draft = $derived<string[]>([...sharedIds]);
  let msg = $state<string | null>(null);
  let busy = $state(false);
  let label = $state('');
  let pFrom = $state(0);
  let pTo = $state(0);
  let layoutSlug = $state('');
  let confirming = $state<string | null>(null);
  let nonce = $state(0);

  $effect(() => {
    void nonce;
    api2
      .references()
      .then((r) => (refs = r.references))
      .catch((e: unknown) => (msg = e instanceof ApiError ? e.message : 'references unavailable'));
  });
  $effect(() => {
    const id = sessionId;
    void nonce;
    analysis = null;
    if (!id) return;
    api2
      .analysis(id)
      .then((a) => (analysis = a))
      .catch((e: unknown) => (msg = e instanceof ApiError ? e.message : 'analysis unavailable'));
  });
  const shared = $derived.by(() => {
    void app.tel.tick;
    return app.tel.cmp.state;
  });

  async function act(f: () => Promise<unknown>, done: string): Promise<void> {
    busy = true;
    msg = null;
    try {
      await f();
      msg = done;
      nonce++;
    } catch (e) {
      msg = e instanceof ApiError ? `${e.code}: ${e.message}` : 'failed';
    } finally {
      busy = false;
      confirming = null;
    }
  }

  function toggle(id: string): void {
    draft = draft.includes(id) ? draft.filter((x) => x !== id) : draft.length < 4 ? [...draft, id] : draft;
  }
  function primary(id: string): void {
    draft = [id, ...draft.filter((x) => x !== id)].slice(0, 4);
  }
  const dirty = $derived(JSON.stringify(draft) !== JSON.stringify((shared?.slots ?? []).map((s) => s.reference_id)));
  const sec = (ns: number) => (ns / 1e9).toFixed(1);
</script>

<div class="refselect" role="group" aria-label="Reference selection" data-kind={instType}>
  <div class="head">
    <span class="label">References</span>
    <span class="lmeta">{shared ? `shared comparison: ${shared.status.replace(/_/g, ' ')}` : 'not connected'}{operator ? '' : ' · view only'}</span>
  </div>
  <div class="scroll">
    {#if shared?.reasons?.length}<p class="note">{shared.reasons.join(' · ')}</p>{/if}
    <ol class="slots" aria-label="Shared selection">
      {#each shared?.slots ?? [] as s (s.slot)}
        <li><strong>{SLOT_NAMES[s.slot]}</strong> {s.label || s.reference_id} v{s.version} · {s.car} / {s.layout} · {s.status === 'active' ? 'active' : `— ${s.reason}`}</li>
      {:else}
        <li class="muted">No reference selected (default).</li>
      {/each}
    </ol>

    <h4>Available references</h4>
    <table>
      <thead><tr><th>Use</th><th>Reference</th><th>Car / layout</th><th>Status</th>{#if operator}<th></th>{/if}</tr></thead>
      <tbody>
        {#each refs as r (r.id)}
          <tr class:excluded={!r.eligible}>
            <td>
              <input type="checkbox" aria-label="Use {r.label || r.id}" checked={draft.includes(r.id)} disabled={!operator || !r.eligible || r.kind !== 'full'} onchange={() => toggle(r.id)} />
              {#if operator && draft.includes(r.id) && draft[0] !== r.id}<button class="btn tiny" onclick={() => primary(r.id)}>primary</button>{/if}
            </td>
            <td>{r.label || r.id} <small>v{r.version} · {r.kind}</small></td>
            <td>{r.car} / {r.layout}</td>
            <td>{r.eligible ? (draft.indexOf(r.id) >= 0 ? SLOT_NAMES[draft.indexOf(r.id)] : 'eligible') : `excluded: ${r.unavailable_reason ?? r.status}`}</td>
            {#if operator}
              <td>
                {#if r.status === 'active'}
                  {#if confirming === `retire:${r.id}`}
                    <button class="btn tiny danger" disabled={busy} onclick={() => act(() => api2.retire(r.id), 'reference retired (telemetry kept)')}>Confirm retire</button>
                    <button class="btn tiny" onclick={() => (confirming = null)}>Cancel</button>
                  {:else}
                    <button class="btn tiny" onclick={() => (confirming = `retire:${r.id}`)}>Retire…</button>
                  {/if}
                {/if}
              </td>
            {/if}
          </tr>
        {:else}
          <tr><td colspan="5" class="muted">No references yet{operator ? ': create one from a consistent interval below' : ''}.</td></tr>
        {/each}
      </tbody>
    </table>
    {#if operator && dirty}
      <button class="btn" disabled={busy} onclick={() => act(() => api2.setComparison(draft, app.tel.epoch >= 0 ? app.tel.epoch : undefined), 'selection applied')}>Apply selection ({draft.length})</button>
    {/if}

    {#if analysis}
      {@const a = analysis.analysis}
      <h4>Loaded session</h4>
      <p class="note">
        {a.car ?? 'car unknown'} · layout {a.layout.layout ?? '—'} ({a.layout.status}{a.layout.reason ? `: ${a.layout.reason}` : ''}) · timing domain {a.timing_domain} · timing unverified
        {#if a.duplicate_of}<br />Duplicate family: statistics use {a.duplicate_of} ({a.family_coverage}).{/if}
        {#if !analysis.relations_evaluated}<br />Relations not evaluated (run <code>simtel analyze</code>).{/if}
      </p>
      {#if operator}
        <div class="row">
          <input aria-label="Layout slug" placeholder="layout-slug" bind:value={layoutSlug} />
          {#if confirming === 'layout'}
            <button class="btn small danger" disabled={busy || !/^[a-z0-9]+(-[a-z0-9]+)*$/.test(layoutSlug)} onclick={() => act(() => api2.assignLayout(sessionId!, layoutSlug), 'layout assigned (audited; references re-validated)')}>Confirm assign</button>
            <button class="btn small" onclick={() => (confirming = null)}>Cancel</button>
          {:else}
            <button class="btn small" disabled={!layoutSlug} onclick={() => (confirming = 'layout')}>Assign layout…</button>
            {#if a.layout.status === 'assigned'}<button class="btn small" disabled={busy} onclick={() => act(() => api2.undoLayout(sessionId!), 'owner assignment removed')}>Undo assignment</button>{/if}
          {/if}
        </div>
      {/if}
      <table>
        <thead><tr><th>#</th><th>Class</th><th>Duration*</th><th>Distance</th><th>Boundaries</th>{#if operator}<th></th>{/if}</tr></thead>
        <tbody>
          {#each a.intervals as i (i.key)}
            <tr>
              <td>{i.index}</td>
              <td>{i.class === 'consistent' ? 'consistent (unverified)' : i.class}</td>
              <td class="tabular">{sec(i.duration_ns)} s</td>
              <td class="tabular">{i.distance_m === null ? '—' : `${(i.distance_m / 1000).toFixed(2)} km`}</td>
              <td>{i.start.source} → {i.end.source}</td>
              {#if operator}
                <td>
                  {#if i.class === 'consistent'}
                    <input class="lbl" aria-label="Label for a reference from interval {i.index}" placeholder="label" bind:value={label} />
                    <button class="btn tiny" disabled={busy} onclick={() => act(() => api2.createReference({ session_id: sessionId!, interval_key: i.key, label }), 'reference created')}>Create reference</button>
                  {:else if i.start.source !== 'edge'}
                    {#if confirming === `partial:${i.key}`}
                      <input class="sec" type="number" step="0.1" aria-label="Partial from (s)" bind:value={pFrom} />–<input class="sec" type="number" step="0.1" aria-label="Partial to (s)" bind:value={pTo} />
                      <button class="btn tiny" disabled={busy || !(pTo > pFrom)} onclick={() => act(() => api2.createReference({ session_id: sessionId!, interval_key: i.key, label: label || 'partial', partial: [Math.round(pFrom * 1e9), Math.round(pTo * 1e9)] }), 'partial-inspection reference created (offline only)')}>Create partial</button>
                    {:else}
                      <button class="btn tiny" title="Partial-inspection reference over a span you choose (offline only, never a lap)" onclick={() => { pFrom = Math.ceil(i.start.t_ns / 1e8) / 10; pTo = Math.floor(Math.min(i.end.t_ns, i.start.t_ns + 60e9) / 1e8) / 10; confirming = `partial:${i.key}`; }}>Partial…</button>
                    {/if}
                  {/if}
                </td>
              {/if}
            </tr>
            {#if i.reasons.length}
              <!-- The classification reason on its own full-width line, so it stays readable in a narrow sidebar. -->
              <tr class="whyrow">
                <td></td>
                <td class="why" colspan={operator ? 5 : 4} title={i.reasons.join('; ')}>Why: {i.reasons[0]}{i.reasons.length > 1 ? ` (+${i.reasons.length - 1} more)` : ''}</td>
              </tr>
            {/if}
          {/each}
        </tbody>
      </table>
      <p class="note">*Marker-to-marker duration, not an official lap time. Only consistent intervals can be references; “consistent” is not “verified”.</p>
    {:else if !sessionId}
      <p class="note">Select a session to see its intervals.</p>
    {/if}
    {#if msg}<p class="note" role="status">{msg}</p>{/if}
  </div>
</div>

<style>
  .refselect { display: flex; flex-direction: column; height: 100%; min-height: 0; }
  .refselect .scroll { overflow: auto; flex: 1 1 auto; min-height: 0; -webkit-overflow-scrolling: touch; }
  .refselect table { border-collapse: collapse; width: 100%; font-size: 12px; }
  .refselect th, .refselect td { text-align: left; padding: 2px 5px; border-bottom: 1px solid var(--grid, #1f2733); vertical-align: top; }
  .refselect td.why { white-space: normal; overflow-wrap: anywhere; color: var(--muted); padding-top: 0; }
  .refselect tr:has(+ tr.whyrow) td { border-bottom: none; }
  .refselect td.tabular { white-space: nowrap; }
  .refselect tr.excluded td { color: var(--muted); }
  .refselect .slots { margin: 2px 0 6px 1.2em; padding: 0; font-size: 12px; }
  .refselect h4 { margin: 8px 0 2px; font-size: 12px; }
  .refselect .row { display: flex; gap: 6px; margin: 4px 0; flex-wrap: wrap; }
  .refselect input.lbl { width: 6em; }
  .refselect input.sec { width: 5em; }
  .muted { color: var(--muted); }
</style>
