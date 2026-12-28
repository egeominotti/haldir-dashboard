/** Haldir's identifiers in plain words. An unknown identifier is shown as it is. */
import type { Ban, CheckResult, Layer, NodeView, Status, Verdict } from './types';

const KINDS: Record<string, string> = {
  adaptive_rate_limit: 'Too many requests',
  anti_privesc: 'Tried to become root',
  api_key: 'Used a decoy API key',
  aws_access_key: 'Used a decoy AWS key',
  bearer_token: 'Used a decoy token',
  behaviour: 'Suspicious behaviour',
  command_injection_gadget: 'Command injection',
  credential_harvest: 'Looked for passwords',
  db_pivot: 'Tried to reach a database',
  elasticsearch: 'Fake Elasticsearch',
  hard_canary_tripped: 'Used a decoy',
  internal_api_decoy: 'Fake internal API',
  kernel_connect: 'A program connected outside',
  kernel_exec: 'A web program started another',
  kernel_file: 'A program opened a guarded file',
  kernel_memory: 'A program ran code from memory',
  kernel_ptrace: 'A program looked into another',
  kernel_root: 'A program tried to become root',
  kernel_trip: 'Reported by the kernel',
  lateral_movement: 'Looked for other servers',
  lfi: 'Path traversal',
  log4shell_jndi: 'Log4Shell',
  login_brute_force: 'Guessed passwords',
  mcp_bait_tool: 'Called a fake AI tool',
  mysql: 'Fake MySQL',
  net_pivot: 'Opened a network connection',
  not_found_probe_flood: 'Guessed missing pages',
  operator_ban_cidr: 'Blocked by hand',
  path_traversal_lfi: 'Path traversal',
  php_wrapper: 'PHP wrapper',
  postgres: 'Fake PostgreSQL',
  protocol_anomaly: 'Malformed request',
  rce: 'Remote command',
  redis: 'Fake Redis',
  redis_pivot: 'Tried to reach Redis',
  response_leak: 'Secret in an answer',
  rfi: 'Remote file inclusion',
  route: 'Opened a decoy page',
  scanner: 'Scanning tool',
  script_probe_flood: 'Guessed missing scripts',
  secret_file_probe: 'Looked for secret files',
  semantic_nonce: 'Followed a hidden instruction',
  shellshock: 'Shellshock',
  sqli: 'SQL injection',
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
  waf_alert: 'Reported by the proxy',
  webshell_probe: 'Looked for a web shell',
  wp_users_decoy: 'Fake WordPress users',
  xss: 'Script injection (XSS)',
  xxe_entity: 'XML entity attack',
};
/** A name can come from a node: `toString` must not find what every object has. */
const word = (words: Record<string, string>, name: string) => (Object.hasOwn(words, name) ? words[name]! : name.replaceAll('_', ' '));
export const kindWord = (kind: string) => word(KINDS, kind);

const CLASSES: Record<string, string> = {
  scanner: 'scanner', ai_agent: 'AI agent', human_attacker: 'person', benign: 'benign', unknown: 'not classified',
};
export const classWord = (name: string) => word(CLASSES, name);
/** Haldir's identifiers for what the page calls like `text`. Raw identifiers are found without help. */
export function named(text: string): string[] {
  const q = text.trim().toLowerCase();
  if (!q) return [];
  return Object.entries({ ...KINDS, ...CLASSES }).filter(([, word]) => word.toLowerCase().includes(q)).map(([id]) => id);
}

/** What leaked, when an answer of the site held a secret. Other clues are Haldir's own names. */
const CLUES: Record<string, string> = {
  unix_passwd: 'the list of users of the server', unix_shadow: 'password hashes', private_key_pem: 'a private key', app_config_secret: 'a secret from a configuration file',
  proc_environ: 'environment variables', command_output: 'the output of a command',
};
export const clueWord = (clue: string) => (Object.hasOwn(CLUES, clue) ? CLUES[clue]! : null);

