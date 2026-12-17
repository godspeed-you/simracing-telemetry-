<script lang="ts">
  // Four-digit PIN pairing (ADR-0009): four digit positions, an on-screen
  // keypad and physical keyboard input; the fourth digit submits. The
  // entered PIN selects the role on the server; it is never stored here.
  import { useApp } from '../app.svelte';
  import { api, ApiError } from '../api';

  let { gate = false }: { gate?: boolean } = $props();
  const app = useApp();
  let digits = $state<string[]>([]);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let shake = $state(false);
  /** Submitted attempts (exposed as data-attempts for tests). */
  let attempts = $state(0);
  let root: HTMLDivElement | undefined = $state();
  $effect(() => root?.focus());

  const pairing = $derived(app.auth?.pairing ?? null);
  const blocked = $derived(pairing !== null && pairing.state !== 'open');
  const HOWTO = 'Start pairing again on the server computer: type "pair" in the simtel serve window, or run simtel pairing rearm.';
  const STATE_TEXT: Record<string, string> = {
    expired: `Pairing time has ended. ${HOWTO}`,
    locked: `Pairing is locked after too many wrong PINs. ${HOWTO}`,
    closed: `Every PIN of this pairing has been used. ${HOWTO}`,
  };
  const MESSAGES: Record<string, string> = {
    bad_code: 'Wrong PIN. Check the PIN shown by simtel serve.',
    rate_limited: 'Too many wrong PINs from this device. Start pairing again on the server.',
    pairing_expired: STATE_TEXT.expired!,
    pairing_locked: STATE_TEXT.locked!,
    pairing_closed: STATE_TEXT.closed!,
    too_many_sessions: 'The server has too many active sessions.',
    forbidden_origin: 'This page address is not allowed by the server (check --allowed-host).',
  };
  const notice = $derived(error ?? (blocked && pairing ? (STATE_TEXT[pairing.state] ?? null) : null));

  function press(d: string) {
    if (busy || digits.length >= 4) return;
    error = null;
    digits = [...digits, d];
    if (digits.length === 4) void submit();
  }
  function back() {
    if (busy) return;
    error = null;
    digits = digits.slice(0, -1);
  }
  function clear() {
    if (busy) return;
    digits = [];
  }

  async function submit() {
    busy = true;
    const pin = digits.join('');
    try {
      await api.pair(pin);
      digits = [];
      await app.refreshAuth();
      app.drawer = 'none';
      app.startStream();
    } catch (e) {
      digits = [];
      error = e instanceof ApiError ? (MESSAGES[e.code] ?? `Pairing failed (${e.code}).`) : 'Server unreachable.';
      shake = true;
      setTimeout(() => (shake = false), 400);
      await app.refreshAuth();
    } finally {
      busy = false;
      attempts += 1;
    }
  }

  function onkey(ev: KeyboardEvent) {
    if (ev.key >= '0' && ev.key <= '9' && ev.key.length === 1) {
      ev.preventDefault();
      press(ev.key);
    } else if (ev.key === 'Backspace') {
      ev.preventDefault();
      back();
    } else if (ev.key === 'Escape' && !gate) {
      app.drawer = 'none';
    }
  }

  async function retry() {
    error = null;
    await app.refreshAuth();
  }
</script>

<div
  class="pinpad"
  class:gate
  role="dialog"
  aria-modal={gate ? 'true' : undefined}
  aria-labelledby="pin-title"
  aria-describedby="pin-help"
  tabindex="-1"
  data-attempts={attempts}
  bind:this={root}
  onkeydown={onkey}
