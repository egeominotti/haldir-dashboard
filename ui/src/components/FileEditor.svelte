<script lang="ts">
  let { text = $bindable(), name, onapply }: { text: string; name: string; onapply: () => void } = $props();
  let area = $state<HTMLTextAreaElement>();
  let top = $state(0);
  const lines = $derived(text.split('\n').length);
  function onkeydown(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') onapply();
  }
</script>

<div class="editor">
  <div class="gutter" aria-hidden="true"><div style:transform="translateY({-top}px)">{#each { length: lines } as _, i (i)}<span>{i + 1}</span>{/each}</div></div>
  <textarea bind:value={text} bind:this={area} onscroll={() => (top = area?.scrollTop ?? 0)} {onkeydown} spellcheck="false" autocomplete="off" wrap="off" aria-label={name}></textarea>
</div>

<style>
  .editor { flex: 1; min-height: 0; display: grid; grid-template-columns: 48px minmax(0, 1fr); border: 1px solid var(--line2); }
  .editor:focus-within { border-color: var(--muted); }
  .gutter { overflow: hidden; border-right: 1px solid var(--line); color: var(--dim); text-align: right; padding: 12px 10px 0 0; user-select: none; }
  .gutter span { display: block; height: 1.25rem; line-height: 1.25rem; }
  textarea { font: inherit; line-height: 1.25rem; color: var(--ink); background: none; border: 0; border-radius: 0; resize: none; outline: none; padding: 12px 14px; white-space: pre; overflow: auto; tab-size: 2; }
</style>
