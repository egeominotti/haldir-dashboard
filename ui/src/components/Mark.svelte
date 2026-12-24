<script lang="ts">
  import type { Verdict } from '../lib/types';
  import { VERDICT_WORDS } from '../lib/words';
  let { verdict, word = true, text }: { verdict: Verdict; word?: boolean; text?: string } = $props();
</script>

<span class="mark {verdict}">
  <svg viewBox="0 0 11 11" fill="none" stroke="currentColor" stroke-width="1.4" aria-hidden="true">
    {#if verdict === 'allowed'}<path d="M0 5.5h9M6 2l3.5 3.5L6 9" stroke-width="1.6" />
    {:else if verdict === 'trapped'}<path d="M10.2 .8H.8v9.4h9.4V3.4H3.4v4.2h4.2V5.6" />
    {:else if verdict === 'seen'}<path d="M.8 .8h9.4v9.4H.8z" stroke-dasharray="2.2 1.6" />
    {:else}<path d="M0 0h11v11H0z" fill="currentColor" stroke="none" />{/if}
  </svg>{#if text}{text}{:else if word}{VERDICT_WORDS[verdict]}{:else}<span class="sr">{VERDICT_WORDS[verdict]}</span>{/if}
</span>

<style>
  .mark { display: inline-flex; align-items: center; gap: 8px; white-space: nowrap; }
  svg { width: 11px; height: 11px; flex: none; }
  .allowed svg { color: var(--ok); }
  .trapped svg { color: var(--warn); }
  .dropped svg { color: var(--crit); }
  .seen svg { color: var(--ink); }
</style>
