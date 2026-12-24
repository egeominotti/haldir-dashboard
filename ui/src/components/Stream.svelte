<script lang="ts">
  /** Live list of threats. Only the visible rows exist, whatever the length of the list. */
  import { untrack } from 'svelte';
  import { get } from '../lib/api';
  import { clock, plural, stamp } from '../lib/format';
  import { fleet, view } from '../lib/store.svelte';
  import type { ThreatEvent, Verdict } from '../lib/types';
  import { classWord, kindWord } from '../lib/words';
  import Mark from './Mark.svelte';

  let { search = false }: { search?: boolean } = $props();
  const FILTERS: [Verdict | null, string][] = [[null, 'all'], ['trapped', 'trapped'], ['dropped', 'dropped'], ['seen', 'seen only']];
  const MAX = 5000;
  let verdict = $state<Verdict | null>(null);
  let only = $state(false);
  let text = $state('');
  let rows = $state.raw<ThreatEvent[]>([]);
  let waiting = $state.raw<ThreatEvent[]>([]);
  let more = $state(false);
  let error = $state<string | null>(null);
  let loading = false;
  let list = $state<HTMLDivElement>();
  let top = $state(0);
  let height = $state(0);
  let fresh = $state.raw(new Set<number>());

  const phone = matchMedia('(max-width: 900px)');
  let tall = $state(phone.matches);
  $effect(() => {
    const change = () => (tall = phone.matches);
    phone.addEventListener('change', change);
    return () => phone.removeEventListener('change', change);
  });
  const ROW = $derived(tall ? 58 : 28);
  const node = $derived(only ? (view.node ?? fleet.nodes[0]?.id ?? null) : null);
  const first = $derived(Math.max(0, Math.floor(top / ROW) - 6));
  const visible = $derived(rows.slice(first, first + Math.ceil(height / ROW) + 12));
  const params = $derived({ verdict, node, q: text.trim() });

  const matches = (e: ThreatEvent) => {
    const q = params.q.toLowerCase();
    return e.verdict !== 'allowed' && (!verdict || e.verdict === verdict) && (!node || e.node === node)
      && (!q || [e.actor, e.kind, e.class, e.node, e.path ?? ''].some((t) => t.toLowerCase().includes(q)));
  };
  $effect(() => {
    void fleet.epoch;
    const asked = params;
    const controller = new AbortController();
    const timer = setTimeout(() => void read(asked, controller.signal), asked.q ? 160 : 0);
    return () => (clearTimeout(timer), controller.abort());
  });
  type Page = { events: ThreatEvent[]; more: boolean };
  const threats = (events: ThreatEvent[]) => events.filter((e) => e.verdict !== 'allowed');
  async function read(asked: typeof params, signal: AbortSignal) {
    try {
      const page = await get<Page>('/api/events', { ...asked, limit: 300 }, signal);
      if (signal.aborted) return;
      rows = threats(page.events);
      waiting = [];
      more = page.more;
      error = null;
      list?.scrollTo(0, 0);
    } catch (err) {
      if (!signal.aborted) error = err instanceof Error ? err.message : String(err);
    }
  }
  async function older() {
    const last = rows.at(-1);
    if (!more || loading || !last || rows.length >= MAX) return;
    loading = true;
    const asked = params;
    try {
      const page = await get<Page>('/api/events', { ...asked, before: last.id, limit: 500 });
      if (asked === params) {
        rows = rows.concat(threats(page.events));
        more = page.more;
      }
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    }
    loading = false;
  }
  $effect(() => fleet.onEvents((events) => untrack(() => {
    const known = new Set(rows.slice(0, 600).map((e) => e.id));
    const news = events.filter((e) => matches(e) && !known.has(e.id)).reverse();
    if (!news.length) return;
    if (top > 6) waiting = news.concat(waiting).slice(0, MAX);
    else add(news);
  })));
  function add(news: ThreatEvent[]) {
    fresh = new Set(news.map((e) => e.id));
    if (rows.length + news.length > MAX) more = true;
    rows = news.concat(rows).slice(0, MAX);
  }
  function flush() {
    if (waiting.length) add(waiting);
    waiting = [];
  }
  function onscroll() {
    if (!list) return;
    top = list.scrollTop;
    if (top <= 6) flush();
    if (list.scrollHeight - top - list.clientHeight < 600) void older();
  }
  function onkeydown(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey || view.palette || (e.target as HTMLElement).matches('input, select, textarea')) return;
    if (e.key !== 'j' && e.key !== 'k') return;
    const now = rows.findIndex((r) => r.id === view.event);
    const next = Math.max(0, Math.min(rows.length - 1, now + (e.key === 'j' ? 1 : -1)));
    const event = rows[next];
    if (!event || !list) return;
    view.selectActor(event.actor, event);
    const y = next * ROW;
    if (y < list.scrollTop) list.scrollTop = y;
    else if (y + ROW > list.scrollTop + list.clientHeight) list.scrollTop = y + ROW - list.clientHeight;
  }