>
  <h2 id="pin-title">{gate ? 'Pair this screen' : 'Pair as operator'}</h2>
  <p id="pin-help" class="help">Enter the 4-digit PIN shown by <code>simtel serve</code>. The PIN decides whether this screen views or controls the replay.</p>
  <div class="slots" class:shake aria-label="PIN, {digits.length} of 4 digits entered" role="status" data-testid="pin-slots">
    {#each [0, 1, 2, 3] as k (k)}
      <span class="slot" class:filled={k < digits.length} class:next={k === digits.length && !busy}>{k < digits.length ? '•' : ''}</span>
    {/each}
  </div>
  {#if notice}<p class="error" role="alert" data-testid="pin-error">{notice}</p>{/if}
  <div class="keys" role="group" aria-label="Keypad">
    {#each ['1', '2', '3', '4', '5', '6', '7', '8', '9'] as d (d)}
      <button type="button" class="key" disabled={busy || blocked} onclick={() => press(d)}>{d}</button>
    {/each}
    <button type="button" class="key fn" disabled={busy || digits.length === 0} onclick={clear} aria-label="Clear">C</button>
    <button type="button" class="key" disabled={busy || blocked} onclick={() => press('0')}>0</button>
    <button type="button" class="key fn" disabled={busy || digits.length === 0} onclick={back} aria-label="Delete last digit">⌫</button>
  </div>
  <div class="row">
    {#if blocked}<button class="btn" type="button" onclick={retry}>Check again</button>{/if}
    {#if !gate}<button class="btn" type="button" onclick={() => (app.drawer = 'none')}>Cancel</button>{/if}
    {#if busy}<span class="muted">Pairing…</span>{/if}
  </div>
  {#if app.auth?.mode === 'lan' && location.protocol !== 'https:'}
    <p class="warnbox">Plain HTTP: anyone on this network can observe the PIN and the session. Use a trusted network or TLS.</p>
  {/if}
</div>

<style>
  .pinpad {
    background: var(--panel);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 16px;
    width: min(26rem, 100%);
    max-height: 100%;
    overflow: auto;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 10px;
    outline: none;
  }
  h2 {
    margin: 0;
    font-size: 1.2rem;
  }
  .help {
    margin: 0;
    color: var(--muted);
    font-size: 0.9rem;
  }
  .slots {
    display: flex;
    justify-content: center;
    gap: 12px;
  }
  .slot {
    width: 3.2rem;
    height: 3.6rem;
    border: 2px solid var(--border);
    border-radius: 8px;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 2rem;
    font-weight: 700;
    background: var(--panel-2);
  }
  .slot.filled {
    border-color: var(--accent);
  }
  .slot.next {
    border-color: var(--muted);
  }
  .shake {
    animation: shake 0.35s;
  }
  @keyframes shake {
    25% {
      transform: translateX(-6px);
    }
    75% {
      transform: translateX(6px);
    }
  }
  .keys {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 8px;
  }
  .key {
    min-height: 56px;
    font-size: 1.5rem;
    font-weight: 600;
    border-radius: 10px;
    border: 1px solid var(--border);
    background: var(--panel-2);
    color: inherit;
    cursor: pointer;
    touch-action: manipulation;
  }
  .key:active:not(:disabled) {
    background: var(--border);
  }
  .key:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .key:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .key.fn {
    font-size: 1.2rem;
    color: var(--muted);
  }
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .error {
    margin: 0;
    text-align: center;
  }
  /* landscape tablets (800x480): keypad beside the PIN */
  @media (orientation: landscape) and (max-height: 560px) {
    .pinpad {
      width: min(44rem, 100%);
      display: grid;
      grid-template-columns: 1fr 1fr;
      grid-template-areas:
        'title keys'
        'help keys'
        'slots keys'
        'error keys'
        'row keys'
        'warn keys';
      align-content: start;
      column-gap: 18px;
    }
    h2 {
      grid-area: title;
    }
    .help {
      grid-area: help;
    }
    .slots {
      grid-area: slots;
    }
    .error {
      grid-area: error;
    }
    .row {
      grid-area: row;
    }
    .keys {
      grid-area: keys;
    }
    .key {
      min-height: 48px;
    }
    .warnbox {
      grid-area: warn;
    }
  }
</style>
