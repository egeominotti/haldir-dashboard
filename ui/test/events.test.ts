import { expect, test } from 'vitest';
import { isAfter, merge, within } from '../src/lib/events';
import type { ThreatEvent } from '../src/lib/types';
import { named } from '../src/lib/words';

const event = (id: number, ts: number, verdict = 'trapped') => ({ id, ts, verdict }) as ThreatEvent;
const ids = (rows: ThreatEvent[]) => rows.map((e) => e.id);

test('new events go on top, late ones in their place', () => {
  const rows = [event(2, 20), event(1, 10)];
  expect(ids(merge(rows, [event(3, 30), event(4, 40)]))).toEqual([4, 3, 2, 1]);
  expect(ids(merge(rows, [event(3, 15)]))).toEqual([2, 3, 1]);
});

test('an old threat waits for the page it belongs to', () => {
  // A list that shows the newest two of many.
  const rows = [event(9, 90), event(8, 80)];
  const old = event(12, 30);
  expect(ids(merge(rows, within(rows, [old, event(11, 85)], true)))).toEqual([9, 11, 8]);
  expect(ids(merge(rows, within(rows, [old], false))), 'the list is complete').toEqual([9, 8, 12]);
  expect(ids(within([], [old], true))).toEqual([12]);
  expect([isAfter(event(1, 80), rows[1]!), isAfter(event(9, 80), rows[1]!)]).toEqual([true, false]);
});

test('an event told again is not repeated', () => {
  const rows = merge([event(2, 20), event(1, 10)], [event(1, 10, 'dropped')]);
  expect(ids(rows)).toEqual([2, 1]);
  expect(rows[1]!.verdict).toBe('dropped');
});

test('the words on the page can be searched', () => {
  expect(named('SQL injection')).toEqual(expect.arrayContaining(['sqli', 'syntactic_sqli', 'structural_sqli', 'syntactic_nosqli']));
  expect(named('ai agent')).toEqual(['ai_agent']);
  expect(named(' ')).toEqual([]);
});
