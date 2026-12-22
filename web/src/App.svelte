<script lang="ts">
  import { onMount } from 'svelte';
  import { AppCtx, provideApp } from './lib/app.svelte';
  import TopBar from './lib/ui/TopBar.svelte';
  import ControlBar from './lib/ui/ControlBar.svelte';
  import Grid from './lib/ui/Grid.svelte';
  import EditorPanel from './lib/ui/EditorPanel.svelte';
  import SettingsPanel from './lib/ui/SettingsPanel.svelte';
  import PairDialog from './lib/ui/PairDialog.svelte';
  import SessionCatalog from './lib/widgets/SessionCatalog.svelte';

  const app = new AppCtx();
  provideApp(app);
  // Debug/benchmark hook (measurement data only; no credentials).
  (globalThis as unknown as { __simtel?: AppCtx }).__simtel = app;

  let controlsOpen = $state(false);
  let lastProfile = '';
  $effect(() => {
    // Drive keeps the controls collapsed; other presets open them.
    const p = app.profiles.active;
    if (p.id !== lastProfile) {
      lastProfile = p.id;
      controlsOpen = (p.origin ?? p.id) !== 'preset-drive';
    }
  });

  // Subscription follows the displayed layout.
  $effect(() => {
    void app.layout;
    void app.tel.welcome;
    app.syncSubscription();
  });

  // Schema change (source switch/renegotiation) invalidates local view state;
  // an epoch change (seek/restart) clears the transient cursor.
  let schemaRef: unknown = null;
  let epochRef = -1;
  $effect(() => {
    const s = app.tel.schema;
    if (s !== schemaRef) {
      schemaRef = s;
      app.view.reset();
    }
  });
  $effect(() => {
    void app.tel.tick;
    if (app.tel.epoch !== epochRef) {
      epochRef = app.tel.epoch;
      app.view.clearCursor();
    }
  });

  onMount(() => {
    void app.init();
    let raf = 0;
    const loop = (now: number) => {
      app.tel.onAnimationFrame(now);
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    const onVis = () => {
      if (document.hidden) {
        app.view.clearTransient();
      } else {
        app.tel.resetRenderClock();
        void app.refreshAuth();
      }
    };
    const onResize = () => app.onResize();
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      app.view.clearTransient();
      // Escape also closes the sessions/settings drawer and the pairing dialog.
      if (app.drawer !== 'none') app.drawer = 'none';
    };
    document.addEventListener('visibilitychange', onVis);
    window.addEventListener('resize', onResize);
    window.addEventListener('keydown', onKey);
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('visibilitychange', onVis);
      window.removeEventListener('resize', onResize);
      window.removeEventListener('keydown', onKey);
      app.tel.stop();
    };
  });
</script>

<div class="app" class:safe-palette={app.prefs.safePalette} class:editing={!!app.editor} data-bp={app.bp}>
  {#if app.authError && !app.auth}
    <main class="center">
      <h1>simtel</h1>
      <p role="alert">Cannot reach the simtel server ({app.authError}).</p>
      <button class="btn" onclick={() => app.init()}>Retry</button>
    </main>
  {:else if app.needsPairing}
    <main class="center"><PairDialog gate /></main>
  {:else}
    <TopBar />
    {#if app.tel.conn === 'failed'}
      <div class="banner bad" role="alert">
        {#if app.tel.connError === 'auth'}Your session is no longer valid. <button class="btn small" onclick={async () => { await app.refreshAuth(); if (!app.needsPairing) app.startStream(); }}>Re-check</button>
        {:else if app.tel.connError === 'protocol'}This page is incompatible with the server version. <button class="btn small" onclick={() => location.reload()}>Reload</button>
        {:else if app.tel.connError === 'rejected'}The server rejected this layout's channel subscription (too many or invalid channels). Edit the layout, then <button class="btn small" onclick={() => app.tel.retry()}>Retry</button>
        {:else}Connection failed. <button class="btn small" onclick={() => app.tel.retry()}>Retry</button>{/if}
      </div>
    {:else if app.tel.conn === 'disconnected'}
      <div class="banner warn" role="status">Disconnected — reconnecting automatically. History was cleared; values are not current.{#if app.tel.connError === 'too_many_clients'} (server client limit reached){/if}</div>
    {:else if app.tel.srcState?.source && app.tel.conn === 'live' && ['waiting', 'disconnected', 'unsupported'].includes(app.tel.srcState.source.state)}
      {@const src = app.tel.srcState.source}
      <div class="banner {src.state === 'unsupported' ? 'bad' : 'info'}" role="status" data-testid="source-banner">
        {#if src.state === 'waiting'}Waiting for the simulator: no data yet. Start a session in the game; this page updates by itself.
        {:else if src.state === 'disconnected'}The simulator is gone. The last values are held and marked; nothing shown is current.
        {:else}This game version is not supported: {src.detail} Nothing is decoded; raw recording continues if enabled.{/if}
      </div>
    {:else if app.tel.srcState?.lifecycle === 'idle' && app.tel.conn === 'live'}
      <div class="banner info" role="status">No session loaded. {app.canControl ? 'Pick one under Sessions.' : app.controlReason}</div>
    {/if}
    <div class="body">
      <main class="content" aria-label="Dashboard: {app.shown.name}">
        {#if app.layout.derived && !app.editor}<p class="derived-note lmeta">Auto-arranged for this screen size.</p>{/if}
        <Grid variant={app.layout.variant} region={app.gridRegion} id="dash-grid" />
      </main>
      {#if app.editor}<EditorPanel />{/if}
      {#if app.drawer === 'settings'}<SettingsPanel />{/if}
      {#if app.drawer === 'sessions'}
        <aside class="drawer" aria-label="Sessions drawer">
          <div class="ep-head"><h2>Sessions</h2><button class="btn" onclick={() => (app.drawer = 'none')}>Close</button></div>
          <SessionCatalog />
        </aside>
      {/if}
      {#if app.drawer === 'sidebar' && app.hasSidebar}
        <aside class="drawer sidebar-drawer" id="sidebar-drawer" aria-label="Sidebar drawer">
          <div class="ep-head"><h2>Sidebar</h2><button class="btn" onclick={() => (app.drawer = 'none')}>Close</button></div>
          <Grid variant={app.layout.variant} region="side" />
        </aside>
      {/if}
      {#if app.drawer === 'pair'}<div class="modal"><PairDialog /></div>{/if}
    </div>
    <ControlBar bind:open={controlsOpen} />
  {/if}
</div>
