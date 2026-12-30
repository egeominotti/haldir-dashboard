<script lang="ts">
  import { explain, get, post, put } from '../lib/api';
  import { plural, stamp } from '../lib/format';
  import { once } from '../lib/load.svelte';
  import { fleet } from '../lib/store.svelte';
  import type { AlertSettings } from '../lib/types';

  let now = $state<AlertSettings | null>(null);
  let address = $state('');
  let busy = $state<string | null>(null);
  let problem = $state<string | null>(null);
  let said = $state<string[]>([]);
  const saved = once(() => get<AlertSettings>('/api/alerts'));
  $effect(() => {
    [now, problem] = [saved.value, saved.error];
  });

  async function work(name: string, run: () => Promise<string[]>) {
    busy = name;
    problem = null;
    said = [];
    try {
      said = await run();
    } catch (err) {
      problem = explain(err);
    }
    busy = null;
  }
  // An older version that still runs may not know these settings, and would stop: first the new one.
  type Box = 'desktop' | 'attacks' | 'versions';
  /** Only what changes: the file may be newer than this page. */
  const change = (what: Partial<Record<Box, boolean>> & { webhook?: string }) => work('save', async () => {
    now = await put<AlertSettings>('/api/alerts', what);
    if (what.webhook !== undefined) address = '';
    return ['Saved.'];
  });
  /** A refused change leaves the box as it is saved. */
  async function tick(box: HTMLInputElement, what: Box) {
    await change({ [what]: box.checked });
    box.checked = now?.[what] ?? false;
  }
  const test = () => work('test', async () => {
    const tried = await post<{ name: string; problem: string | null }[]>('/api/alerts/test');
    return tried.map((t) => (t.problem ? `${t.name}: not sent, ${t.problem}` : `${t.name}: sent`));
  });
  const service = (on: boolean) => work('service', async () => {
    const { text } = await post<{ text: string }>('/api/alerts/service', { on });
    now = await get<AlertSettings>('/api/alerts');
    return text.split('\n');
  });
</script>

<section>
  <h1>Alerts</h1>
  <p>A small program watches your nodes also when this page is closed. It writes to you when a node stops answering or comes back, and when Haldir stops, keeps restarting, only observes or cannot do its work: a full disk, a wrong clock, a mistake in its file, blocks not delivered, a mesh certificate about to end.</p>
  {#if now}
    <dl>
      <dt>Webhook</dt>
      <dd>
        {#if now.webhook}<span>{now.webhook === 'a webhook' ? 'Another service' : now.webhook}. Its address is saved and is not shown.</span> <button class="word" disabled={busy !== null} onclick={() => change({ webhook: '' })}>Remove</button>{/if}
        <form onsubmit={(e) => { e.preventDefault(); void change({ webhook: address }); }}>
          <input class="field" type="password" bind:value={address} required placeholder="Paste the address here" aria-label="Webhook address of Slack, Discord or another service" spellcheck="false" autocomplete="off" />
          <button class="btn" disabled={busy !== null}>{now.webhook ? 'Replace' : 'Save'}</button>
        </form>
      </dd>
      <dt>This computer</dt>
      <dd><label><input type="checkbox" checked={now.desktop} disabled={busy !== null} onchange={(e) => tick(e.currentTarget, 'desktop')} />Show notifications here</label></dd>
      <dt>Attackers</dt>
      <dd><label><input type="checkbox" checked={now.attacks} disabled={busy !== null || now.outdated} onchange={(e) => tick(e.currentTarget, 'attacks')} />Also when somebody uses a decoy key, is inside a server, or attacks grow far above the usual</label></dd>
      <dt>New versions</dt>
      <dd><label><input type="checkbox" checked={now.versions} disabled={busy !== null || now.outdated} onchange={(e) => tick(e.currentTarget, 'versions')} />Also when a new Haldir is out. One of your nodes asks GitHub once a day</label></dd>
      <dt>In the background</dt>
      <dd>{now.outdated ? 'An older version is watching' : now.running ? 'Watching now' : 'Not watching now'}{now.installed ? (now.running ? ', and at every login.' : ', but it starts at every login.') : '.'}
        {#if now.failed}<p class="bad">{now.failed.lost ? 'A message was refused' : 'Messages do not arrive'} since {stamp(now.failed.at, fleet.now)}: {now.failed.why}.{now.waiting ? ` ${plural(now.waiting, 'message')} waiting.` : ''}</p>{/if}</dd>
    </dl>
    <div class="acts">
      <button class="btn" disabled={busy !== null || !(now.webhook || now.desktop)} onclick={test}>{busy === 'test' ? 'Sending' : 'Send a test'}</button>
      {#if now.installed && now.outdated}<button class="btn go" disabled={busy !== null} onclick={() => service(true)}>Start the new version</button>{/if}
      {#if now.installed}<button class="btn" disabled={busy !== null} onclick={() => service(false)}>Stop watching in the background</button>
      {:else}<button class="btn go" disabled={busy !== null || !(now.webhook || now.desktop)} onclick={() => service(true)}>{busy === 'service' ? 'Starting' : 'Watch in the background'}</button>{/if}
    </div>
  {/if}
  <div aria-live="polite">{#each said as line, i (i)}<p class="note">{line}</p>{/each}{#if problem}<p class="bad">{problem}</p>{/if}</div>
</section>

<style>
  section { margin-top: 40px; max-width: 860px; }
  section > p { max-width: 82ch; margin-bottom: 16px; }
  dl { display: grid; grid-template-columns: 180px minmax(0, 1fr); border-top: 1px solid var(--line); }
  dt, dd { padding: 10px 0; border-bottom: 1px solid var(--line); }
  dt { color: var(--muted); }
  form { display: flex; gap: 8px; max-width: 520px; }
  button + form { margin-top: 8px; }
  label { display: flex; gap: 12px; align-items: center; cursor: pointer; }
  input[type='checkbox'] { accent-color: var(--ok); width: 15px; height: 15px; }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; margin: 16px 0 10px; }
  @media (max-width: 600px) { dl { grid-template-columns: minmax(0, 1fr); } dt { border: 0; padding-bottom: 0; } }
</style>
