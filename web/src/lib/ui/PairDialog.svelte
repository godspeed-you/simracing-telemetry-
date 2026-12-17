<script lang="ts">
  import { useApp } from '../app.svelte';
  import { api, ApiError } from '../api';
  import PinPad from './PinPad.svelte';

  let { gate = false }: { gate?: boolean } = $props();
  const app = useApp();
  let code = $state('');
  let error = $state<string | null>(null);
  let busy = $state(false);
  let input: HTMLInputElement | undefined = $state();
  $effect(() => input?.focus());

  const MESSAGES: Record<string, string> = {
    bad_code: 'That code is not valid.',
    rate_limited: 'Too many attempts. Wait a few minutes and try again.',
    too_many_sessions: 'The server has too many active sessions.',
    forbidden_origin: 'This page address is not allowed by the server (check --allowed-host).',
  };

  async function submit(ev: SubmitEvent) {
    ev.preventDefault();
    if (busy || !code.trim()) return;
    busy = true;
    error = null;
    try {
      await api.pair(code);
      code = '';
      await app.refreshAuth();
      app.drawer = 'none';
      app.startStream();
    } catch (e) {
      error = e instanceof ApiError ? (MESSAGES[e.code] ?? `Pairing failed (${e.code}).`) : 'Server unreachable.';
    } finally {
      busy = false;
    }
  }
</script>

 {#if app.auth?.pairing?.mode === 'pin'}
<PinPad {gate} />
{:else}
<div class="pair" class:gate role="dialog" aria-modal={gate ? 'true' : undefined} aria-labelledby="pair-title">
  <h2 id="pair-title">{gate ? 'Pair this screen' : 'Pair as operator'}</h2>
  <p>
    Enter the {gate ? 'viewer or operator' : 'operator'} pairing code printed by <code>simtel serve</code> on the computer running the server. The code is exchanged for a browser session; it is never stored in this browser.
  </p>
  <form onsubmit={submit}>
    <label for="pair-code">Pairing code</label>
    <input id="pair-code" bind:this={input} bind:value={code} type="password" autocomplete="off" spellcheck="false" autocapitalize="characters" maxlength="128" required />
    <div class="row">
      <button class="btn primary" type="submit" disabled={busy}>{busy ? 'Pairing…' : 'Pair'}</button>
      {#if !gate}<button class="btn" type="button" onclick={() => (app.drawer = 'none')}>Cancel</button>{/if}
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
  {#if app.auth?.mode === 'lan' && location.protocol !== 'https:'}
    <p class="warnbox">Plain HTTP: anyone on this network can observe the code and the session. Use a trusted network or TLS.</p>
  {/if}
</div>
{/if}
