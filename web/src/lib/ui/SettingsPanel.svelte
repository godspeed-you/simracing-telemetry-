<script lang="ts">
  import { useApp } from '../app.svelte';
  import { api, ApiError } from '../api';
  import { MAX_PROFILE_BYTES } from '../layout/schema';

  const app = useApp();
  let msg = $state<string | null>(null);
  let renaming = $state<string | null>(null);
  let newName = $state('');
  let importText = $state('');
  let exported = $state<string | null>(null);
  const lan = $derived(app.auth?.mode === 'lan');
  const plain = $derived(lan && !app.caps?.tls && location.protocol !== 'https:');

  function setRate(r: 30 | 60) {
    app.prefs.rateHz = r;
    app.savePrefs();
    app.syncSubscription();
  }
  function act(f: () => void, ok: string) {
    try {
      f();
      msg = ok;
    } catch (e) {
      msg = (e as Error).message;
    }
  }
  async function onFile(ev: Event) {
    const f = (ev.currentTarget as HTMLInputElement).files?.[0];
    if (!f) return;
    if (f.size > MAX_PROFILE_BYTES + 1024) {
      msg = 'File too large (limit 64 KiB).';
      return;
    }
    importText = await f.text();
  }
  async function logout() {
    await api.logout().catch(() => {});
    await app.refreshAuth();
    app.tel.stop();
    if (!app.needsPairing) app.startStream();
  }
  async function revokeAll() {
    if (!confirm('Log out every other browser session?')) return;
    try {
      const r = await api.revokeAll();
      msg = `Revoked ${r.revoked} other session(s).`;
    } catch (e) {
      msg = `Revocation failed: ${e instanceof ApiError ? e.code : 'unreachable'}`;
    }
  }
</script>

<aside class="drawer settings" aria-label="Settings">
  <div class="ep-head"><h2>Settings</h2><button class="btn" onclick={() => (app.drawer = 'none')}>Close</button></div>
  {#if msg}<p class="lmeta" role="status">{msg}</p>{/if}

  <section>
    <h3>Display</h3>
    <div class="field row">
      <span class="flabel">Update rate</span>
      <button class="btn small" aria-pressed={app.prefs.rateHz === 60} onclick={() => setRate(60)}>60 Hz</button>
      <button class="btn small" aria-pressed={app.prefs.rateHz === 30} onclick={() => setRate(30)}>30 Hz</button>
    </div>
    <label class="check"><input type="checkbox" bind:checked={app.prefs.safePalette} onchange={() => app.savePrefs()} /> Color-safe palette</label>
    <p class="lmeta">Display rate is how often this screen receives updates; it is not the measurement rate of any channel. Plot lines connect adjacent actual samples (visual interpolation) and break at gaps and invalid samples; discrete channels are drawn as steps.</p>
  </section>

  <section>
    <h3>Connection</h3>
    <dl class="kv">
      <dt>Mode</dt><dd>{app.auth?.mode ?? '—'}{app.caps?.tls ? ' · HTTPS' : ''}</dd>
      <dt>Role</dt><dd>{app.auth?.role ?? 'anonymous local viewer'}</dd>
      <dt>Browser control</dt><dd>{app.auth?.control_enabled ? 'enabled on server' : 'disabled on server'}</dd>
      {#if app.auth?.expires_at_unix}<dt>Session expires</dt><dd>{new Date(app.auth.expires_at_unix * 1000).toLocaleString()}</dd>{/if}
      <dt>Build</dt><dd class="mono">{app.caps?.version ?? '—'} · {app.caps?.build_id ?? '—'}</dd>
    </dl>
    {#if plain}<p class="warnbox" role="alert">Plain HTTP on the LAN: pairing codes, cookies and telemetry are visible to anyone on this network. Use only a trusted home network, or start the server with TLS.</p>{/if}
    <div class="row wrap">
      {#if app.auth?.control_enabled && !app.isOperator}<button class="btn" onclick={() => (app.drawer = 'pair')}>Pair as operator…</button>{/if}
      {#if app.auth?.authenticated}<button class="btn" onclick={logout}>Log out</button>{/if}
      {#if app.isOperator}<button class="btn danger" onclick={revokeAll}>Revoke other sessions</button>{/if}
    </div>
  </section>

  <section>
    <h3>Layouts</h3>
    {#if app.profiles.issues.length}
      <div class="warnbox" role="alert">
        {#each app.profiles.issues as i, k (k)}<p>{i.message}</p>{/each}
        <div class="row wrap">
          <button class="btn small" onclick={() => (exported = app.profiles.recoveryText())}>Show recovery data</button>
          <button class="btn small" onclick={() => app.profiles.discardRecovery()}>Discard recovery data</button>
        </div>
      </div>
    {/if}
    <ul class="profile-list">
      {#each app.profiles.all as p (p.id)}
        <li>
          {#if renaming === p.id}
            <input type="text" maxlength="64" bind:value={newName} aria-label="New name" />
            <button class="btn small" onclick={() => act(() => { app.profiles.rename(p.id, newName); renaming = null; }, 'Renamed.')}>OK</button>
            <button class="btn small" onclick={() => (renaming = null)}>Cancel</button>
          {:else}
            <span class:active={app.profiles.activeId === p.id}>{p.name}{p.builtin ? ' (preset)' : ''}</span>
            <span class="row">
              <button class="btn small" onclick={() => app.selectProfile(p.id)} disabled={!!app.editor}>Use</button>
              <button class="btn small" onclick={() => act(() => app.profiles.duplicate(p.id), 'Duplicated.')}>Duplicate</button>
              <button class="btn small" onclick={() => (exported = app.profiles.exportText(p.id))}>Export</button>
              {#if !p.builtin}
                <button class="btn small" onclick={() => { renaming = p.id; newName = p.name; }}>Rename</button>
                <button class="btn small danger" onclick={() => confirm(`Delete layout "${p.name}"?`) && act(() => app.profiles.remove(p.id), 'Deleted.')}>Delete</button>
              {/if}
            </span>
          {/if}
        </li>
      {/each}
    </ul>
    {#if exported !== null}
      <label for="export-text">Layout JSON (copy to save elsewhere; contains no credentials or telemetry)</label>
      <textarea id="export-text" readonly rows="6">{exported}</textarea>
      <button class="btn small" onclick={() => (exported = null)}>Hide</button>
    {/if}
    <h4>Import layout</h4>
    <input type="file" accept="application/json,.json" onchange={onFile} aria-label="Choose layout file" />
    <textarea rows="4" bind:value={importText} aria-label="Layout JSON to import" maxlength={MAX_PROFILE_BYTES + 1024}></textarea>
    <button class="btn small" disabled={!importText} onclick={() => act(() => { app.profiles.importText(importText); importText = ''; }, 'Imported as a new layout.')}>Import as new layout</button>
    {#if !app.profiles.persistent}<p class="lmeta warn-text" role="alert">Browser storage is unavailable (private mode or blocked): layout changes last only until this tab is closed.</p>{/if}
    <p class="lmeta">Layouts are stored only in this browser for this address ({location.host}); they are not synced to other devices and are lost if browser data is cleared.</p>
  </section>
</aside>
