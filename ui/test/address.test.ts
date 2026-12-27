import { expect, test } from 'vitest';
import { canonical, isStep, read, write, type Place } from '../src/lib/address';

const screens = ['fleet', 'threats', 'bans'];
const place: Place = { screen: 'threats', node: 'aurora', actor: '2001:db8::1', hours: 6 };

test('an address survives a round trip', () => {
  expect(read(write(place), screens)).toEqual(place);
  const plain: Place = { screen: 'fleet', node: null, actor: null, hours: 24 };
  expect(write(plain)).toBe('#/fleet');
  expect(read('#/fleet', screens)).toEqual(plain);
});

test('anything else is ignored', () => {
  for (const text of ['', '#', '#code=abc', '#/nowhere', '#/Bans', '#/bans/x']) expect(read(text, screens)).toBeNull();
  expect(read('#/bans?hours=7', screens)?.hours).toBe(24);
});

test('only going somewhere else adds a step for the back button', () => {
  expect(isStep(place, { ...place, actor: '192.0.2.1' })).toBe(false);
  expect(isStep(place, { ...place, actor: null })).toBe(true);
  expect(isStep(place, { ...place, screen: 'bans' })).toBe(true);
});

test('an address has one spelling', () => {
  expect(canonical(' 2001:DB8:0:0::D4 ')).toBe('2001:db8::d4');
  expect(canonical('2001:DB8::/32')).toBe('2001:db8::/32');
  for (const same of ['203.0.113.9', '::ffff:192.0.2.1', 'aurora', 'a:b', 'spiffe://x/y']) expect(canonical(same)).toBe(same);
});
