<script lang="ts">
  /** For a false alarm: is it blocked, where, why, and the two ways out. */
  import { get } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import { list, plural, span, stamp } from '../lib/format';
  import { live } from '../lib/load.svelte';
  import { fleet } from '../lib/store.svelte';
  import type { Lookup } from '../lib/types';
  import { kindWord } from '../lib/words';
  import Mark from './Mark.svelte';

  let { id }: { id: string } = $props();
  const data = live((signal) => (void doing.done, get<Lookup>('/api/address', { q: id }, signal)), 4000);
  const places = $derived(data.value?.places ?? []);
  const now = $derived(places.map((p) => ({ ...p, bans: p.bans.filter((b) => b.expires === null || b.expires > fleet.now) })));
  const blocked = $derived(now.filter((p) => p.live && p.bans.length));
  /** An exemption wins over any block. */
  const stopped = $derived(blocked.filter((p) => !p.exempt));
  const exempt = $derived(now.filter((p) => p.live && p.exempt));
  const silent = $derived(now.filter((p) => !p.live));
  const open = $derived(now.filter((p) => p.live && !p.exempt).map((p) => p.node));
  /** Connected nodes that would let it in. */
  const free = $derived(now.filter((p) => p.live && (p.exempt || !p.bans.length)).map((p) => p.node));
  const within = $derived(now.filter((p) => p.live && !p.bans.length && p.inside));
  const mesh = $derived(fleet.nodes.some((n) => n.peers.length && [...blocked, ...within].some((p) => p.node === n.id)));
  /** Bans in a network that is itself banned. */
  const deeper = $derived(stopped.reduce((sum, p) => sum + p.inside, 0));
  const same = (target: string) => target.replace(/\/(32|128)$/, '') === data.value?.target.replace(/\/(32|128)$/, '');
</script>

<div class="sec">
  <h3>Can it get in?</h3>
  {#if data.error}<p class="bad">{data.error}</p>
  {:else if !data.value}<p class="note">Loading</p>
  {:else}
    {#if stopped.length}<p>{free.length ? 'Only in part: it is' : 'No, it is'} stopped on {list(stopped.map((p) => p.node))}{free.length ? ` and gets in on ${list(free)}` : ''}.</p>
    {:else if exempt.length && !open.length}<p>Yes, and it is never blocked.</p>
    {:else if silent.length === places.length}<p>Not known: no node says whom it blocks now.</p>
    {:else}<p>{silent.length ? 'Yes, on the nodes that say whom they block.' : 'Yes. It is not blocked on any node.'}</p>{/if}
    {#each within as p (p.node)}<p class="place"><b>{p.node}</b> does not stop the whole network, but {plural(p.inside, 'ban')} in it. <button class="word" onclick={() => doing.ask({ do: 'lift', target: id, mesh, inside: true }, [p.node])}>Unblock {p.inside === 1 ? 'it' : 'them'}</button></p>{/each}
    {#each stopped as p (p.node)}
      <div class="place">
        <b>{p.node}</b>
        {#each p.bans as b, i (i)}
          <p><Mark verdict={b.verdict} text="{b.verdict}, {b.expires === null ? 'for good' : `${span(b.expires - fleet.now)} left`}" />
            {#if b.session}<span class="note">Only one browser at this address. Others behind it get in.</span>{/if}
            {#if !same(b.target)}<span class="note">because of the network {b.target}. <button class="word" onclick={() => doing.ask({ do: 'lift', target: b.target }, [p.node])}>Unblock the network</button></span>{/if}</p>
        {/each}
        {#if p.stopped}<p class="why">Why: {kindWord(p.stopped.kind).toLowerCase()}{p.stopped.path ? `, ${p.stopped.path}` : ''}<small>{stamp(p.stopped.ts, fleet.now)}</small></p>
        {:else}<p class="why">Why: not in the events in memory. It was blocked by hand, by a mesh peer, or earlier.</p>{/if}
      </div>
    {/each}
    {#each exempt as p (p.node)}
      <p class="place"><b>{p.node}</b> never blocks it{p.exempt && !same(p.exempt) ? `, as part of ${p.exempt}` : ''}.
        {#if p.exempt && same(p.exempt)}<button class="word" onclick={() => doing.ask({ do: 'disallow', target: p.exempt! }, [p.node])}>Stop exempting</button>{/if}</p>
    {/each}
    {#if silent.length}<p class="note place">{list(silent.map((p) => p.node))} {silent.length === 1 ? 'does' : 'do'} not say whom {silent.length === 1 ? 'it blocks' : 'they block'} now, so this may be incomplete.</p>{/if}
    <div class="ways">
      {#if stopped.length}<button class="btn go" onclick={() => doing.ask({ do: 'lift', target: id, mesh }, stopped.map((p) => p.node))}>Unblock</button>{/if}
        {#if deeper}<button class="btn" onclick={() => doing.ask({ do: 'lift', target: id, mesh, inside: true }, stopped.map((p) => p.node))}>Unblock all of it</button>{/if}
      {#if open.length}<button class="btn" onclick={() => doing.ask({ do: 'allow', target: id }, open)}>Never block</button>
        <button class="btn" onclick={() => doing.ask({ do: 'ban', target: id, secs: 86_400 }, open)}>Block for a day</button>{/if}
    </div>
  {/if}
</div>

<style>
  .place { margin-top: 14px; }
  .why { margin-top: 6px; overflow-wrap: anywhere; }
  small { display: block; font-size: .75rem; color: var(--muted); }
  .ways { display: flex; flex-wrap: wrap; gap: 10px; margin-top: 18px; }
</style>
