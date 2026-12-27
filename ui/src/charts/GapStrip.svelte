<script lang="ts">
  /** Every pause between an attacker's events, on a logarithmic axis. */
  import { AI_PAUSE_MIN, GAP_TICKS, gapPosition, SCANNER_MAX } from '../lib/gaps';
  import { inks } from '../lib/theme.svelte';
  import type { Verdict } from '../lib/types';

  let { gaps, median, height = 26, axis = false }: { gaps: [number, Verdict][]; median: number | null; height?: number; axis?: boolean } = $props();
  let canvas: HTMLCanvasElement;
  let width = $state(0);
  const PAD = 6;
  const x = (ms: number) => PAD + gapPosition(ms) * (width - 2 * PAD);

  $effect(() => {
    const c = canvas.getContext('2d');
    if (!c || !width) return;
    const ink = inks();
    const ratio = devicePixelRatio;
    canvas.width = Math.round(width * ratio);
    canvas.height = height * ratio;
    c.scale(ratio, ratio);
    c.fillStyle = ink.line;
    for (const [ms] of GAP_TICKS) c.fillRect(Math.round(x(ms)), 0, 1, height);
    c.fillStyle = ink.muted;
    for (const ms of [SCANNER_MAX, AI_PAUSE_MIN]) for (let y = 0; y < height; y += 6) c.fillRect(Math.round(x(ms)), y, 1, 3);
    // Crowded pauses add up to a solid colour, single ones stay visible.
    c.globalAlpha = gaps.length > 60 ? 0.4 : 0.75;
    const colour: Record<Verdict, string> = { allowed: ink.ok, seen: ink.body, trapped: ink.warn, dropped: ink.crit };
    for (const [ms, verdict] of gaps) {
      c.fillStyle = colour[verdict];
      const tall = verdict === 'dropped' ? height - 6 : height - 12;
      c.fillRect(x(ms) - 1, (height - tall) / 2, 2, tall);
    }
    c.globalAlpha = 1;
    if (median !== null) {
      c.fillStyle = ink.ink;
      const at = x(median);
      c.beginPath();
      c.moveTo(at - 4, height);
      c.lineTo(at, height - 5);
      c.lineTo(at + 4, height);
      c.fill();
    }
  });
</script>

<div class="strip" bind:clientWidth={width} style:height="{height}px"><canvas bind:this={canvas} aria-hidden="true"></canvas></div>
{#if axis}
  <div class="ticks" aria-hidden="true">{#each GAP_TICKS as [ms, name] (ms)}<span style:left="{x(ms)}px">{name}</span>{/each}</div>
{/if}

<style>
  .strip { min-width: 0; overflow: hidden; }
  canvas { display: block; width: 100%; height: 100%; }
  .ticks { position: relative; height: 20px; color: var(--dim); font-size: .75rem; }
  .ticks span { position: absolute; transform: translateX(-50%); }
</style>
