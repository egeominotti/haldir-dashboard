# Haldir Dashboard: finishing the product

Date: 2026-12-26. Status: done, started from the owner's goal ("check every section on real machines, add every
possible feature, make it extremely stable, stop only when the product is complete").

It extends the [first design](2026-12-24-haldir-dashboard-design.md); its rules on security, look and wording stay in force.
Haldir is now at 0.3.8. The dashboard supports every 0.3 release from 0.3.6 on, and says what differs.

## 1. What is added

| Part | What the person can do | How |
|---|---|---|
| **Settings** | Change every setting from a form that explains it, or edit the file as before | A catalogue of Haldir's settings, built into the program. The form and the file edit the same text, and the change goes through the same review |
| **Reports** | Download a node's report (Markdown or JSON) and the events on screen (CSV or JSON) | `haldir report`; events come from memory |
| **Bait** | Copy the snippet for 13 kinds of site, download the WordPress plugin | `emit-bait`, `emit-wp-plugin` |
| **Host decoys** | Put three files with false credentials in one of four directories of the server | `canary plant` |
| **Kernel policies** | Load the Tetragon policy made for a node, to report or to stop, and take it away; or read, copy and download it | `tetragon emit-rce-policy`, `tetra tracingpolicy`, `haldir.toml` |
| **Mesh** | Create a mesh, add a node, revoke one | `peer init-tls`, `issue-cert`, `pack`, `apply`, `revoke` |
| **Nodes** | Remove a node, or say where Haldir lives on it | `dashboard.toml` |
| **Alerts** | Set the destination, try it, turn the background watch on or off | The same code as `haldir-dashboard watch` |
| **Requests** | Try a request with method, headers, body and address | `haldir check` |
| **More truth** | Campaigns, failed deliveries one by one, the counters an operator needs, every kind of event in words | `report`, `bans dead-letters`, `/metrics` |
| **Addresses** | Each screen and selection has its own address: reload, back and bookmarks work | The part after `#` |

## 2. Decisions

- **Unblocking.** From 0.3.8 an unban also reaches the firewall, XDP, Cloudflare and CrowdSec, and answers with what still
  covers the address. The plan and the outcome use that answer. On older nodes the old warning stays.
- **Mesh keys.** The certificate authority stays in `~/.haldir/mesh` on the user's computer (`0700`), as already decided, so
  creating certificates needs `haldir` on this computer. A bundle holds one node's key: it travels inside ssh, on standard
  input, is applied and is deleted. Nothing of it reaches the browser or the record of activity.
- **Haldir's own installer** fixes the owner of the mesh files after `peer apply`. The command alone does not, and the
  service then cannot start. The dashboard does the same as the installer, and puts everything back if Haldir does not start.
- **Kernel policies** are loaded only into a Tetragon that is already there: installing a program that runs in the kernel stays a
  decision of the person. The order keeps a kernel that ends programs from ever working unheard: first the policy and a small
  probe are tried and taken away again, then Tetragon's log is opened to Haldir's user, then Haldir gets its settings, and only
  then the policy stays, as `haldir-dashboard.yaml` in Tetragon's directory. A step that fails takes back the ones before it.
  With two dashboards at once, a policy is loaded only while Haldir can read the log, and the log is closed again only while
  no other policy is there: both can fail, but neither leaves a kernel that nobody hears.
  Tetragon starts again only to open its log, because it reads the permissions of new log files at its start; the plan names
  the policies that this would lose or switch on again. The log is opened and not the socket: whoever reaches the socket
  commands Tetragon. Where others already read that log, or it is a link, the page says what to do and changes nothing.
  A policy of Haldir that came from somewhere else is never replaced. "Done" means that the probe's report reached the log
  and that Haldir's counter of kernel events grows. The page proposes the policy that only reports, and before the other one
  says for how long it has reported and how often it would have ended something. Haldir looks back at its newest 50,000 events
  only: when more came in that time, the plan says "at least", or that it is not known, and never "nothing".
- **A policy is about programs, not sites.** Haldir puts Python in a list of its own, so the plan reads every list, and warns
  when a program there runs scripts of anybody.
- **The policy is made as `root`**, because only `root` sees which programs of other users run, and only if nobody else can
  replace Haldir's binary, or a directory above it. Otherwise Haldir's user makes it, and the plan says what can be missing.
- **What the kernel saw** is only in Haldir's database. When its counter of trips changes, the last 50,000 events are asked
  for what happened inside the server, so that many visitors cannot hide it; at most every 10 to 30 seconds. A bare server is
  the actor `inside <name>`. `memfd_create` is no alarm by itself: PHP and Node.js do it when they start. An alert is told
  once for each program and what it did, so that a site that sends mail through a shell does not hide the next intruder.
- **Host decoys** go only in `/var/backups`, `/opt/backup`, `/srv/backup` or `/root`, and never replace a file. Haldir makes them as its own user; only their text goes on to `root`, so that user cannot make `root` follow a link.
- **Text typed by the person** (header, body) reaches only `haldir check`, limited in length, without control characters, as
  one quoted argument of a script on standard input. Paths follow the same rule and must be absolute.
- **A computer that slept.** Its steady clock stood still, so a confirmation also asks the clock on the wall whether it is
  still fresh. Once an order is out, a node that is away is asked again and never told as a refusal: a restart that happened
  while the computer slept ends as "running again".
- **A silent network.** Before anything starts the node is asked whether it answers, so "nothing was done" is always true.
  An action in the middle waits up to 45 seconds and makes the connection come back at once, whatever pause had been reached.
  After that it says what is known and what is not.
- **A restart.** systemd gives a Haldir that hangs 90 seconds before it ends it, so a service on its way from one state to
  another is waited for, up to three minutes. An order whose arrival nobody saw is never told as undone.
- **A refusal and a lost connection** are told apart by the exit number of `ssh`, never by words, which differ from server
  to server. An action that waits does not repeat a refused login: many in a row get this computer blocked.
- **Settings the dashboard does not know** stay in the file untouched, and the form says how many there are.
- **Secrets** in the configuration are masked in the form. The file view shows the file as it is.

## 3. Still out of scope

What the first design leaves out: access from the internet, several users, native apps, changes to Haldir or to reverse
proxies, installing Haldir on a server that does not have it.

## 4. How it is checked

Six audits, one per area, on five throwaway virtual machines (enforcing, observing, a normal user with `sudo`, two and
three nodes in a mesh), with real Haldir, a real mesh and invented attackers. Every defect found is reproduced, fixed, and tried
again on the same machines. The tests run against real Haldir 0.3.6 and 0.3.8.

A Linux machine was really put to sleep (S3), with attacks, a stopped Haldir and changes in the middle. The service at login
and the notifications were tried on a clean macOS 26. Every action was also run
while the network to its node went silent, at different moments and for 35 to 110 seconds. All screens were looked at in Chrome, Safari's engine and Firefox from
360 to 1440 pixels.

The efficiency targets of the first design are measured, not assumed. The results are in section 7 of that document.
