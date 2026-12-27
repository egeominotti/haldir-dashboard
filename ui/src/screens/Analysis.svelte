<script lang="ts">
  import Attackers from '../charts/Attackers.svelte';
  import Flow from '../charts/Flow.svelte';
  import Skyline from '../charts/Skyline.svelte';
  import Campaigns from '../components/Campaigns.svelte';
  import { clock } from '../lib/format';
  import { view } from '../lib/store.svelte';
  const HOURS = [1, 6, 24] as const;
  function choose(h: (typeof HOURS)[number]) {
    view.hours = h;
    view.range = null;
  }
</script>

<div class="analysis">
  <div class="top">
    <h1>Analysis</h1>
    <div class="seg" role="group" aria-label="Time window">{#each HOURS as h (h)}<button aria-pressed={view.hours === h} onclick={() => choose(h)}>{h === 1 ? '1 hour' : `${h} hours`}</button>{/each}</div>
    {#if view.range}<button class="btn" onclick={() => (view.range = null)}>{clock(view.range[0], false)} to {clock(view.range[1], false)}, clear</button>
    {:else}<span class="note">Drag across the skyline to look closer</span>{/if}
  </div>
  <Skyline /><Flow /><Attackers /><Campaigns />
</div>

<style>
  .analysis { overflow: auto; flex: 1; min-height: 0; }
  .top { display: flex; align-items: center; gap: 10px 20px; flex-wrap: wrap; padding: 10px 24px; min-height: 52px; border-bottom: 1px solid var(--line); position: sticky; top: 0; background: var(--bg); z-index: 3; }
  h1 { font-size: 1.375rem; }
  .btn { padding: 4px 11px; }
  @media (max-width: 900px) { .top { padding: 10px 16px; } }
</style>
