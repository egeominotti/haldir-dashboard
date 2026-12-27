<script lang="ts">
  /** Threats by time and node, as towers that fold down into a flat grid. */
  import { untrack } from 'svelte';
  import { cubicInOut } from 'svelte/easing';
  import { Tween } from 'svelte/motion';
  import ChartPanel from '../components/ChartPanel.svelte';
  import { get } from '../lib/api';
  import { clock, count, HOUR, list, plural, spell } from '../lib/format';
  import type { Point } from '../lib/iso';
  import { live } from '../lib/load.svelte';
  import { aligned, blind, isCovered, sum } from '../lib/series';
  import { ground, inside, outline } from '../lib/skyline';
  import { fleet, view } from '../lib/store.svelte';
  import { calm, inks } from '../lib/theme.svelte';
  import type { Series } from '../lib/types';

  const BUCKETS = { 1: 60, 6: 36, 24: 48 } as const;
  const TICKS = { 1: 10, 6: 6, 24: 6 } as const;
  // Towers need width: a phone starts from the flat grid.
  let shown = $state<'towers' | 'flat' | 'table'>(matchMedia('(max-width: 700px)').matches || fleet.nodes.length > 16 ? 'flat' : 'towers');
  let canvas = $state<HTMLCanvasElement>();
  let width = $state(0);
  let cell = $state<[number, number] | null>(null);
  let drag = $state<[number, number] | null>(null);
  let pressed: { t: number; x: number } | null = null;

  const cols = $derived(BUCKETS[view.hours]);
  const data = live((signal) => {
    const [from, to] = aligned(untrack(() => fleet.now), view.hours * HOUR, cols);
    return get<Series>('/api/series', { from, to, buckets: cols }, signal);
  });
  const series = $derived(data.value);
  /** Busiest node at the back, so it hides nobody. */
  const rows = $derived(
    Object.entries(series?.nodes ?? {})
      .map(([id, n]) => ({ id, n, total: sum(n.trapped) + sum(n.dropped) + sum(n.seen), observing: fleet.node(id)?.shadow === true }))
      .sort((a, b) => b.total - a.total || a.id.localeCompare(b.id)),
  );
  const width_ = $derived(series ? series.nodes[rows[0]?.id ?? '']?.trapped.length ?? cols : cols);
  const low = (r: number, t: number) => (rows[r]?.n.trapped[t] ?? 0) + (rows[r]?.n.seen[t] ?? 0);
  const high = (r: number, t: number) => rows[r]?.n.dropped[t] ?? 0;
  const peak = $derived.by(() => {
    let best = { v: 0, r: 0, t: 0 };
    rows.forEach((_, r) => { for (let t = 0; t < width_; t++) if (low(r, t) + high(r, t) > best.v) best = { v: low(r, t) + high(r, t), r, t }; });
    return best;
  });
  const start = (t: number) => (series ? series.from + t * series.bucket_ms : 0);
  const finding = $derived.by(() => {
    if (!series) return 'Loading';
    const total = rows.reduce((s, r) => s + r.total, 0);
    const { none, part } = blind(series, series.from, series.to);
    if (none.length === rows.length) return 'Nothing is known about this time: no node has a log that goes back to it.';
    const holes = [...none, ...part];
    if (!total) return `Nothing suspicious in what is known of the last ${spell(view.hours * HOUR)}.${holes.length ? ` Hatched cells have no data (${list(holes)}).` : ''}`;
    return `${plural(total, 'threat')} in the last ${spell(view.hours * HOUR)}. The peak was on ${rows[peak.r]?.id}: ${count(peak.v)} in ${spell(series.bucket_ms)} from ${clock(start(peak.t), false)}.`
      + (holes.length ? ` Hatched cells have no data (${list(holes)}).` : '');
  });

  const fold = new Tween(untrack(() => (shown === 'towers' ? 1 : 0)), { easing: cubicInOut });
  $effect(() => void fold.set(shown === 'towers' ? 1 : 0, { duration: calm() ? 0 : 700 }));
  const gutter = $derived(16 + 7.4 * Math.min(11, Math.max(4, ...rows.map((r) => r.id.length))));
  const g = $derived(ground(Math.max(width, 280), width_, Math.max(1, rows.length), fold.current, gutter));
  const chosen = $derived.by((): [number, number] | null => {
    if (drag) return drag[0] <= drag[1] ? drag : [drag[1], drag[0]];
    if (!view.range || !series) return null;
    return [Math.round((view.range[0] - series.from) / series.bucket_ms), Math.round((view.range[1] - series.from) / series.bucket_ms) - 1];
  });

  function shape(c: CanvasRenderingContext2D, points: Point[]) {
    c.beginPath();
    points.forEach(([x, y], i) => (i ? c.lineTo(x, y) : c.moveTo(x, y)));
    c.closePath();
  }
  function tower(c: CanvasRenderingContext2D, t: number, n: number, z0: number, z1: number, colour: string, ground_: string, strength: number, alpha: number, share = 1) {
    const [a, b, d, e] = [t + 0.1, t + 0.9, n + 0.14, n + 0.86];
    const face = (points: Point[], tint: number) => {
      shape(c, points);
      c.globalAlpha = alpha;
      c.fillStyle = ground_;
      c.fill();
      c.globalAlpha = alpha * tint;
      c.fillStyle = colour;
      c.fill();
      c.globalAlpha = alpha * (0.35 + 0.65 * strength);
      c.stroke();
    };
    c.strokeStyle = colour;
    if (z1 - z0 > 0.5) {
      face([g.at(a, e, z1), g.at(b, e, z1), g.at(b, e, z0), g.at(a, e, z0)], 0.1 + 0.16 * strength);
      face([g.at(b, d, z1), g.at(b, e, z1), g.at(b, e, z0), g.at(b, d, z0)], 0.05);
    }
    face([g.at(a, d, z1), g.at(b, d, z1), g.at(b, e, z1), g.at(a, e, z1)], 0.12 + 0.88 * strength * share);
  }
  $effect(() => {
    const c = canvas?.getContext('2d');
    if (!c || !canvas || !width || !series) return;
    const ink = inks();
    const ratio = devicePixelRatio;
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(g.height * ratio);
    c.scale(ratio, ratio);
    c.lineWidth = 1;
    c.lineJoin = 'round';
    c.font = '12px JB, monospace';
    c.textBaseline = 'middle';
    rows.forEach((row, n) => {
      shape(c, [g.at(0, n + 0.06), g.at(width_, n + 0.06), g.at(width_, n + 0.94), g.at(0, n + 0.94)]);
      c.fillStyle = view.node === row.id ? ink.panel2 : ink.panel;
      c.fill();
      c.strokeStyle = ink.line2;
      c.beginPath();
      for (let t = 0; t < width_; t++) {
        if (isCovered(row.n, series, t)) continue;
        const [p, q] = [g.at(t + 0.15, n + 0.85), g.at(t + 0.85, n + 0.15)];
        c.moveTo(...p);
        c.lineTo(...q);
      }
      c.stroke();
    });
    const every = TICKS[view.hours];
    c.fillStyle = ink.dim;
    c.textAlign = 'center';
    const apart = Math.max(1, Math.ceil(46 / Math.max(1, g.at(every, 0)[0] - g.at(0, 0)[0])));
    for (let t = width_; t >= 0; t -= every * apart) {
      const [x, y] = g.at(t, rows.length);
      c.fillRect(Math.round(x), y + 2, 1, 5);
      c.fillText(t === width_ ? 'now' : clock(start(t), false), Math.min(Math.max(x, 20), width - 20), y + 17);
    }
    const max = Math.max(1, peak.v);
    rows.forEach((row, n) => {
      for (let t = 0; t < width_; t++) {
        const [l, h] = [low(n, t), high(n, t)];
        if (!l && !h) continue;
        const alpha = chosen && (t < chosen[0] || t > chosen[1]) ? 0.22 : 1;
        const [z, top] = [(l / max) * g.tower, ((l + h) / max) * g.tower];
        const strength = Math.sqrt((l + h) / max);
        const colour = row.observing ? ink.muted : ink.warn;
        if (l) tower(c, t, n, 0, z, colour, ink.bg, strength, alpha);
        if (h) {
          if (g.tower > 1 || !l) tower(c, t, n, z, top, ink.crit, ink.bg, strength, alpha, h / (l + h)); // A small share gets a faint roof.
          // Flat cells show the dropped share as a corner mark.
          if (g.tower <= 1 && l) {
            c.globalAlpha = alpha;
            c.fillStyle = ink.crit;
            const [x, y] = g.at(t + 0.9, n + 0.14);
            const s = Math.max(3, Math.min(9, 16 * (h / (l + h))));
            c.fillRect(x - s, y, s, s);
          }
        }
        c.globalAlpha = 1;
      }
    });
    c.globalAlpha = 1;
    c.textAlign = 'left';
    rows.forEach((row, n) => {
      const [x, y] = g.at(width_, n + 0.5);
      c.fillStyle = view.node === row.id && !view.actor ? ink.ok : ink.body;
      c.fillText(row.id.length > 11 ? `${row.id.slice(0, 10)}…` : row.id, x + 12, y);
    });
    if (cell && rows[cell[1]]) {
      const [t, n] = cell;
      shape(c, outline(g, t, n, ((low(n, t) + high(n, t)) / max) * g.tower, 0.06));
      c.strokeStyle = ink.ink;
      c.lineWidth = 1.5;
      c.stroke();
    }
  });

  const clampTime = (t: number) => Math.min(width_ - 1, Math.max(0, Math.floor(t)));
  function find(x: number, y: number): [number, number] | null {
    const max = Math.max(1, peak.v);
    // The front is drawn last, so it is searched first.
    if (g.tower > 1)
      for (let n = rows.length - 1; n >= 0; n--)
        for (let t = width_ - 1; t >= 0; t--) {
          const v = low(n, t) + high(n, t);
          if (v && inside(outline(g, t, n, (v / max) * g.tower, 0.1), x, y)) return [t, n];
        }
    const [t, n] = g.under(x, y);
    return t >= 0 && t < width_ && n >= 0 && n < rows.length ? [Math.floor(t), Math.floor(n)] : null;
  }
  const at = (e: PointerEvent): Point => {
    const box = canvas!.getBoundingClientRect();
    return [e.clientX - box.left, e.clientY - box.top];
  };
  function down(e: PointerEvent) {
    const [x, y] = at(e);
    pressed = { t: clampTime(g.under(x, y)[0]), x };
    canvas?.setPointerCapture(e.pointerId);
  }
  function move(e: PointerEvent) {
    const [x, y] = at(e);
    if (pressed && Math.abs(x - pressed.x) > 5) {
      drag = [pressed.t, clampTime(g.under(x, y)[0])];
      cell = null;
    } else cell = find(x, y);
  }
  function up(e: PointerEvent) {
    const [x, y] = at(e);
    if (drag) pick(Math.min(...drag), Math.max(...drag));
    else {
      const hit = find(x, y);
      if (hit && rows[hit[1]]) view.selectNode(rows[hit[1]]!.id);
      else view.range = null;
    }
    drag = pressed = null;
  }
  function pick(a: number, b: number) {
    view.range = [start(a), start(b + 1)];
  }
  function onkeydown(e: KeyboardEvent) {
    const moves: Record<string, [number, number]> = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] };
    const step = moves[e.key];
    if (step && rows.length) {
      e.preventDefault();
      const [t, n] = cell ?? [peak.t, peak.r];
      cell = cell ? [clampTime(t + step[0]), Math.min(rows.length - 1, Math.max(0, n + step[1]))] : [t, n];
      if (e.shiftKey && step[0]) pick(Math.min(chosen?.[0] ?? t, cell[0]), Math.max(chosen?.[1] ?? t, cell[0]));
    } else if (e.key === 'Enter' && cell && rows[cell[1]]) view.selectNode(rows[cell[1]]!.id);
    else if (e.key === ' ' && cell) { e.preventDefault(); pick(cell[0], cell[0]); }
  }
  const words = $derived.by(() => {
    const row = cell && rows[cell[1]];
    if (!cell || !row || !series) return null;
    const [t] = cell;
    const time = `${clock(start(t), false)} to ${clock(start(t + 1), false)}`;
    if (!isCovered(row.n, series, t)) return { time, text: `${row.id}: no data` };
    const parts = ([['trapped', row.n.trapped[t]], ['dropped', row.n.dropped[t]], ['seen only', row.n.seen[t]]] as const).filter(([, n]) => n);
    return { time, text: `${row.id}: ${parts.map(([w, n]) => `${count(n!)} ${w}`).join(', ') || 'nothing'}` };
  });
  const tip = $derived.by(() => {
    if (!cell) return { x: 0, y: 0 };
    const [t, n] = cell;
    const [x, y] = g.at(t + 0.5, n, ((low(n, t) + high(n, t)) / Math.max(1, peak.v)) * g.tower);
    return { x: Math.min(Math.max(0, x - 110), Math.max(0, width - 300)), y: Math.max(0, y - 46) };
  });
