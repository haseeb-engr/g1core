# SPDX-License-Identifier: Apache-2.0
# Author: Muhammad Haseeb <muhammad.haseeb@iosb-ina.fraunhofer.de>
"""Runs releases and updater on one computer with a stand-in for g1core."""
import functools, hashlib, http.server, json, os, shutil, socket, subprocess, sys, tempfile, threading, time, unittest
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
# A small g1core: serves its version; "broken" ones stop at once, "blind" ones have no data.
FAKE = '''#!/usr/bin/python3
# version {v}
import http.server, json, sys
if "{kind}" == "broken": sys.exit(1)
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        d = {{"name": "R", "version": "{v}", "fresh": "{kind}" != "blind"}}
        b = json.dumps(d).encode(); self.send_response(200); self.end_headers(); self.wfile.write(b)
http.server.ThreadingHTTPServer.allow_reuse_address = True
http.server.ThreadingHTTPServer(("127.0.0.1", {port}), H).serve_forever()
'''
RESTART = '''#!/bin/bash
cd {home}; [ -f pid ] && kill $(cat pid) 2>/dev/null; sleep 0.3
setsid ./g1core >/dev/null 2>&1 </dev/null & echo $! > pid
'''


class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a): pass


class Updates(unittest.TestCase):
    def setUp(self):
        self.t = Path(tempfile.mkdtemp())
        self.home, self.conf = self.t / "g1core", self.t / "conf"
        self.home.mkdir(); (self.conf / "release").mkdir(parents=True)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0)); self.port = s.getsockname()[1]
        self.env = dict(os.environ, G1FLEET_CONFIG=str(self.conf), G1CORE_HOME=str(self.home), G1CORE_PORT=str(self.port),
                        G1CORE_RESTART=str(self.t / "restart"), G1CORE_CHECK_S="9", G1CORE_BUILD=str(self.t / "build"))
        (self.t / "restart").write_text(RESTART.format(home=self.home)); (self.t / "restart").chmod(0o755)
        self.build("0.1.0", "good", self.home)
        shutil.copy(str(HERE / "g1core_update.py"), str(self.home)); (self.home / "g1core.toml").write_text("mine")
        self.dev("key"); shutil.copy(str(self.conf / "release-signers"), str(self.home))
        self.web = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(self.conf / "release")))
        threading.Thread(target=self.web.serve_forever, daemon=True).start()
        self.ini("no")
        subprocess.run([str(self.t / "restart")]); time.sleep(1)

    def tearDown(self):
        self.web.shutdown(); self.web.server_close()
        subprocess.run("kill $(cat {}/pid)".format(self.home), shell=True, stderr=subprocess.DEVNULL)
        shutil.rmtree(str(self.t))

    def ini(self, automatic):
        (self.home / "update.ini").write_text("[update]\nurl = http://127.0.0.1:{}\nautomatic = {}\n".format(self.web.server_port, automatic))

    def build(self, v, kind, where):
        where.mkdir(exist_ok=True)
        for n in ("g1core", "g1ctl"):
            (where / n).write_text(FAKE.format(v=v, kind=kind, port=self.port)); (where / n).chmod(0o755)
        (where / "lib").mkdir(exist_ok=True)
        for n in ("g1say", "lib/libddsc.so.0", "lib/libddscxx.so.0", "THIRD-PARTY-LICENSES.txt"):
            (where / n).write_text("x")

    def dev(self, *a, **env):
        return subprocess.run([sys.executable, str(HERE / "release.py"), *a], env=dict(self.env, **env), stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout.decode()

    def release(self, v, kind="good", **env):
        self.build(v, kind, self.t / "build")
        self.assertIn("release " + v, self.dev("make", "Better", G1CORE_VERSION=v, **env))

    def robot(self, command):
        subprocess.run([sys.executable, str(self.home / "g1core_update.py"), command], env=self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        f = self.home / "update-status.json"
        return json.loads(f.read_text()) if f.exists() else {}

    def version(self):
        with urllib.request.urlopen("http://127.0.0.1:{}/".format(self.port), timeout=3) as r: return json.load(r)["version"]

    def upload(self, data):
        (self.home / "update-upload.tar").write_bytes(data)
        return self.robot("install")["message"]

    def test_offers_then_installs_when_asked(self):
        self.release("0.1.1")
        self.assertEqual(self.robot("check")["available"], {"version": "0.1.1", "notes": "Better"})
        self.assertEqual(self.version(), "0.1.0")
        s = self.robot("install")
        self.assertEqual((s["state"], s["available"], self.version()), ("done", None, "0.1.1"))
        self.assertIsNone(self.robot("check")["available"])
        self.assertEqual((self.home / "g1core.toml").read_text(), "mine")

    def test_takes_back_what_does_not_work(self):
        self.ini("yes")
        bad = self.t / "bad.py"; bad.write_text("not python")
        for v, kind, env in (("0.1.1", "broken", {}), ("0.1.2", "blind", {}), ("0.1.3", "good", {"G1CORE_UPDATER": str(bad)})):
            self.release(v, kind, **env)
            s = self.robot("check")
            self.assertEqual((s["state"], self.version()), ("failed", "0.1.0"), s)
            self.assertIn("Version 0.1.0 is back", s["message"])
            before = time.time(); self.robot("check")
            self.assertLess(time.time() - before, 5, "must not try again by itself")
        self.release("0.1.4"); self.robot("check")
        self.assertEqual(self.version(), "0.1.4")

    def test_refuses_foreign_changed_and_old_releases(self):
        self.release("0.1.1")
        good = (self.conf / "release/g1core-robot.tar").read_bytes()
        self.assertIn("damaged", self.upload(good.replace(b"# version 0.1.1", b"# version 6.6.6", 1)))
        self.assertIn("signature", self.upload(good.replace(b'"version": "0.1.1"', b'"version": "0.1.9"', 1)))
        self.assertIn("not a complete", self.upload(b"rubbish"))
        self.assertRegex(self.upload(good[: len(good) // 4]), "not a complete|damaged")
        (self.conf / "release_key").unlink(); (self.conf / "release_key.pub").unlink()
        self.dev("key"); self.release("0.1.5")
        self.assertIsNone(self.robot("check").get("available"))
        self.assertIn("signature", self.robot("install")["message"])
        self.assertEqual(self.version(), "0.1.0")
        self.assertIn("is installed", self.upload(good))
        self.assertIn("not newer", self.upload(good))

    def test_recovers_after_a_power_cut(self):
        (self.home / "previous").mkdir(); self.build("0.1.0", "good", self.home / "previous"); self.build("0.1.1", "broken", self.home)
        (self.home / "update-pending.json").write_text(json.dumps({"version": "0.1.1", "before": "0.1.0", "need_live": True, "files": ["g1core", "g1ctl"], "had": ["g1core", "g1ctl"]}))
        subprocess.run([str(self.t / "restart")])
        self.assertIn("Version 0.1.0 is back", self.robot("check")["message"])
        self.assertEqual(self.version(), "0.1.0")

    def test_a_half_written_release_is_taken_back(self):
        # The new program already runs and looks healthy, but another file is still the old one.
        (self.home / "previous").mkdir(); self.build("0.1.0", "good", self.home / "previous")
        old = (self.home / "g1ctl").read_bytes(); self.build("0.1.1", "good", self.home)
        sums = {n: hashlib.sha256((self.home / n).read_bytes()).hexdigest() for n in ("g1core", "g1ctl")}
        (self.home / "g1ctl").write_bytes(old)
        (self.home / "update-pending.json").write_text(json.dumps({"version": "0.1.1", "before": "0.1.0", "need_live": True, "files": ["g1core", "g1ctl"], "had": ["g1core", "g1ctl"], "sums": sums}))
        (self.home / "installed.json").write_text('{"version": "0.1.1"}')
        subprocess.run([str(self.t / "restart")])
        self.assertIn("Version 0.1.0 is back", self.robot("check")["message"])
        self.assertEqual(self.version(), "0.1.0")
        self.assertEqual(json.loads((self.home / "installed.json").read_text())["version"], "0.1.0")

    def test_takes_back_when_the_check_or_the_restart_hangs(self):
        slow = self.t / "slow.py"; slow.write_text("import time; time.sleep(40)")
        self.release("0.1.1", G1CORE_UPDATER=str(slow))
        self.robot("check"); self.assertIn("Version 0.1.0 is back", self.robot("install")["message"])
        self.assertFalse((self.home / "update-pending.json").exists())
        # A restart command that cannot even start: the old files must still come back.
        self.release("0.1.2"); (self.t / "restart").chmod(0o644)
        self.assertEqual(self.robot("install")["state"], "failed")
        self.assertIn("# version 0.1.0", (self.home / "g1core").read_text())
        self.assertFalse((self.home / "update-pending.json").exists())

    def test_without_internet_nothing_breaks(self):
        self.release("0.1.1"); self.robot("check")
        (self.home / "update.ini").write_text("[update]\nurl = http://127.0.0.1:9\n")
        self.assertEqual(self.robot("check")["available"]["version"], "0.1.1")
        self.assertIn("does not answer", self.robot("install")["message"])


if __name__ == "__main__":
    unittest.main()
