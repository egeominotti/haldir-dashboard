<script lang="ts">
  /** Every setting of Haldir, by section or by what is searched. */
  import { explain, get } from '../lib/api';
  import type { Draft } from '../lib/drafts.svelte';
  import { count, list, plural } from '../lib/format';
  import { clashes, SECTIONS, sectionOf } from '../lib/settings';
  import type { Setting } from '../lib/types';
  import KernelPolicy from './KernelPolicy.svelte';
  import SettingRow from './SettingRow.svelte';

  let { draft, version }: { draft: Draft; version: string | null } = $props();
  const catalogue = get<Setting[]>('/api/settings');
  let all = $state.raw<Setting[]>([]);
  let failed = $state<string | null>(null);
  catalogue.then((read) => (all = read), (err) => (failed = explain(err)));
  let section = $state('');
  let search = $state('');
  let mine = $state(false);

  const values = $derived(draft.values ?? {});
  const was = $derived(draft.file?.values ?? {});
  const query = $derived(search.trim().toLowerCase());
  const filtered = $derived(query !== '' || mine);
  const written = $derived(new Map(Object.keys(SECTIONS).map((s) => [s, all.filter((a) => sectionOf(a.name) === s && a.name in values).length])));
  const shown = $derived(filtered
    ? all.filter((s) => (!mine || s.name in values || s.name in was) && query.split(/\s+/).every((q) => `${s.name} ${s.help} ${SECTIONS[sectionOf(s.name)] ?? ''}`.toLowerCase().includes(q)))
    : all.filter((s) => sectionOf(s.name) === section));
  const wrong = $derived(clashes(all, values));
  /** Written in the file and not known here. */
  const others = $derived(all.length ? Object.keys(values).filter((name) => !all.some((s) => s.name === name)) : []);
  const patch = (v: string | null | undefined) => Number(/^0\.3\.(\d+)/.exec(v ?? '')?.[1] ?? Infinity);
</script>

<div class="form">
  <div class="find">
    <input class="field" type="search" bind:value={search} placeholder="Find a setting" aria-label="Find a setting" spellcheck="false" />
    <div class="seg" role="group" aria-label="Which settings"><button aria-pressed={!mine} onclick={() => (mine = false)}>all</button><button aria-pressed={mine} onclick={() => (mine = true)}>in the file</button></div>
  </div>
  <nav aria-label="Sections">
    {#each Object.entries(SECTIONS) as [id, name] (id)}
      <button aria-current={!filtered && section === id ? 'true' : undefined} onclick={() => (section = id, search = '', mine = false)}>{name}{#if written.get(id)}<span title="{plural(written.get(id) ?? 0, 'setting')} in the file">{written.get(id)}</span>{/if}</button>
    {/each}
  </nav>
  <div class="rows">
    {#if failed}<p class="bad">{failed}</p>{/if}
    {#if filtered}<p class="note found">{plural(shown.length, 'setting')}{query ? ` with "${search.trim()}"` : ' in the file'}</p>{/if}
    {#if filtered ? query.length > 3 && 'tetragon kernel policy'.includes(query) : section === 'tetragon'}<KernelPolicy node={draft.node} />{/if}
    {#each shown as s (s.name)}
      <SettingRow setting={s} {values} {was} full={filtered} clash={wrong.get(s.name)} later={patch(s.since) > patch(version) && s.since !== undefined} onset={(value) => draft.set({ [s.name]: value })} />
    {/each}
    {#if others.length}<p class="note found">{others.length === 1 ? 'One entry of the file is' : `${count(others.length)} entries of the file are`} not known to this dashboard: {list(others.slice(0, 8))}. Change {others.length === 1 ? 'it' : 'them'} in the file.</p>{/if}
  </div>
</div>

<style>
  .form { flex: 1; min-height: 0; display: grid; grid-template: auto minmax(0, 1fr) / 200px minmax(0, 1fr); border: 1px solid var(--line2); }
  .find { grid-column: 1 / -1; display: flex; gap: 10px; padding: 10px; border-bottom: 1px solid var(--line); }
  .find input { flex: 1; }
  nav { overflow: auto; border-right: 1px solid var(--line); padding: 8px 0; }
  nav button { display: flex; justify-content: space-between; gap: 8px; width: 100%; padding: 6px 14px; color: var(--muted); }
  nav button:hover { color: var(--ink); }
  nav button[aria-current] { color: var(--ink); background: var(--panel2); }
  nav span { color: var(--dim); }
  .rows { overflow: auto; padding: 0 20px 20px 6px; container-type: inline-size; }
  .found { padding: 12px 0 4px 14px; }
  @media (max-width: 760px) {
    .form { grid-template: auto auto minmax(0, 1fr) / minmax(0, 1fr); }
    .find { flex-wrap: wrap; }
    .find input { flex-basis: 160px; }
    nav { display: flex; border-right: 0; border-bottom: 1px solid var(--line); padding: 0; }
    nav button { width: auto; padding: 9px 12px; white-space: nowrap; }
    .rows { padding: 0 12px 16px 2px; }
  }
</style>
