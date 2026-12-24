# Haldir Dashboard: design

Date: 2026-12-24. Status: approved, with richer charts. Checked against the Haldir v0.3.6 source.

Look and behaviour: open [`docs/design/mockup.html`](../../design/mockup.html) in a browser (throwaway draft, invented data).

> This repository is public. Names, addresses and configuration of real servers never appear in it.

## 1. Goal

A local web interface to watch and run a whole Haldir fleet from one place: nodes, threats, attackers, bans, canaries, mesh, configuration, updates.

**Decided by the owner:** full control of Haldir, Rust + Svelte, three stages, very high efficiency, a crafted and non-generic interface, a simple installer that works, everything in English.

**Assumed:** one person uses it, on their own computer (macOS or Linux), with SSH access to the nodes already set up.

**It succeeds if:**

- one command installs it and the first node shows up without editing a file by hand;
- every number opens the events behind it;
- daily operations need no terminal;
- no action runs before showing its node, effect and duration.

**Out of scope:** access from the internet, multiple users, a native app, changes to Haldir's own code, changes to reverse proxies (Caddy, nginx and others), a history store separate from the nodes, and installing Haldir on a server that does not have it yet.

## 2. Architecture

```text
browser ──HTTP + SSE on 127.0.0.1──> haldir-dashboard ──SSH──> node: admin API on loopback
                                     (one Rust binary)         node: haldir commands, systemctl
                                                               node: audit.jsonl
```

One Rust binary (`tokio`, `axum`) with the Svelte 5 interface embedded. Nothing is installed on the nodes and no port is opened.

| Module | Job | Depends on |
|---|---|---|
| `transport` | SSH connections, admin API forwarding, running commands | system `ssh` |
| `collector` | Reads metrics, bans, events and health of one node | `transport` |
| `state` | Fleet state in memory, computes differences | nothing |
| `actions` | Prepares, runs, verifies and records actions | `transport`, `state` |
| `api` | HTTP, SSE, session, static files | `state`, `actions` |
| `ui/` | Svelte 5 + TypeScript + Vite | `api` |

### Connecting to nodes

- System `ssh` is used, so `~/.ssh/config`, keys and agent work as they are. One shared connection per node (`ControlMaster`) with `BatchMode=yes`. Host key checking is never disabled.
- The node's admin API is forwarded to a local Unix socket in a `0700` directory, not to a TCP port.
- The dashboard sits in the middle because Haldir refuses admin requests that carry `Origin` or come from other sites. That protection stays as it is.
- When a connection drops, retries back off from 1 to 60 seconds, per node, without affecting the others.

### Data

| Data | Source | How often |
|---|---|---|
| Metrics | `GET /metrics` | 2 s while the page is visible, 30 s when hidden |
| Active bans | `GET /_haldir/admin/bans` | 5 s; the browser receives differences only |
| Events | `audit.jsonl`, followed | live |
| Timelines and campaigns | `haldir report` as JSON | when a screen needs them |
| Health | `haldir status --json`, `haldir doctor --json`, `systemctl show` | on connect and on request |
| Mesh | `haldir peer status --json` | on connect and on request |

- If `audit.jsonl` is not configured, events come from `haldir report` and the screen says they are not live.
- Haldir's counters survive restarts. The dashboard shows change over the chosen period, never a lifetime total presented as today's.
- At most 50,000 events are kept in memory across the fleet, oldest out first. Older ones are read from the node.
- The browser gets one initial state over SSE, then differences.

## 3. Installer

```bash
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh
haldir-dashboard
```

`install.sh` is POSIX `sh`, under 150 lines, with no `sudo` and no questions:

1. detects the system: macOS arm64/x64, Linux arm64/x64 (static binary); anything else stops with a clear message;
2. downloads the archive and `SHA256SUMS` to a temporary directory;
3. verifies the checksum; if it is missing or different it stops, with no way to skip;
4. runs `--version` on the downloaded binary, then atomically replaces the one in `~/.haldir/bin`, the directory Haldir already uses;
5. prints the command to run. If the directory is not on `PATH`, it prints the full path and the line to add, and leaves shell files alone.

