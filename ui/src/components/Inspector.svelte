<script lang="ts">
  import { fleet, view } from '../lib/store.svelte';
  import { doing } from '../lib/doing.svelte';
  import ActionPanel from './ActionPanel.svelte';
  import ActorPanel from './ActorPanel.svelte';
  import NodePanel from './NodePanel.svelte';
  const phone = matchMedia('(max-width: 900px)');
  let covers = $state(phone.matches);
  $effect(() => {
    const change = () => (covers = phone.matches);
    phone.addEventListener('change', change);
    return () => phone.removeEventListener('change', change);
  });
  const open = $derived(view.sheet || doing.deed !== null);
  let close = $state<HTMLElement>();
  let panel = $state<HTMLElement>();
  let before: Element | null = null;
  /** On a phone the panel covers the page, so the keyboard goes in with it and comes back after. */
  $effect(() => {
    if (!covers) return;
    if (open) {
      before = document.activeElement;
      close?.focus({ preventScroll: true });
    } else if (before instanceof HTMLElement && before.isConnected) before.focus({ preventScroll: true });
  });
  /** The page behind it cannot be seen, so the keyboard does not go there. */
  function stay(e: FocusEvent) {
    if (covers && open && !view.palette && !panel?.contains(e.target as Node)) close?.focus({ preventScroll: true });
  }
  const node = $derived(fleet.node(view.node) ?? fleet.nodes[0]);
</script>

<svelte:window onfocusin={stay} />
<aside bind:this={panel} class={{ open }} aria-label="Details" role={covers ? 'dialog' : undefined} aria-modal={covers && open ? 'true' : undefined}>
  <button class="close" bind:this={close} onclick={() => { view.sheet = false; doing.close(); }}>Close</button>
  {#if doing.deed}{#key doing.deed}<ActionPanel deed={doing.deed} />{/key}{/if}
  <!-- What was typed here is still there after an action. -->
  <div hidden={doing.deed !== null}>
    {#if view.actor}
      <button class="back" onclick={() => view.back()}>Back to {node?.id ?? 'the node'}</button>
      {#key view.actor}<ActorPanel id={view.actor} />{/key}
    {:else if node}{#key node.id}<NodePanel {node} />{/key}{/if}
  </div>
</aside>

<style>
  aside { border-left: 1px solid var(--line); background: var(--panel); overflow: auto; min-height: 0; }
  aside :global(.sec) { padding: 18px 24px; border-bottom: 1px solid var(--line); }
  aside :global(.sec h2) { font-size: 1.375rem; line-height: 1.2; overflow-wrap: anywhere; }
  aside :global(.sec h3) { font-size: 1.03125rem; margin-bottom: 10px; }
  aside :global(.sec h2 + p), aside :global(.sec p + p) { margin-top: 8px; }
  aside :global(dl) { display: grid; grid-template-columns: auto 1fr; gap: 5px 18px; }
  aside :global(dt) { color: var(--muted); }
  aside :global(dd) { text-align: right; overflow-wrap: anywhere; }
  aside :global(dd:not(.bad)) { color: var(--ink); }
  .back { padding: 14px 24px 0; color: var(--muted); overflow-wrap: anywhere; }
  .back:hover { color: var(--ink); }
  .close { display: none; }
  @media (max-width: 900px) {
    aside { position: fixed; inset: auto 0 0 0; max-height: 78vh; border: 0; border-top: 1px solid var(--line2); z-index: 3; transform: translateY(100%); visibility: hidden; }
    aside.open { transform: none; visibility: visible; }
    aside :global(.sec) { padding: 16px; }
    .close { display: block; width: 100%; text-align: right; padding: 12px 16px; color: var(--muted); position: sticky; top: 0; background: var(--panel); border-bottom: 1px solid var(--line); z-index: 1; }
    .back { padding: 14px 16px 0; }
  }
  @media (max-width: 900px) and (prefers-reduced-motion: no-preference) { aside { transition: transform 180ms ease-out; } }
</style>
