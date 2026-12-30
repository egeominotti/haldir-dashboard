<script lang="ts">
  /** Lets the kernel watch the programs of a site, through Tetragon. */
  import { explain, get, save, text } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { fleet } from '../lib/store.svelte';
  import type { Kernel } from '../lib/types';
  import Copy from './Copy.svelte';

  let { node }: { node: string } = $props();
  const at = $derived(`/api/nodes/${encodeURIComponent(node)}/kernel`);
  const link = $derived(fleet.node(node)?.link);
  // Again after an action, and when the node or the dashboard is back.
  const now = $derived((void [doing.done, link, fleet.epoch], get<Kernel>(at)));
  let open = $state(false);
  let enforce = $state(false);
  const params = $derived({ enforce: String(enforce) });
  const policy = $derived(open ? text(`${at}-policy`, params) : null);
  let problem = $state<string | null>(null);
  const keep = () => save(`${node}-haldir-policy.yaml`, `${at}-policy`, params).then(() => (problem = null), (err) => (problem = explain(err)));
  const tetragon = (install: boolean) => doing.ask({ do: 'tetragon', install }, [node]);
  const ask = (watch: 'report' | 'stop' | 'off') => doing.ask({ do: 'kernel', watch }, [node]);
</script>

<section>
  <h3>Let the kernel watch</h3>
  <p class="note">Haldir sees what visitors ask for. The kernel sees what happens inside the server: a web program that starts a shell, reads passwords or tries to become root.</p>
  {#await now}<p class="note">Asking {node}</p>
  {:then { mode, file, stuck, problem, deaf, install, remove }}
    <p>{stuck ? 'Tetragon does not run, but what it loaded before still works, and can end programs.' : mode === 'stop' ? 'It ends such a program at once.' : mode === 'report' ? 'It reports such a program, and stops nothing.' : !file ? 'It does not watch now.' : problem ? 'A policy was loaded from here. Whether it works now is not known.' : 'The policy is there, but it was switched off on the node.'}</p>
    {#if deaf}<p class="bad">{deaf}</p>{/if}
    {#if problem}<p class="note">{problem}</p>{/if}
    {#if !problem || file || stuck || install || remove}<div class="line">
      {#if !problem}
        <button class="btn" onclick={() => ask('report')}>{mode === 'report' ? 'Load it again' : 'Only report'}</button>
        <button class="btn" onclick={() => ask('stop')}>{mode === 'stop' ? 'Load it again' : 'Also stop it'}</button>
      {/if}
      {#if file || stuck}<button class="btn" onclick={() => ask('off')}>Take it away</button>{/if}
      {#if install}<button class="btn" onclick={() => tetragon(true)}>Install Tetragon</button>{/if}
      {#if remove}<button class="btn" onclick={() => tetragon(false)}>Take Tetragon away</button>{/if}
    </div>{/if}
  {:catch err}<p class="bad">{explain(err)}</p>{/await}
  <details bind:open>
    <summary>See the policy</summary>
    <div class="line">
      <div class="seg" role="group" aria-label="What the policy does"><button aria-pressed={!enforce} onclick={() => (enforce = false)}>only report</button><button aria-pressed={enforce} onclick={() => (enforce = true)}>also stop it</button></div>
      <button class="btn" onclick={keep}>Download</button>
    </div>
    {#if problem}<p class="bad">{problem}</p>{/if}
    {#if policy}
      {#await policy}<p class="note">Asking {node}</p>
      {:then yaml}<textarea class="field" readonly wrap="off" rows="14" aria-label="Policy">{yaml}</textarea><Copy text={yaml} name="Copy the policy" />
      {:catch err}<p class="bad">{explain(err)}</p>{/await}
    {/if}
  </details>
</section>

<style>
  section { padding: 14px; border-bottom: 1px solid var(--line); }
  details { margin-top: 14px; }
  summary { cursor: pointer; color: var(--ink); width: fit-content; }
  p { margin: 8px 0; max-width: 74ch; }
  .line { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin: 10px 0; }
  textarea { display: block; margin: 12px 0; }
</style>
