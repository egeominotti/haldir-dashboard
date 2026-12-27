import { expect, test } from 'vitest';
import { hostOf, members, nameOf } from '../src/lib/mesh';
import type { Answer, Mesh } from '../src/lib/types';

const says = (node: string, id: string, peers: Mesh['peers']): Answer<Mesh> => ({
  node, ok: true, error: null, data: { healthy: true, local_node_id: id, local_cert_days_remaining: 90, peers },
});

test('peers are known by the name they have here', () => {
  const [a, b, away] = [
    { peer_url: 'https://192.0.2.2:9092', node_id: 'b1' },
    { peer_url: 'https://[2001:db8::1]:9092/x', node_id: 'a1' },
    { peer_url: 'https://192.0.2.9:9092', node_id: null },
  ];
  const all = [says('aurora', 'a1', [a, away]), says('borea', 'b1', [b])];
  expect([...members(all)]).toEqual([['borea', { address: '192.0.2.2', port: 9092 }], ['aurora', { address: '2001:db8::1', port: 9092 }]]);
  expect([a, b, away].map((p) => nameOf(p, all))).toEqual(['borea', 'aurora', '192.0.2.9']);
  expect(hostOf('rubbish')).toBe('rubbish');
});
