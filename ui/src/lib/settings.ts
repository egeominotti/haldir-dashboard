/** What the form knows about the settings of Haldir beyond the list itself. */
import type { Setting, SettingValue } from './types';

export type Values = Record<string, SettingValue>;
export const SECTIONS: Record<string, string> = {
  '': 'General', http: 'Web', waf: 'Attack rules', ssh: 'Fake SSH', canary: 'Decoys', decoy_services: 'Fake services', classifier: 'Visitor timing',
  enforce: 'Blocking and alerts', storage: 'Storage', observability: 'Logs and metrics', llm: 'Language model', router: 'Model choice', sentinel: 'Sentinel', tetragon: 'Kernel (Tetragon)',
};
export const sectionOf = (name: string) => (name.includes('.') ? name.slice(0, name.indexOf('.')) : '');
export const keyOf = (name: string) => name.slice(name.indexOf('.') + 1);

/** The value Haldir uses when a setting is not in the file. */
export function defaultOf(s: Setting, values: Values): SettingValue {
  if (s.name === 'shadow_mode') return (values['mode'] ?? 'standalone') !== 'standalone';
  return s.default ?? null;
}

export function show(value: SettingValue): string {
  if (value === null) return 'not set';
  if (Array.isArray(value)) return value.length ? value.join(', ') : 'empty';
  if (typeof value === 'boolean') return value ? 'on' : 'off';
  return value === '' ? 'empty' : String(value);
}

/** Turns what was typed into a value, or says what is wrong. An empty field means the default. */
export function parse(s: Setting, typed: string): { value: SettingValue } | { wrong: string } {
  const text = typed.trim();
  if (s.type === 'list') return { value: text ? text.split('\n').map((l) => l.trim()).filter(Boolean) : [] };
  if (!text) return { value: null };
  if (s.type !== 'integer' && s.type !== 'number') return { value: text };
  const n = Number(text.replaceAll('_', ''));
  if (!Number.isFinite(n)) return { wrong: 'This has to be a number.' };
  if (s.type === 'integer' && !Number.isSafeInteger(n)) return { wrong: 'This has to be a whole number.' };
  if (s.min != null && n < s.min) return { wrong: `Not below ${s.min}.` };
  if (s.max != null && n > s.max) return { wrong: `Not above ${s.max}.` };
  return { value: n };
}

/** Settings that Haldir would refuse together, or that do nothing alone. Haldir has the last word. */
export function clashes(all: Setting[], values: Values): Map<string, string> {
  const out = new Map<string, string>();
  const byName = new Map(all.map((s) => [s.name, s]));
  const at = (name: string) => values[name] ?? (byName.has(name) ? defaultOf(byName.get(name)!, values) : null);
  const n = (name: string) => Number(at(name) ?? NaN);
  const say = (name: string, when: boolean, text: string) => { if (when) out.set(name, text); };
  say('storage.max_event_rows', n('storage.max_event_rows') > 0 && n('storage.max_event_rows') < 1000, 'Either 0, which means no limit, or at least 1000.');
  say('classifier.max_ttl_secs', ['classifier.block_ttl_secs', 'classifier.tarpit_ttl_secs'].some((t) => n(t) > n('classifier.max_ttl_secs')), 'Not below block_ttl_secs or tarpit_ttl_secs.');
  say('enforce.outbox_max_backoff_ms', n('enforce.outbox_max_backoff_ms') < n('enforce.outbox_initial_backoff_ms'), 'Not below the first wait.');
  say('enforce.alert_format', Boolean(at('enforce.alert_webhook_url') ?? at('enforce.alert_webhook_url_env')) && !at('enforce.alert_format'), 'Needed as soon as an alert address is set.');
  say('sentinel.shadow_threshold', n('sentinel.shadow_threshold') > n('sentinel.tarpit_threshold'), 'Not above tarpit_threshold.');
  say('decoy_services.enabled', at('decoy_services.enabled') === true && !['redis', 'mysql', 'postgres', 'elasticsearch'].some((s) => at(`decoy_services.${s}_listen_addr`)), 'None of them has an address yet, so none runs.');
  say('http.enable_http3', at('http.enable_http3') === true && !(at('http.tls_cert_path') && at('http.tls_key_path')), 'HTTP/3 needs tls_cert_path and tls_key_path.');
  say('enforce.firewall_dry_run', at('enforce.firewall_backend') !== 'none' && at('enforce.firewall_dry_run') === true, 'With this on, the firewall is not changed.');
  // Only what somebody set: all the others are off as well.
  for (const name of Object.keys(values)) {
    const free = name === 'waf.enabled' || name.startsWith('waf.response_dlp_');
    say(name, name.startsWith('waf.') && !free && values[name] != null && at('waf.enabled') === false && !out.has(name), 'Does nothing while waf.enabled is off.');
  }
  return out;
}