Running it again upgrades. Options: `--version X` and `--uninstall` (removes the program, keeps the configuration and prints where it is). Nothing else.

**First run:** `haldir-dashboard` opens the browser and lists the aliases in `~/.ssh/config`. Only the nodes the user picks are contacted, read-only. Each one shows its version and mode, or the exact reason it failed. The choice is saved to `~/.haldir/dashboard.toml` (`0600`), including a different admin port where needed.

**Release:** GitHub Actions builds the four binaries, generates `SHA256SUMS` and publishes. Before publishing, the installer really runs on macOS and Linux: install, upgrade, wrong checksum, uninstall.

## 4. Interface

### The idea: one selection drives everything

The left side shows the fleet and the threats. The right panel shows whatever is selected: a node, an attacker, or the action about to run. Picking an attacker lights up every node they reached. Confirmations appear in that same panel, never in a window that covers the data.

| Screen | Content |
|---|---|
| **Fleet** | A sentence that says what is happening, the isometric map, the live stream |
| **Threats** | Full-height stream, filters by node, verdict, kind and text. Pauses while scrolling and says how many new events wait |
| **Trapped** | Who is in the trap now, when each gets out, what caught them, and the chosen attacker's recorded steps with their real pauses. Haldir 0.3.6 does not log maze pages or most fake shell commands; the screen says so and shows only the fleet's count of maze pages |
| **Analysis** | Three linked charts: Skyline, Flow, Attackers (see the stage 1 plan) |
| **Bans** | Every node together: target, effect, expiry, reason |
| **Canaries** | List, mint, revoke, snippets for 13 stacks, host decoy files |
| **Mesh** | Links, certificate expiry, enrollment, revocation |
| **Config** | Every setting explained, with differences, validation and a raw TOML editor |
| **Activity** | Every action taken from the dashboard and its outcome |

Node and attacker details live in the right panel, reachable from every screen.

**Map:** one block per node. Tower height is the number of threats in the last hour, split into trapped and dropped. Solid base = enforcing, dashed = observing. Lines appear only between nodes whose mesh is really configured. Below 900 px the map becomes a list.

**Four verdicts, never mixed up:** allowed, trapped, dropped, and **seen only**, for threats an observing node detected and let through. Calling those "trapped" would be false.

**Keyboard:** `⌘K`/`Ctrl K` for everything (typing an address offers to ban it), number keys for screens, `j`/`k` to move, `b` to ban, `Esc` to go back.

### Look

- Same identity as the Haldir docs: `#060807` background, near-neutral text, green `#5ee07a` as a signal only. Amber = trapped, red = dropped, always with a shape and a word.
- The light theme uses its own steps (`#b57a00`, `#a8202f`), checked for colour blindness; darkening the dark-theme colours made them indistinguishable.
- Departure Mono for headings, JetBrains Mono for data and text, both embedded. Dark by default.
- Square corners, thin rules, dense tables. Icons and drawings made for Haldir.
- Banned: gradients, glow, neon, frosted glass, scanlines, grids of identical cards, component libraries, decorative numbers, promotional copy.
- Motion only marks a real change and respects reduced motion.
- Works from 390 px up without horizontal page scroll.

### Missing data

A node that stops answering keeps its last values with their age ("last seen 40s ago"). It never shows zero in place of "unknown". Fleet totals say how many nodes they cover.

## 5. Full control

Every action has four steps: **prepare** (the dashboard works out what will happen), **confirm** (node, effect, duration), **run**, **verify** (state read back from the node). A prepared action expires after 120 seconds and works once. Without verification the outcome is "not confirmed", never "done".

