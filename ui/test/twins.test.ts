import { expect, it } from 'vitest';
import type { NodeView } from '../src/lib/types';
import { twins } from '../src/lib/words';

const node = (id: string, same: string | null) => ({ id, same }) as NodeView;

it('names the other nodes that are the same Haldir', () => {
  const [web, alias, other, mac, old] = [node('web', 'a1'), node('web.example.org', 'a1'), node('db', 'b2'), node('mac', null), node('old', null)] as const;
  const all = [web, alias, other, mac, old];
  expect(twins(web, all)).toEqual(['web.example.org']);
  expect(twins(other, all)).toEqual([]);
  // Unknown is not the same as unknown.
  expect(twins(mac, all)).toEqual([]);
});
