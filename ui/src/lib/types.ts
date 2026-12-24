/** Mirrors `src/model.rs` and `src/query.rs`. */
export type Verdict = 'allowed' | 'seen' | 'trapped' | 'dropped';
export type Layer =
  | 'canary' | 'exploit' | 'waf' | 'api_decoy' | 'ssh' | 'decoy_service' | 'kernel' | 'sentinel' | 'peer' | 'operator';

export interface ThreatEvent {
  id: number; ts: number; node: string; verdict: Verdict; ip: string | null; actor: string; class: string;
  layer: Layer; kind: string; path: string | null; offense: number | null; canary: string | null;
}
export interface Counts { trapped: number; dropped: number; seen: number }
export interface NodeView {
  id: string; link: 'connecting' | 'live' | 'stale' | 'error'; error: string | null; last_seen: number | null;
  version: string | null; mode: string | null; shadow: boolean | null; supported: boolean; stopped: boolean; service_since: number | null;
  landlock: boolean | null; dead_letters: number | null; bans: number | null; allowed_total: number | null; maze_pages: number | null;
  live_events: boolean; history_from: number | null; peers: string[]; allowlist: string[]; hour: Counts;
}
export interface Snapshot { demo: boolean; version: string; now: number; nodes: NodeView[]; events: ThreatEvent[] }
export interface Ban { node: string; kind: string; target: string; session: string | null; verdict: 'trapped' | 'dropped'; expires: number | null }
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
export interface Trapped { total: number; agents: TrappedAgent[]; missing: string[] }
export interface Answer<T> { node: string; ok: boolean; error: string | null; data: T | null }
export interface Canary { id_hex: string; kind: string; source: string; status: string; created_at_ms: number }
export interface Peer {
  peer_url?: string; reachable?: boolean; latency_ms?: number | null; peer_cert_days_remaining?: number | null; error?: string | null;
}
export interface Mesh { healthy: boolean; local_cert_days_remaining: number | null; peers: Peer[] }
export interface Doctor { healthy: boolean; checks: { name: string; status: string; detail: string }[] }
export interface CheckResult { decision: string; normalized_path: string; client_ip: string; allowlisted: boolean; shadow_mode: boolean; matched: string | null; detail: string }

/** Mirrors `src/actions` and `src/lookup.rs`. */
export type Action =
  | { do: 'lift'; target: string; mesh?: boolean } | { do: 'ban'; target: string; secs: number }
  | { do: 'allow' | 'disallow'; target: string }
  | { do: 'retry_deliveries' | 'test_alert' | 'observe' | 'enforce' | 'reload' | 'restart' | 'update' | 'rollback' }
  | { do: 'new_canary'; kind: string } | { do: 'revoke_canary'; id: string }
  | { do: 'configure'; text: string; base: string };
export type DiffLine = [' ' | '-' | '+', string] | null;
export interface Step { node: string; effects: string[]; warnings: string[]; problem: string | null; diff: DiffLine[] }
export interface Plan { id: string; title: string; valid_secs: number; steps: Step[] }
export type Status = 'started' | 'done' | 'unconfirmed' | 'failed' | 'skipped';
export interface Outcome { node: string; status: Status; text: string; bait?: string }
export interface Activity { ts: number; title: string; node: string; status: Status; text: string }
export interface Place { node: string; live: boolean; bans: Ban[]; exempt: string | null; stopped: ThreatEvent | null; since: number | null }
export interface Lookup { target: string; places: Place[] }
