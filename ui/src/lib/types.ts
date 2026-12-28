/** Mirrors `src/model.rs` and `src/query.rs`. */
export type Verdict = 'allowed' | 'seen' | 'trapped' | 'dropped';
export type Layer =
  | 'canary' | 'exploit' | 'waf' | 'api_decoy' | 'ssh' | 'decoy_service' | 'kernel' | 'sentinel' | 'peer' | 'operator';

export interface ThreatEvent {
  id: number; ts: number; node: string; verdict: Verdict; ip: string | null; actor: string; class: string;
  layer: Layer; kind: string; path: string | null; offense: number | null; canary: string | null;
  count: number; method: string | null; clue: string | null;
}
export interface Counts { trapped: number; dropped: number; seen: number }
export interface NodeView {
  id: string; link: 'connecting' | 'live' | 'stale' | 'error'; error: string | null; last_seen: number | null;
  version: string | null; mode: string | null; shadow: boolean | null; supported: boolean; stopped: boolean; hangs: boolean; service_since: number | null;
  landlock: boolean | null; dead_letters: number | null; bans: number | null; allowed_total: number | null; refused_total: number | null; trouble: Record<string, number>; maze_pages: number | null;
  live_events: boolean; log_refused: boolean; history_from: number | null; unread: boolean; clock_ahead: number | null; same: string | null; peers: string[]; allowlist: string[]; hour: Counts;
  broken: string | null; disk: { free: number; low: boolean } | null; crashes: number;
}
export interface Snapshot { demo: boolean; version: string; now: number; nodes: NodeView[]; events: ThreatEvent[] }
export interface Ban { node: string; kind: string; target: string; session: string | null; /** Seen: an order that Haldir only passes on. */ verdict: 'trapped' | 'dropped' | 'seen'; expires: number | null }
export interface NodeSeries { covered: [number, number] | null; trapped: number[]; dropped: number[]; seen: number[] }
export interface Series { from: number; to: number; bucket_ms: number; nodes: Record<string, NodeSeries> }
export interface FlowLink { kind: string; layer: Layer; node: string; verdict: Verdict; count: number }
export interface Attacker {
  actor: string; class: string; nodes: Record<string, number>; count: number; last: number;
  median_gap_ms: number | null; gaps: [number, Verdict][]; sampled: boolean;
}
export interface Attackers { total: number; attackers: Attacker[] }
export interface Actor {
  actor: string; class: string; nodes: string[]; first: number; last: number; count: number;
  median_gap_ms: number | null; canaries: string[]; events: ThreatEvent[]; bans: Ban[];
}
export interface TrappedAgent {
  actor: string; class: string; places: { node: string; until: number | null }[]; caught: ThreatEvent | null; count: number; layers: Layer[];
}
export interface Trapped { total: number; ai_agents: number; next: number | null; agents: TrappedAgent[]; missing: string[] }
export interface Answer<T> { node: string; ok: boolean; error: string | null; data: T | null }
/** Attacks that Haldir recognised as one plan, across its parts. */
export interface Campaign {
  campaign_id: string; severity: string; actor_ips: string[]; layers: string[]; stages: string[];
  event_count: number; first_seen_ms: number; last_seen_ms: number; summary: string;
}
export interface Canary { id_hex: string; kind: string; source: string; status: string; created_at_ms: number }
export interface Peer {
  peer_url?: string; node_id?: string | null; reachable?: boolean; latency_ms?: number | null; peer_cert_days_remaining?: number | null; error?: string | null;
}
export interface Mesh { healthy: boolean; local_node_id?: string; local_cert_days_remaining: number | null; peers: Peer[] }
export interface MeshStart { tool: string | null; problem: string | null; addresses: Record<string, string[]> }
export interface Delivery { id: number; kind: string | null; target: string | null; attempts: number; why: string; ts: number }
export interface Doctor { healthy: boolean; checks: { name: string; status: string; detail: string }[] }
export interface CheckResult { decision: string; normalized_path: string; client_ip: string; allowlisted: boolean; shadow_mode: boolean; matched: string | null; detail: string }

/** What the kernel does with intruders, and why it cannot. */
export interface Kernel { mode: 'report' | 'stop' | null; file: boolean; stuck: boolean; problem: string | null; deaf: string | null; install: boolean; remove: boolean }
/** Mirrors `src/actions` and `src/lookup.rs`. */
export type Action =
  | { do: 'lift'; target: string; mesh?: boolean; inside?: boolean } | { do: 'ban'; target: string; secs: number }
  | { do: 'allow' | 'disallow'; target: string }
  | { do: 'retry_deliveries' | 'test_alert' | 'observe' | 'enforce' | 'reload' | 'restart' | 'update' | 'rollback' }
  | { do: 'new_canary'; kind: string } | { do: 'revoke_canary'; id: string } | { do: 'plant'; place: string }
  | { do: 'kernel'; watch: 'report' | 'stop' | 'off' }
  | { do: 'tetragon'; install: boolean }
  | { do: 'configure'; text: string; base: string }
  | { do: 'link'; members: { node: string; address: string }[]; port: number } | { do: 'unlink'; node: string; address: string };
export type SettingValue = string | number | boolean | null | (string | number)[];
/** Mirrors `src/actions/catalogue.rs` and `src/api/settings.rs`. */
export interface Setting {
  name: string; type: 'boolean' | 'integer' | 'number' | 'string' | 'enum' | 'list'; default?: SettingValue; choices?: string[];
  min?: number; max?: number; since?: string; restart: boolean; secret: boolean; help: string;
}
export interface Form { text: string; values: Record<string, SettingValue> | null; problem: string | null }
export interface ConfigFile extends Form { base: string; crlf?: boolean }
export type DiffLine = [' ' | '-' | '+', string] | null;
export interface Step { node: string; effects: string[]; warnings: string[]; problem: string | null; diff: DiffLine[] }
export interface Plan { id: string; title: string; valid_secs: number; steps: Step[] }
export type Status = 'started' | 'done' | 'unconfirmed' | 'failed' | 'skipped';
export interface Outcome { node: string; status: Status; text: string; bait?: string }
export interface Activity { ts: number; title: string; node: string; status: Status; text: string }
export interface Place { node: string; live: boolean; bans: Ban[]; inside: number; exempt: string | null; stopped: ThreatEvent | null; since: number | null }
export interface Lookup { target: string; places: Place[] }

/** Mirrors `src/api/setup.rs` and `src/api/alerts.rs`. */
export interface NodeConfig { host: string; config: string | null; binary: string | null; user: string | null; service: string | null }
export interface Hosts { hosts: string[]; configured: string[]; nodes: NodeConfig[]; problem: string | null }
export interface Probe { ok: boolean; version: string | null; mode: string | null; shadow: boolean | null; error: string | null }
export interface AlertSettings {
  webhook: string | null; desktop: boolean; attacks: boolean; versions: boolean; installed: boolean; running: boolean; outdated: boolean; waiting: number;
  failed: { at: number; why: string; lost: boolean } | null;
}