/** Counters of Haldir that should be zero. */
const TROUBLE: Record<string, string> = {
  haldir_inline_fail_open_total: 'requests let through without a look, because Haldir was too slow',
  haldir_inline_shed_total: 'requests turned away because Haldir was full',
  haldir_inline_shed_per_ip_total: 'requests turned away because one address sent too many at once',
  haldir_http_connections_shed_total: 'connections refused because there were too many',
  haldir_http_connections_shed_per_ip_total: 'connections refused because one address opened too many',
  haldir_tarpit_shed_total: 'attackers not slowed down because the tarpit was full',
  haldir_ssh_sessions_shed_total: 'visitors of the fake SSH turned away because it was full',
  haldir_persist_dropped_total: 'events not saved in its database',
  haldir_sentinel_events_dropped_total: 'events the edge sentinel did not take',
  haldir_ingest_auth_failed_total: 'reports refused: a wrong secret, or a clock that is wrong by minutes',
  haldir_peer_sync_revoked_rejected_total: 'messages refused from revoked peers',
  haldir_enforcer_deliveries_total: 'attempts to pass on a block that failed',
  haldir_enforcer_releases_total: 'attempts to lift a block elsewhere that failed',
};
export const troubleWord = (name: string) => word(TROUBLE, name);

/** Parts of Haldir, as its report on campaigns calls them. */
const PARTS: Record<string, string> = {
  http_canary: 'decoy', zero_rule_waf: 'WAF', internal_api_decoy: 'fake API', ssh_honeypot: 'fake SSH', decoy_service: 'fake service', edge_sentinel: 'edge sentinel', kernel_tetragon: 'kernel',
};
export const partWord = (name: string) => word(PARTS, name);
const STAGES: Record<string, string> = {
  recon: 'looked around', exploitation: 'attacked', credential_harvest: 'went for passwords', lateral_movement: 'tried other servers', kernel_post_exploit: 'ran something on the server',
};
export const stageWord = (name: string) => word(STAGES, name);

/** What a node does with a threat. */
export const stance = (shadow: boolean | null | undefined) =>
  shadow === true ? 'observing' : shadow === false ? 'enforcing' : 'mode not known';

/** What Haldir does with a request that was only tried. Its answer names a decision also when nothing matches. */
export function tried(result: CheckResult | null): Verdict {
  if (!result || result.allowlisted || !result.matched) return 'allowed';
  if (result.shadow_mode || result.decision === 'allow') return 'seen';
  return result.decision === 'tarpit' ? 'trapped' : 'dropped';
}

export const VERDICT_WORDS: Record<Verdict, string> = {
  allowed: 'allowed', seen: 'seen only', trapped: 'trapped', dropped: 'dropped',
};

export const banWord = (b: Ban) => (b.verdict === 'seen' ? 'isolation ordered' : VERDICT_WORDS[b.verdict]);
export const ORDERED = 'Haldir orders this isolation but cannot carry it out. The program that receives its webhook has to: enforce.webhook_url in Config.';

export const LAYER_WORDS: Record<Layer, string> = {
  canary: 'decoy', exploit: 'exploit trap', waf: 'WAF', api_decoy: 'fake API', ssh: 'fake SSH', decoy_service: 'fake service',
  kernel: 'kernel', sentinel: 'edge sentinel', peer: 'mesh peer', operator: 'operator',
};

export const STATUS_WORDS: Record<Status, string> = {
  started: 'started, outcome not known', done: 'done', unconfirmed: 'not confirmed', failed: 'failed', skipped: 'not tried',
};
/** What the reader typed, when it is an address or a network. The dashboard process checks it properly. */
export function addressIn(text: string): string | null {
  const t = text.trim().toLowerCase().replace(/^::ffff:(?=\d+\.)/, '');
  if (/^\d{1,3}(\.\d{1,3}){3}(\/\d{1,2})?$/.test(t)) return t.split(/[./]/).slice(0, 4).every((n) => Number(n) < 256) ? t : null;
  return /^[0-9a-f:]+(\/\d{1,3})?$/.test(t) && t.split(':').length > 2 ? t : null;
}

/** The other names of the same Haldir. Everything it sees is counted once for each. */
export const twins = (node: NodeView, nodes: NodeView[]) => (node.same ? nodes.filter((n) => n.same === node.same && n.id !== node.id).map((n) => n.id) : []);
