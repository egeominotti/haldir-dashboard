<script lang="ts">
  import { fleet, view } from '../lib/store.svelte';
  import { doing } from '../lib/doing.svelte';
  import ActionPanel from './ActionPanel.svelte';
  import ActorPanel from './ActorPanel.svelte';
  import NodePanel from './NodePanel.svelte';
  const node = $derived(fleet.node(view.node) ?? fleet.nodes[0]);
</script>

<aside class={{ open: view.sheet || doing.open }} aria-label="Details">
  <button class="close" onclick={() => { view.sheet = false; doing.close(); }}>Close</button>
  {#if doing.open}<ActionPanel />
  {:else if view.actor}
    <button class="back" onclick={() => view.back()}>Back to {node?.id ?? 'the node'}</button>
    {#key view.actor}<ActorPanel id={view.actor} />{/key}
  {:else if node}{#key node.id}<NodePanel {node} />{/key}{/if}
</aside>

<style>
  aside { border-left: 1px solid var(--line); background: var(--panel); overflow: auto; min-height: 0; }
  aside :global(.sec) { padding: 18px 24px; border-bottom: 1px solid var(--line); }
  aside :global(.sec h2) { font-size: 22px; line-height: 1.2; overflow-wrap: anywhere; }
  aside :global(.sec h3) { font-size: 16.5px; margin-bottom: 10px; }
  aside :global(.sec h2 + p), aside :global(.sec p + p) { margin-top: 8px; }
  aside :global(dl) { display: grid; grid-template-columns: auto 1fr; gap: 5px 18px; }
  aside :global(dt) { color: var(--muted); }
  aside :global(dd) { text-align: right; overflow-wrap: anywhere; }
  aside :global(dd:not(.bad)) { color: var(--ink); }
  .back { padding: 14px 24px 0; color: var(--muted); }
  .back:hover { color: var(--ink); }
  .close { display: none; }
  @media (max-width: 900px) {
    aside { position: fixed; inset: auto 0 0 0; max-height: 78vh; border: 0; border-top: 1px solid var(--line2); z-index: 3; transform: translateY(100%); visibility: hidden; }
    aside.open { transform: none; visibility: visible; }
    aside :global(.sec) { padding: 16px; }
    .close { display: block; float: right; padding: 14px 16px; color: var(--muted); position: sticky; top: 0; }
    .back { padding: 14px 16px 0; }
  }
  @media (max-width: 900px) and (prefers-reduced-motion: no-preference) { aside { transition: transform 180ms ease-out; } }
</style>
