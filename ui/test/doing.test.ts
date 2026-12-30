import { beforeEach, expect, test, vi } from 'vitest';

/** What the server says next, by path. */
let answers: Record<string, () => Response>;
vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} });
vi.stubGlobal('document', { activeElement: null });
vi.stubGlobal('matchMedia', () => ({ matches: false }));
vi.stubGlobal('fetch', async (path: string) => answers[path.split('/').at(-1)!]!());
const { Deed } = await import('../src/lib/doing.svelte');

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });
const plan = { id: '1', title: 'Restart', valid_secs: 120, steps: [{ node: 'aurora', effects: [], warnings: [], problem: null, diff: [] }] };
let deed: InstanceType<typeof Deed>;
beforeEach(async () => {
  answers = { prepare: () => json(plan) };
  deed = new Deed({ do: 'restart' });
  await deed.choose(['aurora']);
});

test('a confirmation that was refused has to be prepared again', async () => {
  expect([deed.ready.length, deed.expired]).toEqual([1, false]);
  answers.run = () => json({ error: 'This confirmation expired or was already used. Start again.' }, 409);
  await deed.run();
  expect([deed.lost, deed.expired]).toEqual([false, true]);
  await deed.choose(deed.nodes);
  expect([deed.error, deed.expired, deed.ready.length]).toEqual([null, false, 1]);
});

test('what could not be prepared can be tried again, unless it was wrong', async () => {
  answers.prepare = () => json({ error: 'Something failed.' }, 500);
  await deed.choose(['aurora']);
  expect(deed.expired).toBe(true);
  answers.prepare = () => json({ error: 'This is not an address.' }, 400);
  await deed.choose(['aurora']);
  expect([deed.error, deed.expired]).toEqual(['This is not an address.', false]);
});

test('an answer that never came is not repeated', async () => {
  answers.run = () => { throw new TypeError('network'); };
  await deed.run();
  expect([deed.lost, deed.expired]).toEqual([true, false]);
});
