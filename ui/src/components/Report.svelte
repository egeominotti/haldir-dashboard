<script lang="ts">
  import { explain, save } from '../lib/api';

  let { node, here }: { node: string; here: boolean } = $props();
  const SPANS = [[24, 'Last day'], [168, 'Last week'], [720, 'Last 30 days'], [0, 'Everything it kept']] as const;
  let hours = $state<number>(24);
  let busy = $state(false);
  let problem = $state<string | null>(null);
  async function keep(format: 'markdown' | 'json') {
    busy = true;
    problem = null;
    const day = new Date().toISOString().slice(0, 10);
    try {
      await save(`haldir-${node}-${day}.${format === 'json' ? 'json' : 'md'}`, `/api/nodes/${encodeURIComponent(node)}/report`, { format, hours });
    } catch (err) {
      problem = explain(err);
    }
    busy = false;
  }
</script>

<div class="sec">
  <h3>Report</h3>
  <p class="note">Who attacked {node}, step by step, and what Haldir did. Made on the node, saved on this computer.</p>
  <div class="line">
    <select class="field" bind:value={hours} aria-label="Time covered">{#each SPANS as [h, name] (h)}<option value={h}>{name}</option>{/each}</select>
    <button class="btn" disabled={busy || !here} onclick={() => keep('markdown')}>To read</button>
    <button class="btn" disabled={busy || !here} onclick={() => keep('json')}>JSON</button>
  </div>
  {#if busy}<p class="note" role="status">Asking {node}</p>{/if}
  {#if problem}<p class="bad" role="alert">{problem}</p>{/if}
</div>

<style>
  .line { display: flex; gap: 8px; margin: 12px 0 6px; }
  .line button { white-space: nowrap; }
  select { background: var(--panel); }
</style>
