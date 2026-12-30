# Haldir Dashboard

A local web interface to watch and control a fleet of [Haldir](https://github.com/egeominotti/haldir) nodes from one place: nodes, threats, attackers, bans, canaries and mesh health.

It is one program that runs on your own computer, macOS or Linux. It reaches your servers through the SSH access you already have, and nothing is installed on them unless you ask for [Tetragon](#inside-the-server).

![The fleet screen, showing the demo fleet](docs/screenshot.png)

## Status

Made for Haldir 0.3, and tested with 0.3.6, 0.3.8 and 0.3.18. The programs are not signed; the installer checks their checksums.

## Install

```bash
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh
```

This puts `haldir-dashboard` in `~/.haldir/bin`. It needs no `sudo`, asks nothing and leaves your shell files alone. If that directory is not on your `PATH`, it prints the line to add.

The download is compared with the release's `SHA256SUMS`. If the checksum is missing or different, nothing is installed. There are builds for macOS and Linux, on arm64 and x86_64. The Linux build is static and works on any distribution.

### Check a download

Releases from 0.4.0 on also carry an attestation, signed by the workflow on GitHub that built them. With the [GitHub CLI](https://cli.github.com) anybody can check that an archive, or `install.sh`, was made from this repository:

```bash
gh release download --repo egeominotti/haldir-dashboard --pattern '*aarch64-apple-darwin*'
gh attestation verify haldir-dashboard-aarch64-apple-darwin.tar.gz --repo egeominotti/haldir-dashboard \
  --signer-workflow egeominotti/haldir-dashboard/.github/workflows/release.yml
```

The installer does not do this by itself. It is not a signature of Apple either: macOS treats the program as before.

## First run

```bash
haldir-dashboard
```

Your browser opens on a list of the hosts in `~/.ssh/config`. Pick the ones that run Haldir, or type a server as `user@server`. Only those are contacted, and each one shows its version and mode, or the reason it could not be reached. The choice is saved in `~/.haldir/dashboard.toml`.

Haldir is found by itself where it runs as the `haldir` service. If it runs another way, open the node in **Setup** and say where its configuration is. To watch the computer you are on, add `localhost`.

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

## What you can do

| Screen | For |
|---|---|
| **Fleet** | Every node, what it stopped in the last hour, and a replay of the day |
| **Threats** | Live events from all nodes; search them, or save them as CSV or JSON |
| **Trapped** | Who is in the maze now, and what each one did, step by step |
| **Analysis** | Attackers, kinds of attack, campaigns |
| **Bans** | Block, unblock, and the list of who is never blocked |
| **Canaries** | Make and revoke decoys, put false credentials on a server, get bait for your site or the WordPress plugin |
| **Mesh** | Link nodes so that they share their blocks, or take one out |
| **Config** | Every setting with an explanation, or the file itself; let the [kernel](#inside-the-server) watch |
| **Activity** | What was done from here |
| **Setup** | Nodes and alerts |

The panel of a node also has its report to download, a full check, and a place to try a request against its rules. Linking nodes makes certificates on your computer, so it needs the `haldir` program there too.

## Changing a node

Blocks, decoys, configuration, observing or enforcing, restart, update and going back to the previous version can all be done from the page. Every change works the same way:

1. **It is explained first**, per node: what will happen, what could go wrong, and the lines that change in `haldir.toml`. Nothing has happened yet.
2. **You confirm.** The confirmation lasts two minutes and works once.
3. **It is checked.** "Done" means that the node was read again and shows it. If the connection drops halfway, the dashboard waits for the node and looks; if it still cannot tell, it says "not confirmed".

A new configuration is validated by Haldir before it replaces the file. If Haldir does not run with it, the previous file comes back by itself. A copy is kept next to it either way. Restarts, updates and configuration changes go one node at a time and stop at the first problem.

The page shows what Haldir does now. When `haldir.toml` says something that Haldir has not read yet, the node's panel says so.

If Haldir does not start on a node, the page can still start it, go back a version or fix its configuration, as long as the server answers. A mistake in the file is shown with its line, and a node that runs with a broken file is not restarted before it is repaired.

Everything done to your nodes from the page is listed in **Activity** and kept in `~/.haldir/dashboard-actions.jsonl`. The value of a decoy is shown once and never written there.

These changes need `root`, or a user with `sudo` that does not ask for a password. Without it, blocks still work if you can become the user that runs Haldir. A decoy is written too, but starts or stops working only when Haldir reads its file again. The rest says what is missing.

### Someone was stopped by mistake

Press `⌘K` or `Ctrl K` and type the address. The panel says whether it can get in, on which nodes it is stopped and why. **Unblock** lets it in now. **Never block** adds it to `allowlist_cidrs`, so it is not stopped again; the list is under Bans.

### Inside the server

Haldir sees what visitors ask for. With [Tetragon](https://tetragon.io) on the node, the kernel also sees what happens inside it: a web program that starts a shell, reads passwords or tries to become root. Under **Config**, **Kernel**, the dashboard makes a policy for the programs it finds, tries it, loads it, and lets Haldir hear the reports. If anything fails, it takes it away again.

Start with **Only report**. **Also stop it** ends such a program at once, and some sites do these things in normal use: PHP that sends mail through sendmail, for example. If your site runs with Python, Ruby, Java or Node.js, everything else on the server that runs with it counts too, such as scheduled jobs; the plan names them.

If Tetragon is not there, **Install Tetragon** puts version 1.8.0 on the node. The node downloads the archive its authors publish on GitHub, and the dashboard knows the checksum. It needs root, systemd, 500 MB of disk and 100 to 200 MB of memory. It opens no port: with the settings it comes with, Tetragon listens on port 6789 for everybody. If it does not start, everything is taken away again, and **Take Tetragon away** does the same later. A Tetragon you installed or updated yourself, 1.6 or later, is used as it is and never replaced or removed.

On Kubernetes, Tetragon belongs to the cluster, and the dashboard leaves it alone. To see its reports under Threats, with the name of the container:

1. Download the policy under **Config**, **See the policy**, and apply it with `kubectl apply -f`.
2. Let Haldir's user read the log of Tetragon on the server: its chart needs `--set tetragon.exportFilePerm=644` for that.
3. Set `tetragon.enabled` and `tetragon.json_log_path` (`/var/log/tetragon/tetragon.log`) for Haldir, and restart it.

The chart leaves out what happens outside containers and in `kube-system`. When a container opens bait, Haldir orders that it is cut off, but whatever receives `enforce.webhook_url` has to do it: until then the container goes on, and the dashboard says so.

## Alerts

The page only helps while you look at it. `haldir-dashboard watch` stays in the background and sends a message when:

- a node cannot be reached for 3 minutes, or Haldir is down on a server that still answers;
- it is back, and how long it was away;
- Haldir runs but does not answer, or ended by itself three times in an hour;
- a node gave up on delivering a ban;
- a node changed from enforcing to observing;
- its configuration has a mistake, its event log cannot be read, or its disk is almost full;
- its clock, or yours, is wrong by more than a minute;
- its mesh certificate expires in less than 14 days;
- somebody used a decoy key, the kernel saw an intruder, or attacks grow far above the usual;
- a new version of Haldir is out, if you ask for it.

Each change is told once, and again only if it gets much worse. News about intruders comes at most every 10 minutes for each node, and names each program once. If every node disappears at the same moment, the message says that your computer may be the one offline. Messages that cannot be sent wait, and say how old they are when they arrive.

Set it up in the page, under **Setup**, or in `~/.haldir/dashboard.toml`:

```toml
[alerts]
webhook = "https://hooks.slack.com/services/..."
desktop = true
attacks = false    # only the health of the nodes, nothing about attackers
versions = true    # also new versions of Haldir
```

With `versions`, one of your nodes runs `haldir update --check` once a day, and again after an hour if it could not tell. It asks GitHub and changes nothing.

Slack and Discord addresses are recognised; any other address receives JSON with `kind`, `node`, `text` and `at_ms`. Then try it, and keep it running:

```bash
haldir-dashboard watch --test       # sends one message and says what failed
haldir-dashboard watch --check      # tries every node and says what is wrong
haldir-dashboard watch --install    # starts now and at every login, without sudo
haldir-dashboard watch --uninstall
```

It uses a launchd agent on macOS and a systemd user unit on Linux, where `sudo loginctl enable-linger "$USER"` keeps it running after you log out. When you update the program, it goes on with the new version by itself. If you used alerts with 0.1.0, run `--install` once more.

A computer that is off or asleep cannot warn you, so use one that stays on. A key with a passphrase must be available without asking, from an agent or the macOS keychain. The webhook address works like a password: it is never printed, and `curl` receives it without showing it in the list of processes.

## How it connects

It runs the `ssh` command of your system, so your configuration, keys and agent apply as they are. There is one shared connection per node. Haldir's admin API is reached through that connection, so no port is opened on the server.

SSH never stops to ask for a password or a passphrase: load your key in the agent first. Host keys are checked the way your SSH configuration says; to refuse every unknown one, set `StrictHostKeyChecking yes` there. The nodes need Haldir 0.3.x; other versions stay visible and are marked as not supported.

## Security

- **Nothing changes without a yes.** Reading never changes a node, and every action waits for your confirmation.
- **This computer only.** It listens on `127.0.0.1`, and there is no option to change that.
- **One link per start.** The link printed in the terminal holds a code that works once. Without it, no data is served. After a restart, open the new one in any tab: a page that was open goes on, with what you had typed.
- **Other sites are kept out.** `Host` and `Origin` are checked on every request, and the page loads nothing from other sites.
- **Attackers write the logs.** Paths and names in events are shown as plain text, without control characters.
- **No telemetry.** The only outgoing connections are SSH to the nodes you picked and, if you set one, the webhook for alerts. A node asks GitHub when you prepare an update of Haldir or the installation of Tetragon, also before you say yes, and once a day if you turned on `versions` for the alerts.

Anyone who can use your account on this computer can already use your SSH keys. The dashboard does not protect against that.

## Update and uninstall

Run the install command again to update. To choose a version or to uninstall:

```bash
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh -s -- --version 0.4.0
curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh -s -- --uninstall
```

Uninstalling removes the program. It keeps your settings in `~/.haldir/dashboard.toml`, the list of what you did in `~/.haldir/dashboard-actions.jsonl` and, if you linked nodes, `~/.haldir/mesh` with the key that signs their certificates. Alerts in the background are stopped and removed first; if that does not work, the program stays and says why. If you uninstalled an older version while its alerts were on, install it again and uninstall once more.

## License

Haldir Dashboard is released under the [Apache License 2.0](LICENSE), like Haldir.

The program contains open source libraries and fonts. Their licenses are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), and both files are inside every archive of a release. After changing a dependency, run `python3 scripts/licenses.py`.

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

[CONTRIBUTING.md](CONTRIBUTING.md) has the rest, such as the tests that need a real Haldir. What changed in each version is in [CHANGELOG.md](CHANGELOG.md), and how to report a vulnerability in [SECURITY.md](SECURITY.md).

To release, set the version in `Cargo.toml`, name it in `CHANGELOG.md`, bring both to `main`, and push a tag with the same number, such as `v0.4.0`. GitHub Actions builds the four archives, tries the installer with them on Linux and on Intel Macs, and only then attests and publishes them. A tag that is not on `main`, or that moved in the meantime, is not published. On Apple silicon the same try does not stop a release.