</script>

<svelte:window {onkeydown} />
<section class={['stream', { tall }]}>
  <div class="bar">
    <h2>Threats</h2>
    {#each FILTERS as [id, name] (name)}<button aria-pressed={verdict === id} onclick={() => (verdict = id)}>{name}</button>{/each}
    {#if fleet.nodes.length > 1}<button aria-pressed={only} onclick={() => (only = !only)}>only {node ?? view.node ?? fleet.nodes[0]?.id}</button>{/if}
    {#if search}<input bind:value={text} placeholder="Address, path or attack" aria-label="Search threats" spellcheck="false" autocomplete="off" />{/if}
    {#if waiting.length}<button class="new" onclick={() => list?.scrollTo(0, 0)}>{plural(waiting.length, 'new event')}</button>{/if}
    <span class={['end', { bad: error || !fleet.connected }]}>{error ?? (fleet.connected ? 'live' : 'reconnecting')}</span>
  </div>
  <div class="rows" bind:this={list} bind:clientHeight={height} {onscroll}>
    {#if rows.length}
      <div class="all" style:height="{rows.length * ROW}px">
        {#each visible as e, i (e.id)}
          <button class={['row', { fresh: fresh.has(e.id) }]} style:top="{(first + i) * ROW}px" style:height="{ROW}px" aria-pressed={view.event === e.id} onclick={() => view.selectActor(e.actor, e)}>
            <span class="t" title={stamp(e.ts, fleet.now)}>{fleet.now - e.ts > 86_400_000 ? stamp(e.ts, fleet.now) : clock(e.ts)}</span><span class="n">{e.node}</span><Mark verdict={e.verdict} />
            <span class="a">{e.actor}</span><span class="r">{kindWord(e.kind)}</span><span class="p">{e.path ?? classWord(e.class)}</span>
          </button>
        {/each}
      </div>
    {:else}<p class="note none">{fleet.nodes.length ? 'No threats match.' : 'No nodes yet.'}</p>{/if}
  </div>
</section>

<style>
  .stream { flex: 1 1 0; min-height: 0; display: flex; flex-direction: column; border-top: 1px solid var(--line); }
  .bar { display: flex; align-items: center; border-bottom: 1px solid var(--line); height: 38px; flex: none; }
  h2 { padding: 0 24px; font-size: 16.5px; }
  .bar button { height: 100%; padding: 0 12px; color: var(--muted); white-space: nowrap; }
  .bar button:hover { color: var(--ink); }
  .bar button[aria-pressed='true'] { color: var(--ink); background: var(--panel2); }
  .bar input { height: 100%; flex: 1; min-width: 120px; padding: 0 14px; border-left: 1px solid var(--line); color: var(--ink); }
  .bar input::placeholder { color: var(--dim); }
  .bar .new { color: var(--ink); border-left: 1px solid var(--line); }
  .end { margin-left: auto; padding: 0 24px; white-space: nowrap; }
  .end:not(.bad) { color: var(--muted); }
  .rows { overflow: auto; flex: 1; min-height: 0; overflow-anchor: none; }
  .all { position: relative; }
  .row { position: absolute; left: 0; right: 0; width: 100%; display: grid; grid-template-columns: 76px 92px 112px 158px minmax(120px, 1fr) minmax(90px, .7fr); gap: 0 12px; padding: 0 24px; align-items: center; }
  .row > :global(*) { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row:hover { background: var(--panel); }
  .row[aria-pressed='true'] { background: var(--sel); box-shadow: inset 2px 0 var(--ok); }
  .t, .p { color: var(--dim); }
  .a { color: var(--ink); }
  .none { padding: 18px 24px; }
  .fresh { animation: arrive 900ms ease-out; }
  @keyframes arrive { from { background: var(--panel2); } }
  @media (prefers-reduced-motion: reduce) { .fresh { animation: none; } }
  @media (max-width: 1180px) { .row { grid-template-columns: 70px 78px 104px 134px minmax(0, 1fr); } .p { display: none; } }
  .tall .bar { overflow-x: auto; scrollbar-width: none; }
  .tall h2 { padding: 0 16px; }
  .tall .end { display: none; }
  .tall .row { grid-template-columns: 100px minmax(0, 1fr) auto; padding: 8px 16px; gap: 2px 10px; }
  .tall .row > :global(.mark) { order: 0; }
  .tall .a { order: 1; }
  .tall .t { order: 2; }
  .tall .r { order: 3; grid-column: 1 / -1; color: var(--muted); }
  .tall .n { display: none; }
</style>
