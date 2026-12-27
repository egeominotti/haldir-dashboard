<script lang="ts" generics="V extends string">
  /** Frame shared by the analysis charts: a title, what the data says, and other ways to see it. */
  import type { Snippet } from 'svelte';
  let { title, finding, error = null, views, shown = $bindable(), children }: {
    title: string; finding: string; error?: string | null; views: [V, string][]; shown: V; children: Snippet;
  } = $props();
</script>

<section>
  <div class="head">
    <h2>{title}</h2>
    <div class="seg" role="group" aria-label="{title}: view">
      {#each views as [id, name] (id)}<button aria-pressed={shown === id} onclick={() => (shown = id)}>{name}</button>{/each}
    </div>
  </div>
  <p class={{ bad: error }}>{error ?? finding}</p>
  {@render children()}
</section>

<style>
  section { padding: 22px 24px 26px; border-bottom: 1px solid var(--line); min-width: 0; }
  .head { display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; }
  h2 { font-size: 1.375rem; line-height: 1.2; }
  p { max-width: 88ch; margin: 6px 0 16px; }
  @media (max-width: 900px) { section { padding: 18px 16px; } }
</style>
