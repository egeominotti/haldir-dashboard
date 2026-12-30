export const SECOND = 1000;
export const MINUTE = 60 * SECOND;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

const whole = new Intl.NumberFormat('en-US');
export const count = (n: number) => whole.format(n);
export const plural = (n: number, one: string, many = `${one}s`) => `${count(n)} ${n === 1 ? one : many}`;

const pad = (n: number) => String(n).padStart(2, '0');
export function clock(ts: number, seconds = true): string {
  const d = new Date(ts);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}${seconds ? `:${pad(d.getSeconds())}` : ''}`;
}
/** Adds the day when it is not today. */
export function stamp(ts: number, now = Date.now()): string {
  const d = new Date(ts);
  const today = new Date(now);
  if (d.toDateString() === today.toDateString()) return clock(ts);
  return `${d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' })} ${clock(ts, false)}`;
}

/** For the name of a file: `2026-12-31`, where the reader is. */
export function day(ts: number): string {
  const d = new Date(ts);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** Two largest units: `11d 4h`, `48m`, `12s`. */
export function span(ms: number): string {
  if (ms < MINUTE) return `${Math.max(0, Math.floor(ms / SECOND))}s`;
  const d = Math.floor(ms / DAY);
  const h = Math.floor((ms % DAY) / HOUR);
  const m = Math.floor((ms % HOUR) / MINUTE);
  if (d) return h ? `${d}d ${h}h` : `${d}d`;
  if (h) return m ? `${h}h ${m}m` : `${h}h`;
  return `${m}m`;
}

/** A length of time in a sentence: `24 hours`, `30 minutes`. */
/** Room on a disk. */
export const room = (bytes: number) => (bytes >= 2 ** 30 ? `${count(Math.floor(bytes / 2 ** 30))} GB` : `${count(Math.floor(bytes / 2 ** 20))} MB`);
export const spell = (ms: number) => (ms >= HOUR ? plural(ms / HOUR, 'hour') : plural(ms / MINUTE, 'minute'));

/** A pause between requests, precise when short. */
export function pause(ms: number): string {
  if (ms < SECOND) return `${Math.round(ms)} ms`;
  if (ms < MINUTE) return `${(ms / SECOND).toFixed(ms < 10 * SECOND ? 1 : 0)} s`;
  return span(ms);
}

/** Names of nodes, as many as a sentence can hold. */
export const few = (items: string[], most = 3) =>
  items.length <= most + 1 ? list(items) : `${items.slice(0, most).join(', ')} and ${items.length - most} more`;
export const list = (items: string[]) =>
  items.length < 2 ? (items[0] ?? '') : `${items.slice(0, -1).join(', ')} and ${items.at(-1)}`;
