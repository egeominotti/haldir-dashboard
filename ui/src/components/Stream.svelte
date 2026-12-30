<script lang="ts">
  /** Live list of threats. Only the visible rows exist, whatever the length of the list. */
  import { tick, untrack } from 'svelte';
  import { explain, get, save } from '../lib/api';
  import { clock, count, few, plural, stamp } from '../lib/format';
  import { isAfter, merge, within } from '../lib/events';
  import { fleet, view } from '../lib/store.svelte';
  import type { ThreatEvent, Verdict } from '../lib/types';
  import { classWord, kindWord, named } from '../lib/words';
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
  let reading = $state(true);
  /** History was read again while the reader was further down. */
  let stale = $state(false);
  let loading = false;
  let list = $state<HTMLDivElement>();
  let top = $state(0);
  let height = $state(0);
  let fresh = $state.raw(new Set<number>());

  const phone = matchMedia('(max-width: 900px)');
  let small = $state(phone.matches);
  let width = $state(0);
  $effect(() => {
    const change = () => (small = phone.matches);
    phone.addEventListener('change', change);
    return () => phone.removeEventListener('change', change);
  });
  // Rows grow with the text size chosen in the browser.
  const unit = parseFloat(getComputedStyle(document.documentElement).fontSize) / 16 || 1;
  // Next to the panel the list can be narrow in a wide window.
  const tall = $derived(small || (width > 0 && width < 720 * unit));
  const tiny = $derived(width > 0 && width < 288 * unit);
  const ROW = $derived(Math.round((tiny ? 80 : tall ? 58 : 28) * unit));
  const node = $derived(only ? (view.node ?? fleet.nodes[0]?.id ?? null) : null);
  const first = $derived(Math.max(0, Math.floor(top / ROW) - 6));
  const visible = $derived(rows.slice(first, first + Math.ceil(height / ROW) + 12));
  const params = $derived({ verdict, node, q: text.trim(), named: named(text).join(',') });
  /** The only row that Tab stops at; arrows move from there. */
  const stop = $derived(rows.some((r) => r.id === view.event) ? view.event : rows[0]?.id);

  /** Nodes whose new threats would not be here. */
  const silent = $derived(fleet.silent.filter((n) => !node || n.id === node).map((n) => n.id));
  const matches = (e: ThreatEvent) => {
    const q = params.q.toLowerCase();
    return e.verdict !== 'allowed' && (!verdict || e.verdict === verdict) && (!node || e.node === node)
      && (!q || [e.actor, e.kind, e.class, e.node, e.path ?? '', e.clue ?? ''].some((t) => t.toLowerCase().includes(q)) || [e.kind, e.class].some((t) => params.named.split(',').includes(t)));
  };
  let [shown, process] = untrack(() => [fleet.epoch, fleet.process]);
  $effect(() => {
    if (fleet.epoch === shown) return;
    shown = fleet.epoch;
    if (process !== fleet.process) {
      // The numbers of these rows belong to other threats by now.
      process = fleet.process;
      rows = waiting = [];
    }
    // Nobody is thrown back to the top because a node returned.
    if (untrack(() => top > 6 && rows.length > 0)) stale = true;
    else again();
  });
  let turn = $state(0);
  const again = () => (turn += 1);
  $effect(() => {
    void turn;
    const asked = params;
    reading = true;
    const controller = new AbortController();
    const timer = setTimeout(() => void read(asked, controller.signal), asked.q ? 160 : 0);
    return () => (clearTimeout(timer), controller.abort());
  });
  type Page = { events: ThreatEvent[]; more: boolean };
  const threats = (events: ThreatEvent[]) => events.filter((e) => e.verdict !== 'allowed');
  /** Threats that arrive while a page is on its way, which may be older than they are. */
  const heard = new Set<ThreatEvent[]>();
  async function page(params: Parameters<typeof get>[1], signal?: AbortSignal) {
    const news: ThreatEvent[] = [];
    heard.add(news);
    try {
      const page = await get<Page>('/api/events', params, signal);
      return { found: threats(page.events), more: page.more, news };
    } finally {
      heard.delete(news);
    }
  }
  async function read(asked: typeof params, signal: AbortSignal) {
    try {
      const { found, news, ...rest } = await page({ ...asked, limit: 300 }, signal);
      if (signal.aborted) return;
      rows = merge(found, within(found, news, rest.more));
      waiting = [];
      stale = false;
      more = rest.more;
      error = null;
      list?.scrollTo(0, 0);
    } catch (err) {
      if (!signal.aborted) error = explain(err);
    }
    if (!signal.aborted) reading = false;
  }
  async function older() {
    const last = rows.at(-1);
    if (!more || loading || !last || rows.length >= MAX) return;
    loading = true;
    const asked = params;
    try {
      const { found, news, ...rest } = await page({ ...asked, before: last.id, limit: 500 });
      error = null;
      if (asked === params && rows.at(-1)?.id === last.id) {
        const all = rows.concat(found);
        rows = merge(all, within(all, news.filter((e) => isAfter(e, last)), rest.more));
        more = rest.more;
      }
    } catch (err) {
      error = explain(err);
    }
    loading = false;
  }
  $effect(() => fleet.onEvents((events) => untrack(() => {
    const known = new Set(rows.map((e) => e.id));
    const [again, news] = [events.filter((e) => known.has(e.id)), events.filter((e) => matches(e) && !known.has(e.id))];
    if (again.length) rows = merge(rows, again);
    for (const list of heard) list.push(...news);
    const here = within(rows, news, more);
    if (!here.length) return;
    if (top > 6) waiting = merge(waiting, here).slice(0, MAX);
    else add(here);
  })));
  function add(news: ThreatEvent[]) {
    fresh = new Set(news.map((e) => e.id));
    if (rows.length + news.length > MAX) more = true;
    rows = merge(rows, news).slice(0, MAX);
  }
  const keep = (format: 'csv' | 'json') => save(`haldir-threats.${format}`, '/api/events/export', { ...params, format }).then(() => (error = null), (err) => (error = explain(err)));
  function flush() {
    if (waiting.length) add(waiting.toReversed());
    waiting = [];
  }
  function onscroll() {
    if (!list) return;
    top = list.scrollTop;
    if (top <= 6) stale ? again() : flush();
    if (list.scrollHeight - top - list.clientHeight < 600) void older();
  }
  function onkeydown(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey || view.palette || (e.target as HTMLElement).matches('input, select, textarea')) return;
    const inside = list?.contains(e.target as Node) ?? false;
    const by = e.key === 'j' || (inside && e.key === 'ArrowDown') ? 1 : e.key === 'k' || (inside && e.key === 'ArrowUp') ? -1 : 0;
    if (!by) return;
    e.preventDefault();
    const now = rows.findIndex((r) => r.id === view.event);
    const next = Math.max(0, Math.min(rows.length - 1, now + by));
    const event = rows[next];
    if (!event || !list) return;
    view.selectActor(event.actor, event);
    const y = next * ROW;
    if (y < list.scrollTop) list.scrollTop = y;
    else if (y + ROW > list.scrollTop + list.clientHeight) list.scrollTop = y + ROW - list.clientHeight;
    if (inside) void tick().then(() => list?.querySelector<HTMLElement>('[tabindex="0"]')?.focus({ preventScroll: true }));
  }