</script>

<ChartPanel title="Skyline" {finding} error={data.error} views={[['towers', 'towers'], ['flat', 'flat'], ['table', 'table']]} bind:shown>
  {#if shown === 'table' && series}
    <div class="scroll"><table>
      <thead><tr><th>Node</th><th class="num">Trapped</th><th class="num">Dropped</th><th class="num">Seen only</th><th>Busiest {spell(series.bucket_ms)}</th></tr></thead>
      <tbody>{#each rows as r, n (r.id)}{const best = $derived(Math.max(...Array.from({ length: width_ }, (_, t) => low(n, t) + high(n, t))))}
        <tr><td>{r.id}</td><td class="num">{count(sum(r.n.trapped))}</td><td class="num">{count(sum(r.n.dropped))}</td><td class="num">{count(sum(r.n.seen))}</td>
          <td>{best ? `${count(best)} from ${clock(start(Array.from({ length: width_ }, (_, t) => low(n, t) + high(n, t)).indexOf(best)), false)}` : 'nothing'}</td></tr>{/each}</tbody>
    </table></div>
  {:else}
    <div class="stage" bind:clientWidth={width} style:height="{series ? g.height : 360}px">
      <!-- svelte-ignore a11y_no_interactive_element_to_noninteractive_role -->
      <canvas bind:this={canvas} tabindex="0" role="application" aria-label="Skyline. Arrow keys move between cells, Space narrows to one, Shift with arrows extends, Enter opens the node."
        onpointerdown={down} onpointermove={move} onpointerup={up} onpointerleave={() => !pressed && (cell = null)} onblur={() => (cell = null)} {onkeydown}></canvas>
      {#if words}<div class="tip" style:left="{tip.x}px" style:top="{tip.y}px">{words.time} <span>{words.text}</span></div>{/if}
      <div class="sr" aria-live="polite">{words ? `${words.time}, ${words.text}` : ''}</div>
    </div>
  {/if}
</ChartPanel>

<style>
  .stage { position: relative; }
  canvas { display: block; width: 100%; height: 100%; cursor: crosshair; touch-action: pan-y; }
</style>
