<script lang="ts">
  /** One attacker's way through the deception, step by step, with its real rhythm. */
  import Mark from '../components/Mark.svelte';
  import { clock, pause, plural } from '../lib/format';
  import { gapPosition } from '../lib/gaps';
  import { walk, type Decoys } from '../lib/story';
  import { view } from '../lib/store.svelte';
  import type { Layer, ThreatEvent } from '../lib/types';
  import { kindWord, LAYER_WORDS } from '../lib/words';

  let { events, decoys }: { events: ThreatEvent[]; decoys: Decoys | null } = $props();
  const ROW = 34;
  let width = $state(0);
  let playing = $state(false);
  /** Steps shown while playing; `null` shows them all. */
  let upto = $state<number | null>(null);
  let hot = $state<number | null>(null);

  const names = $derived(width < 560 ? 92 : 118);
  const path = $derived(walk(events, Math.max(60, width - names - 24)));
  /** Lanes in the order they were first touched. */
  const lanes = $derived([...new Set(path.map((p) => p.event.layer))]);
  const y = (layer: Layer) => 18 + lanes.indexOf(layer) * ROW;
  const drawn = $derived(upto === null ? path : path.slice(0, upto + 1));
  const line = $derived(drawn.map((p, i) => {
    const before = drawn[i - 1];
    const [x, at] = [names + p.x, y(p.event.layer)];
    return before && before.event.layer !== p.event.layer ? `H${(names + before.x + x) / 2}V${at}H${x}` : `${i ? 'L' : 'M'}${x} ${at}`;
  }).join(''));
  const picked = $derived(path.findIndex((p) => p.event.id === view.event));
  const current = $derived(path[hot ?? upto ?? (picked >= 0 ? picked : path.length - 1)]);
  const COLOUR = { allowed: 'var(--ok)', seen: 'var(--ink)', trapped: 'var(--warn)', dropped: 'var(--crit)' };

  $effect(() => {
    if (!playing) return;
    const next = path[(upto ?? -1) + 1];
    if (!next) {
      playing = false;
      upto = null;
      return;
    }
    // Pauses keep their proportions but are shortened, so a day fits in seconds.
    const timer = setTimeout(() => (upto = (upto ?? -1) + 1), upto === null ? 0 : 45 + 900 * gapPosition(next.pause) ** 1.6);
    return () => clearTimeout(timer);
  });
  function toggle() {
    if (!playing && upto === null) upto = -1;
    playing = !playing;
  }
  function point(e: PointerEvent) {
    const x = e.clientX - (e.currentTarget as SVGElement).getBoundingClientRect().left - names;
    let best = 0;
    drawn.forEach((p, i) => { if (Math.abs(p.x - x) < Math.abs((drawn[best]?.x ?? 0) - x)) best = i; });
    hot = drawn.length ? best : null;
  }
  function onkeydown(e: KeyboardEvent) {
    const step = e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowRight' ? 1 : 0;
    if (!step || !path.length) return;
    e.preventDefault();
    playing = false;
    upto = null;
    hot = Math.min(path.length - 1, Math.max(0, (hot ?? (picked >= 0 ? picked : path.length - 1)) + step));
  }
</script>

<div class="now">
  <button class="btn" onclick={toggle} disabled={path.length < 2}>{playing ? 'Pause' : 'Play steps'}</button>
  {#if current}
    <p aria-live={playing ? 'off' : 'polite'}>
      <Mark verdict={current.event.verdict} word={false} /> <b>{kindWord(current.event.kind)}</b> {decoys?.of(current.event) ?? current.event.path ?? ''}
      <span class="note">{clock(current.event.ts)} on {current.event.node}{current.pause ? `, after ${pause(current.pause)}` : ''}</span>
    </p>
  {/if}
</div>
<div bind:clientWidth={width}>
  {#if width && path.length}
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <svg {width} height={lanes.length * ROW + 6} role="application" tabindex="0" aria-label="{plural(path.length, 'step')}. Left and right arrows move between them."
      onpointermove={point} onpointerleave={() => (hot = null)} onblur={() => (hot = null)} {onkeydown}>
      {#each lanes as l (l)}<text x="0" y={y(l)} dominant-baseline="central">{LAYER_WORDS[l]}</text><path d="M{names - 8} {y(l)}H{width}" class="lane" />{/each}
      <path d={line} class="line" />
      {#each path as p, i (p.event.id)}
        <rect x={names + p.x - 3.5} y={y(p.event.layer) - 3.5} width="7" height="7" fill={p.event.verdict === 'seen' ? 'var(--bg)' : COLOUR[p.event.verdict]}
          stroke={COLOUR[p.event.verdict]} class={{ later: i >= drawn.length }} />
      {/each}
      {#if current && (upto === null || upto >= 0)}<rect x={names + current.x - 7} y={y(current.event.layer) - 7} width="14" height="14" class="ring" />{/if}
    </svg>
  {/if}
</div>

<style>
  .now { display: flex; align-items: center; gap: 8px 18px; margin: 14px 0 12px; min-height: 36px; }
  .btn { flex: none; width: 112px; text-align: center; }
  p { min-width: 0; overflow-wrap: anywhere; }
  .note { margin-left: 8px; }
  svg { display: block; }
  text { font: 12px JB, monospace; fill: var(--muted); }
  .lane { stroke: var(--line); }
  .line { fill: none; stroke: var(--muted); stroke-width: 1.2; }
  .later { opacity: .16; }
  .ring { fill: none; stroke: var(--ink); stroke-width: 1.4; }
</style>
