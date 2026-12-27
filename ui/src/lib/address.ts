/** The screen and the selection as text for the address bar, so reload, back and bookmarks work. */
import type { Screen } from './store.svelte';

export interface Place { screen: Screen; node: string | null; actor: string | null; hours: 1 | 6 | 24 }

export function write(place: Place): string {
  const query = new URLSearchParams();
  if (place.node) query.set('node', place.node);
  if (place.actor) query.set('address', place.actor);
  if (place.hours !== 24) query.set('hours', String(place.hours));
  return `#/${place.screen}${query.size ? `?${query}` : ''}`;
}

/** `null` when the text is not one of ours. What it names may not exist any more. */
export function read(hash: string, screens: readonly string[]): Place | null {
  const [, screen, query] = /^#\/([a-z]+)(?:\?(.*))?$/.exec(hash) ?? [];
  if (!screen || !screens.includes(screen)) return null;
  const params = new URLSearchParams(query);
  const hours = Number(params.get('hours'));
  return {
    screen: screen as Screen,
    node: params.get('node'),
    actor: canonical(params.get('address') ?? '') || null,
    hours: hours === 1 || hours === 6 ? hours : 24,
  };
}

/** Moving through a list replaces the last step; going somewhere else adds one. */
/** The one way the server writes an address, or a network, whatever way it was typed. */
export function canonical(typed: string): string {
  const [address = '', ...bits] = typed.trim().split('/');
  // Dots at the end are an IPv4 address inside, which a browser writes in another way.
  if (!/^[0-9a-f:]*:[0-9a-f:]*$/i.test(address)) return typed.trim();
  try {
    return [new URL(`http:[${address}]`).hostname.slice(1, -1), ...bits].join('/');
  } catch {
    return typed.trim();
  }
}
export const isStep = (from: Place, to: Place) => from.screen !== to.screen || !from.actor !== !to.actor;