</script>

<svelte:window {onkeydown} />
<section class={['stream', { tall, small, tiny }]} bind:clientWidth={width}>
  <div class="bar">
    <svelte:element this={search ? 'h1' : 'h2'} class="title">Threats</svelte:element>
    {#each FILTERS as [id, name] (name)}<button aria-pressed={verdict === id} onclick={() => (verdict = id)}>{name}</button>{/each}
    {#if fleet.nodes.length > 1}<button aria-pressed={only} onclick={() => (only = !only)}>only {node ?? view.node ?? fleet.nodes[0]?.id}</button>{/if}
    {#if search}<input bind:value={text} placeholder="Address, path or attack" aria-label="Search threats" spellcheck="false" autocomplete="off" />{/if}
    {#if stale || waiting.length}<button class="new" onclick={() => list?.scrollTo(0, 0)}>{stale ? 'the list changed, show it' : plural(waiting.length, 'new event')}</button>{/if}
    {#if search && rows.length}<span class="keep">Save as <button onclick={() => keep('csv')}>CSV</button><button onclick={() => keep('json')}>JSON</button></span>{/if}
    <span class={['end', { bad: error || !fleet.connected || silent.length }]}>{error ?? (!fleet.connected ? 'reconnecting' : silent.length ? `without ${few(silent)}` : 'live')}</span>
  </div>
  {#if small && (error || silent.length)}<p class="bad say" role="status">{error ?? `${few(silent)} ${silent.length === 1 ? 'is' : 'are'} not answering, so new threats there are missing.`}</p>{/if}
  <div class="rows" bind:this={list} bind:clientHeight={height} {onscroll}>
    {#if rows.length}
      <div class="all" style:height="{rows.length * ROW}px">
        {#each visible as e, i (e.id)}
          <button class={['row', { fresh: fresh.has(e.id) }]} tabindex={e.id === stop ? 0 : -1} style:top="{(first + i) * ROW}px" style:height="{ROW}px" aria-pressed={view.event === e.id} onclick={() => view.selectActor(e.actor, e)}>
            <span class="t" title={stamp(e.ts, fleet.now)}>{fleet.now - e.ts > 86_400_000 ? stamp(e.ts, fleet.now) : clock(e.ts)}</span><span class="n">{e.node}</span><Mark verdict={e.verdict} />
            <span class="a">{e.actor}</span><span class="r" data-node={e.node}>{kindWord(e.kind)}{#if e.count > 1}<em title="{count(e.count)} requests"> {count(e.count)} times</em>{/if}</span><span class="p">{e.path ?? (e.class === 'unknown' ? '' : `by ${classWord(e.class)}`)}</span>
          </button>
        {/each}
      </div>
      {#if more && rows.length >= MAX}<p class="note none">The list ends here. Older threats show up when you search or filter.</p>{/if}
    {:else}<p class="note none">{!fleet.nodes.length ? 'No nodes yet.' : reading ? 'Loading' : error ? 'Not known.' : 'No threats match.'}</p>{/if}
  </div>
</section>

<style>
  .stream { container-type: inline-size; flex: 1 1 0; min-height: 0; display: flex; flex-direction: column; border-top: 1px solid var(--line); }
  .bar { --high: 2.375rem; display: flex; flex-wrap: wrap; align-items: center; border-bottom: 1px solid var(--line); min-height: var(--high); flex: none; }
  .title { padding: 0 24px; font-size: 1.03125rem; }
  .say { padding: 8px 16px; border-bottom: 1px solid var(--line); }
  .keep { white-space: nowrap; color: var(--dim); padding-left: 14px; border-left: 1px solid var(--line); height: var(--high); display: flex; align-items: center; }
  .keep button { padding: 0 8px; }
  em { font-style: normal; color: var(--muted); }
  .bar button { height: var(--high); padding: 0 12px; color: var(--muted); white-space: nowrap; }
  .bar button:hover { color: var(--ink); }
  .bar button[aria-pressed='true'] { color: var(--ink); background: var(--panel2); }
  .bar input { height: var(--high); flex: 1; min-width: 120px; padding: 0 14px; border-left: 1px solid var(--line); color: var(--ink); }
  .bar input::placeholder { color: var(--dim); }
  .bar .new { color: var(--ink); border-left: 1px solid var(--line); }
  .end { margin-left: auto; padding: 0 24px; white-space: nowrap; }
  .end:not(.bad) { color: var(--muted); }
  .end.bad { white-space: normal; }
  .rows { overflow: auto; flex: 1; min-height: 0; overflow-anchor: none; }
  .all { position: relative; }
  .row { position: absolute; left: 0; right: 0; width: 100%; display: grid; grid-template-columns: 4.75rem 5.75rem 7rem 9.875rem minmax(15rem, 1fr) minmax(5.625rem, .7fr); gap: 0 12px; padding: 0 24px; align-items: center; }
  .row > :global(*) { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row:hover { background: var(--panel); }
  .row[aria-pressed='true'] { background: var(--sel); box-shadow: inset 2px 0 var(--ok); }
  .t, .p { color: var(--dim); }
  .a { color: var(--ink); }
  .none { padding: 18px 24px; }
  .fresh { animation: arrive 900ms ease-out; }
  @keyframes arrive { from { background: var(--panel2); } }
  @media (prefers-reduced-motion: reduce) { .fresh { animation: none; } }
  @container (max-width: 56rem) { .row { grid-template-columns: 4.375rem 4.875rem 6.5rem 8.375rem minmax(0, 1fr); } .p { display: none; } }
  .small .bar { flex-wrap: nowrap; overflow-x: auto; scrollbar-width: none; }
  .small .title { padding: 0 16px; }
  .small .bar input { min-width: 12.5rem; }
  .small .end { display: none; }
  .tall .row { grid-template-columns: 6.25rem minmax(0, 1fr) auto; padding: 8px 16px; gap: 2px 10px; }
  .tall .row > :global(.mark) { order: 0; }
  .tall .a { order: 1; }
  .tall .t { order: 2; }
  .tall .r { order: 3; grid-column: 1 / -1; color: var(--muted); }
  .tall .n { display: none; }
  .tall .r::after { content: ' on ' attr(data-node); color: var(--dim); }
  /* Large text on a phone: the address has a line of its own, and the node comes first. */
  .tiny .row { grid-template-columns: minmax(0, 1fr) auto; }
  .tiny .t { order: 0; }
  .tiny .a { grid-column: 1 / -1; }
  .tiny .r::after { content: none; }
  .tiny .r::before { content: attr(data-node) ' '; color: var(--ink); }
</style>
