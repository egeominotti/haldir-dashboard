/** One copy of the fleet, one time window, one selection. Every screen reads these. */
import { canonical, isStep, read, write } from './address';
import { ApiError, get, isSession, openSession, token } from './api';
import { merge } from './events';
import { DAY, HOUR } from './format';
import type { NodeView, Snapshot, ThreatEvent } from './types';

const KEEP = 500;
/** A tab hidden for a moment is only being switched. */
const AWAY = 10_000;
/** The dashboard process says something every five seconds. */
const SILENCE = 15_000;
type Phase = 'opening' | 'locked' | 'ready';
export type Screen = 'fleet' | 'threats' | 'trapped' | 'analysis' | 'bans' | 'canaries' | 'mesh' | 'config' | 'activity' | 'setup';
export const SCREENS: { id: Screen; name: string }[] = [
  { id: 'fleet', name: 'Fleet' }, { id: 'threats', name: 'Threats' },
  { id: 'trapped', name: 'Trapped' }, { id: 'analysis', name: 'Analysis' },
  { id: 'bans', name: 'Bans' }, { id: 'canaries', name: 'Canaries' }, { id: 'mesh', name: 'Mesh' },
  { id: 'config', name: 'Config' }, { id: 'activity', name: 'Activity' }, { id: 'setup', name: 'Setup' },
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
  /** Grows with every new process, which numbers its events from the start. */
  process = $state(0);
  #pass = '';
  #skew = 0;
  /** When the process last said something. */
  #heard = 0;
  #source: EventSource | null = null;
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
    setInterval(() => {
      this.now = Date.now() + this.#skew;
      if (performance.now() - this.#heard > SILENCE) this.connected = false;
    }, 1000);
    // A browser opens six connections to one address for all its tabs. Those nobody looks at let go of
    // theirs, and get everything again when they are back.
    let leaving: ReturnType<typeof setTimeout> | undefined;
    document.addEventListener('visibilitychange', () => {
      clearTimeout(leaving);
      if (document.hidden) leaving = setTimeout(() => (this.#source?.close(), (this.#source = null)), AWAY);
      else if (!this.#source && this.phase === 'ready') this.#listen();
    });
    // Signed in again from another tab.
    addEventListener('storage', (e) => void (isSession(e.key) && this.phase === 'locked' && this.enter()));
    await this.enter();
  }

  /** With the code in the address, or as whoever signed in before. What is on screen stays. */
  async enter() {
    try {
      // A link opened twice is refused, and the browser may be signed in all the same.
      const refused = await openSession().then(() => null, (err: unknown) => err);
      await get('/api/bans').catch((err: unknown) => Promise.reject(refused ?? err));
      this.#listen();
    } catch (err) {
      this.problem = err instanceof Error ? err.message : String(err);
      this.phase = 'locked';
    }
  }

  #listen() {
    this.#source?.close();
    const pass = token();
    const source = new EventSource(`/api/stream?token=${pass}`);
    this.#source = source;
    const on = <T>(name: string, handle: (value: T) => void) =>
      source.addEventListener(name, (e) => {
        this.#heard = performance.now();
        this.connected = true;
        handle(JSON.parse((e as MessageEvent<string>).data) as T);
      });
    on<Snapshot>('snapshot', (s) => {
      this.#skew = s.now - Date.now();
      this.now = s.now;
      this.demo = s.demo;
      this.version = s.version;
      this.nodes = s.nodes;
      this.events = s.events;
      if (pass !== this.#pass) {
        this.#pass = pass;
        this.process += 1;
        view.event = null;
      }
      this.epoch += 1;
      const busiest = s.nodes.toSorted((a, b) => Number(b.link === 'live') - Number(a.link === 'live') || b.hour.trapped + b.hour.dropped - a.hour.trapped - a.hour.dropped)[0];
      if (!this.node(view.node)) view.node = busiest?.id ?? null;
      this.phase = 'ready';
    });
    on<NodeView[]>('nodes', (nodes) => (this.nodes = nodes));
    // Only to show that it is there, with its clock.
    on<number>('beat', (now) => (this.#skew = now - Date.now()));
    // A burst can bring hundreds of messages: apply them once per frame.
    let queue: ThreatEvent[] = [];
    on<ThreatEvent[]>('events', (events) => {
      if (!queue.length) {
        setTimeout(() => {
          const batch = queue;
          queue = [];
          this.events = merge(this.events, batch).slice(0, KEEP);
          this.arrivals += batch.length;
          for (const listener of this.#listeners) listener(batch);
        }, 50);
      }
      queue.push(...events);
    });
    source.onerror = () => {
      this.connected = false;
      // A restarted dashboard has a new session: retrying alone would never work.
      get('/api/bans').then(
        // Another tab signed in meanwhile: this stream has the old pass, and the browser gave it up.
        () => void (this.#source === source && source.readyState === EventSource.CLOSED && this.#listen()),
        (err: unknown) => {
          if (this.#source !== source || !(err instanceof ApiError) || err.status !== 401) return;
          source.close();
          this.#source = null;
          this.problem = err.message;
          this.phase = 'locked';
        },
      );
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
    this.actor = canonical(actor);
    this.event = event?.id ?? null;
    if (event) this.node = event.node;
    this.sheet = true;
  }
  back() {
    this.actor = null;
    this.event = null;
  }

  /** Follows the address bar, for example after the back button. */
  follow() {
    // A new link pasted in an old tab changes only this part, and the browser does not load the page.
    if (location.hash.startsWith('#code=')) return void fleet.enter();
    const place = read(location.hash, PLACES);
    if (!place) return;
    if (place.actor !== this.actor) this.event = null;
    Object.assign(this, { screen: place.screen, actor: place.actor, hours: place.hours, sheet: place.actor !== null });
    if (place.node) this.node = place.node;
  }
  /** Writes the address of what is on screen. */
  record() {
    const { screen, node, actor, hours } = this;
    const [now, before] = [{ screen, node, actor, hours }, read(location.hash, PLACES)];
    const hash = write(now);
    if (hash === location.hash) return;
    history[before && isStep(before, now) ? 'pushState' : 'replaceState'](null, '', hash);
  }
}
const PLACES = SCREENS.map((s) => s.id);
export const view = new View();

/** Bounds of the chosen window, or of the range picked inside it. */
export function window_(now: number): [number, number] {
  return view.range ?? [now - view.hours * HOUR, now];
}
export const HISTORY = DAY;
