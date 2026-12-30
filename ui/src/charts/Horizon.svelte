<script lang="ts">
  /** When bans lift, hour by hour. */
  import { clock, HOUR, plural } from '../lib/format';
  import { readable } from '../lib/series';
  import { fleet } from '../lib/store.svelte';
  import type { Ban } from '../lib/types';

  let { bans, hour = $bindable() }: { bans: Ban[]; hour: number | null } = $props();
  const HOURS = 24;
  const minute = $derived(Math.floor(fleet.now / 60_000) * 60_000);
  /** 0 to 23: that hour from now. 24: later. 25: permanent. */
  const slots = $derived.by(() => {
    const out = Array.from({ length: HOURS + 2 }, () => ({ trapped: 0, dropped: 0, seen: 0 }));
    for (const b of bans) out[slotOf(b, minute)]![b.verdict] += 1;
    return out;
  });
  const totals = $derived(slots.map((s) => s.trapped + s.dropped + s.seen));
  const peak = $derived(Math.max(1, ...totals));
  let width = $state(0);
  /** The last two are wide enough for any number. */
  const labels = $derived([...readable(totals.slice(0, HOURS), width / (HOURS + 5)), true, true]);
  const name = (i: number) => (i === HOURS ? 'later' : i > HOURS ? 'permanent' : `${clock(minute + i * HOUR, false)} to ${clock(minute + (i + 1) * HOUR, false)}`);
</script>

<script module lang="ts">
  export function slotOf(b: Ban, now: number): number {
    if (b.expires === null) return 25;
    const minute = Math.floor(now / 60_000) * 60_000;
    return Math.min(24, Math.max(0, Math.floor((b.expires - minute) / 3_600_000)));
  }
</script>

<div class="horizon" role="group" aria-label="Bans by the hour they lift" bind:clientWidth={width}>
  {#each slots as s, i (i)}
    {const all = $derived(totals[i] ?? 0)}
    <button class={{ apart: i >= HOURS }} aria-pressed={hour === i} disabled={!all && hour !== i} onclick={() => (hour = hour === i ? null : i)}
      aria-label="{name(i)}: {plural(all, 'ban')}" title="{name(i)}: {s.trapped} trapped, {s.dropped} dropped{s.seen ? `, ${s.seen} only ordered` : ''}">
      <span class="bars">
        {#if all && labels[i]}<em>{all}</em>{/if}
        {#if s.dropped}<i class="dropped" style:height="{Math.max(3, (s.dropped / peak) * 72)}px"></i>{/if}
        {#if s.seen}<i class="seen" style:height="{Math.max(3, (s.seen / peak) * 72)}px"></i>{/if}
        {#if s.trapped}<i class="trapped" style:height="{Math.max(3, (s.trapped / peak) * 72)}px"></i>{/if}
      </span>
      <small>{i === 0 ? '<1h' : i === HOURS ? 'later' : i > HOURS ? 'never' : i % 6 === 0 ? `${i}h` : ''}</small>
    </button>
  {/each}
</div>

<style>
  .horizon { display: flex; gap: clamp(1px, .4vw, 3px); overflow: hidden; margin-bottom: 24px; max-width: 1000px; }
  button { flex: 1 1 0; min-width: 0; }
  button[disabled] { cursor: default; }
  .apart { flex-grow: 1.7; min-width: 2.5rem; margin-left: 8px; }
  .bars { display: flex; flex-direction: column; justify-content: flex-end; gap: 2px; height: 98px; border-bottom: 1px solid var(--line2); }
  em { font-style: normal; text-align: center; color: var(--muted); font-size: .75rem; }
  i { display: block; }
  .trapped { background: var(--warn); }
  .dropped { background: var(--crit); }
  .seen { border: 1px dashed var(--ink); }
  button:first-child small { justify-content: flex-start; }
  button:not([disabled]):hover .bars, button[aria-pressed='true'] .bars { background: var(--panel2); }
  button[aria-pressed='true'] small { color: var(--ink); }
  @media (max-width: 560px) { .apart { margin-left: 3px; } }
  small { display: flex; justify-content: center; color: var(--dim); font-size: .75rem; height: 20px; white-space: nowrap; }
</style>
