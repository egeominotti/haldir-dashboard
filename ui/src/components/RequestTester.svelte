<script lang="ts">
  import { post } from '../lib/api';
  import type { CheckResult, Verdict } from '../lib/types';
  import Mark from './Mark.svelte';

  let { node }: { node: string } = $props();
  let uri = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let result = $state<CheckResult | null>(null);
  const verdict = $derived.by((): Verdict => {
    if (!result || result.decision === 'allow') return 'allowed';
    if (result.shadow_mode) return 'seen';
    return result.decision === 'tarpit' ? 'trapped' : 'dropped';
  });
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = result = null;
    try {
      result = await post<CheckResult>(`/api/nodes/${encodeURIComponent(node)}/check`, { uri });
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    }
    busy = false;
  }
</script>

<form class="sec" onsubmit={submit}>
  <h3>Try a request</h3>
  <p class="note">See how {node} would answer. Nothing is sent to the site and nobody gets banned.</p>
  <div class="line">
    <input class="field" bind:value={uri} placeholder="/search?q=1' OR 1=1" aria-label="Request path" spellcheck="false" autocomplete="off" required />
    <button class="btn" disabled={busy}>{busy ? 'Trying' : 'Try'}</button>
  </div>
  <div aria-live="polite">
    {#if error}<p class="bad">{error}</p>{/if}
    {#if result}<p><Mark {verdict} /></p><p class="note detail">{result.detail}</p>{/if}
  </div>
</form>

<style>
  .line { display: flex; gap: 8px; margin: 12px 0 10px; }
  .detail { overflow-wrap: anywhere; }
</style>
