import { untrack } from 'svelte';
import { ApiError, explain } from './api';
import { fleet } from './store.svelte';

/**
 * Data that depends on reactive values and on arriving events. Re-reads at most every `every`
 * milliseconds while events arrive, and drops answers that come back out of date. An answer that takes
 * longer than that is waited for: a slow node would otherwise never be heard.
 */
export function live<T>(read: (signal: AbortSignal) => Promise<T>, every = 2000) {
  const state = $state<{ value: T | null; error: string | null; /** The server says that it does not exist. */ gone: boolean }>({ value: null, error: null, gone: false });
  let last = 0;
  let inputs = 0;
  // Windows move with time even when nothing arrives.
  const halfMinute = $derived(Math.floor(fleet.now / 30_000));
  let controller: AbortController | undefined;
  let busy = false;
  let later: ReturnType<typeof setTimeout> | undefined;
  async function run() {
    controller?.abort();
    controller = new AbortController();
    const { signal } = controller;
    last = performance.now();
    busy = true;
    try {
      const value = await read(signal);
      if (!signal.aborted) Object.assign(state, { value, error: null, gone: false });
    } catch (err) {
      if (!signal.aborted) Object.assign(state, { error: explain(err), gone: err instanceof ApiError && err.status === 404 });
    }
    if (!signal.aborted) busy = false;
  }
  function again() {
    if (busy) later = setTimeout(again, every);
    else void run();
  }
  // Inputs changed: read now.
  $effect(() => {
    inputs += 1;
    void run();
    return () => (clearTimeout(later), controller?.abort());
  });
  // Something arrived: read soon.
  $effect(() => {
    void [fleet.arrivals, fleet.epoch, halfMinute];
    const seen = inputs;
    clearTimeout(later);
    const timer = setTimeout(() => seen === inputs && again(), Math.max(0, every - (performance.now() - last)));
    return () => clearTimeout(timer);
  });
  return state;
}

/** Data that does not change while the page is open. What failed is read again when the dashboard is back. */
export function once<T>(read: () => Promise<T>) {
  const state = $state<{ value: T | null; error: string | null }>({ value: null, error: null });
  $effect(() => {
    void fleet.epoch;
    if (untrack(() => state.value) !== null) return;
    untrack(read).then((value) => Object.assign(state, { value, error: null }), (err: unknown) => (state.error = explain(err)));
  });
  return state;
}
