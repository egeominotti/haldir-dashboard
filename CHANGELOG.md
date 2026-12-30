# Changelog

What users notice, newest first. The full notes and the files are on the [releases page](https://github.com/egeominotti/haldir-dashboard/releases).

## 0.4.0 - 2026-12-30

### Added
- Works with Haldir up to 0.3.18, with its settings `http.preserve_host` and `http.client_ip_header`.
- Releases carry an attestation: anybody can check that the files were built from this repository.

### Changed
- A block or a restart that would let a firewall cut off this dashboard is refused, with the reason.
- With many nodes and much traffic it needs about half the memory and the processor time.
- A webhook that takes a message but never answers holds the others back for about a quarter of an hour, and no longer for ever.
- If you run the alerts on Linux, run `haldir-dashboard watch --install` once more: a message on its way is then finished when the service stops.

### Fixed
Changing a node:
- "Nothing was touched" was said although Haldir ran the new configuration, when the order to reload failed. This happened with Haldir 0.3.14 and later.
- A file that broke after the plan was shown could stop a working Haldir at the next restart or update.
- Going back to the previous configuration overwrote what somebody had saved in the meantime. It is now kept next to the file.
- Going back a version twice, from two tabs, led forward again.
- The security labels of the configuration file were lost, and comments in lists moved to another address.
- A good update was called failed when the counters of Haldir were off.

Mesh and kernel:
- A list of members that could not be read was replaced by an empty one, and with it the certificates to refuse were forgotten.
- A node that was only half taken out could not come back, and a node written as `user@server` could not be linked.
- Making the authority, removing Tetragon or replacing a policy can be interrupted and done again.

Page:
- A double click on some buttons could confirm a plan that nobody had read.
- After a restart of the dashboard, what was typed is still there, not only configuration changes.
- A failed request looked like an empty list in some places.
- On a phone the keyboard stays in the panel that is open, and long names no longer push the page aside.
- In spreadsheets that divide at `;`, a path in the exported list could become a formula.

Alerts and connections:
- A clock that had been wrong could silence news about intruders, or repeat it.
- It goes on after the terminal closes when started with `nohup`.
- A Haldir that hangs no longer collects open connections, and `ProxyCommand` ends with its `ssh`.
- A log whose first line was cut by a power failure hid all events of the node.
- Two dashboards open at once no longer undo each other's settings.

Installer:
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
