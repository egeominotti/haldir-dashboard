# Haldir Dashboard

A local web interface to watch and control a fleet of [Haldir](https://github.com/egeominotti/haldir) nodes from one place: nodes, threats, attackers, bans, canaries and mesh health.

It is one program that runs on your own computer, macOS or Linux. It reaches your servers through the SSH access you already have, and nothing is installed on them.

![The fleet screen, showing the demo fleet](docs/screenshot.png)

## Status

This is a first version, made for Haldir 0.3. The programs are not signed; the installer checks their checksums. Still missing: exporting reports, bait snippets and the WordPress plugin, managing mesh certificates, and Tetragon policies.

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
| `watch` | Send [alerts](#alerts) instead of showing the page |

## Changing a node

Blocks, decoys, configuration, observing or enforcing, restart, update and going back to the previous version can all be done from the page. Every change works the same way:

1. **It is explained first**, per node: what will happen, what could go wrong, and the lines that change in `haldir.toml`. Nothing has happened yet.
2. **You confirm.** The confirmation lasts two minutes and works once.
3. **It is checked.** "Done" means that the node was read again and shows it. If the connection drops halfway, the dashboard waits for the node and looks; if it still cannot tell, it says "not confirmed".

A new configuration is validated by Haldir before it replaces the file. If Haldir does not run with it, the previous file comes back by itself. A copy is kept next to it either way. Restarts, updates and configuration changes go one node at a time and stop at the first problem.

If Haldir does not start on a node, the page can still start it, go back a version or fix its configuration, as long as the server answers.

Everything done from the page is listed in **Activity** and kept in `~/.haldir/dashboard-actions.jsonl`. The value of a decoy is shown once and never written there.

These changes need `root`, or a user with `sudo` that does not ask for a password. Without it, blocks and decoys still work if you can become the user that runs Haldir; the rest says what is missing.

### Someone was stopped by mistake

Press `⌘K` or `Ctrl K` and type the address. The panel says whether it can get in, on which nodes it is stopped and why. **Unblock** lets it in now. **Never block** adds it to `allowlist_cidrs`, so it is not stopped again; the list is under Bans.

## Alerts

The page only helps while you look at it. `haldir-dashboard watch` stays in the background and sends a message when:

- a node cannot be reached for 3 minutes, or Haldir is down on a server that still answers;
- it is back, and how long it was away;
- a node gave up on delivering a ban;
- a node changed from enforcing to observing;
- its mesh certificate expires in less than 14 days.

Each change is told once, and again only if it gets much worse. If every node disappears at the same moment, the message says that your computer may be the one offline. Messages that cannot be sent wait, and say how old they are when they arrive.

Say where to send them in `~/.haldir/dashboard.toml`, with one or both lines:

```toml
[alerts]
webhook = "https://hooks.slack.com/services/..."
desktop = true
```

Slack and Discord addresses are recognised; any other address receives JSON with `kind`, `node`, `text` and `at_ms`. Then try it, and keep it running:

```bash
haldir-dashboard watch --test       # sends one message and says what failed
haldir-dashboard watch --install    # starts now and at every login, without sudo
haldir-dashboard watch --uninstall
```

It uses a launchd agent on macOS and a systemd user unit on Linux, where `sudo loginctl enable-linger "$USER"` keeps it running after you log out. After an update of the program, run `--install` again.

A computer that is off or asleep cannot warn you, so use one that stays on. A key with a passphrase must be available without asking, from an agent or the macOS keychain. The webhook address works like a password: it is never printed, and `curl` receives it without showing it in the list of processes.

## How it connects

It runs the `ssh` command of your system, so your configuration, keys and agent apply as they are. There is one shared connection per node. Haldir's admin API is reached through that connection, so no port is opened on the server.

SSH never stops to ask for a password or a passphrase: load your key in the agent first. Host keys are always checked. The nodes need Haldir 0.3.x; other versions stay visible and are marked as not supported.

## Security

- **Nothing changes without a yes.** Reading never changes a node, and every action waits for your confirmation.
- **This computer only.** It listens on `127.0.0.1`, and there is no option to change that.
- **One link per start.** The link printed in the terminal holds a code that works once. Without it, no data is served.
- **Other sites are kept out.** `Host` and `Origin` are checked on every request, and the page loads nothing from other sites.
- **Attackers write the logs.** Paths and names in events are shown as plain text, without control characters.
- **No telemetry.** The only outgoing connections are SSH to the nodes you picked and, if you set one, the webhook for alerts.

Anyone who can use your account on this computer can already use your SSH keys. The dashboard does not protect against that.

## Update and uninstall

Run the install command again to update. To choose a version or to uninstall:

```bash
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh -s -- --version 0.1.0
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh -s -- --uninstall
```

Uninstalling removes the program and keeps `~/.haldir/dashboard.toml`. If you use alerts in the background, run `haldir-dashboard watch --uninstall` first.

## Third-party software

The program contains open source libraries and fonts. Their licenses are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), also inside every archive of a release. After changing a dependency, run `python3 scripts/licenses.py`.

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
