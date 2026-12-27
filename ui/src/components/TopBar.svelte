<script lang="ts">
  import { SCREENS, view, type Screen } from '../lib/store.svelte';
  import { changeTheme, nextTheme } from '../lib/theme.svelte';
  let { screen }: { screen: Screen } = $props();
  let nav = $state<HTMLElement>();
  $effect(() => {
    void screen;
    nav?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  });
  const command = /Mac|iPhone|iPad/.test(navigator.userAgent) ? '⌘K' : 'Ctrl K';
</script>

<header>
  <div class="brand">
    <svg viewBox="0 0 4 7" shape-rendering="crispEdges" fill="currentColor" aria-hidden="true">
      <path d="M0 0h1v1H0zM1 1h1v1H1zM2 2h1v1H2zM3 3h1v1H3zM2 4h1v1H2zM1 5h1v1H1zM0 6h1v1H0z" />
    </svg>haldir
  </div>
  <nav aria-label="Screens" bind:this={nav}>
    {#each SCREENS as s (s.id)}
      <button aria-current={screen === s.id ? 'page' : undefined} onclick={() => view.go(s.id)}>{s.name}</button>
    {/each}
  </nav>
  <div class="end">
    <button aria-label="Search or run" onclick={() => (view.palette = true)}><span>Search or run</span><kbd>{command}</kbd></button>
    <button title="Change the colours: dark, light, or as the system" onclick={() => changeTheme(nextTheme())}>{{ dark: 'Dark', light: 'Light', auto: 'Auto' }[nextTheme()]}</button>
  </div>
</header>

<style>
  header { display: flex; align-items: stretch; border-bottom: 1px solid var(--line); min-width: 0; }
  .brand { display: flex; align-items: center; gap: 10px; padding: 0 20px; font: 1.375rem/1 Departure, monospace; color: var(--ink); }
  .brand svg { width: 14px; height: 22px; color: var(--ok); }
  nav { display: flex; min-width: 0; overflow-x: auto; scrollbar-width: none; }
  nav button { padding: 0 14px; color: var(--muted); border-block: 2px solid transparent; white-space: nowrap; }
  nav button:hover { color: var(--ink); }
  nav button[aria-current='page'] { color: var(--ink); border-bottom-color: var(--ok); }
  .end { margin-left: auto; display: flex; }
  .end button { padding: 0 16px; border-left: 1px solid var(--line); color: var(--muted); white-space: nowrap; }
  .end button:hover { color: var(--ink); background: var(--panel); }
  .end span + kbd { margin-left: 1ch; }
  /* All the names fit from 900 pixels up. */
  @media (min-width: 900.02px) and (max-width: 1180px) {
    .brand { padding: 0 16px; }
    nav button { padding: 0 clamp(6px, (100vw - 780px) / 20, 14px); }
    .end span { display: none; }
    .end span + kbd { margin: 0; }
  }
  @media (max-width: 900px) {
    header { flex-wrap: wrap; }
    .brand { height: 46px; padding: 0 16px; }
    .end { height: 46px; }
    kbd { display: none; }
    nav { order: 3; width: 100%; border-top: 1px solid var(--line); height: 42px; }
  }
</style>
