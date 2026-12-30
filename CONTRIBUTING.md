# Contributing

Small corrections are welcome as a pull request. For anything larger, open an issue first, so that nobody works for nothing. Vulnerabilities go [another way](SECURITY.md).

## Start

The README says [how to build](README.md#build-from-source). To look around without a server, use `--demo`:

```bash
cargo run -- --demo
```

Without `--demo` the program reads your real `~/.ssh/config` and `~/.haldir`. While you develop, give it an empty home:

```bash
cargo build && HOME=$(mktemp -d) ./target/debug/haldir-dashboard
```

## Before a pull request

CI runs the same commands:

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
(cd ui && pnpm install --frozen-lockfile && pnpm run check && pnpm run test && pnpm run build && pnpm run size)
./scripts/check-ui.sh
./scripts/test-install.sh
```

Some tests need a real Haldir, and without one they pass without doing anything. On Linux, download it first. On a Mac, build Haldir and set `HALDIR_BIN` to the program:

```bash
export HALDIR_BIN=$(./scripts/get-haldir.sh /tmp/haldir-for-tests)
cargo test --locked
```

These tests start Haldir and `sshd` on free ports of your own computer, and end them.

## What we look for

- A correction comes with a test that failed before it.
- `unwrap`, `expect` and `panic!` are allowed only in tests, and `unsafe` nowhere.
- Nothing changes on a node before the user has seen what will happen and said yes. "Done" is said only when the node shows it.
- What comes from a node or a log was perhaps written by an attacker: it is shown as text, and never becomes part of a command.
- The page loads nothing from other sites and stays under 100 KB, compressed.
- Messages are in plain English and say what to do next.
- No real server names, addresses or keys, also in tests and screenshots.

## Dependencies

Add one only if writing it yourself would be worse. After any change of `Cargo.lock` or `ui/pnpm-lock.yaml`, also those that Dependabot proposes, write the licenses again, or CI stops:

```bash
(cd ui && pnpm install --frozen-lockfile)
python3 scripts/licenses.py
```

Every day, and when a dependency changes, CI looks for known vulnerabilities and for licenses that are not in `deny.toml`.

## Changelog and license

Add a line to **Unreleased** in [CHANGELOG.md](CHANGELOG.md) if users will notice the change. What you contribute is under the [Apache License 2.0](LICENSE), like the rest.
