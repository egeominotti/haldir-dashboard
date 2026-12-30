/** Actions being prepared, confirmed or run. They live in the side panel, never over the data. */
import { ApiError, explain, post } from './api';
import { fleet } from './store.svelte';
import type { Action, Outcome, Plan } from './types';

export class Deed {
  nodes = $state.raw<string[]>([]);
  plan = $state.raw<Plan | null>(null);
  outcomes = $state.raw<Outcome[] | null>(null);
  error = $state<string | null>(null);
  running = $state(false);
  /** It was confirmed, and the answer about how it ended never came. */
  lost = $state(false);
  /** Moment after which the plan has to be prepared again. */
  until = $state(0);
  /** There is no plan that could run, and preparing it again may help. */
  stale = $state(false);
  #turn = 0;

  constructor(readonly action: Action, readonly after?: () => void) {}

  /** Nodes where something can run. */
  get ready() {
    return this.plan?.steps.filter((s) => !s.problem) ?? [];
  }
  get expired() {
    return this.stale || (!this.outcomes && !this.running && !this.lost && this.plan !== null && fleet.now > this.until);
  }

  async choose(nodes: string[]) {
    const turn = ++this.#turn;
    Object.assign(this, { nodes, plan: null, outcomes: null, error: null, stale: false });
    if (!nodes.length) return;
    try {
      const plan = await post<Plan>('/api/actions/prepare', { nodes, action: this.action });
      if (turn !== this.#turn) return;
      this.plan = plan;
      this.until = fleet.now + plan.valid_secs * 1000;
    } catch (err) {
      if (turn === this.#turn) Object.assign(this, { error: explain(err), stale: isUnclear(err) });
    }
  }

  async run() {
    if (!this.plan || this.running || !this.ready.length) return;
    this.running = true;
    try {
      this.outcomes = await post<Outcome[]>('/api/actions/run', { id: this.plan.id });
      if (this.outcomes.every((o) => o.status === 'done')) this.after?.();
    } catch (err) {
      this.error = explain(err);
      // A clear no came before anything ran, and this plan will never run.
      this.lost = isUnclear(err);
      this.stale = !this.lost;
    }
    this.running = false;
    doing.ended();
  }
}

const isUnclear = (err: unknown) => !(err instanceof ApiError) || err.status === 0 || err.status >= 500;

class Doing {
  /** The one on screen. */
  deed = $state.raw<Deed | null>(null);
  /** Confirmed, and out of sight before they ended. Each comes back to say how it went. */
  behind = $state.raw<Deed[]>([]);
  /** Grows after every action, so lists that depend on nodes read again. */
  done = $state(0);

  /** Shows what would happen. Nothing runs yet. */
  ask(action: Action, nodes: string[], after?: () => void) {
    if (this.deed?.running) this.behind = [...this.behind, this.deed];
    this.deed = new Deed(action, after);
    void this.deed.choose(nodes);
  }

  show(deed: Deed) {
    const running = this.deed?.running ? [this.deed] : [];
    this.behind = [...this.behind.filter((d) => d !== deed), ...running];
    this.deed = deed;
  }

  /** Leaves the panel. What already started goes on. */
  close() {
    if (this.deed?.running) this.behind = [...this.behind, this.deed];
    this.deed = null;
    this.#next();
  }

  ended() {
    this.done += 1;
    // Whoever is typing, or has a small screen that it would cover, finds it at the bottom.
    const busy = document.activeElement?.matches('input, select, textarea') || matchMedia('(max-width: 900px)').matches;
    if (!this.deed && !busy) this.#next();
  }
  #next() {
    const next = this.behind.find((d) => !d.running);
    if (next) this.show(next);
  }
}
export const doing = new Doing();
