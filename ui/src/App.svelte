<script lang="ts">
  import CommandBar from './components/CommandBar.svelte';
  import Inspector from './components/Inspector.svelte';
  import Stream from './components/Stream.svelte';
  import TopBar from './components/TopBar.svelte';
  import { doing } from './lib/doing.svelte';
  import { drafts } from './lib/drafts.svelte';
  import { few, list } from './lib/format';
  import { fleet, SCREENS, view } from './lib/store.svelte';
  import Activity from './screens/Activity.svelte';
  import Analysis from './screens/Analysis.svelte';
  import Bans from './screens/Bans.svelte';
  import Canaries from './screens/Canaries.svelte';
  import Config from './screens/Config.svelte';
  import Fleet from './screens/Fleet.svelte';
  import Mesh from './screens/Mesh.svelte';
  import Setup from './screens/Setup.svelte';
  import Trapped from './screens/Trapped.svelte';

  /** Out of sight and not gone while the pass is asked again, with all that was typed. */
  const locked = $derived(fleet.phase === 'locked');
  const empty = $derived(fleet.process > 0 && !fleet.nodes.length);
  const screen = $derived(empty ? 'setup' : view.screen);
  const command = /Mac|iPhone|iPad/.test(navigator.userAgent) ? '⌘K' : 'Ctrl K';

  $effect(() => {
    if (fleet.phase === 'ready' && !empty) view.record();
  });
  $effect(() => {
    if (locked) view.palette = false;
  });

  function onkeydown(e: KeyboardEvent) {
    if (fleet.phase !== 'ready') return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      view.palette = !view.palette;
      return;
    }
    if (e.key === 'Escape' && doing.deed && !view.palette) return doing.close();
    if (view.palette || e.metaKey || e.ctrlKey || e.altKey) return;
    const typing = (e.target as HTMLElement).matches('input:not([type=range]), select, textarea');
    // One step back at a time. Whoever is typing only leaves the panel that covers the page.
    if (e.key === 'Escape') {
      if (view.actor && !typing) return view.back();
      if (!typing) view.range = null;
      view.sheet = false;
    }
    if (typing) return;
    const target = /^\d$/.test(e.key) ? SCREENS[(Number(e.key) + 9) % 10] : undefined;
    if (target) view.go(target.id);
  }
</script>

<svelte:window {onkeydown} onpopstate={() => view.follow()} />
{#if fleet.process}
  <div class="app" hidden={locked}>
    <TopBar {screen} />
    <main class={{ alone: empty }}>
      <div class="view">
        {#if screen === 'fleet'}<Fleet />{:else if screen === 'threats'}<Stream search />{:else if screen === 'trapped'}<Trapped />{:else if screen === 'analysis'}<Analysis />
        {:else if screen === 'bans'}<Bans />{:else if screen === 'canaries'}<Canaries />{:else if screen === 'mesh'}<Mesh />{:else if screen === 'config'}<Config />{:else if screen === 'activity'}<Activity />{:else}<Setup />{/if}
      </div>
      {#if !empty}<Inspector />{/if}
    </main>
    <footer>
      {#if fleet.demo}<span class="bad">Demo<i>: invented data, no server connected</i></span>{/if}
      {#if !fleet.connected}<span class="bad" role="status">Lost the dashboard process, trying again</span>{/if}
      {#each doing.behind as deed (deed)}<button class="word" onclick={() => doing.show(deed)}>{deed.running ? 'Running' : 'Ended'}: {deed.plan?.title} on {few(deed.nodes)}</button>{/each}
      {#if fleet.connected}<span>{fleet.live.length} of {fleet.nodes.length} nodes connected</span>{/if}
      <span class="keys">0-9 screens &nbsp; {#if screen === 'fleet' || screen === 'threats'}j k move &nbsp;{/if} Esc back &nbsp; {command} commands</span>
    </footer>
  </div>
  <CommandBar />
{/if}
{#if locked}
  <div class="page"><h1>Not connected</h1><p>{fleet.problem}</p>
    {#if drafts.waiting.length}<p>What you changed in the configuration of {list(drafts.waiting)} is still here. Open the new address in this tab or in another one, and this page goes on.</p>{/if}
  </div>
{/if}

<style>
  .app { height: 100%; display: grid; grid-template-rows: 48px minmax(0, 1fr) 28px; }
  .app[hidden] { display: none; }
  main { display: grid; grid-template-columns: minmax(0, 1fr) 408px; min-height: 0; }
  main.alone { grid-template-columns: minmax(0, 1fr); }
  .view { min-width: 0; min-height: 0; display: flex; flex-direction: column; }
  footer { display: flex; gap: 22px; align-items: center; padding: 0 24px; border-top: 1px solid var(--line); color: var(--dim); font-size: .75rem; white-space: nowrap; overflow: auto hidden; scrollbar-width: none; }
  .keys { margin-left: auto; }
  i { font-style: normal; }
  @media (max-width: 1180px) { main { grid-template-columns: minmax(0, 1fr) 360px; } }
  @media (max-width: 900px) { .app { grid-template-rows: auto minmax(0, 1fr) 28px; } main { grid-template-columns: minmax(0, 1fr); } .keys, i { display: none; } footer { padding: 0 16px; gap: 14px; } }
</style>
