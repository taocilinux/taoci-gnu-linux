# ADR-0011: dinit is PID 1, systemd's units stay the source

Changes the init system that ADR-0008 left as Debian's. The user session of ADR-0006 is unaffected.

## Decision

- **PID 1:** dinit, packaged by us because Debian does not have it, with `taoci-dinit`
  (`packages/taoci-dinit`) on top. New images install both.
- **Services:** systemd's unit files stay the only source. A translator turns them into dinit services at every
  boot and at `systemctl daemon-reload`, after running systemd's generators, so apt upgrades, drop-ins and
  `/etc/systemd/system` keep working.
- **No quiet losses:** each directive is handled, reported as left out, or refuses the unit. Unknown ones are
  reported. The image build fails if a unit needed at boot is refused.
- **systemd stays installed:** udev, logind, journald, tmpfiles, sysusers and `systemd --user` are its programs,
  running as dinit services. `taoci-managerd` answers for the system manager on D-Bus.
- **Way back:** `taoci.init=systemd` on the kernel command line, with an entry for it in GRUB and in the live
  menu. The init script starts systemd by itself if dinit cannot be started.

## Why translate at boot

Hand-written dinit services would mean one for every package in Debian that ships a unit, kept in step with each
upgrade. Translating once at package installation misses generators, credentials and drop-ins that only exist at boot.

A shim that only replaces `systemctl` was too little: logind, polkit, D-Bus activation and suspend talk to
`org.freedesktop.systemd1` directly.

## Costs

- System call, device and network filters of services are not applied, so services are less confined than
  under systemd. This is the largest loss.
- We maintain a C runner and a Python translator that follow systemd's documented behaviour, and have to look at
  new directives with each systemd release.
- About 50 MB more memory than with systemd on the light image in a virtual machine, with a similar boot time (12 s and 13 s).
- `systemctl isolate` works only from rescue and emergency mode, and automounts are mounted at boot.

Limits and tests are in the [package README](../../../packages/taoci-dinit/README.md).
