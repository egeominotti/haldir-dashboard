/** The action being prepared, confirmed or run. It lives in the side panel, never over the data. */
import { post } from './api';
import { fleet } from './store.svelte';
import type { Action, Outcome, Plan } from './types';

class Doing {
  action = $state.raw<Action | null>(null);
  nodes = $state.raw<string[]>([]);
  plan = $state.raw<Plan | null>(null);
  outcomes = $state.raw<Outcome[] | null>(null);
  error = $state<string | null>(null);
  running = $state(false);
  /** Moment after which the plan has to be prepared again. */
  until = $state(0);
  /** Grows after every action, so lists that depend on nodes read again. */
  done = $state(0);
  #turn = 0;
  #after: (() => void) | undefined;

  open = $derived(this.action !== null);
  /** Nodes where something can run. */
  ready = $derived(this.plan?.steps.filter((s) => !s.problem) ?? []);
  expired = $derived(!this.outcomes && !this.running && this.plan !== null && fleet.now > this.until);

  /** Shows what would happen. Nothing runs yet. */
  ask(action: Action, nodes: string[], after?: () => void) {
    if (this.running) return;
    this.action = action;
    this.#after = after;
    void this.choose(nodes);
  }

  async choose(nodes: string[]) {
    const turn = ++this.#turn;
    Object.assign(this, { nodes, plan: null, outcomes: null, error: null });
    if (!nodes.length || !this.action) return;
    try {
      const plan = await post<Plan>('/api/actions/prepare', { nodes, action: this.action });
      if (turn !== this.#turn) return;
      this.plan = plan;
      this.until = fleet.now + plan.valid_secs * 1000;
    } catch (err) {
      if (turn === this.#turn) this.error = err instanceof Error ? err.message : String(err);
    }
  }

  async run() {
    if (!this.plan || this.running || !this.ready.length) return;
    this.running = true;
    try {
      this.outcomes = await post<Outcome[]>('/api/actions/run', { id: this.plan.id });
      if (this.outcomes.every((o) => o.status === 'done')) this.#after?.();
    } catch (err) {
      this.error = err instanceof Error ? err.message : String(err);
    }
    this.running = false;
    this.done += 1;
  }

  /** Leaves the panel. What already started goes on. */
  close() {
    if (this.running) return;
    this.#turn++;
    Object.assign(this, { action: null, plan: null, outcomes: null, error: null });
  }
}
export const doing = new Doing();
