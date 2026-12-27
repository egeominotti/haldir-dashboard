<script lang="ts">
  let { text, name = 'Copy' }: { text: string; name?: string } = $props();
  let state = $state<'ready' | 'copied' | 'refused'>('ready');
  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      state = 'copied';
    } catch {
      state = 'refused';
    }
    setTimeout(() => (state = 'ready'), 2000);
  }
</script>

<button type="button" class="btn" onclick={copy}><span aria-live="polite">{state === 'ready' ? name : state === 'copied' ? 'Copied' : 'Select it and copy by hand'}</span></button>
