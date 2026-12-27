<script lang="ts">
  import { explain, post } from '../lib/api';
  import { doing } from '../lib/doing.svelte';
  import type { CheckResult, Verdict } from '../lib/types';
  import Mark from './Mark.svelte';

  let { node, here }: { node: string; here: boolean } = $props();
  const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'];
  let uri = $state('');
  let method = $state('GET');
  let ip = $state('');
  let headers = $state('');
  let body = $state('');
  let answer = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let result = $state<CheckResult | null>(null);
  const verdict = $derived.by((): Verdict => {
    if (!result || result.decision === 'allow') return 'allowed';
    if (result.shadow_mode) return 'seen';
    return result.decision === 'tarpit' ? 'trapped' : 'dropped';
  });
  // After an action the rules may be others.
  $effect(() => {
    void doing.done;
    error = result = null;
  });
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = result = null;
    const lines = headers.split('\n').map((l) => l.trim()).filter(Boolean);
    try {
      result = await post<CheckResult>(`/api/nodes/${encodeURIComponent(node)}/check`, {
        uri, method, headers: lines, ip: ip.trim() || null, body: body || null, answer: answer || null,
      });
    } catch (err) {
      error = explain(err);
    }
    busy = false;
  }
</script>

<form class="sec" onsubmit={submit}>
  <h3>Try a request</h3>
  <p class="note">Checks it against the attack rules of {node}. Bans, limits and decoy pages are not counted. Nothing reaches the site.</p>
  <div class="line">
    <input class="field" bind:value={uri} placeholder="/search?q=1' OR 1=1" aria-label="Request path" spellcheck="false" autocomplete="off" required />
    <button class="btn" disabled={busy || !here}>{busy ? 'Trying' : 'Try'}</button>
  </div>
  <details>
    <summary>Method, headers and body</summary>
    <div class="more">
      <label>Method<select class="field" bind:value={method}>{#each METHODS as m (m)}<option>{m}</option>{/each}</select></label>
      <label>From address<input class="field" bind:value={ip} placeholder="198.51.100.10" spellcheck="false" autocomplete="off" /></label>
      <label class="wide">Headers, one per line<textarea class="field" rows="2" bind:value={headers} placeholder="User-Agent: sqlmap/1.8" spellcheck="false"></textarea></label>
      <label class="wide">Body<textarea class="field" rows="2" bind:value={body} spellcheck="false"></textarea></label>
      <label class="wide">What the site would answer<textarea class="field" rows="2" bind:value={answer} placeholder="To try the guard against leaked secrets" spellcheck="false"></textarea></label>
    </div>
  </details>
  <div aria-live="polite">
    {#if error}<p class="bad">{error}</p>{/if}
    {#if result}<p>{#if verdict === 'allowed'}No attack rule matches{result.allowlisted ? ', and this address is never blocked' : ''}.{:else}<Mark {verdict} />{/if}</p><p class="note detail">{result.detail}</p>{/if}
  </div>
</form>

<style>
  .line { display: flex; gap: 8px; margin: 12px 0 10px; }
  .detail { overflow-wrap: anywhere; }
  details { margin-bottom: 10px; }
  summary { cursor: pointer; color: var(--muted); width: fit-content; }
  summary:hover { color: var(--ink); }
  .more { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; margin-top: 10px; }
  label { display: grid; gap: 4px; color: var(--muted); min-width: 0; }
  select { background: var(--panel); }
  .wide { grid-column: 1 / -1; }
</style>
