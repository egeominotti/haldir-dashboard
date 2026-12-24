<script lang="ts">
  /** Everyone in the trap on one spiral. Time left decides the place: whoever reaches the end gets out. */
  import { box, iso, type Point } from '../lib/iso';
  import { spell } from '../lib/format';
  import { placeOn, spiral, spiralTime, track } from '../lib/spiral';
  import { fleet } from '../lib/store.svelte';
  import type { TrappedAgent } from '../lib/types';

  let { agents, chosen, hot = $bindable(), onchoose }: {
    agents: TrappedAgent[]; chosen: string | null; hot: string | null; onchoose: (actor: string) => void;
  } = $props();
  const [SIZE, LANE, UNIT] = [12, 1.5, 24];
  const way = track(spiral(SIZE, LANE));
  const line = (points: Point[]) => points.map(([x, y], i) => `${i ? 'L' : 'M'}${iso(x, y, 0, UNIT).map((n) => n.toFixed(1)).join(' ')}`).join('');
  const plate = box(-1, -1, SIZE + 2, SIZE + 2, 0.5, -0.5, UNIT);
  let width = $state(612);
  /** Keeps the text at reading size when the drawing shrinks. */
  const em = $derived(12 * Math.min(1.8, Math.max(1, 612 / Math.max(width, 1))));
  const left = (a: TrappedAgent) => Math.max(...a.places.map((p) => (p.until === null ? Infinity : p.until - fleet.now)));
  const time = $derived(spiralTime(agents.map(left)));
  const marks = $derived([1 / 3, 2 / 3].map((f) => ({ f, at: iso(...placeOn(way, f), 0, UNIT), text: spell(time * f).replace(/(\.\d)\d+/, '$1') })));
  const exit = iso(...placeOn(way, 0), 0, UNIT);
  const blocks = $derived(
    agents
      .map((a) => {
        const at = placeOn(way, left(a) / time);
        const agent = a.class === 'ai_agent';
        return { a, at, agent, shape: box(at[0] - 0.3, at[1] - 0.3, 0.6, 0.6, agent ? 0.95 : 0.4, 0, UNIT) };
      })
      .sort((p, q) => p.at[0] + p.at[1] - q.at[0] - q.at[1]),
  );
  const named = $derived(blocks.filter((b) => b.a.actor === hot || b.a.actor === chosen));
</script>

<!-- The list beside the drawing gives keyboard and screen reader access to the same attackers. -->
<svg viewBox="-306 -40 612 372" aria-hidden="true" bind:clientWidth={width} style:font-size="{em}px">
  <g class="plate"><polygon points={plate.left} /><polygon points={plate.right} /><polygon points={plate.top} /></g>
  <path d={line(way.corners)} class="way" />
  {#each marks as m (m.f)}<rect x={m.at[0] - 2} y={m.at[1] - 2} width="4" height="4" class="mark" />{/each}
  {#each blocks as b (b.a.actor)}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <g class={['block', { agent: b.agent, on: b.a.actor === chosen, hot: b.a.actor === hot }]} onclick={() => onchoose(b.a.actor)}
      onpointerenter={() => (hot = b.a.actor)} onpointerleave={() => (hot = null)}>
      <polygon points={b.shape.left} /><polygon points={b.shape.right} /><polygon points={b.shape.top} class="top" />
    </g>
  {/each}
  <text x={exit[0]} y={exit[1] - 12} text-anchor="middle">out</text>
  {#each marks as m (m.f)}<text x={m.at[0]} y={m.at[1] + em * 1.3} text-anchor="middle" class="time">{m.text}</text>{/each}
  {#each named as b (b.a.actor)}
    {const [x, y] = $derived(iso(b.at[0], b.at[1], 1.5, UNIT))}
    <text x={Math.min(230, Math.max(-230, x))} y={y - 6} text-anchor="middle" class="name">{b.a.actor}</text>
  {/each}
</svg>

<style>
  svg { width: 100%; height: 100%; display: block; }
  .plate polygon { fill: var(--panel); stroke: var(--line2); stroke-width: 1.2; stroke-linejoin: round; }
  .way { fill: none; stroke: var(--line2); stroke-width: 1.4; }
  .mark { fill: var(--dim); }
  .block { cursor: pointer; }
  .block polygon { fill: var(--bg); stroke: var(--warn); stroke-width: 1.1; stroke-linejoin: round; }
  .block .top { fill: var(--warnf); }
  .agent .top { fill: var(--warn); }
  .hot polygon, .on polygon { stroke: var(--ink); stroke-width: 1.6; }
  .on .top { fill: var(--ok); }
  text { font-family: JB, monospace; font-size: 1em; fill: var(--ink); paint-order: stroke; stroke: var(--panel); stroke-width: 6px; stroke-linejoin: round; pointer-events: none; }
  .time { fill: var(--muted); }
  .name { font-size: 1.08em; }
</style>
