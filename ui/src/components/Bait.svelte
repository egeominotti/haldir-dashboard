<script lang="ts">
  import { explain, save, text } from '../lib/api';
  import Copy from './Copy.svelte';

  let { node }: { node: string } = $props();
  const SITES = [
    ['html', 'Any page (HTML)'], ['nginx', 'nginx'], ['caddy', 'Caddy'], ['wordpress', 'WordPress'], ['laravel', 'Laravel'], ['express', 'Express, Connect or NestJS'],
    ['nextjs', 'Next.js'], ['fastapi', 'FastAPI or Starlette'], ['django', 'Django'], ['go', 'Go'], ['spring', 'Spring Boot'], ['aspnet', 'ASP.NET Core'], ['rails', 'Ruby on Rails'],
  ] as const;
  const path = $derived(`/api/nodes/${encodeURIComponent(node)}/bait`);
  let open = $state(false);
  let site = $state('html');
  const snippet = $derived(open ? text(path, { site }) : null);
  let problem = $state<string | null>(null);
  const plugin = () => save('haldir-canary-comment.php', path).then(() => (problem = null), (err) => (problem = explain(err)));
</script>

<details bind:open>
  <summary>Put bait on your site</summary>
  <p class="note">A mark no person sees. AI agents that read the page follow it, and Haldir on {node} recognises them.</p>
  <div class="line">
    <select class="field" bind:value={site} aria-label="What the site is made with">{#each SITES as [id, name] (id)}<option value={id}>{name}</option>{/each}</select>
    {#if site === 'wordpress'}<button class="btn" onclick={plugin}>Download the plugin</button><span class="note">Put it in wp-content/mu-plugins.</span>{/if}
  </div>
  {#if problem}<p class="bad">{problem}</p>{/if}
  {#if snippet}
    {#await snippet}<p class="note">Asking {node}</p>
    {:then code}<textarea class="field" readonly wrap="off" rows={Math.min(16, code.split('\n').length + 1)} aria-label="Snippet">{code}</textarea><Copy text={code} name="Copy the snippet" />
    {:catch err}<p class="bad">{explain(err)}</p>{/await}
  {/if}
</details>

<style>
  details { margin-top: 14px; }
  summary { cursor: pointer; color: var(--ink); width: fit-content; }
  details > p { margin: 8px 0; }
  .line { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  select { width: auto; background: var(--bg); }
  textarea { display: block; margin: 12px 0; }
</style>
