import { expect, test } from 'vitest';
import catalogue from '../../src/actions/catalogue.json';
import { covers } from '../src/lib/series';
import { clashes, defaultOf, parse, SECTIONS, sectionOf, show } from '../src/lib/settings';
import type { NodeView, Setting } from '../src/lib/types';
import { tried } from '../src/lib/words';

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

test('a firewall setting that does nothing says so', () => {
  expect(clashes(all, { 'waf.rate_limit_rpm': 60 }).get('waf.rate_limit_rpm')).toContain('waf.enabled is off');
  expect(clashes(all, { 'waf.rate_limit_rpm': 60, 'waf.enabled': true }).size).toBe(0);
  expect(clashes(all, { 'waf.response_dlp_enabled': true }).size).toBe(0);
});

test('a tried request is told as Haldir would treat it', () => {
  const answer = (decision: string, matched: string | null, more = {}) => tried({ decision, matched, allowlisted: false, shadow_mode: false, normalized_path: '/', client_ip: '', detail: '', ...more });
  expect(answer('tarpit', null)).toBe('allowed');
  expect(answer('tarpit', 'syntactic_sqli')).toBe('trapped');
  expect(answer('deny', 'syntactic_sqli')).toBe('dropped');
  expect(answer('allow', 'syntactic_sqli')).toBe('seen');
  expect(answer('tarpit', 'syntactic_sqli', { shadow_mode: true })).toBe('seen');
  expect(answer('tarpit', 'syntactic_sqli', { allowlisted: true })).toBe('allowed');
});

test('a node says how much of the hour it knows', () => {
  const now = 100 * 3_600_000;
  const node = (minutes: number | null) => ({ history_from: minutes === null ? null : now - minutes * 60_000 }) as NodeView;
  expect([covers(node(null), now), covers(node(59), now), covers(node(12.7), now), covers(node(0), now)]).toEqual([null, null, 720_000, 60_000]);
});
