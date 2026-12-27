<script lang="ts">
  import type { DiffLine } from '../lib/types';
  let { lines }: { lines: DiffLine[] } = $props();
</script>

<div class="diff" role="group" aria-label="Lines that change">
  {#each lines as line, i (i)}
    {#if line}<pre class={{ add: line[0] === '+', cut: line[0] === '-' }}><span aria-hidden="true">{line[0]}</span><span class="sr">{line[0] === '+' ? 'added: ' : line[0] === '-' ? 'removed: ' : ''}</span>{line[1] || ' '}</pre>
    {:else}<pre class="jump">...</pre>{/if}
  {/each}
</div>

<style>
  .diff { border: 1px solid var(--line); margin-top: 12px; font-size: .75rem; }
  pre { font: inherit; padding: 1px 10px 1px 22px; text-indent: -14px; color: var(--muted); white-space: pre-wrap; overflow-wrap: anywhere; }
  pre span:first-child { display: inline-block; width: 14px; text-indent: 0; }
  .add { background: var(--okf); color: var(--ink); }
  .cut { background: var(--critf); color: var(--ink); }
  .jump { color: var(--dim); }
</style>
