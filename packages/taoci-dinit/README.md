# taoci-dinit

Runs Taoci GNU/Linux with [dinit](https://davmac.org/projects/dinit/) as PID 1, from the systemd unit files that Debian's packages already ship. At every boot `unit2dinit` translates the units into dinit services, so nothing needs a second set of service files.

systemd stays installed. udev, logind, the journal, tmpfiles, sysusers and `systemd --user` still come from it, and one kernel word starts the whole system with it again.

## Parts

- **`unit2dinit`** (`unitlib/`, Python) reads units, drop-ins, presets and generators, writes the dinit services and reports everything that does not carry over.
- **`unit-exec`** (`src/unit-exec.c`) runs one unit: user, limits, control group, mounts, sockets, readiness, watchdog, timeouts, restarts and the start and stop commands.
- **`systemctl`** talks to dinit when dinit runs the system and hands over to systemd's own program otherwise.
- **`taoci-managerd`** answers `org.freedesktop.systemd1` on the bus for logind, polkit, D-Bus activation and suspend, and runs timers and path units. `systemd-run` works through it.
- **`init`** mounts what PID 1 has to mount, runs the translator and starts dinit. If dinit, `unit-exec` or Python is missing it says so and starts systemd.

## Using it

New images have it. On an installed system, reboot after installing it:

```bash
sudo apt install taoci-dinit
```

`systemctl`, `journalctl` and `/etc/systemd/system` work as before, `systemctl daemon-reload` translates again. To see what a unit loses, or what became of it:

```bash
unit2dinit --check ./my.service     # exit code 1 if it is refused
unit2dinit --show cups.service      # the dinit service and the plan for unit-exec
```

## Going back to systemd

For one boot, pick "Taoci with systemd" in GRUB ("Live (systemd instead of dinit)" on the live image) or add `taoci.init=systemd` to the kernel command line. For good, boot that entry first, because the package refuses to be removed while dinit runs the system:

```bash
sudo apt purge taoci-dinit dinit
```

Enabled units and `/etc/systemd/system` are the same files under both, so there is nothing to convert in either direction.

## What is supported

Every setting in a unit gets one of these answers, and an unknown one is reported too, so a new systemd release cannot add something that gets lost quietly. The tables are in [`unitlib/directives.py`](unitlib/directives.py).

| Answer | Meaning | Examples |
| --- | --- | --- |
| handled | works | all service types, `Exec*=`, `Restart=`, `EnvironmentFile=`, `User=`, `After=`, `Requires=`, `BindsTo=`, `Conflicts=`, `OnFailure=`, conditions, sockets, timers, paths, mounts, `ProtectSystem=`, capabilities, `MemoryMax=` |
| hardening | the service runs without this protection | `SystemCallFilter=`, `DeviceAllow=`, `IPAddressDeny=`, `RestrictNamespaces=` |
| degraded | left out, behaviour can differ a little | `CPUAffinity=`, `OOMPolicy=`, `SuccessAction=`, `MaxConnections=` |
| refused | the unit fails to start and says why | `RootImage=`, `NetworkNamespacePath=`, `LoadCredentialEncrypted=`, `BindToDevice=`, `WakeSystem=` |

Other limits:

- **Services have less protection than under systemd.** Seccomp, device and network filters are not applied. If you depend on them, boot with systemd.
- Automounts are mounted at boot. `DynamicUser=` gives a private numeric ID without a name.
- `systemctl isolate` only works from rescue and emergency mode, to go on with the normal boot.
- A dependency cycle is cut at its weakest link, and the report names it.
- Shut down with `systemctl` or the desktop. `dinitctl shutdown` skips the ordered stop.
- `systemd-analyze`, `systemd-nspawn --boot`, `machinectl` and portable services are untested.

`/run/taoci-dinit/report.json` holds the report of the running system.

## Building and testing

`./build-deb.sh out-dinit` builds both packages in Docker, `TAOCI_ARCH` picks the architecture. They reach the archive as package set `init`: put the packages of both architectures and one `SHA256SUMS` in a directory on the build host and run `packages/stage-set.sh init DIR`. A changed package needs a new version. The tests need Docker, the boot tests also KVM and a Taoci ISO:

```bash
make check                                   # translator
tests/lifecycle.sh out-dinit                 # real dinit in a container
tests/boot.sh taoci.iso out-dinit out-boot   # dinit, systemd, rescue and LightDM boots
tests/package.sh out-dinit out-boot          # install, reinstall, remove, purge
```

The image build runs the translator too and stops if a boot unit is refused (hook `0450-dinit`). Not tested yet: real hardware, emergency mode, and a system set up by the installer, with or without LUKS.
