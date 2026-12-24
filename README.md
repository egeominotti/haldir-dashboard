# Haldir Dashboard

A local web interface to watch a fleet of [Haldir](https://github.com/egeominotti/haldir) nodes from one place: nodes, threats, attackers, bans, canaries and mesh health.

It is one program that runs on your own computer, macOS or Linux. It reaches your servers through the SSH access you already have, and nothing is installed on them.

<!-- Screenshot: save it as docs/screenshot.png, then replace this comment with
![The fleet screen, showing the demo fleet](docs/screenshot.png) -->

## Status

**No release has been published yet**, so the install command below does not work today. Until then, [build from source](#build-from-source).

The work is split into three stages:

1. **See** (in progress): watch the fleet, read-only. This is what this page describes.
2. **Act** (planned): ban and unban, mint canaries, requeue failed deliveries, export reports.
3. **Govern** (planned): edit configuration, switch between observing and enforcing, update nodes.

## Install

```bash
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh
```

This puts `haldir-dashboard` in `~/.haldir/bin`. It needs no `sudo`, asks nothing and leaves your shell files alone. If that directory is not on your `PATH`, it prints the line to add.

The download is compared with the release's `SHA256SUMS`. If the checksum is missing or different, nothing is installed. There are builds for macOS and Linux, on arm64 and x86_64. The Linux build is static and works on any distribution.

## First run

```bash
haldir-dashboard
```

Your browser opens on a list of the hosts in `~/.ssh/config`. Pick the ones that run Haldir. Only those are contacted, and each one shows its version and mode, or the reason it could not be reached. The choice is saved in `~/.haldir/dashboard.toml`.

To look around without any server, start it with an invented fleet:

```bash
haldir-dashboard --demo
```

| Option | Effect |
|---|---|
| `--demo` | Show an invented fleet, without connecting to anything |
| `--port <n>` | Port on `127.0.0.1`. Default `7420`; `0` picks a free one |
| `--no-open` | Print the link without opening the browser |
| `--version`, `--help` | Print and exit |

## How it connects

It runs the `ssh` command of your system, so your configuration, keys and agent apply as they are. There is one shared connection per node. Haldir's admin API is reached through that connection, so no port is opened on the server.

SSH never stops to ask for a password or a passphrase: load your key in the agent first. Host keys are always checked. The nodes need Haldir 0.3.x; other versions stay visible and are marked as not supported.

## Security

- **Read-only.** Stage 1 never changes anything on a node.
- **This computer only.** It listens on `127.0.0.1`, and there is no option to change that.
- **One link per start.** The link printed in the terminal holds a code that works once. Without it, no data is served.
- **Other sites are kept out.** `Host` and `Origin` are checked on every request, and the page loads nothing from other sites.
- **Attackers write the logs.** Paths and names in events are shown as plain text, without control characters.
- **No telemetry.** The only outgoing connections are SSH to the nodes you picked.

Anyone who can use your account on this computer can already use your SSH keys. The dashboard does not protect against that.

## Update and uninstall

Run the install command again to update. To choose a version or to uninstall:

```bash
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh -s -- --version 0.1.0
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh -s -- --uninstall
```

Uninstalling removes the program and keeps `~/.haldir/dashboard.toml`.

## Build from source

You need Rust 1.98, Node 26 and pnpm 12. The interface comes first, because the program embeds it.

```bash
git clone https://github.com/egeominotti/haldir-dashboard
cd haldir-dashboard
(cd ui && pnpm install --frozen-lockfile && pnpm run build)
cargo build --release
./target/release/haldir-dashboard --demo
```

## Development

```bash
cargo test                      # server
(cd ui && pnpm run test)        # interface
./scripts/test-install.sh       # installer, in temporary home directories
./scripts/check-ui.sh           # patterns the interface must not contain
```

To release, set the version in `Cargo.toml`, commit, and push a tag with the same number, such as `v0.1.0`. GitHub Actions builds the four archives, tries the installer with them on each system, and only then publishes.
