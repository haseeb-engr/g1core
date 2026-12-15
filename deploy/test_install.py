# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Installs into a temporary folder, with stand-ins for the robot and systemd."""
import contextlib, io, json, os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import install as it  # noqa: E402

NET = {"lo": "127.0.0.1", "eth0": "192.168.123.164", "docker0": "172.17.0.1", "wlan0": "10.0.0.5"}


class Install(unittest.TestCase):
    def setUp(self):
        self.t = Path(tempfile.mkdtemp())
        self.conf, build = self.t / "conf", self.t / "build"
        (build / "lib").mkdir(parents=True)
        for n in ("g1core", "g1ctl", "g1say", "lib/libddsc.so.0", "lib/libddscxx.so.0", "THIRD-PARTY-LICENSES.txt"):
            (build / n).write_text("0.9.1 " + n)
        self.env = dict(os.environ, G1FLEET_CONFIG=str(self.conf), G1CORE_BUILD=str(build), G1CORE_VERSION="0.9.1")
        for a in (["key"], ["make", "New"]):
            subprocess.run([sys.executable, str(HERE.parent / "update/release.py"), *a], env=self.env, check=True, stdout=subprocess.DEVNULL)
        self.calls, self.version = [], None

        def systemctl(*c):
            self.calls.append(c)
            return subprocess.CompletedProcess(c, 0, "inactive\n")

        def get(path):
            return {"version": "0.9.1", "name": "R"} if "info" in path and self.calls else {"fresh": True} if "joints" in path else {}
        ps = [mock.patch.object(it, "HOME", self.t / "g1core"), mock.patch.object(it, "UNITS", self.t / "units"),
              mock.patch.object(it, "SIGNERS", (self.conf / "release-signers").read_text()),
              mock.patch.object(it, "systemctl", systemctl), mock.patch.object(it, "addresses", lambda: NET),
              mock.patch.object(it, "check_computer", lambda net: "eth7"), mock.patch.object(it, "get", get),
              mock.patch.object(it, "run", lambda *c, **k: subprocess.CompletedProcess(c, 0, ""))]
        for p in ps:
            p.start(); self.addCleanup(p.stop)
        self.addCleanup(shutil.rmtree, str(self.t))

    def go(self, answers, f=None):
        out = io.StringIO()
        with mock.patch("builtins.input", side_effect=answers), contextlib.redirect_stdout(out):
            f() if f else it.install(str(self.conf / "release"))
        return out.getvalue()

    def test_open_with_everything(self):
        out = self.go(['Robo "1"', "2", "y", "y", "3"])
        h = self.t / "g1core"
        toml = (h / "g1core.toml").read_text()
        for line in ('name = "Robo \\"1\\""', 'interface = "wlan0"', 'read = "open"', "camera = true", "also_paired = true"):
            self.assertIn(line + "\n", toml)
        self.assertIn("automatic = yes", (h / "update.ini").read_text())
        self.assertEqual((h / "started.wav").read_bytes(), (HERE / "started-female.wav").read_bytes())
        self.assertIn("--robot eth7 ", (self.t / "units/g1core.service").read_text())
        self.assertTrue(os.access(str(h / "g1core"), os.X_OK) and (h / "lib/libddsc.so.0").exists())
        self.assertIn("http://10.0.0.5:8701", out)

        # Again: settings stay, no questions. Then uninstall: only our files go.
        (h / "g1core.toml").write_text("mine"); (h / "notes.txt").write_text("keep"); (h / "data").mkdir()
        self.assertIn("are kept", self.go([]))
        self.assertEqual((h / "g1core.toml").read_text(), "mine")
        self.go([], lambda: it.uninstall(False))
        self.assertEqual(sorted(p.name for p in h.iterdir()), ["data", "g1core.toml", "notes.txt", "update.ini"])
        self.assertEqual(list((self.t / "units").iterdir()), [])
        with self.assertRaises(it.Stop):
            self.go(["n"], lambda: it.uninstall(True))
        self.go(["y"], lambda: it.uninstall(True))
        self.assertFalse(h.exists())

    def test_defaults_are_careful(self):
        self.go(["", "", "", ""])
        toml = (self.t / "g1core/g1core.toml").read_text()
        self.assertIn('read = "paired"', toml); self.assertNotIn("camera", toml)
        self.assertIn("automatic = no", (self.t / "g1core/update.ini").read_text())
        self.assertFalse((self.t / "g1core/started.wav").exists())
        self.assertFalse(any("g1core-announce" in c for c in self.calls))

    def test_never_goes_back_to_an_older_version(self):
        self.go(["", "", "", ""]); self.calls.clear()  # now it does not answer
        (self.t / "g1core/installed.json").write_text('{"version": "0.10.0"}')
        with self.assertRaisesRegex(it.Stop, "0.10.0 is installed"):
            self.go([])

    def test_refuses_changed_files(self):
        r = self.conf / "release"
        for name in ("release.json", "g1core-extras.tar", "g1core-robot.tar"):
            good = (r / name).read_bytes()
            (r / name).write_bytes(good.replace(b"0.9.1", b"0.9.2"))
            with self.assertRaises(it.Stop):
                self.go(["", "", "", ""])
            (r / name).write_bytes(good)
        self.assertFalse((self.t / "g1core").exists())
        self.assertEqual(it.outside(NET), ["wlan0"])

    def test_the_agent_understands_the_settings(self):
        agent = os.environ.get("G1CORE_BIN")
        if not agent:
            self.skipTest("set G1CORE_BIN")
        for read in ("open", "paired", None):
            s = {"name": 'Ü "x" \\', "interface": read and "wlan0", "read": read, "camera": True}
            f = self.t / "s.toml"; f.write_text(it.settings_file(s).replace("data_dir", "data_dir"))
            r = subprocess.run([agent, "--config", str(f), "clients"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            self.assertEqual((r.returncode, r.stdout), (0, b"Nobody has access over the network.\n"))


if __name__ == "__main__":
    unittest.main()
