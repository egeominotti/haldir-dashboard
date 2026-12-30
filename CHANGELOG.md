# Changelog

What users notice, newest first. The full notes and the files are on the [releases page](https://github.com/egeominotti/haldir-dashboard/releases).

## Unreleased

### Added
- Releases carry an attestation: anybody can check that the files were built from this repository.

### Fixed
- Uninstalling while alerts ran in the background left them running, and their service behind, with no program to remove it. Both now go too.
- `curl ... | sudo sh` on a Mac gave `~/.haldir` to root, and the program could not save anything. The installer now refuses.
- The licenses of musl and of Rust's own library were missing from the archives.

## 0.3.0 - 2026-12-28

### Added
- Install Tetragon under Config, Kernel, and take it away again.
- On Kubernetes, events and alerts name the container.

### Changed
- Without `sudo`, the changes that need it say so in the plan.
- The plan of a block names the linked nodes that only observe.
- A container that opened bait is "seen only" instead of "dropped", and Bans says "isolation ordered".

### Fixed
- "The policy is gone" was said although a Tetragon that had crashed left it working in the kernel.
- An order that somebody stopped on the node could count as done.
- Normal programs could cause the alert that somebody is inside the server.
- "Never blocked any more" was said while Cloudflare or another service still blocked the address.
- A program counted as stopped although the kernel had not ended it.
- An address that is still blocked was not found once its events were gone.

## 0.2.0 - 2026-12-27

### Added
- Every setting of Haldir with an explanation, or the whole file.
- Linking nodes in a mesh, with their certificates, and taking one out.
- Decoys in files on a server, bait for a site and the WordPress plugin.
- Haldir's policy for Tetragon.
- Search over the history, export as CSV or JSON, campaigns, and a printable report.
- Alerts about intruders, wrong clocks and full disks and, if you ask for it, new versions of Haldir.
- `haldir-dashboard watch --check` tries every node and says what is wrong.
- The page can follow the colours of the system, and tells when one Haldir is listed under two names.
- A license: Apache 2.0.

### Changed
- An action says "done" only when the node shows it, and "nothing was done" only when nothing was asked of the node.

### Upgrading
- If you used alerts with 0.1.0, run `haldir-dashboard watch --install` once more.

## 0.1.0 - 2026-12-24

The first version: live events, blocks, decoys, mesh and health of all nodes; changes that are explained, confirmed and checked; the reason why somebody was stopped; alerts to Slack, Discord, a webhook or the desktop, also in the background.
