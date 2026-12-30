import { beforeEach, expect, test, vi } from 'vitest';

/** What the node has, and what holds its answer back. */
let node: { text: string; base: string };
let wait: Promise<void>;
vi.stubGlobal('addEventListener', () => {});
vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {} });
vi.stubGlobal('fetch', async () => {
  const now = { ...node, values: {}, problem: null };
  await wait;
  return new Response(JSON.stringify(now));
});
const { Draft } = await import('../src/lib/drafts.svelte');

let draft: InstanceType<typeof Draft>;
beforeEach(async () => {
  node = { text: 'one\n', base: '1' };
  wait = Promise.resolve();
  draft = new Draft('aurora');
  await draft.read();
});

test('a change made elsewhere is shown, unless something was typed', async () => {
  node = { text: 'two\n', base: '2' };
  await draft.refresh();
  expect([draft.text, draft.changed]).toEqual(['two\n', false]);

  draft.text = 'mine\n';
  node = { text: 'three\n', base: '3' };
  await draft.refresh();
  expect([draft.text, draft.outdated]).toEqual(['mine\n', true]);
  // Applied, it is refused: the node looks at what it was made on.
  expect(draft.file?.base).toBe('2');

  await draft.read();
  expect([draft.text, draft.changed, draft.outdated]).toEqual(['three\n', false, false]);
});

test('typing while the file is on its way does not undo what it brings', async () => {
  let arrive = () => {};
  wait = new Promise((resolve) => (arrive = resolve));
  node = { text: 'two\n', base: '2' };
  const reading = draft.refresh();
  draft.text = 'one and more\n';
  arrive();
  await reading;
  expect([draft.text, draft.outdated, draft.file?.base]).toEqual(['one and more\n', true, '1']);
});

test('a change that reached the node is not waiting any more, whatever the answer was', async () => {
  draft.text = draft.tried = 'mine\n';
  node = { text: 'mine\n', base: '2' };
  await draft.refresh();
  expect([draft.changed, draft.outdated, draft.file?.base]).toEqual([false, false, '2']);
});

test('typing goes on after a change was applied', async () => {
  draft.text = draft.tried = 'mine\n';
  node = { text: 'mine\n', base: '2' };
  draft.text = 'mine and more\n';
  await draft.refresh();
  expect([draft.text, draft.changed, draft.outdated, draft.file?.base]).toEqual(['mine and more\n', true, false, '2']);
});

test('a setting that could not be changed says so', async () => {
  expect(await draft.set({ mode: 'inline' })).toBe(true);
  vi.stubGlobal('fetch', async () => new Response('{"error":"No."}', { status: 500 }));
  expect([await draft.set({ mode: 'standalone' }), draft.error]).toEqual([false, 'No.']);
});
