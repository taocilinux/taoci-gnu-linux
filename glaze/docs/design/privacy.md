# Privacy, security and getting past the Great Firewall

Taoci ships hardened and private by default, and a user in mainland China can get a working
connection out without leaving the desktop. Everything is preconfigured, stays light, and every
choice can be changed from Glaze Settings or one config file.

## Who it's for

The censorship part targets the Great Firewall (GFW). Tor is mostly blocked there, bridges
included, foreign DNS-over-TLS (port 853) and most foreign DoH servers are blocked, and plain VPN
protocols (OpenVPN, WireGuard) get fingerprinted and cut. What works is a proxy that looks like
ordinary HTTPS (VLESS + Reality, Hysteria2, Trojan, Shadowsocks 2022) to a server outside China
that the user owns or rents. Taoci gives them the client, set up properly. It does not ship or
recommend servers.

Users outside China get the same privacy and hardening, plus Tor for when they need it.

## Goals

- Private by default: no telemetry (already true), encrypted DNS, random MAC per Wi-Fi network,
  strict browser tracking protection.
- Hardened by default: firewall, AppArmor and unattended security updates (taoci-security-defaults,
  already shipped), plus stricter kernel settings.
- One paste to get through the GFW: paste a share link (`vless://`, `hy2://`, `trojan://`, `ss://`)
  or a subscription URL, flip the switch, the whole system goes through it.
- Three tiers as metapackages, each preconfigured, each one adding to the one below.
- One source of truth, `/etc/taoci/privacy.toml`, edited by the Settings page or by hand, applied by
  `taoci-privacy apply`.
- Light: no always-on daemon the user didn't turn on, nothing heavier than one Go binary per feature.

## Non-goals

- Running or selling proxy servers, bundling server lists or "free nodes".
- A full Tails-style amnesic mode.
- A GUI for every sing-box option. Advanced users edit the sing-box JSON directly (see Escape hatch).
- Anti-forensics, full-disk encryption changes (the installer already offers LUKS).

## Anti-goals (it failed if)

- The default install is slower or uses noticeably more RAM than today.
- DNS or traffic leaks outside the proxy while the kill switch is on.
- A setting in the UI and the file on disk disagree.
- An upgrade overwrites a user's edited config.
- Turning the proxy on breaks the apt mirror, the clock or captive portals with no way back.

## Tiers

| Package | Adds | Running when untouched |
|---|---|---|
| `taoci-privacy` (default, on the ISO) | dnscrypt-proxy as the system resolver (DNSCrypt and DoH on port 443, Quad9, Mullvad and Cloudflare, no-log servers only), a different Wi-Fi MAC address per network, IPv6 privacy addresses, TCP timestamps off, a stricter Firefox (strict tracking protection, HTTPS-only, no prefetch, no telemetry) | dnscrypt-proxy |
| `taoci-privacy-plus` | sing-box (TUN or local proxy, VLESS/Reality, Trojan, Hysteria2, Shadowsocks, fastest link wins, Chinese sites go direct), Tor with snowflake or obfs4 bridges, new USB devices blocked while the screen is locked (keyboards and mice always work) | the USB lock watcher; proxy and Tor only once switched on |
| `taoci-privacy-full` | the strict kill switch, Firefox and Thunderbird in Firejail | nothing extra until switched on |

Each tier depends on the one below. Removing a tier turns off what it added and puts the rest back.
The ISO ships `taoci-privacy`, the other two come from the Taoci apt repo (sing-box is imported from
its GitHub releases, checked against GitHub's digest). The base hardening sysctls (kptr_restrict,
unprivileged BPF and so on) stay in `taoci-security-defaults`.

## Configuration

Three layers, read in order: Taoci's defaults in `/usr/share/taoci/privacy.toml`, each installed
tier's own defaults in `/usr/share/taoci/privacy.d/` (plus turns the USB lock on, full turns the
sandbox on), then `/etc/taoci/privacy.toml`, which only holds what the user changed (0600, it can hold
proxy links). Package upgrades never touch the user's file and nothing is a conffile.

```toml
[dns]
mode = "encrypted"            # encrypted | system
servers = ["auto"]            # auto | quad9 | mullvad | cloudflare
[mac]
wifi = "stable"               # stable | random | off
[proxy]
enabled = false
mode = "tun"                  # tun | system (127.0.0.1:2080)
links = []                    # vless://, trojan://, hy2://, ss://
subscription = ""             # link list, sing-box JSON or Clash YAML
route = "bypass-cn"           # bypass-cn | all | tor
[tor]
enabled = false
bridges = "snowflake"         # snowflake | obfs4 | none
[killswitch]
enabled = false
[usb]
block_when_locked = false
[sandbox]
enabled = false
```

`taoci-privacy` is one Python script (stdlib only, python3-yaml for Clash subscriptions):

- `apply` validates everything, writes the generated configs and starts or stops services. It only
  rewrites files whose content changed and prints them, so a second run prints "nothing to change".
- `set KEY VALUE`, `reset KEY` and `killswitch on|off` edit the user file and apply; if apply fails,
  the old file goes back so the file always matches what's running.
- `status` prints JSON for Settings, with links cut down to scheme, host and port.