| Stage | Capability | Haldir command |
|---|---|---|
| 1 | Status, diagnostics, live threats, attackers, campaigns | `status`, `doctor`, `report`, admin API |
| 1 | Active bans, failed deliveries, canaries, mesh health | `bans list`, `bans dead-letters`, `canary list`, `peer status` |
| 1 | Try a request against a node's rules without sending it | `check` |
| 2 | Unban an address or network, also across the mesh | `unban`, `unban --cluster` |
| 2 | Ban an address or network for a duration | `bans ban-cidr` (one address = `/32` or `/128`) |
| 2 | Requeue failed deliveries (all of them at once) | `bans requeue-dead-letters` |
| 2 | Mint and revoke canaries, plant host decoy files | `canary generate`, `revoke`, `plant` |
| 2 | Ready bait snippets and the WordPress plugin | `emit-bait`, `emit-wp-plugin` |
| 2 | Test alerts, export reports | `test-alert`, `report` |
| 3 | Edit configuration, switch observing/enforcing | `validate-config`, `reload` |
| 3 | Restart, update, roll back | `systemctl restart haldir`, `update`, `update --rollback` |
| 3 | Kernel protection policies, in detect mode first | `tetragon emit-rce-policy` |
| 3 | Mesh: certificates, enrollment, revocation | `peer init-tls`, `issue-cert`, `pack`, `apply`, `revoke` |

**Left out on purpose:** `init` and `run` (the node already runs), `top` (replaced by this), `sim` and `eval` (development tools), `sandbox` (it changes how the protected site itself is started).

**Rules that come from Haldir's code:**

- A manual ban goes through the node's queue, so it is not instant. The dashboard shows "being delivered" until the address appears in the active bans.
- `ban-cidr` records a real ban even on an observing node, and it can reach a firewall, Cloudflare or other peers. The confirmation lists the configured destinations. Tested on a VM with 0.3.6: on an observing node a manual ban really blocks, and the confirmation says so.
- `unban <ip>` answers "unbanned" but leaves a ban of `<ip>/32`. The dashboard lifts both, then reads the list. A ban of a network around the address stays, and is named.
- One change at a time per node, also with two dashboards: a lock next to the file, a private temporary name, and a last comparison right before the file is replaced. A change that takes over 20 seconds gives up by itself, so it never happens after the page said it did not.
- `unban --cluster` exits with an error when a peer does not answer, after lifting the block on the node. The list of blocks decides, not the exit code.
- Decoys are read when Haldir starts or reloads, so making or revoking one ends with a reload.
- A node whose Haldir is down but whose server answers can still be started, taken back a version, or given a corrected configuration.
- Haldir only adds blocks to a firewall, Cloudflare or CrowdSec. Unblocking says that they stay there until they end.
- Haldir can stop one browser at an address (`<ip> (session:…)`). It is found by its address, and `unban <ip>` lifts it.
- Without systemd, `haldir reload` signals the first Haldir it finds. The dashboard picks the process by its configuration instead.
- Haldir refuses to ban networks covered by `allowlist_cidrs`. The dashboard also warns when a network contains the address it connects from.
- Commands that open the database run as the service user, even to read, so no files owned by `root` are left behind.
- The mesh certificate authority key stays on the user's computer. It is never sent to a node or to the browser. Creating certificates therefore needs `haldir` installed locally; if it is missing, the screen says so.

### Configuration

1. Read the file and its fingerprint.
2. Show the differences, split between what applies immediately and what needs a restart: `mode`, listen addresses, `http.upstream_url`, `http.proxy_protocol_v2`, turning TLS or HTTP/3 on, `inline_proxy_permits`, `tarpit_permits`, part of `[ssh]`, and the `[storage]`, `[llm]`, `[enforce]`, `[tetragon]`, `[decoy_services]` and `[observability]` sections.
3. Upload a temporary copy and validate it **on the node** with `haldir validate-config`.
4. Stop if the file changed in the meantime.
5. Keep a dated backup, then replace the file atomically, preserving owner and permissions.
6. Reload or restart, then check the service, `/healthz` and the accepted and rejected reload counters.
7. If a check fails, restore the backup, apply it again and say so plainly.

