# Security policy

## Report a vulnerability

Please do not open a public issue. Use GitHub's private form: [report a vulnerability](https://github.com/egeominotti/haldir-dashboard/security/advisories/new). Only the maintainers can read it.

Say which version you use, what somebody could do, and how to repeat it. Take out real addresses, server names, keys and webhook addresses. We answer there, and publish an advisory together with the corrected version.

A problem in Haldir itself belongs to [Haldir](https://github.com/egeominotti/haldir/security).

## Supported versions

Only the latest release receives corrections. To update, run the install command again.

## What counts

The program holds the keys to your servers in practice, so these matter most:

- a web page, or another user of the same computer, that reads data or changes a node;
- text written by an attacker, such as a path in a log, that runs as code in the page, in a shell or on a node;
- a change on a node that nobody confirmed, or that differs from what was shown;
- a secret that ends up in a log, in the list of processes or in **Activity**;
- an installer or a release that can be replaced on its way.

Somebody who already uses your account on this computer can use your SSH keys without the dashboard. That is not a vulnerability of it.

The programs are not signed by Apple or by us. How to check where a download comes from is in the [README](README.md#check-a-download).
