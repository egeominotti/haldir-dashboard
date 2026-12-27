<script lang="ts">
  /** The last day under the map. Moving along it rebuilds the fleet as it was. */
  import { clock, plural } from '../lib/format';
  import { barsPath, isCovered } from '../lib/series';
  import { view } from '../lib/store.svelte';
  import { calm } from '../lib/theme.svelte';
  import type { Series } from '../lib/types';

  let { series, playing = $bindable() }: { series: Series | null; playing: boolean } = $props();
  const H = 40;
  const SECONDS = 24;
  const total = $derived(series ? Math.round((series.to - series.from) / series.bucket_ms) : 0);
  const rows = $derived.by(() => {
    const add = (key: 'trapped' | 'dropped' | 'seen') =>
      Array.from({ length: total }, (_, i) => Object.values(series?.nodes ?? {}).reduce((s, n) => s + (n[key][i] ?? 0), 0));
    const [seen, trapped, dropped] = [add('seen'), add('trapped'), add('dropped')];
    const stopped = seen.map((v, i) => v + (trapped[i] ?? 0));
    const all = stopped.map((v, i) => v + (dropped[i] ?? 0));
    const unknown = all.map((_, i) => (series && Object.values(series.nodes).some((n) => isCovered(n, series, i)) ? 0 : 1));
    return { seen, trapped, dropped, stopped, all, unknown };
  });
  const scale = $derived((H - 2) / Math.max(1, ...rows.all));
  const place = $derived(series && view.moment !== null ? (view.moment - series.from) / (series.to - series.from) : 1);
  const bucket = $derived(Math.min(total - 1, Math.max(0, Math.ceil(place * total) - 1)));

  function move(e: Event & { currentTarget: HTMLInputElement }) {
    if (!series) return;
    playing = false;
    const at = Number(e.currentTarget.value);
    view.moment = at >= total ? null : series.from + at * series.bucket_ms;
  }
  function toggle() {
    if (!series) return;
    if (!playing && view.moment === null) view.moment = series.from;
    playing = !playing;
  }
  $effect(() => {
    if (!playing) return;
    let frame = 0;
    let before = performance.now();
    const step = (now: number) => {
      if (!series || view.moment === null) return void (playing = false);
      // Without motion the day advances in ten steps instead of gliding.
      const wait = calm() ? 2400 : 0;
      if (now - before >= wait) {
        const next = view.moment + ((series.to - series.from) * (now - before)) / (SECONDS * 1000);
        before = now;
        if (next >= series.to) {
          view.moment = null;
          playing = false;
          return;
        }
        view.moment = next;
      }
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  });
</script>

<div class="replay">
  <button class="play" onclick={toggle} disabled={!series}>{playing ? 'Pause' : 'Replay day'}</button>
  <div class="strip">
    <svg viewBox="0 0 {total || 1} {H}" preserveAspectRatio="none" aria-hidden="true">
      <defs><pattern id="hatch-day" width="2" height="8" patternUnits="userSpaceOnUse"><path d="M0 8L2 0" stroke="var(--line2)" vector-effect="non-scaling-stroke" /></pattern></defs>
      <path d={barsPath(rows.unknown, null, H, H, 0)} fill="url(#hatch-day)" />
      <path d={barsPath(rows.seen, null, scale, H)} fill="var(--muted)" />
      <path d={barsPath(rows.trapped, rows.seen, scale, H)} fill="var(--warn)" />
      <path d={barsPath(rows.dropped, rows.stopped, scale, H)} fill="var(--crit)" />
      <path d="M0 {H - .5}H{total}" stroke="var(--line2)" vector-effect="non-scaling-stroke" />
    </svg>
    <div class="shade" style:left="{place * 100}%"></div>
    <div class="cursor" style:left="{place * 100}%"></div>
    <input type="range" min="1" max={total || 1} value={view.moment === null ? total : Math.round(place * total)} oninput={move} aria-label="Moment shown on the map"
      aria-valuetext={view.moment === null ? 'now' : `${clock(view.moment, false)}, ${plural(rows.all[bucket] ?? 0, 'threat')} in 5 minutes`} />
  </div>
  {#if view.moment === null}<span class="when">now</span>
  {:else}<button class="when" onclick={() => ((playing = false), (view.moment = null))}><b>{clock(view.moment, false)}</b> back to now</button>{/if}
</div>

<style>
  .replay { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 16px; padding: 0 24px 12px; }
  .play { color: var(--ink); border: 1px solid var(--line2); padding: 5px 11px; width: 7rem; text-align: center; flex: none; white-space: nowrap; }
  .play:hover { background: var(--panel2); }
  .strip { position: relative; flex: 1 1 8rem; min-width: 0; }
  svg { display: block; width: 100%; height: 40px; }
  .shade { position: absolute; inset: 0 0 0 auto; background: var(--bg); opacity: .72; }
  .cursor { position: absolute; top: -4px; bottom: -4px; width: 2px; margin-left: -1px; background: var(--ink); }
  input { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; cursor: ew-resize; margin: 0; }
  .strip:has(input:focus-visible) { outline: 2px solid var(--ok); outline-offset: 3px; }
  .when { flex: none; width: 10.5rem; color: var(--muted); }
  button.when:hover { color: var(--ink); }
  @media (max-width: 900px) { .replay { padding: 12px 16px; } .strip { order: 3; flex-basis: 100%; } .when { width: auto; } }
</style>
