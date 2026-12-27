/** Who is linked with whom, from what every node says about its peers. */
import type { Answer, Mesh, Peer } from './types';

/** The host alone, without the brackets around a number of version 6. */
export function hostOf(url: string | undefined): string {
  try {
    return new URL(url ?? '').hostname.replace(/^\[|\]$/g, '');
  } catch {
    return url ?? 'unknown';
  }
}
export function portOf(url: string | undefined): number | null {
  try {
    return Number(new URL(url ?? '').port) || 443;
  } catch {
    return null;
  }
}

export interface Member { address: string; port: number | null }
/** The nodes here that are in a mesh, with the address the others use for them. */
export function members(answers: Answer<Mesh>[]): Map<string, Member> {
  const names = new Map(answers.flatMap((a) => (a.data?.local_node_id ? [[a.data.local_node_id, a.node] as const] : [])));
  const out = new Map<string, Member>();
  for (const a of answers) {
    for (const p of a.data?.peers ?? []) {
      const name = p.node_id ? names.get(p.node_id) : undefined;
      if (name) out.set(name, { address: hostOf(p.peer_url), port: portOf(p.peer_url) });
    }
  }
  return out;
}

/** The name of a peer here, or its address. */
export const nameOf = (peer: Peer, answers: Answer<Mesh>[]) =>
  answers.find((a) => peer.node_id && a.data?.local_node_id === peer.node_id)?.node ?? hostOf(peer.peer_url);
