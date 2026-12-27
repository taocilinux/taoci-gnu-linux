"""Translator tests: unit files in, dinit services, plans and report out. No root and no dinit needed."""
import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
from unitlib.translate import HARD, ORDER, REQ, WANT, Translator, dinit_name, slice_path, translate_all  # noqa: E402
from unitlib.unitfile import (UnitError, escape_path, parse_bool, parse_span, split_words, unescape)  # noqa: E402


class Case(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = self.tmp.name
        self.addCleanup(self.tmp.cleanup)
        for t in ("sysinit", "basic", "shutdown", "sockets", "timers", "paths", "multi-user"):
            self.unit(f"{t}.target", "[Unit]\nDescription=x\nDefaultDependencies=no\n")

    def file(self, path, text):
        path = os.path.join(self.root, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            f.write(text)

    def unit(self, name, text, where="usr/lib/systemd/system"):
        self.file(f"{where}/{name}", text)

    def link(self, path, to):
        path = os.path.join(self.root, path)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        os.symlink(to, path)

    def translate(self, *names):
        self.t = Translator(self.root, os.path.join(self.root, "out"))
        self.t.collect([n if "." in n else n + ".service" for n in names])
        self.t.settle()
        self.t.write(names[0] if "." in names[0] else names[0] + ".service")
        return self.t.nodes[names[0] if "." in names[0] else names[0] + ".service"]

    def service(self, body, unit="", name="a"):
        self.unit(f"{name}.service", f"[Unit]\n{unit}\n[Service]\n{body}\n")
        return self.translate(name)

    def plan(self, name):
        with open(f"{self.root}/out/plans/{name}") as f:
            return f.read().splitlines()

    def dinit(self, name):
        with open(f"{self.root}/out/services/{name}") as f:
            return f.read().splitlines()

    def levels(self, name="a.service"):
        return {(r["level"], r["what"].split("=")[0]) for r in self.t.report if r["unit"] == name}

    def assertPlan(self, *lines, name="a.service"):
        plan = self.plan(name)
        for line in lines:
            self.assertIn(line, plan)


class Parsing(Case):
    def test_words(self):
        self.assertEqual(split_words(r'''/bin/a "b c" 'd "e' f\x20g h\ti'''), ["/bin/a", "b c", 'd "e', "f g", "h\ti"])

    def test_spans(self):
        for text, usec in (("5", 5_000_000), ("1min 30s", 90_000_000), ("100ms", 100_000), ("2h", 7_200_000_000), ("infinity", None), ("1.5s", 1_500_000)):
            got = parse_span(text)
            self.assertEqual(got, usec if usec is not None else parse_span("infinity"), text)
        with self.assertRaises(UnitError):
            parse_span("soon")

    def test_bool(self):
        self.assertTrue(all(parse_bool(x) for x in ("yes", "1", "true", "on")))
        self.assertFalse(any(parse_bool(x) for x in ("no", "0", "false", "off")))
        with self.assertRaises(UnitError):
            parse_bool("perhaps")

    def test_escape(self):
        self.assertEqual(escape_path("/dev/disk/by-id/a b"), r"dev-disk-by\x2did-a\x20b")
        self.assertEqual(unescape(r"dev-disk-by\x2did").replace("-", "/"), "dev/disk/by/id")

    def test_names(self):
        self.assertEqual(dinit_name("getty@tty1.service"), "getty.at.tty1")
        self.assertEqual(dinit_name("dbus.socket"), "dbus.socket")
        self.assertEqual(slice_path("user-1000.slice"), "user.slice/user-1000.slice")

    def test_continuation_comment_and_reset(self):
        self.service("Type=oneshot\nExecStart=/bin/one \\\n# in between\n  two\nExecStart=\nExecStart=/bin/three")
        self.assertPlan("arg /bin/three")
        self.assertNotIn("arg /bin/one", self.plan("a.service"))


class Dependencies(Case):
    def two(self, unit_a, unit_b=""):
        self.unit("b.service", f"[Unit]\n{unit_b}\n[Service]\nExecStart=/bin/b\n")
        return self.service("ExecStart=/bin/a", unit_a)

    def test_requires_and_after(self):
        node = self.two("Requires=b.service\nAfter=b.service")
        self.assertEqual(node.edges["b.service"], REQ)
        self.assertIn("depends-ms: b", self.dinit("a"))

    def test_wants_and_after(self):
        self.assertEqual(self.two("Wants=b.service\nAfter=b.service").edges["b.service"], WANT)
        self.assertIn("waits-for: b", self.dinit("a"))

    def test_after_alone_does_not_start(self):
        self.assertEqual(self.two("After=b.service").edges["b.service"], ORDER)
        self.assertIn("after: b", self.dinit("a"))
        self.assertNotIn("b.service", self.t.boot_set("a.service"))

    def test_before_is_after_reversed(self):
        self.two("", "Before=a.service")
        self.assertEqual(self.t.nodes["a.service"].edges.get("b.service"), None)     # b was never referred to
        self.translate("a", "b")
        self.assertEqual(self.t.nodes["a.service"].edges["b.service"], ORDER)

    def test_wants_without_order_does_not_wait(self):
        node = self.two("Wants=b.service")
        self.assertNotIn("b.service", node.edges)
        self.assertPlan("pull b.service b")

    def test_binds_to(self):
        self.assertEqual(self.two("BindsTo=b.service\nAfter=b.service").edges["b.service"], HARD)
        self.assertIn("depends-on: b", self.dinit("a"))

    def test_requisite_and_conflicts(self):
        self.two("Requisite=b.service\nAfter=b.service")
        self.assertPlan("requisite b.service")
        self.two("Conflicts=b.service")
        self.assertPlan("conflict b.service b")
        self.assertPlan("conflict a.service a", name="b.service")       # works both ways

    def test_conflict_loser_stays_out_of_the_boot(self):
        """LightDM and plymouth-quit: multi-user.target wants both, only one may start."""
        self.unit("multi.target", "[Unit]\nWants=dm.service quit.service\n")
        self.unit("quit.service", "[Service]\nType=oneshot\nExecStart=/bin/q\n")
        self.unit("dm.service", "[Unit]\nConflicts=quit.service\nAfter=quit.service\nOnFailure=quit.service\n[Service]\nExecStart=/bin/d\n")
        t = translate_all(self.root, self.root + "/out", "multi.target")
        with open(self.root + "/out/bootset") as f:
            boot = f.read().split()
        self.assertIn("dm.service", boot)
        self.assertNotIn("quit.service", boot)
        with open(self.root + "/out/services/multi.target") as f:
            text = f.read()
        self.assertIn("waits-for: dm\n", text)
        self.assertNotIn("waits-for: quit", text)
        self.assertFalse([p for p in t.nodes["multi.target"].plan if p.startswith(("hold", "pull"))])
        self.assertIn("onfailure quit", t.nodes["dm.service"].plan)

    def test_missing_and_masked(self):
        self.link("etc/systemd/system/m.service", "/dev/null")
        node = self.service("ExecStart=/bin/a", "Wants=nowhere.service m.service\nAfter=nowhere.service m.service")
        self.assertFalse({"nowhere.service", "m.service"} & set(node.edges))
        self.assertIsNone(node.refused)
        node = self.service("ExecStart=/bin/a", "Requires=nowhere.service")
        self.assertIn("nowhere.service", node.refused)

    def test_cycle_is_cut_and_reported(self):
        self.two("Wants=b.service\nAfter=b.service", "After=a.service")
        edges = [("a", "b") for _ in range(1) if "b.service" in self.t.nodes["a.service"].edges and self.t.nodes["a.service"].edges["b.service"] >= ORDER]
        back = self.t.nodes["b.service"].edges.get("a.service", 0)
        self.assertTrue(edges)
        self.assertLessEqual(back, 0)
        self.assertTrue(any("cycle" in (r["what"] + r["why"]).lower() for r in self.t.report))

    def test_unordered_binds_to_gives_way(self):
        """zram-generator: the swap needs its setup first, and the setup is bound to the swap without an order."""
        self.two("Requires=b.service\nAfter=b.service", "BindsTo=a.service")
        self.assertEqual(self.t.nodes["a.service"].edges["b.service"], REQ)
        self.assertNotIn("a.service", self.t.nodes["b.service"].edges)
        self.assertIn("a.service", self.t.nodes["b.service"].part_of)

    def test_wants_directory_alias_and_dropin(self):
        self.unit("b.service", "[Service]\nExecStart=/bin/b\n[Install]\nAlias=bee.service\n")
        self.link("etc/systemd/system/bee.service", "/usr/lib/systemd/system/b.service")
        self.link("etc/systemd/system/multi-user.target.wants/b.service", "/usr/lib/systemd/system/b.service")
        self.unit("a.service.d/10.conf", "[Unit]\nWants=bee.service\nAfter=bee.service\n[Service]\nUser=daemon\n", "etc/systemd/system")
        node = self.service("ExecStart=/bin/a")
        self.assertEqual(node.edges["b.service"], WANT)
        self.assertPlan("user daemon")
        self.translate("multi-user.target")
        self.assertIn("b.service", self.t.boot_set("multi-user.target"))

    def test_template_instance_and_specifiers(self):
        self.unit("t@.service", "[Unit]\nDescription=for %i\n[Service]\nExecStart=/bin/t %i %I %n %p 100%%\n")
        self.translate("t@a\\x2db-c.service")
        self.assertPlan("arg a\\\\x2db-c", "arg a-b/c", "arg t", "arg 100%", name="t@a\\x2db-c.service")


class Service(Case):
    def test_simple(self):
        self.service('ExecStart=/bin/a -x "two words"')
        self.assertPlan("type simple", "exec start . 3", "arg /bin/a", "arg -x", "arg two words", "restart no")
        self.assertIn("type = process", self.dinit("a"))
        self.assertIn("ready-notification = pipevar:TAOCI_READY_FD", self.dinit("a"))

    def test_oneshot(self):
        self.service("Type=oneshot\nRemainAfterExit=yes\nExecStart=/bin/a\nExecStart=-/bin/b")
        self.assertPlan("type oneshot", "remain 1", "exec start - 1")
        self.assertIn("type = scripted", self.dinit("a"))

    def test_types(self):
        self.unit("dbus.socket", "[Socket]\nListenStream=/run/bus\n")
        self.unit("dbus.service", "[Service]\nExecStart=/bin/bus\n")
        for t, extra in (("notify", ""), ("exec", ""), ("idle", ""), ("notify-reload", ""), ("forking", "PIDFile=/run/a.pid\n"), ("dbus", "BusName=org.a\n")):
            self.assertIsNone(self.service(f"Type={t}\n{extra}ExecStart=/bin/a").refused, t)
            self.assertPlan(f"type {t}")
        self.assertIsNotNone(self.service("Type=magic\nExecStart=/bin/a").refused)
        self.assertIsNotNone(self.service("Type=dbus\nExecStart=/bin/a").refused)
        self.assertIsNotNone(self.service("Type=simple\nExecStart=/bin/a\nExecStart=/bin/b").refused)
        self.assertIsNotNone(self.service("Type=simple").refused)

    def test_exec_phases_and_prefixes(self):
        self.service("ExecCondition=/bin/c\nExecStartPre=-/bin/p\nExecStart=@/bin/a name\nExecStartPost=+/bin/q\nExecReload=/bin/r $MAINPID\nExecStop=/bin/s\nExecStopPost=!/bin/x")
        self.assertPlan("exec condition . 1", "exec pre - 1", "exec start @ 2", "exec post + 1", "exec reload . 2", "arg $MAINPID", "exec stop . 1", "exec stoppost ! 1")

    def test_environment(self):
        self.service('Environment=A=1 "B=two words"\nEnvironmentFile=-/etc/default/a\nEnvironmentFile=/etc/a\nPassEnvironment=TERM\nUnsetEnvironment=X\nExecStart=/bin/a $A ${B}')
        self.assertPlan("env A=1", "env B=two words", "envfile -/etc/default/a", "envfile /etc/a", "passenv TERM", "unsetenv X", "arg $A", "arg ${B}")

    def test_users(self):
        self.service("User=daemon\nGroup=adm\nSupplementaryGroups=audio video\nUMask=0077\nWorkingDirectory=-/srv\nExecStart=/bin/a")
        self.assertPlan("user daemon", "group adm", "supgroup audio", "supgroup video", "umask 0077", "workdir -/srv")

    def test_restart(self):
        self.service("Restart=on-failure\nRestartSec=2\nSuccessExitStatus=3 SIGUSR1\nRestartPreventExitStatus=4\nExecStart=/bin/a", "StartLimitBurst=2\nStartLimitIntervalSec=1min")
        self.assertPlan("restart on-failure", "restartsec 2000000", "startlimit 2 60000000", "okstatus exit 3", "okstatus signal 10", "norestart exit 4")
        self.assertIsNotNone(self.service("Type=oneshot\nRestart=always\nExecStart=/bin/a").refused)
        self.assertIn("restart = no", self.dinit("a"))      # unit-exec restarts, dinit does not

    def test_timeouts_and_kill(self):
        self.service("TimeoutSec=7\nKillMode=mixed\nKillSignal=SIGINT\nSendSIGKILL=no\nExecStart=/bin/a")
        self.assertPlan("tstart 7000000", "tstop 7000000", "killmode mixed", "killsig 2", "sendkill 0")

    def test_manager_defaults(self):
        self.file("usr/lib/systemd/system.conf.d/50.conf", "[Manager]\nDefaultTimeoutStopSec=15s\n")
        self.service("ExecStart=/bin/a")
        self.assertPlan("tstop 15000000")

    def test_security_that_is_kept(self):
        self.service("NoNewPrivileges=yes\nProtectSystem=strict\nPrivateTmp=yes\nCapabilityBoundingSet=CAP_NET_ADMIN\nAmbientCapabilities=CAP_NET_ADMIN\nReadWritePaths=/srv\nExecStart=/bin/a")
        self.assertPlan("nnp 1", "protectsystem strict", "privatetmp 1", "capbound 1000", "capambient 1000", "rw /srv")
        self.assertEqual(self.levels(), set())

    def test_unsupported_is_reported(self):
        node = self.service("SystemCallFilter=@system-service\nDeviceAllow=/dev/null rw\nIPAddressDeny=any\nExecStart=/bin/a")
        self.assertIsNone(node.refused)
        self.assertLessEqual({("hardening", "SystemCallFilter"), ("hardening", "DeviceAllow"), ("hardening", "IPAddressDeny")}, self.levels())

    def test_left_out_settings_are_reported(self):
        self.service("MountFlags=slave\nSyslogLevel=debug\nPermissionsStartOnly=yes\nExecStart=/bin/a", "RefuseManualStop=yes")
        self.assertEqual({("degraded", "MountFlags"), ("degraded", "SyslogLevel"), ("degraded", "PermissionsStartOnly"), ("note", "RefuseManualStop")},
                         self.levels())
        self.unit("b.socket", "[Socket]\nListenStream=80\nMaxConnections=5\nPassPacketInfo=yes\nService=a.service\n")
        self.translate("b.socket")
        self.assertEqual({("degraded", "MaxConnections"), ("degraded", "PassPacketInfo")}, self.levels("b.socket"))

    def test_unknown_directive_is_reported(self):
        self.service("ExecStart=/bin/a\nFrobnicate=yes")
        self.assertTrue(any(w == "Frobnicate" for _, w in self.levels()))

    def test_refused_service_fails_with_the_reason(self):
        self.service("RootImage=/x.img\nExecStart=/bin/a")
        self.assertIn(("refused", "RootImage"), self.levels())
        self.assertTrue(any(line.startswith("refuse RootImage") for line in self.plan("a.service")))

    def test_no_injection_through_values(self):
        self.service("Environment=\"A=x\\ncommand = /bin/evil\"\nExecStart=/bin/a", "Description=one\\ntwo")
        self.assertPlan("env A=x\\ncommand = /bin/evil")
        self.assertEqual(sum(line.startswith("command") for line in self.dinit("a")), 1)


class OtherUnits(Case):
    def test_socket(self):
        self.unit("a.socket", "[Socket]\nListenStream=/run/a.sock\nListenStream=8080\nListenDatagram=[::1]:53\nSocketMode=0660\nSocketUser=daemon\nFileDescriptorName=x\n")
        self.service("ExecStart=/bin/a")
        self.translate("a.socket")
        self.assertPlan("kind socket", "listen stream /run/a.sock", "listen stream 8080", "listen dgram [::1]:53", "mode 0660", "user daemon", "fdname x",
                        "service a.service", "dservice a", "accept 0", name="a.socket")
        self.translate("a")
        self.assertPlan("socket a.socket")

    def test_socket_accept_needs_a_template(self):
        self.unit("a.socket", "[Socket]\nListenStream=1\nAccept=yes\n")
        self.assertIsNotNone(self.translate("a.socket").refused)
        self.unit("a@.service", "[Service]\nExecStart=/bin/a %i\nStandardInput=socket\n")
        self.assertIsNone(self.translate("a.socket").refused)
        self.assertPlan("accept 1", "service a@.service", name="a.socket")

    def test_timer(self):
        self.unit("a.timer", "[Timer]\nOnCalendar=daily\nOnBootSec=5min\nPersistent=yes\nRandomizedDelaySec=1h\n")
        self.service("Type=oneshot\nExecStart=/bin/a")
        node = self.translate("a.timer")
        self.assertEqual(node.meta["timer"], {"calendar": ["daily"], "persistent": True, "random": 3_600_000_000, "spans": [("OnBootSec", 300_000_000)]})
        self.assertEqual(node.meta["triggers"], "a.service")
        self.assertNotIn("a.service", self.t.boot_set("a.timer"))

    def test_path(self):
        self.unit("a.path", "[Path]\nPathExists=/run/x\nMakeDirectory=yes\n")
        self.service("ExecStart=/bin/a")
        node = self.translate("a.path")
        self.assertEqual([tuple(w) for w in node.meta["watch"]["paths"]], [("PathExists", "/run/x")])
        self.assertTrue(self.t.graph()["a.path"]["path"].endswith("a.path"))

    def test_mount(self):
        self.unit("srv-x.mount", "[Mount]\nWhat=tmpfs\nWhere=/srv/x\nType=tmpfs\nOptions=size=1m\n")
        self.translate("srv-x.mount")
        self.assertPlan("kind mount", "what tmpfs", "where /srv/x", "fstype tmpfs", "options size=1m", name="srv-x.mount")

    def test_requires_mounts_for(self):
        self.unit("srv-x.mount", "[Mount]\nWhat=tmpfs\nWhere=/srv/x\nType=tmpfs\n")
        self.unit("local-fs.target", "[Unit]\nWants=srv-x.mount\n")
        self.unit("a.service", "[Unit]\nRequiresMountsFor=/srv/x/y\n[Service]\nExecStart=/bin/a\n")
        self.translate("a", "local-fs.target")
        self.assertGreaterEqual(self.t.nodes["a.service"].edges["srv-x.mount"], REQ)


class Output(Case):
    def test_files(self):
        self.unit("b.service", "[Service]\nExecStart=/bin/b\n")
        self.link("etc/systemd/system/multi-user.target.wants/b.service", "/usr/lib/systemd/system/b.service")
        self.link("etc/systemd/system/default.target", "/usr/lib/systemd/system/multi-user.target")
        out = f"{self.root}/out"
        translate_all(self.root, out)
        with open(f"{out}/bootset") as f:
            self.assertIn("b.service\n", f.read())
        with open(f"{out}/graph.json") as f:
            self.assertTrue(json.load(f)["b.service"]["boot"])
        first = sorted(os.listdir(f"{out}/services"))
        translate_all(self.root, out)
        self.assertEqual(first, sorted(os.listdir(f"{out}/services")))

    def test_check_exit_status(self):
        tool = os.path.join(os.path.dirname(HERE), "sbin", "unit2dinit")
        self.unit("good.service", "[Service]\nExecStart=/bin/a\n")
        self.unit("bad.service", "[Service]\nRootImage=/x\nExecStart=/bin/a\n")
        run = [sys.executable, "-B", tool, "--root", self.root, "--check"]
        self.assertEqual(subprocess.run([*run, "good"], capture_output=True).returncode, 0)
        r = subprocess.run([*run, "bad"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("refused: bad.service: RootImage", r.stdout)

    def test_every_plan_key_is_known_to_the_runner(self):
        """unit-exec refuses a plan with a key it does not know, so the two must agree."""
        import re
        with open(os.path.join(os.path.dirname(HERE), "src", "unit-exec.c")) as f:
            source = f.read()
        known = set(re.findall(r'(?:IS|STR|INT|OCT|SPAN|LIST)\("(\w+)"', source))
        with open(os.path.join(os.path.dirname(HERE), "unitlib", "translate.py")) as f:
            used = set(re.findall(r'\badd\("(\w+)"', f.read()))
        self.assertEqual(used - known, set())


class Credentials(unittest.TestCase):
    def test_smbios(self):
        import base64
        import importlib.machinery
        import importlib.util
        path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "lib", "import-credentials")
        loader = importlib.machinery.SourceFileLoader("import_credentials", path)
        mod = importlib.util.module_from_spec(importlib.util.spec_from_loader("import_credentials", loader))
        loader.exec_module(mod)
        oem = [b"io.systemd.credential:plain=a=b", b"io.systemd.credential.binary:bin=" + base64.b64encode(b"x\0y"),
               b"io.systemd.credential:../evil=1", b"io.systemd.credential.binary:broken=%%%", b"something else"]
        table = bytes([1, 6, 0, 0, 1, 2]) + b"Maker\0Model\0\0" + bytes([11, 5, 1, 0, len(oem)]) + b"\0".join(oem) + b"\0\0" + bytes([127, 4, 2, 0]) + b"\0\0"
        with tempfile.TemporaryDirectory() as d:
            with open(d + "/DMI", "wb") as f:
                f.write(table)
            mod.main(d + "/DMI", d + "/out")
            self.assertEqual(sorted(os.listdir(d + "/out")), ["bin", "plain"])
            with open(d + "/out/bin", "rb") as f:
                self.assertEqual(f.read(), b"x\0y")


if __name__ == "__main__":
    unittest.main()
