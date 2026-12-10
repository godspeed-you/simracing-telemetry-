<script lang="ts">
  import { useApp } from '../app.svelte';
  import type { WidgetInstance } from '../layout/schema';
  import { formatNumber } from '../units';

  let { inst }: { inst: WidgetInstance } = $props();
  const app = useApp();
  const tel = app.tel;
  const rows = $derived.by(() => {
    void tel.tick;
    const schema = tel.schema;
    if (!schema) return [];
    const want = Array.isArray(inst.config.channels) ? (inst.config.channels as string[]) : [];
    const chans = want.length ? want.map((id) => tel.byId.get(id)).filter((c) => !!c) : schema.subscribed.map((i) => schema.channels[i]).filter((c) => !!c);
    return chans.slice(0, 64).map((c) => {
      const n = tel.counts.get(c.index);
      const l = app.view.latest(tel, c.index);
      return {
        c,
        obs: tel.observedHz.get(c.index),
        n,
        age: l ? (tel.positionNs - l.t) / 1e6 : null,
      };
    });
  });
  const s = $derived(tel.stats);
</script>

<div class="quality" role="region" aria-label="Data quality">
  <div class="head"><span class="label">Data quality</span></div>
  <dl class="kv compact">
    <dt>Publish</dt><dd class="tabular">{s.fpsRx} frames/s (requested {tel.rateHz} Hz)</dd>
    <dt>Render</dt><dd class="tabular">{s.renderFps} fps{s.renderP95Ms !== null ? ` · p95 ${formatNumber(s.renderP95Ms, 1)} ms` : ''}</dd>
    <dt>Coalesced</dt><dd class="tabular">{s.decimatedBlocks} decimated blocks · {s.seqGaps} replaced frames</dd>
    <dt>Transfer</dt><dd class="tabular">{formatNumber(s.bytesPerSec / 1024, 1)} KiB/s</dd>
    <dt>Latency</dt><dd class="tabular">{s.e2eP95Ms !== null ? `p95 ${formatNumber(s.e2eP95Ms, 1)} ms ingest→render (±${formatNumber((s.clockRttMs ?? 0) / 2, 1)} ms)` : 'unmeasured'}</dd>
  </dl>
  {#if rows.length}
    <div class="table-scroll">
      <table>
        <thead><tr><th scope="col">Channel</th><th scope="col">Native</th><th scope="col">Observed</th><th scope="col">Prov.</th><th scope="col">Valid</th><th scope="col">Inv.</th><th scope="col">Gaps</th><th scope="col">Age</th></tr></thead>
        <tbody>
          {#each rows as r (r.c.index)}
            <tr class:warn={r.c.status !== 'available'}>
              <th scope="row" title={r.c.id}>{r.c.name}{r.c.status !== 'available' ? ' (unsupported)' : ''}</th>
              <td class="tabular">{r.c.nominal_hz ? `${r.c.nominal_hz} Hz` : r.c.cadence}</td>
              <td class="tabular">{r.obs !== undefined ? `${formatNumber(r.obs, 1)} Hz` : '—'}</td>
              <td>{r.c.provenance}{r.c.si_unit ? '' : ' · raw'}</td>
              <td class="tabular">{r.n?.valid ?? 0}</td>
              <td class="tabular">{r.n?.invalid ?? 0}</td>
              <td class="tabular">{r.n?.gap ?? 0}</td>
              <td class="tabular">{r.age !== null ? `${formatNumber(r.age, 0)} ms` : '—'}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="lmeta">Counts are display samples received since the last epoch; observed rate counts source samples represented per source second.</p>
  {:else}
    <p class="note">{tel.schema ? 'No channels subscribed.' : 'Waiting for session…'}</p>
  {/if}
</div>
