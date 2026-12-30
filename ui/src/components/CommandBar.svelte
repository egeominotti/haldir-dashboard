<script lang="ts">
  import { untrack } from 'svelte';
  import { fleet, SCREENS, view } from '../lib/store.svelte';
  import { changeTheme } from '../lib/theme.svelte';
  import { doing } from '../lib/doing.svelte';
  import { addressIn, classWord, stance } from '../lib/words';

  type Command = { name: string; hint: string; run: () => void };
  let dialog: HTMLDialogElement;
  let results: HTMLDivElement;
  let query = $state('');
  let chosen = $state(0);

  /** As it was when this opened: news must not put another command under the one that is chosen. */
  let all = $state.raw<Command[]>([]);
  function commands(): Command[] {
    const seen = new Set<string>();
    const actors = fleet.events.filter((e) => !seen.has(e.actor) && seen.add(e.actor)).slice(0, 60);
    return [
      ...fleet.nodes.map((n) => ({
        name: `Open ${n.id}`,
        hint: n.link !== 'live' ? 'not answering' : stance(n.shadow),
        run: () => { view.go('fleet'); view.selectNode(n.id); },
      })),
      ...SCREENS.map((s) => ({ name: `Go to ${s.name}`, hint: 'screen', run: () => view.go(s.id) })),
      ...fleet.live.flatMap((n) => [
        { name: `Restart ${n.id}`, hint: 'action', run: () => doing.ask({ do: 'restart' }, [n.id]) },
        { name: `Update ${n.id}`, hint: 'action', run: () => doing.ask({ do: 'update' }, [n.id]) },
      ]),
      { name: 'Block an address', hint: 'type it after the word block', run: () => view.go('bans') },
      { name: 'Unblock an address', hint: 'type it after the word unblock', run: () => view.go('bans') },
      { name: 'Use dark colours', hint: 'appearance', run: () => changeTheme('dark') },
      { name: 'Use light colours', hint: 'appearance', run: () => changeTheme('light') },
      { name: 'Use the colours of the system', hint: 'appearance', run: () => changeTheme('auto') },
      ...actors.map((e) => ({ name: e.actor, hint: classWord(e.class), run: () => view.selectActor(e.actor, e) })),
    ];
  }
  const found = $derived.by(() => {
    const q = query.trim().toLowerCase();
    // `ban 192.0.2.1` and `unblock 192.0.2.1` work as well as the bare address.
    const [, verb = '', rest = q] = /^(block|ban|unblock|unban|lift|allow|exempt|look up|lookup|find)\s+(.+)$/.exec(q) ?? [];
    const address = addressIn(rest);
    const live = fleet.live.map((n) => n.id);
    const direct: Command[] = address ? [
      { name: `Look up ${address}`, hint: 'is it blocked, and why', run: () => view.selectActor(address) },
      { name: `Block ${address}`, hint: 'for a day', run: () => doing.ask({ do: 'ban', target: address, secs: 86_400 }, live) },
      { name: `Never block ${address}`, hint: 'on every connected node', run: () => doing.ask({ do: 'allow', target: address }, live) },
      { name: `Unblock ${address}`, hint: 'on every connected node', run: () => doing.ask({ do: 'lift', target: address }, live) },
    ] : [];
    const first = /^(block|ban)$/.test(verb) ? 'Block' : /^(un|lift)/.test(verb) ? 'Unblock' : /^(allow|exempt)/.test(verb) ? 'Never' : '';
    if (first) direct.sort((a, b) => Number(b.name.startsWith(first)) - Number(a.name.startsWith(first)));
    if (address) return direct;
    return direct.concat(all.filter((c) => `${c.name} ${c.hint}`.toLowerCase().includes(q))).slice(0, 40);
  });

  $effect(() => {
    if (view.palette && !dialog.open) {
      query = '';
      chosen = 0;
      all = untrack(commands);
      dialog.showModal();
    } else if (!view.palette && dialog.open) dialog.close();
  });
  $effect(() => {
    void [chosen, found];
    results?.querySelector('[aria-selected=true]')?.scrollIntoView({ block: 'nearest' });
  });

  function run(command: Command | undefined) {
    if (!command) return;
    // Closed first: what the command opens can take the keyboard only then.
    dialog.close();
    view.palette = false;
    command.run();
  }
  function onkeydown(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (found.length) chosen = (chosen + (e.key === 'ArrowDown' ? 1 : -1) + found.length) % found.length;
    } else if (e.key === 'Enter') {
      e.preventDefault();
      run(found[chosen]);
    }
  }
</script>

<dialog bind:this={dialog} aria-label="Commands" onclose={() => (view.palette = false)} onclick={(e) => e.target === dialog && dialog.close()}>
  <input bind:value={query} oninput={() => (chosen = 0)} {onkeydown} placeholder="Node, address or command" autocomplete="off" spellcheck="false"
    role="combobox" aria-expanded="true" aria-controls="commands" aria-activedescendant="command-{chosen}" aria-label="Search" />
  <div class="results" id="commands" role="listbox" aria-label="Results" bind:this={results}>
    {#each found as c, i (i)}
      <button role="option" id="command-{i}" tabindex="-1" aria-selected={i === chosen} onclick={() => run(c)}>{c.name}<span>{c.hint}</span></button>
    {:else}<p>No match. Try a node or an address.</p>{/each}
  </div>
</dialog>

<style>
  dialog { border: 1px solid var(--line2); background: var(--panel); color: var(--body); width: min(620px, calc(100vw - 32px)); margin: 12vh auto auto; padding: 0; }
  dialog::backdrop { background: rgb(0 0 0 / .6); }
  input { width: 100%; padding: 16px 20px; font-size: .9375rem; color: var(--ink); border-bottom: 1px solid var(--line); outline: none; }
  .results { max-height: 46vh; overflow: auto; padding: 6px 0; }
  button { display: flex; justify-content: space-between; gap: 20px; width: 100%; padding: 7px 20px; }
  button[aria-selected='true'] { background: var(--sel); color: var(--ink); box-shadow: inset 2px 0 var(--ok); }
  span { color: var(--dim); }
  p { padding: 8px 20px; }
</style>