Generated files: `/etc/taoci/generated/` (dnscrypt-proxy.toml, sing-box.json, the cached
subscription), `/etc/tor/taoci-torrc`, `/etc/NetworkManager/conf.d/50-taoci-privacy.conf`,
`/etc/nftables.d/30-taoci-killswitch.nft` and `/etc/resolv.conf`. systemd drop-ins point dnscrypt-proxy,
sing-box and Tor at them, so Debian's own config files stay untouched. Settings calls the script
through pkexec (polkit action `org.taoci.privacy.apply`).

The kill switch drops all output except loopback, the TUN device, the LAN, DHCP, Tor's own user and
sockets carrying sing-box's routing mark (0x2023). That covers the proxy servers, their DNS and the
direct traffic for Chinese sites without listing IPs, so it keeps working when a server's address
changes. It's included from `/etc/nftables.conf`, so it's back after a reboot.

## Settings page

New Glaze Settings page, Privacy & Security:

```
Privacy & Security
  Tier            [ Privacy ▾ ]  (Plus and Full need installing: button runs the install)
  Encrypted DNS   [on]   Provider [ Automatic ▾ ]
  Wi-Fi address   [ Different per network ▾ ]
  ─ Get past network blocks ─────────────────────────────
  Proxy           [off]  Paste link or subscription [__________] [Test]
  Route           ( ) Everything  (•) Skip Chinese sites
  Tor             [off]  Bridges [ Snowflake ▾ ]
  Kill switch     [off]  (Full)
  ─ Devices ─────────────────────────────────────────────
  Block new USB devices while locked  [on]  (Plus)
```

Controls the installed tier can't do are shown greyed with the package that enables them. Every
change writes privacy.toml through the helper and shows the helper's result. Test measures latency
through each link and reports which one works.

## Sourcing

- dnscrypt-proxy, tor, lyrebird, snowflake-client, usbguard, firejail: Debian, already in 26.12.
- sing-box: not in Debian. Imported into the Taoci apt repo from SagerNet's signed GitHub releases
  (`releases.list` in taoci-apt, amd64 and arm64), pinned to stable releases.
- geosite/geoip rule sets for `bypass-cn`: shipped in `taoci-privacy-plus`, refreshed through the
  proxy by a weekly timer.

## Approaches considered

1. Separate apps (Tor Browser, a v2rayN-style GUI, a DNS tool). Heavy, three UIs, no single config.
2. One `taoci-privacy` helper + config file driving Debian packages and sing-box, with a Settings
   page on top. Chosen: light, one source of truth, scriptable, fits how taoci-tools-helper works.
3. Rebuild everything into one custom daemon. Most control, most code to maintain and audit.

## Decisions from review

These were open after the first draft and are settled here.

- **Config file.** Defaults live in `/usr/share/taoci/privacy.toml` (package-owned, upgraded freely),
  user choices in `/etc/taoci/privacy.toml` (not a conffile, only the keys the user changed, plus
  `schema = 1`). `apply` merges them, so upgrades never prompt and never overwrite edits.
  `status` redacts links and the subscription URL to host:port.
- **DNS when the proxy is on.** sing-box owns DNS (FakeIP inside the TUN, remote DoH through the
  tunnel, Chinese domains to a domestic resolver when `route = "bypass-cn"`). dnscrypt-proxy stops
  while the proxy runs and comes back when it's off. One resolver on port 53 at a time.
- **Link failover.** Runtime, not at apply: all links go in a sing-box `urltest` group. Test only
  reports, it doesn't reorder.
- **Subscriptions.** Formats: base64 share-link lists, sing-box JSON outbounds, Clash YAML proxies.
  First fetch goes through the first pasted link if there is one, else direct; if both fail the page
  says so and offers pasting the subscription's content instead.
- **Tor.** Separate from the proxy, never a silent fallback. Tor on means a SOCKS port (9050) plus a
  "Tor" outbound the user can pick as the route; system-wide Tor only when the proxy is off and Tor
  is chosen as the route. Proxy and Tor both on: proxy wins, Tor stays SOCKS-only.
- **USBGuard.** Allowlist is generated on first boot of the installed system, not in the live
  session. Keyboards and mice (HID class) are always allowed. The lock signal is logind's
  `LockedHint`; Glaze's lock screen has to set it, which is Glaze work and part of this project.
- **Rule sets.** SagerNet's geosite-cn and geoip-cn rule sets, downloaded through the proxy on first
  start and refreshed weekly, cached in `/var/lib/taoci-privacy`. Not vendored for now: their
  licence isn't stated upstream.
- **Firejail.** Profiles for Firefox ESR and Thunderbird, the two the ISO ships.

- **Kill switch.** Strict: once on, it survives reboots and nothing leaves the machine (NTP and
  captive portal checks included) until the proxy is up. Way out: `taoci-privacy killswitch off`
  from a TTY, or the Settings toggle.

## Left to the builder

- sing-box config template details (DNS inside TUN, fake-IP vs real-IP, sniffing).
- How the Settings page installs a higher tier (reuse taoci-tools-helper's allow-listed install).
- A leak test with the kill switch on, on real hardware.
