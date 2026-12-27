import { expect, test } from 'vitest';
import catalogue from '../../src/actions/catalogue.json';
import { covers } from '../src/lib/series';
import { clashes, defaultOf, parse, SECTIONS, sectionOf, show } from '../src/lib/settings';
import type { NodeView, Setting } from '../src/lib/types';

const all = catalogue as Setting[];
const one = (name: string) => all.find((s) => s.name === name)!;

test('every setting has a section with a name', () => {
  expect(all.filter((s) => !(sectionOf(s.name) in SECTIONS))).toEqual([]);
});

test('what is typed becomes a value or a reason', () => {
  const rpm = one('waf.rate_limit_rpm');
  expect(parse(rpm, ' 1_200 ')).toEqual({ value: 1200 });
  expect(parse(rpm, '')).toEqual({ value: null });
  expect(parse(rpm, '1.5')).toHaveProperty('wrong');
  expect(parse(rpm, 'many')).toHaveProperty('wrong');
  expect(parse({ ...rpm, min: 5, max: 9 }, '4')).toEqual({ wrong: 'Not below 5.' });
  expect(parse({ ...rpm, min: 5, max: 9 }, '10')).toEqual({ wrong: 'Not above 9.' });
  expect(parse(one('tetragon.canary_path_prefixes'), '/a\n\n /b ')).toEqual({ value: ['/a', '/b'] });
  expect([show(null), show([]), show(true), show(0), show('')]).toEqual(['not set', 'empty', 'on', '0', 'empty']);
});

test('a default can depend on another setting', () => {
  expect(defaultOf(one('shadow_mode'), {})).toBe(false);
  expect(defaultOf(one('shadow_mode'), { mode: 'forward_auth' })).toBe(true);
});

test('settings that do not go together are named', () => {
  expect(clashes(all, {}).size).toBe(0);
  const wrong = clashes(all, { 'decoy_services.enabled': true, 'enforce.alert_webhook_url': 'x', 'storage.max_event_rows': 10 });
  expect([...wrong.keys()].sort()).toEqual(['decoy_services.enabled', 'enforce.alert_format', 'storage.max_event_rows']);
});

test('a node says how much of the hour it knows', () => {
  const now = 100 * 3_600_000;
  const node = (minutes: number | null) => ({ history_from: minutes === null ? null : now - minutes * 60_000 }) as NodeView;
  expect([covers(node(null), now), covers(node(59), now), covers(node(12.7), now), covers(node(0), now)]).toEqual([null, null, 720_000, 60_000]);
});