**A lost connection is not a failure.** Reading, and orders that can safely be given twice, wait up to 45 seconds for the node and go on. What cannot be repeated, or stays unknown, ends as "not confirmed". If the dashboard itself is closed while a new file is being applied, nobody puts the old one back: Activity then shows the action as started, with no outcome.

Across several nodes this runs one node at a time and stops at the first error. Before a restart the dashboard warns that, while Haldir is down, what visitors get depends on the site's proxy.

**Sentinel** is shown with an "experimental" label. The dashboard does not allow enabling it on an enforcing node.

## 6. Security

The dashboard can act as an administrator on the servers, so it is protected like an SSH key.

- Listens on `127.0.0.1` only, with no option to expose it.
- Each start creates a one-time code, exchanged for an `HttpOnly`, `SameSite=Strict` cookie and a token. Both are asked for: browsers send a cookie to every port of the computer, but the token stays with this address and port. No data is served without them. Quitting ends the session.
- The code is not shown to other users of the computer: on macOS the browser opens a page only this user can read, on Linux the code is refused to connections of other users.
- `Host` and `Origin` are checked on every request, with a Content-Security-Policy that allows no inline scripts and no external resources.
- Paths, user agents and every other string in an event are written by attackers. They are shown as text only, with control and text-direction characters removed. `{@html}` is banned and checked in CI.
- Remote commands only receive values already parsed into exact types (address, network, duration, identifier, percent-encoded request path). Never free text.
- Node secrets and keys are not read or sent to the browser.
- Actions are recorded in `~/.haldir/dashboard-actions.jsonl` (`0600`).
- No telemetry. The only outgoing connections are SSH to the chosen nodes and, when the user sets one, the webhook for alerts. Its address is a secret: it is never logged, printed or sent to the browser, and it reaches `curl` on standard input.

### Alerts

`haldir-dashboard watch` runs without a page or a port, on a computer that stays on. It reads the nodes the way the dashboard does and changes nothing.

- One message per change: node unreachable for 3 minutes, Haldir down on a server that answers, node refused, back again, failed deliveries, enforcing to observing, mesh certificate under 14 days.
- When every node is lost within 90 seconds, one message says this computer may be offline.
- Time asleep or stopped does not count as an outage. What was said and what waits to be sent is kept in `~/.haldir/alerts.json`, so a restart neither repeats nor loses messages.
- Destinations: Slack, Discord or JSON over HTTPS without redirects, and notifications of the desktop. Text from nodes cannot mention people or format anything.
- One watcher per computer. It is installed per user, without `sudo`.

## 7. Efficiency

Targets, to be measured on release builds and not verified yet:

| Measure | Target |
|---|---|
| Interface (JS + CSS, gzip, without fonts) | under 100 KB |
| Memory with 10 nodes and 50,000 events | under 50 MB |
| Idle CPU with the page hidden | under 1% of one core |
| Scrolling 50,000 events | 60 fps |
| Start to first screen | under 300 ms, without waiting for nodes |

Only visible rows are drawn, updates are grouped per frame, and a dependency is added only when a few lines of code cannot do its job. CI enforces the interface size.

## 8. Testing

- **Unit:** parsing of metrics, events, bans and command JSON, using anonymised samples from a real Haldir v0.3.6.
- **Integration:** real Haldir and real `sshd`, no mocks, as in the main project.
- **Interface:** main paths in a browser, at 390 px and on a large screen, dark and light, keyboard only.
- **Actions:** on temporary Proxmox VMs only, including a connection lost halfway, invalid configuration and restore. Never on live servers.
- **Compatibility:** an unrecognised Haldir version stays read-only.

## 9. Stages

1. **See:** connection, collection, Fleet, Threats, Bans, node and attacker panels, read-only Canaries and Mesh, installer, first release.
2. **Act:** action engine, Activity, bans, canaries, deliveries, alerts. Still to do: reports, planting decoy files, bait snippets.
3. **Govern:** configuration, observing/enforcing, service, updates and rollback. Still to do: kernel policies, mesh.

Each stage has its own plan, is useful on its own and ships through the same installer.
