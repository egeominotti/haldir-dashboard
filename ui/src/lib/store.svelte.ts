/** One copy of the fleet, one time window, one selection. Every screen reads these. */
import { ApiError, get, openSession, token } from './api';
import { DAY, HOUR } from './format';
import type { NodeView, Snapshot, ThreatEvent } from './types';

const KEEP = 500;
type Phase = 'opening' | 'locked' | 'ready';
export type Screen = 'fleet' | 'threats' | 'trapped' | 'analysis' | 'bans' | 'canaries' | 'mesh' | 'config' | 'activity' | 'setup';
export const SCREENS: { id: Screen; name: string }[] = [
  { id: 'fleet', name: 'Fleet' }, { id: 'threats', name: 'Threats' }, 
  { id: 'trapped', name: 'Trapped' }, { id: 'analysis', name: 'Analysis' },
  { id: 'bans', name: 'Bans' }, { id: 'canaries', name: 'Canaries' }, { id: 'mesh', name: 'Mesh' },
  { id: 'config', name: 'Config' }, { id: 'activity', name: 'Activity' },
];

class Fleet {
  phase = $state<Phase>('opening');
  problem = $state<string | null>(null);
  /** False while the browser has lost the dashboard process. */
  connected = $state(false);
  demo = $state(false);
  version = $state('');
  nodes = $state.raw<NodeView[]>([]);
  /** Newest first. */
  events = $state.raw<ThreatEvent[]>([]);
  /** Clock of the dashboard process, ticking every second. */
  now = $state(Date.now());
  /** Changes when history is loaded again; charts and lists start over. */
  epoch = $state(0);
  /** Grows when events arrive; charts refresh at their own pace. */
  arrivals = $state(0);
  #skew = 0;
  #listeners = new Set<(events: ThreatEvent[]) => void>();

  live = $derived(this.nodes.filter((n) => n.link === 'live'));
  silent = $derived(this.nodes.filter((n) => n.link !== 'live'));

  node(id: string | null) {
    return this.nodes.find((n) => n.id === id);
  }

  /** Calls back with events that just happened, oldest first. Returns the way to stop. */
  onEvents(listener: (events: ThreatEvent[]) => void) {
    this.#listeners.add(listener);
    return () => void this.#listeners.delete(listener);
  }

  async open() {
    setInterval(() => (this.now = Date.now() + this.#skew), 1000);
    try {
      await openSession();
      await get('/api/bans');
      this.#listen();
    } catch (err) {
      this.problem = err instanceof Error ? err.message : String(err);
      this.phase = 'locked';
    }
  }

  #listen() {
    const source = new EventSource(`/api/stream?token=${token()}`);
    const on = <T>(name: string, handle: (value: T) => void) =>
      source.addEventListener(name, (e) => handle(JSON.parse((e as MessageEvent<string>).data) as T));
    on<Snapshot>('snapshot', (s) => {
      this.#skew = s.now - Date.now();
      this.now = s.now;
      this.demo = s.demo;
      this.version = s.version;
      this.nodes = s.nodes;
      this.events = s.events;
      this.epoch += 1;
      this.connected = true;
      const busiest = s.nodes.toSorted((a, b) => Number(b.link === 'live') - Number(a.link === 'live') || b.hour.trapped + b.hour.dropped - a.hour.trapped - a.hour.dropped)[0];
      if (!this.node(view.node)) view.node = busiest?.id ?? null;
      this.phase = 'ready';
    });
    on<NodeView[]>('nodes', (nodes) => (this.nodes = nodes));
    // A burst can bring hundreds of messages: apply them once per frame.
    let queue: ThreatEvent[] = [];
    on<ThreatEvent[]>('events', (events) => {
      if (!queue.length) {
        setTimeout(() => {
          const batch = queue;
          queue = [];
          this.events = batch.toReversed().concat(this.events).slice(0, KEEP);
          this.arrivals += batch.length;
          for (const listener of this.#listeners) listener(batch);
        }, 50);
      }
      queue.push(...events);
    });
    source.onerror = () => {
      this.connected = false;
      // A restarted dashboard has a new session: retrying alone would never work.
      get('/api/bans').catch((err: unknown) => {
        if (err instanceof ApiError && err.status === 401) {
          source.close();
          this.problem = err.message;
          this.phase = 'locked';
        }
      });
    };
  }
}
export const fleet = new Fleet();

class View {
  screen = $state<Screen>('fleet');
  node = $state<string | null>(null);
  actor = $state<string | null>(null);
  event = $state<number | null>(null);
  /** Details panel on narrow screens, where it covers the page. */
  sheet = $state(false);
  palette = $state(false);
  hours = $state<1 | 6 | 24>(24);
  /** Part of the window picked on the skyline. */
  range = $state<[number, number] | null>(null);
  /** Moment shown by the fleet map; `null` follows the present. */
  moment = $state<number | null>(null);

  go(screen: Screen) {
    this.screen = screen;
    this.sheet = false;
  }
  selectNode(id: string) {
    this.node = id;
    this.actor = null;
    this.event = null;
    this.sheet = true;
  }
  /** Any address, seen before or not. */
  selectActor(actor: string, event: ThreatEvent | null = null) {
    this.actor = actor;
    this.event = event?.id ?? null;
    if (event) this.node = event.node;
    this.sheet = true;
  }
  back() {
    this.actor = null;
    this.event = null;
    this.sheet = false;
  }
}
export const view = new View();

/** Bounds of the chosen window, or of the range picked inside it. */
export function window_(now: number): [number, number] {
  return view.range ?? [now - view.hours * HOUR, now];
}
export const HISTORY = DAY;
