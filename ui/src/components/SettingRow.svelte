<script lang="ts">
  /** One setting: what it does, its value, and the way back to the default. */
  import { defaultOf, keyOf, parse, show, type Values } from '../lib/settings';
  import type { Setting, SettingValue } from '../lib/types';

  let { setting, values, was, full, clash, later, onset }: {
    setting: Setting; values: Values; was: Values; full: boolean; clash: string | undefined; later: boolean; onset: (value: SettingValue) => Promise<boolean>;
  } = $props();
  const id = $props.id();
  const written = $derived(setting.name in values);
  const standard = $derived(defaultOf(setting, values));
  const value = $derived(written ? values[setting.name]! : standard);
  const changed = $derived(JSON.stringify(values[setting.name]) !== JSON.stringify(was[setting.name]));
  /** A table or a list of tables. */
  const odd = $derived(written && (Array.isArray(value) ? value.some((v) => typeof v === 'object') : typeof value === 'object'));
  const text = $derived(!written ? '' : Array.isArray(value) ? value.join('\n') : String(value));
  const hint = $derived(setting.secret && standard !== null ? '' : show(standard));
  let wrong = $state<string | null>(null);
  let bare = $state(false);

  type Box = HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement;
  /** A change that was not taken over leaves the box as the draft is. */
  async function send(box: Box, next: SettingValue) {
    if (!(await onset(next))) box.value = setting.type === 'enum' ? String(value ?? '') : text;
  }
  function commit(box: Box) {
    if (box.value === text) return void (wrong = null);
    const read = parse(setting, box.value);
    wrong = 'wrong' in read ? read.wrong : null;
    if ('value' in read) void send(box, read.value);
  }
</script>

<div class={['setting', { changed }]}>
  <div class="about">
    <label for={id}>{full ? setting.name : keyOf(setting.name)}</label>
    <p id="{id}-help">{setting.help}</p>
    {#if wrong ?? clash}<p class="bad" role="status">{wrong ?? clash}</p>{/if}
    <p class="note">
      {#if later}Only from version {setting.since}.
      {:else}{written ? `Default: ${show(standard)}.` : 'Default.'}{/if}
      {#if changed && setting.restart}Haldir has to start again for this.{/if}
      {#if written && !odd}<button class="word" onclick={() => (wrong = null, onset(null))} aria-label="Use the default for {setting.name}">use the default</button>{/if}
    </p>
  </div>
  <div class="value">
    {#if odd}<p class="note">Written in a way the form cannot change. Use the file.</p>
    {:else if setting.type === 'boolean'}
      <div class="seg" role="group" aria-labelledby="{id}" aria-describedby="{id}-help">
        {#each [true, false] as on (on)}<button id={on ? id : undefined} aria-pressed={value === on} disabled={later} onclick={() => onset(on)}>{on ? 'on' : 'off'}</button>{/each}
      </div>
    {:else if setting.type === 'enum'}
      <select {id} class="field" value={value ?? ''} disabled={later} aria-describedby="{id}-help" onchange={(e) => send(e.currentTarget, e.currentTarget.value || null)}>
        {#if standard === null}<option value="">not set</option>{/if}
        {#each setting.choices ?? [] as choice (choice)}<option>{choice}</option>{/each}
      </select>
    {:else if setting.type === 'list' && (!setting.secret || bare)}
      <textarea {id} class="field" rows={Math.min(8, Math.max(2, text.split('\n').length + 1))} value={text} disabled={later} placeholder={Array.isArray(standard) && standard.length ? standard.join('\n') : 'one on each line'} aria-describedby="{id}-help" spellcheck="false" onchange={(e) => commit(e.currentTarget)}></textarea>
    {:else if setting.type === 'list'}<p>{written && Array.isArray(value) ? `${value.length} hidden` : 'not set'}</p>
    {:else}
      <input {id} class="field" type={setting.secret && !bare ? 'password' : 'text'} inputmode={setting.type === 'integer' ? 'numeric' : undefined} value={text} placeholder={hint} disabled={later} aria-describedby="{id}-help" aria-invalid={wrong !== null} spellcheck="false" autocomplete="off" onchange={(e) => commit(e.currentTarget)} />
    {/if}
    {#if setting.secret && !odd}<button class="word" onclick={() => (bare = !bare)}>{bare ? 'hide' : 'show'}</button>{/if}
  </div>
</div>

<style>
  .setting { display: grid; grid-template-columns: minmax(0, 1fr) minmax(200px, 340px); gap: 6px 28px; padding: 14px 0 14px 14px; border-bottom: 1px solid var(--line); border-left: 2px solid transparent; }
  .changed { border-left-color: var(--ok); }
  label { color: var(--ink); overflow-wrap: anywhere; }
  .about p { max-width: 72ch; }
  .note { font-size: .75rem; overflow-wrap: anywhere; }
  .note .word { font-weight: 400; margin-left: 6px; }
  .value { min-width: 0; }
  .value textarea { resize: vertical; }
  /* A panel beside it can leave little room in a wide window too. */
  @container (max-width: 580px) { .setting { grid-template-columns: minmax(0, 1fr); padding-left: 10px; } }
</style>
