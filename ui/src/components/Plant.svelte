<script lang="ts">
  import { doing } from '../lib/doing.svelte';

  let { node }: { node: string } = $props();
  /** The same list as in the server. */
  const PLACES = [['backups', '/var/backups'], ['opt-backup', '/opt/backup'], ['srv-backup', '/srv/backup'], ['root', '/root']] as const;
  let place = $state('backups');
</script>

<details>
  <summary>Put decoy files on the server</summary>
  <p class="note">Three files with false credentials, for whoever gets into {node}. Haldir notices when somebody uses them on a site it protects.</p>
  <div class="line">
    <select class="field" bind:value={place} aria-label="Directory">{#each PLACES as [id, dir] (id)}<option value={id}>{dir}</option>{/each}</select>
    <button class="btn" onclick={() => doing.ask({ do: 'plant', place }, [node])}>Put them there</button>
  </div>
</details>

<style>
  details { margin-top: 14px; }
  summary { cursor: pointer; color: var(--ink); width: fit-content; }
  p { margin: 8px 0; }
  .line { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  select { width: auto; background: var(--bg); }
</style>
