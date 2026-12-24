import { fleet } from './store.svelte';

/**
 * Data that depends on reactive values and on arriving events. Re-reads at most every `every`
 * milliseconds while events arrive, and drops answers that come back out of date.
 */
export function live<T>(read: (signal: AbortSignal) => Promise<T>, every = 2000) {
  const state = $state<{ value: T | null; error: string | null }>({ value: null, error: null });
  let last = 0;
  let inputs = 0;
  // Windows move with time even when nothing arrives.
  const halfMinute = $derived(Math.floor(fleet.now / 30_000));
  let controller: AbortController | undefined;
  async function run() {
    controller?.abort();
    controller = new AbortController();
    const { signal } = controller;
    last = performance.now();
    try {
      const value = await read(signal);
      if (!signal.aborted) Object.assign(state, { value, error: null });
    } catch (err) {
      if (!signal.aborted) state.error = err instanceof Error ? err.message : String(err);
    }
  }
  // Inputs changed: read now.
  $effect(() => {
    inputs += 1;
    void run();
    return () => controller?.abort();
  });
  // Something arrived: read soon.
  $effect(() => {
    void [fleet.arrivals, fleet.epoch, halfMinute];
    const seen = inputs;
    const timer = setTimeout(() => seen === inputs && void run(), Math.max(0, every - (performance.now() - last)));
    return () => clearTimeout(timer);
  });
  return state;
}
