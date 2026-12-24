/** Haldir's identifiers in plain words. An unknown identifier is shown as it is. */
import type { Layer, Status, Verdict } from './types';

const KINDS: Record<string, string> = {
  adaptive_rate_limit: 'Too many requests',
  api_key: 'Used a decoy API key',
  aws_access_key: 'Used a decoy AWS key',
  bearer_token: 'Used a decoy token',
  behaviour: 'Suspicious behaviour',
  command_injection_gadget: 'Command injection',
  credential_harvest: 'Looked for passwords',
  db_pivot: 'Tried to reach a database',
  elasticsearch: 'Fake Elasticsearch',
  hard_canary_tripped: 'Opened a decoy page',
  internal_api_decoy: 'Fake internal API',
  lateral_movement: 'Looked for other servers',
  log4shell_jndi: 'Log4Shell',
  mcp_bait_tool: 'Called a fake AI tool',
  mysql: 'Fake MySQL',
  net_pivot: 'Opened a network connection',
  not_found_probe_flood: 'Guessed missing pages',
  operator_ban_cidr: 'Banned by hand',
  path_traversal_lfi: 'Path traversal',
  php_wrapper: 'PHP wrapper',
  postgres: 'Fake PostgreSQL',
  protocol_anomaly: 'Malformed request',
  redis: 'Fake Redis',
  redis_pivot: 'Tried to reach Redis',
  response_leak: 'Leaked secret stopped',
  route: 'Opened a decoy page',
  script_probe_flood: 'Guessed missing scripts',
  semantic_nonce: 'Followed a hidden instruction',
  shellshock: 'Shellshock',
  ssh_pivot: 'Tried to enter another server',
  ssh_pub_key: 'SSH with a decoy key',
  ssrf_cloud_metadata: 'Cloud metadata request',
  ssti_template: 'Template injection',
  structural_sqli: 'SQL injection',
  sudo_enum: 'Asked for admin rights',
  syntactic_nosqli: 'NoSQL injection',
  syntactic_shell: 'Shell injection',
  syntactic_sqli: 'SQL injection',
  syntactic_ssti: 'Template injection',
  syntactic_xss: 'Script injection (XSS)',
  syntactic_xxe: 'XML entity attack',
  webshell_probe: 'Looked for a web shell',
  wp_users_decoy: 'Fake WordPress users',
  xxe_entity: 'XML entity attack',
};
export const kindWord = (kind: string) => KINDS[kind] ?? kind.replaceAll('_', ' ');

const CLASSES: Record<string, string> = {
  scanner: 'scanner', ai_agent: 'AI agent', human_attacker: 'person', benign: 'benign', unknown: 'not classified',
};
export const classWord = (name: string) => CLASSES[name] ?? name.replaceAll('_', ' ');

export const VERDICT_WORDS: Record<Verdict, string> = {
  allowed: 'allowed', seen: 'seen only', trapped: 'trapped', dropped: 'dropped',
};

export const LAYER_WORDS: Record<Layer, string> = {
  canary: 'decoy', exploit: 'exploit trap', waf: 'WAF', api_decoy: 'fake API', ssh: 'fake SSH', decoy_service: 'fake service',
  kernel: 'kernel', sentinel: 'edge sentinel', peer: 'mesh peer', operator: 'operator',
};

export const STATUS_WORDS: Record<Status, string> = {
  started: 'started, outcome not known', done: 'done', unconfirmed: 'not confirmed', failed: 'failed', skipped: 'not tried',
};
/** What the reader typed, when it is an address or a network. The dashboard process checks it properly. */
export function addressIn(text: string): string | null {
  const t = text.trim().toLowerCase();
  if (/^\d{1,3}(\.\d{1,3}){3}(\/\d{1,2})?$/.test(t)) return t.split(/[./]/).slice(0, 4).every((n) => Number(n) < 256) ? t : null;
  return /^[0-9a-f:]+(\/\d{1,3})?$/.test(t) && t.split(':').length > 2 ? t : null;
}
